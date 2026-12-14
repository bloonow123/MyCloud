//! D1's isolated, fixed sample library. No IPC argument is a filesystem path.
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    error::Error,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

const IDS: [&str; 3] = ["welcome", "long", "scratch"];
const DB: &str = "mycloud.sqlite3";
const WELCOME: &str = r#"# 浮点数的有效精度

给一个整数加上 1，结果一定比它大吗？如果用 **单精度浮点数** 存储，答案取决于这个整数落在哪个区间。

## 从相邻两个数的间距说起

IEEE 754 的 binary32 格式有 24 位有效精度。在区间 $[2^{24},\,2^{25})$ 内，相邻两个可表示数的间距为

$$
\Delta = 2^{24-(24-1)} = 2.
$$

也就是说，从 16 777 216 开始，每隔一个整数才能找到下一个可精确表示的值。

| 输入的整数 | 存储的值 | 说明 |
| --- | --- | --- |
| 16 777 216 | 16 777 216 | 精确表示 |
| 16 777 217 | 16 777 216 | 中点，向偶数舍入 |
| 16 777 218 | 16 777 218 | 精确表示 |

## 用代码验证

```rust
let x = 16_777_216_f32;
assert_eq!(x + 1.0, x);
assert_eq!(x + 2.0, 16_777_218.0);
```

这里的「偶数」指末位有效二进制数为 0。若换成 16 777 219，舍入方向会反过来，结果为 16 777 220。
"#;

fn long_sample() -> String {
    let mut text = String::from("# 数值计算手记\n\n");
    for i in 0..1500 {
        let x = (1 << 24) + i * 4;
        text.push_str(&format!(
            "## 算例 {} · 从 {x} 开始\n\n在 binary32 中，相邻可表示值为 {x} 和 {}，中点是 {}。\n\n按最接近、遇中点向偶数舍入，这个中点取左侧的值。\n\n再前进一步：{} 恰好可以表示，{} 则会舍入到 {}。\n\n",
            i + 1, x + 2, x + 1, x + 2, x + 3, x + 4
        ));
    }
    text
}

#[derive(Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub data: String,
}

#[derive(Serialize)]
pub struct Note {
    pub id: String,
    pub revision: i64,
    pub text: String,
    pub assets: Vec<Asset>,
}

pub struct Store {
    root: PathBuf,
    db: Connection,
    _writer: File,
}

type Checked<T> = Result<T, Box<dyn Error>>;

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn checked(path: &Path, directory: bool) -> Checked<bool> {
    let info = match path.symlink_metadata() {
        Ok(info) => info,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if (directory && !info.is_dir()) || (!directory && !info.is_file()) {
        return Err("工作区路径不是普通文件或目录".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes() & 0x400 != 0 {
            return Err("工作区路径不能包含重解析点".into());
        }
        if !directory && winapi_util::file::information(&File::open(path)?)?.number_of_links() != 1
        {
            return Err("工作区文件不能是硬链接".into());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !directory && info.nlink() != 1 {
            return Err("工作区文件不能是硬链接".into());
        }
    }
    Ok(true)
}

fn check_dirs(root: &Path) -> Checked<()> {
    for parent in root.ancestors().collect::<Vec<_>>().into_iter().rev() {
        checked(parent, true)?;
    }
    Ok(())
}

fn sync_dir(_dir: &Path) -> Checked<()> {
    #[cfg(unix)]
    File::open(_dir)?.sync_all()?;
    Ok(())
}

fn create(path: &Path, bytes: &[u8]) -> Checked<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn read_file(path: &Path) -> Checked<Vec<u8>> {
    if !checked(path, false)? {
        return Err("试写库缺少文件，请保留现场".into());
    }
    Ok(fs::read(path)?)
}

fn images(text: &str) -> BTreeSet<&str> {
    text.split("](assets/")
        .skip(1)
        .filter_map(|tail| {
            let name = tail.split([')', ' ', '\n', '\r', '\t']).next()?;
            let (hash, ext) = name.split_once('.')?;
            (hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                && matches!(ext, "png" | "jpg" | "gif" | "webp"))
            .then_some(name)
        })
        .collect()
}

fn check_image(name: &str, data: &[u8]) -> Checked<()> {
    let valid = match name.rsplit('.').next() {
        Some("png") => data.starts_with(b"\x89PNG\r\n\x1a\n"),
        Some("jpg") => data.starts_with(b"\xff\xd8\xff"),
        Some("gif") => data.starts_with(b"GIF89a") || data.starts_with(b"GIF87a"),
        Some("webp") => data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP"),
        _ => false,
    };
    if !valid || data.len() > 8 * 1024 * 1024 || !name.starts_with(&digest(data)) {
        return Err("图片类型、大小或内容摘要不符".into());
    }
    Ok(())
}

impl Store {
    pub fn open(root: &Path) -> Result<Self, String> {
        Self::start(root).map_err(|e| e.to_string())
    }

    fn start(root: &Path) -> Checked<Self> {
        if !root.is_absolute() {
            return Err("需要独立的本地试写目录".into());
        }
        check_dirs(root)?;
        fs::create_dir_all(root)?;
        let new = root.read_dir()?.next().is_none();
        let lock = root.join(".writer");
        let path = root.join(DB);
        if !new && (!checked(&lock, false)? || !checked(&path, false)?) {
            return Err("目标目录不为空且不是完整的 D1 试写库".into());
        }
        let writer = File::options()
            .read(true)
            .write(true)
            .create_new(new)
            .open(lock)?;
        writer.try_lock().map_err(|_| "试写库已由另一程序打开")?;
        for suffix in ["-journal", "-wal", "-shm"] {
            checked(&root.join(format!("{DB}{suffix}")), false)?;
        }

        if new {
            let notes = root.join("notes");
            fs::create_dir(&notes)?;
            fs::create_dir(notes.join("assets"))?;
            let part = root.join("d1.part");
            create(&part, &[])?;
            let mut db = Connection::open_with_flags(&part, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            let tx = db.transaction()?;
            tx.execute_batch(
                "PRAGMA application_id=0x4d434431; PRAGMA user_version=1;
                 CREATE TABLE notes(
                   id TEXT PRIMARY KEY, revision INTEGER NOT NULL CHECK(revision>0),
                   digest TEXT NOT NULL, pending TEXT, stage TEXT,
                   CHECK ((pending IS NULL) = (stage IS NULL))
                 )",
            )?;
            let long = long_sample();
            for (id, text) in IDS.into_iter().zip([WELCOME, &long, ""]) {
                create(&notes.join(format!("{id}.md")), text.as_bytes())?;
                tx.execute(
                    "INSERT INTO notes(id,revision,digest) VALUES(?,1,?)",
                    params![id, digest(text.as_bytes())],
                )?;
            }
            sync_dir(&notes)?;
            tx.commit()?;
            drop(db);
            fs::rename(part, &path)?;
            sync_dir(root)?;
        }
        let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL")?;
        let app: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let integrity: String = db.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if app != 0x4d434431 || version != 1 || integrity != "ok" {
            return Err("试写库格式或版本不匹配，未重新初始化".into());
        }
        let store = Self {
            root: root.to_owned(),
            db,
            _writer: writer,
        };
        for id in IDS {
            store.load(id)?;
        }
        Ok(store)
    }

    fn paths(&self, id: &str) -> Checked<PathBuf> {
        if !IDS.contains(&id) {
            return Err("不存在这份试写笔记".into());
        }
        let notes = self.root.join("notes");
        check_dirs(&notes.join("assets"))?;
        if !checked(&self.root.join(DB), false)? || !notes.join("assets").is_dir() {
            return Err("试写库不完整".into());
        }
        for suffix in ["-journal", "-wal", "-shm"] {
            checked(&self.root.join(format!("{DB}{suffix}")), false)?;
        }
        Ok(notes)
    }

    pub fn read(&self, id: &str) -> Result<Note, String> {
        self.load(id).map_err(|e| e.to_string())
    }

    // A committed intent names the exact old and new bytes. Never guess which
    // version won from the mere presence or absence of a temporary file.
    fn load(&self, id: &str) -> Checked<Note> {
        let notes = self.paths(id)?;
        let target = notes.join(format!("{id}.md"));
        let (mut revision, old, pending, stage): (i64, String, Option<String>, Option<String>) =
            self.db.query_row(
                "SELECT revision,digest,pending,stage FROM notes WHERE id=?",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
        let mut body = read_file(&target)?;
        let actual = digest(&body);
        let mut publish = None;
        if let Some(expected) = &pending {
            if &actual != expected {
                let tag = stage.ok_or("缺少暂存标识")?;
                if actual != old || tag.len() != 32 || !tag.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("无法核实中断保存，文件已保留".into());
                }
                let part = notes.join(format!(".{tag}-{id}.md"));
                body = read_file(&part)?;
                if &digest(&body) != expected {
                    return Err("暂存正文校验失败，文件已保留".into());
                }
                publish = Some(part);
            }
        } else if actual != old {
            return Err("正文已被外部修改，请保留文件并核对".into());
        }
        let text = String::from_utf8(body)?;
        let mut assets = Vec::new();
        for name in images(&text) {
            let data = read_file(&notes.join("assets").join(name))?;
            check_image(name, &data)?;
            assets.push(Asset {
                name: name.into(),
                data: STANDARD.encode(data),
            });
        }
        if let Some(expected) = pending {
            if let Some(part) = publish {
                fs::rename(part, &target)?;
            }
            sync_dir(&notes)?;
            if digest(&read_file(&target)?) != expected {
                return Err("正文发布校验失败，请保留现场".into());
            }
            self.db.execute(
                "UPDATE notes SET revision=revision+1,digest=pending,pending=NULL,stage=NULL WHERE id=?",
                [id],
            )?;
            revision += 1;
        }
        Ok(Note {
            id: id.to_owned(),
            revision,
            text,
            assets,
        })
    }

    pub fn save(
        &mut self,
        id: &str,
        base: i64,
        text: &str,
        assets: Vec<Asset>,
    ) -> Result<Note, String> {
        self.accept(id, base, text, assets)
            .map_err(|e| e.to_string())?;
        self.read(id)
    }

    fn accept(&self, id: &str, base: i64, text: &str, assets: Vec<Asset>) -> Checked<()> {
        let current = self.load(id)?;
        if current.revision != base {
            return Err("笔记已更新，请核对原稿后再保存".into());
        }
        if current.text == text {
            return Ok(());
        }
        let notes = self.root.join("notes");
        let folder = notes.join("assets");
        let tag: String = self
            .db
            .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        // Immutable images can be shared. Only the accepted Markdown makes a
        // new image visible; an interrupted preparation never removes an image.
        for name in images(text) {
            let path = folder.join(name);
            if checked(&path, false)? {
                check_image(name, &fs::read(path)?)?;
            } else {
                let asset = assets
                    .iter()
                    .find(|a| a.name == name)
                    .ok_or("未找到待保存的图片")?;
                let data = STANDARD.decode(&asset.data)?;
                check_image(name, &data)?;
                let staged = folder.join(format!(".{tag}-{name}"));
                create(&staged, &data)?;
                fs::rename(staged, path)?;
            }
        }
        sync_dir(&folder)?;
        create(&notes.join(format!(".{tag}-{id}.md")), text.as_bytes())?;
        sync_dir(&notes)?;
        self.db.execute(
            "UPDATE notes SET pending=?,stage=? WHERE id=?",
            params![digest(text.as_bytes()), tag, id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn manual_save_reopens_exact_bytes_and_refuses_stale_writes() {
        let dir = tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        assert!(Store::open(dir.path()).is_err());
        assert!(store.read("../outside").is_err());
        assert!(store.read("long").unwrap().text.lines().count() >= 12_000);
        let body = "# 试写\r\n\r\n中文、代码与 $x^2$";
        let saved = store.save("scratch", 1, body, vec![]).unwrap();
        assert_eq!(saved.revision, 2);
        assert!(store.save("scratch", 1, "旧稿", vec![]).is_err());
        drop(store);
        let reopened = Store::open(dir.path()).unwrap().read("scratch").unwrap();
        assert_eq!(reopened.text, body);
        assert_eq!(reopened.revision, saved.revision);
    }

    #[test]
    fn reopen_completes_intent_before_and_after_file_replacement_only_once() {
        for replaced in [false, true] {
            let dir = tempdir().unwrap();
            let store = Store::open(dir.path()).unwrap();
            store.accept("scratch", 1, "新稿", vec![]).unwrap();
            if replaced {
                let notes = dir.path().join("notes");
                let tag: String = store
                    .db
                    .query_row("SELECT stage FROM notes WHERE id='scratch'", [], |r| {
                        r.get(0)
                    })
                    .unwrap();
                fs::rename(
                    notes.join(format!(".{tag}-scratch.md")),
                    notes.join("scratch.md"),
                )
                .unwrap();
            }
            drop(store);
            for _ in 0..2 {
                let note = Store::open(dir.path()).unwrap().read("scratch").unwrap();
                assert_eq!(note.text, "新稿");
                assert_eq!(note.revision, 2);
            }
        }
    }

    #[test]
    fn never_overwrite_a_third_version_or_adopt_a_foreign_directory() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("demo");
        let store = Store::open(&root).unwrap();
        store.accept("scratch", 1, "新稿", vec![]).unwrap();
        drop(store);
        let path = root.join("notes/scratch.md");
        fs::write(&path, "外部内容").unwrap();
        assert!(Store::open(&root).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "外部内容");
        assert!(Store::open(dir.path()).is_err());
        assert!(!dir.path().join(".writer").exists());
    }

    #[test]
    fn only_referenced_verified_images_round_trip() {
        let dir = tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let png = b"\x89PNG\r\n\x1a\nsample";
        let name = format!("{}.png", digest(png));
        let body = format!("![示例](assets/{name})");
        let data = STANDARD.encode(png);
        let bad = Asset {
            name: name.clone(),
            data: STANDARD.encode(b"wrong"),
        };
        assert!(store.save("scratch", 1, &body, vec![bad]).is_err());
        assert!(store.save("scratch", 1, &body, vec![]).is_err());
        let image = Asset {
            name,
            data: data.clone(),
        };
        store.save("scratch", 1, &body, vec![image]).unwrap();
        drop(store);
        let mut reopened = Store::open(dir.path()).unwrap();
        let note = reopened.read("scratch").unwrap();
        assert_eq!(note.assets.len(), 1);
        assert_eq!(note.assets[0].data, data);
        assert!(
            reopened
                .save("scratch", 2, "无图", vec![])
                .unwrap()
                .assets
                .is_empty()
        );
    }

    #[test]
    fn hard_linked_note_cannot_be_read_or_replaced() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("demo");
        let mut store = Store::open(&root).unwrap();
        let external = dir.path().join("external");
        fs::hard_link(root.join("notes/scratch.md"), &external).unwrap();
        assert!(store.read("scratch").is_err());
        assert!(store.save("scratch", 1, "新稿", vec![]).is_err());
        assert_eq!(fs::read(external).unwrap(), b"");
    }
}
