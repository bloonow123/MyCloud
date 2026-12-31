//! Explicit Git operations in the selected ordinary knowledge directory.
//! No private refs, background synchronization, implicit staging of other files,
//! or access to an enclosing repository.
#[path = "git/process.rs"]
mod process;
#[cfg(test)]
#[path = "git/tests.rs"]
mod tests;

use process::command;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, String>;
const STALE: &str = "仓库、分支或目标已改变，请刷新后重新核对。";
const DIRTY: &str = "工作区有未提交的文件，请先提交或使用外部 Git 工具处理。本次没有拉取。";
const BUSY: &str = "仓库正在合并、变基或处理冲突，请先在外部 Git 工具中完成操作。";
const UNSUPPORTED: &str = "Git 状态无法识别，请使用外部 Git 工具核对。";
const EXTERNAL_ONLY: &str =
    "冲突、部分暂存、嵌套仓库及无法确认已从磁盘删除的文件，请使用外部 Git 工具处理。";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum GitRequest {
    Status,
    Init,
    Connect {
        token: String,
        url: String,
    },
    Diff {
        token: String,
        path: String,
    },
    Fetch {
        token: String,
    },
    Commit {
        token: String,
        files: Vec<SelectedChange>,
        message: String,
        push: bool,
    },
    Push {
        token: String,
    },
    Pull {
        token: String,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum GitResult {
    Status(Box<GitState>),
    Diff { diff: String },
    Action { message: String, warning: bool },
}

#[derive(Serialize, Debug)]
pub struct Change {
    path: String,
    code: String,
    selectable: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectedChange {
    path: String,
    code: String,
}

#[derive(Default, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GitState {
    initialized: bool,
    branch: String,
    head: String,
    remote: String,
    url: String,
    target: String,
    ahead: Option<usize>,
    behind: Option<usize>,
    changes: Vec<Change>,
    blocked: bool,
    remote_issue: Option<String>,
    token: String,
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    command(root, args, &[]).map(|s| s.trim_end_matches(['\n', '\r']).to_owned())
}

// HTTPS credentials belong to the OS credential helper, not a dialog,
// process argument, stored URL or IPC response. Allow SSH user names.
fn valid_url(url: &str) -> bool {
    if url.is_empty()
        || url.starts_with('-')
        || url.chars().any(char::is_control)
        || url.trim() != url
    {
        return false;
    }
    if Path::new(url).is_absolute() {
        return true;
    }
    if url.contains(['?', '#', '\\']) {
        return false;
    }
    if let Some((protocol, rest)) = url.split_once("://") {
        if protocol == "file" {
            return !rest.is_empty() && !rest.contains('@');
        }
        let host = rest.split('/').next().unwrap_or_default();
        if host.is_empty() || host.starts_with('-') || host.contains(' ') {
            return false;
        }
        if protocol == "ssh" {
            return !host.contains('@')
                || host.split_once('@').is_some_and(|(user, host)| {
                    !user.is_empty()
                        && !user.contains(':')
                        && !host.contains('@')
                        && !host.is_empty()
                        && !host.starts_with('-')
                });
        }
        return matches!(protocol, "http" | "https" | "git") && !host.contains('@');
    }
    // SCP-style SSH, e.g. git@example.org:notes.git.
    url.split_once(':').is_some_and(|(host, path)| {
        !host.is_empty()
            && !host.contains([' ', '/'])
            && !path.is_empty()
            && !path.starts_with(':')
            && !path.split('/').next().unwrap_or_default().contains('@')
    })
}

fn user_url(url: &str) -> Result<&str> {
    let url = url.trim();
    if !valid_url(url) {
        return Err("请使用不含密码或令牌的 HTTPS、SSH 仓库地址或本地绝对路径。".into());
    }
    Ok(url)
}

pub fn clone_repository(parent: &Path, url: &str, name: &str) -> Result<PathBuf> {
    let url = user_url(url)?;
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    let device = matches!(
        base.as_str(),
        "NUL" | "AUX" | "CON" | "PRN" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix)
            .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
    });
    if name.is_empty()
        || name.trim() != name
        || name.ends_with('.')
        || name.eq_ignore_ascii_case(".git")
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
        || device
    {
        return Err("请输入单个有效的新目录名。".into());
    }
    let dir = parent.join(name);
    // Reserve a brand-new directory, even though Git accepts an existing empty one.
    fs::create_dir(&dir).map_err(|_| "无法创建目录，请检查重名或父目录权限。")?;
    if let Err(err) = git(
        &dir,
        &[
            "clone",
            "--no-hardlinks",
            "--no-recurse-submodules",
            "--",
            url,
            ".",
        ],
    ) {
        // Only remove our empty reservation. Never recursively delete on failure.
        let _ = fs::remove_dir(&dir);
        return Err(format!("克隆未完成。{err}"));
    }
    // Git can return success with remote branches but no checked-out HEAD.
    // Only a genuinely empty clone should be opened as an empty library.
    if git(&dir, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).is_err()
        && !git(
            &dir,
            &["for-each-ref", "--count=1", "--format=%(objectname)"],
        )
        .is_ok_and(|refs| refs.is_empty())
    {
        return Err(format!(
            "已保留克隆目录「{name}」，但未能确认已检出分支。请用外部 Git 工具核对远端默认分支并检出所需版本，再选择「打开知识库」。"
        ));
    }
    Ok(dir)
}

fn parse_status(raw: &str, state: &mut GitState) -> Result<()> {
    let mut seen = HashSet::new();
    for record in raw.split_terminator('\0') {
        if let Some(value) = record.strip_prefix("# branch.head ") {
            state.branch = value.into();
            continue;
        }
        if let Some(value) = record.strip_prefix("# branch.oid ") {
            if value != "(initial)" {
                state.head = value.into()
            }
            continue;
        }
        if record.starts_with("# ") {
            continue;
        }
        let (path, code, selectable) = if let Some(path) = record.strip_prefix("? ") {
            (path, "??", !path.ends_with('/'))
        } else if let Some(rest) = record.strip_prefix("1 ") {
            let mut fields = rest.splitn(8, ' ');
            let code = fields.next().ok_or(UNSUPPORTED)?;
            let sub = fields.next().ok_or(UNSUPPORTED)?;
            let path = fields.nth(5).ok_or(UNSUPPORTED)?;
            // Committing a partially staged file as a whole would silently
            // discard a user's hand-crafted index state.
            (path, code, sub == "N..." && code.contains('.'))
        } else if let Some(rest) = record.strip_prefix("u ") {
            state.blocked = true;
            let mut fields = rest.splitn(10, ' ');
            let code = fields.next().ok_or(UNSUPPORTED)?;
            (fields.nth(8).ok_or(UNSUPPORTED)?, code, false)
        } else {
            return Err(UNSUPPORTED.into());
        };
        if path.is_empty() {
            return Err(UNSUPPORTED.into());
        }
        if !seen.insert(path) {
            // A staged removal may coexist with an untracked replacement.
            state
                .changes
                .iter_mut()
                .filter(|c| c.path == path)
                .for_each(|c| c.selectable = false);
            continue;
        }
        state.changes.push(Change {
            path: path.into(),
            code: code.into(),
            selectable,
        });
    }
    if state.branch.is_empty() {
        return Err(UNSUPPORTED.into());
    }
    Ok(())
}

fn relation(root: &Path, state: &mut GitState) -> Result<()> {
    if state.branch == "(detached)" {
        return Ok(());
    }
    let branch_ref = format!("refs/heads/{}", state.branch);
    let upstream = git(
        root,
        &[
            "for-each-ref",
            "--format=%(upstream:remotename)%00%(upstream:remoteref)",
            &branch_ref,
        ],
    )?;
    let (remote, reference) = upstream.split_once('\0').unwrap_or_default();
    if !remote.is_empty() {
        state.remote = remote.into();
        state.target = reference
            .strip_prefix("refs/heads/")
            .ok_or(UNSUPPORTED)?
            .into();
    } else {
        let raw = git(root, &["remote"])?;
        let names: Vec<_> = raw.lines().collect();
        state.target = state.branch.clone();
        state.remote = match names.as_slice() {
            [] => return Ok(()),
            [name] => name.to_string(),
            _ if names.contains(&"origin") => "origin".to_string(),
            _ => return Err("存在多个远端，请用外部 Git 工具为当前分支指定上游。".into()),
        };
    }
    let remote = &state.remote;
    if remote == "." || remote.starts_with('-') || remote.contains(['\r', '\n']) {
        return Err("请在外部 Git 工具中核对上游分支。".into());
    }
    let url = git(root, &["remote", "get-url", "--all", "--", remote])?;
    if !valid_url(&url)
        || url
            != git(
                root,
                &["remote", "get-url", "--push", "--all", "--", remote],
            )?
    {
        return Err("远端地址不受支持、含凭据或推拉目标不同。请在外部 Git 工具中核对。".into());
    }
    state.url = url;
    let tracking = format!("refs/remotes/{remote}/{}", state.target);
    let refs = git(root, &["for-each-ref", "--format=%(refname)", &tracking])?;
    if !state.head.is_empty() && refs.lines().any(|name| name == tracking) {
        let range = format!("{}...{tracking}", state.head);
        let counts = git(root, &["rev-list", "--count", "--left-right", &range, "--"])?;
        let mut nums = counts.split_whitespace().map(str::parse::<usize>);
        state.ahead = nums.next().and_then(|v| v.ok());
        state.behind = nums.next().and_then(|v| v.ok());
    }
    Ok(())
}

// A staged removal can hide an ignored local copy. `commit --only` would
// read that copy (or match a replacement directory), not commit a deletion.
fn deletion_matches_disk(root: &Path, path: &str, code: &str) -> bool {
    !code.contains('D')
        || matches!(root.join(path).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

fn worktree_status(root: &Path) -> Result<GitState> {
    let mut state = GitState::default();
    if !root
        .join(".git")
        .try_exists()
        .map_err(|_| "无法读取 Git 元数据。")?
    {
        return Ok(state);
    }
    let info = git(
        root,
        &["rev-parse", "--show-toplevel", "--absolute-git-dir"],
    )?;
    let mut lines = info.lines();
    let top = Path::new(lines.next().ok_or(UNSUPPORTED)?);
    let meta = Path::new(lines.next().ok_or(UNSUPPORTED)?);
    if top.canonicalize().map_err(|_| UNSUPPORTED)?
        != root.canonicalize().map_err(|_| UNSUPPORTED)?
    {
        return Err("请打开 Git 仓库的工作目录根层，不能操作上级仓库。".into());
    }
    state.initialized = true;
    state.blocked = [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "BISECT_LOG",
    ]
    .iter()
    .any(|name| meta.join(name).exists());
    let text = command(
        root,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--no-renames",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
        &[],
    )?;
    parse_status(&text, &mut state)?;
    Ok(state)
}

// Decorations use only the local worktree. Do not query remotes or compute
// commit eligibility on every refresh. Attachments are not article edits.
pub fn article_changes(root: &Path) -> Result<Vec<Change>> {
    use mycloud::files;
    let mut changes = worktree_status(root)?.changes;
    changes.retain(|change| {
        files::is_article(&change.path) && !change.path.split('/').any(files::hidden_dir)
    });
    Ok(changes)
}

fn status(root: &Path) -> Result<GitState> {
    let mut state = worktree_status(root)?;
    if !state.initialized {
        return Ok(state);
    }
    for change in &mut state.changes {
        change.selectable &= deletion_matches_disk(root, &change.path, &change.code);
    }
    state.remote_issue = relation(root, &mut state).err();
    // An earlier dialog must not commit/push a different branch, remote or HEAD.
    let mut stamp = Sha256::new();
    for value in [
        &state.branch,
        &state.head,
        &state.remote,
        &state.url,
        &state.target,
    ] {
        stamp.update(value.as_bytes());
        stamp.update([0]);
    }
    state.token = format!("{:x}", stamp.finalize());
    Ok(state)
}

fn selected_commit(
    root: &Path,
    state: &GitState,
    files: &[SelectedChange],
    message: &str,
) -> Result<()> {
    if message.trim().is_empty() || message.contains('\0') {
        return Err("请填写提交说明。".into());
    }
    if files.is_empty() {
        return Err("请先选择要提交的文件。".into());
    }
    let selected: HashMap<_, _> = files.iter().map(|f| (&f.path, &f.code)).collect();
    let mut all = Vec::new();
    let mut new = Vec::new();
    let mut count = 0;
    for change in &state.changes {
        let Some(&expected) = selected.get(&change.path) else {
            continue;
        };
        if !change.selectable {
            return Err(EXTERNAL_ONLY.into());
        }
        if expected != &change.code {
            return Err(format!(
                "「{}」的变更类型已改变，请重新核对并勾选。",
                change.path
            ));
        }
        all.extend_from_slice(change.path.as_bytes());
        all.push(0);
        if change.code == "??" {
            new.extend_from_slice(change.path.as_bytes());
            new.push(0);
        }
        count += 1;
    }
    if count != files.len() {
        return Err("所选文件状态已变化，请刷新并重新选择。".into());
    }
    // --only reads selected worktree files, retaining unrelated staged edits.
    // Register just the new paths without staging their contents.
    if !new.is_empty() {
        command(
            root,
            &[
                "add",
                "--intent-to-add",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            &new,
        )?;
    }
    // Recheck after status and any intent-to-add work, right before commit.
    let result = if files
        .iter()
        .all(|f| deletion_matches_disk(root, &f.path, &f.code))
    {
        command(
            root,
            &[
                "commit",
                "--only",
                "--quiet",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
                "-m",
                message.trim(),
            ],
            &all,
        )
    } else {
        Err("无法确认所选文件已从磁盘删除，请使用外部 Git 工具核对。".into())
    };
    result.map(|_| ()).map_err(|err| {
        if new.is_empty() {
            err
        } else {
            format!("{err} 新文件可能已标记为待添加，请核对本地状态。")
        }
    })
}

fn diff(root: &Path, state: &GitState, path: &str) -> Result<String> {
    let file = state.changes.iter().find(|f| f.path == path).ok_or(STALE)?;
    if !file.selectable {
        return Err(EXTERNAL_ONLY.into());
    }
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--no-textconv"];
    if file.code == "??" || state.head.is_empty() {
        args.extend(["--no-index", "--", "/dev/null", path]);
    } else {
        args.extend(["HEAD", "--", path]);
    }
    command(root, &args, &[])
}

fn require_remote(state: &GitState) -> Result<()> {
    if let Some(issue) = &state.remote_issue {
        return Err(issue.clone());
    }
    if state.url.is_empty() || state.target.is_empty() {
        return Err("请先关联远端并检出本地分支。".into());
    }
    Ok(())
}

fn push(root: &Path, state: &GitState) -> Result<()> {
    require_remote(state)?;
    if state.head.is_empty() {
        return Err("请先完成一次本地提交。".into());
    }
    let spec = format!("refs/heads/{}:refs/heads/{}", state.branch, state.target);
    git(
        root,
        &[
            "-c",
            &format!("remote.{}.mirror=false", state.remote),
            "push",
            "--porcelain",
            "--no-force",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--set-upstream",
            "--",
            &state.remote,
            &spec,
        ],
    )?;
    Ok(())
}

fn require_clean_worktree(root: &Path, state: &GitState) -> Result<()> {
    if !state.changes.is_empty() {
        return Err(DIRTY.into());
    }
    // Without a local HEAD, Git's initial checkout can overwrite ignored
    // files even with merge --no-overwrite-ignore.
    if state.head.is_empty() {
        let unreadable = "无法确认工作目录为空，已停止首次拉取。请检查目录权限。";
        for item in fs::read_dir(root).map_err(|_| unreadable)? {
            if item.map_err(|_| unreadable)?.file_name() != ".git" {
                return Err("当前分支尚无提交。为保护本机文件，首次拉取要求目录中只有 .git。请克隆到新目录或使用外部 Git 工具处理。".into());
            }
        }
    }
    Ok(())
}

fn fetch(root: &Path, state: &GitState, pull: bool) -> Result<&'static str> {
    require_remote(state)?;
    if pull {
        require_clean_worktree(root, state)?;
    }
    // Explicit refspec, no implicit rebase, pull configuration, tags or submodules.
    let tracking = format!("refs/remotes/{}/{}", state.remote, state.target);
    let spec = format!("refs/heads/{}:{tracking}", state.target);
    git(
        root,
        &[
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-prune",
            "--refmap=",
            "--",
            &state.remote,
            &spec,
        ],
    )?;
    if !pull {
        return Ok("已检查远端，未改动工作目录。");
    }
    let fresh = status(root)?;
    if state.token != fresh.token {
        return Err(STALE.into());
    }
    if fresh.blocked {
        return Err(BUSY.into());
    }
    require_clean_worktree(root, &fresh)?;
    if fresh.ahead.unwrap_or_default() > 0 && fresh.behind.unwrap_or_default() > 0 {
        return Err("分支已分叉，不能快进。请在外部 Git 工具中处理，工作区未合并。".into());
    }
    if fresh.behind == Some(0) {
        return Ok("当前分支无需拉取。");
    }
    git(
        root,
        &[
            "merge",
            "--ff-only",
            "--no-autostash",
            "--no-overwrite-ignore",
            "--no-edit",
            &tracking,
        ],
    )?;
    Ok("已快进拉取。")
}

pub fn execute(root: &Path, request: GitRequest) -> Result<GitResult> {
    use GitRequest::*;
    let done = |message: &str| {
        Ok(GitResult::Action {
            message: message.into(),
            warning: false,
        })
    };
    let state = status(root)?;
    let token = match &request {
        Status => return Ok(GitResult::Status(Box::new(state))),
        Init => {
            if state.initialized
                || root.join(".git").symlink_metadata().is_ok()
                || (root.join("HEAD").is_file() && root.join("objects").is_dir())
            {
                return Err("该目录已有 Git 元数据，请不要重复初始化。".into());
            }
            git(root, &["init", "--quiet", "--initial-branch=main"])?;
            return done("已在当前目录初始化 Git，尚未提交任何文件。");
        }
        Connect { token, .. }
        | Diff { token, .. }
        | Fetch { token }
        | Commit { token, .. }
        | Push { token }
        | Pull { token } => token,
    };
    if !state.initialized || token != &state.token {
        return Err(STALE.into());
    }
    if let Diff { path, .. } = &request {
        return Ok(GitResult::Diff {
            diff: diff(root, &state, path)?,
        });
    }
    if state.blocked {
        return Err(BUSY.into());
    }
    if state.branch == "(detached)" {
        return Err("HEAD 处于分离状态，请在外部 Git 工具中检出需要的分支。".into());
    }
    match request {
        Connect { url, .. } => {
            if !state.remote.is_empty() || state.remote_issue.is_some() {
                return Err("已有远端配置。若需变更，请使用外部 Git 工具。".into());
            }
            git(root, &["remote", "add", "--", "origin", user_url(&url)?])?;
            done("已关联 origin，尚未上传或拉取内容。")
        }
        Fetch { .. } => done(fetch(root, &state, false)?),
        Pull { .. } => done(fetch(root, &state, true)?),
        Push { .. } => {
            push(root, &state)?;
            done("已推送当前分支。")
        }
        Commit {
            files,
            message,
            push: send,
            ..
        } => {
            if send {
                require_remote(&state)?
            }
            selected_commit(root, &state, &files, &message)?;
            if !send {
                return done("已在本机提交所选文件。");
            }
            // Recheck after commit: a hook or an independent Git program
            // may have changed the branch or its remote in the meantime.
            let published = status(root).and_then(|after| {
                if after.remote != state.remote
                    || after.url != state.url
                    || after.target != state.target
                    || after.branch != state.branch
                    || after.head == state.head
                    || after.blocked
                {
                    return Err(STALE.into());
                }
                push(root, &after)
            });
            match published {
                Ok(()) => done("已在本机提交并推送。"),
                Err(reason) => Ok(GitResult::Action {
                    message: format!(
                        "本地提交已成功，推送未确认。{reason} 核实后只需推送，不要重复提交。"
                    ),
                    warning: true,
                }),
            }
        }
        Status | Init | Diff { .. } => unreachable!(),
    }
}
