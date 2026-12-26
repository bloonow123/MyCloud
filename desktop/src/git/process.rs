//! Fixed argv, no shell. Never pass git's raw transport diagnostics (which
//! can contain credentials) to the webview, logs or clipboard.
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

// Git for Windows may itself be a launcher. Killing only the launcher leaves
// the HTTPS helper running with our pipes and cache handles. Each invocation
// gets a fresh, unnamed, non-inheritable job; no other process is attached.
#[cfg(windows)]
fn job() -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: Null arguments request the default security descriptor and no name.
    let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error());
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
        return Err(std::io::Error::last_os_error());
    }
    Ok(job)
}

fn describe(err: &str) -> &'static str {
    let lower = err.to_ascii_lowercase();
    let has = |s: &str| lower.contains(s);
    if has("identity unknown") || has("user.name") || has("email address") {
        "请先在系统 Git 中配置 user.name 和 user.email，再提交。"
    } else if has("index.lock") || has("another git process") {
        "Git 仓库正在使用中，请等其他操作结束后刷新。"
    } else if has("non-fast-forward")
        || has("fetch first")
        || has("rejected")
        || has("not possible to fast-forward")
    {
        "远端拒绝更新或分支已分叉。请检查远端，必要时使用外部 Git 工具处理；不会强制推送。"
    } else if has("couldn't find remote ref") {
        "远端找不到目标分支。请核对地址和分支；首次推送可创建分支。"
    } else if has("would be overwritten") || has("local changes") {
        "本机文件会被覆盖，已停止。请用外部 Git 工具处理本机变化。"
    } else if has("dubious ownership") {
        "系统 Git 不信任此仓库的所有者，请在外部确认仓库来源和权限。"
    } else if has("authentication")
        || has("credential")
        || has("permission denied")
        || has("username")
        || has("host key")
    {
        "无法通过身份验证。请在系统 Git 中核对凭据、SSH 配置及访问权限。"
    } else if has("ssh")
        || has("fatal: unable to access")
        || has("not found")
        || has("remote repository")
    {
        "无法访问目标，请检查远端地址、网络及系统 Git 身份验证。"
    } else if has("nothing to commit") || has("no changes added") {
        "所选文件没有可提交的变更，请刷新。"
    } else if has("gpg failed") || has("signing failed") {
        "提交签名失败，请先在系统 Git 检查签名配置。"
    } else {
        "Git 未完成操作，请刷新仓库状态并使用外部 Git 工具检查。"
    }
}

// Bound memory for large diffs but continue draining to avoid blocking Git.
fn capture(mut stream: impl Read, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream.by_ref().take(limit + 1).read_to_end(&mut bytes)?;
    std::io::copy(&mut stream, &mut std::io::sink())?;
    Ok(bytes)
}

pub(super) fn command(root: &Path, args: &[&str], input: &[u8]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    let job = job().map_err(|_| "无法建立 Git 进程组")?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }

    // Never inherit an editor's GIT_DIR, index, or injected config. Real
    // user/system config and credential agents remain available.
    for key in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_NAMESPACE",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_PREFIX",
        "GIT_GLOB_PATHSPECS",
        "GIT_ICASE_PATHSPECS",
        "GIT_NOGLOB_PATHSPECS",
    ] {
        cmd.env_remove(key);
    }
    #[cfg(test)]
    cmd.env("GIT_CONFIG_NOSYSTEM", "1").env(
        "GIT_CONFIG_GLOBAL",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
    );
    let mut child = cmd
        .current_dir(root)
        .env(
            "GIT_ALLOW_PROTOCOL",
            if cfg!(test) {
                "file"
            } else {
                "file:https:http:ssh:git"
            },
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .args([
            "--no-pager",
            "-c",
            "credential.interactive=false",
            "-c",
            "core.askPass=",
            "-c",
            "core.quotePath=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "gc.auto=0",
            "-c",
            "submodule.recurse=false",
        ])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "无法启动 Git，请安装系统 Git 并加入 PATH。")?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        // SAFETY: Both live handles belong to this invocation only.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0
            && !matches!(child.try_wait(), Ok(Some(_)))
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err("无法为 Git 创建受控进程，请核对本机权限。".into());
        }
    }

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let is_diff = args[0] == "diff";
    let limit = if is_diff { 1 << 20 } else { 32 << 20 };
    let (code, bytes, err) = thread::scope(|scope| -> Result<_, String> {
        let writer = scope.spawn(move || stdin.write_all(input));
        let output = scope.spawn(move || capture(stdout, limit));
        let errors = scope.spawn(move || capture(stderr, 65536));
        let deadline = Instant::now() + Duration::from_secs(120);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(8)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        #[cfg(windows)]
        drop(job);
        let code = status
            .and_then(|s| s.code())
            .ok_or("Git 已超时或中断。请核对本地及远端结果，不要直接重复操作。")?;
        let failed = "读取 Git 结果失败，请刷新状态。";
        let bytes = output.join().ok().and_then(Result::ok).ok_or(failed)?;
        let err = errors.join().ok().and_then(Result::ok).ok_or(failed)?;
        if !matches!(writer.join(), Ok(Ok(()))) && code == 0 {
            return Err("无法完整传递所选文件，请刷新 Git 状态。".into());
        }
        Ok((code, bytes, err))
    })?;

    // diff --no-index reports 1 on a successful comparison with differences.
    if code != 0 && !(is_diff && code == 1 && args.contains(&"--no-index") && !bytes.is_empty()) {
        let msg = String::from_utf8_lossy(&err);
        let hint = if msg.trim().is_empty() {
            String::from_utf8_lossy(&bytes)
        } else {
            msg
        };
        return Err(describe(&hint).to_string());
    }
    if bytes.len() > limit as usize {
        if is_diff {
            return Ok(format!(
                "{}\n\n… 仅预览前 1 MiB，完整差异请使用外部 Git 工具。",
                String::from_utf8_lossy(&bytes[..limit as usize])
            ));
        }
        return Err("Git 返回的文件列表过大，未展示不完整结果。请在外部 Git 工具中处理。".into());
    }
    if is_diff {
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    } else {
        String::from_utf8(bytes)
            .map_err(|_| "Git 返回无法识别的文件名或文本，请在外部工具中核对。".into())
    }
}
