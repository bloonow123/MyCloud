use super::*;
use crate::Action;
use tempfile::tempdir;
use uuid::Uuid;

pub(super) struct Device {
    pub(super) app: Desktop,
    pub(super) home: PathBuf,
    incoming: Option<Incoming>,
}
impl Device {
    pub(super) fn new(path: &Path) -> Checked<Self> {
        fs::create_dir(path)?;
        let home = folder(path, "settings")?;
        Ok(Self {
            app: Desktop::default(),
            home,
            incoming: None,
        })
    }
    pub(super) fn id(&self) -> Option<String> {
        self.app.active().unwrap().as_ref().map(|w| w.id.clone())
    }
    pub(super) fn open_scratch(&self, root: &Path) -> Checked<()> {
        drop(Workspace::with_scratch(root, &[])?);
        self.app.select(None, Action::Open, root)?;
        Ok(())
    }
    pub(super) fn command(&mut self, mut fields: Value, folders: &[&Path]) -> Checked<Value> {
        let paths = std::cell::RefCell::new(folders.iter());
        fields["library"] = json!(self.id());
        execute(
            &self.app,
            &mut self.incoming,
            Some(&self.home),
            serde_json::from_value(fields)?,
            |_| Ok(paths.borrow_mut().next().map(|p| p.to_path_buf())),
        )
    }
    pub(super) fn action(&mut self, action: &str) -> Checked<Value> {
        self.command(json!({"action":action}), &[])
    }
    pub(super) fn edit(&self, key: u128, text: &str) -> Checked<()> {
        current(&self.app, self.id().as_deref(), |ws| {
            let rev = ws.pages()?[0].revision;
            ws.save(serde_json::from_value(
                json!({"library":ws.id,"id":"scratch","base":rev,
                "requestId":Uuid::from_u128(key).to_string(),"text":text,"assets":[]}),
            )?)
            .unwrap();
            Ok(())
        })
    }
    fn text(&self) -> Checked<String> {
        current(&self.app, self.id().as_deref(), |ws| {
            Ok(store::document(ws, "scratch")?.1)
        })
    }
    pub(super) fn receive(&mut self) -> Checked<Value> {
        let reply = self.action("sync")?;
        assert!(reply["incoming"].is_string(), "{reply}");
        self.command(json!({"action":"apply","commit":reply["incoming"],"token":reply["preview"]["token"],"mode":"remote"}), &[])
    }
    fn capture(&self) -> Checked<Backup> {
        current(&self.app, self.id().as_deref(), |ws| {
            Backup::capture(ws, &Config::read(ws, &self.home)?.lineage, timestamp(ws)?)
        })
    }
}

fn pair(dir: &Path) -> Checked<(Device, Device)> {
    let mut a = Device::new(&dir.join("A"))?;
    a.open_scratch(&folder(dir, "初始工作区")?)?;
    a.edit(1, "独立测试正文\r\n")?;
    let b = publish_and_join(dir, &mut a)?;
    assert_eq!(a.text()?, b.text()?);
    Ok((a, b))
}

pub(super) fn publish_and_join(dir: &Path, a: &mut Device) -> Checked<Device> {
    let repo = folder(dir, "test.git")?;
    Station::new(&repo, repo.to_str().unwrap(), "knowledge")?;
    let mut b = Device::new(&dir.join("B"))?;
    a.command(
        json!({"action":"connect","repo":repo,"branch":"knowledge"}),
        &[],
    )?;
    let first = a.action("sync")?;
    assert!(first["status"]["base"].is_string());
    let join = b.command(
        json!({"action":"join","repo":repo,"branch":"knowledge"}),
        &[dir],
    )?;
    assert_eq!(first["status"]["base"], join["status"]["base"]);
    assert_ne!(a.id(), b.id());
    Ok(b)
}

#[test]
fn empty_library_survives_local_restore_and_git_before_the_first_page() -> Checked<()> {
    let root = tempdir()?;
    let dir = root.path();
    let mut a = Device::new(&dir.join("A"))?;
    let library = a.app.select(None, Action::Create, &folder(dir, "新库")?)?;
    assert!(library.pages.is_empty());
    a.action("backup")?;
    let snapshot = dir.join("新库.backups").read_dir()?.next().unwrap()?.path();
    let destination = folder(dir, "恢复")?;
    a.command(json!({"action":"restore"}), &[&snapshot, &destination])?;
    let restored = Workspace::open(&destination.read_dir()?.next().unwrap()?.path(), None)?;
    assert!(restored.pages()?.is_empty());
    assert_ne!(restored.id, library.id);

    let mut b = publish_and_join(dir, &mut a)?;
    current(&b.app, b.id().as_deref(), |ws| {
        assert!(ws.pages()?.is_empty());
        ws.change_tree(serde_json::from_value(json!({
            "library":ws.id, "action":"create", "base":ws.tree_version()?,
            "requestId":Uuid::from_u128(1).to_string(), "parent":null, "title":"第一篇"
        }))?)
        .unwrap();
        Ok(())
    })?;
    b.action("sync")?;
    a.receive()?;
    current(&a.app, Some(&library.id), |ws| {
        let pages = ws.pages()?;
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].title, "第一篇");
        assert_eq!(pages[0].position, 1);
        Ok(())
    })
}

#[test]
fn replaced_data_branch_stops_sync_but_keeps_the_new_history_readable() -> Checked<()> {
    let root = tempdir()?;
    let (mut a, b) = pair(root.path())?;
    let base = a.action("status")?["status"]["base"].clone();
    a.edit(2, "本机尚未上传")?;

    // Recreate a branch with an unrelated root at the exact same destination.
    let repo = root.path().join("test.git");
    fs::rename(&repo, root.path().join("original.git"))?;
    fs::create_dir(&repo)?;
    let url = repo.to_str().unwrap();
    Station::new(&repo, url, "knowledge")?;
    b.edit(3, "新历史")?;
    let snapshot = b.capture()?;
    snapshot.sync_and_verify()?;
    let remote = Remote::open(&b.home, url, "knowledge")?;
    let head = remote.git.prepare(snapshot.temp.path(), None)?;
    remote.git.push(&head, None)?;

    let reply = a.action("sync")?;
    assert_eq!(reply["conflict"], true);
    assert_eq!(reply["status"]["base"], base);
    assert_eq!(a.text()?, "本机尚未上传");
    assert_eq!(a.action("history")?["history"], json!([head]));
    assert_eq!(remote.git.head()?, Some(head));
    Ok(())
}

#[test]
fn observed_update_survives_reopen_and_cannot_be_hidden_by_a_rewind_or_fork() -> Checked<()> {
    let root = tempdir()?;
    let (mut a, mut b) = pair(root.path())?;
    let repo = root.path().join("test.git");
    let url = repo.to_str().unwrap();
    let remote = Station::new(&repo, url, "knowledge")?;
    let base = remote.head()?.unwrap();
    a.edit(2, "待接收的云端版本")?;
    a.action("sync")?;
    let seen = remote.head()?.unwrap();
    assert_eq!(b.action("check")?["incoming"], seen);
    b.edit(3, "稍后处理期间的本机修改")?;
    b.incoming = None;
    let path = b.app.active()?.take().unwrap().root.clone();
    b.app.select(None, Action::Open, &path)?;

    remote.reset_test_branch(&seen, &base)?;
    assert_eq!(b.action("history")?["history"], json!([base]));
    let parent = folder(root.path(), "独立恢复")?;
    b.command(json!({"action":"recover","commit":base}), &[&parent])?;
    for action in ["check", "sync"] {
        let reply = b.action(action)?;
        assert_eq!(reply["conflict"], true, "{reply}");
        assert_eq!(reply["status"]["base"], base);
        assert_eq!(remote.head()?.as_deref(), Some(base.as_str()));
    }

    // A sibling is newer than the common base but omits the observed update.
    let snapshot = b.capture()?;
    snapshot.sync_and_verify()?;
    let fork = remote.prepare(snapshot.temp.path(), Some(&base))?;
    remote.reset_test_branch(&base, &fork)?;
    assert_eq!(b.action("history")?["history"][0], fork);
    assert_eq!(b.action("sync")?["conflict"], true);
    assert_eq!(b.action("status")?["status"]["base"], base);
    assert_eq!(b.text()?, "稍后处理期间的本机修改");

    remote.reset_test_branch(&fork, &seen)?;
    assert_eq!(b.action("check")?["incoming"], seen);
    assert_eq!(b.action("status")?["status"]["base"], base);
    Ok(())
}

#[test]
fn another_join_can_invalidate_a_review_even_if_the_branch_returns_to_its_head() -> Checked<()> {
    let root = tempdir()?;
    let (mut a, mut b) = pair(root.path())?;
    let repo = root.path().join("test.git");
    let remote = Station::new(&repo, repo.to_str().unwrap(), "knowledge")?;
    a.edit(2, "第一次更新")?;
    a.action("sync")?;
    let review = b.action("check")?;
    let first = review["incoming"].as_str().unwrap();

    a.edit(3, "第二次更新")?;
    a.action("sync")?;
    let latest = remote.head()?.unwrap();
    let mut window = Device {
        app: Desktop::default(),
        home: b.home.clone(),
        incoming: None,
    };
    let join = json!({"action":"join","repo":repo,"branch":"knowledge"});
    window.command(join.clone(), &[root.path()])?;
    assert_eq!(window.text()?, "第二次更新");
    remote.reset_test_branch(&latest, first)?;
    let apply =
        json!({"action":"apply","mode":"remote","commit":first,"token":review["preview"]["token"]});
    assert!(b.command(apply, &[]).is_err());
    assert!(b.command(join, &[root.path()]).is_err());
    assert_eq!(b.text()?, "独立测试正文\r\n");
    assert_eq!(b.action("backups")?["backups"], json!([]));

    remote.reset_test_branch(first, &latest)?;
    b.receive()?;
    assert_eq!(b.text()?, "第二次更新");
    Ok(())
}

#[test]
fn two_devices_fast_forward_then_diverge_without_overwriting() -> Checked<()> {
    let root = tempdir()?;
    let (mut a, mut b) = pair(root.path())?;
    let first = a.action("status")?["status"]["base"].clone();
    let original = b.id();
    a.edit(2, "在公司增加🙂")?;
    a.action("sync")?;
    let response = b.receive()?;
    assert_eq!(original, b.id());
    assert!(response["status"]["lastBackup"].is_string());
    assert_eq!(b.text()?, "在公司增加🙂");
    b.edit(3, "晚上在家修改")?;
    b.action("sync")?;
    a.receive()?;
    assert_eq!(a.text()?, "晚上在家修改");
    assert_eq!(a.action("history")?["history"].as_array().unwrap().len(), 3);
    let parent = folder(root.path(), "恢复演练")?;
    a.command(json!({"action":"recover","commit":first}), &[&parent])?;
    let copy = Workspace::open(&parent.read_dir()?.next().unwrap()?.path(), None)?;
    assert_eq!(store::document(&copy, "scratch")?.1, "独立测试正文\r\n");
    assert_ne!(Some(copy.id.clone()), a.id());
    assert!(!Config::read(&copy, &a.home)?.enabled);
    a.edit(4, "A 离线修改")?;
    b.edit(5, "B 离线修改")?;
    a.action("sync")?;
    assert_eq!(b.action("sync")?["preview"]["diverged"], true);
    assert_eq!(a.text()?, "A 离线修改");
    assert_eq!(b.text()?, "B 离线修改");
    assert_eq!(a.action("history")?["history"].as_array().unwrap().len(), 4);
    Ok(())
}

fn read_for(device: &Device, key: u128, time: i64) -> Checked<()> {
    let action = json!({"kind":"page","id":"scratch","source":Uuid::from_u128(key).to_string(),"sequence":1,"elapsedMs":time});
    current(&device.app, device.id().as_deref(), |ws| {
        crate::discovery::visit(ws, "visit", &action)?;
        Ok(())
    })
}

#[test]
fn local_visits_do_not_conflict_with_remote_writing_or_repeat_after_sync() -> Checked<()> {
    let dir = tempdir()?;
    let (mut a, mut b) = pair(dir.path())?;
    read_for(&a, 11, 2500)?;
    read_for(&b, 12, 1500)?;
    a.edit(2, "编辑与阅读分开")?;
    a.action("sync")?;
    assert_eq!(b.receive()?["changed"], false);
    b.action("sync")?;
    a.action("sync")?;
    for device in [&mut a, &mut b] {
        device.action("sync")?;
        let active = device.app.active()?;
        let ws = active.as_ref().unwrap();
        assert_eq!(
            ws.db
                .query_row("SELECT sum(duration_ms) FROM visits", [], |r| r
                    .get::<_, i64>(0))?,
            2500
        );
    }
    assert_eq!(a.action("history")?["history"].as_array().unwrap().len(), 2);
    Ok(())
}

#[test]
fn enabling_sync_requires_local_approval_and_equivalent_urls_preserve_baseline() -> Checked<()> {
    let home = tempdir()?;
    let untrusted = tempdir()?;
    let local = tempdir()?;
    let ws = Workspace::create(local.path())?;
    for ambiguous in [
        "owner/notes.git.git",
        "https://github.com/owner/notes.Git.git",
        "OWNER/Notes.GIT.GIT",
    ] {
        assert!(station::repository(ambiguous).is_err());
    }
    let repo = station::repository("https://github.com/SomeOwner/MyCloud.git")?;
    assert_eq!(repo, station::repository("someowner/mycloud.GIT")?);
    configure(&ws, home.path(), &repo, "knowledge")?;
    let snapshot = tempdir()?;
    let info = archive::export(&ws, snapshot.path(), &ws.id)?;
    Checkpoint::new("a".repeat(40), &info).confirm(&ws.db)?;
    assert!(!Config::read(&ws, untrusted.path())?.enabled);
    configure(
        &ws,
        home.path(),
        &station::repository("someowner/mycloud")?,
        "knowledge",
    )?;
    assert_eq!(
        Config::read(&ws, home.path())?.head(),
        Some("a".repeat(40).as_str())
    );
    Ok(())
}

#[test]
fn switching_to_an_occupied_or_unreachable_branch_retains_the_original_baseline() -> Checked<()> {
    let root = tempdir()?;
    let (mut a, mut b) = pair(root.path())?;
    let old = a.action("disable")?["status"].clone();
    a.edit(2, "未发送的新稿")?;
    let other = folder(root.path(), "other")?;
    let _ = pair(&other)?;
    for repo in [other.join("test.git"), root.path().join("missing.git")] {
        assert!(
            a.command(
                json!({"action":"connect","repo":repo,"branch":"knowledge"}),
                &[]
            )
            .is_err()
        );
        assert_eq!(a.action("status")?["status"], old);
    }
    a.command(
        json!({"action":"connect","repo":old["repo"],"branch":old["branch"]}),
        &[],
    )?;
    a.action("sync")?;
    b.receive()?;
    assert_eq!(b.text()?, "未发送的新稿");
    Ok(())
}

#[test]
fn switching_keeps_the_prepared_commit_until_a_competing_branch_is_proven() -> Checked<()> {
    fn pending_commit(device: &Device) -> Checked<String> {
        current(&device.app, device.id().as_deref(), |ws| {
            let raw: String = ws
                .db
                .query_row("SELECT outgoing FROM vault", [], |r| r.get(0))?;
            Ok(serde_json::from_str::<Outgoing>(&raw)?.batch.head)
        })
    }
    let root = tempdir()?;
    let (mut a, mut b) = pair(root.path())?;
    let repo = root.path().join("test.git");
    let old = a.action("disable")?["status"].clone();
    let original = json!({"action":"connect","repo":repo,"branch":"knowledge"});
    let switch = json!({"action":"connect","repo":repo,"branch":"new"});
    a.edit(2, "A 的新稿")?;
    let prepared = a.command(switch.clone(), &[])?["status"].clone();
    assert_eq!(prepared["pending"], true);
    assert_eq!(prepared["base"], Value::Null);
    let frozen = pending_commit(&a)?;
    let path = a.app.active()?.take().unwrap().root.clone();
    a.app.select(None, Action::Open, &path)?;
    let missing = root.path().join("missing.git");
    fs::rename(&repo, &missing)?;
    assert!(a.action("sync").is_err());
    assert_eq!(a.action("status")?["status"], prepared);
    a.action("disable")?;
    assert!(a.command(original.clone(), &[]).is_err());
    fs::rename(&missing, &repo)?;
    a.command(switch.clone(), &[])?;
    assert_eq!(pending_commit(&a)?, frozen);
    b.action("disable")?;
    b.edit(3, "B 的新稿")?;
    b.command(switch, &[])?;
    let winner = pending_commit(&b)?;
    let new = b.action("sync")?["status"].clone();
    assert_eq!(new["base"], winner);
    assert_eq!(new["pending"], false);
    let conflict = a.action("sync")?;
    assert_eq!(conflict["conflict"], true);
    assert_eq!(conflict["status"], old);
    assert_eq!(a.text()?, "A 的新稿");
    a.command(original, &[])?;
    a.action("sync")?;
    assert_eq!(a.action("history")?["history"].as_array().unwrap().len(), 2);
    assert_eq!(b.action("history")?["history"], json!([new["base"]]));
    Ok(())
}

#[test]
fn reading_alone_does_not_upload_or_trigger_an_automatic_backup() -> Checked<()> {
    let dir = tempdir()?;
    let (mut a, mut b) = pair(dir.path())?;
    a.command(json!({"action":"automatic","enabled":true}), &[])?;
    a.action("backup")?;
    read_for(&a, 1, 1500)?;
    assert!(a.action("autoBackup")?["backedUp"].is_null());
    a.action("sync")?;
    assert!(b.action("check")?["incoming"].is_null());
    assert_eq!(a.action("history")?["history"].as_array().unwrap().len(), 1);
    Ok(())
}

#[test]
fn editing_during_fetch_keeps_new_input_and_offline_save_is_independent() -> Checked<()> {
    let root = tempdir()?;
    let (mut a, mut b) = pair(root.path())?;
    a.edit(2, "A 新内容")?;
    a.action("sync")?;
    let remote = b.action("sync")?;
    b.edit(3, "B 接收前又保存了")?;
    assert!(
        b.command(json!({"action":"apply","commit":remote["incoming"],"mode":"remote","token":remote["preview"]["token"]}), &[])
            .is_err()
    );
    assert_eq!(b.text()?, "B 接收前又保存了");
    assert_eq!(b.action("sync")?["preview"]["diverged"], true);
    fs::rename(root.path().join("test.git"), root.path().join("gone.git"))?;
    assert!(a.action("sync").is_err());
    a.edit(4, "离线保存")?;
    assert_eq!(a.text()?, "离线保存");
    a.action("disable")?;
    assert!(a.action("sync").is_err());
    Ok(())
}

#[test]
fn lost_push_receipt_acknowledges_only_the_frozen_snapshot() -> Checked<()> {
    let root = tempdir()?;
    let (mut a, mut b) = pair(root.path())?;
    let id = a.id().unwrap();
    a.edit(2, "已发送")?;
    let (config, dir, info) = current(&a.app, Some(&id), |ws| {
        let config = Config::read(ws, &a.home)?;
        let dir = tempdir()?;
        let info = archive::export(ws, dir.path(), &config.lineage)?;
        Ok((config, dir, info))
    })?;
    let remote = Remote::open(&a.home, &config.repo, &config.branch)?;
    let head = remote.git.prepare(dir.path(), config.head())?;
    let sent = Outgoing {
        batch: Checkpoint::new(head, &info),
        previous: None,
    };
    current(&a.app, Some(&id), |ws| {
        ws.db.execute(
            "UPDATE vault SET outgoing=?",
            [serde_json::to_string(&sent)?],
        )?;
        Ok(())
    })?;
    remote.git.push(&sent.batch.head, config.head())?;
    drop(remote);
    a.edit(3, "推送过程中又保存了")?;
    let path = a.app.active()?.take().unwrap().root.clone();
    a.app.select(None, Action::Open, &path)?;
    assert_eq!(a.action("status")?["status"]["pending"], true);
    let checked = a.action("check")?;
    assert_eq!(checked["status"]["base"], sent.batch.head);
    assert_eq!(checked["changed"], true);
    // The second installation starts sharing A's cache with its own older
    // comparison base. It must see the confirmation before A's next upload.
    b.home = a.home.clone();
    b.command(
        json!({"action":"connect","repo":config.repo,"branch":config.branch}),
        &[],
    )?;
    let server = Station::new(Path::new(&config.repo), &config.repo, &config.branch)?;
    let base = config.head().unwrap();
    server.reset_test_branch(&sent.batch.head, base)?;
    assert_eq!(b.action("check")?["conflict"], true);
    server.reset_test_branch(base, &sent.batch.head)?;
    assert_eq!(a.action("sync")?["status"]["pending"], false);
    let history = b.action("history")?;
    assert_eq!(history["history"][1], sent.batch.head);
    assert_eq!(history["history"].as_array().unwrap().len(), 3);
    b.receive()?;
    assert_eq!(b.text()?, "推送过程中又保存了");
    Ok(())
}

#[test]
fn saves_during_backup_remain_due_and_switching_prevents_publication() -> Checked<()> {
    let root = tempdir()?;
    let mut device = Device::new(&root.path().join("settings"))?;
    let original = folder(root.path(), "原库")?;
    device.open_scratch(&original)?;
    let id = device.id();
    device.command(json!({"action":"automatic","enabled":true}), &[])?;
    device.edit(1, "备份时的文字")?;
    let pending = device.capture()?;
    // The command has released Desktop's lock before syncing these files.
    device.edit(2, "后续输入")?;
    pending.sync_and_verify()?;
    current(&device.app, id.as_deref(), |ws| {
        pending.publish(ws, Kind::Manual)
    })?;
    let parent = root.path().join("原库.backups");
    let snapshot = parent.read_dir()?.next().unwrap()?.path();
    assert_eq!(
        store::document_at(&archive::verified(&snapshot)?.0, "scratch")?.1,
        "备份时的文字"
    );
    assert_eq!(device.text()?, "后续输入");
    assert_eq!(device.action("autoBackup")?["backedUp"], true);
    assert_eq!(device.action("autoBackup")?["backedUp"], Value::Null);
    let recorded = device.action("status")?["status"]["lastBackup"].clone();

    let pending = device.capture()?;
    device.app.select(
        id.as_deref(),
        Action::Create,
        &folder(root.path(), "另一个库")?,
    )?;
    pending.sync_and_verify()?;
    assert!(
        current(&device.app, id.as_deref(), |ws| pending
            .publish(ws, Kind::Manual))
        .is_err()
    );
    assert_eq!(
        device.action("status")?["status"]["lastBackup"],
        Value::Null
    );
    assert!(!root.path().join("另一个库.backups").exists());
    assert_eq!(parent.read_dir()?.count(), 2);
    device
        .app
        .select(device.id().as_deref(), Action::Open, &original)?;
    assert_eq!(device.action("status")?["status"]["lastBackup"], recorded);
    Ok(())
}

#[test]
fn damaged_or_aliased_staged_files_do_not_advance_backup_state() -> Checked<()> {
    let root = tempdir()?;
    let mut device = Device::new(&root.path().join("settings"))?;
    device.open_scratch(&folder(root.path(), "原库")?)?;
    device.command(json!({"action":"automatic","enabled":true}), &[])?;
    device.edit(1, "第一版")?;
    let first = device.action("backup")?["status"]["lastBackup"].clone();
    device.edit(2, "新版")?;
    let other = root.path().join("库外文件");
    fs::write(&other, "新版")?;
    for aliased in [false, true] {
        let pending = device.capture()?;
        let staged = pending.temp.path().join("mycloud.sqlite3");
        if aliased {
            fs::remove_file(&staged)?;
            fs::hard_link(&other, staged)?;
        } else {
            fs::write(staged, "第三份内容")?;
        }
        assert!(pending.sync_and_verify().is_err());
        drop(pending);
        assert_eq!(fs::read_to_string(&other)?, "新版");
        assert_eq!(device.action("status")?["status"]["lastBackup"], first);
        assert_eq!(root.path().join("原库.backups").read_dir()?.count(), 1);
    }
    assert_eq!(device.action("autoBackup")?["backedUp"], true);
    Ok(())
}

#[test]
fn snapshots_are_isolated_and_never_reenable_a_restored_device() -> Checked<()> {
    let root = tempdir()?;
    let mut app = Device::new(&root.path().join("local"))?;
    app.open_scratch(&folder(root.path(), "本机")?)?;
    app.edit(1, "只在本地")?;
    assert_eq!(app.action("status")?["status"]["enabled"], false);
    assert_eq!(
        app.action("autoBackup")?["status"]["lastBackup"],
        Value::Null
    );
    app.command(json!({"action":"automatic","enabled":true}), &[])?;
    assert_eq!(app.action("autoBackup")?["backedUp"], true);
    assert!(app.action("autoBackup")?["backedUp"].is_null());
    let parent = root.path().join("本机.backups");
    assert_eq!(parent.read_dir()?.count(), 1);
    let snapshot = parent.read_dir()?.next().unwrap()?.path();
    app.edit(2, "后来的输入")?;
    app.command(json!({"action":"verify"}), &[&snapshot])?;
    let out = folder(root.path(), "恢复")?;
    assert_eq!(app.action("restore")?["cancelled"], true);
    app.command(json!({"action":"restore"}), &[&snapshot, &out])?;
    let copy = Workspace::open(&out.read_dir()?.next().unwrap()?.path(), None)?;
    assert_eq!(store::document(&copy, "scratch")?.1, "只在本地");
    assert_eq!(app.text()?, "后来的输入");
    assert_eq!(status(&copy, Some(&app.home))?["automatic"], false);
    Ok(())
}

#[test]
fn export_is_an_independent_readable_tree_and_omits_recycled_content() -> Checked<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempdir()?;
    let mut device = Device::new(&dir.path().join("device"))?;
    let live = folder(dir.path(), "work")?;
    device.open_scratch(&live)?;
    let parent = folder(dir.path(), "reading")?;
    assert!(device.action("export")?["cancelled"].as_bool().unwrap());
    assert!(
        device
            .command(json!({"action":"export"}), &[&live])
            .is_err()
    );
    let raw = b"GIF89a-export";
    let image = format!("{}.gif", digest(raw));
    let key = |n| Uuid::from_u128(n).to_string();
    current(&device.app, device.id().as_deref(), |ws| {
        for (base, title) in [(1, "a/b"), (2, "a:b"), (3, "NUL"), (4, "回收页")] {
            ws.change_tree(serde_json::from_value(
                json!({"library":ws.id,"action":"create","base":base,
                "parent":"scratch","title":title,"requestId":key(base)}),
            )?)
            .unwrap();
        }
        let trash = ws
            .pages()?
            .into_iter()
            .find(|p| p.title == "回收页")
            .unwrap()
            .id;
        let del = crate::organize::query(ws, "organize.deletion", &json!({"id":trash}))?;
        ws.change_tree(serde_json::from_value(json!({"library":ws.id,"action":"delete","base":5,
            "id":trash,"parent":null,"revision":del["revision"],"token":del["token"],"requestId":key(5)}))?).unwrap();
        let first = ws
            .pages()?
            .into_iter()
            .find(|p| p.title == "a/b")
            .unwrap()
            .id;
        ws.save(serde_json::from_value(json!({"library":ws.id,"id":first,"base":1,
            "requestId":key(6),"text":format!("![示意图](assets/{image})\n[父页面](scratch.md)\n\n~~~\n[代码](scratch.md)\n~~~"),
            "assets":[{"name":image,"data":STANDARD.encode(raw)}]}))?).unwrap();
        Ok(())
    })?;
    let report = device.command(json!({"action":"export"}), &[&parent])?;
    assert!(report["message"].as_str().unwrap().contains("4 篇"));
    let book = parent.read_dir()?.next().unwrap()?.path();
    let overview = fs::read_to_string(book.join("README.md"))?;
    assert!(!overview.contains("回收页"));
    assert!(overview.contains("a_b%20%282%29.md"));
    assert!(book.join("随手记/_NUL.md").is_file());
    let file = book.join("随手记/a_b.md");
    let article = fs::read_to_string(&file)?;
    assert!(article.contains(&format!("(../assets/{image})")));
    assert!(article.contains("[父页面](../随手记.md)"));
    assert!(article.contains("[代码](scratch.md)"));
    assert_eq!(fs::read(book.join("assets").join(&image))?, raw);
    fs::write(&file, "用户自己的修改")?;
    fs::write(live.join("assets").join(&image), "broken")?;
    assert!(
        device
            .command(json!({"action":"export"}), &[&parent])
            .is_err()
    );
    assert_eq!(parent.read_dir()?.count(), 1);
    assert_eq!(fs::read_to_string(file)?, "用户自己的修改");
    Ok(())
}

#[test]
fn citation_and_lighting_survive_two_device_sync_and_one_level_export() -> Checked<()> {
    use crate::points;
    let dir = tempdir()?;
    let (mut a, mut b) = pair(dir.path())?;
    let key = |n| Uuid::from_u128(n).to_string();
    let (from, to) = (key(21), key(22));
    current(&a.app, a.id().as_deref(), |ws| {
        for (n, name, binding) in [
            (
                1,
                "导数",
                json!({"note":"scratch","revision":2,"anchor":null}),
            ),
            (2, "极限", Value::Null),
        ] {
            points::query(
                ws,
                "points.change",
                &json!({"action":"put","library":ws.id,"id":key(20+n),
                "name":name,"description":"","requestId":key(10+n),"base":n,"binding":binding}),
            )?;
        }
        Ok(())
    })?;
    a.edit(
        2,
        &format!("导数的正文\n\n[极限](mc:{from}/{to} \"mc:embed\")"),
    )?;
    a.action("sync")?;
    b.receive()?;
    let gray = folder(dir.path(), "gray")?;
    b.command(json!({"action":"export"}), &[&gray])?;
    let book = gray.read_dir()?.next().unwrap()?.path();
    assert!(fs::read_to_string(book.join("随手记.md"))?.contains(&format!("知识索引.md#k-{to}")));
    let second = current(&b.app, b.id().as_deref(), |ws| {
        ws.change_tree(serde_json::from_value(json!({"action":"create","library":ws.id,"parent":null,"base":1,"title":"极限","requestId":key(30)}))?).unwrap();
        let id = ws
            .pages()?
            .into_iter()
            .find(|p| p.title == "极限")
            .unwrap()
            .id;
        ws.save(serde_json::from_value(
            json!({"library":ws.id,"id":id,"requestId":key(31),
            "base":1,"text":"定义","assets":[]}),
        )?)
        .unwrap();
        points::query(
            ws,
            "points.change",
            &json!({"action":"put","library":ws.id,"id":to,"name":"函数极限","description":"已整理",
             "requestId":key(32),"base":3,"binding":{"note":id,"revision":2,"anchor":null}}),
        )?;
        ws.save(serde_json::from_value(
            json!({"library":ws.id,"id":id,"requestId":key(33),
            "base":2,"text":format!("定义\n\n[导数](mc:{to}/{from} \"mc:embed\")"),"assets":[]}),
        )?)
        .unwrap();
        Ok(id)
    })?;
    b.action("sync")?;
    a.receive()?;
    current(&a.app, a.id().as_deref(), |ws| {
        let data = points::query(ws, "points.list", &json!({}))?;
        let items = data["points"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert!(
            items
                .iter()
                .all(|p| p["references"].as_array().unwrap().len() == 1)
        );
        assert_eq!(
            items.iter().find(|p| p["id"] == to).unwrap()["binding"]["note"],
            second
        );
        Ok(())
    })?;
    let dst = folder(dir.path(), "lit")?;
    a.command(json!({"action":"export"}), &[&dst])?;
    let article = fs::read_to_string(dst.read_dir()?.next().unwrap()?.path().join("随手记.md"))?;
    assert!(article.contains("[函数极限](极限.md)"));
    assert!(article.contains("> 定义"));
    assert!(article.contains("> [导数](随手记.md)"));
    assert!(!article.contains("mc:") && !article.contains("> >"));
    Ok(())
}

#[test]
fn backup_policies_trim_only_after_matching_success_and_refresh_after_deletion() -> Checked<()> {
    let root = tempdir()?;
    let mut device = Device::new(&root.path().join("device"))?;
    device.open_scratch(&folder(root.path(), "notes")?)?;
    let mut settings = json!({"action":"settings","backupMinutes":30,"keepAuto":1,"keepSync":1,"cleanup":true,
        "upload":"timed","uploadMinutes":0});
    assert!(device.command(settings.clone(), &[]).is_err());
    settings["uploadMinutes"] = json!(45);
    device.command(json!({"action":"automatic","enabled":true}), &[])?;
    device.action("backup")?;
    for key in 1..=2 {
        device.edit(key, &format!("版本 {key}"))?;
        device.action("autoBackup")?;
    }
    let status = device.command(settings, &[])?;
    assert_eq!(status["status"]["uploadMinutes"], 45);
    assert_eq!(
        device.action("backups")?["backups"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    // Simulate an upgrade protection copy without inventing an old schema.
    for kind in [Kind::Upgrade, Kind::Sync, Kind::Sync] {
        let pending = device.capture()?;
        pending.sync_and_verify()?;
        current(&device.app, device.id().as_deref(), |ws| {
            pending.publish(ws, kind)
        })?;
        backups::trim(&device.app, device.id().as_deref(), kind)?;
    }
    device.edit(3, "第三版")?;
    device.action("autoBackup")?;
    let response = device.action("backups")?;
    let items = response["backups"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .map(|b| b["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["auto", "sync", "upgrade", "manual"]
    );
    let id = &items[0]["id"];
    device.command(json!({"action":"verify","backupId":id}), &[])?;
    assert!(
        device
            .command(json!({"action":"removeBackups","ids":["../other"]}), &[])
            .is_err()
    );
    let ids = items.iter().map(|b| &b["id"]).collect::<Vec<_>>();
    let result = device.command(json!({"action":"removeBackups","ids":ids}), &[])?;
    assert_eq!(result["backups"], json!([]), "{result}");
    assert!(result["status"]["lastBackup"].is_null());
    assert_eq!(device.action("autoBackup")?["backedUp"], true);
    Ok(())
}

#[test]
fn stale_remote_head_cannot_authorize_an_apply_and_startup_never_pushes() -> Checked<()> {
    let root = tempdir()?;
    let (mut a, mut b) = pair(root.path())?;
    a.edit(4, "云端先改")?;
    assert_eq!(a.action("check")?["changed"], true);
    assert_eq!(a.action("history")?["history"].as_array().unwrap().len(), 1);
    a.action("sync")?;
    let proposal = b.action("check")?;
    a.edit(5, "确认前云端又改")?;
    a.action("sync")?;
    assert!(
        b.command(
            json!({"action":"apply","mode":"remote","commit":proposal["incoming"],
        "token":proposal["preview"]["token"]}),
            &[]
        )
        .is_err()
    );
    assert_eq!(b.text()?, "独立测试正文\r\n");
    assert_eq!(b.action("backups")?["backups"], json!([]));
    b.receive()?;
    assert_eq!(b.text()?, "确认前云端又改");
    Ok(())
}

#[test]
fn local_rescue_does_not_depend_on_cloud_records_or_cache_access() -> Checked<()> {
    for damaged in ["base", "outgoing", "cache"] {
        let root = tempdir()?;
        let mut device = Device::new(&root.path().join("device"))?;
        let original = folder(root.path(), "notes")?;
        device.open_scratch(&original)?;
        device.edit(10, "本机原文")?;
        let ws = device.app.active()?.take().unwrap();
        match damaged {
            "base" => ws.db.execute_batch("UPDATE vault SET base='{'")?,
            "outgoing" => ws.db.execute_batch("UPDATE vault SET outgoing='{'")?,
            _ => {
                ws.db
                    .execute_batch("UPDATE vault SET repo='user/repo',enabled=1")?;
                device.home = root.path().join("not-a-directory");
                fs::write(&device.home, b"owned elsewhere")?;
            }
        }
        drop(ws);
        device.app.select(None, Action::Open, &original)?;
        let backup = device.action("backup")?;
        assert_eq!(backup["backedUp"], true);
        assert_eq!(backup["status"]["syncUnavailable"], true);
        assert_eq!(backup["status"]["pending"], damaged == "outgoing");
        let snapshot = root
            .path()
            .join("notes.backups")
            .read_dir()?
            .next()
            .unwrap()?
            .path();
        device.command(json!({"action":"verify"}), &[&snapshot])?;
        let destination = folder(root.path(), "restored")?;
        device.command(json!({"action":"restore"}), &[&snapshot, &destination])?;
        let copy = Workspace::open(&destination.read_dir()?.next().unwrap()?.path(), None)?;
        assert_eq!(store::document(&copy, "scratch")?.1, "本机原文");
        let export = folder(root.path(), "markdown")?;
        let result = device.command(json!({"action":"export"}), &[&export])?;
        assert!(result["message"].as_str().unwrap().contains("已导出"));
        assert_eq!(export.read_dir()?.count(), 1);
        assert!(device.action("sync").is_err());
        if damaged == "cache" {
            assert_eq!(fs::read(&device.home)?, b"owned elsewhere");
        } else {
            let db = device.app.active()?;
            assert!(
                db.as_ref()
                    .unwrap()
                    .db
                    .prepare("SELECT 1 FROM vault WHERE base='{' OR outgoing='{'")?
                    .exists([])?
            );
        }
    }
    Ok(())
}

#[test]
fn a_retried_frozen_push_only_acknowledges_its_own_revision() -> Checked<()> {
    let root = tempdir()?;
    let (mut a, mut b) = pair(root.path())?;
    let id = a.id().unwrap();
    a.edit(2, "先冻结")?;
    let cfg = current(&a.app, Some(&id), |ws| Config::read(ws, &a.home))?;
    let remote = Remote::open(&a.home, &cfg.repo, &cfg.branch)?;
    let batch = prepare(&a.app, &id, &cfg, &remote.git)?.unwrap();
    let head = batch.head.clone();
    let pending = serde_json::to_string(&Outgoing {
        batch,
        previous: None,
    })?;
    current(&a.app, Some(&id), |ws| {
        ws.db.execute("UPDATE vault SET outgoing=?", [pending])?;
        Ok(())
    })?;
    drop(remote);
    a.edit(3, "最后一次保存")?;
    assert_eq!(a.action("check")?["status"]["pending"], true);
    let first = a.action("sync")?;
    assert_eq!(first["status"]["base"], head);
    assert_eq!(first["status"]["pending"], false);
    assert_eq!(first["changed"], true);
    let final_sync = a.action("sync")?;
    assert_eq!(final_sync["changed"], false);
    b.receive()?;
    assert_eq!(b.text()?, "最后一次保存");
    Ok(())
}

fn two_automatic_copies(root: &Path) -> Checked<(Device, PathBuf, PathBuf)> {
    let mut device = Device::new(&root.join("device"))?;
    device.open_scratch(&folder(root, "notes")?)?;
    device.command(
        json!({"action":"settings","backupMinutes":30,"keepAuto":2,"keepSync":1,
        "cleanup":true,"upload":"exit","uploadMinutes":60}),
        &[],
    )?;
    device.command(json!({"action":"automatic","enabled":true}), &[])?;
    device.action("autoBackup")?;
    device.edit(1, "第二份")?;
    device.action("autoBackup")?;
    let list = device.action("backups")?;
    let copy = |id: &Value| {
        current(&device.app, device.id().as_deref(), |ws| {
            backups::locate(ws, id.as_str().unwrap())
        })
    };
    let latest = copy(&list["backups"][0]["id"])?;
    let older = copy(&list["backups"][1]["id"])?;
    Ok((device, latest, older))
}

#[test]
fn moved_copies_do_not_consume_retention_slots_or_block_later_cleanup() -> Checked<()> {
    let root = tempdir()?;
    let (mut device, latest, older) = two_automatic_copies(root.path())?;
    let moved = root.path().join("moved");
    fs::rename(latest, &moved)?;
    for version in 2..=3 {
        device.edit(version, &format!("版本 {version}"))?;
        let reply = device.action("autoBackup")?;
        assert_eq!(reply["backedUp"], true);
        assert_eq!(older.exists(), version == 2);
        assert!(reply.get("warning").is_none(), "{reply}");
        assert_eq!(
            device.action("backups")?["backups"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
    archive::verify(&moved)?;
    Ok(())
}

#[test]
fn a_damaged_retained_copy_neither_covers_changes_nor_authorizes_cleanup() -> Checked<()> {
    let root = tempdir()?;
    let (mut device, latest, older) = two_automatic_copies(root.path())?;
    // Leave the manifest and directory in place, but damage the payload.
    fs::write(latest.join(archive::DATABASE), b"damaged")?;
    let reply = device.action("autoBackup")?;
    assert_eq!(reply["backedUp"], true);
    assert!(reply["warning"].is_string(), "{reply}");
    archive::verify(&older)?;
    assert_eq!(fs::read(latest.join(archive::DATABASE))?, b"damaged");
    Ok(())
}
