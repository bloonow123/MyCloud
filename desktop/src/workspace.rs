//! A workspace owns the writer lock for the lifetime of its SQLite connection.
use crate::files::{
    Checked, check_dirs, checked, create, digest, publish_new, sync_dir, valid_id, valid_image_name,
};
use crate::{samples, store};
use rusqlite::{Connection, OpenFlags, params};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

const DB: &str = "mycloud.sqlite3";
const LOCK: &str = ".writer";
const APPLICATION: i64 = 0x4d434c44; // MCLD, distinct from the Web and D1 libraries.
pub(crate) const VERSION: i64 = 9;

const SCHEMA: &str = "
    CREATE TABLE library(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1), id TEXT NOT NULL,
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
    CREATE TABLE operations(
        request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
        note TEXT NOT NULL REFERENCES notes(id), revision INTEGER NOT NULL CHECK(revision>0)
    );";

pub(crate) fn empty_schema(tx: &rusqlite::Transaction<'_>) -> Checked<()> {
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
    pub root: PathBuf,
    pub db: Connection,
    pub id: String,
    files: [FileKey; 2],
    _writer: File,
}

// A renamed directory may still contain valid-looking files, while SQLite
// and the lock handle continue referring to the originals.
type FileKey = (u64, u64);

fn file_key(path: &Path) -> Checked<FileKey> {
    #[cfg(windows)]
    {
        let info = winapi_util::file::information(&File::open(path)?)?;
        Ok((info.volume_serial_number(), info.file_index()))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let info = path.symlink_metadata()?;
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
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL")?;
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
    let db = connect(path)?;
    let id = inspect(&db)?;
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

pub(crate) fn inspect(db: &Connection) -> Checked<String> {
    let id = identity(db)?;
    if db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? != "ok"
        || db.prepare("PRAGMA foreign_key_check")?.exists([])?
        || db
            .prepare("SELECT 1 FROM sqlite_schema WHERE type IN ('trigger','view')")?
            .exists([])?
        || !db
            .prepare("SELECT 1 FROM notes UNION ALL SELECT 1 FROM purged_notes LIMIT 1")?
            .exists([])?
    {
        return Err("工作区完整性检查未通过".into());
    }
    db.prepare("SELECT id,title,revision,digest,content FROM notes LIMIT 0")?;
    db.prepare("SELECT name,pending FROM assets LIMIT 0")?;
    db.prepare("SELECT request,fingerprint,note,revision FROM operations LIMIT 0")?;
    db.prepare(
        "SELECT request,fingerprint,action,note,tree_version,pending FROM tree_operations LIMIT 0",
    )?;
    if !db
        .prepare(
            "SELECT 1 FROM pragma_index_list('tree_operations')
                  WHERE name='one_tree_pending' AND [unique] AND partial",
        )?
        .exists([])?
    {
        return Err("删除凭据索引不完整".into());
    }
    // A parent reference can exist and still be part of a disconnected cycle.
    let valid: bool = db.query_row(
        "WITH RECURSIVE active AS (SELECT id,parent,position FROM notes WHERE deleted_at IS NULL),
         reachable(id) AS (
           SELECT id FROM active WHERE parent IS NULL
           UNION ALL SELECT n.id FROM active n JOIN reachable r ON n.parent=r.id
         )
         SELECT (SELECT count(*) FROM reachable)=(SELECT count(*) FROM active)
           AND NOT EXISTS (SELECT 1 FROM active GROUP BY parent
             HAVING min(position)<>1 OR max(position)<>count(*) OR count(DISTINCT position)<>count(*))
           AND NOT EXISTS (SELECT 1 FROM operations JOIN tree_operations USING(request))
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
         AND NOT EXISTS (SELECT 1 FROM point_operations JOIN operations USING(request))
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
    if db
        .prepare("SELECT 1 FROM notes JOIN purged_notes USING(id) LIMIT 1")?
        .exists([])?
    {
        return Err("已彻底删除记录与现存页面冲突".into());
    }
    let mut purged = db.prepare("SELECT id,purged_at FROM purged_notes")?;
    for note in purged.query_map([], |r| r.get::<_, String>(0))? {
        if !valid_id(&note?) {
            return Err("已彻底删除的页面标识无效".into());
        }
    }
    let mut assets = db.prepare("SELECT name FROM purged_assets")?;
    for name in assets.query_map([], |r| r.get::<_, String>(0))? {
        if !valid_image_name(&name?) {
            return Err("已彻底删除的图片标识无效".into());
        }
    }
    Ok(id)
}

fn initialize(root: &Path, examples: bool) -> Checked<()> {
    fs::create_dir(root.join("assets"))?;
    let part = root.join("mycloud.sqlite3.part");
    create(&part, &[])?;
    let mut db = connect(&part)?;
    let tx = db.transaction()?;
    empty_schema(&tx)?;
    let mut position = 0;
    let mut append = |id: &str, title: &str, text: &str| -> Checked<()> {
        position += 1;
        tx.execute(
            "INSERT INTO notes(id,title,revision,digest,position,content) VALUES(?,?,1,?,?,?)",
            params![id, title, digest(text.as_bytes()), position, text],
        )?;
        crate::references::reindex(&tx, id, text)
    };
    if examples {
        append("welcome", "浮点数的有效精度", samples::WELCOME)?;
        append("long", "数值计算手记", &samples::long_sample())?;
    }
    append("scratch", "随手记", "")?;
    inspect(&tx)?;
    tx.commit()?;
    drop(db);
    publish_new(&part, &root.join(DB))?;
    sync_dir(root)
}

impl Workspace {
    pub fn create(root: &Path, examples: bool) -> Checked<Self> {
        location(root)?;
        if root.read_dir()?.next().is_some() {
            return Err("新建知识库需要空目录，已有文件不会被接管".into());
        }
        let writer = File::create_new(root.join(LOCK))?;
        writer.try_lock().map_err(|_| "工作区正在使用")?;
        initialize(root, examples)?;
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
            index: Default::default(),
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
        // Check the asset directory after the database header. A pre-v9
        // workspace must be refused by version, never given a new directory.
        let assets = self.root.join("assets");
        check_dirs(&assets)?;
        if !assets.is_dir()
            || checked_files(&self.root)? != self.files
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
        let id = Workspace::create(&root, false)?.id;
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
        assert!(Workspace::create(&root, false).is_err());
        assert!(!root.exists());
        fs::create_dir(&root)?;
        assert!(Workspace::open(&root, None).is_err());
        assert!(root.read_dir()?.next().is_none());
        create(&root.join("unrelated.md"), b"leave me")?;
        assert!(Workspace::create(&root, false).is_err());
        assert_eq!(root.read_dir()?.count(), 1);
        let first = dir.path().join("甲");
        let second = dir.path().join("乙");
        fs::create_dir(&first)?;
        fs::create_dir(&second)?;
        let mut ws = Workspace::create(&first, true)?;
        let other = Workspace::create(&second, false)?;
        assert_ne!(ws.id, other.id);
        assert_eq!(
            other
                .db
                .query_row("SELECT count(*) FROM notes", [], |r| r.get::<_, i64>(0))?,
            1
        );
        assert!(store::document(&ws, "long")?.1.lines().count() >= 12000);
        assert!(!first.join("notes").exists());
        ws.reconnect()?;
        assert!(Workspace::open(&first, None).is_err());
        assert!(Workspace::create(&first, false).is_err());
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
        assert_eq!(
            reopened
                .pages()?
                .iter()
                .map(|p| (p.id.as_str(), p.position))
                .collect::<Vec<_>>(),
            [("welcome", 1), ("long", 2), ("scratch", 3)]
        );
        assert!(!crate::references::stale(&reopened.db)?);
        Ok(())
    }

    #[test]
    fn nested_and_project_folders_are_not_workspaces() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path();
        let ws = Workspace::create(root, false)?;
        let assets = root.join("assets");
        assert!(Workspace::create(&assets, false).is_err());
        assert!(assets.read_dir()?.next().is_none());
        ws.check()?;
        let project = tempdir()?;
        fs::create_dir(project.path().join(".git"))?;
        let empty = project.path().join("empty");
        fs::create_dir(&empty)?;
        assert!(Workspace::create(&empty, false).is_err());
        assert!(empty.read_dir()?.next().is_none());
        Ok(())
    }

    #[test]
    fn read_only_inspection_rejects_unknown_versions_and_other_formats() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("library");
        fs::create_dir(&root)?;
        drop(Workspace::create(&root, false)?);
        let path = root.join(DB);
        for (app, version) in [(APPLICATION, VERSION + 1), (0x4d434431, 1), (0x4d59434c, 1)] {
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
    fn rejected_open_preserves_inconsistent_content() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path();
        let ws = Workspace::create(root, false)?;
        ws.db
            .execute("UPDATE notes SET content='damaged' WHERE id='scratch'", [])?;
        drop(ws);
        let path = root.join(DB);
        let previous = fs::read(&path)?;
        assert!(Workspace::open(root, None).is_err());
        assert_eq!(fs::read(path)?, previous);
        Ok(())
    }

    #[test]
    fn malformed_purge_evidence_is_rejected_on_open() -> Checked<()> {
        let dir = tempdir()?;
        let ws = Workspace::create(dir.path(), false)?;
        ws.db.execute_batch(
            "INSERT INTO purged_notes VALUES('gone','removed');
             INSERT INTO purged_assets VALUES('gone','../scratch.md');",
        )?;
        drop(ws);
        assert!(Workspace::open(dir.path(), None).is_err());
        Ok(())
    }
}
