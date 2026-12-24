//! User-selected archives and one optional Git data branch.
//! All blocking Git calls run without Desktop's writer mutex. The bounded
//! hand-off at either end rechecks the library and the exact commit in flight.
use crate::{
    Desktop, archive, describe,
    files::{Checked, check_dirs, checked, create, digest, sync_dir},
    station::{self, Station},
    store,
    transfer::{self, Checkpoint, Incoming},
    workspace::Workspace,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tempfile::{Builder, TempDir};

#[path = "backups.rs"]
mod backups;
#[cfg(test)]
#[path = "vault_measure.rs"]
mod measure;
#[cfg(test)]
#[path = "vault_tests.rs"]
mod tests;
use backups::Kind;
use transfer::{Candidate, Choices, Mode};

// Never exported. The device's local library ID is not the shared lineage:
// an independent restore gets a new lineage, a join keeps the remote lineage.
pub(crate) const SCHEMA: &str = "
    CREATE TABLE vault(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1), lineage TEXT NOT NULL,
        repo TEXT NOT NULL DEFAULT '', branch TEXT NOT NULL DEFAULT 'knowledge',
        enabled INTEGER NOT NULL DEFAULT 0, automatic INTEGER NOT NULL DEFAULT 0,
        settings TEXT NOT NULL DEFAULT '{}', backups TEXT NOT NULL DEFAULT '[]',
        base TEXT, outgoing TEXT, receiving TEXT,
        CHECK(receiving IS NULL OR outgoing IS NULL)
    );
    INSERT INTO vault(singleton,lineage) VALUES(1,lower(hex(randomblob(16))));";

#[derive(Default)]
pub(crate) struct Service(Mutex<Option<Incoming>>);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Upload {
    Exit,
    Manual,
    Timed,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    backup_minutes: usize,
    cleanup: bool,
    keep_auto: usize,
    keep_sync: usize,
    upload: Upload,
    upload_minutes: usize,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            backup_minutes: 30,
            cleanup: false,
            keep_auto: 5,
            keep_sync: 3,
            upload: Upload::Exit,
            upload_minutes: 60,
        }
    }
}
impl Settings {
    fn validate(&self) -> Checked<()> {
        if !(1..=1440).contains(&self.backup_minutes)
            || !(1..=1440).contains(&self.upload_minutes)
            || !(1..=100).contains(&self.keep_auto)
            || !(1..=100).contains(&self.keep_sync)
        {
            return Err("间隔应为 1–1440 分钟，保留份数应为 1–100".into());
        }
        Ok(())
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(crate) struct Request {
    action: String,
    library: Option<String>,
    repo: String,
    branch: String,
    enabled: Option<bool>,
    commit: String,
    ids: Vec<String>,
    backup_id: Option<String>,
    item: String,
    token: String,
    mode: Mode,
    choices: Choices,
    backup_minutes: Option<usize>,
    cleanup: Option<bool>,
    keep_auto: Option<usize>,
    keep_sync: Option<usize>,
    upload: Option<Upload>,
    upload_minutes: Option<usize>,
}

struct Config {
    lineage: String,
    repo: String,
    branch: String,
    enabled: bool,
    base: Option<Checkpoint>,
    outgoing: Option<Outgoing>,
}

// A switch is tentative until the new branch confirms the prepared commit.
#[derive(Serialize, Deserialize)]
struct Outgoing {
    batch: Checkpoint,
    previous: Option<Previous>,
}

#[derive(Serialize, Deserialize)]
struct Previous {
    repo: String,
    branch: String,
    base: Checkpoint,
}

fn folder(parent: &Path, name: &str) -> Checked<PathBuf> {
    let path = parent.join(name);
    check_dirs(&path)?;
    if !checked(&path, true)? {
        fs::create_dir(&path)?
    }
    Ok(path)
}

pub(crate) fn backup_dir(ws: &Workspace) -> Checked<PathBuf> {
    let mut name = ws.root.file_name().ok_or("无效知识库目录")?.to_owned();
    name.push(".backups");
    let path = ws.root.with_file_name(name);
    check_dirs(&path)?;
    if !checked(&path, true)? {
        fs::create_dir(&path)?
    }
    Ok(path)
}

fn timestamp(ws: &Workspace) -> Checked<String> {
    Ok(ws.db.query_row(
        "SELECT strftime('%Y-%m-%d %H:%M:%f','now','+8 hours')",
        [],
        |r| r.get(0),
    )?)
}

pub(crate) fn temporary(parent: &Path, prefix: &str) -> Checked<TempDir> {
    check_dirs(parent)?;
    Ok(Builder::new()
        .prefix(prefix)
        .rand_bytes(16)
        .tempdir_in(parent)?)
}

fn publish(temp: TempDir, target: &Path) -> Checked<()> {
    if target.try_exists()? {
        return Err("目标目录已存在，未覆盖".into());
    }
    fs::rename(temp.path(), target)?;
    let _ = temp.keep();
    sync_dir(target.parent().ok_or("无效目录")?)
}

struct Backup {
    temp: TempDir,
    time: String,
    info: archive::Info,
    payloads: Vec<PathBuf>,
}

impl Backup {
    // Freeze every byte while holding the library lock. Keep only the paths
    // we created, not one open handle or in-memory buffer per file.
    fn capture(ws: &Workspace, lineage: &str, time: String) -> Checked<Self> {
        let temp = temporary(&backup_dir(ws)?, ".backup-")?;
        let mut payloads = Vec::new();
        let info = archive::export_with(ws, temp.path(), lineage, |path, bytes| {
            check_dirs(path.parent().ok_or("无效的备份位置")?)?;
            let mut file = File::create_new(path)?;
            file.write_all(bytes)?;
            file.flush()?;
            payloads.push(path.to_owned());
            Ok(())
        })?;
        Ok(Self {
            temp,
            time,
            info,
            payloads,
        })
    }

    // Never reopen a path supplied by a manifest or sync the live files.
    fn sync_and_verify(&self) -> Checked<()> {
        for path in &self.payloads {
            check_dirs(path.parent().ok_or("无效的备份位置")?)?;
            if !checked(path, false)? {
                return Err("暂存快照缺少正文或图片".into());
            }
            File::options().write(true).open(path)?.sync_all()?;
        }
        sync_dir(&self.temp.path().join("assets"))?;
        sync_dir(self.temp.path())?;
        if self.info != archive::verify(self.temp.path())? {
            return Err("快照复核失败，未发布".into());
        }
        Ok(())
    }

    fn publish(self, ws: &Workspace, kind: Kind) -> Checked<Value> {
        ws.check()?;
        let parent = backup_dir(ws)?;
        check_dirs(self.temp.path())?;
        if self.temp.path().parent() != Some(parent.as_path()) {
            return Err("知识库位置已变化，未发布备份".into());
        }
        // A save may have completed since capture. Only acknowledge the frozen digest.
        let Self {
            temp, time, info, ..
        } = self;
        let id: String = ws
            .db
            .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        let name = format!("MyCloud-{}-{id}", time.replace([' ', ':', '.'], "-"));
        let path = parent.join(&name);
        let (pages, assets) = (info.pages, info.assets);
        publish(temp, &path)?;
        if backups::record(ws, &path, id, time, kind, info).is_err() {
            let msg = format!("快照 {name} 已发布，但登记失败。请按目录单独核验，未清理旧备份。");
            if kind == Kind::Sync {
                return Err(msg.into());
            }
            return Ok(json!({"backedUp":true,"warning":msg}));
        }
        Ok(
            json!({"backedUp":true,"message":format!("已备份 {} 页、{} 张图片到库旁的 {} / {name}",pages,assets,
            parent.file_name().unwrap().to_string_lossy())}),
        )
    }
}

fn backup(desktop: &Desktop, id: Option<&str>, automatic: bool) -> Checked<Value> {
    if automatic && !backups::automatic_due(desktop, id)? {
        return Ok(json!({}));
    }
    let pending = current(desktop, id, |ws| {
        // A rescue copy needs the shared lineage, never the Git cache or checkpoint.
        let lineage: String = ws
            .db
            .query_row("SELECT lineage FROM vault", [], |row| row.get(0))?;
        Backup::capture(ws, &lineage, timestamp(ws)?)
    })?;
    pending.sync_and_verify()?;
    let kind = if automatic { Kind::Auto } else { Kind::Manual };
    let mut result = current(desktop, id, |ws| pending.publish(ws, kind))?;
    if automatic && result.get("warning").is_none() && backups::trim(desktop, id, kind).is_err() {
        result["warning"] = json!("本机备份已完成，但未能清理全部旧备份。")
    }
    Ok(result)
}

// Database settings alone must never cause an arbitrary library received
// from elsewhere to publish to an attacker-selected destination on open.
fn approval(home: &Path, ws: &Workspace, repo: &str, branch: &str) -> Checked<PathBuf> {
    let key = digest(&serde_json::to_vec(&(
        &ws.id,
        ws.root.canonicalize()?,
        repo,
        branch,
    ))?);
    Ok(home.join(format!("approved-{key}")))
}

impl Settings {
    fn read(ws: &Workspace) -> Checked<Self> {
        let raw: String = ws
            .db
            .query_row("SELECT settings FROM vault", [], |r| r.get(0))?;
        let settings: Self = serde_json::from_str(&raw)?;
        settings.validate()?;
        Ok(settings)
    }
}

fn status(ws: &Workspace, home: Option<&Path>) -> Checked<Value> {
    let mut status = json!(Settings::read(ws)?);
    status["automatic"] = json!(
        ws.db
            .query_row("SELECT automatic FROM vault", [], |r| r.get::<_, bool>(0))?
    );
    status["lastBackup"] = json!(backups::latest_time(ws)?);
    // Damaged cloud state disables exchange, not local backups. Never reset or
    // acknowledge an unreadable outgoing batch in order to display the panel.
    match home.map(|path| Config::read(ws, path)).transpose() {
        Ok(Some(cfg)) => {
            status["repo"] = json!(cfg.repo);
            status["branch"] = json!(cfg.branch);
            status["enabled"] = json!(cfg.enabled);
            status["base"] = json!(cfg.head());
            status["pending"] = json!(cfg.outgoing.is_some());
        }
        _ => {
            status["syncUnavailable"] = json!(true);
            status["enabled"] = json!(false);
            status["pending"] = json!(ws.db.query_row(
                "SELECT outgoing IS NOT NULL FROM vault",
                [],
                |r| r.get::<_, bool>(0)
            )?);
        }
    }
    Ok(status)
}

impl Config {
    fn read(ws: &Workspace, home: &Path) -> Checked<Self> {
        let (mut config, base, outgoing) = ws.db.query_row(
            "SELECT lineage,repo,branch,enabled,base,outgoing FROM vault WHERE singleton=1",
            [],
            |r| {
                Ok((
                    Self {
                        lineage: r.get(0)?,
                        repo: r.get(1)?,
                        branch: r.get(2)?,
                        enabled: r.get(3)?,
                        base: None,
                        outgoing: None,
                    },
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            },
        )?;
        config.base = base.as_deref().map(serde_json::from_str).transpose()?;
        config.outgoing = outgoing.as_deref().map(serde_json::from_str).transpose()?;
        if config.enabled {
            station::validate(&config.repo, &config.branch)?;
            check_dirs(home)?;
            config.enabled = checked(&approval(home, ws, &config.repo, &config.branch)?, false)?;
        }
        Ok(config)
    }

    fn head(&self) -> Option<&str> {
        self.base.as_ref().map(|base| base.head.as_str())
    }
}

fn approve(ws: &Workspace, home: &Path, repo: &str, branch: &str) -> Checked<()> {
    station::validate(repo, branch)?;
    let marker = approval(home, ws, repo, branch)?;
    if !checked(&marker, false)? {
        create(&marker, b"")?
    }
    Ok(())
}

fn configure(ws: &Workspace, home: &Path, repo: &str, branch: &str) -> Checked<()> {
    approve(ws, home, repo, branch)?;
    ws.db.execute(
        "UPDATE vault SET repo=?1,branch=?2,enabled=1",
        params![repo, branch],
    )?;
    Ok(())
}

fn connect(desktop: &Desktop, id: &str, home: &Path, repo: &str, branch: &str) -> Checked<()> {
    let switch = current(desktop, Some(id), |ws| {
        let mut config = Config::read(ws, home)?;
        if config.repo != repo || config.branch != branch {
            if config.outgoing.is_some() {
                return Err("有待核对的推送，请先核对原分支".into());
            }
            // Only the candidate's in-memory configuration starts from scratch.
            // Its root commit cannot use the old branch's head as a parent.
            if let Some(base) = config.base.take() {
                return Ok(Some((config, base)));
            }
        }
        configure(ws, home, repo, branch)?;
        Ok(None)
    })?;
    let Some((config, base)) = switch else {
        return Ok(());
    };

    // Check the new destination outside the workspace lock. A failed lookup,
    // occupied branch or failed export must leave the old binding untouched.
    let remote = Remote::open(home, repo, branch)?;
    if remote.git.head()?.is_some() {
        return Err("目标分支已有数据，已保留原同步目标，请换一个空分支".into());
    }
    if remote.git.observed(&config.lineage)?.is_some() {
        return Err("目标分支曾有已核实的版本，不能自动重建，请换一个新分支".into());
    }
    let batch = prepare(desktop, id, &config, &remote.git)?.ok_or("未生成首次同步快照")?;
    let previous = Previous {
        repo: config.repo,
        branch: config.branch,
        base,
    };
    let pending = serde_json::to_string(&Outgoing {
        batch,
        previous: Some(previous),
    })?;
    current(desktop, Some(id), |ws| {
        approve(ws, home, repo, branch)?;
        ws.db.execute(
            "UPDATE vault SET repo=?1,branch=?2,enabled=1,base=NULL,outgoing=?3",
            params![repo, branch, pending],
        )?;
        Ok(())
    })
}

struct Remote {
    git: Station,
    _exclusive: File,
}
impl Remote {
    fn open(home: &Path, repo: &str, branch: &str) -> Checked<Self> {
        station::validate(repo, branch)?;
        let cache = folder(home, &digest(format!("{repo}\n{branch}").as_bytes()))?;
        let path = cache.join("lock");
        checked(&path, false)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        lock.try_lock()
            .map_err(|_| "另一窗口正在使用该数据分支，请稍后重试")?;
        let git = Station::new(&folder(&cache, "git")?, repo, branch)?;
        Ok(Self {
            git,
            _exclusive: lock,
        })
    }
}

fn current<T>(
    desktop: &Desktop,
    id: Option<&str>,
    operation: impl FnOnce(&mut Workspace) -> Checked<T>,
) -> Checked<T> {
    let mut guard = desktop.active()?;
    let ws = guard
        .as_mut()
        .filter(|ws| Some(ws.id.as_str()) == id)
        .ok_or("知识库已切换，请重新核对")?;
    ws.recover()?;
    operation(ws)
}

fn conflict(message: &str) -> Value {
    json!({"conflict":true,"message":format!("{message}。已保留两端内容，未覆盖；可从远端历史恢复独立副本对照。")})
}

fn confirmed(git: &Station, commit: &str, head: Option<&str>) -> Checked<bool> {
    match head {
        Some(id) if id == commit => Ok(true),
        Some(id) => git.ancestor(commit, id),
        None => Ok(false),
    }
}

// Only after a successful fetch and a negative ancestry check: a competing
// commit has occupied the old base. Our exact lease can no longer succeed.
// Keep the old baseline and all local edits for comparison, not a stuck retry.
fn raced(desktop: &Desktop, id: &str, head: Option<&str>, pending: &Outgoing) -> Checked<Value> {
    if head.is_none() {
        return Ok(json!({"conflict":true,"message":"未找到原数据分支，已保留待核提交。"}));
    }
    current(desktop, Some(id), |ws| {
        if let Some(old) = &pending.previous {
            ws.db.execute(
                "UPDATE vault SET repo=?1,branch=?2,enabled=0,base=?3,outgoing=NULL",
                params![old.repo, old.branch, serde_json::to_string(&old.base)?],
            )?;
            return Ok(
                json!({"conflict":true,"message":"新分支已被占用，已保留原同步目标。请重新确认后开启同步。"}),
            );
        }
        ws.db.execute("UPDATE vault SET outgoing=NULL", [])?;
        Ok(conflict("推送期间数据分支已变化"))
    })
}

fn finish_push(
    desktop: &Desktop,
    id: &str,
    config: &Config,
    pending: &Outgoing,
    git: &Station,
) -> Checked<Value> {
    let checkpoint = &pending.batch;
    // Even a transport error can mean the server committed before disconnecting.
    let sent = git.push(&checkpoint.head, config.head());
    let head = git
        .fetch()
        .map_err(|_| "推送结果待核，网络恢复后将核对同一笔提交")?;
    if !confirmed(git, &checkpoint.head, head.as_deref())? {
        if head.as_deref() != config.head() {
            return raced(desktop, id, head.as_deref(), pending);
        }
        sent?;
        return Err("尚未确认远端提交，请再次同步".into());
    }
    // A later head may contain other, as yet unverified snapshots.
    git.remember_verified(&config.lineage, &checkpoint.head)?;
    current(desktop, Some(id), |ws| {
        checkpoint.confirm(&ws.db)?;
        let changed = archive::content(&ws.db)? != checkpoint.content
            || head.as_deref() != Some(checkpoint.head.as_str());
        Ok(
            json!({"message":if changed {"已核实上次推送，仍有后续变更。"}else{"远端已确认本次同步。"},"changed":changed}),
        )
    })
}

fn sync(
    desktop: &Desktop,
    id: &str,
    home: &Path,
    incoming: &mut Option<Incoming>,
    upload: bool,
) -> Checked<Value> {
    *incoming = None;
    let mut config = current(desktop, Some(id), |ws| {
        let config = Config::read(ws, home)?;
        if !config.enabled {
            return Err("请先在本机确认并启用同步".into());
        }
        Ok(config)
    })?;
    let remote = Remote::open(home, &config.repo, &config.branch)?;
    let git = &remote.git;
    let head = git.fetch()?;
    // Settle a proven push first. A rewind must never authorize a retry or
    // discard an outstanding batch merely because its expected parent is back.
    if let Some(pending) = &config.outgoing
        && confirmed(git, &pending.batch.head, head.as_deref())?
    {
        current(desktop, Some(id), |ws| pending.batch.confirm(&ws.db))?;
        config.base = Some(pending.batch.clone());
        config.outgoing = None;
    }
    // A verified but deferred update is not the comparison base. It must
    // nevertheless remain in the history, even across windows or restarts.
    let observed = git.observed(&config.lineage)?;
    if let Some(previous) = &observed
        && !confirmed(git, previous, head.as_deref())?
    {
        return Ok(conflict(
            "远端分支已消失、分叉或回退，未包含本机已核实的版本",
        ));
    }
    if let Some(pending) = config.outgoing.take() {
        if head.as_deref() != config.head() {
            return raced(desktop, id, head.as_deref(), &pending);
        }
        if !upload {
            return Ok(json!({"changed":true,"message":"已核对，仍有一笔提交等待上传。"}));
        }
        return finish_push(desktop, id, &config, &pending, git);
    }

    if head.as_deref() != config.head() {
        let Some(base) = config.base.as_ref() else {
            return Ok(conflict(
                "目标分支已有数据，请从知识库选择器接入，或换一个空分支",
            ));
        };
        let Some(head) = head else {
            return Ok(conflict("原数据分支已不存在，不能自动重建"));
        };
        if observed.as_ref() != Some(&base.head) && !git.ancestor(&base.head, &head)? {
            return Ok(conflict("远端历史已分叉或回退"));
        }
        let dir = current(desktop, Some(id), |ws| {
            temporary(&backup_dir(ws)?, ".receive-")
        })?;
        git.export(&head, dir.path())?;
        let info = archive::verify(dir.path())?;
        if info.lineage != config.lineage {
            return Ok(conflict("远端与本机不属于同一知识库"));
        }
        if observed.as_ref() != Some(&head) {
            git.remember_verified(&config.lineage, &head)?;
        }
        let local = current(desktop, Some(id), |ws| archive::content(&ws.db))?;
        if info.content == local || info.content == base.content {
            let checkpoint = Checkpoint::new(head, &info);
            current(desktop, Some(id), |ws| {
                if local != archive::content(&ws.db)? {
                    return Err("检查期间本机又有变更，请重新核对".into());
                }
                checkpoint.confirm(&ws.db)
            })?;
            config.base = Some(checkpoint);
        } else {
            let prior = temporary(home, ".base-")?;
            git.export(&base.head, prior.path())?;
            let (original, old) = archive::verified(prior.path())?;
            if old.lineage != config.lineage || old.content != base.content {
                return Ok(conflict("无法核对共同基线"));
            }
            return current(desktop, Some(id), |ws| {
                let batch = Incoming::new(
                    ws,
                    (&config.repo, &config.branch),
                    base,
                    &original,
                    head.clone(),
                    dir,
                    info,
                )?;
                let preview = batch.preview(ws, batch.default_mode(), &Choices::new())?;
                *incoming = Some(batch);
                Ok(
                    json!({"incoming":head,"preview":preview,"message":"云端有更新，请查看差异后确认。"}),
                )
            });
        }
    } else if let Some(head) = head
        && observed.as_ref() != Some(&head)
    {
        // Seed older caches and record a push confirmed after a lost receipt.
        git.remember_verified(&config.lineage, &head)?;
    }
    if !upload {
        let changed = current(desktop, Some(id), |ws| {
            let local = archive::content(&ws.db)?;
            Ok(config
                .base
                .as_ref()
                .is_none_or(|base| base.content != local))
        })?;
        return Ok(
            json!({"changed":changed,"message":if changed{"本机有待上传的更改。"}else{"本机与云端一致。"}}),
        );
    }
    let Some(batch) = prepare(desktop, id, &config, git)? else {
        return Ok(json!({"message":"本机与远端一致。"}));
    };
    let pending = Outgoing {
        batch,
        previous: None,
    };
    current(desktop, Some(id), |ws| {
        ws.db.execute(
            "UPDATE vault SET outgoing=?1 WHERE singleton=1",
            [serde_json::to_string(&pending)?],
        )?;
        Ok(())
    })?;
    finish_push(desktop, id, &config, &pending, git)
}

fn prepare(
    desktop: &Desktop,
    id: &str,
    config: &Config,
    git: &Station,
) -> Checked<Option<Checkpoint>> {
    let batch = current(desktop, Some(id), |ws| {
        if let Some(base) = &config.base
            && archive::content(&ws.db)? == base.content
        {
            return Ok(None);
        }
        let dir = temporary(&backup_dir(ws)?, ".send-")?;
        let info = archive::export(ws, dir.path(), &config.lineage)?;
        Ok(Some((dir, info)))
    })?;
    let Some((dir, info)) = batch else {
        return Ok(None);
    };
    if archive::verify(dir.path())? != info {
        return Err("同步快照核验失败".into());
    }
    let commit = git.prepare(dir.path(), config.head())?;
    Ok(Some(Checkpoint::new(commit, &info)))
}

fn restore(source: &Path, parent: &Path, join: Option<(&str, &str, &str)>) -> Checked<PathBuf> {
    let stage = temporary(parent, ".mycloud-")?;
    let ws = archive::materialize(source, stage.path())?;
    if let Some((repo, branch, head)) = join {
        let info = archive::verify(source)?;
        if archive::snapshot(&ws, &info.lineage)?.digest != info.digest {
            return Err("接入期间快照已改变".into());
        }
        let base = Checkpoint::new(head.into(), &info);
        ws.db.execute(
            "UPDATE vault SET lineage=?, repo=?,branch=?,base=?",
            params![info.lineage, repo, branch, serde_json::to_string(&base)?],
        )?;
    }
    let name = if join.is_some() {
        "MyCloud"
    } else {
        "MyCloud-恢复"
    };
    let target = parent.join(format!("{name}-{}", &ws.id[..10]));
    drop(ws);
    publish(stage, &target)?;
    Ok(target)
}

fn picker(window: &WebviewWindow, title: &str) -> Checked<Option<PathBuf>> {
    window
        .dialog()
        .file()
        .set_parent(window)
        .set_title(title)
        .blocking_pick_folder()
        .map(|p| p.into_path().map_err(|_| "请选择本机目录".into()))
        .transpose()
}

fn restored(target: &Path) -> Value {
    json!({"message":format!("已在所选目录创建独立知识库「{}」，可通过「打开知识库」核对。原库未改变。",target.file_name().unwrap().to_string_lossy())})
}

fn check_selected(desktop: &Desktop, id: Option<&str>) -> Checked<()> {
    if desktop.active()?.as_ref().map(|w| w.id.as_str()) != id {
        return Err("知识库已切换".into());
    }
    Ok(())
}

fn execute(
    desktop: &Desktop,
    incoming: &mut Option<Incoming>,
    home: Option<&Path>,
    mut request: Request,
    choose: impl Fn(&str) -> Checked<Option<PathBuf>>,
) -> Checked<Value> {
    let id = request.library.as_deref();
    check_selected(desktop, id)?;
    if !request.repo.is_empty() {
        request.repo = station::repository(&request.repo)?;
    }
    let cloud_home = || -> Checked<&Path> {
        let path = home.ok_or("找不到本机同步目录")?;
        check_dirs(path)?;
        fs::create_dir_all(path)?;
        check_dirs(path)?;
        Ok(path)
    };
    let cancelled = json!({"cancelled":true});
    let mut result = match request.action.as_str() {
        "status" => return current(desktop, id, |ws| Ok(json!({"status":status(ws,home)?}))),
        "settings" => current(desktop, id, |ws| {
            let settings = Settings {
                backup_minutes: request.backup_minutes.ok_or("未指定备份间隔")?,
                cleanup: request.cleanup.ok_or("未指定清理策略")?,
                keep_auto: request.keep_auto.ok_or("未指定自动备份保留数")?,
                keep_sync: request.keep_sync.ok_or("未指定同步保护保留数")?,
                upload: request.upload.ok_or("未指定上传时机")?,
                upload_minutes: request.upload_minutes.ok_or("未指定上传间隔")?,
            };
            settings.validate()?;
            ws.db.execute(
                "UPDATE vault SET settings=?",
                [serde_json::to_string(&settings)?],
            )?;
            Ok(json!({"message":"已保存备份与同步设置。"}))
        })?,
        "backups" => return current(desktop, id, |ws| backups::view(ws)),
        "removeBackups" => current(desktop, id, |ws| backups::remove(ws, &request.ids))?,
        "folder" => current(desktop, id, |ws| {
            let path = backup_dir(ws)?;
            std::process::Command::new("explorer.exe")
                .arg(path)
                .spawn()?;
            Ok(json!({}))
        })?,
        "automatic" => current(desktop, id, |ws| {
            ws.db.execute(
                "UPDATE vault SET automatic=?",
                [request.enabled.ok_or("请选择是否启用自动备份")?],
            )?;
            Ok(json!({}))
        })?,
        "backup" | "autoBackup" => backup(desktop, id, request.action == "autoBackup")?,
        "export" => {
            let Some(parent) = choose("选择导出位置，将新建独立的 Markdown 目录")?
            else {
                return Ok(cancelled);
            };
            check_dirs(&parent)?;
            for dir in parent.ancestors() {
                if dir.join("mycloud.sqlite3").try_exists()?
                    || dir.join(".writer").try_exists()?
                    || dir.join("manifest.json").try_exists()?
                    || dir
                        .extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case("backups"))
                {
                    return Err("请在知识库和备份目录之外导出".into());
                }
            }
            let stage = temporary(&parent, ".mycloud-export-")?;
            return current(desktop, id, |ws| {
                let name = format!(
                    "MyCloud-Markdown-{}",
                    timestamp(ws)?.replace([' ', ':', '.'], "-")
                );
                let count = crate::markdown_export::write(ws, stage.path())?;
                publish(stage, &parent.join(&name))?;
                Ok(
                    json!({"message":format!("已导出 {count} 篇文章至 {name}，打开 README.md 阅读。")}),
                )
            });
        }
        "restore" | "verify" => {
            let selected = if let Some(key) = &request.backup_id {
                Some(current(desktop, id, |ws| backups::locate(ws, key))?)
            } else {
                choose("选择含 manifest.json 的本地快照目录")?
            };
            let Some(source) = selected else {
                return Ok(cancelled);
            };
            let info = archive::verify(&source)?;
            if request.action == "verify" {
                return Ok(
                    json!({"message":format!("核验通过：{} 页、{} 张图片。",info.pages,info.assets)}),
                );
            }
            let Some(parent) = choose("选择恢复位置，将在此新建独立知识库")?
            else {
                return Ok(cancelled);
            };
            return Ok(restored(&restore(&source, &parent, None)?));
        }
        "disable" => current(desktop, id, |ws| {
            *incoming = None;
            ws.db.execute("UPDATE vault SET enabled=0", [])?;
            Ok(json!({"message":"已停用同步，本机和远端数据均保留。"}))
        })?,
        "connect" => {
            connect(
                desktop,
                id.ok_or("请先打开知识库")?,
                cloud_home()?,
                &request.repo,
                &request.branch,
            )?;
            *incoming = None;
            json!({})
        }
        "check" | "sync" => sync(
            desktop,
            id.ok_or("请先打开知识库")?,
            cloud_home()?,
            incoming,
            request.action == "sync",
        )?,
        "preview" | "diff" | "apply" => {
            let home = cloud_home()?;
            let batch = incoming
                .as_ref()
                .filter(|b| Some(b.library.as_str()) == id && b.head == request.commit)
                .ok_or("待接收版本已变化，请重新检查远端")?;
            if request.action == "apply" {
                let lineage = current(desktop, id, |ws| {
                    let config = Config::read(ws, home)?;
                    if !config.enabled || config.repo != batch.repo || config.branch != batch.branch
                    {
                        return Err("请先确认当前同步目标".into());
                    }
                    Ok(config.lineage)
                })?;
                let remote = Remote::open(home, &batch.repo, &batch.branch)?;
                if remote.git.head()?.as_deref() != Some(&batch.head)
                    || remote.git.observed(&lineage)?.as_ref() != Some(&batch.head)
                {
                    *incoming = None;
                    return Err("云端已有新变化，请重新检查差异".into());
                }
                let mut reply = current(desktop, id, |ws| {
                    let config = Config::read(ws, home)?;
                    if !config.enabled {
                        return Err("请先启用同步".into());
                    }
                    let plan = incoming.take().ok_or("请重新预览")?.prepare(
                        ws,
                        request.mode,
                        &request.choices,
                        &request.token,
                    )?;
                    let replace = matches!(plan, Candidate::Replace(..));
                    if replace {
                        let before = Backup::capture(ws, &config.lineage, timestamp(ws)?)?;
                        before.sync_and_verify()?;
                        before.publish(ws, Kind::Sync)?;
                    }
                    plan.apply(ws)?;
                    let version = Config::read(ws, home)?;
                    let changed = version.base.as_ref().ok_or("接收基线缺失")?.content
                        != archive::content(&ws.db)?;
                    let reply = json!({"library":describe(ws)?,"backedUp":replace,"changed":changed,
                        "message":if changed{"已应用到本机，云端待上传。"}else{"已接收云端变更，原版本已在库旁备份。"}});
                    Ok(reply)
                })?;
                if reply["backedUp"] == true && backups::trim(desktop, id, Kind::Sync).is_err() {
                    reply["warning"] = json!("本机已应用，但旧保护备份未全部清理。");
                }
                reply
            } else {
                current(desktop, id, |ws| {
                    if request.action == "diff" {
                        Ok(json!({"diff":batch.diff(ws,&request.item)?}))
                    } else {
                        Ok(json!({"preview":batch.preview(ws,request.mode,&request.choices)?}))
                    }
                })?
            }
        }
        "history" | "join" | "recover" => {
            let home = cloud_home()?;
            let (repo, branch) = if request.repo.is_empty() && request.branch.is_empty() {
                current(desktop, id, |ws| {
                    let config = Config::read(ws, home)?;
                    if !config.enabled {
                        return Err("请先确认连接目标".into());
                    }
                    Ok((config.repo, config.branch))
                })?
            } else {
                (request.repo, request.branch)
            };
            let remote = Remote::open(home, &repo, &branch)?;
            let head = remote.git.fetch()?.ok_or("未找到数据分支，请核对目标")?;
            if request.action == "history" {
                return Ok(json!({"history":remote.git.history(&head)?}));
            }
            let join = request.action == "join";
            let commit = if join {
                head
            } else if remote.git.history(&head)?.contains(&request.commit) {
                request.commit
            } else {
                return Err("所选版本不在近期历史中，请刷新".into());
            };
            let staging = temporary(home, ".download-")?;
            remote.git.export(&commit, staging.path())?;
            let info = archive::verify(staging.path())?;
            if join {
                if let Some(previous) = remote.git.observed(&info.lineage)?
                    && !confirmed(&remote.git, &previous, Some(&commit))?
                {
                    return Err("远端历史已分叉或回退，请从远端历史恢复独立副本对照".into());
                }
                remote.git.remember_verified(&info.lineage, &commit)?;
            }
            let Some(parent) = choose("选择本地位置，将在此新建知识库，不替换现有目录")?
            else {
                return Ok(cancelled);
            };
            let target = restore(
                staging.path(),
                &parent,
                join.then_some((&repo, &branch, &commit)),
            )?;
            if !join {
                return Ok(restored(&target));
            }
            let mut guard = desktop.active()?;
            if guard.as_ref().map(|ws| ws.id.as_str()) != id {
                return Err("已生成独立库，但当前库已切换，未打开".into());
            }
            let ws = Workspace::open(&target, id)?;
            configure(&ws, home, &repo, &branch)?;
            let reply = json!({"library":describe(&ws)?,"status":status(&ws,Some(home))?,"message":"已接入远端知识库。"});
            *incoming = None;
            *guard = Some(ws);
            return Ok(reply);
        }
        _ => return Err("未知的备份或同步操作".into()),
    };
    match current(desktop, id, |ws| status(ws, home)) {
        Ok(value) => result["status"] = value,
        Err(_)
            if matches!(
                request.action.as_str(),
                "backup" | "autoBackup" | "removeBackups" | "automatic" | "settings" | "folder"
            ) =>
        {
            if result.get("warning").is_none() {
                result["warning"] = json!("本机操作已完成，但无法刷新状态，请重新核对。");
            }
        }
        Err(err) => return Err(err),
    }
    Ok(result)
}

#[tauri::command(async)]
pub(crate) fn vault(
    window: WebviewWindow,
    state: State<'_, Desktop>,
    service: State<'_, Service>,
    request: Request,
) -> Result<Value, String> {
    let mut incoming = service
        .0
        .try_lock()
        .map_err(|_| "其他备份或同步操作尚未完成")?;
    let home = window
        .path()
        .app_local_data_dir()
        .ok()
        .map(|data| data.join("sync"));
    execute(&state, &mut incoming, home.as_deref(), request, |title| {
        picker(&window, title)
    })
    .map_err(store::describe)
}
