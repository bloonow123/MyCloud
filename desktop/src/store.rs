//! Bodies, ranges, links and receipts commit in one SQLite transaction.
//! Only newly supplied image bytes cross a filesystem publication boundary.
use crate::files::{
    Checked, IMAGE_LIMIT, TEXT_LIMIT, check_dirs, check_image, checked, digest, images,
    publish_new, read_file, sync_dir, valid_id, valid_image_name,
};
use crate::references::{self, Edit};
use crate::workspace::{Workspace, file_key, opened_key};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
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
    release: Option<String>,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    library: String,
    id: String,
    request_id: String,
    revision: i64,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum SaveLookup {
    Found(Receipt),
    Missing,
    NotAccepted {
        library: String,
        id: String,
        request_id: String,
        base: i64,
        not_accepted: String,
    },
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

pub(crate) fn request_valid(request: &str) -> bool {
    Uuid::parse_str(request).is_ok_and(|uuid| uuid.to_string() == request)
}

struct Verified {
    fingerprint: String,
    new: String,
    supplied: BTreeMap<String, Vec<u8>>,
}

// Keep the exclusive create handles until commit, including on partial writes.
// An unregistered path by itself is never authority to remove an image.
#[derive(Default)]
struct StagedImages(Vec<(PathBuf, File)>);

impl StagedImages {
    fn write(&mut self, path: PathBuf, bytes: &[u8]) -> Checked<()> {
        let file = File::create_new(&path)?;
        self.0.push((path, file));
        let (_, file) = self.0.last_mut().unwrap();
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    }
}

impl Drop for StagedImages {
    fn drop(&mut self) {
        for (path, file) in &self.0 {
            if path.parent().is_some_and(|dir| check_dirs(dir).is_ok())
                && matches!(checked(path, false), Ok(true))
                && let Ok(original) = opened_key(file)
                && file_key(path).is_ok_and(|current| current == original)
            {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

struct PreparedSave<'a> {
    tx: Transaction<'a>,
    stages: StagedImages,
}

impl PreparedSave<'_> {
    fn commit(mut self) -> rusqlite::Result<()> {
        // From here on, even a reported commit error may leave durable
        // pending rows. Only recovery can decide what to do with the files.
        self.stages.0.clear();
        self.tx.commit()
    }
}

impl Save {
    fn check_identity(&self, library: &str) -> Checked<()> {
        if self.library != library
            || !valid_id(&self.id)
            || !request_valid(&self.request_id)
            || self.base < 1
            || self.base >= 9_007_199_254_740_991
        {
            return Err("知识库、页面或保存标识无效".into());
        }
        Ok(())
    }

    fn validate(&self, library: &str) -> Checked<Verified> {
        self.check_identity(library)?;
        self.payload()
    }

    // Pure checks only: a failure here prevents save() entering a transaction.
    fn payload(&self) -> Checked<Verified> {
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
        let fingerprint = digest(&serde_json::to_vec(&(
            &self.library,
            &self.request_id,
            &self.id,
            self.base,
            &new,
            supplied.keys().collect::<Vec<_>>(),
            &self.edits,
            &self.confirmation,
        ))?);
        Ok(Verified {
            fingerprint,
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

// We return all images with the note. Bound the whole page, not just the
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
    document_at(&ws.db, id)
}

pub(crate) fn document_at(db: &rusqlite::Connection, id: &str) -> Checked<(i64, String)> {
    if !valid_id(id) {
        return Err("页面标识无效".into());
    }
    let (revision, expected, text): (i64, String, String) = db
        .query_row(
            "SELECT revision,digest,content FROM notes WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or("找不到这篇笔记")?;
    if text.len() as u64 > TEXT_LIMIT || digest(text.as_bytes()) != expected {
        return Err("正文大小或内容摘要异常，请保留原库并核对".into());
    }
    Ok((revision, text))
}

pub fn verify_documents(ws: &Workspace) -> Checked<()> {
    let mut sizes = BTreeMap::new();
    let mut assets = ws.db.prepare("SELECT name FROM assets")?;
    for name in assets.query_map([], |r| r.get::<_, String>(0))? {
        let name = name?;
        if !valid_image_name(&name) {
            return Err("图片标识无效".into());
        }
        let data = read_image(&ws.root.join("assets").join(&name), &name)?;
        sizes.insert(name, data.len());
    }
    let mut rebuild_links = false;
    let mut notes = ws.db.prepare("SELECT id,title FROM notes")?;
    for row in notes.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (id, title) = row?;
        if title.trim().is_empty() {
            return Err("页面标题无效".into());
        }
        let (_, text) = document(ws, &id)?;
        references::verify_ranges(&ws.db, &id, &text)?;
        if !rebuild_links {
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
        references::rebuild(&tx)?;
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
        let mut stmt = self.db.prepare(
            "SELECT n.id,n.title,n.parent,n.position,n.revision
             FROM notes n WHERE n.deleted_at IS NULL ORDER BY n.parent,n.position,n.id",
        )?;
        let pages = stmt
            .query_map([], |r| {
                Ok(Page {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    parent: r.get(2)?,
                    position: r.get(3)?,
                    revision: r.get(4)?,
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
            let image = read_image(&self.root.join("assets").join(&name), &name)?;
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

    fn receipt(&self, request: &Save, verified: Option<&Verified>) -> Checked<Option<Receipt>> {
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
                "SELECT fingerprint,note,revision FROM note_operations
             WHERE request=?",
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
        if !verified.is_some_and(|v| v.fingerprint == fingerprint)
            || id != request.id
            || revision != request.base + 1
        {
            return Err("同一保存标识不能用于不同内容".into());
        }
        Ok(Some(Receipt {
            library: self.id.clone(),
            id,
            request_id: request.request_id.clone(),
            revision,
        }))
    }

    pub fn lookup(&mut self, request: &Save) -> Checked<SaveLookup> {
        request.check_identity(&self.id)?;
        self.reconnect()?;
        self.recover()?;
        let verified = request.payload();
        if let Some(receipt) = self.receipt(request, verified.as_ref().ok())? {
            return Ok(SaveLookup::Found(receipt));
        }
        if references::active(&self.db, &request.id)? != request.base {
            return Err("查无凭据且修订已变化，请保留输入并核对，不能重试".into());
        }
        // Only a verified absence at the original revision can distinguish a
        // preflight rejection from a lost reply. Lookup errors stay unresolved.
        Ok(match verified {
            Ok(_) => SaveLookup::Missing,
            Err(error) => SaveLookup::NotAccepted {
                library: self.id.clone(),
                id: request.id.clone(),
                request_id: request.request_id.clone(),
                base: request.base,
                not_accepted: describe(error),
            },
        })
    }

    pub fn save(&mut self, request: Save) -> Result<Receipt, Failure> {
        let verified = request.validate(&self.id).map_err(Failure::rejected)?;
        self.recover().map_err(|_| Failure::unknown())?;
        if let Some(receipt) = self
            .receipt(&request, Some(&verified))
            .map_err(Failure::rejected)?
        {
            return Ok(receipt);
        }
        let tx = self
            .prepare(&request, &verified)
            .map_err(Failure::rejected)?;
        // A failed commit or missing reply isn't proof of rollback. A receipt
        // becomes visible to the editor only after its images are available.
        if tx.commit().is_err() || (!verified.supplied.is_empty() && self.recover().is_err()) {
            return match self.lookup(&request) {
                Ok(SaveLookup::Found(receipt)) => Ok(receipt),
                _ => Err(Failure::unknown()),
            };
        }
        self.receipt(&request, Some(&verified))
            .ok()
            .flatten()
            .ok_or_else(Failure::unknown)
    }

    fn prepare(&mut self, request: &Save, verified: &Verified) -> Checked<PreparedSave<'_>> {
        let tx = self.db.unchecked_transaction()?;
        references::active(&tx, &request.id)?;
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
        let folder = self.root.join("assets");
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
        let next = revision + 1;
        if tx.execute(
            "UPDATE notes SET content=?,digest=?,revision=? WHERE id=? AND revision=? AND deleted_at IS NULL",
            params![request.text,verified.new,next,request.id,revision],
        )? != 1 {
            return Err("原文已改变，未覆盖本机内容".into());
        }
        references::apply(&tx, &request.id, next, &anchors)?;
        // A citation can extend a mapped range. Reject an invalid final
        // boundary here, not on the next open or backup of the entire library.
        if anchors.as_array().is_some_and(|plan| !plan.is_empty()) {
            references::verify_ranges(&tx, &request.id, &request.text)?;
        }
        references::reindex(&tx, &request.id, &request.text)?;
        tx.execute(
            "INSERT INTO note_operations(request,fingerprint,note,revision) VALUES(?,?,?,?)",
            params![request.request_id, verified.fingerprint, request.id, next],
        )?;
        // The editor only acknowledges a previous receipt after its pending
        // draft was durably replaced. A new write alone is not an acknowledgement.
        if let Some(release) = &request.release {
            tx.execute(
                "DELETE FROM note_operations WHERE request=? AND note=? AND revision<=?",
                params![release, request.id, request.base],
            )?;
        }
        let mut stages = StagedImages::default();
        if !added.is_empty() {
            self.check()?;
            let batch: String =
                tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
            for (name, bytes) in added {
                // Before commit, only private stage names can exist. A rejected
                // save never creates a loose file at an official image path.
                stages.write(folder.join(format!(".{batch}-{name}")), bytes)?;
                tx.execute(
                    "INSERT INTO assets(name,pending) VALUES(?,?)",
                    params![name, batch],
                )?;
            }
            sync_dir(&folder)?;
        }
        Ok(PreparedSave { tx, stages })
    }

    pub fn recover(&mut self) -> Checked<()> {
        self.check()?;
        crate::transfer::resume(self)?;
        crate::tree::recover(self)?;
        let folder = self.root.join("assets");
        let mut staged = Vec::new();
        let mut pending = false;
        {
            let mut images = self
                .db
                .prepare_cached("SELECT name,pending FROM assets WHERE pending IS NOT NULL")?;
            let mut rows = images.query([])?;
            while let Some(row) = rows.next()? {
                pending = true;
                let name: String = row.get(0)?;
                let batch: String = row.get(1)?;
                if !valid_image_name(&name)
                    || batch.len() != 32
                    || !batch.bytes().all(|c| matches!(c,b'a'..=b'f' | b'0'..=b'9'))
                {
                    return Err("图片暂存记录无效，已保留现场".into());
                }
                let stage = folder.join(format!(".{batch}-{name}"));
                let target = folder.join(&name);
                if checked(&stage, false)? {
                    if checked(&target, false)? {
                        return Err("图片发布位置已被占用，请保留原文件".into());
                    }
                    read_image(&stage, &name)?;
                    staged.push((stage, target, name));
                } else {
                    // An earlier process may already have published this file.
                    read_image(&target, &name)?;
                }
            }
        }
        if !pending {
            return Ok(());
        }
        for (stage, target, name) in staged {
            publish_new(&stage, &target)?;
            read_image(&target, &name)?;
        }
        sync_dir(&folder)?;
        self.db.execute(
            "UPDATE assets SET pending=NULL WHERE pending IS NOT NULL",
            [],
        )?;
        Ok(())
    }
}
