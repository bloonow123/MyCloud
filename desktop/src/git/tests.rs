use super::*;
use tempfile::TempDir;

// All child processes here inherit process.rs's file-only protocol and
// isolated local Git config. No actual working repository is touched.
fn identity(dir: &Path) {
    git(dir, &["config", "user.name", "MyCloud Tests"]).unwrap();
    git(dir, &["config", "user.email", "tests@example.invalid"]).unwrap();
}
fn new_repo(dir: &Path) {
    fs::create_dir(dir).unwrap();
    execute(dir, GitRequest::Init).unwrap();
    identity(dir);
}
fn read(dir: &Path) -> GitState {
    let GitResult::Status(v) = execute(dir, GitRequest::Status).unwrap() else {
        panic!()
    };
    *v
}
fn connect(dir: &Path, remote: &Path) {
    execute(
        dir,
        GitRequest::Connect {
            token: read(dir).token,
            url: remote.to_str().unwrap().into(),
        },
    )
    .unwrap();
}
fn commit(dir: &Path, paths: &[&str], push: bool) -> Result<GitResult> {
    let state = read(dir);
    execute(
        dir,
        GitRequest::Commit {
            token: state.token,
            files: paths
                .iter()
                .map(|&path| SelectedChange {
                    path: path.into(),
                    code: state
                        .changes
                        .iter()
                        .find(|f| f.path == path)
                        .map(|f| f.code.clone())
                        .unwrap_or_default(),
                })
                .collect(),
            message: "本地笔记\n第二行".into(),
            push,
        },
    )
}
fn has_warning(result: GitResult) -> bool {
    let GitResult::Action { warning, .. } = result else {
        panic!()
    };
    warning
}
fn pull(dir: &Path) -> Result<GitResult> {
    execute(
        dir,
        GitRequest::Pull {
            token: read(dir).token,
        },
    )
}
fn object(dir: &Path, spec: &str) -> String {
    git(dir, &["show", spec]).unwrap()
}

#[test]
fn article_decorations_exclude_assets_and_do_not_stage_or_init() {
    let tmp = TempDir::new().unwrap();
    assert!(article_changes(tmp.path()).unwrap().is_empty());
    assert!(!tmp.path().join(".git").exists());
    let dir = tmp.path().join("library");
    new_repo(&dir);
    fs::write(dir.join("正文.md"), "原文").unwrap();
    commit(&dir, &["正文.md"], false).unwrap();
    for folder in ["正文.assets", ".mycloud"] {
        fs::create_dir(dir.join(folder)).unwrap();
        fs::write(dir.join(folder).join("说明.md"), "不计入正文").unwrap();
    }
    fs::write(dir.join("正文.assets/图片.png"), "data").unwrap();
    assert!(article_changes(&dir).unwrap().is_empty());
    fs::write(dir.join("正文.md"), "已保存").unwrap();
    fs::write(dir.join("新建.MD"), "新").unwrap();
    let changes = article_changes(&dir).unwrap();
    assert_eq!(changes.len(), 2);
    assert!(
        changes
            .iter()
            .any(|c| c.path == "正文.md" && c.code == ".M")
    );
    assert!(
        changes
            .iter()
            .any(|c| c.path == "新建.MD" && c.code == "??")
    );
    assert!(
        git(&dir, &["diff", "--cached", "--name-only"])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn uses_only_explicit_root_and_checked_literal_paths() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("新 知识库");
    new_repo(&root);
    let inner = root.join("课程");
    fs::create_dir(&inner).unwrap();
    assert!(!read(&inner).initialized);
    assert!(!inner.join(".git").exists());
    assert!(execute(&root, GitRequest::Init).is_err());
    for name in [
        "课程/中文 A.md",
        "课程/中文 B.md",
        "[1].md",
        "1.md",
        "-flag.md",
        "另外.txt",
    ] {
        fs::write(root.join(name), format!("样例 {name}\n")).unwrap();
    }
    git(&root, &["add", "另外.txt"]).unwrap();
    let state = read(&root);
    assert_eq!(state.changes.len(), 6);
    let req = serde_json::json!({"action":"diff","token":state.token,"path":"课程/中文 A.md"});
    let GitResult::Diff { diff } = execute(&root, serde_json::from_value(req).unwrap()).unwrap()
    else {
        panic!()
    };
    assert!(diff.contains("+样例 课程/中文 A.md"));
    assert!(commit(&root, &["课程"], false).is_err());
    assert!(commit(&root, &["../external.md"], false).is_err());
    assert!(commit(&root, &["."], false).is_err());
    assert!(commit(&root, &["[1].md", "1.md", "1.md"], false).is_err());
    assert!(!has_warning(
        commit(&root, &["课程/中文 A.md", "[1].md", "-flag.md"], false).unwrap()
    ));
    let tree = git(&root, &["ls-tree", "-r", "--name-only", "HEAD"]).unwrap();
    assert_eq!(tree.lines().count(), 3);
    assert!(tree.contains("[1].md"));
    assert!(!tree.contains("中文 B"));
    assert_eq!(
        git(&root, &["diff", "--cached", "--name-only"]).unwrap(),
        "另外.txt"
    );
    assert!(
        execute(
            &root,
            GitRequest::Commit {
                token: state.token,
                files: vec![SelectedChange {
                    path: "1.md".into(),
                    code: "??".into()
                }],
                message: "old".into(),
                push: false
            }
        )
        .is_err()
    );

    fs::write(root.join("[1].md"), "改动").unwrap();
    fs::remove_file(root.join("-flag.md")).unwrap();
    let changes = read(&root);
    let GitResult::Diff { diff } = execute(
        &root,
        GitRequest::Diff {
            token: changes.token,
            path: "[1].md".into(),
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(diff.contains("+改动"));
    commit(&root, &["-flag.md", "[1].md"], false).unwrap();
    assert_eq!(object(&root, "HEAD:[1].md"), "改动");
    assert!(git(&root, &["show", "HEAD:-flag.md"]).is_err());

    fs::write(root.join("另外.txt"), "another edit").unwrap();
    let staged = object(&root, ":另外.txt");
    assert!(commit(&root, &["另外.txt"], false).is_err());
    assert_eq!(object(&root, ":另外.txt"), staged);
}

#[test]
fn a_reviewed_modification_cannot_be_committed_as_a_deletion() {
    let tmp = TempDir::new().unwrap();
    let remote = tmp.path().join("backup.git");
    fs::create_dir(&remote).unwrap();
    git(
        &remote,
        &["init", "--bare", "--initial-branch=main", "--quiet"],
    )
    .unwrap();
    let root = tmp.path().join("local");
    new_repo(&root);
    connect(&root, &remote);
    let note = root.join("note.md");
    fs::write(&note, "v1").unwrap();
    assert!(!has_warning(commit(&root, &["note.md"], true).unwrap()));
    fs::write(&note, "v2").unwrap();
    let reviewed = read(&root);
    assert_eq!(reviewed.changes[0].code, ".M");
    let request = || {
        serde_json::from_value(serde_json::json!({
            "action":"commit","token":reviewed.token,"message":"修改文章","push":true,
            "files":[{"path":"note.md","code":".M"}]
        }))
        .unwrap()
    };
    fs::remove_file(&note).unwrap();
    assert!(matches!(execute(&root, request()),Err(e) if e.contains("变更类型")));
    assert_eq!(read(&root).head, reviewed.head);
    assert_eq!(object(&remote, "HEAD:note.md"), "v1");
    // Newer saved text of the same kind is intentional. Unselected files
    // neither invalidate the selection nor enter the commit.
    fs::write(&note, "v3").unwrap();
    fs::write(root.join("other.md"), "other").unwrap();
    assert!(!has_warning(execute(&root, request()).unwrap()));
    assert_eq!(object(&remote, "HEAD:note.md"), "v3");
    assert!(git(&remote, &["show", "HEAD:other.md"]).is_err());
}

#[test]
fn ignored_copy_at_a_staged_deletion_is_never_committed() {
    let tmp = TempDir::new().unwrap();
    let remote = tmp.path().join("backup.git");
    fs::create_dir(&remote).unwrap();
    git(
        &remote,
        &["init", "--bare", "--initial-branch=main", "--quiet"],
    )
    .unwrap();
    let root = tmp.path().join("local");
    new_repo(&root);
    connect(&root, &remote);
    let note = root.join("note.md");
    fs::write(&note, "original").unwrap();
    assert!(!has_warning(commit(&root, &["note.md"], true).unwrap()));
    fs::write(root.join(".gitignore"), "note.md\n").unwrap();
    git(&root, &["rm", "--cached", "--", "note.md"]).unwrap();
    fs::remove_file(&note).unwrap();
    let reviewed = read(&root);
    let deletion = reviewed
        .changes
        .iter()
        .find(|f| f.path == "note.md")
        .unwrap();
    assert_eq!(deletion.code, "D.");
    assert!(deletion.selectable);

    // A restored, ignored copy doesn't add a second status record or change `D.`.
    fs::write(&note, "local only").unwrap();
    let fresh = read(&root);
    let file = fresh.changes.iter().find(|f| f.path == "note.md").unwrap();
    assert_eq!(file.code, deletion.code);
    assert!(!file.selectable);
    let request = serde_json::json!({
        "action":"commit","token":reviewed.token,"message":"停止跟踪","push":true,
        "files":[{"path":"note.md","code":"D."},{"path":".gitignore","code":"??"}]
    });
    assert!(
        matches!(execute(&root, serde_json::from_value(request).unwrap()), Err(e) if e.contains("外部 Git"))
    );
    // The same copy could appear after execute() refreshed the status.
    let selected = [SelectedChange {
        path: deletion.path.clone(),
        code: deletion.code.clone(),
    }];
    assert!(selected_commit(&root, &reviewed, &selected, "停止跟踪").is_err());
    assert_eq!(read(&root).head, reviewed.head);
    assert_eq!(object(&remote, "HEAD:note.md"), "original");
    assert_eq!(fs::read_to_string(&note).unwrap(), "local only");

    fs::rename(&note, tmp.path().join("saved.md")).unwrap();
    assert!(!has_warning(
        commit(&root, &["note.md", ".gitignore"], true).unwrap()
    ));
    assert!(git(&remote, &["show", "HEAD:note.md"]).is_err());
    assert_eq!(object(&remote, "HEAD:.gitignore"), "note.md");
}

#[test]
fn empty_clone_is_valid_but_a_dangling_remote_head_does_not_open_as_empty() {
    let tmp = TempDir::new().unwrap();
    let remote = tmp.path().join("backup.git");
    fs::create_dir(&remote).unwrap();
    git(
        &remote,
        &["init", "--bare", "--initial-branch=master", "--quiet"],
    )
    .unwrap();
    let url = remote.to_str().unwrap();
    let empty = clone_repository(tmp.path(), url, "empty").unwrap();
    assert!(read(&empty).head.is_empty());
    let root = tmp.path().join("local");
    new_repo(&root);
    connect(&root, &remote);
    fs::write(root.join("note.md"), "正文").unwrap();
    assert!(!has_warning(commit(&root, &["note.md"], true).unwrap()));
    let error = clone_repository(tmp.path(), url, "另一台").unwrap_err();
    assert!(error.contains("另一台") && error.contains("检出"));
    let retained = tmp.path().join("另一台");
    assert_eq!(object(&retained, "origin/main:note.md"), "正文");
    assert!(!retained.join("note.md").exists());
}

#[test]
fn init_connect_push_clone_fetch_fast_forward_and_reject_divergence() {
    let tmp = TempDir::new().unwrap();
    let bare = tmp.path().join("remote repo.git");
    fs::create_dir(&bare).unwrap();
    git(
        &bare,
        &["init", "--bare", "--initial-branch=main", "--quiet"],
    )
    .unwrap();
    let a = tmp.path().join("甲");
    new_repo(&a);
    connect(&a, &bare);
    assert_eq!(read(&a).remote, "origin");
    fs::write(a.join("note.md"), "v1").unwrap();
    fs::create_dir(a.join("note.assets")).unwrap();
    fs::create_dir(a.join(".mycloud")).unwrap();
    let asset = [137, 80, 78, 71, 13, 10, 26, 10, 0];
    let todo = r#"["还需整理"]"#;
    fs::write(a.join("note.assets/数轴.png"), asset).unwrap();
    fs::write(a.join(".mycloud/todos.json"), todo).unwrap();
    let files = ["note.md", "note.assets/数轴.png", ".mycloud/todos.json"];
    assert!(!has_warning(commit(&a, &files, true).unwrap()));
    let b = clone_repository(tmp.path(), bare.to_str().unwrap(), "第二台").unwrap();
    assert_eq!(fs::read(b.join("note.assets/数轴.png")).unwrap(), asset);
    assert_eq!(
        fs::read_to_string(b.join(".mycloud/todos.json")).unwrap(),
        todo
    );
    identity(&b);
    assert_eq!(fs::read_to_string(b.join("note.md")).unwrap(), "v1");

    fs::write(a.join("note.md"), "v2").unwrap();
    commit(&a, &["note.md"], false).unwrap();
    assert_eq!(read(&a).ahead, Some(1));
    execute(
        &a,
        GitRequest::Push {
            token: read(&a).token,
        },
    )
    .unwrap();
    execute(
        &b,
        GitRequest::Fetch {
            token: read(&b).token,
        },
    )
    .unwrap();
    assert_eq!(read(&b).behind, Some(1));
    assert_eq!(fs::read_to_string(b.join("note.md")).unwrap(), "v1");
    fs::write(b.join("个人资料.txt"), "不可覆盖").unwrap();
    assert!(matches!(pull(&b),Err(reason) if reason==DIRTY));
    fs::remove_file(b.join("个人资料.txt")).unwrap();
    pull(&b).unwrap();
    assert_eq!(fs::read_to_string(b.join("note.md")).unwrap(), "v2");

    fs::write(a.join("note.md"), "a3").unwrap();
    assert!(!has_warning(commit(&a, &["note.md"], true).unwrap()));
    fs::write(b.join("note.md"), "b3").unwrap();
    let result = commit(&b, &["note.md"], true).unwrap();
    assert!(has_warning(result));
    assert_eq!(object(&b, "HEAD:note.md"), "b3");
    let local = read(&b).head;
    assert!(matches!(pull(&b),Err(reason) if reason.contains("分叉")));
    let fresh = read(&b);
    assert_eq!(fresh.head, local);
    assert_eq!(fresh.behind, Some(1));
    assert_eq!(fresh.ahead, Some(1));
    assert_eq!(object(&bare, "HEAD:note.md"), "a3");
    assert_eq!(fs::read_to_string(b.join("note.md")).unwrap(), "b3");
}

#[test]
fn first_pull_requires_an_empty_worktree_even_when_git_reports_clean() {
    let tmp = TempDir::new().unwrap();
    let bare = tmp.path().join("origin.git");
    fs::create_dir(&bare).unwrap();
    git(
        &bare,
        &["init", "--bare", "--initial-branch=main", "--quiet"],
    )
    .unwrap();
    let a = tmp.path().join("a");
    new_repo(&a);
    connect(&a, &bare);
    fs::write(a.join("note.md"), "remote").unwrap();
    assert!(!has_warning(commit(&a, &["note.md"], true).unwrap()));

    let b = tmp.path().join("b");
    new_repo(&b);
    connect(&b, &bare);
    fs::create_dir_all(b.join(".git/info")).unwrap();
    fs::write(b.join(".git/info/exclude"), "note.md\n").unwrap();
    let note = b.join("note.md");
    fs::write(&note, "local only").unwrap();
    let state = read(&b);
    assert!(state.head.is_empty() && state.changes.is_empty());
    execute(&b, GitRequest::Fetch { token: state.token }).unwrap();
    assert!(matches!(pull(&b), Err(e) if e.contains("首次拉取")));
    assert!(read(&b).head.is_empty());
    assert_eq!(fs::read_to_string(&note).unwrap(), "local only");

    fs::rename(&note, tmp.path().join("saved.md")).unwrap();
    pull(&b).unwrap();
    assert_eq!(read(&b).head, read(&a).head);
    assert_eq!(fs::read_to_string(&note).unwrap(), "remote");
}

#[test]
fn ignored_local_file_is_not_replaced_by_pull() {
    let tmp = TempDir::new().unwrap();
    let bare = tmp.path().join("origin.git");
    fs::create_dir(&bare).unwrap();
    git(
        &bare,
        &["init", "--bare", "--initial-branch=main", "--quiet"],
    )
    .unwrap();
    let a = tmp.path().join("a");
    new_repo(&a);
    connect(&a, &bare);
    fs::write(a.join(".gitignore"), "private.txt\n").unwrap();
    commit(&a, &[".gitignore"], true).unwrap();
    let b = clone_repository(tmp.path(), bare.to_str().unwrap(), "b").unwrap();
    fs::write(b.join("private.txt"), "unsynced").unwrap();
    assert!(read(&b).changes.is_empty());
    fs::write(a.join("private.txt"), "remote").unwrap();
    git(&a, &["add", "--force", "private.txt"]).unwrap();
    commit(&a, &["private.txt"], true).unwrap();
    assert!(pull(&b).is_err());
    assert_eq!(
        fs::read_to_string(b.join("private.txt")).unwrap(),
        "unsynced"
    );
}

#[test]
fn avoids_conflicts_and_unsafe_remotes() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("notes");
    new_repo(&root);
    let protected = root.join("note.md");
    fs::write(&protected, "original").unwrap();
    commit(&root, &["note.md"], false).unwrap();
    let old = read(&root);
    fs::write(root.join(".git/MERGE_HEAD"), format!("{}\n", old.head)).unwrap();
    fs::write(&protected, "new").unwrap();
    assert!(read(&root).blocked);
    assert!(matches!(commit(&root,&["note.md"],false),Err(reason) if reason==BUSY));
    assert_eq!(object(&root, "HEAD:note.md"), "original");
    fs::remove_file(root.join(".git/MERGE_HEAD")).unwrap();
    let invalid = "https://user:secret@example.invalid/a";
    for url in [
        invalid,
        "-c bad",
        "ext::command",
        "https://a/b?token=secret",
    ] {
        assert!(!valid_url(url));
    }
    assert!(valid_url("git@example.invalid:org/repo.git"));
    assert!(valid_url("ssh://git@example.invalid:2222/org/repo.git"));
    for bad in [
        "", "..", ".git", "/", "../notes", "x\\y", "x.", "CON", "prn.md", "notes",
    ] {
        assert!(clone_repository(tmp.path(), root.to_str().unwrap(), bad).is_err());
    }
    let token = read(&root).token;
    assert!(
        execute(
            &root,
            GitRequest::Connect {
                token,
                url: invalid.into()
            }
        )
        .is_err()
    );
    git(&root, &["remote", "add", "origin", invalid]).unwrap();
    let state = read(&root);
    assert!(state.remote_issue.is_some());
    assert!(!serde_json::to_string(&state).unwrap().contains("secret"));
    assert!(execute(&root, GitRequest::Fetch { token: state.token }).is_err());
}
