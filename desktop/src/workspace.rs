//! A workspace owns the writer lock for the lifetime of its SQLite connection.
use crate::files::{Checked, check_dirs, checked, create, digest, sync_dir};
use crate::{samples, store};
use rusqlite::{Connection, OpenFlags, backup, params};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};

const DB: &str = "mycloud.sqlite3";
const LOCK: &str = ".writer";
const APPLICATION: i64 = 0x4d434c44; // MCLD, distinct from the Web and D1 libraries.
const VERSION: i64 = 7;
const V1: &str = "
    CREATE TABLE library(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1), id TEXT NOT NULL
    );
    INSERT INTO library VALUES(1, lower(hex(randomblob(16))));
    CREATE TABLE notes(
        id TEXT PRIMARY KEY NOT NULL, title TEXT NOT NULL,
        revision INTEGER NOT NULL CHECK(revision>0), digest TEXT NOT NULL
    );
    CREATE TABLE assets(name TEXT PRIMARY KEY NOT NULL);
    PRAGMA user_version=1;";
const V2: &str = "
    CREATE TABLE operations(
        request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
        note TEXT NOT NULL REFERENCES notes(id), revision INTEGER NOT NULL CHECK(revision>0),
        pending TEXT
    );
    CREATE UNIQUE INDEX one_pending ON operations((1)) WHERE pending IS NOT NULL;
    PRAGMA user_version=2;";
const V3: &str = "
    ALTER TABLE library ADD COLUMN tree_version INTEGER NOT NULL DEFAULT 1 CHECK(tree_version>0);
    ALTER TABLE notes ADD COLUMN parent TEXT REFERENCES notes(id) CHECK(parent IS NOT id);
    ALTER TABLE notes ADD COLUMN position INTEGER NOT NULL DEFAULT 1 CHECK(position>0);
    WITH ordered AS MATERIALIZED (
        SELECT id, row_number() OVER (ORDER BY rowid) AS n FROM notes
    ) UPDATE notes SET position=(SELECT n FROM ordered WHERE ordered.id=notes.id);
    CREATE INDEX children ON notes(parent,position);
    CREATE UNIQUE INDEX sibling_titles ON notes(ifnull(parent,''),title);
    CREATE TABLE tree_operations(
        request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
        action TEXT NOT NULL CHECK(action IN ('create','rename','move')),
        note TEXT NOT NULL, tree_version INTEGER NOT NULL UNIQUE, pending TEXT
        CHECK(pending IS NULL OR action='create')
    );
    CREATE UNIQUE INDEX one_tree_pending ON tree_operations((1)) WHERE pending IS NOT NULL;
    PRAGMA user_version=3;";

fn upgrade_v4(tx: &rusqlite::Transaction<'_>, root: &Path) -> Checked<()> {
    tx.execute_batch(
        "ALTER TABLE notes ADD COLUMN deleted_at TEXT;
         DROP INDEX sibling_titles;
         CREATE UNIQUE INDEX sibling_titles ON notes(ifnull(parent,''),title) WHERE deleted_at IS NULL;"
    )?;
    tx.execute_batch(crate::organize::SCHEMA)?;
    tx.execute_batch(crate::references::SCHEMA)?;
    tx.execute_batch(crate::points::SCHEMA)?;
    tx.execute_batch(crate::discovery::SCHEMA)?;
    crate::references::rebuild(tx, root)?;
    tx.pragma_update(None, "user_version", 4)?;
    Ok(())
}

fn upgrade_v5(tx: &rusqlite::Transaction<'_>) -> Checked<()> {
    tx.execute_batch("ALTER TABLE library ADD COLUMN tree_floor INTEGER NOT NULL DEFAULT 1 CHECK(tree_floor>0 AND tree_floor<=tree_version);
         ALTER TABLE library ADD COLUMN point_floor INTEGER NOT NULL DEFAULT 1 CHECK(point_floor>0 AND point_floor<=point_version);")?;
    tx.execute_batch(crate::vault::SCHEMA)?;
    tx.pragma_update(None, "user_version", 5)?;
    Ok(())
}

fn upgrade_v6(tx: &rusqlite::Transaction<'_>) -> Checked<()> {
    tx.execute_batch(crate::organize::SCHEMA_V6)?;
    tx.pragma_update(None, "user_version", 6)?;
    Ok(())
}

fn upgrade_v7(tx: &rusqlite::Transaction<'_>) -> Checked<()> {
    tx.execute_batch(crate::organize::SCHEMA_V7)?;
    tx.pragma_update(None, "user_version", VERSION)?;
    Ok(())
}

pub(crate) fn empty_schema(tx: &rusqlite::Transaction<'_>, root: &Path) -> Checked<()> {
    tx.pragma_update(None, "application_id", APPLICATION)?;
    tx.execute_batch(V1)?;
    tx.execute_batch(V2)?;
    tx.execute_batch(V3)?;
    upgrade_v4(tx, root)?;
    upgrade_v5(tx)?;
    upgrade_v6(tx)?;
    upgrade_v7(tx)?;
    Ok(())
}

pub(crate) struct Workspace {
    pub index: crate::discovery::Index,
    pub root: PathBuf,
    pub db: Connection,
    pub id: String,
    pub(crate) version: i64,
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
    let assets = root.join("notes/assets");
    check_dirs(&assets)?;
    let lock = root.join(LOCK);
    if !assets.is_dir() || !checked(&lock, false)? {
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

fn identity(db: &Connection) -> Checked<(i64, String)> {
    let app: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if app != APPLICATION || !(1..=VERSION).contains(&version) {
        return Err("不是受支持的 MyCloud 桌面工作区，未修改数据库".into());
    }
    let id: String = db.query_row("SELECT id FROM library WHERE singleton=1", [], |r| r.get(0))?;
    if id.len() != 32 || !id.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9')) {
        return Err("工作区身份异常".into());
    }
    Ok((version, id))
}

pub(crate) fn inspect(db: &Connection) -> Checked<(i64, String)> {
    let result = identity(db)?;
    if db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? != "ok"
        || db.prepare("PRAGMA foreign_key_check")?.exists([])?
        || db
            .prepare("SELECT 1 FROM sqlite_schema WHERE type IN ('trigger','view')")?
            .exists([])?
    {
        return Err("工作区完整性检查未通过".into());
    }
    db.prepare("SELECT id,title,revision,digest FROM notes LIMIT 0")?;
    let populated = if result.0 >= 6 {
        db.prepare("SELECT id,purged_at FROM purged_notes LIMIT 0")?;
        db.prepare("SELECT 1 FROM notes UNION ALL SELECT 1 FROM purged_notes LIMIT 1")?
            .exists([])?
    } else {
        db.prepare("SELECT 1 FROM notes LIMIT 1")?.exists([])?
    };
    if !populated {
        return Err("工作区完整性检查未通过".into());
    }
    db.prepare("SELECT name FROM assets LIMIT 0")?;
    if result.0 >= 2 {
        db.prepare("SELECT request,fingerprint,note,revision,pending FROM operations LIMIT 0")?;
        if !db.prepare("SELECT 1 FROM pragma_index_list('operations') WHERE name='one_pending' AND [unique] AND partial")?.exists([])? {
            return Err("保存凭据索引不完整".into());
        }
    }
    if result.0 >= 3 {
        db.prepare("SELECT request,fingerprint,action,note,tree_version,pending FROM tree_operations LIMIT 0")?;
        let floor = if result.0 >= 5 {
            "(SELECT tree_floor FROM library)"
        } else {
            "1"
        };
        // A parent reference can exist and still be part of a disconnected cycle.
        let active = if result.0 >= 4 {
            "WHERE deleted_at IS NULL"
        } else {
            ""
        };
        let valid: bool = db.query_row(
            &format!("WITH RECURSIVE active AS (SELECT id,parent,position FROM notes {active}),
             reachable(id) AS (
               SELECT id FROM active WHERE parent IS NULL
               UNION ALL SELECT n.id FROM active n JOIN reachable r ON n.parent=r.id
             )
             SELECT (SELECT count(*) FROM reachable)=(SELECT count(*) FROM active)
               AND NOT EXISTS (SELECT 1 FROM active GROUP BY parent
                 HAVING min(position)<>1 OR max(position)<>count(*) OR count(DISTINCT position)<>count(*))
               AND NOT EXISTS (SELECT 1 FROM operations JOIN tree_operations USING(request))
               AND (SELECT tree_version FROM library WHERE singleton=1)
                   = max({floor},coalesce((SELECT max(tree_version) FROM tree_operations WHERE pending IS NULL),1))
               AND (SELECT count(*) FROM operations WHERE pending IS NOT NULL)
                   + (SELECT count(*) FROM tree_operations WHERE pending IS NOT NULL) <= 1"),
            [],
            |r| r.get(0),
        )?;
        if !valid {
            return Err("页面树或变更凭据不一致，请保留原库".into());
        }
    }
    if result.0 >= 4 {
        let floor = if result.0 >= 5 { "point_floor" } else { "1" };
        let consistent: bool = db.query_row(
            &format!("SELECT point_version=max({floor},coalesce((SELECT max(version) FROM point_operations),1))
             AND NOT EXISTS (SELECT 1 FROM point_operations JOIN operations USING(request))
             AND NOT EXISTS (SELECT 1 FROM point_operations JOIN tree_operations USING(request))
             FROM library WHERE singleton=1"),
            [],
            |r| r.get(0),
        )?;
        if !consistent {
            return Err("知识点版本与变更凭据不一致".into());
        }
    }
    if result.0 >= 5
        && !db
            .prepare(
                "SELECT 1 FROM vault WHERE singleton=1 AND
         (receiving IS NULL OR (outgoing IS NULL AND base IS NOT NULL
            AND NOT EXISTS(SELECT 1 FROM operations WHERE pending IS NOT NULL)
            AND NOT EXISTS(SELECT 1 FROM tree_operations WHERE pending IS NOT NULL)))",
            )?
            .exists([])?
    {
        return Err("本机接收记录不完整或与未决操作冲突".into());
    }
    if result.0 >= 6
        && db
            .prepare("SELECT 1 FROM notes JOIN purged_notes USING(id) LIMIT 1")?
            .exists([])?
    {
        return Err("已彻底删除记录与现存页面冲突".into());
    }
    if result.0 >= 7 {
        db.prepare("SELECT note FROM map_islands LIMIT 0")?;
        if db
            .prepare(
                "SELECT 1 FROM map_islands m
                 JOIN notes n ON n.id=m.note
                 LEFT JOIN notes p ON p.id=n.parent
                 WHERE n.deleted_at IS NULL AND (
                     (n.parent IS NOT NULL AND (p.id IS NULL OR p.deleted_at IS NOT NULL OR p.parent IS NOT NULL))
                     OR (n.parent IS NOT NULL AND NOT EXISTS(SELECT 1 FROM map_islands mp WHERE mp.note=n.parent))
                 ) LIMIT 1",
            )?
            .exists([])?
        {
            return Err("云图岛屿记录与页面层级不一致".into());
        }
    }
    Ok(result)
}

fn initialize(root: &Path, examples: bool) -> Checked<()> {
    let notes = root.join("notes");
    fs::create_dir(&notes)?;
    fs::create_dir(notes.join("assets"))?;
    let part = root.join("mycloud.sqlite3.part");
    create(&part, &[])?;
    let mut db = connect(&part)?;
    let tx = db.transaction()?;
    tx.pragma_update(None, "application_id", APPLICATION)?;
    tx.execute_batch(V1)?;
    tx.execute_batch(V2)?;
    let append = |id: &str, title: &str, text: &str| -> Checked<()> {
        create(&notes.join(format!("{id}.md")), text.as_bytes())?;
        tx.execute(
            "INSERT INTO notes VALUES(?,?,1,?)",
            params![id, title, digest(text.as_bytes())],
        )?;
        Ok(())
    };
    if examples {
        append("welcome", "浮点数的有效精度", samples::WELCOME)?;
        append("long", "数值计算手记", &samples::long_sample())?;
    }
    append("scratch", "随手记", "")?;
    tx.execute_batch(V3)?;
    upgrade_v4(&tx, root)?;
    upgrade_v5(&tx)?;
    upgrade_v6(&tx)?;
    upgrade_v7(&tx)?;
    sync_dir(&notes)?;
    tx.commit()?;
    drop(db);
    fs::rename(part, root.join(DB))?;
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
        let db = connect(&root.join(DB))?;
        let (version, id) = inspect(&db)?;
        if current == Some(id.as_str()) {
            return Err("不能切换到同一知识库的副本".into());
        }
        let mut workspace = Self {
            index: Default::default(),
            root: root.to_owned(),
            db,
            id,
            version,
            files,
            _writer: writer,
        };
        // Resolve accepted writes using the old schema before taking a snapshot.
        if version >= 2 {
            workspace.recover()?;
        }
        store::verify_documents(&workspace)?;
        if version < VERSION {
            workspace.backup()?;
            let tx = workspace.db.transaction()?;
            if version == 1 {
                tx.execute_batch(V2)?;
            }
            if version < 3 {
                tx.execute_batch(V3)?;
            }
            if version < 4 {
                upgrade_v4(&tx, root)?;
            }
            if version < 5 {
                upgrade_v5(&tx)?;
            }
            if version < 6 {
                upgrade_v6(&tx)?;
            }
            upgrade_v7(&tx)?;
            if inspect(&tx)? != (VERSION, workspace.id.clone()) {
                return Err("升级后的工作区校验失败".into());
            }
            tx.commit()?;
            workspace.version = VERSION;
        }
        Ok(workspace)
    }

    fn backup(&self) -> Checked<()> {
        let mut name = self.root.file_name().ok_or("无效目录")?.to_owned();
        name.push(".backups");
        let folder = self.root.with_file_name(name);
        if !checked(&folder, true)? {
            fs::create_dir(&folder)?;
        }
        let nonce: String = self
            .db
            .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        let stem = format!("before-v{}-{nonce}", self.version);
        let part = folder.join(format!("{stem}.part"));
        create(&part, &[])?;
        let mut saved = connect(&part)?;
        let step = backup::Backup::new(&self.db, &mut saved)?.step(-1)?;
        if !matches!(step, backup::StepResult::Done)
            || inspect(&saved)? != (self.version, self.id.clone())
        {
            return Err("升级前快照校验失败，已停止升级".into());
        }
        drop(saved);
        fs::rename(part, folder.join(format!("{stem}.sqlite3")))?;
        sync_dir(&folder)?;
        sync_dir(folder.parent().ok_or("无效目录")?)
    }

    pub fn check(&self) -> Checked<()> {
        if checked_files(&self.root)? != self.files
            || identity(&self.db)? != (self.version, self.id.clone())
        {
            return Err("工作区已被替换，请重新打开".into());
        }
        Ok(())
    }

    pub fn reconnect(&mut self) -> Checked<()> {
        if checked_files(&self.root)? != self.files {
            return Err("工作区文件已经改变，无法核实上次保存".into());
        }
        let db = connect(&self.root.join(DB))?;
        if inspect(&db)? != (self.version, self.id.clone()) {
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

    fn legacy(root: &Path) -> Checked<String> {
        fs::create_dir(root)?;
        let notes = root.join("notes");
        fs::create_dir_all(notes.join("assets"))?;
        create(&root.join(LOCK), b"")?;
        create(&root.join(DB), b"")?;
        create(&notes.join("scratch.md"), b"legacy\r\n")?;
        let db = connect(&root.join(DB))?;
        db.pragma_update(None, "application_id", APPLICATION)?;
        db.execute_batch(V1)?;
        db.execute(
            "INSERT INTO notes VALUES('scratch','旧稿',7,?)",
            [digest(b"legacy\r\n")],
        )?;
        Ok(identity(&db)?.1)
    }

    #[test]
    fn v4_is_upgraded_with_sync_disabled_and_local_receipts_preserved() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("migrate");
        let id = legacy(&root)?;
        let mut db = connect(&root.join(DB))?;
        let tx = db.transaction()?;
        tx.execute_batch(V2)?;
        tx.execute_batch(V3)?;
        upgrade_v4(&tx, &root)?;
        tx.execute(
            "INSERT INTO operations VALUES('old','hash','scratch',7,NULL)",
            [],
        )?;
        tx.commit()?;
        drop(db);
        let ws = Workspace::open(&root, None)?;
        assert_eq!(ws.id, id);
        assert_eq!(ws.version, VERSION);
        assert!(ws.db.prepare("SELECT 1 FROM vault WHERE enabled=0 AND automatic=0 AND base IS NULL AND lineage=?")?.exists([&id])?);
        assert!(
            ws.db
                .prepare("SELECT 1 FROM operations WHERE request='old' AND revision=7")?
                .exists([])?
        );
        assert_eq!(fs::read(root.join("notes/scratch.md"))?, b"legacy\r\n");
        let snapshot = dir
            .path()
            .join("migrate.backups")
            .read_dir()?
            .next()
            .unwrap()?
            .path();
        assert_eq!(inspect(&connect(&snapshot)?)?, (4, id));
        Ok(())
    }

    #[test]
    fn duplicate_identity_is_rejected_before_migration() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("副本");
        let id = legacy(&root)?;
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
        assert!(
            fs::read_to_string(first.join("notes/long.md"))?
                .lines()
                .count()
                >= 12000
        );
        ws.reconnect()?;
        assert!(Workspace::open(&first, None).is_err());
        assert!(Workspace::create(&first, false).is_err());
        let id = ws.id.clone();
        drop(ws);
        assert_eq!(Workspace::open(&first, None)?.id, id);
        Ok(())
    }

    #[test]
    fn nested_and_project_folders_are_not_workspaces() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path();
        let ws = Workspace::create(root, false)?;
        let assets = root.join("notes/assets");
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
        legacy(&root)?;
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
    fn upgrade_takes_a_single_verified_snapshot_and_preserves_identity() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("library");
        let id = legacy(&root)?;
        let ws = Workspace::open(&root, None)?;
        assert_eq!(inspect(&ws.db)?, (VERSION, id.clone()));
        assert_eq!(fs::read(root.join("notes/scratch.md"))?, b"legacy\r\n");
        drop(ws);
        let second = Workspace::open(&root, None)?;
        assert_eq!(second.id, id);
        let folder = dir.path().join("library.backups");
        let mut entries = folder.read_dir()?;
        let part = entries.next().unwrap()?.path();
        assert_eq!(part.extension().unwrap(), "sqlite3");
        assert!(entries.next().is_none());
        let snapshot = connect(&part)?;
        assert_eq!(inspect(&snapshot)?, (1, id));
        assert_eq!(
            snapshot.query_row("SELECT revision FROM notes", [], |r| r.get::<_, i64>(0))?,
            7
        );
        Ok(())
    }

    #[test]
    fn v2_save_is_finished_before_snapshot_and_tree_upgrade() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("library");
        let id = legacy(&root)?;
        let notes = root.join("notes");
        let db = connect(&root.join(DB))?;
        db.execute_batch(V2)?;
        create(&notes.join("long.md"), b"second")?;
        db.execute(
            "INSERT INTO notes VALUES('long','第二篇',1,?)",
            [digest(b"second")],
        )?;

        // A D2 save that reached the intent log, but published neither file.
        let request = "7c519a80-f53e-4275-831f-d2c61db73aaa";
        let batch = "a".repeat(32);
        let image = b"GIF89a-test";
        let name = format!("{}.gif", digest(image));
        let text = format!("![图](assets/{name})\r\n");
        create(&notes.join(format!("assets/.{batch}-{name}")), image)?;
        create(&notes.join(format!(".{batch}-scratch.md")), text.as_bytes())?;
        let new = digest(text.as_bytes());
        let hash = digest(&serde_json::to_vec(&(
            &id,
            request,
            "scratch",
            7,
            &new,
            [&name],
        ))?);
        let plan = serde_json::json!({
            "batch":batch, "old":digest(b"legacy\r\n"), "new":new, "supplied":[name]
        });
        db.execute(
            "INSERT INTO operations VALUES(?,?,'scratch',8,?)",
            params![request, hash, plan.to_string()],
        )?;
        drop(db);

        let ws = Workspace::open(&root, None)?;
        assert_eq!(ws.id, id);
        assert_eq!(ws.tree_version()?, 1);
        let pages = ws.pages()?;
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].id, "scratch");
        assert_eq!(pages[1].id, "long");
        assert_eq!(fs::read(notes.join("scratch.md"))?, text.as_bytes());
        assert_eq!(fs::read(notes.join("assets").join(&name))?, image);
        let path = dir
            .path()
            .join("library.backups")
            .read_dir()?
            .next()
            .unwrap()?
            .path();
        let snapshot = connect(&path)?;
        assert_eq!(inspect(&snapshot)?, (2, id));
        for db in [&snapshot, &ws.db] {
            assert!(
                db.prepare(
                    "SELECT 1 FROM operations JOIN notes ON notes.id=operations.note
                 WHERE request=? AND fingerprint=? AND pending IS NULL AND notes.revision=8",
                )?
                .exists(params![request, hash])?
            );
        }
        Ok(())
    }

    #[test]
    fn v3_pending_create_is_recovered_before_the_v4_tables_exist() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("library");
        let library = legacy(&root)?;
        let db = connect(&root.join(DB))?;
        db.execute_batch(V2)?;
        db.execute_batch(V3)?;
        let request = "78509430-c91c-4cab-bfcd-ab37514bf570";
        // Freeze the v3 wire format: a future serializer change must not
        // silently invalidate an already accepted request.
        let pending = format!(
            r#"{{"library":"{library}","requestId":"{request}","base":1,"action":"create","title":"子页","parent":"scratch"}}"#
        );
        let hash = digest(pending.as_bytes());
        let child = format!("n{}", &hash[..32]);
        db.execute(
            "INSERT INTO tree_operations VALUES(?,?,'create',?,2,?)",
            params![request, hash, child, pending],
        )?;
        drop(db);

        let mut ws = Workspace::open(&root, None)?;
        assert_eq!(ws.tree_version()?, 2);
        let pages = ws.pages()?;
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[1].id, child);
        assert_eq!(pages[1].parent.as_deref(), Some("scratch"));
        assert!(fs::read(root.join(format!("notes/{child}.md")))?.is_empty());
        let receipt = ws.change_tree(serde_json::from_str(&pending)?).unwrap();
        assert_eq!(serde_json::to_value(receipt)?["id"], child);
        assert_eq!(ws.tree_version()?, 2);
        let path = dir
            .path()
            .join("library.backups")
            .read_dir()?
            .next()
            .unwrap()?
            .path();
        let snapshot = connect(&path)?;
        assert_eq!(inspect(&snapshot)?, (3, library));
        assert!(
            snapshot
                .prepare("SELECT 1 FROM tree_operations WHERE request=? AND pending IS NULL")?
                .exists([request])?
        );
        Ok(())
    }

    #[test]
    fn failed_snapshot_and_invalid_markdown_leave_v1_intact() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("library");
        legacy(&root)?;
        let path = root.join(DB);
        let previous = fs::read(&path)?;
        let body = root.join("notes/scratch.md");
        fs::write(&body, b"other")?;
        assert!(Workspace::open(&root, None).is_err());
        assert_eq!(fs::read(&path)?, previous);
        assert_eq!(fs::read(&body)?, b"other");
        fs::write(body, b"legacy\r\n")?;
        let folder = dir.path().join("library.backups");
        create(&folder, b"unrelated")?;
        assert!(Workspace::open(&root, None).is_err());
        assert_eq!(fs::read(&path)?, previous);
        assert_eq!(fs::read(&folder)?, b"unrelated");
        Ok(())
    }

    #[test]
    fn failed_second_ddl_rolls_back_table_and_version() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("library");
        let id = legacy(&root)?;
        // Let the first DDL succeed, then collide with the new index name.
        let path = root.join(DB);
        connect(&path)?.execute_batch("CREATE TABLE one_pending(n INTEGER)")?;
        assert!(Workspace::open(&root, None).is_err());
        let old = connect(&path)?;
        assert_eq!(inspect(&old)?, (1, id));
        assert!(old.prepare("SELECT * FROM operations").is_err());
        assert_eq!(dir.path().join("library.backups").read_dir()?.count(), 1);
        Ok(())
    }

    #[test]
    fn v5_is_upgraded_to_v6_with_backup_and_preserves_vault_config() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("migrate5");
        let id = legacy(&root)?;
        let mut db = connect(&root.join(DB))?;
        let tx = db.transaction()?;
        tx.execute_batch(V2)?;
        tx.execute_batch(V3)?;
        upgrade_v4(&tx, &root)?;
        upgrade_v5(&tx)?;
        tx.execute(
            "UPDATE vault SET repo='owner/notes',branch='knowledge',automatic=1 WHERE singleton=1",
            [],
        )?;
        tx.execute(
            "INSERT INTO operations VALUES('old','hash','scratch',7,NULL)",
            [],
        )?;
        tx.commit()?;
        drop(db);
        let ws = Workspace::open(&root, None)?;
        assert_eq!(ws.id, id);
        assert_eq!(ws.version, VERSION);
        assert!(
            ws.db
                .prepare("SELECT 1 FROM vault WHERE repo='owner/notes' AND branch='knowledge' AND automatic=1 AND lineage=?")?
                .exists([&id])?
        );
        assert!(
            ws.db
                .prepare("SELECT 1 FROM operations WHERE request='old' AND revision=7")?
                .exists([])?
        );
        let snapshot = dir
            .path()
            .join("migrate5.backups")
            .read_dir()?
            .next()
            .unwrap()?
            .path();
        assert_eq!(inspect(&connect(&snapshot)?)?, (5, id));
        Ok(())
    }

    #[test]
    fn v6_is_upgraded_to_v7_with_backup_and_preserves_purged_notes() -> Checked<()> {
        let dir = tempdir()?;
        let root = dir.path().join("migrate6");
        let id = legacy(&root)?;
        let mut db = connect(&root.join(DB))?;
        let tx = db.transaction()?;
        tx.execute_batch(V2)?;
        tx.execute_batch(V3)?;
        upgrade_v4(&tx, &root)?;
        upgrade_v5(&tx)?;
        upgrade_v6(&tx)?;
        tx.execute(
            "INSERT INTO purged_notes(id,purged_at) VALUES('gone','2026-12-19 10:00:00.000')",
            [],
        )?;
        tx.commit()?;
        drop(db);
        let ws = Workspace::open(&root, None)?;
        assert_eq!(ws.id, id);
        assert_eq!(ws.version, VERSION);
        assert!(
            ws.db
                .prepare("SELECT 1 FROM purged_notes WHERE id='gone'")?
                .exists([])?
        );
        assert!(ws.pages()?.iter().all(|p| !p.island));
        let snapshot = dir
            .path()
            .join("migrate6.backups")
            .read_dir()?
            .next()
            .unwrap()?
            .path();
        assert_eq!(inspect(&connect(&snapshot)?)?, (6, id));
        Ok(())
    }
}
