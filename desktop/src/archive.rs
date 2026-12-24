//! A portable snapshot is one sanitized SQLite backup and the exact set of
//! registered images. Only the Git adapter knows about database blocks.
use crate::{
    files::{
        Checked, check_dirs, checked, create, images, read_file, sync_dir, valid_id,
        valid_image_name,
    },
    references, store,
    workspace::{self, Workspace},
};
use rusqlite::{Connection, OpenFlags, backup, types::ValueRef};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

#[cfg(test)]
#[path = "archive_tests.rs"]
mod tests;

pub(crate) const MANIFEST: &str = "manifest.json";
pub(crate) const DATABASE: &str = "mycloud.sqlite3";
pub(crate) const MANIFEST_LIMIT: u64 = 8 * 1024 * 1024;
const FORMAT: u32 = 2;
const MAX_VERSION: i64 = 9_007_199_254_740_991;
pub(crate) const PORTABLE_ID: &str = "00000000000000000000000000000000";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Info {
    pub lineage: String,
    pub device: String,
    pub digest: String,
    pub content: String,
    pub pages: usize,
    pub assets: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Manifest {
    format: u32,
    schema: i64,
    created_at: String,
    pub bytes: u64,
    pub sha256: String,
    pub images: Vec<String>,
    info: Info,
}

fn hex_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
}

fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|s| valid_text(s, 255) && !s.is_empty())
        .unwrap_or_else(|| "未知设备".into())
}

fn valid_text(s: &str, max: usize) -> bool {
    s.trim() == s && !s.chars().any(char::is_control) && s.chars().count() <= max
}

// Stable types and boundaries; no rowids, per-device revision counters, or
// dependence on the physical order of pages in the backup.
fn hash_rows(db: &Connection, hash: &mut Sha256, sql: &str) -> Checked<()> {
    let mut stmt = db.prepare(sql)?;
    let columns = stmt.column_count();
    let mut rows = stmt.query([])?;
    hash.update(b"T");
    while let Some(row) = rows.next()? {
        hash.update(b"R");
        for i in 0..columns {
            match row.get_ref(i)? {
                ValueRef::Null => hash.update(b"N"),
                ValueRef::Integer(n) if (0..=MAX_VERSION).contains(&n) => {
                    hash.update(b"I");
                    hash.update(n.to_le_bytes());
                }
                ValueRef::Text(bytes) => {
                    std::str::from_utf8(bytes)?;
                    hash.update(b"S");
                    hash.update((bytes.len() as u64).to_le_bytes());
                    hash.update(bytes);
                }
                _ => return Err("快照字段类型或数值无效".into()),
            }
        }
    }
    Ok(())
}

/// Metadata comparison only: body and image hashes are checked against their
/// bytes separately, when producing and verifying the snapshot.
pub(crate) fn content(db: &Connection) -> Checked<String> {
    if !db
        .prepare(
            "SELECT 1 FROM library WHERE singleton=1 AND note_count=(SELECT count(*) FROM notes)",
        )?
        .exists([])?
    {
        return Err("页面总数与工作库登记不符，请保留原库".into());
    }
    let mut hash = Sha256::new();
    for sql in [
        "SELECT id,title,parent,position,digest,deleted_at FROM notes ORDER BY id",
        "SELECT id,note,kind,start,end,state FROM anchors ORDER BY id",
        "SELECT id,name,description,note,anchor,merged_into FROM points ORDER BY id",
        "SELECT name FROM assets ORDER BY name",
    ] {
        hash_rows(db, &mut hash, sql)?;
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn info(db: &Connection, lineage: &str, device: String) -> Checked<Info> {
    if !hex_id(lineage) || device.is_empty() || !valid_text(&device, 255) {
        return Err("快照来源标识无效".into());
    }
    let content = content(db)?;
    let mut hash = Sha256::new();
    hash.update(lineage);
    hash.update(&content);
    hash_rows(
        db,
        &mut hash,
        "SELECT kind,subject,day,first_ms,last_ms,entries,duration_ms FROM visits ORDER BY kind,subject,day",
    )?;
    let (pages, assets) = db.query_row(
        "SELECT note_count,(SELECT count(*) FROM assets) FROM library WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(Info {
        lineage: lineage.into(),
        device,
        digest: format!("{:x}", hash.finalize()),
        content,
        pages,
        assets,
    })
}

fn quiet(ws: &Workspace) -> Checked<()> {
    ws.check()?;
    if ws
        .db
        .prepare(
            "SELECT 1 FROM assets WHERE pending IS NOT NULL
         UNION ALL SELECT 1 FROM tree_operations WHERE pending IS NOT NULL",
        )?
        .exists([])?
    {
        return Err("请先完成未决写入再备份或同步".into());
    }
    Ok(())
}

pub fn snapshot(ws: &Workspace, lineage: &str) -> Checked<Info> {
    quiet(ws)?;
    info(&ws.db, lineage, device_name())
}

// Do not select from any incoming object until its entire schema agrees with
// one built by this executable. Table names alone would admit virtual tables,
// generated columns, unexpected index expressions and modified constraints.
fn check_schema(db: &Connection, portable: Option<&str>) -> Checked<()> {
    let mut clean = Connection::open_in_memory()?;
    let tx = clean.transaction()?;
    workspace::empty_schema(&tx)?;
    type SchemaObject = (String, String, String, Option<String>);
    fn schema(conn: &Connection) -> rusqlite::Result<Vec<SchemaObject>> {
        conn.prepare("SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY type,name")?
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect()
    }
    if schema(db)? != schema(&tx)? {
        return Err("快照表结构与当前版本不符".into());
    }
    if let Some(lineage) = portable {
        tx.execute("UPDATE vault SET lineage=?", [lineage])?;
        // Compare the complete row, including any new device preferences.
        let vault = |conn: &Connection| -> Checked<[u8; 32]> {
            let mut hash = Sha256::new();
            hash_rows(conn, &mut hash, "SELECT * FROM vault")?;
            Ok(hash.finalize().into())
        };
        if vault(db)? != vault(&tx)? || db.prepare(
            "SELECT 1 FROM library WHERE id<>?1 OR tree_version<>tree_floor OR point_version<>point_floor
             UNION ALL SELECT 1 FROM note_operations UNION ALL SELECT 1 FROM tree_operations
             UNION ALL SELECT 1 FROM point_operations UNION ALL SELECT 1 FROM assets WHERE pending IS NOT NULL"
        )?.exists([PORTABLE_ID])? {
            return Err("存档含本机状态或未决操作".into());
        }
    }
    Ok(())
}

fn check_metadata(db: &Connection) -> Checked<()> {
    workspace::inspect(db)?;
    if db.prepare(
        "SELECT 1 FROM notes WHERE (deleted_at IS NOT NULL AND
            strftime('%Y-%m-%d %H:%M:%f',deleted_at) IS NOT deleted_at)
            OR typeof(revision)<>'integer' OR revision>?1 OR typeof(position)<>'integer'
        UNION ALL SELECT 1 FROM anchors WHERE typeof(start)<>'integer' OR typeof(end)<>'integer'
            OR typeof(revision)<>'integer' OR revision>?1
        UNION ALL SELECT 1 FROM library WHERE typeof(tree_version)<>'integer'
            OR typeof(point_version)<>'integer' OR tree_version>?1 OR point_version>?1
        UNION ALL SELECT 1 FROM visits v WHERE
            v.kind NOT IN ('point','page')
            OR (v.kind='page' AND NOT EXISTS(SELECT 1 FROM notes n WHERE n.id=v.subject))
            OR (v.kind='point' AND NOT EXISTS(SELECT 1 FROM points p WHERE p.id=v.subject AND p.merged_into IS NULL))
            OR v.first_ms>v.last_ms OR v.duration_ms<1 OR v.entries<0
            OR v.day<>(v.first_ms+28800000)/86400000 OR v.day<>(v.last_ms-1+28800000)/86400000"
    )?.exists([MAX_VERSION])? {
        return Err("快照的页面、定位、知识点或访问记录不一致".into());
    }
    let mut anchors = db.prepare("SELECT id FROM anchors")?;
    for id in anchors.query_map([], |r| r.get::<_, String>(0))? {
        if !hex_id(&id?) {
            return Err("快照锚点标识无效".into());
        }
    }
    let mut points = db.prepare("SELECT id,name,description FROM points")?;
    let mut rows = points.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if !store::request_valid(&row.get::<_, String>(0)?)
            || name.is_empty()
            || !valid_text(&name, 120)
            || !valid_text(&row.get::<_, String>(2)?, 500)
        {
            return Err("快照知识标识、名称或简介无效".into());
        }
    }
    Ok(())
}

// Only a known, unpublished staging name can be skipped in a live library.
fn temporary(name: &str) -> bool {
    if let Some(nonce) = name.strip_prefix(".mycloud-receive-") {
        return nonce.len() == 16 && nonce.bytes().all(|c| c.is_ascii_alphanumeric());
    }
    let Some((batch, leaf)) = name.strip_prefix('.').and_then(|s| s.split_once('-')) else {
        return false;
    };
    hex_id(batch) && valid_image_name(leaf)
}

fn inventory(path: &Path, mut expected: BTreeSet<String>, live: bool) -> Checked<()> {
    check_dirs(path)?;
    for entry in path.read_dir()? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "存在无法识别的文件名")?;
        if !checked(&entry.path(), false)? || !(expected.remove(&name) || live && temporary(&name))
        {
            return Err("存在未登记的文件，无法确认快照完整".into());
        }
    }
    if !expected.is_empty() {
        return Err("快照缺少图片".into());
    }
    Ok(())
}

fn registered(db: &Connection) -> Checked<Vec<String>> {
    let names = db
        .prepare("SELECT name FROM assets ORDER BY name")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if names.iter().any(|s| !valid_image_name(s)) {
        return Err("快照图片标识无效".into());
    }
    Ok(names)
}

// Validate the complete image set independently of SQLite, including unused
// and recycled images. A missing or damaged file can never indicate deletion.
fn payloads(
    root: &Path,
    names: &[String],
    live: bool,
    mut write: impl FnMut(&Path, &[u8]) -> Checked<()>,
) -> Checked<BTreeMap<String, usize>> {
    let assets = root.join("assets");
    inventory(&assets, names.iter().cloned().collect(), live)?;
    let mut sizes = BTreeMap::new();
    for name in names {
        let bytes = store::read_image(&assets.join(name), name)?;
        write(&Path::new("assets").join(name), &bytes)?;
        sizes.insert(name.clone(), bytes.len());
    }
    Ok(sizes)
}

fn documents(db: &Connection, sizes: &BTreeMap<String, usize>) -> Checked<()> {
    let mut stmt = db.prepare("SELECT id,title FROM notes")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let title: String = row.get(1)?;
        if !valid_id(&id) || title.is_empty() || !valid_text(&title, 120) {
            return Err("快照页面 ID 或标题无效".into());
        }
        let (_, text) = store::document_at(db, &id)?;
        let mut size = text.len();
        for name in images(&text)? {
            store::count_image(
                &mut size,
                *sizes.get(&name).ok_or("正文引用了快照外的图片")?,
            )?;
        }
        references::verify_ranges(db, &id, &text)?;
        if !references::projection_matches(db, &id, &text)? {
            return Err("快照引用索引与正文不符，请先重建索引".into());
        }
    }
    Ok(())
}

pub(crate) fn read_manifest(src: &Path) -> Checked<Manifest> {
    check_dirs(src)?;
    let mut expected = BTreeSet::from([MANIFEST, DATABASE, "assets"]);
    for entry in src.read_dir()? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "快照含无效文件名")?;
        if !expected.remove(name.as_str()) || !checked(&entry.path(), name == "assets")? {
            return Err("快照版本不受支持或含未登记文件".into());
        }
    }
    if !expected.is_empty() {
        return Err("快照不完整".into());
    }
    let bytes = read_file(&src.join(MANIFEST), MANIFEST_LIMIT)?;
    let m: Manifest = serde_json::from_slice(&bytes).map_err(|_| "快照格式或版本不受支持")?;
    if m.format != FORMAT || m.schema != workspace::VERSION {
        return Err("快照版本不受支持，请使用兼容的备份或同步分支".into());
    }
    if m.bytes == 0
        || m.bytes != src.join(DATABASE).metadata()?.len()
        || m.images.len() != m.info.assets
        || m.images.iter().any(|s| !valid_image_name(s))
        || m.images.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err("快照大小或图片清单无效".into());
    }
    Ok(m)
}

fn hash_database(path: &Path) -> Checked<(u64, String)> {
    if !checked(path, false)? {
        return Err("快照缺少数据库".into());
    }
    let mut f = File::open(path)?;
    // Even a read-only WAL connection can create companion files. Reject
    // anything other than a self-contained rollback-mode image before SQLite.
    let mut header = [0; 20];
    f.read_exact(&mut header)?;
    if !header.starts_with(b"SQLite format 3\0") || header[18..20] != [1, 1] {
        return Err("快照不是独立的 SQLite 数据库".into());
    }
    let mut hash = Sha256::new();
    hash.update(header);
    let bytes = header.len() as u64 + io::copy(&mut f, &mut hash)?;
    Ok((bytes, format!("{:x}", hash.finalize())))
}

// The workspace lock freezes all writers through the last image copy. Publish
// only the sanitized database: the source never participates in a cleanup SQL.
fn copy_database(source: &Connection, dest: &Path, portable: Option<&str>) -> Checked<()> {
    let part = tempfile::NamedTempFile::new_in(dest)?;
    let mut db = Connection::open_with_flags(
        part.path(),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON; PRAGMA foreign_keys=ON")?;
    if !matches!(
        backup::Backup::new(source, &mut db)?.step(-1)?,
        backup::StepResult::Done
    ) {
        return Err("数据库副本写入未完成".into());
    }
    let tx = db.transaction()?;
    if let Some(lineage) = portable {
        // secure_delete is enabled on *both* connections from creation. This
        // also clears old overflow pages and indexes, without VACUUM reshuffling
        // every unaffected page (which would defeat Git's block reuse).
        tx.execute_batch(
            "DELETE FROM note_operations; DELETE FROM tree_operations;
            DELETE FROM point_operations; DELETE FROM vault;",
        )?;
        tx.execute(
            "INSERT INTO vault(singleton,lineage) VALUES(1,?)",
            [lineage],
        )?;
        tx.execute(
            "UPDATE library SET id=?,tree_floor=tree_version,point_floor=point_version",
            [PORTABLE_ID],
        )?;
    } else {
        tx.execute_batch(
            "UPDATE library SET id=lower(hex(randomblob(16)));
            UPDATE vault SET lineage=lower(hex(randomblob(16)));",
        )?;
    }
    tx.commit()?;
    db.close().map_err(|(_, err)| err)?;
    part.as_file().sync_all()?;
    part.persist_noclobber(dest.join(DATABASE))
        .map_err(|e| e.error)?;
    sync_dir(dest)
}

pub fn export(ws: &Workspace, dest: &Path, lineage: &str) -> Checked<Info> {
    export_with(ws, dest, lineage, create)
}

pub(crate) fn export_with(
    ws: &Workspace,
    dest: &Path,
    lineage: &str,
    mut write_payload: impl FnMut(&Path, &[u8]) -> Checked<()>,
) -> Checked<Info> {
    quiet(ws)?;
    check_dirs(dest)?;
    if dest.canonicalize()?.starts_with(ws.root.canonicalize()?)
        || dest.read_dir()?.next().is_some()
    {
        return Err("备份需要独立的空目录".into());
    }
    if ws
        .db
        .query_row("PRAGMA secure_delete", [], |r| r.get::<_, i32>(0))?
        != 1
        || ws
            .db
            .prepare("SELECT 1 FROM vault WHERE receiving IS NOT NULL")?
            .exists([])?
    {
        return Err("无法安全生成快照，请先完成接收或重新打开知识库".into());
    }
    check_schema(&ws.db, None)?;
    check_metadata(&ws.db)?;
    let info = info(&ws.db, lineage, device_name())?;
    let images = registered(&ws.db)?;
    fs::create_dir(dest.join("assets"))?;
    let sizes = payloads(&ws.root, &images, true, |path, data| {
        write_payload(&dest.join(path), data)
    })?;
    documents(&ws.db, &sizes)?;
    copy_database(&ws.db, dest, Some(lineage))?;
    let (bytes, sha256) = hash_database(&dest.join(DATABASE))?;
    sync_dir(&dest.join("assets"))?;
    ws.check()?;
    let created_at = ws.db.query_row(
        "SELECT strftime('%Y-%m-%d %H:%M:%f','now','+8 hours')",
        [],
        |r| r.get(0),
    )?;
    let manifest = Manifest {
        format: FORMAT,
        schema: workspace::VERSION,
        created_at,
        bytes,
        sha256,
        images,
        info,
    };
    let bytes = serde_json::to_vec(&manifest)?;
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err("快照清单过大".into());
    }
    create(&dest.join(MANIFEST), &bytes)?;
    sync_dir(dest)?;
    Ok(manifest.info)
}

pub(crate) fn verified(src: &Path) -> Checked<(Connection, Info)> {
    let m = read_manifest(src)?;
    let path = src.join(DATABASE);
    let (bytes, sha256) = hash_database(&path)?;
    if bytes != m.bytes || sha256 != m.sha256 {
        return Err("快照数据库摘要不一致".into());
    }
    let sizes = payloads(src, &m.images, false, |_, _| Ok(()))?;
    let db = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA foreign_keys=ON; BEGIN;",
    )?;
    check_schema(&db, Some(&m.info.lineage))?;
    let page_size: u64 = db.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    let page_count: u64 = db.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    if page_size.checked_mul(page_count) != Some(bytes)
        || db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))? != "delete"
        || !db.query_row(
            "SELECT strftime('%Y-%m-%d %H:%M:%f',?1) IS ?1",
            [&m.created_at],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err("快照文件大小、日志模式或创建时间异常".into());
    }
    check_metadata(&db)?;
    if registered(&db)? != m.images || info(&db, &m.info.lineage, m.info.device.clone())? != m.info
    {
        return Err("存档数据库与清单不符".into());
    }
    documents(&db, &sizes)?;
    Ok((db, m.info))
}

pub fn verify(src: &Path) -> Checked<Info> {
    verified(src).map(|(_, info)| info)
}

/// Caller publishes this independent workspace by renaming its staging directory.
pub fn materialize(src: &Path, empty: &Path) -> Checked<Workspace> {
    check_dirs(src)?;
    workspace::location(empty)?;
    if empty.canonicalize()?.starts_with(src.canonicalize()?) || empty.read_dir()?.next().is_some()
    {
        return Err("请在快照外选择空白的恢复位置".into());
    }
    let (db, expected) = verified(src)?;
    create(&empty.join(".writer"), b"")?;
    fs::create_dir(empty.join("assets"))?;
    payloads(src, &registered(&db)?, false, |relative, bytes| {
        create(&empty.join(relative), bytes)
    })?;
    sync_dir(&empty.join("assets"))?;
    copy_database(&db, empty, None)?;
    let ws = Workspace::open(empty, None)?;
    if snapshot(&ws, &expected.lineage)?.digest != expected.digest {
        return Err("恢复后知识库与快照不一致".into());
    }
    Ok(ws)
}
