//! Trash is metadata only. Extraction is the only tree operation that updates
//! two documents; both files are checked before publishing either one.
use crate::files::{
    Checked, TEXT_LIMIT, checked, create, digest, images, read_file, sync_dir, valid_image_name,
};
use crate::workspace::Workspace;
use crate::{points, references, store};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

pub(crate) const SCHEMA: &str = "
    ALTER TABLE tree_operations RENAME TO old_tree_operations;
    CREATE TABLE tree_operations(
        request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
        action TEXT NOT NULL CHECK(action IN ('create','rename','move','delete','restore','extract')),
        note TEXT NOT NULL, tree_version INTEGER NOT NULL UNIQUE, pending TEXT
        CHECK(pending IS NULL OR action IN ('create','extract'))
    );
    INSERT INTO tree_operations SELECT * FROM old_tree_operations;
    DROP TABLE old_tree_operations;
    CREATE UNIQUE INDEX one_tree_pending ON tree_operations((1)) WHERE pending IS NOT NULL;";

pub(crate) const SCHEMA_V6: &str = "
    CREATE TABLE purged_notes(
        id TEXT PRIMARY KEY NOT NULL,
        purged_at TEXT NOT NULL
    );
    ALTER TABLE tree_operations RENAME TO old_tree_operations;
    CREATE TABLE tree_operations(
        request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
        action TEXT NOT NULL CHECK(action IN ('create','rename','move','delete','restore','extract','purge')),
        note TEXT NOT NULL, tree_version INTEGER NOT NULL UNIQUE, pending TEXT
        CHECK(pending IS NULL OR action IN ('create','extract','purge'))
    );
    INSERT INTO tree_operations SELECT * FROM old_tree_operations;
    DROP TABLE old_tree_operations;
    CREATE UNIQUE INDEX one_tree_pending ON tree_operations((1)) WHERE pending IS NOT NULL;";

pub(crate) const SCHEMA_V7: &str = "
    CREATE TABLE map_islands(
        note TEXT PRIMARY KEY NOT NULL REFERENCES notes(id)
    );
    ALTER TABLE tree_operations RENAME TO old_tree_operations;
    CREATE TABLE tree_operations(
        request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
        action TEXT NOT NULL CHECK(action IN ('create','rename','move','delete','restore','extract','purge','island')),
        note TEXT NOT NULL, tree_version INTEGER NOT NULL UNIQUE, pending TEXT
        CHECK(pending IS NULL OR action IN ('create','extract','purge'))
    );
    INSERT INTO tree_operations SELECT * FROM old_tree_operations;
    DROP TABLE old_tree_operations;
    CREATE UNIQUE INDEX one_tree_pending ON tree_operations((1)) WHERE pending IS NOT NULL;";

pub fn query(ws: &mut Workspace, op: &str, args: &Value) -> Checked<Value> {
    if op == "organize.trash" {
        let mut stmt = ws.db.prepare(
            "SELECT id,title,revision,deleted_at,parent FROM notes
            WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC,id",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(json!({
                    "id":row.get::<_,String>(0)?, "title":row.get::<_,String>(1)?,
                    "revision":row.get::<_,i64>(2)?, "deletedAt":row.get::<_,String>(3)?,
                    "parent":row.get::<_,Option<String>>(4)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(json!({"treeVersion":ws.tree_version()?,"notes":rows}));
    }
    let id = args["id"].as_str().ok_or("请选择原页面")?;
    match op {
        "organize.deletion" => deletion(ws, id),
        "organize.purge" => Ok(purge_info(ws, id)?.0),
        "organize.targets" => references::query(ws, "targets", args),
        "organize.extraction" => {
            let start = serde_json::from_value(args["start"].clone())?;
            Ok(extract(ws, id, start, "章节", "preview")?.info)
        }
        _ => Err("未知的页面整理操作".into()),
    }
}

fn checksum(value: impl Serialize) -> Checked<String> {
    Ok(digest(&serde_json::to_vec(&value)?))
}

fn preview(ws: &Workspace, id: &str) -> Checked<(Value, String)> {
    let title: String = ws
        .db
        .query_row(
            "SELECT title FROM notes WHERE id=? AND deleted_at IS NULL",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or("原页已移除")?;
    let (revision, text) = store::document(ws, id)?;
    let backlinks = references::backlinks(&ws.db, id)?;
    Ok((
        json!({"id":id,"title":title,"revision":revision,"treeVersion":ws.tree_version()?,"backlinks":backlinks}),
        text,
    ))
}

// A local anchor can be repaired without changing the revision or the visible
// backlink. Include the resolved coordinates in the confirmation as well.
fn anchors(db: &Connection, id: &str) -> Checked<Vec<Value>> {
    let mut stmt = db
        .prepare("SELECT id,kind,state,start,end,revision FROM anchors WHERE note=? ORDER BY id")?;
    let rows = stmt.query_map([id], |r| {
        Ok(json!([
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, Option<i64>>(4)?,
            r.get::<_, i64>(5)?
        ]))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn deletion(ws: &Workspace, id: &str) -> Checked<Value> {
    let (mut info, _) = preview(ws, id)?;
    let mut stmt = ws.db.prepare(
        "SELECT id,title FROM notes WHERE parent=? AND deleted_at IS NULL ORDER BY position",
    )?;
    info["children"] = Value::Array(
        stmt.query_map([id], |row| {
            Ok(json!({
                "id":row.get::<_,String>(0)?,"title":row.get::<_,String>(1)?
            }))
        })?
        .collect::<Result<_, _>>()?,
    );
    info["token"] = Value::String(checksum((&info, anchors(&ws.db, id)?))?);
    Ok(info)
}

pub(crate) fn check_deletion(
    ws: &Workspace,
    id: &str,
    revision: i64,
    token: &str,
    parent: Option<&str>,
) -> Checked<()> {
    let info = deletion(ws, id)?;
    if info["revision"] != revision || info["token"] != token {
        return Err("页面或引用影响已变化，请重新核对后再删除".into());
    }
    let mut conflict = ws.db.prepare(
        "SELECT 1 FROM notes c JOIN notes s ON c.title=s.title
        WHERE c.parent=?1 AND s.parent IS ?2 AND s.id<>?1
        AND c.deleted_at IS NULL AND s.deleted_at IS NULL",
    )?;
    if conflict.exists(params![id, parent])? {
        return Err("子页安置位置已有同名页面，请先改名或选择其他位置".into());
    }
    Ok(())
}

pub(crate) fn delete(
    db: &Connection,
    id: &str,
    parent: Option<&str>,
    position: i64,
) -> Checked<()> {
    db.execute(
        "UPDATE notes SET deleted_at=strftime('%Y-%m-%d %H:%M:%f','now','+8 hours') WHERE id=?",
        [id],
    )?;
    // Active sibling positions are contiguous and one-based. Do not pull any
    // previously removed descendants into the new destination.
    db.execute(
        "UPDATE notes SET parent=?,position=position-1+? WHERE parent=? AND deleted_at IS NULL",
        params![parent, position, id],
    )?;
    Ok(())
}

fn check_assets(ws: &Workspace, text: &str) -> Checked<()> {
    let mut size = text.len();
    if size as u64 > TEXT_LIMIT {
        return Err("正文超出大小限制".into());
    }
    for name in images(text)? {
        if !store::registered(ws, &name)? {
            return Err("原页引用了未登记的图片".into());
        }
        let data = store::read_image(&ws.root.join("notes/assets").join(&name), &name)?;
        store::count_image(&mut size, data.len())?;
    }
    Ok(())
}

pub(crate) fn check_restore(ws: &Workspace, id: &str) -> Checked<()> {
    let (_, text) = store::document(ws, id)?;
    check_assets(ws, &text)
}

pub(crate) fn restore(
    db: &Connection,
    id: &str,
    title: &str,
    parent: Option<&str>,
    position: i64,
) -> Checked<()> {
    let revision = db.query_row(
        "UPDATE notes SET title=?,parent=?,position=?,deleted_at=NULL,revision=revision+1
        WHERE id=? AND deleted_at IS NOT NULL RETURNING revision",
        params![title, parent, position, id],
        |r| r.get(0),
    )?;
    references::restore(db, id, revision)
}

const PURGE_BLOCKED: &str = "仍有知识点依赖此页，请先在知识云图中调整其依据或归属后再彻底删除";

fn other_note_images(ws: &Workspace, exclude: &str) -> Checked<BTreeSet<String>> {
    let mut used = BTreeSet::new();
    let mut stmt = ws
        .db
        .prepare("SELECT id FROM notes WHERE id<>? ORDER BY id")?;
    for row in stmt.query_map([exclude], |r| r.get::<_, String>(0))? {
        let other = row?;
        let (_, text) = store::document(ws, &other)?;
        used.extend(images(&text)?);
    }
    Ok(used)
}

fn purge_info(ws: &Workspace, id: &str) -> Checked<(Value, String, Vec<String>)> {
    let (title, revision, file_digest, deleted_at): (String, i64, String, String) = ws
        .db
        .query_row(
            "SELECT title,revision,digest,deleted_at FROM notes WHERE id=? AND deleted_at IS NOT NULL",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or("该页面不在回收站中")?;
    let (doc_rev, text) = store::document(ws, id)?;
    if doc_rev != revision {
        return Err("页面修订不一致，请刷新后核对".into());
    }
    let blocking_points = points::backlinks(&ws.db, id)?;
    let backlinks = references::incoming_any(&ws.db, id)?;
    let mut candidates = BTreeSet::new();
    for name in images(&text)? {
        if store::registered(ws, &name)? {
            candidates.insert(name);
        }
    }
    let mut orphan_assets = Vec::new();
    if !candidates.is_empty() {
        let used_elsewhere = other_note_images(ws, id)?;
        let assets_dir = ws.root.join("notes/assets");
        for name in candidates {
            if !used_elsewhere.contains(&name) {
                store::read_image(&assets_dir.join(&name), &name)?;
                orphan_assets.push(name);
            }
        }
    }
    let blocked = if blocking_points.is_empty() {
        Value::Null
    } else {
        json!(PURGE_BLOCKED)
    };
    let mut info = json!({
        "id": id,
        "title": title,
        "revision": revision,
        "deletedAt": deleted_at,
        "treeVersion": ws.tree_version()?,
        "blocked": blocked,
        "blockingPoints": blocking_points,
        "backlinks": backlinks,
        "orphanAssets": orphan_assets.len(),
    });
    info["token"] = Value::String(checksum((
        &info,
        &file_digest,
        &orphan_assets,
        anchors(&ws.db, id)?,
    ))?);
    Ok((info, file_digest, orphan_assets))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PurgePlan {
    digest: String,
    assets: Vec<String>,
    seal: String,
}

impl PurgePlan {
    fn seal(&self, hash: &str, id: &str, revision: i64) -> Checked<String> {
        checksum((hash, id, revision, &self.digest, &self.assets))
    }
}

pub(crate) fn purge_prepare(
    ws: &Workspace,
    id: &str,
    revision: i64,
    token: &str,
    hash: &str,
) -> Checked<PurgePlan> {
    let (info, file_digest, assets) = purge_info(ws, id)?;
    if info["revision"] != revision || info["token"] != token {
        return Err("页面或关联状态已变化，请重新核对后再彻底删除".into());
    }
    if let Some(reason) = info["blocked"].as_str() {
        return Err(reason.into());
    }
    if ws
        .db
        .prepare("SELECT 1 FROM operations WHERE pending IS NOT NULL")?
        .exists([])?
    {
        return Err("请先完成未决正文保存再彻底删除".into());
    }
    let mut plan = PurgePlan {
        digest: file_digest,
        assets,
        seal: String::new(),
    };
    plan.seal = plan.seal(hash, id, revision)?;
    Ok(plan)
}

pub(crate) fn purge_execute(
    ws: &mut Workspace,
    id: &str,
    revision: i64,
    hash: &str,
    plan: PurgePlan,
    request_id: &str,
    base: i64,
) -> Checked<()> {
    if plan.seal != plan.seal(hash, id, revision)? {
        return Err("未完成的彻底删除记录校验失败，已保留现场".into());
    }
    let matches_row = ws
        .db
        .prepare(
            "SELECT 1 FROM notes WHERE id=? AND revision=? AND digest=? AND deleted_at IS NOT NULL",
        )?
        .exists(params![id, revision, plan.digest])?;
    if !matches_row {
        return Err("未完成的彻底删除与页面不符，已保留现场".into());
    }
    let still_referenced = ws
        .db
        .prepare(
            "SELECT 1 FROM points WHERE home=?1 AND merged_into IS NULL
             UNION ALL SELECT 1 FROM point_bindings b JOIN points p ON p.id=b.point
               WHERE b.note=?1 AND p.merged_into IS NULL
             UNION ALL SELECT 1 FROM point_references r JOIN points p ON p.id=r.source
               WHERE r.note=?1 AND p.merged_into IS NULL",
        )?
        .exists([id])?;
    if still_referenced {
        return Err("仍有知识点依赖此页，已停止彻底删除并保留现场".into());
    }
    let notes_dir = ws.root.join("notes");
    let md_path = notes_dir.join(format!("{id}.md"));
    if checked(&md_path, false)? {
        let bytes = read_file(&md_path, TEXT_LIMIT)?;
        if digest(&bytes) != plan.digest {
            return Err("页面原文出现外部改动，已停止彻底删除并保留现场".into());
        }
        fs::remove_file(&md_path)?;
        sync_dir(&notes_dir)?;
    }
    if !plan.assets.is_empty() {
        let used_elsewhere = other_note_images(ws, id)?;
        let assets_dir = ws.root.join("notes/assets");
        for name in &plan.assets {
            if !valid_image_name(name)
                || !store::registered(ws, name)?
                || used_elsewhere.contains(name)
            {
                return Err("待清理附件状态不符，已停止彻底删除并保留现场".into());
            }
            let img_path = assets_dir.join(name);
            if checked(&img_path, false)? {
                store::read_image(&img_path, name)?;
                fs::remove_file(&img_path)?;
            }
        }
        sync_dir(&assets_dir)?;
    }
    let tx = ws.db.transaction()?;
    if tx
        .prepare("SELECT 1 FROM notes WHERE parent=? AND deleted_at IS NULL")?
        .exists([id])?
    {
        return Err("页面仍存在活动子页，已停止彻底删除".into());
    }
    tx.execute(
        "UPDATE notes SET parent=NULL WHERE parent=? AND deleted_at IS NOT NULL",
        [id],
    )?;
    tx.execute(
        "UPDATE points SET home=NULL WHERE home=? AND merged_into IS NOT NULL",
        [id],
    )?;
    tx.execute("DELETE FROM note_links WHERE source=?", [id])?;
    tx.execute("DELETE FROM link_index WHERE source=?", [id])?;
    tx.execute("DELETE FROM anchors WHERE note=?", [id])?;
    tx.execute(
        "DELETE FROM operations WHERE note=? AND pending IS NULL",
        [id],
    )?;
    tx.execute("DELETE FROM visits WHERE kind='page' AND subject=?", [id])?;
    if ws.version >= 7 {
        tx.execute("DELETE FROM map_islands WHERE note=?", [id])?;
    }
    for name in &plan.assets {
        tx.execute("DELETE FROM assets WHERE name=?", [name])?;
    }
    if tx.execute(
        "DELETE FROM notes WHERE id=? AND deleted_at IS NOT NULL AND revision=? AND digest=?",
        params![id, revision, plan.digest],
    )? != 1
    {
        return Err("未能核对彻底删除的页面".into());
    }
    tx.execute(
        "INSERT INTO purged_notes(id,purged_at) VALUES(?,strftime('%Y-%m-%d %H:%M:%f','now','+8 hours'))",
        [id],
    )?;
    if tx.execute(
        "UPDATE library SET tree_version=tree_version+1 WHERE singleton=1 AND tree_version=?",
        [base],
    )? != 1
    {
        return Err("页面树已更新，无法提交本次变更".into());
    }
    if tx.execute(
        "UPDATE tree_operations SET pending=NULL WHERE request=? AND pending IS NOT NULL",
        [request_id],
    )? != 1
    {
        return Err("未能确认彻底删除凭据".into());
    }
    tx.commit()?;
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Extraction {
    pub id: String,
    pub title: String,
    start: usize,
    revision: i64,
    token: String,
}

struct Prepared {
    info: Value,
    original: String,
    child: String,
    updated: String,
    mapping: Value,
}

// Keep the source line ending after the chapter on the original page.
// Neither UTF-8 text nor mixed CRLF/LF separators are normalized on disk.
fn span(text: &str, start: usize, end: usize) -> Checked<(usize, usize)> {
    let (mut line, mut first) = (0, 0);
    let bytes = text.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        let eol = if bytes[pos] == b'\r' && bytes.get(pos + 1) == Some(&b'\n') {
            2
        } else if matches!(bytes[pos], b'\r' | b'\n') {
            1
        } else {
            pos += 1;
            continue;
        };
        line += 1;
        if line == end {
            return Ok((first, pos));
        }
        pos += eol;
        if line == start {
            first = pos;
        }
    }
    if line + 1 != end || start >= end {
        return Err("章节边界已变化".into());
    }
    Ok((first, pos))
}

fn extract(
    ws: &Workspace,
    id: &str,
    start: usize,
    title: &str,
    child_id: &str,
) -> Checked<Prepared> {
    let (mut info, original) = preview(ws, id)?;
    let section = references::choices(&original)
        .into_iter()
        .find(|c| c["kind"] == "section" && c["start"] == start)
        .ok_or("未找到完整的标题章节")?;
    let end: usize = serde_json::from_value(section["end"].clone())?;
    let (first, last) = span(&original, start, end)?;
    let mut label = String::new();
    for ch in title.trim().chars() {
        if "\\[]`*_~<>&$|".contains(ch) {
            label.push('\\');
        }
        label.push(ch);
    }
    let updated = format!(
        "{}[{}]({}.md){}",
        &original[..first],
        label,
        child_id,
        &original[last..]
    );
    let child = original[first..last].to_owned();
    info["label"] = section["label"].clone();
    info["start"] = json!(start);
    info["end"] = json!(end);
    info["blocked"] = Value::Null;

    let mapping = references::extraction(&ws.db, id, &original, &updated, start, end)?;
    let targets = check_links(ws, id, &original, &updated, &child, child_id, start..end)?;
    // Reference definitions may sit on either side of the cut. Compare
    // occurrences on each output, shifting the suffix past the new link.
    let mut moved = Vec::new();
    let mut retained = Vec::new();
    for (at, name) in references::image_uses(&original) {
        if (first..last).contains(&at) {
            moved.push((at - first, name));
        } else if at >= last {
            retained.push((updated.len() - (original.len() - at), name));
        } else {
            retained.push((at, name));
        }
    }
    if moved.iter().any(|(_, name)| name.is_none()) || moved != references::image_uses(&child) {
        return Err("章节含无法独立读取的图片，请检查图片路径和引用定义".into());
    }
    if retained != references::image_uses(&updated) {
        return Err("章节边界会改变图片引用，请先检查原文".into());
    }
    check_assets(ws, &updated)?;
    check_assets(ws, &child)?;
    let original = digest(original.as_bytes());
    info["token"] = Value::String(checksum((&info, &original, &mapping, targets))?);
    Ok(Prepared {
        info,
        original,
        child,
        updated,
        mapping,
    })
}

// A new heading can be nested in an HTML comment or follow a reference
// definition. Do not infer the output link set from line numbers alone.
fn check_links(
    ws: &Workspace,
    id: &str,
    original: &str,
    updated: &str,
    child: &str,
    child_id: &str,
    lines: std::ops::Range<usize>,
) -> Checked<Vec<Value>> {
    let mut moved = Vec::new();
    let mut retained = Vec::new();
    let mut targets = Vec::new();
    for mut link in references::links(original) {
        let line: usize = serde_json::from_value(link["line"].clone())?;
        if lines.contains(&line) {
            let target = link["note"].as_str().ok_or("无法核实链接目标")?;
            let basis = references::active(&ws.db, target)?;
            let anchor = link["anchor"].as_str();
            let location = if let Some(key) = anchor {
                let range = ws.db.query_row(
                    "SELECT start,end FROM anchors WHERE note=? AND id=? AND revision=? AND state='ok'",
                    params![target,key,basis],
                    |r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)),
                ).optional()?.ok_or("章节包含失效锚点，请先修复")?;
                Some(range)
            } else {
                None
            };
            if link["embed"] == true {
                let preview =
                    references::query(ws, "preview", &json!({"id":target,"anchor":anchor}))?;
                if !complete(&preview, id) {
                    return Err("章节嵌入不完整或依赖原页，请先核对".into());
                }
                targets.push(json!(checksum(preview)?));
            }
            targets.push(json!([basis, location]));
            link["line"] = json!(line - lines.start);
            moved.push(link);
        } else {
            if line >= lines.end {
                link["line"] = json!(line - (lines.len() - 1));
            }
            retained.push(link);
        }
    }
    let mut revised = references::links(updated);
    let probe = format!("{child}\n[boundary](boundary.md)");
    let mut moved_probe = references::links(&probe);
    let introduced = |entry: &Value, target: &str, line: usize| {
        entry["note"] == target
            && entry["line"] == line
            && entry["anchor"].is_null()
            && entry["embed"] == false
    };
    let correct = if let Some(index) = revised
        .iter()
        .position(|entry| introduced(entry, child_id, lines.start))
    {
        revised.remove(index);
        retained == revised
    } else {
        false
    };
    if !correct
        || moved != references::links(child)
        || !moved_probe
            .pop()
            .is_some_and(|entry| introduced(&entry, "boundary", lines.len()))
        || moved_probe != moved
    {
        return Err("章节边界会改变链接或嵌入的含义，请先检查原文".into());
    }
    Ok(targets)
}

fn complete(preview: &Value, id: &str) -> bool {
    preview["id"] != id
        && preview["state"] == "ok"
        && preview["parts"].as_array().is_some_and(|parts| {
            parts
                .iter()
                .all(|v| v.get("embed").is_none_or(|inner| complete(inner, id)))
        })
}

// Only the two staged Markdown files contain user text. A sealed plan outlives
// either rename, so recovery never has to guess the previous source from disk.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    batch: String,
    original: String,
    updated: String,
    child: String,
    mapping: Value,
    seal: String,
}

impl Plan {
    fn seal(&self, hash: &str) -> Checked<String> {
        checksum((
            hash,
            &self.batch,
            &self.original,
            &self.updated,
            &self.child,
            &self.mapping,
        ))
    }
}

pub(crate) struct Published {
    pub child: String,
    updated: String,
    plan: Plan,
}

impl Extraction {
    pub(crate) fn prepare(&self, ws: &Workspace, child_id: &str, hash: &str) -> Checked<Plan> {
        let prepared = extract(ws, &self.id, self.start, &self.title, child_id)?;
        if prepared.info["revision"] != self.revision || prepared.info["token"] != self.token {
            return Err("原页或引用影响已变化，请重新核对".into());
        }
        let batch: String = ws
            .db
            .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        let notes = ws.root.join("notes");
        create(
            &notes.join(format!(".{batch}-{child_id}.md")),
            prepared.child.as_bytes(),
        )?;
        create(
            &notes.join(format!(".{batch}-{}.md", self.id)),
            prepared.updated.as_bytes(),
        )?;
        sync_dir(&notes)?;
        let mut plan = Plan {
            batch,
            original: prepared.original,
            updated: digest(prepared.updated.as_bytes()),
            child: digest(prepared.child.as_bytes()),
            mapping: prepared.mapping,
            seal: String::new(),
        };
        plan.seal = plan.seal(hash)?;
        let child = Publication::inspect(&notes, child_id, &plan.batch, &plan.child, None)?;
        let source = Publication::inspect(
            &notes,
            &self.id,
            &plan.batch,
            &plan.updated,
            Some(&plan.original),
        )?;
        if child.staged.is_none() || source.staged.is_none() {
            return Err("提取目标已被外部修改，操作未受理".into());
        }
        Ok(plan)
    }

    pub(crate) fn publish(
        &self,
        ws: &Workspace,
        child_id: &str,
        hash: &str,
        plan: Plan,
    ) -> Checked<Published> {
        let mut source = ws.db.prepare(
            "SELECT 1 FROM notes WHERE id=? AND revision=? AND digest=? AND deleted_at IS NULL",
        )?;
        if plan.batch.len() != 32
            || !plan.batch.bytes().all(|c| c.is_ascii_hexdigit())
            || plan.seal != plan.seal(hash)?
            || !source.exists(params![self.id, self.revision, plan.original])?
        {
            return Err("未完成的提取与页面不符，已保留现场".into());
        }
        let notes = ws.root.join("notes");
        let child = Publication::inspect(&notes, child_id, &plan.batch, &plan.child, None)?;
        let source = Publication::inspect(
            &notes,
            &self.id,
            &plan.batch,
            &plan.updated,
            Some(&plan.original),
        )?;
        check_assets(ws, &child.text)?;
        check_assets(ws, &source.text)?;
        let child = child.publish(&notes, &plan.child)?;
        let updated = source.publish(&notes, &plan.updated)?;
        Ok(Published {
            child,
            updated,
            plan,
        })
    }

    pub(crate) fn confirm(
        &self,
        db: &Connection,
        child_id: &str,
        outputs: Published,
    ) -> Checked<()> {
        if db.execute(
            "UPDATE notes SET digest=?,revision=revision+1 WHERE id=? AND revision=? AND digest=?",
            params![
                outputs.plan.updated,
                self.id,
                self.revision,
                outputs.plan.original
            ],
        )? != 1
        {
            return Err("未能核对提取前的页面".into());
        }
        references::apply(db, &self.id, self.revision + 1, &outputs.plan.mapping)?;
        references::reindex(db, &self.id, &outputs.updated)?;
        references::reindex(db, child_id, &outputs.child)
    }
}

struct Publication {
    target: PathBuf,
    staged: Option<PathBuf>,
    text: String,
}

impl Publication {
    fn inspect(
        dir: &Path,
        id: &str,
        batch: &str,
        expected: &str,
        old: Option<&str>,
    ) -> Checked<Self> {
        let target = dir.join(format!("{id}.md"));
        if checked(&target, false)? {
            let bytes = read_file(&target, TEXT_LIMIT)?;
            let hash = digest(&bytes);
            if hash == expected {
                return Ok(Self {
                    target,
                    staged: None,
                    text: String::from_utf8(bytes)?,
                });
            }
            if old != Some(hash.as_str()) {
                return Err("提取目标出现第三种内容，已停止并保留现场".into());
            }
        } else if old.is_some() {
            return Err("提取原页已丢失，已停止并保留现场".into());
        }
        let stage = dir.join(format!(".{batch}-{id}.md"));
        let bytes = read_file(&stage, TEXT_LIMIT)?;
        if digest(&bytes) != expected {
            return Err("提取暂存内容校验失败，已保留现场".into());
        }
        Ok(Self {
            target,
            staged: Some(stage),
            text: String::from_utf8(bytes)?,
        })
    }

    fn publish(self, dir: &Path, expected: &str) -> Checked<String> {
        if let Some(stage) = self.staged {
            fs::rename(stage, &self.target)?;
        }
        sync_dir(dir)?;
        if digest(&read_file(&self.target, TEXT_LIMIT)?) != expected {
            return Err("发布后未能核实文件，已保留现场".into());
        }
        Ok(self.text)
    }
}
