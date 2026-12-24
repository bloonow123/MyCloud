//! A workspace owns the writer lock for the lifetime of its SQLite connection.
use crate::files::{Checked, check_dirs, checked, create, publish_new, sync_dir};
use crate::store;
use rusqlite::{Connection, OpenFlags};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

const DB: &str = "mycloud.sqlite3";
const LOCK: &str = ".writer";
const APPLICATION: i64 = 0x4d434c44; // MCLD, distinct from the Web and D1 libraries.
pub(crate) const VERSION: i64 = 10;

const SCHEMA: &str = "
    CREATE TABLE library(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1), id TEXT NOT NULL,
        note_count INTEGER NOT NULL DEFAULT 0 CHECK(note_count>=0),
        tree_version INTEGER NOT NULL DEFAULT 1 CHECK(tree_version>0),
        point_version INTEGER NOT NULL DEFAULT 1 CHECK(point_version>0),
        tree_floor INTEGER NOT NULL DEFAULT 1 CHECK(tree_floor>0 AND tree_floor<=tree_version),
        point_floor INTEGER NOT NULL DEFAULT 1 CHECK(point_floor>0 AND point_floor<=point_version)
    );
    INSERT INTO library(singleton,id) VALUES(1, lower(hex(randomblob(16))));
    CREATE TABLE notes(
        id TEXT PRIMARY KEY NOT NULL, title TEXT NOT NULL,
        revision INTEGER NOT NULL CHECK(revision>0), digest TEXT NOT NULL,
        parent TEXT REFERENCES notes(id) CHECK(parent IS NOT id),
        position INTEGER NOT NULL DEFAULT 1 CHECK(position>0),
        deleted_at TEXT, content TEXT NOT NULL DEFAULT ''
    );
    CREATE INDEX children ON notes(parent,position);
    CREATE UNIQUE INDEX sibling_titles ON notes(ifnull(parent,''),title) WHERE deleted_at IS NULL;
    CREATE TABLE assets(name TEXT PRIMARY KEY NOT NULL, pending TEXT);
    CREATE INDEX publishing_images ON assets(pending) WHERE pending IS NOT NULL;
    CREATE TABLE note_operations(
        request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
        note TEXT NOT NULL REFERENCES notes(id), revision INTEGER NOT NULL CHECK(revision>0)
    );";

fn empty_schema(tx: &rusqlite::Transaction<'_>) -> Checked<()> {
    tx.pragma_update(None, "application_id", APPLICATION)?;
    tx.execute_batch(SCHEMA)?;
    tx.execute_batch(crate::organize::SCHEMA)?;
    tx.execute_batch(crate::references::SCHEMA)?;
    tx.execute_batch(crate::points::SCHEMA)?;
    tx.execute_batch(crate::discovery::SCHEMA)?;
    tx.execute_batch(crate::vault::SCHEMA)?;
    tx.pragma_update(None, "user_version", VERSION)?;
    Ok(())
}

pub(crate) struct Workspace {
    pub index: crate::discovery::Index,
    pub visit_sequences: std::collections::HashMap<String, i64>,
    pub root: PathBuf,
    pub db: Connection,
    pub id: String,
    files: [FileKey; 2],
    schema_version: i64,
    _writer: File,
}

// A renamed directory may still contain valid-looking files, while SQLite
// and the lock handle continue referring to the originals.
pub(crate) type FileKey = (u64, u64);

pub(crate) fn file_key(path: &Path) -> Checked<FileKey> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS lets CreateFile open a directory for metadata too.
        let file = File::options()
            .read(true)
            .custom_flags(0x02000000)
            .open(path)?;
        opened_key(&file)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let info = path.symlink_metadata()?;
        Ok((info.dev(), info.ino()))
    }
}

pub(crate) fn opened_key(file: &File) -> Checked<FileKey> {
    #[cfg(windows)]
    {
        let info = winapi_util::file::information(file)?;
        Ok((info.volume_serial_number(), info.file_index()))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let info = file.metadata()?;
        Ok((info.dev(), info.ino()))
    }
}

pub(crate) fn location(root: &Path) -> Checked<()> {
    check_dirs(root)?;
    if !root.is_dir() || root.file_name().is_none() {
        return Err("请选择一个已存在的本地工作区目录".into());
    }
    for folder in root.ancestors() {
        if folder.join(".git").try_exists()?
            || folder
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("backups"))
            || (folder != root
                && (folder.join(LOCK).try_exists()? || folder.join(DB).try_exists()?))
        {
            return Err("工作区不能位于仓库、备份或其他工作区内".into());
        }
    }
    let exe = std::env::current_exe()?.canonicalize()?;
    if root
        .canonicalize()?
        .starts_with(exe.parent().ok_or("程序目录无效")?)
    {
        return Err("请选择程序安装目录以外的位置".into());
    }
    Ok(())
}

fn check_database(path: &Path) -> Checked<()> {
    if !checked(path, false)? {
        return Err("缺少工作区数据库，未重新创建".into());
    }
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut adjacent = path.as_os_str().to_owned();
        adjacent.push(suffix);
        checked(Path::new(&adjacent), false)?;
    }
    Ok(())
}

fn checked_files(root: &Path) -> Checked<[FileKey; 2]> {
    let lock = root.join(LOCK);
    if !checked(&lock, false)? {
        return Err("工作区文件不完整，请保留现场".into());
    }
    let path = root.join(DB);
    check_database(&path)?;
    Ok([file_key(&lock)?, file_key(&path)?])
}

fn connect(path: &Path) -> Checked<Connection> {
    check_database(path)?;
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL")?;
    if db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))? != "delete" {
        return Err("工作区必须使用 SQLite 回滚日志".into());
    }
    Ok(db)
}

fn check_format(app: i64, version: i64) -> Checked<()> {
    if app != APPLICATION {
        return Err("不是 MyCloud 桌面知识库，未修改数据库".into());
    }
    if version != VERSION {
        return Err("不支持此知识库版本，请另选空目录新建知识库".into());
    }
    Ok(())
}

// SQLite header bytes 18 and 19 are the write and read format versions.
// WAL (2) can create companion files before a journal_mode query returns.
pub(crate) fn rollback_header(header: &[u8]) -> bool {
    header.starts_with(b"SQLite format 3\0") && matches!(header.get(18..20), Some([1, 1]))
}

fn open_database(path: &Path) -> Checked<(Connection, String)> {
    // Even a PRAGMA on a writable connection can recover a hot rollback journal.
    // Read SQLite's big-endian user_version and application_id before that can
    // happen, then check both again through SQLite after any current recovery.
    let mut header = [0u8; 72];
    File::open(path)?.read_exact(&mut header)?;
    check_format(
        i32::from_be_bytes(header[68..72].try_into()?).into(),
        i32::from_be_bytes(header[60..64].try_into()?).into(),
    )?;
    if !rollback_header(&header) {
        return Err("工作区文件头不符，仅支持使用回滚日志的 SQLite 数据库".into());
    }
    let db = connect(path)?;
    let id = inspect(&db)?;
    if id == crate::archive::PORTABLE_ID {
        return Err("这是存档副本，请先恢复到新目录或下载并接入".into());
    }
    Ok((db, id))
}

fn identity(db: &Connection) -> Checked<String> {
    check_format(
        db.query_row("PRAGMA application_id", [], |r| r.get(0))?,
        db.query_row("PRAGMA user_version", [], |r| r.get(0))?,
    )?;
    let id: String = db.query_row("SELECT id FROM library WHERE singleton=1", [], |r| r.get(0))?;
    if id.len() != 32 || !id.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9')) {
        return Err("工作区身份异常".into());
    }
    Ok(id)
}

// Do not select from any incoming object until its entire schema agrees with
// one built by this executable. Table names alone would admit virtual tables,
// generated columns, unexpected index expressions and modified constraints.
fn check_schema(db: &Connection) -> Checked<()> {
    let mut clean = Connection::open_in_memory()?;
    let tx = clean.transaction()?;
    empty_schema(&tx)?;
    type SchemaObject = (String, String, String, Option<String>);
    fn schema(conn: &Connection) -> rusqlite::Result<Vec<SchemaObject>> {
        conn.prepare("SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY type,name")?
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect()
    }
    if schema(db)? != schema(&tx)? {
        return Err("数据库结构与当前版本不符，请保留原件".into());
    }
    Ok(())
}

fn schema_version(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
}

pub(crate) fn inspect(db: &Connection) -> Checked<String> {
    check_schema(db)?;
    let id = identity(db)?;
    if db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? != "ok"
        || db.prepare("PRAGMA foreign_key_check")?.exists([])?
    {
        return Err("工作区完整性检查未通过".into());
    }
    // A parent reference can exist and still be part of a disconnected cycle.
    let valid: bool = db.query_row(
        "WITH RECURSIVE active AS (SELECT id,parent,position FROM notes WHERE deleted_at IS NULL),
         reachable(id) AS (
           SELECT id FROM active WHERE parent IS NULL
           UNION ALL SELECT n.id FROM active n JOIN reachable r ON n.parent=r.id
         )
         SELECT (SELECT count(*) FROM reachable)=(SELECT count(*) FROM active)
            AND note_count=(SELECT count(*) FROM notes)
           AND NOT EXISTS (SELECT 1 FROM active GROUP BY parent
             HAVING min(position)<>1 OR max(position)<>count(*) OR count(DISTINCT position)<>count(*))
           AND NOT EXISTS (SELECT 1 FROM note_operations JOIN tree_operations USING(request))
           AND tree_version=max(tree_floor,coalesce((SELECT max(tree_version) FROM tree_operations WHERE pending IS NULL),1))
           AND NOT (EXISTS(SELECT 1 FROM assets WHERE pending IS NOT NULL)
                    AND EXISTS(SELECT 1 FROM tree_operations WHERE pending IS NOT NULL))
         FROM library WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    if !valid {
        return Err("页面树或变更凭据不一致，请保留原库".into());
    }
    let consistent: bool = db.query_row(
        "SELECT point_version=max(point_floor,coalesce((SELECT max(version) FROM point_operations),1))
         AND NOT EXISTS (SELECT 1 FROM point_operations JOIN note_operations USING(request))
         AND NOT EXISTS (SELECT 1 FROM point_operations JOIN tree_operations USING(request))
         FROM library WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    if !consistent {
        return Err("知识点版本与变更凭据不一致".into());
    }
    // Foreign keys do not guarantee that an anchor belongs to the right
    // page, or that a redirect terminates at an active point in one step.
    if db
        .prepare(
            "SELECT 1 FROM anchors a JOIN notes n ON n.id=a.note
             WHERE a.revision>n.revision OR (a.state='ok' AND a.revision<>n.revision)
             UNION ALL SELECT 1 FROM points p JOIN points q ON q.id=p.merged_into
             WHERE q.merged_into IS NOT NULL
             UNION ALL SELECT 1 FROM points p LEFT JOIN anchors a ON a.id=p.anchor
             WHERE (p.merged_into IS NOT NULL AND p.note IS NOT NULL)
                OR (p.anchor IS NOT NULL AND (a.note IS NOT p.note OR a.kind<>'range'))",
        )?
        .exists([])?
    {
        return Err("知识归属、合并记录或原文定位不一致".into());
    }
    if !db
        .prepare(
            "SELECT 1 FROM vault WHERE singleton=1 AND
         (receiving IS NULL OR (outgoing IS NULL AND base IS NOT NULL
            AND NOT EXISTS(SELECT 1 FROM assets WHERE pending IS NOT NULL)
            AND NOT EXISTS(SELECT 1 FROM tree_operations WHERE pending IS NOT NULL)))",
        )?
        .exists([])?
    {
        return Err("本机接收记录不完整或与未决操作冲突".into());
    }
    Ok(id)
}

fn initialize(root: &Path) -> Checked<()> {
    fs::create_dir(root.join("assets"))?;
    let part = root.join("mycloud.sqlite3.part");
    create(&part, &[])?;
    let mut db = connect(&part)?;
    let tx = db.transaction()?;
    empty_schema(&tx)?;
    inspect(&tx)?;
    tx.commit()?;
    drop(db);
    publish_new(&part, &root.join(DB))?;
    sync_dir(root)
}

impl Workspace {
    pub fn create(root: &Path) -> Checked<Self> {
        location(root)?;
        if root.read_dir()?.next().is_some() {
            return Err("新建知识库需要空目录，已有文件不会被接管".into());
        }
        let writer = File::create_new(root.join(LOCK))?;
        writer.try_lock().map_err(|_| "工作区正在使用")?;
        initialize(root)?;
        Self::locked(root, writer, None)
    }

    pub fn open(root: &Path, current: Option<&str>) -> Checked<Self> {
        location(root)?;
        let lock = root.join(LOCK);
        if !checked(&lock, false)? {
            return Err("这里不是已初始化的桌面工作区".into());
        }
        let writer = File::options().read(true).write(true).open(lock)?;
        writer.try_lock().map_err(|_| "工作区已由另一实例打开")?;
        Self::locked(root, writer, current)
    }

    fn locked(root: &Path, writer: File, current: Option<&str>) -> Checked<Self> {
        let files = checked_files(root)?;
        let (db, id) = open_database(&root.join(DB))?;
        if current == Some(id.as_str()) {
            return Err("不能切换到同一知识库的副本".into());
        }
        let mut workspace = Self {
            schema_version: schema_version(&db)?,
            index: Default::default(),
            visit_sequences: Default::default(),
            root: root.to_owned(),
            db,
            id,
            files,
            _writer: writer,
        };
        workspace.recover()?;
        store::verify_documents(&workspace)?;
        Ok(workspace)
    }

    pub fn check(&self) -> Checked<()> {
        // Check the asset directory after the database header. A pre-v10
        // workspace must be refused by version, never given a new directory.
        let assets = self.root.join("assets");
        check_dirs(&assets)?;
        if !assets.is_dir()
            || checked_files(&self.root)? != self.files
            // DDL after opening invalidates the structural check done before recovery.
            || schema_version(&self.db)? != self.schema_version
            || identity(&self.db)? != self.id
        {
            return Err("工作区已被替换，请重新打开".into());
        }
        Ok(())
    }

    pub fn reconnect(&mut self) -> Checked<()> {
        if checked_files(&self.root)? != self.files {
            return Err("工作区文件已经改变，无法核实上次保存".into());
        }
        let (db, id) = open_database(&self.root.join(DB))?;
        if id != self.id {
            return Err("工作区身份已经改变，无法核实上次保存".into());
        }
        self.schema_version = schema_version(&db)?;
        self.db = db;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn duplicate_identity_is_rejected_before_recovery() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("副本");
        fs::create_dir(&root)?;
        let id = Workspace::create(&root)?.id;
        let before = fs::read(root.join(DB))?;
        assert!(Workspace::open(&root, Some(&id)).is_err());
        assert_eq!(fs::read(root.join(DB))?, before);
        assert_eq!(dir.path().read_dir()?.count(), 1);
        Ok(())
    }

    #[test]
    fn explicit_initialization_only_and_exclusive_reopening() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("本地笔记");
        assert!(Workspace::create(&root).is_err());
        assert!(!root.exists());
        fs::create_dir(&root)?;
        assert!(Workspace::open(&root, None).is_err());
        assert!(root.read_dir()?.next().is_none());
        create(&root.join("unrelated.md"), b"leave me")?;
        assert!(Workspace::create(&root).is_err());
        assert_eq!(root.read_dir()?.count(), 1);
        let first = dir.path().join("甲");
        let second = dir.path().join("乙");
        fs::create_dir(&first)?;
        fs::create_dir(&second)?;
        let mut ws = Workspace::create(&first)?;
        let other = Workspace::create(&second)?;
        assert_ne!(ws.id, other.id);
        assert!(!ws.db.prepare("SELECT 1 FROM notes")?.exists([])?);
        assert_eq!(ws.tree_version()?, 1);
        assert!(!first.join("notes").exists());
        ws.reconnect()?;
        assert!(Workspace::open(&first, None).is_err());
        assert!(Workspace::create(&first).is_err());
        let id = ws.id.clone();
        drop(ws);
        let reopened = Workspace::open(&first, None)?;
        assert_eq!(inspect(&reopened.db)?, id);
        assert_eq!(
            reopened
                .db
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            VERSION
        );
        assert!(reopened.pages()?.is_empty());
        let tables: i64 = reopened.db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type='table'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(tables, 12);
        let lineage: String = reopened
            .db
            .query_row("SELECT lineage FROM vault", [], |r| r.get(0))?;
        assert_ne!(lineage, id);
        assert!(
            reopened
                .db
                .query_row("PRAGMA secure_delete", [], |r| r.get::<_, bool>(0))?
        );
        Ok(())
    }

    #[test]
    fn nested_and_project_folders_are_not_workspaces() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path();
        let ws = Workspace::create(root)?;
        let assets = root.join("assets");
        assert!(Workspace::create(&assets).is_err());
        assert!(assets.read_dir()?.next().is_none());
        ws.check()?;
        let project = tempdir()?;
        fs::create_dir(project.path().join(".git"))?;
        let empty = project.path().join("empty");
        fs::create_dir(&empty)?;
        assert!(Workspace::create(&empty).is_err());
        assert!(empty.read_dir()?.next().is_none());
        Ok(())
    }

    #[test]
    fn read_only_inspection_rejects_unknown_versions_and_other_formats() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("library");
        fs::create_dir(&root)?;
        drop(Workspace::create(&root)?);
        let path = root.join(DB);
        for (app, version) in [
            (APPLICATION, 9),
            (APPLICATION, VERSION + 1),
            (0x4d434431, 1),
            (0x4d59434c, 1),
        ] {
            let db = connect(&path)?;
            db.pragma_update(None, "application_id", app)?;
            db.pragma_update(None, "user_version", version)?;
            drop(db);
            let before = fs::read(&path)?;
            assert!(Workspace::open(&root, None).is_err());
            assert_eq!(fs::read(&path)?, before);
            assert!(!dir.path().join("library.backups").exists());
        }
        Ok(())
    }

    #[test]
    fn invalid_magic_and_wal_are_rejected_before_sqlite_opens_the_workspace() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path();
        let ws = Workspace::create(root)?;
        let path = root.join(DB);
        let mut bad_magic = fs::read(&path)?;
        bad_magic[0] = 0;
        let mode: String = ws
            .db
            .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        assert_eq!(mode, "wal");
        drop(ws);
        for bytes in [fs::read(&path)?, bad_magic] {
            fs::write(&path, &bytes)?;
            assert!(Workspace::open(root, None).is_err_and(|e| e.to_string().contains("文件头")));
            assert_eq!(fs::read(&path)?, bytes);
            for suffix in ["-wal", "-shm", "-journal"] {
                assert!(!root.join(format!("{DB}{suffix}")).try_exists()?);
            }
        }
        Ok(())
    }

    #[test]
    fn an_unrestored_snapshot_cannot_become_an_active_library() -> Checked<()> {
        let dir = tempdir()?;
        let ws = Workspace::create(dir.path())?;
        ws.db
            .execute("UPDATE library SET id=?", [crate::archive::PORTABLE_ID])?;
        drop(ws);
        let path = dir.path().join(DB);
        let before = fs::read(&path)?;
        assert!(Workspace::open(dir.path(), None).is_err());
        assert_eq!(fs::read(&path)?, before);
        Ok(())
    }

    #[test]
    fn schema_damage_blocks_writes_and_reopening_without_altering_the_file() -> Checked<()> {
        for damage in [
            "DROP TABLE visits",
            "DROP INDEX sibling_titles",
            "DROP INDEX one_tree_pending",
        ] {
            let dir = tempdir()?;
            let mut ws = Workspace::create(dir.path())?;
            ws.db.execute_batch(damage)?;
            assert!(ws.recover().is_err());
            assert!(ws.reconnect().is_err());
            drop(ws);
            let path = dir.path().join(DB);
            let before = fs::read(&path)?;
            assert!(Workspace::open(dir.path(), None).is_err());
            assert_eq!(fs::read(path)?, before);
        }
        Ok(())
    }

    #[test]
    fn rejected_open_preserves_inconsistent_content() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path();
        let ws = Workspace::with_scratch(root, &[])?;
        ws.db
            .execute("UPDATE notes SET content='damaged' WHERE id='scratch'", [])?;
        drop(ws);
        let path = root.join(DB);
        let previous = fs::read(&path)?;
        assert!(Workspace::open(root, None).is_err());
        assert_eq!(fs::read(path)?, previous);
        Ok(())
    }
}
