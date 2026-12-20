//! Receiving is a local transaction, never a git checkout into the active library.
//! Keep the validated source intact until both files and SQLite have committed.
use crate::{
    archive::{self, Info},
    files::{
        Checked, IMAGE_LIMIT, TEXT_LIMIT, check_dirs, check_image, checked, digest, read_file,
        sync_dir, valid_id, valid_image_name,
    },
    references,
    workspace::{self, Workspace},
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::Path,
};
use tempfile::{Builder, TempDir};

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;

#[derive(Serialize, Deserialize)]
struct Visit {
    kind: String,
    subject: String,
    day: i64,
    first_ms: i64,
    last_ms: i64,
    entries: i64,
    duration_ms: i64,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Checkpoint {
    pub head: String,
    pub content: String,
    pub digest: String,
    visits: Vec<Visit>,
}

impl Checkpoint {
    pub fn read(head: String, info: &Info, root: &Path) -> Checked<Self> {
        Ok(Self {
            head,
            content: info.content.clone(),
            digest: info.digest.clone(),
            visits: serde_json::from_slice(&read_file(&root.join("visits.json"), 64 << 20)?)?,
        })
    }
    pub fn confirm(&self, db: &Connection) -> Checked<()> {
        db.execute(
            "UPDATE vault SET base=?1, outgoing=NULL WHERE singleton=1",
            [serde_json::to_string(self)?],
        )?;
        Ok(())
    }
}

fn visits(db: &Connection) -> Checked<Vec<Visit>> {
    let mut stmt =
        db.prepare("SELECT kind,subject,day,first_ms,last_ms,entries,duration_ms FROM visits")?;
    Ok(stmt
        .query_map([], |r| {
            Ok(Visit {
                kind: r.get(0)?,
                subject: r.get(1)?,
                day: r.get(2)?,
                first_ms: r.get(3)?,
                last_ms: r.get(4)?,
                entries: r.get(5)?,
                duration_ms: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn purged(db: &Connection) -> Checked<HashSet<String>> {
    Ok(db
        .prepare("SELECT id FROM purged_notes")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn removed_images(db: &Connection) -> Checked<HashSet<(String, String)>> {
    Ok(db
        .prepare("SELECT note,name FROM purged_assets")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

// Add only the days' deltas accumulated since the common commit. Merged point
// identities keep their visits with the surviving point, never the old alias.
fn add_delta(db: &Connection, base: &Checkpoint, extra: &[Visit]) -> Checked<()> {
    let dropped = purged(db)?;
    let old: HashMap<_, _> = base
        .visits
        .iter()
        .map(|v| ((&v.kind, &v.subject, v.day), v))
        .collect();
    let mut insert=db.prepare(
        "INSERT INTO visits VALUES(?1,CASE WHEN ?1='point' THEN
            coalesce((SELECT merged_into FROM points WHERE id=?2),?2) ELSE ?2 END,?3,?4,?5,?6,?7)
         ON CONFLICT(kind,subject,day) DO UPDATE SET first_ms=min(first_ms,excluded.first_ms),
            last_ms=max(last_ms,excluded.last_ms),entries=entries+excluded.entries,duration_ms=duration_ms+excluded.duration_ms")?;
    for v in extra {
        if v.kind == "page" && dropped.contains(&v.subject) {
            continue;
        }
        let previous = old.get(&(&v.kind, &v.subject, v.day));
        let count = v.entries - previous.map_or(0, |v| v.entries);
        let ms = v.duration_ms - previous.map_or(0, |v| v.duration_ms);
        if count < 0 || ms < 0 {
            return Err("访问汇总已回退，请核对两端版本".into());
        }
        if count != 0 || ms != 0 {
            insert.execute(params![
                v.kind, v.subject, v.day, v.first_ms, v.last_ms, count, ms
            ])?;
        }
    }
    Ok(())
}

pub fn merge_statistics(
    ws: &mut Workspace,
    base: &Checkpoint,
    incoming: &Checkpoint,
) -> Checked<()> {
    if base.content != incoming.content {
        return Err("不能只合并访问记录".into());
    }
    let tx = ws.db.transaction()?;
    add_delta(&tx, base, &incoming.visits)?;
    incoming.confirm(&tx)?;
    tx.commit()?;
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Intent {
    folder: String,
    lineage: String,
    previous: String,
    head: String,
    digest: String,
}

pub struct Incoming {
    pub library: String,
    pub previous: String,
    pub head: String,
    pub info: Info,
    pub dir: TempDir,
}

impl Incoming {
    // No network operations after the editor grants this short application window.
    pub fn apply(self, ws: &mut Workspace) -> Checked<()> {
        ws.recover()?;
        let root = self.dir.path();
        let (incoming, info) = archive::verified(root)?;
        let base = read_base(&ws.db)?;
        if self.library != ws.id
            || self.previous != base.head
            || info.digest != self.info.digest
            || info.lineage != self.info.lineage
            || archive::snapshot(ws, &info.lineage)?.content != base.content
        {
            return Err("接收前本机内容或远端快照已变化，已暂停".into());
        }
        let intent = Intent {
            folder: root
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or("暂存目录无效")?
                .into(),
            lineage: info.lineage,
            previous: self.previous,
            head: self.head,
            digest: info.digest,
        };
        let folder = source(ws, &intent)?;
        if root != folder {
            return Err("快照暂存位置不符".into());
        }
        // Preflight both the old and new files before durably accepting the change.
        plan(ws, &incoming, false)?;
        let record = serde_json::to_string(&intent)?;
        let written=ws.db.execute("UPDATE vault SET receiving=? WHERE singleton=1 AND receiving IS NULL AND outgoing IS NULL",[record]);
        if !matches!(written, Ok(1)) || resume(ws).is_err() {
            // A commit error is not proof of rollback. Retain the recovery material.
            let _ = self.dir.keep();
            ws.reconnect()?;
            resume(ws)?;
            if read_base(&ws.db)?.head != intent.head {
                return Err("本次接收尚未确认，请重新核对".into());
            }
        }
        Ok(())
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

fn images(db: &Connection) -> Checked<HashSet<String>> {
    Ok(db
        .prepare("SELECT name FROM assets")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn pages(db: &Connection) -> Checked<HashMap<String, (i64, String)>> {
    Ok(db
        .prepare("SELECT id,revision,digest FROM notes")?
        .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect::<rusqlite::Result<_>>()?)
}

enum FileChange {
    Write {
        name: String,
        image: bool,
        old: Option<String>,
        new: String,
    },
    Delete {
        name: String,
        image: bool,
        expected: String,
    },
}

impl FileChange {
    fn apply(&self, ws: &Workspace, src: &Path) -> Checked<()> {
        match self {
            FileChange::Write {
                name,
                image,
                old,
                new,
            } => {
                let (input, parent, limit) = if *image {
                    (
                        src.join("assets"),
                        ws.root.join("notes/assets"),
                        IMAGE_LIMIT,
                    )
                } else {
                    (src.join("notes"), ws.root.join("notes"), TEXT_LIMIT)
                };
                check_dirs(&parent)?;
                check_dirs(&input)?;
                let bytes = read_file(&input.join(name), limit)?;
                if digest(&bytes) != *new {
                    return Err("接收暂存文件已改变".into());
                }
                let target = parent.join(name);
                let mut part = Builder::new()
                    .prefix(".mycloud-receive-")
                    .rand_bytes(16)
                    .tempfile_in(&parent)?;
                part.write_all(&bytes)?;
                part.as_file().sync_all()?;
                if let Some(old) = old {
                    if digest(&read_file(&target, limit)?) != *old {
                        return Err("原文已变化，未覆盖".into());
                    }
                    part.persist(&target).map_err(|e| e.error)?;
                } else {
                    part.persist_noclobber(&target).map_err(|e| e.error)?;
                }
                sync_dir(&parent)?;
                Ok(())
            }
            FileChange::Delete {
                name,
                image,
                expected,
            } => {
                let (parent, limit) = if *image {
                    (ws.root.join("notes/assets"), IMAGE_LIMIT)
                } else {
                    (ws.root.join("notes"), TEXT_LIMIT)
                };
                check_dirs(&parent)?;
                let target = parent.join(name);
                if checked(&target, false)? {
                    let bytes = read_file(&target, limit)?;
                    if *image {
                        check_image(name, &bytes)?;
                    } else if digest(&bytes) != *expected {
                        return Err("原文已变化，未覆盖".into());
                    }
                    fs::remove_file(&target)?;
                    sync_dir(&parent)?;
                }
                Ok(())
            }
        }
    }
}

fn versions(db: &Connection) -> Checked<(i64, i64)> {
    Ok(
        db.query_row("SELECT tree_version,point_version FROM library", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?,
    )
}

// A remote merge can legitimately move historical visits, never erase them.
// Compare against the shared baseline, not the as-yet unpushed local deltas.
pub(crate) fn check_totals(next: &Connection, base: &Checkpoint) -> Checked<()> {
    let dropped = purged(next)?;
    let destinations = next
        .prepare("SELECT id,merged_into FROM points WHERE merged_into IS NOT NULL")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let mut totals = HashMap::new();
    for v in &base.visits {
        if v.kind == "page" && dropped.contains(&v.subject) {
            continue;
        }
        let target = destinations.get(&v.subject).unwrap_or(&v.subject);
        let (entries, ms) = totals
            .entry((&v.kind, target, v.day))
            .or_insert((0_i64, 0_i64));
        *entries = entries.checked_add(v.entries).ok_or("访问统计溢出")?;
        *ms = ms.checked_add(v.duration_ms).ok_or("访问统计溢出")?;
    }
    let mut check=next.prepare(
        "SELECT 1 FROM visits WHERE kind=? AND subject=? AND day=? AND entries>=? AND duration_ms>=?"
    )?;
    for ((kind, subject, day), (entries, ms)) in totals {
        if !check.exists(params![kind, subject, day, entries, ms])? {
            return Err("远端缺少原访问汇总，接收已暂停".into());
        }
    }
    Ok(())
}

// An interrupted publish may expose a mixture of expected old and new bytes.
// Never accept a third version, an unregistered collision, or a missing original.
fn plan(ws: &Workspace, next: &Connection, resuming: bool) -> Checked<Vec<FileChange>> {
    let old = versions(&ws.db)?;
    let new = versions(next)?;
    if old.0 > new.0 || old.1 > new.1 {
        return Err("页面树或知识点版本回退".into());
    }
    let local_purged = purged(&ws.db)?;
    let remote_purged = purged(next)?;
    if !local_purged.is_subset(&remote_purged) {
        return Err("远端缺少已彻底删除的页面记录，不能自动接收".into());
    }
    // Historical removals cannot authorize deleting an image imported again later.
    let mut previous = removed_images(&ws.db)?;
    let mut removed = HashSet::new();
    for (note, name) in removed_images(next)? {
        if local_purged.contains(&note) {
            if !previous.remove(&(note, name)) {
                return Err("远端改写了已有的附件清理记录，不能自动接收".into());
            }
        } else {
            removed.insert(name);
        }
    }
    if !previous.is_empty() {
        return Err("远端缺少已有的附件清理记录，不能自动接收".into());
    }
    check_totals(next, &read_base(&ws.db)?)?;
    // Point merges and damaged anchors retain their original identities. Even
    // a self-consistent remote database may have dropped a local receipt target.
    let mut has_point = next.prepare("SELECT 1 FROM points WHERE id=?")?;
    for id in ws
        .db
        .prepare("SELECT id FROM points")?
        .query_map([], |r| r.get::<_, String>(0))?
    {
        if !has_point.exists([id?])? {
            return Err("远端缺少已有知识点，不能自动接收".into());
        }
    }
    let mut has_anchor = next.prepare("SELECT 1 FROM anchors WHERE id=? AND note=?")?;
    for pair in ws
        .db
        .prepare("SELECT id,note FROM anchors")?
        .query_map([], |r| Ok([r.get::<_, String>(0)?, r.get(1)?]))?
    {
        let pair = pair?;
        if remote_purged.contains(&pair[1]) {
            continue;
        }
        if !has_anchor.exists(pair)? {
            return Err("远端缺少已有锚点或来源不符，不能自动接收".into());
        }
    }
    let mut changes = vec![];
    let existing = images(&ws.db)?;
    let assets = images(next)?;
    for name in existing.difference(&assets) {
        if !removed.contains(name) {
            return Err("远端缺少本机登记的附件，且没有对应的新增清理记录".into());
        }
        if !valid_image_name(name) {
            return Err("附件名无效".into());
        }
        let path = ws.root.join("notes/assets").join(name);
        if checked(&path, false)? {
            check_image(name, &read_file(&path, IMAGE_LIMIT)?)?;
            changes.push(FileChange::Delete {
                image: true,
                expected: name[..64].to_owned(),
                name: name.clone(),
            });
        } else if !resuming {
            return Err("本机附件丢失，接收已暂停".into());
        }
    }
    for name in assets {
        if !valid_image_name(&name) {
            return Err("附件名无效".into());
        }
        let path = ws.root.join("notes/assets").join(&name);
        if existing.contains(&name) || resuming && checked(&path, false)? {
            check_image(&name, &read_file(&path, IMAGE_LIMIT)?)?;
        } else if checked(&path, false)? {
            return Err("新附件路径已被占用".into());
        } else {
            changes.push(FileChange::Write {
                image: true,
                new: name[..64].to_owned(),
                name,
                old: None,
            });
        }
    }
    let mut old = pages(&ws.db)?;
    for (id, (revision, new)) in pages(next)? {
        if !valid_id(&id) {
            return Err("页面标识无效".into());
        }
        let name = format!("{id}.md");
        let path = ws.root.join("notes").join(&name);
        let previous = old.remove(&id);
        if let Some((rev, hash)) = &previous
            && (*rev > revision || *rev == revision && hash != &new)
        {
            return Err("远端修订回退或同一修订正文不同".into());
        }
        let previous = previous.map(|(_, hash)| hash);
        if checked(&path, false)? {
            let actual = digest(&read_file(&path, TEXT_LIMIT)?);
            if actual == new && (resuming || previous.as_ref() == Some(&new)) {
                continue;
            }
            if Some(&actual) != previous.as_ref() {
                return Err("发现外部改动，未覆盖本机文件".into());
            }
        } else if previous.is_some() {
            return Err("本机原文丢失，接收已暂停".into());
        }
        changes.push(FileChange::Write {
            name,
            image: false,
            old: previous,
            new,
        });
    }
    for (id, (_, previous)) in old {
        if !remote_purged.contains(&id) {
            return Err("远端缺少本机页面，不能按删除处理".into());
        }
        if !valid_id(&id) {
            return Err("页面标识无效".into());
        }
        let name = format!("{id}.md");
        let path = ws.root.join("notes").join(&name);
        if checked(&path, false)? {
            let actual = digest(&read_file(&path, TEXT_LIMIT)?);
            if actual != previous {
                return Err("发现外部改动，未覆盖本机文件".into());
            }
            changes.push(FileChange::Delete {
                name,
                image: false,
                expected: previous,
            });
        } else if !resuming {
            return Err("本机原文丢失，接收已暂停".into());
        }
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
        || archive::snapshot(ws, &op.lineage)?.content != base.content
    {
        return Err("接收记录与快照或本机版本不一致，已保留现场".into());
    }
    let next = Checkpoint::read(op.head, &info, &root)?;
    let extra = visits(&ws.db)?;
    for file in plan(ws, &data, true)? {
        file.apply(ws, &root)?
    }
    ws.check()?;
    let incoming_purged = purged(&data)?;
    let tx = ws.db.transaction()?;
    // A normal fast-forward keeps this installation's receipts and identity.
    // Deferral permits replacing the projections referenced by those receipts.
    tx.execute_batch(
        "PRAGMA defer_foreign_keys=ON;
        DELETE FROM point_references; DELETE FROM point_aliases; DELETE FROM point_bindings;
        DELETE FROM points; DELETE FROM note_links; DELETE FROM link_index;
        DELETE FROM anchors; DELETE FROM notes; DELETE FROM assets; DELETE FROM visits;
        DELETE FROM purged_assets; DELETE FROM purged_notes; DELETE FROM map_islands;",
    )?;
    for id in &incoming_purged {
        tx.execute(
            "DELETE FROM operations WHERE note=? AND pending IS NULL",
            [id],
        )?;
    }
    if archive::import(&tx, &root)? != info {
        return Err("接收中元数据已变化".into());
    }
    add_delta(&tx, &base, &extra)?;
    references::rebuild(&tx, &ws.root)?;
    next.confirm(&tx)?;
    tx.execute("UPDATE vault SET receiving=NULL WHERE singleton=1", [])?;
    if workspace::inspect(&tx)? != ws.id {
        return Err("接收后知识库身份不符".into());
    }
    tx.commit()?;
    ws.index = Default::default();
    Ok(())
}
