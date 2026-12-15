use super::*;
use crate::Action;
use tempfile::tempdir;
use uuid::Uuid;

struct Device {
    app: Desktop,
    home: PathBuf,
    incoming: Option<Incoming>,
}
impl Device {
    fn new(path: &Path) -> Checked<Self> {
        fs::create_dir(path)?;
        let home = folder(path, "settings")?;
        Ok(Self {
            app: Desktop::default(),
            home,
            incoming: None,
        })
    }
    fn id(&self) -> Option<String> {
        self.app.active().unwrap().as_ref().map(|w| w.id.clone())
    }
    fn command(&mut self, mut fields: Value, folders: &[&Path]) -> Checked<Value> {
        let paths = std::cell::RefCell::new(folders.iter());
        fields["library"] = json!(self.id());
        execute(
            &self.app,
            &mut self.incoming,
            &self.home,
            serde_json::from_value(fields)?,
            |_| Ok(paths.borrow_mut().next().map(|p| p.to_path_buf())),
        )
    }
    fn action(&mut self, action: &str) -> Checked<Value> {
        self.command(json!({"action":action}), &[])
    }
    fn edit(&self, key: u128, text: &str) -> Checked<()> {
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
    fn receive(&mut self) -> Checked<Value> {
        let reply = self.action("sync")?;
        assert!(reply["incoming"].is_string(), "{reply}");
        self.command(json!({"action":"apply","commit":reply["incoming"]}), &[])
    }
}

fn pair(dir: &Path) -> Checked<(Device, Device)> {
    let repo = folder(dir, "test.git")?;
    Station::new(&repo, repo.to_str().unwrap(), "knowledge")?;
    let mut a = Device::new(&dir.join("A"))?;
    let mut b = Device::new(&dir.join("B"))?;
    a.app
        .select(None, Action::Create, &folder(dir, "初始工作区")?)?;
    a.edit(1, "独立测试正文\r\n")?;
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
    assert_eq!(a.text()?, b.text()?);
    Ok((a, b))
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
    assert_eq!(b.action("sync")?["conflict"], true);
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
    assert_eq!(b.receive()?["changed"], true);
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
            4000
        );
    }
    assert_eq!(a.action("history")?["history"].as_array().unwrap().len(), 3);
    Ok(())
}

#[test]
fn enabling_sync_requires_local_approval_and_equivalent_urls_preserve_baseline() -> Checked<()> {
    let home = tempdir()?;
    let untrusted = tempdir()?;
    let local = tempdir()?;
    let ws = Workspace::create(local.path(), false)?;
    let repo = station::repository("https://github.com/SomeOwner/MyCloud.git")?;
    configure(&ws, home.path(), &repo, "knowledge")?;
    let snapshot = tempdir()?;
    let info = archive::export(&ws, snapshot.path(), &ws.id)?;
    Checkpoint::read("a".repeat(40), &info, snapshot.path())?.confirm(&ws.db)?;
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
fn editing_during_fetch_keeps_new_input_and_offline_save_is_independent() -> Checked<()> {
    let root = tempdir()?;
    let (mut a, mut b) = pair(root.path())?;
    a.edit(2, "A 新内容")?;
    a.action("sync")?;
    let remote = b.action("sync")?;
    b.edit(3, "B 接收前又保存了")?;
    assert!(
        b.command(json!({"action":"apply","commit":remote["incoming"]}), &[])
            .is_err()
    );
    assert_eq!(b.text()?, "B 接收前又保存了");
    assert_eq!(b.action("sync")?["conflict"], true);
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
    let sent = Checkpoint::read(head, &info, dir.path())?;
    current(&a.app, Some(&id), |ws| {
        ws.db.execute(
            "UPDATE vault SET outgoing=?",
            [serde_json::to_string(&sent)?],
        )?;
        Ok(())
    })?;
    remote.git.push(&sent.head, config.head())?;
    drop(remote);
    a.edit(3, "推送过程中又保存了")?;
    let path = a.app.active()?.take().unwrap().root.clone();
    a.app.select(None, Action::Open, &path)?;
    assert_eq!(a.action("status")?["status"]["pending"], true);
    assert_eq!(a.action("sync")?["status"]["pending"], false);
    let history = b.action("history")?;
    assert_eq!(history["history"][1], sent.head);
    assert_eq!(history["history"].as_array().unwrap().len(), 3);
    b.receive()?;
    assert_eq!(b.text()?, "推送过程中又保存了");
    Ok(())
}

#[test]
fn snapshots_are_isolated_and_never_reenable_a_restored_device() -> Checked<()> {
    let root = tempdir()?;
    let mut app = Device::new(&root.path().join("local"))?;
    app.app
        .select(None, Action::Create, &folder(root.path(), "本机")?)?;
    app.edit(1, "只在本地")?;
    assert_eq!(app.action("status")?["status"]["enabled"], false);
    assert_eq!(
        app.action("autoBackup")?["status"]["lastBackup"],
        Value::Null
    );
    app.command(json!({"action":"automatic","enabled":true}), &[])?;
    app.action("autoBackup")?;
    app.action("autoBackup")?;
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
    assert!(!Config::read(&copy, &app.home)?.automatic);
    Ok(())
}
