//! A private bare cache holds only snapshot objects. Never checkout remote
//! content or use the application's source repository, index or working tree.
use crate::{
    archive,
    files::{
        Checked, IMAGE_LIMIT, check_dirs, check_image, checked, create, digest, read_file,
        valid_image_name,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
#[path = "station_tests.rs"]
mod tests;

const CHUNK: u64 = 1 << 20;
const TRANSPORT: &str = "chunks.json";
const PROTOCOL: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Blocks {
    format: u32,
    block_size: u64,
    hashes: Vec<String>,
}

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

// The cache is per destination; a different lineage using the same address
// must not replace the previous library's evidence of a verified update.
fn observed_ref(lineage: &str) -> String {
    format!("refs/mycloud/observed-{}", digest(lineage.as_bytes()))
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
        check_dirs(&cache.join("refs/mycloud"))?;
        station.recover_ref_lock("refs/mycloud/fetched")?;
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

    // The caller holds the exclusive station lock. Recover only the transient
    // ref locks this private cache writes, never workspace locks.
    fn recover_ref_lock(&self, reference: &str) -> Checked<()> {
        let interrupted = self.cache.join(format!("{reference}.lock"));
        if checked(&interrupted, false)? {
            let bytes = read_file(&interrupted, 41)?;
            if !bytes.is_empty() {
                oid(std::str::from_utf8(&bytes)?.trim_end())?;
            }
            fs::remove_file(interrupted)?;
        }
        Ok(())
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
            // Rejecting a bad payload closes stdout early and can break the
            // input pipe. Join both workers without hiding the validation error.
            let sent = writer.join().map_err(|_| GIT_FAILED)?;
            let value = value?;
            sent?;
            Ok((code, value))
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
            // History browsing and recovery may fetch a rewritten branch.
            // This transport ref says nothing about which snapshots we trust.
            self.git(
                &[
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--no-write-fetch-head",
                    "--no-recurse-submodules",
                    "--no-auto-maintenance",
                    &self.url,
                    &format!("+{}:refs/mycloud/fetched", self.reference),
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

    pub fn observed(&self, lineage: &str) -> Checked<Option<String>> {
        let reference = observed_ref(lineage);
        let loose = checked(&self.cache.join(&reference), false)?;
        let (status, value) = self.output(
            &self.cache,
            &["rev-parse", "--verify", "--quiet", &reference],
            &[],
        )?;
        match status {
            0 => Ok(Some(oid(value.trim_end())?.to_owned())),
            // Pre-existing caches have no verified observation. A damaged
            // loose ref is not an invitation to start over.
            1 if !loose => Ok(None),
            _ => Err("无法读取本机已核实的远端版本".into()),
        }
    }

    pub fn remember_verified(&self, lineage: &str, head: &str) -> Checked<()> {
        let reference = observed_ref(lineage);
        self.recover_ref_lock(&reference)?;
        self.git(&["update-ref", &reference, oid(head)?], &[])?;
        Ok(())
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

    // Never checkout, stage filters, interpret a manifest path or run one
    // process per block. Batch the immutable payloads and the temporary blocks.
    fn hash_files(
        &self,
        src: &Path,
        names: BTreeSet<String>,
        files: &mut BTreeMap<String, String>,
        total: &mut u64,
    ) -> Checked<()> {
        if names.len() + files.len() > MAX_FILES {
            return Err(INVALID.into());
        }
        let mut paths = String::new();
        for path in &names {
            let file = src.join(path);
            if !checked(&file, false)? {
                return Err(INVALID.into());
            }
            allow(path, file.metadata()?.len(), total)?;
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
        for path in names {
            let id = oid(hashes.next().ok_or(INVALID)?)?;
            if files.insert(path, id.to_owned()).is_some() {
                return Err(INVALID.into());
            }
        }
        if hashes.next().is_some() {
            return Err(INVALID.into());
        }
        Ok(())
    }

    pub fn prepare(&self, src: &Path, parent: Option<&str>) -> Checked<String> {
        if let Some(id) = parent {
            oid(id)?;
        }
        let manifest = archive::read_manifest(src)?;
        let mut files = BTreeMap::new();
        let mut total = 0;
        let mut names = BTreeSet::from([archive::MANIFEST.to_owned()]);
        let assets = src.join("assets");
        check_dirs(&assets)?;
        for entry in assets.read_dir()? {
            let name = entry?.file_name().into_string().map_err(|_| INVALID)?;
            if manifest.images.binary_search(&name).is_err() {
                return Err(INVALID.into());
            }
            names.insert(format!("assets/{name}"));
        }
        if names.len() != manifest.images.len() + 1 {
            return Err(INVALID.into());
        }
        self.hash_files(src, names, &mut files, &mut total)?;

        let temp = tempfile::tempdir_in(&self.cache)?;
        let blocks = split(
            &src.join(archive::DATABASE),
            temp.path(),
            manifest.bytes,
            &manifest.sha256,
        )?;
        self.hash_files(temp.path(), blocks, &mut files, &mut total)?;

        let mut trees = BTreeMap::<&str, String>::new();
        let mut root = String::new();
        for (path, id) in &files {
            let (tree, file) = match path.split_once('/') {
                Some((dir, name)) => (trees.entry(dir).or_default(), name),
                None => (&mut root, path.as_str()),
            };
            tree.push_str(&format!("100644 blob {id}\t{file}\0"));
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
        if !files.contains_key(archive::MANIFEST) || !files.contains_key("chunks/000000.bin") {
            return Err(INVALID.into());
        }
        let index = files.remove(TRANSPORT).ok_or(INVALID)?;
        let mut request = String::new();
        for (id, _) in std::iter::once(&index).chain(files.values()) {
            request.push_str(id);
            request.push('\n');
        }
        let (status, ()) = self.run(
            &self.cache,
            &["cat-file", "--batch"],
            request.as_bytes(),
            |mut stdout| {
                let mut payload = Vec::new();
                read_blob(&mut stdout, index, &mut payload)?;
                let blocks: Blocks = serde_json::from_slice(&payload).map_err(|_| INVALID)?;
                blocks.validate(&files)?;
                let mut db = File::create_new(dest.join(archive::DATABASE))?;
                fs::create_dir(dest.join("assets"))?;
                let mut hash = Sha256::new();
                let mut images = Vec::new();
                let mut n = 0;
                for (path, blob) in files {
                    read_blob(&mut stdout, blob, &mut payload)?;
                    if path.starts_with("chunks/") {
                        if digest(&payload) != blocks.hashes[n] {
                            return Err("数据库分块摘要不符".into());
                        }
                        hash.update(&payload);
                        db.write_all(&payload)?;
                        n += 1;
                    } else {
                        if let Some(name) = path.strip_prefix("assets/") {
                            check_image(name, &payload)?;
                            images.push(name.to_owned());
                        }
                        create(&dest.join(path), &payload)?;
                    }
                }
                db.sync_all()?;
                drop(db);
                let manifest = archive::read_manifest(dest)?;
                if manifest.sha256 != format!("{:x}", hash.finalize()) || manifest.images != images
                {
                    return Err("数据库或图片与清单不符".into());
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

// The ordinary manifest checks the complete SQLite bytes and images.
// Only the Git transport has an ordered list of block digests, never local backups.
fn split(path: &Path, dest: &Path, size: u64, expected: &str) -> Checked<BTreeSet<String>> {
    if size == 0 || size > MAX_BYTES {
        return Err("同步数据库大小超出限制".into());
    }
    let mut file = File::open(path)?;
    let mut blocks = Blocks {
        format: PROTOCOL,
        block_size: CHUNK,
        hashes: Vec::new(),
    };
    let mut names = BTreeSet::from([TRANSPORT.to_owned()]);
    fs::create_dir(dest.join("chunks"))?;
    let mut payload = vec![0u8; CHUNK as usize];
    let mut whole = Sha256::new();
    for i in 0..size.div_ceil(CHUNK) {
        let data = &mut payload[..(size - i * CHUNK).min(CHUNK) as usize];
        file.read_exact(data)?;
        let path = format!("chunks/{i:06}.bin");
        whole.update(&*data);
        blocks.hashes.push(digest(data));
        File::create_new(dest.join(&path))?.write_all(data)?;
        names.insert(path);
    }
    if file.metadata()?.len() != size || format!("{:x}", whole.finalize()) != expected {
        return Err("同步前数据库已变化".into());
    }
    File::create_new(dest.join(TRANSPORT))?.write_all(&serde_json::to_vec(&blocks)?)?;
    Ok(names)
}

impl Blocks {
    fn validate(&self, files: &BTreeMap<&str, (&str, u64)>) -> Checked<()> {
        let count = files
            .keys()
            .filter(|path| path.starts_with("chunks/"))
            .count();
        if self.format != PROTOCOL || self.block_size != CHUNK {
            return Err("不支持此分块协议，请核对应用版本".into());
        }
        if count == 0 || count != self.hashes.len() {
            return Err(INVALID.into());
        }
        for n in 0..count {
            let path = format!("chunks/{n:06}.bin");
            let (_, size) = files.get(path.as_str()).ok_or(INVALID)?;
            if *size == 0 || *size > CHUNK || (n + 1 < count && *size != CHUNK) {
                return Err("数据库分块不完整".into());
            }
        }
        Ok(())
    }
}

fn read_blob(out: &mut impl Read, (id, size): (&str, u64), payload: &mut Vec<u8>) -> Checked<()> {
    let expected = format!("{id} blob {size}\n");
    let mut header = vec![0; expected.len()];
    out.read_exact(&mut header)?;
    if header != expected.as_bytes() {
        return Err(INVALID.into());
    }
    payload.resize(size as usize, 0);
    out.read_exact(payload)?;
    let mut end = [0];
    out.read_exact(&mut end)?;
    if end[0] != b'\n' {
        return Err(INVALID.into());
    }
    Ok(())
}

fn allow(path: &str, size: u64, total: &mut u64) -> Checked<()> {
    let limit = if matches!(path, archive::MANIFEST | TRANSPORT) {
        archive::MANIFEST_LIMIT
    } else if path.strip_prefix("assets/").is_some_and(valid_image_name) {
        IMAGE_LIMIT
    } else if path
        .strip_prefix("chunks/")
        .and_then(|s| s.strip_suffix(".bin"))
        .is_some_and(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_digit()))
    {
        CHUNK
    } else {
        return Err(INVALID.into());
    };
    if size == 0 || size > limit || size > MAX_BYTES - *total {
        return Err("同步文件或整库大小超出限制".into());
    }
    *total += size;
    Ok(())
}
