//! A save publishes immutable images and one Markdown file. SQLite records
//! the intent before any rename, then commits the revision and receipt together.
use crate::files::{
    Checked, IMAGE_LIMIT, TEXT_LIMIT, check_image, checked, create, digest, images, read_file,
    sync_dir, valid_id, valid_image_name,
};
use crate::references::{self, Edit};
use crate::workspace::Workspace;
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use uuid::Uuid;

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;

#[derive(Deserialize, Serialize)]
pub struct Asset {
    pub name: String,
    pub data: String,
}

#[derive(Serialize)]
pub struct Note {
    id: String,
    revision: i64,
    text: String,
    assets: Vec<Asset>,
}

#[derive(Serialize)]
pub struct Page {
    pub id: String,
    pub title: String,
    pub parent: Option<String>,
    pub position: i64,
    pub revision: i64,
    pub island: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Save {
    pub library: String,
    id: String,
    request_id: String,
    base: i64,
    text: String,
    assets: Vec<Asset>,
    edits: Option<Vec<Edit>>,
    confirmation: Option<String>,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    library: String,
    id: String,
    request_id: String,
    revision: i64,
}

#[derive(Debug, Serialize)]
pub struct Failure {
    kind: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    impact: Option<serde_json::Value>,
}

impl Failure {
    pub fn rejected(error: Box<dyn std::error::Error>) -> Self {
        Self {
            kind: "rejected",
            impact: error
                .downcast_ref::<references::Impact>()
                .map(|err| err.0.clone()),
            message: describe(error),
        }
    }

    pub fn unknown() -> Self {
        Self {
            kind: "unknown",
            impact: None,
            message: "写入结果待核，请保留当前输入并核对原操作".into(),
        }
    }
}

pub fn describe(error: Box<dyn std::error::Error>) -> String {
    if error.is::<std::io::Error>() {
        "无法访问知识库文件，请检查权限、文件完整性与可用空间".into()
    } else if error.is::<rusqlite::Error>() || error.is::<serde_json::Error>() {
        "无法核实数据库或保存记录，请保留原库".into()
    } else {
        error.to_string()
    }
}

#[derive(Serialize, Deserialize)]
struct Plan {
    batch: String,
    old: String,
    new: String,
    supplied: BTreeSet<String>,
    // Only pending operations carry the mapping. Completed receipts retain
    // hashes, not the edit history or a second copy of the document.
    intent: Option<String>,
    #[serde(default)]
    anchors: serde_json::Value,
    seal: Option<String>,
}

impl Plan {
    fn checksum(&self, hash: &str) -> Checked<String> {
        Ok(digest(&serde_json::to_vec(&(
            hash,
            &self.batch,
            &self.old,
            &self.anchors,
        ))?))
    }
}

fn fingerprint(
    library: &str,
    request: &str,
    id: &str,
    base: i64,
    new: &str,
    supplied: &BTreeSet<String>,
    intent: Option<&str>,
) -> Checked<String> {
    let core = (library, request, id, base, new, supplied);
    // A lost D2/D3 response must still resolve with its original fingerprint.
    Ok(digest(&match intent {
        Some(hash) => serde_json::to_vec(&(core, hash))?,
        None => serde_json::to_vec(&core)?,
    }))
}

pub(crate) fn request_valid(request: &str) -> bool {
    Uuid::parse_str(request).is_ok_and(|uuid| uuid.to_string() == request)
}

struct Verified {
    fingerprint: String,
    intent: Option<String>,
    new: String,
    supplied: BTreeMap<String, Vec<u8>>,
}

impl Save {
    fn validate(&self, library: &str) -> Checked<Verified> {
        if self.library != library
            || !valid_id(&self.id)
            || !request_valid(&self.request_id)
            || self.base < 1
            || self.base >= 9_007_199_254_740_991
        {
            return Err("知识库、页面或保存标识无效".into());
        }
        if self.text.len() as u64 > TEXT_LIMIT || self.assets.len() > 256 {
            return Err("正文或新增图片数量超出限制".into());
        }
        let mut supplied = BTreeMap::new();
        let mut size = self.text.len();
        for item in &self.assets {
            size += item.data.len();
            if size > PAGE_LIMIT
                || !valid_image_name(&item.name)
                || supplied.contains_key(&item.name)
            {
                return Err("图片名称重复、无效或本次提交超过 40 MiB".into());
            }
            let bytes = STANDARD.decode(&item.data).map_err(|_| "图片编码无效")?;
            check_image(&item.name, &bytes)?;
            supplied.insert(item.name.clone(), bytes);
        }
        let new = digest(self.text.as_bytes());
        let intent = if self.edits.is_none() && self.confirmation.is_none() {
            None
        } else {
            Some(digest(&serde_json::to_vec(&(
                &self.edits,
                &self.confirmation,
            ))?))
        };
        let fingerprint = fingerprint(
            library,
            &self.request_id,
            &self.id,
            self.base,
            &new,
            &supplied.keys().cloned().collect(),
            intent.as_deref(),
        )?;
        Ok(Verified {
            fingerprint,
            intent,
            new,
            supplied,
        })
    }
}

pub(crate) fn read_image(path: &Path, name: &str) -> Checked<Vec<u8>> {
    let data = read_file(path, IMAGE_LIMIT)?;
    check_image(name, &data)?;
    Ok(data)
}

// D2 returns all images with the note. Bound the whole page, not just the
// latest submission, until the editor can load attachments on demand.
const PAGE_LIMIT: usize = 40 * 1024 * 1024;

pub(crate) fn count_image(total: &mut usize, bytes: usize) -> Checked<()> {
    *total += bytes.div_ceil(3) * 4;
    if *total > PAGE_LIMIT {
        return Err("本篇正文与图片编码后合计超过 40 MiB，请减少图片".into());
    }
    Ok(())
}

pub(crate) fn registered(ws: &Workspace, name: &str) -> Checked<bool> {
    Ok(ws.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM assets WHERE name=?)",
        [name],
        |r| r.get(0),
    )?)
}

pub(crate) fn document(ws: &Workspace, id: &str) -> Checked<(i64, String)> {
    document_at(&ws.db, &ws.root, id)
}

pub(crate) fn document_at(
    db: &rusqlite::Connection,
    root: &Path,
    id: &str,
) -> Checked<(i64, String)> {
    if !valid_id(id) {
        return Err("页面标识无效".into());
    }
    let (revision, expected): (i64, String) = db
        .query_row("SELECT revision,digest FROM notes WHERE id=?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?
        .ok_or("找不到这篇笔记")?;
    let bytes = read_file(&root.join("notes").join(format!("{id}.md")), TEXT_LIMIT)?;
    if digest(&bytes) != expected {
        return Err("正文存在外部改动，请保留文件并核对".into());
    }
    Ok((
        revision,
        String::from_utf8(bytes).map_err(|_| "笔记并非有效的 UTF-8")?,
    ))
}

pub fn verify_documents(ws: &Workspace) -> Checked<()> {
    let mut sizes = BTreeMap::new();
    let mut assets = ws.db.prepare("SELECT name FROM assets")?;
    for name in assets.query_map([], |r| r.get::<_, String>(0))? {
        let name = name?;
        if !valid_image_name(&name) {
            return Err("图片标识无效".into());
        }
        let data = read_image(&ws.root.join("notes/assets").join(&name), &name)?;
        sizes.insert(name, data.len());
    }
    // Verification also runs before older workspaces have tree columns.
    let mut rebuild_links = ws.version >= 4 && references::stale(&ws.db)?;
    let mut notes = ws.db.prepare("SELECT id,title FROM notes")?;
    for row in notes.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (id, title) = row?;
        if title.trim().is_empty() {
            return Err("页面标题无效".into());
        }
        let (_, text) = document(ws, &id)?;
        if ws.version >= 4 && !rebuild_links {
            rebuild_links = !references::projection_matches(&ws.db, &id, &text)?;
        }
        let mut size = text.len();
        for name in images(&text)? {
            count_image(
                &mut size,
                *sizes.get(&name).ok_or("正文引用了不属于当前库的图片")?,
            )?;
        }
    }
    if rebuild_links {
        let tx = ws.db.unchecked_transaction()?;
        references::rebuild(&tx, &ws.root)?;
        tx.commit()?;
    }
    Ok(())
}

impl Workspace {
    pub fn tree_version(&self) -> Checked<i64> {
        Ok(self.db.query_row(
            "SELECT tree_version FROM library WHERE singleton=1",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn pages(&self) -> Checked<Vec<Page>> {
        let sql = if self.version >= 7 {
            "SELECT n.id,n.title,n.parent,n.position,n.revision,EXISTS(SELECT 1 FROM map_islands m WHERE m.note=n.id)
             FROM notes n WHERE n.deleted_at IS NULL ORDER BY n.parent,n.position,n.id"
        } else {
            "SELECT id,title,parent,position,revision,0 FROM notes WHERE deleted_at IS NULL ORDER BY parent,position,id"
        };
        let mut stmt = self.db.prepare(sql)?;
        let pages = stmt
            .query_map([], |r| {
                Ok(Page {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    parent: r.get(2)?,
                    position: r.get(3)?,
                    revision: r.get(4)?,
                    island: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if pages
            .iter()
            .any(|p| !valid_id(&p.id) || p.title.trim().is_empty())
        {
            return Err("知识库的页面清单不完整".into());
        }
        Ok(pages)
    }

    pub fn read(&mut self, id: &str) -> Checked<Note> {
        self.recover()?;
        crate::references::active(&self.db, id)?;
        let (revision, text) = document(self, id)?;
        let mut assets = Vec::new();
        let mut size = text.len();
        for name in images(&text)? {
            if !registered(self, &name)? {
                return Err("图片不属于此知识库".into());
            }
            let image = read_image(&self.root.join("notes/assets").join(&name), &name)?;
            count_image(&mut size, image.len())?;
            let data = STANDARD.encode(image);
            assets.push(Asset { name, data });
        }
        Ok(Note {
            id: id.to_owned(),
            revision,
            text,
            assets,
        })
    }

    fn receipt(&self, request: &Save, verified: &Verified) -> Checked<Option<Receipt>> {
        if self
            .db
            .prepare(
                "SELECT 1 FROM tree_operations WHERE request=?1
                      UNION ALL SELECT 1 FROM point_operations WHERE request=?1",
            )?
            .exists([&request.request_id])?
        {
            return Err("该操作标识已用于页面或知识点变更".into());
        }
        let record = self
            .db
            .query_row(
                "SELECT fingerprint,note,revision FROM operations
             WHERE request=? AND pending IS NULL",
                [&request.request_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((fingerprint, id, revision)) = record else {
            return Ok(None);
        };
        if fingerprint != verified.fingerprint || id != request.id || revision != request.base + 1 {
            return Err("同一保存标识不能用于不同内容".into());
        }
        Ok(Some(Receipt {
            library: self.id.clone(),
            id,
            request_id: request.request_id.clone(),
            revision,
        }))
    }

    pub fn lookup(&mut self, request: &Save) -> Checked<Option<Receipt>> {
        let verified = request.validate(&self.id)?;
        self.reconnect()?;
        self.recover()?;
        self.receipt(request, &verified)
    }

    pub fn save(&mut self, request: Save) -> Result<Receipt, Failure> {
        let verified = request.validate(&self.id).map_err(Failure::rejected)?;
        self.recover().map_err(|_| Failure::unknown())?;
        if let Some(receipt) = self
            .receipt(&request, &verified)
            .map_err(Failure::rejected)?
        {
            return Ok(receipt);
        }
        let plan = self
            .prepare(&request, &verified)
            .map_err(Failure::rejected)?;
        // Even an error returned by SQLite during commit is not proof of rejection.
        // Only a fresh connection may resolve an uncertain result.
        if self
            .accept(&request, &verified, plan)
            .and_then(|_| self.recover())
            .is_err()
        {
            return self
                .lookup(&request)
                .ok()
                .flatten()
                .ok_or_else(Failure::unknown);
        }
        self.receipt(&request, &verified)
            .ok()
            .flatten()
            .ok_or_else(Failure::unknown)
    }

    fn prepare(&self, request: &Save, verified: &Verified) -> Checked<Plan> {
        references::active(&self.db, &request.id)?;
        let (revision, previous) = document(self, &request.id)?;
        if revision != request.base {
            return Err("修订已变化，不能覆盖新版本".into());
        }
        if previous == request.text && request.edits.as_ref().is_none_or(Vec::is_empty) {
            return Err("正文未变化，无需新建修订".into());
        }
        let anchors = references::save_plan(
            &self.db,
            &request.id,
            &previous,
            &request.text,
            request.edits.as_deref(),
            request.confirmation.as_deref(),
        )?;
        let notes = self.root.join("notes");
        let folder = notes.join("assets");
        let batch: String = self
            .db
            .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        let names = images(&request.text)?;
        if verified.supplied.keys().any(|name| !names.contains(name)) {
            return Err(
                "新插入的图片不在有效的 Markdown 图片入口内，请移出代码块或移除该标记".into(),
            );
        }
        let mut size = request.text.len();
        let mut added = Vec::new();
        for name in names {
            let path = folder.join(&name);
            if registered(self, &name)? {
                count_image(&mut size, read_image(&path, &name)?.len())?;
            } else {
                let bytes = verified
                    .supplied
                    .get(&name)
                    .ok_or("图片不属于当前库，请先插入原图")?;
                if checked(&path, false)? {
                    return Err("未登记的文件占用了图片位置".into());
                }
                count_image(&mut size, bytes.len())?;
                added.push((name, bytes));
            }
        }
        if !added.is_empty() {
            for (name, bytes) in added {
                create(&folder.join(format!(".{batch}-{name}")), bytes)?;
            }
            sync_dir(&folder)?;
        }
        if previous != request.text {
            create(
                &notes.join(format!(".{batch}-{}.md", request.id)),
                request.text.as_bytes(),
            )?;
            sync_dir(&notes)?;
        }
        let mut plan = Plan {
            batch,
            old: digest(previous.as_bytes()),
            new: verified.new.clone(),
            supplied: verified.supplied.keys().cloned().collect(),
            intent: verified.intent.clone(),
            anchors,
            seal: None,
        };
        plan.seal = Some(plan.checksum(&verified.fingerprint)?);
        Ok(plan)
    }

    fn accept(&self, request: &Save, verified: &Verified, plan: Plan) -> Checked<()> {
        let revision = request.base + 1;
        let pending = serde_json::to_string(&plan)?;
        self.db.execute(
            "INSERT INTO operations(request,fingerprint,note,revision,pending) VALUES(?,?,?,?,?)",
            params![
                request.request_id,
                verified.fingerprint,
                request.id,
                revision,
                pending
            ],
        )?;
        Ok(())
    }

    pub fn recover(&mut self) -> Checked<()> {
        self.check()?;
        if self.version >= 5 {
            crate::transfer::resume(self)?;
        }
        if self.version >= 3 {
            crate::tree::recover(self)?;
        }
        let pending = self
            .db
            .query_row(
                "SELECT o.request,o.fingerprint,o.note,o.revision,o.pending,n.digest,n.revision
             FROM operations o JOIN notes n ON n.id=o.note WHERE o.pending IS NOT NULL",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, i64>(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((request, hash, id, revision, json, old, base)) = pending else {
            return Ok(());
        };
        let plan: Plan = serde_json::from_str(&json)?;
        if !valid_id(&id)
            || !request_valid(&request)
            || plan.batch.len() != 32
            || !plan.batch.bytes().all(|b| b.is_ascii_hexdigit())
            || base.checked_add(1) != Some(revision)
            || plan.old != old
            || (old == plan.new && plan.intent.is_none())
            || fingerprint(
                &self.id,
                &request,
                &id,
                base,
                &plan.new,
                &plan.supplied,
                plan.intent.as_deref(),
            )? != hash
            || (self.version >= 4
                && (plan.seal.as_ref() != Some(&plan.checksum(&hash)?)
                    || !plan.anchors.is_array()
                    || references::active(&self.db, &id)? != base))
        {
            return Err("未完成的保存记录与原版本不符，已保留现场".into());
        }
        let notes = self.root.join("notes");
        let folder = notes.join("assets");
        let path = notes.join(format!("{id}.md"));
        let stage = notes.join(format!(".{}-{id}.md", plan.batch));
        let mut bytes = read_file(&path, TEXT_LIMIT)?;
        let actual = digest(&bytes);
        let replace = actual != plan.new;
        if replace {
            if actual != old {
                return Err("正文出现第三种内容，已停止恢复并保留现场".into());
            }
            bytes = read_file(&stage, TEXT_LIMIT)?;
            if digest(&bytes) != plan.new {
                return Err("暂存正文校验失败，未覆盖原文".into());
            }
        }
        // Check every dependency before the first rename, including after a
        // previous process already published some of the immutable images.
        let mut added = Vec::new();
        let mut size = bytes.len();
        for name in images(std::str::from_utf8(&bytes)?)? {
            let target = folder.join(&name);
            if registered(self, &name)? {
                count_image(&mut size, read_image(&target, &name)?.len())?;
                continue;
            }
            if !plan.supplied.contains(&name) {
                return Err("缺少待发布的图片".into());
            }
            let staged = folder.join(format!(".{}-{name}", plan.batch));
            let published = checked(&target, false)?;
            count_image(
                &mut size,
                read_image(if published { &target } else { &staged }, &name)?.len(),
            )?;
            added.push((name, staged, target, published));
        }
        for (name, staged, target, published) in &added {
            if !published {
                fs::rename(staged, target)?;
                read_image(target, name)?;
            }
        }
        if !added.is_empty() {
            sync_dir(&folder)?;
        }
        if replace {
            fs::rename(stage, &path)?;
        }
        sync_dir(&notes)?;
        if digest(&read_file(&path, TEXT_LIMIT)?) != plan.new {
            return Err("发布后的正文无法核实".into());
        }
        let tx = self.db.transaction()?;
        for (name, ..) in added {
            tx.execute("INSERT INTO assets(name) VALUES(?)", [name])?;
        }
        if tx.execute(
            "UPDATE notes SET digest=?,revision=? WHERE id=? AND revision=? AND digest=?",
            params![plan.new, revision, id, base, old],
        )? != 1
            || tx.execute(
                "UPDATE operations SET pending=NULL WHERE request=? AND pending IS NOT NULL",
                [request],
            )? != 1
        {
            return Err("保存基线不匹配，已停止恢复".into());
        }
        if self.version >= 4 {
            references::apply(&tx, &id, revision, &plan.anchors)?;
            references::reindex(&tx, &id, std::str::from_utf8(&bytes)?)?;
        }
        tx.commit()?;
        Ok(())
    }
}
