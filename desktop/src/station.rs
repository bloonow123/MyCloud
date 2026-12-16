//! A private bare cache holds only snapshot objects. Never checkout remote
//! content or use the application's source repository, index or working tree.
use crate::{
    archive,
    files::{Checked, check_dirs, checked, create, digest, read_file},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
#[path = "station_tests.rs"]
mod tests;

const MAX_FILES: usize = 100_000;
const MAX_BYTES: u64 = 8 << 30;
const GIT_FAILED: &str = "Git 操作失败，请检查网络、仓库地址、本机 Git 凭据及分支权限";
const INVALID: &str = "数据分支不是可用的 MyCloud 快照，请核对仓库及分支";

pub struct Station {
    cache: PathBuf,
    url: String,
    reference: String,
}

// Git for Windows may itself be a launcher. Killing only the launcher leaves
// the HTTPS helper running with our pipes and cache handles. Each invocation
// gets a fresh, unnamed, non-inheritable job; no other process is attached.
#[cfg(windows)]
fn job() -> Checked<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: Null arguments request the default security descriptor and no name.
    let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: CreateJobObjectW returned a fresh handle, owned only here.
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: The structure matches the information class, remains alive for
    // the call, and both the handle and buffer are owned by this scope.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(job)
}

pub fn repository(repo: &str) -> Checked<String> {
    #[cfg(test)]
    if Path::new(repo).is_absolute() {
        return Ok(repo.to_owned());
    }
    let path = repo
        .strip_prefix("https://github.com/")
        .unwrap_or(repo)
        .to_ascii_lowercase();
    let path = path.strip_suffix(".git").unwrap_or(&path);
    if path.ends_with(".git") {
        return Err("仓库地址有重复的 .git 后缀，请核对目标".into());
    }
    let (owner, name) = path.split_once('/').ok_or("请填写 GitHub 的 owner/repo")?;
    if !(1..=39).contains(&owner.len())
        || owner.starts_with('-')
        || owner.ends_with('-')
        || !owner
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || !(1..=100).contains(&name.len())
        || matches!(name, "." | "..")
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err("只支持不含凭据的 GitHub owner/repo 地址".into());
    }
    Ok(path.to_owned())
}

fn address(repo: &str) -> Checked<String> {
    let path = repository(repo)?;
    #[cfg(test)]
    if Path::new(repo).is_absolute() {
        return Ok(path);
    }
    Ok(format!("https://github.com/{path}.git"))
}

pub fn validate(repo: &str, branch: &str) -> Checked<()> {
    repository(repo)?;
    if !(1..=180).contains(&branch.len())
        || branch.starts_with('-')
        || branch.starts_with("refs/")
        || branch.contains("..")
        || matches!(
            branch.to_ascii_lowercase().as_str(),
            "main" | "master" | "head"
        )
        || !branch
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-/".contains(&c))
        || branch.split('/').any(|part| {
            part.is_empty()
                || part.starts_with('.')
                || part.ends_with('.')
                || part.ends_with(".lock")
        })
    {
        return Err("请使用独立数据分支，例如 knowledge，不能使用 main 或 master".into());
    }
    Ok(())
}

fn oid(text: &str) -> Checked<&str> {
    if text.len() != 40
        || !text
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err("Git 对象标识无效".into());
    }
    Ok(text)
}

impl Station {
    pub fn new(cache: &Path, repo: &str, branch: &str) -> Checked<Self> {
        validate(repo, branch)?;
        check_dirs(cache)?;
        let station = Self {
            cache: cache.to_owned(),
            url: address(repo)?,
            reference: format!("refs/heads/{branch}"),
        };
        let identity = digest(format!("{}\n{}", station.url, station.reference).as_bytes());
        let marker = cache.join("mycloud-station");
        if cache.read_dir()?.next().is_none() {
            create(&marker, identity.as_bytes())?;
        } else if read_file(&marker, 64)? != identity.as_bytes() {
            return Err("本机同步缓存与当前目标不一致".into());
        }
        if !checked(&cache.join("HEAD"), false)? {
            station.git(
                &[
                    "init",
                    "--bare",
                    "--quiet",
                    "--template=",
                    "--object-format=sha1",
                    "--initial-branch=cache",
                ],
                &[],
            )?;
        }
        // The caller owns the exclusive station lock. Recover only the
        // transient ref lock this private cache writes, never workspace locks.
        let refs = cache.join("refs/mycloud");
        check_dirs(&refs)?;
        let interrupted = refs.join("fetched.lock");
        if checked(&interrupted, false)? {
            let bytes = read_file(&interrupted, 41)?;
            if !bytes.is_empty() {
                oid(std::str::from_utf8(&bytes)?.trim_end())?;
            }
            fs::remove_file(interrupted)?;
        }
        // Git can silently apply a different URL to pushes (pushInsteadOf).
        // Check both directions without contacting either host.
        if station.url.starts_with("https://") {
            let (status, rules) = station.output(
                cache,
                &[
                    "config",
                    "--null",
                    "--get-regexp",
                    r"^url\..*\.(insteadof|pushinsteadof)$",
                ],
                &[],
            )?;
            if status != 0 && status != 1 {
                return Err(GIT_FAILED.into());
            }
            for rule in rules.split_terminator('\0') {
                let (_, prefix) = rule.split_once('\n').ok_or(GIT_FAILED)?;
                if station.url.starts_with(prefix) {
                    return Err("Git 配置会改写目标地址，已停止同步".into());
                }
            }
        }
        Ok(station)
    }

    // Do not expose Git's raw stderr: diagnostics can contain credentials or
    // local paths. Drain stdout concurrently with stdin (notably for cat-file).
    fn run<T>(
        &self,
        cwd: &Path,
        args: &[&str],
        input: &[u8],
        read: impl FnOnce(BufReader<ChildStdout>) -> Checked<T>,
    ) -> Checked<(i32, T)> {
        let mut cmd = Command::new("git");
        #[cfg(windows)]
        let job = job()?;
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                cmd.env_remove(key);
            }
        }
        let protocol = if cfg!(test) && Path::new(&self.url).is_absolute() {
            "file"
        } else {
            "https"
        };
        let mut child = cmd
            .current_dir(cwd)
            .env("GIT_DIR", &self.cache)
            .env("GIT_ALLOW_PROTOCOL", protocol)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .env("GIT_AUTHOR_NAME", "MyCloud")
            .env("GIT_COMMITTER_NAME", "MyCloud")
            .env("GIT_AUTHOR_EMAIL", "snapshot@mycloud.invalid")
            .env("GIT_COMMITTER_EMAIL", "snapshot@mycloud.invalid")
            .args([
                "--no-replace-objects",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "credential.interactive=false",
                "-c",
                "core.askPass=",
                "-c",
                "http.followRedirects=false",
                "-c",
                "fetch.fsckObjects=true",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "gc.auto=0",
            ])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "无法启动 Git，请安装 Git 并加入 PATH")?;
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
            // SAFETY: Both live handles belong to this invocation only.
            if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0
                && child.try_wait()?.is_none()
            {
                let _ = child.kill();
                let _ = child.wait();
                return Err("无法为 Git 创建受控进程，请核对本机系统权限".into());
            }
        }
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let deadline = Instant::now() + Duration::from_secs(120);
        thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.write_all(input));
            let waiter = scope.spawn(move || {
                #[cfg(windows)]
                let _job = job;
                loop {
                    match child.try_wait() {
                        Ok(Some(status)) => return status.code(),
                        Ok(None) if Instant::now() < deadline => {
                            thread::sleep(Duration::from_millis(10))
                        }
                        _ => {
                            let _ = child.kill();
                            let _ = child.wait();
                            return None;
                        }
                    }
                }
            });
            let value = read(BufReader::new(stdout));
            let code = waiter
                .join()
                .map_err(|_| GIT_FAILED)?
                .ok_or("Git 操作超时或中断，请联网后核对")?;
            writer.join().map_err(|_| GIT_FAILED)??;
            Ok((code, value?))
        })
    }

    fn output(&self, cwd: &Path, args: &[&str], input: &[u8]) -> Checked<(i32, String)> {
        self.run(cwd, args, input, |output| {
            let mut text = String::new();
            let limit = MAX_FILES * 200;
            output.take(limit as u64 + 1).read_to_string(&mut text)?;
            if text.len() > limit {
                return Err("数据分支的清单过大".into());
            }
            Ok(text)
        })
    }

    fn git(&self, args: &[&str], input: &[u8]) -> Checked<String> {
        let (status, out) = self.output(&self.cache, args, input)?;
        if status != 0 {
            return Err(GIT_FAILED.into());
        }
        Ok(out)
    }

    pub fn head(&self) -> Checked<Option<String>> {
        let (status, out) = self.output(
            &self.cache,
            &[
                "ls-remote",
                "--exit-code",
                "--refs",
                &self.url,
                &self.reference,
            ],
            &[],
        )?;
        if status == 2 && out.is_empty() {
            return Ok(None);
        }
        if status != 0 {
            return Err(GIT_FAILED.into());
        }
        let (head, reference) = out.trim_end().split_once('\t').ok_or(INVALID)?;
        if reference != self.reference {
            return Err(INVALID.into());
        }
        Ok(Some(oid(head)?.to_owned()))
    }

    pub fn fetch(&self) -> Checked<Option<String>> {
        let Some(head) = self.head()? else {
            return Ok(None);
        };
        let (missing, _) = self.output(
            &self.cache,
            &["cat-file", "-e", &format!("{head}^{{commit}}")],
            &[],
        )?;
        if missing != 0 {
            self.git(
                &[
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--no-write-fetch-head",
                    "--no-recurse-submodules",
                    "--no-auto-maintenance",
                    &self.url,
                    &format!("{}:refs/mycloud/fetched", self.reference),
                ],
                &[],
            )?;
            let fetched = self.git(
                &["rev-parse", "--verify", "refs/mycloud/fetched^{commit}"],
                &[],
            )?;
            if fetched.trim_end() != head {
                return Err("读取期间远端已变化，请重试".into());
            }
        }
        Ok(Some(head))
    }

    pub fn ancestor(&self, old: &str, new: &str) -> Checked<bool> {
        match self
            .output(
                &self.cache,
                &["merge-base", "--is-ancestor", oid(old)?, oid(new)?],
                &[],
            )?
            .0
        {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err("无法核实远端与本机的共同版本".into()),
        }
    }

    pub fn history(&self, commit: &str) -> Checked<Vec<String>> {
        self.git(
            &["rev-list", "--first-parent", "--max-count=30", oid(commit)?],
            &[],
        )?
        .lines()
        .map(|line| oid(line).map(str::to_owned))
        .collect()
    }

    pub fn push(&self, commit: &str, expected: Option<&str>) -> Checked<()> {
        // A lease here is compare-and-swap, not permission to overwrite a
        // divergent branch: require exactly the parent we are replacing.
        let parents = self.git(&["rev-list", "--parents", "-1", oid(commit)?], &[])?;
        let expected_line = match expected {
            Some(id) => format!("{commit} {}", oid(id)?),
            None => commit.to_owned(),
        };
        if parents.trim_end() != expected_line {
            return Err("仅允许基于原分支版本追加一次提交".into());
        }
        let lease = format!(
            "--force-with-lease={}:{}",
            self.reference,
            expected.unwrap_or("")
        );
        self.git(
            &[
                "push",
                "--quiet",
                "--no-verify",
                "--no-follow-tags",
                "--no-signed",
                "--recurse-submodules=no",
                &lease,
                &self.url,
                &format!("{commit}:{}", self.reference),
            ],
            &[],
        )?;
        // Joining two different libraries to the same remote must not unpin
        // each other's unsent objects. A failed cache cleanup is harmless:
        // the authoritative confirmation still comes from a fresh fetch.
        let _ = self.git(
            &["update-ref", "--stdin"],
            format!(
                "update refs/mycloud/fetched {commit}\ndelete refs/mycloud/prepared/{commit}\n"
            )
            .as_bytes(),
        );
        Ok(())
    }

    pub fn prepare(&self, src: &Path, parent: Option<&str>) -> Checked<String> {
        if let Some(id) = parent {
            oid(id)?;
        }
        check_dirs(src)?;
        let mut names = BTreeSet::new();
        let mut total = 0;
        for dir in ["", "notes", "assets"] {
            let folder = src.join(dir);
            if !checked(&folder, true)? {
                continue;
            }
            for entry in folder.read_dir()? {
                let entry = entry?;
                let name = entry.file_name().into_string().map_err(|_| INVALID)?;
                if dir.is_empty() && matches!(name.as_str(), "notes" | "assets") {
                    checked(&entry.path(), true)?;
                    continue;
                }
                if !checked(&entry.path(), false)? {
                    return Err(INVALID.into());
                }
                let path = if dir.is_empty() {
                    name
                } else {
                    format!("{dir}/{name}")
                };
                allow(&path, entry.metadata()?.len(), &mut total)?;
                if !names.insert(path) || names.len() > MAX_FILES {
                    return Err(INVALID.into());
                }
            }
        }
        if !names.contains("manifest.json") {
            return Err(INVALID.into());
        }

        // One pass for all blobs. No checkout, attributes, external filters,
        // global ignores or CRLF conversion can alter the archived bytes.
        let mut paths = String::new();
        for path in &names {
            paths.push_str(path);
            paths.push('\n');
        }
        let (status, out) = self.output(
            src,
            &["hash-object", "-w", "--no-filters", "--stdin-paths"],
            paths.as_bytes(),
        )?;
        if status != 0 {
            return Err(GIT_FAILED.into());
        }
        let mut hashes = out.lines();
        let mut trees = BTreeMap::<&str, String>::new();
        let mut root = String::new();
        for path in &names {
            let id = oid(hashes.next().ok_or(INVALID)?)?;
            let (tree, file) = match path.split_once('/') {
                Some((dir, name)) => (trees.entry(dir).or_default(), name),
                None => (&mut root, path.as_str()),
            };
            tree.push_str(&format!("100644 blob {id}\t{file}\0"));
        }
        if hashes.next().is_some() {
            return Err(INVALID.into());
        }
        for (dir, tree) in trees {
            let id = self.git(&["mktree", "-z"], tree.as_bytes())?;
            root.push_str(&format!("040000 tree {}\t{dir}\0", oid(id.trim_end())?));
        }
        let tree = self.git(&["mktree", "-z"], root.as_bytes())?;
        let mut args = vec![
            "commit-tree",
            oid(tree.trim_end())?,
            "-m",
            "MyCloud snapshot",
        ];
        if let Some(id) = parent {
            args.extend(["-p", id])
        }
        let sha = self.git(&args, &[])?;
        let commit = oid(sha.trim_end())?;
        self.git(
            &[
                "update-ref",
                &format!("refs/mycloud/prepared/{commit}"),
                commit,
            ],
            &[],
        )?;
        Ok(commit.to_owned())
    }

    pub fn export(&self, commit: &str, dest: &Path) -> Checked<()> {
        check_dirs(dest)?;
        if dest.read_dir()?.next().is_some() {
            return Err("同步暂存目录必须为空".into());
        }
        let tree = self.git(
            &["ls-tree", "-r", "-l", "-z", "--full-tree", oid(commit)?],
            &[],
        )?;
        let mut files = BTreeMap::new();
        let mut total = 0;
        for line in tree.split_terminator('\0') {
            let (data, path) = line.split_once('\t').ok_or(INVALID)?;
            let mut meta = data.split_ascii_whitespace();
            if meta.next() != Some("100644") || meta.next() != Some("blob") {
                return Err(INVALID.into());
            }
            let id = oid(meta.next().ok_or(INVALID)?)?;
            let size: u64 = meta.next().ok_or(INVALID)?.parse()?;
            allow(path, size, &mut total)?;
            if files.insert(path, (id, size)).is_some() || files.len() > MAX_FILES {
                return Err(INVALID.into());
            }
        }
        if !files.contains_key("manifest.json") {
            return Err(INVALID.into());
        }

        // Validate all entries before writing anything. Stream at most one
        // blob at a time; parent directories never come from raw tree names.
        let mut requested = String::new();
        for (id, _) in files.values() {
            requested.push_str(id);
            requested.push('\n');
        }
        let (status, ()) = self.run(
            &self.cache,
            &["cat-file", "--batch"],
            requested.as_bytes(),
            |mut stdout| {
                let mut payload = Vec::new();
                for (path, (id, size)) in files {
                    let expected = format!("{id} blob {size}\n");
                    let mut header = vec![0; expected.len()];
                    stdout.read_exact(&mut header)?;
                    if header != expected.as_bytes() {
                        return Err(INVALID.into());
                    }
                    payload.resize(size as usize, 0);
                    stdout.read_exact(&mut payload)?;
                    let mut end = [0];
                    stdout.read_exact(&mut end)?;
                    if end[0] != b'\n' {
                        return Err(INVALID.into());
                    }
                    if let Some((dir, _)) = path.split_once('/') {
                        let folder = dest.join(dir);
                        if !checked(&folder, true)? {
                            fs::create_dir(folder)?;
                        }
                    }
                    create(&dest.join(path), &payload)?;
                }
                Ok(())
            },
        )?;
        if status != 0 {
            return Err(GIT_FAILED.into());
        }
        Ok(())
    }
}

fn allow(path: &str, size: u64, total: &mut u64) -> Checked<()> {
    let limit = archive::file_limit(path).ok_or(INVALID)?;
    if size > limit || size > MAX_BYTES - *total {
        return Err("同步文件或整库大小超出限制".into());
    }
    *total += size;
    Ok(())
}
