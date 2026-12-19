//! Portable snapshots contain authoritative records, not a copy of an active
//! SQLite database. Files are always named by verified IDs, never manifest paths.
use crate::{
    files::{
        Checked, IMAGE_LIMIT, TEXT_LIMIT, check_dirs, checked, create, digest, images, read_file,
        sync_dir, valid_id, valid_image_name,
    },
    references, store,
    workspace::{self, Workspace},
};
use rusqlite::{Connection, Transaction, backup, params, types::ValueRef};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[cfg(test)]
#[path = "archive_tests.rs"]
mod tests;

const MANIFEST: &str = "manifest.json";
const LIMIT: u64 = 64 * 1024 * 1024;
const MAX_VERSION: i64 = 9_007_199_254_740_991;

// All identifiers used to construct SQL are fixed here, not in the archive.
// Keep the owner's ordering within each point (the first binding affects layout).
struct Table {
    file: &'static str,
    name: &'static str,
    columns: &'static str,
    order: &'static str,
}

const TABLES: &[Table] = &[
    Table {
        file: "pages.json",
        name: "notes",
        columns: "id,title,parent,position,revision,digest,deleted_at",
        order: "id",
    },
    Table {
        file: "assets.json",
        name: "assets",
        columns: "name",
        order: "name",
    },
    Table {
        file: "anchors.json",
        name: "anchors",
        columns: "id,note,kind,start,end,revision,state",
        order: "id",
    },
    Table {
        file: "points.json",
        name: "points",
        columns: "id,name,question,lit,home,merged_into",
        order: "rowid",
    },
    Table {
        file: "aliases.json",
        name: "point_aliases",
        columns: "point,alias",
        order: "point,rowid",
    },
    Table {
        file: "bindings.json",
        name: "point_bindings",
        columns: "point,note,anchor",
        order: "point,rowid",
    },
    Table {
        file: "citations.json",
        name: "point_references",
        columns: "source,target,context,note,anchor",
        order: "source,rowid",
    },
    Table {
        file: "visits.json",
        name: "visits",
        columns: "kind,subject,day,first_ms,last_ms,entries,duration_ms",
        order: "kind,subject,day",
    },
];

const PURGED_TABLE: Table = Table {
    file: "purged.json",
    name: "purged_notes",
    columns: "id,purged_at",
    order: "id",
};

const ISLANDS_TABLE: Table = Table {
    file: "islands.json",
    name: "map_islands",
    columns: "note",
    order: "note",
};

pub(crate) fn file_limit(relative: &str) -> Option<u64> {
    if relative == MANIFEST {
        Some(1024 * 1024)
    } else if TABLES.iter().any(|t| t.file == relative)
        || relative == PURGED_TABLE.file
        || relative == ISLANDS_TABLE.file
    {
        Some(LIMIT)
    } else if let Some(id) = relative
        .strip_prefix("notes/")
        .and_then(|v| v.strip_suffix(".md"))
    {
        valid_id(id).then_some(TEXT_LIMIT)
    } else {
        relative
            .strip_prefix("assets/")
            .filter(|s| valid_image_name(s))
            .map(|_| IMAGE_LIMIT)
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Info {
    pub lineage: String,
    pub digest: String,
    pub content: String,
    pub pages: usize,
    pub assets: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct State {
    format: u32,
    schema: i64,
    lineage: String,
    tree_version: i64,
    point_version: i64,
    tables: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    created_at: String,
    state: State,
    digest: String,
}

fn hex_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
}

impl State {
    fn hash(&self) -> Checked<String> {
        Ok(digest(&serde_json::to_vec(self)?))
    }

    fn info(mut self, db: &Connection) -> Checked<Info> {
        let digest = self.hash()?;
        self.tables.remove("visits.json");
        let content = self.hash()?;
        let (pages, assets) = db.query_row(
            "SELECT (SELECT count(*) FROM notes),(SELECT count(*) FROM assets)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(Info {
            lineage: self.lineage,
            digest,
            content,
            pages,
            assets,
        })
    }
}

fn field(table: &str, column: &str, raw: ValueRef<'_>) -> Checked<Value> {
    match raw {
        ValueRef::Null => Ok(Value::Null),
        ValueRef::Integer(n) if (0..=MAX_VERSION).contains(&n) => Ok(n.into()),
        ValueRef::Text(bytes) => {
            let text = std::str::from_utf8(bytes)?;
            let legal = match (table, column) {
                ("notes", "id") | ("purged_notes", "id") | ("map_islands", "note") => {
                    valid_id(text)
                }
                ("assets", "name") => valid_image_name(text),
                ("points", "id") => store::request_valid(text),
                ("anchors", "id") => hex_id(text),
                ("notes", "title") | ("points", "name") => text.chars().count() <= 120,
                (_, "question" | "alias" | "context") => text.chars().count() <= 500,
                _ => true,
            };
            if !legal
                || (column != "question" && text.is_empty())
                || text.trim() != text
                || text.chars().any(char::is_control)
            {
                return Err("快照标识或元数据文字无效".into());
            }
            Ok(text.into())
        }
        _ => Err("快照字段类型或数值无效".into()),
    }
}

impl Table {
    fn bytes(&self, db: &Connection) -> Checked<Vec<u8>> {
        let sql = format!(
            "SELECT {} FROM {} ORDER BY {}",
            self.columns, self.name, self.order
        );
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        let mut out = b"[\n".to_vec();
        while let Some(row) = rows.next()? {
            let mut record = BTreeMap::new();
            for (i, column) in self.columns.split(',').enumerate() {
                record.insert(column, field(self.name, column, row.get_ref(i)?)?);
            }
            if out.len() > 2 {
                out.extend(b",\n")
            }
            serde_json::to_writer(&mut out, &record)?;
            if out.len() + 3 > LIMIT as usize {
                return Err("单个元数据表超过 64 MiB".into());
            }
        }
        out.extend(b"\n]\n");
        Ok(out)
    }

    fn insert(&self, tx: &Transaction<'_>, src: &Path, expected: &str) -> Checked<()> {
        let bytes = read_file(&src.join(self.file), LIMIT)?;
        if digest(&bytes) != expected {
            return Err("快照元数据摘要不一致".into());
        }
        let extract = self
            .columns
            .split(',')
            .map(|column| format!("json_extract(value,'$.{column}')"))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "INSERT INTO {}({}) SELECT {extract} FROM json_each(?1) ORDER BY key",
            self.name, self.columns
        );
        tx.execute(&sql, [std::str::from_utf8(&bytes)?])?;
        // A valid SQL insert alone would allow SQLite type coercion, dropped
        // properties or duplicate keys. Require exact round-trip representation.
        if self.bytes(tx)? != bytes {
            return Err("快照字段或记录次序无效".into());
        }
        Ok(())
    }
}

fn quiet(ws: &Workspace) -> Checked<()> {
    ws.check()?;
    if ws
        .db
        .prepare(
            "SELECT 1 FROM operations WHERE pending IS NOT NULL
                     UNION ALL SELECT 1 FROM tree_operations WHERE pending IS NOT NULL",
        )?
        .exists([])?
    {
        return Err("请先完成未决写入再备份或同步".into());
    }
    Ok(())
}

fn check_metadata(db: &Connection) -> Checked<()> {
    workspace::inspect(db)?;
    // A merged point keeps its identity but must no longer own live edges.
    // Missing/deleted evidence is retained; only a wrong identity is invalid.
    if db.prepare(
        "SELECT 1 FROM notes WHERE deleted_at IS NOT NULL AND
            strftime('%Y-%m-%d %H:%M:%f',deleted_at) IS NOT deleted_at
        UNION ALL SELECT 1 FROM anchors a JOIN notes n ON a.note=n.id
            WHERE a.revision>n.revision OR (a.state='ok' AND a.revision<>n.revision)
        UNION ALL SELECT 1 FROM points p JOIN points q ON q.id=p.merged_into
            WHERE q.merged_into IS NOT NULL
        UNION ALL SELECT 1 FROM points p WHERE p.lit=1 AND p.merged_into IS NULL
            AND NOT EXISTS(SELECT 1 FROM point_bindings b WHERE b.point=p.id)
        UNION ALL SELECT 1 FROM point_aliases a JOIN points p ON p.id=a.point
            WHERE p.merged_into IS NOT NULL OR p.name=a.alias
        UNION ALL SELECT 1 FROM point_bindings b JOIN points p ON p.id=b.point
            LEFT JOIN anchors a ON a.id=b.anchor
            WHERE p.merged_into IS NOT NULL OR (b.anchor IS NOT NULL AND a.note IS NOT b.note)
        UNION ALL SELECT 1 FROM point_references r
            JOIN points p ON p.id=r.source JOIN points q ON q.id=r.target
            WHERE p.merged_into IS NOT NULL OR q.merged_into IS NOT NULL OR
            (r.note IS NOT NULL AND NOT EXISTS(
                SELECT 1 FROM point_bindings b
                WHERE b.point=r.source AND b.note=r.note AND b.anchor IS r.anchor))
        UNION ALL SELECT 1 FROM visits v WHERE
            v.kind NOT IN ('point','page')
            OR (v.kind='page' AND NOT EXISTS(SELECT 1 FROM notes n WHERE n.id=v.subject))
            OR (v.kind='point' AND NOT EXISTS(SELECT 1 FROM points p WHERE p.id=v.subject AND p.merged_into IS NULL))
            OR v.first_ms>v.last_ms OR v.duration_ms<1 OR v.entries<0
            OR v.day<>(v.first_ms+28800000)/86400000 OR v.day<>(v.last_ms-1+28800000)/86400000
        UNION ALL SELECT 1 FROM purged_notes WHERE
            strftime('%Y-%m-%d %H:%M:%f',purged_at) IS NOT purged_at"
    )?.exists([])?{return Err("快照的页面、定位、知识点或访问记录不一致".into())}
    Ok(())
}

fn project(ws: &Workspace, lineage: &str, dest: Option<&Path>) -> Checked<State> {
    if !hex_id(lineage) {
        return Err("知识库来源标识无效".into());
    }
    let (tree_version, point_version) = ws.db.query_row(
        "SELECT tree_version,point_version FROM library WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let has_purged = ws.version >= 6
        && ws
            .db
            .prepare("SELECT 1 FROM purged_notes LIMIT 1")?
            .exists([])?;
    let has_islands = ws.version >= 7
        && ws
            .db
            .prepare("SELECT 1 FROM map_islands LIMIT 1")?
            .exists([])?;
    let schema = if has_islands {
        7
    } else if has_purged {
        6
    } else {
        5
    };
    let mut state = State {
        format: 1,
        schema,
        lineage: lineage.to_owned(),
        tree_version,
        point_version,
        tables: BTreeMap::new(),
    };
    for table in TABLES {
        let bytes = table.bytes(&ws.db)?;
        state.tables.insert(table.file.into(), digest(&bytes));
        if let Some(dir) = dest {
            create(&dir.join(table.file), &bytes)?;
        }
    }
    if has_purged {
        let bytes = PURGED_TABLE.bytes(&ws.db)?;
        state
            .tables
            .insert(PURGED_TABLE.file.into(), digest(&bytes));
        if let Some(dir) = dest {
            create(&dir.join(PURGED_TABLE.file), &bytes)?;
        }
    }
    if has_islands {
        let bytes = ISLANDS_TABLE.bytes(&ws.db)?;
        state
            .tables
            .insert(ISLANDS_TABLE.file.into(), digest(&bytes));
        if let Some(dir) = dest {
            create(&dir.join(ISLANDS_TABLE.file), &bytes)?;
        }
    }
    Ok(state)
}

/// Fast comparison of committed metadata (including the registered body and
/// image hashes). It is not a substitute for verifying the bytes before export.
pub fn snapshot(ws: &Workspace, lineage: &str) -> Checked<Info> {
    quiet(ws)?;
    project(ws, lineage, None)?.info(&ws.db)
}

// Only a known, unpublished staging name can be skipped in a live library.
fn temporary(name: &str, assets: bool) -> bool {
    if let Some(nonce) = name.strip_prefix(".mycloud-receive-") {
        return nonce.len() == 16 && nonce.bytes().all(|c| c.is_ascii_alphanumeric());
    }
    let Some((batch, leaf)) = name.strip_prefix('.').and_then(|s| s.split_once('-')) else {
        return false;
    };
    hex_id(batch)
        && if assets {
            valid_image_name(leaf)
        } else {
            leaf.strip_suffix(".md").is_some_and(valid_id)
        }
}

fn inventory(path: &Path, mut expected: BTreeSet<String>, live: bool, assets: bool) -> Checked<()> {
    if !checked(path, true)? {
        if !live && assets && expected.is_empty() {
            return Ok(());
        }
        return Err("缺少快照文件目录".into());
    }
    for entry in path.read_dir()? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "存在无法识别的文件名")?;
        if live && !assets && name == "assets" {
            continue;
        }
        if !checked(&entry.path(), false)?
            || !(expected.remove(&name) || (live && temporary(&name, assets)))
        {
            return Err("存在未登记的正文或图片，无法确认快照完整".into());
        }
    }
    if !expected.is_empty() {
        return Err("快照缺少正文或图片".into());
    }
    Ok(())
}

// The same pass is used for export, offline verification and materialization.
// Never hold more than one payload in memory, even for image-heavy collections.
fn payloads(
    db: &Connection,
    root: &Path,
    live: bool,
    mut write: impl FnMut(&Path, &[u8]) -> Checked<()>,
) -> Checked<()> {
    let notes = root.join("notes");
    let assets = if live {
        notes.join("assets")
    } else {
        root.join("assets")
    };
    check_dirs(&notes)?;
    check_dirs(&assets)?;
    let mut sizes = BTreeMap::new();
    let mut names = db.prepare("SELECT name FROM assets ORDER BY name")?;
    for name in names.query_map([], |r| r.get::<_, String>(0))? {
        let name = name?;
        if !valid_image_name(&name) {
            return Err("图片标识无效".into());
        }
        let bytes = store::read_image(&assets.join(&name), &name)?;
        let folder = if live { "assets" } else { "notes/assets" };
        write(&Path::new(folder).join(&name), &bytes)?;
        sizes.insert(name, bytes.len());
    }
    inventory(&assets, sizes.keys().cloned().collect(), live, true)?;
    let mut ids = BTreeSet::new();
    let mut stmt = db.prepare("SELECT id FROM notes ORDER BY id")?;
    for id in stmt.query_map([], |r| r.get::<_, String>(0))? {
        let id = id?;
        let (_, text) = store::document_at(db, root, &id)?;
        let mut size = text.len();
        for name in images(&text)? {
            store::count_image(
                &mut size,
                *sizes.get(&name).ok_or("正文引用了快照外的图片")?,
            )?;
        }
        references::verify_ranges(db, &id, &text)?;
        let file = format!("{id}.md");
        write(&Path::new("notes").join(&file), text.as_bytes())?;
        ids.insert(file);
    }
    inventory(&notes, ids, live, false)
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
    check_metadata(&ws.db)?;
    check_dirs(dest)?;
    if dest.canonicalize()?.starts_with(ws.root.canonicalize()?)
        || dest.read_dir()?.next().is_some()
    {
        return Err("备份需要独立的空目录".into());
    }
    let state = project(ws, lineage, Some(dest))?;
    fs::create_dir(dest.join("notes"))?;
    fs::create_dir(dest.join("assets"))?;
    payloads(&ws.db, &ws.root, true, |relative, bytes| {
        write_payload(&dest.join(relative), bytes)
    })?;
    sync_dir(&dest.join("notes"))?;
    sync_dir(&dest.join("assets"))?;
    ws.check()?;
    let created_at = ws.db.query_row(
        "SELECT strftime('%Y-%m-%d %H:%M:%f','now','+8 hours')",
        [],
        |r| r.get(0),
    )?;
    let manifest = Manifest {
        created_at,
        digest: state.hash()?,
        state,
    };
    create(&dest.join(MANIFEST), &serde_json::to_vec_pretty(&manifest)?)?;
    sync_dir(dest)?;
    manifest.state.info(&ws.db)
}

/// Load only authoritative metadata. The receiving transaction checks the
/// result against its original verified snapshot before accepting the change.
pub(crate) fn import(tx: &Transaction<'_>, src: &Path) -> Checked<Info> {
    check_dirs(src)?;
    let mut has_purged_file = false;
    let mut has_islands_file = false;
    for entry in src.read_dir()? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "快照含无效文件名")?;
        let directory = matches!(name.as_str(), "notes" | "assets");
        if name == PURGED_TABLE.file {
            has_purged_file = true;
        }
        if name == ISLANDS_TABLE.file {
            has_islands_file = true;
        }
        if (!directory
            && !TABLES.iter().any(|t| t.file == name)
            && name != PURGED_TABLE.file
            && name != ISLANDS_TABLE.file
            && name != MANIFEST)
            || !checked(&entry.path(), directory)?
        {
            return Err("快照含未登记文件或目录".into());
        }
    }
    let bytes = read_file(&src.join(MANIFEST), file_limit(MANIFEST).unwrap())?;
    let m: Manifest = serde_json::from_slice(&bytes)?;
    let state = m.state;
    let db_version = tx.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))?;
    let expected_tables = match state.schema {
        5 if db_version >= 5 && !has_purged_file && !has_islands_file => TABLES.len(),
        6 if db_version >= 6 && has_purged_file && !has_islands_file => TABLES.len() + 1,
        7 if db_version >= 7 && has_islands_file => TABLES.len() + 1 + usize::from(has_purged_file),
        _ => return Err("快照格式、版本或清单摘要无效".into()),
    };
    if state.format != 1
        || !hex_id(&state.lineage)
        || !(1..=MAX_VERSION).contains(&state.tree_version)
        || !(1..=MAX_VERSION).contains(&state.point_version)
        || state.tables.len() != expected_tables
        || !tx.query_row(
            "SELECT strftime('%Y-%m-%d %H:%M:%f',?1) IS ?1",
            [&m.created_at],
            |r| r.get::<_, bool>(0),
        )?
        || state.hash()? != m.digest
    {
        return Err("快照格式、版本或清单摘要无效".into());
    }
    // A child can precede its parent; do not drop FK validation to accommodate it.
    tx.execute_batch("PRAGMA defer_foreign_keys=ON")?;
    for table in TABLES {
        let hash = state.tables.get(table.file).ok_or("快照缺少元数据表")?;
        table.insert(tx, src, hash)?;
    }
    if has_purged_file {
        let hash = state
            .tables
            .get(PURGED_TABLE.file)
            .ok_or("快照缺少元数据表")?;
        PURGED_TABLE.insert(tx, src, hash)?;
        if !tx
            .prepare("SELECT 1 FROM purged_notes LIMIT 1")?
            .exists([])?
        {
            return Err("快照格式、版本或清单摘要无效".into());
        }
    }
    if has_islands_file {
        let hash = state
            .tables
            .get(ISLANDS_TABLE.file)
            .ok_or("快照缺少元数据表")?;
        ISLANDS_TABLE.insert(tx, src, hash)?;
        if !tx
            .prepare("SELECT 1 FROM map_islands LIMIT 1")?
            .exists([])?
        {
            return Err("快照格式、版本或清单摘要无效".into());
        }
    }
    tx.execute("UPDATE library SET tree_version=?1,tree_floor=?1,point_version=?2,point_floor=?2 WHERE singleton=1",
        params![state.tree_version,state.point_version])?;
    check_metadata(tx)?;
    state.info(tx)
}

pub(crate) fn verified(src: &Path) -> Checked<(Connection, Info)> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA foreign_keys=ON")?;
    let tx = db.transaction()?;
    workspace::empty_schema(&tx, src)?;
    let info = import(&tx, src)?;
    payloads(&tx, src, false, |_, _| Ok(()))?;
    tx.commit()?;
    Ok((db, info))
}

pub fn verify(src: &Path) -> Checked<Info> {
    verified(src).map(|(_, info)| info)
}

/// Only publish the database after validating all input and copying the files.
/// Caller supplies an isolated, empty staging directory and publishes it by rename.
pub fn materialize(src: &Path, empty: &Path) -> Checked<Workspace> {
    check_dirs(src)?;
    workspace::location(empty)?;
    if empty.canonicalize()?.starts_with(src.canonicalize()?) || empty.read_dir()?.next().is_some()
    {
        return Err("请在快照外选择空白的恢复位置".into());
    }
    let (db, info) = verified(src)?;
    create(&empty.join(".writer"), b"")?;
    let notes = empty.join("notes");
    fs::create_dir(&notes)?;
    fs::create_dir(notes.join("assets"))?;
    payloads(&db, src, false, |relative, bytes| {
        create(&empty.join(relative), bytes)
    })?;
    sync_dir(&notes.join("assets"))?;
    sync_dir(&notes)?;
    let part = tempfile::NamedTempFile::new_in(empty)?;
    let mut out = Connection::open_with_flags(
        part.path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    if !matches!(
        backup::Backup::new(&db, &mut out)?.step(-1)?,
        backup::StepResult::Done
    ) {
        return Err("新库数据库写入未完成".into());
    }
    drop(out);
    part.as_file().sync_all()?;
    part.persist_noclobber(empty.join("mycloud.sqlite3"))
        .map_err(|e| e.error)?;
    sync_dir(empty)?;
    let ws = Workspace::open(empty, None)?;
    if snapshot(&ws, &info.lineage)? != info {
        return Err("恢复后知识库与快照不一致".into());
    }
    Ok(ws)
}
