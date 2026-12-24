//! A reviewed candidate is a complete immutable archive. Only its remote
//! parent, not a locally merged result, becomes the next comparison base.
use crate::{
    archive::{self, Info},
    files::{
        Checked, IMAGE_LIMIT, check_dirs, check_image, checked, digest, read_file, sync_dir,
        valid_image_name,
    },
    store,
    workspace::{self, Workspace},
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, io::Write, path::Path};
use tempfile::{Builder, TempDir};
#[path = "merge.rs"]
mod merge;
pub(crate) use merge::{Choices, Mode};
use merge::{Proposal, State};

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Checkpoint {
    pub head: String,
    pub content: String,
}

impl Checkpoint {
    pub fn new(head: String, info: &Info) -> Self {
        Self {
            head,
            content: info.content.clone(),
        }
    }
    pub fn confirm(&self, db: &Connection) -> Checked<()> {
        db.execute(
            "UPDATE vault SET base=?1,outgoing=NULL WHERE singleton=1",
            [serde_json::to_string(self)?],
        )?;
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Intent {
    folder: String,
    lineage: String,
    previous: String,
    parent: Checkpoint,
    local: String,
    digest: String,
}

pub struct Incoming {
    pub library: String,
    pub repo: String,
    pub branch: String,
    pub head: String,
    previous: String,
    info: Info,
    dir: TempDir,
    base: State,
    local: State,
    remote: State,
    version: String,
    diverged: bool,
}

fn version(db: &Connection) -> Checked<String> {
    let versions: (i64, i64) =
        db.query_row("SELECT tree_version,point_version FROM library", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let revisions = db
        .prepare("SELECT id,revision FROM notes ORDER BY id")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(digest(&serde_json::to_vec(&(
        archive::content(db)?,
        versions,
        revisions,
    ))?))
}

impl Incoming {
    pub fn new(
        ws: &Workspace,
        target: (&str, &str),
        previous: &Checkpoint,
        base: &Connection,
        head: String,
        dir: TempDir,
        info: Info,
    ) -> Checked<Self> {
        let (remote, verified) = archive::verified(dir.path())?;
        if verified != info
            || read_base(&ws.db)?.head != previous.head
            || archive::content(base)? != previous.content
        {
            return Err("比较基线或快照已改变，请重新检查".into());
        }
        let local = State::read(&ws.db)?;
        let base = State::read(base)?;
        Ok(Self {
            library: ws.id.clone(),
            repo: target.0.into(),
            branch: target.1.into(),
            head,
            previous: previous.head.clone(),
            version: version(&ws.db)?,
            diverged: local != base,
            local,
            remote: State::read(&remote)?,
            base,
            dir,
            info,
        })
    }
    pub fn default_mode(&self) -> Mode {
        if self.diverged {
            Mode::Merge
        } else {
            Mode::Remote
        }
    }
    fn recheck(&self, ws: &Workspace) -> Checked<()> {
        if self.library != ws.id
            || self.previous != read_base(&ws.db)?.head
            || version(&ws.db)? != self.version
            || !ws
                .db
                .prepare(
                    "SELECT 1 FROM vault WHERE lineage=? AND repo=? AND branch=? AND enabled=1",
                )?
                .exists([&self.info.lineage, &self.repo, &self.branch])?
        {
            return Err("本机版本或同步目标已变化，请重新检查差异".into());
        }
        Ok(())
    }
    fn proposal(&self, ws: &Workspace, mode: Mode, choices: &Choices) -> Checked<Proposal> {
        self.recheck(ws)?;
        let mut result = merge::compare(&self.base, &self.local, &self.remote, mode, choices);
        if mode == Mode::Merge && result.blocked.is_none() {
            let (remote, info) = archive::verified(self.dir.path())?;
            if info != self.info {
                return Err("暂存版本已变化".into());
            }
            if let Err(error) =
                result
                    .state
                    .check_dependencies(&self.local, &self.remote, &ws.db, &remote)
            {
                result.blocked = Some(store::describe(error));
            }
        }
        Ok(result)
    }
    fn token(&self, mode: Mode, choices: &Choices) -> Checked<String> {
        Ok(digest(&serde_json::to_vec(&(
            &self.library,
            &self.repo,
            &self.branch,
            &self.previous,
            &self.head,
            &self.info.digest,
            &self.version,
            mode,
            choices,
        ))?))
    }
    pub fn preview(&self, ws: &Workspace, mode: Mode, choices: &Choices) -> Checked<Value> {
        let result = self.proposal(ws, mode, choices)?;
        Ok(
            json!({"token":self.token(mode,choices)?,"device":self.info.device,"diverged":self.diverged,
            "changes":result.changes,"blocked":result.blocked}),
        )
    }
    pub fn diff(&self, ws: &Workspace, item: &str) -> Checked<Value> {
        self.recheck(ws)?;
        let id = item.strip_prefix("page:").ok_or("请选择需要比较的页面")?;
        let (other, info) = archive::verified(self.dir.path())?;
        if info != self.info {
            return Err("暂存版本已变化".into());
        }
        let body = |db: &Connection| -> Checked<String> {
            if db.prepare("SELECT 1 FROM notes WHERE id=?")?.exists([id])? {
                Ok(store::document_at(db, id)?.1)
            } else {
                Ok(String::new())
            }
        };
        Ok(json!({"local":body(&ws.db)?,"remote":body(&other)?}))
    }

    pub fn prepare(
        self,
        ws: &Workspace,
        mode: Mode,
        choices: &Choices,
        token: &str,
    ) -> Checked<Candidate> {
        if token != self.token(mode, choices)? {
            return Err("取舍已变化，请重新预览并确认".into());
        }
        let result = self.proposal(ws, mode, choices)?;
        if let Some(message) = result.blocked {
            return Err(message.into());
        }
        let parent = Checkpoint::new(self.head, &self.info);
        if self.local == result.state {
            return Ok(Candidate::Keep(parent));
        }
        let (dir, info) = if mode == Mode::Merge {
            // Construct and validate away from the live database. Recovery never
            // repeats a merge or needs the network, a draft or a user decision.
            let work =
                crate::vault::temporary(ws.root.parent().ok_or("无效工作库")?, ".mycloud-merge-")?;
            let mut candidate = archive::materialize(self.dir.path(), work.path())?;
            for file in plan(&candidate, &result.state.assets, false)? {
                file.apply(&candidate, &ws.root)?;
            }
            let tx = candidate.db.transaction()?;
            result.state.install(&tx, &ws.db, true)?;
            workspace::inspect(&tx)?;
            tx.commit()?;
            let dir = crate::vault::temporary(&crate::vault::backup_dir(ws)?, ".receive-")?;
            let info = archive::export(&candidate, dir.path(), &self.info.lineage)?;
            (dir, info)
        } else {
            (self.dir, self.info)
        };
        let (db, verified) = archive::verified(dir.path())?;
        if verified != info || State::read(&db)? != result.state {
            return Err("候选结果与已确认的版本不符".into());
        }
        plan(ws, &result.state.assets, false)?;
        let intent = Intent {
            folder: dir
                .path()
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or("暂存目录无效")?
                .into(),
            lineage: info.lineage,
            previous: self.previous,
            parent,
            local: version(&ws.db)?,
            digest: info.digest,
        };
        if dir.path() != source(ws, &intent)? {
            return Err("快照暂存位置不符".into());
        }
        Ok(Candidate::Replace(dir, serde_json::to_string(&intent)?))
    }
}

pub enum Candidate {
    Keep(Checkpoint),
    Replace(TempDir, String),
}
impl Candidate {
    pub fn apply(self, ws: &mut Workspace) -> Checked<()> {
        match self {
            Self::Keep(parent) => parent.confirm(&ws.db),
            Self::Replace(dir, record) => {
                let intent: Intent = serde_json::from_str(&record)?;
                if version(&ws.db)? != intent.local {
                    return Err("本机已变化，请重新核对".into());
                }
                let written=ws.db.execute("UPDATE vault SET receiving=? WHERE singleton=1 AND receiving IS NULL AND outgoing IS NULL",[record]);
                if !matches!(written, Ok(1)) || resume(ws).is_err() {
                    // SQLite may have committed despite an error response.
                    let _ = dir.keep();
                    ws.reconnect()?;
                    resume(ws)?;
                    if read_base(&ws.db)?.head != intent.parent.head {
                        return Err("本次接收尚未确认，请重新核对".into());
                    }
                }
                Ok(())
            }
        }
    }
}
fn read_base(db: &Connection) -> Checked<Checkpoint> {
    let json: String = db.query_row(
        "SELECT base FROM vault WHERE singleton=1 AND outgoing IS NULL",
        [],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_str(&json)?)
}

fn source(ws: &Workspace, op: &Intent) -> Checked<std::path::PathBuf> {
    let suffix = op.folder.strip_prefix(".receive-").ok_or("未知暂存位置")?;
    if suffix.len() != 16 || !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("接收记录中的暂存位置无效".into());
    }
    let folder = crate::vault::backup_dir(ws)?.join(&op.folder);
    check_dirs(&folder)?;
    Ok(folder)
}

enum ImageChange {
    Write(String),
    Delete(String),
}

impl ImageChange {
    fn apply(&self, ws: &Workspace, src: &Path) -> Checked<()> {
        let parent = ws.root.join("assets");
        check_dirs(&parent)?;
        match self {
            Self::Write(name) => {
                let input = src.join("assets");
                check_dirs(&input)?;
                let bytes = store::read_image(&input.join(name), name)?;
                let mut part = Builder::new()
                    .prefix(".mycloud-receive-")
                    .rand_bytes(16)
                    .tempfile_in(&parent)?;
                part.write_all(&bytes)?;
                part.as_file().sync_all()?;
                part.persist_noclobber(parent.join(name))
                    .map_err(|e| e.error)?;
            }
            Self::Delete(name) => {
                let path = parent.join(name);
                if checked(&path, false)? {
                    store::read_image(&path, name)?;
                    fs::remove_file(path)?;
                }
            }
        }
        sync_dir(&parent)
    }
}

fn plan(ws: &Workspace, assets: &BTreeSet<String>, resuming: bool) -> Checked<Vec<ImageChange>> {
    let existing = State::read(&ws.db)?.assets;
    let mut changes = vec![];
    for name in existing.difference(assets) {
        if !valid_image_name(name) {
            return Err("附件名无效".into());
        }
        let path = ws.root.join("assets").join(name);
        if checked(&path, false)? {
            check_image(name, &read_file(&path, IMAGE_LIMIT)?)?;
            changes.push(ImageChange::Delete(name.clone()));
        } else if !resuming {
            return Err("本机附件丢失，接收已暂停".into());
        }
    }
    for name in assets {
        if !valid_image_name(name) {
            return Err("附件名无效".into());
        }
        let path = ws.root.join("assets").join(name);
        if existing.contains(name) || resuming && checked(&path, false)? {
            check_image(name, &read_file(&path, IMAGE_LIMIT)?)?;
        } else if checked(&path, false)? {
            return Err("新附件路径已被占用".into());
        } else {
            changes.push(ImageChange::Write(name.clone()));
        }
    }

    for id in ws
        .db
        .prepare("SELECT id FROM notes")?
        .query_map([], |r| r.get::<_, String>(0))?
    {
        store::document_at(&ws.db, &id?)?;
    }
    Ok(changes)
}

pub fn resume(ws: &mut Workspace) -> Checked<()> {
    let raw: Option<String> =
        ws.db
            .query_row("SELECT receiving FROM vault WHERE singleton=1", [], |r| {
                r.get(0)
            })?;
    let Some(raw) = raw else { return Ok(()) };
    let op: Intent = serde_json::from_str(&raw)?;
    let root = source(ws, &op)?;
    let base = read_base(&ws.db)?;
    let (data, info) = archive::verified(&root)?;
    if base.head != op.previous
        || info.lineage != op.lineage
        || info.digest != op.digest
        || version(&ws.db)? != op.local
        || !ws
            .db
            .prepare("SELECT 1 FROM vault WHERE lineage=?")?
            .exists([&op.lineage])?
    {
        return Err("接收记录与快照或本机版本不一致，已保留现场".into());
    }
    let next = State::read(&data)?;
    for file in plan(ws, &next.assets, true)? {
        file.apply(ws, &root)?
    }
    ws.check()?;
    let tx = ws.db.transaction()?;
    next.install(&tx, &data, false)?;
    op.parent.confirm(&tx)?;
    tx.execute("UPDATE vault SET receiving=NULL", [])?;
    if workspace::inspect(&tx)? != ws.id || archive::content(&tx)? != info.content {
        return Err("接收后知识库身份或内容不符".into());
    }
    tx.commit()?;
    ws.index = Default::default();
    Ok(())
}
