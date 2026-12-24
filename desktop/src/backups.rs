//! Local publication receipts belong to this installation, not the portable archive.
//! Never infer ownership from a directory name, age or shared cloud lineage.
use super::*;
use crate::files::read_file;
use crate::workspace::{FileKey, file_key};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Manual,
    Auto,
    Sync,
    Upgrade,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Entry {
    id: String,
    pub time: String,
    kind: Kind,
    bytes: u64,
    pages: usize,
    assets: usize,
    identity: FileKey,
    manifest: String,
    content: String,
}

impl Entry {
    fn path(&self, ws: &Workspace) -> Checked<PathBuf> {
        // IDs are generated here, never paths from a manifest or the UI.
        if self.id.len() != 32
            || !self.id.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f'))
            || self.time.len() != 23
            || !self
                .time
                .bytes()
                .all(|c| c.is_ascii_digit() || b" -:.".contains(&c))
        {
            return Err("本机备份登记无效".into());
        }
        let path = backup_dir(ws)?.join(format!(
            "MyCloud-{}-{}",
            self.time.replace([' ', ':', '.'], "-"),
            self.id
        ));
        self.check(&path)?;
        Ok(path)
    }
    fn check(&self, path: &Path) -> Checked<()> {
        check_dirs(path)?;
        if !checked(path, true)?
            || file_key(path)? != self.identity
            || digest(&read_file(
                &path.join(archive::MANIFEST),
                archive::MANIFEST_LIMIT,
            )?) != self.manifest
        {
            return Err("备份目录或清单已变化，未操作".into());
        }
        Ok(())
    }
    fn summary(&self) -> Value {
        json!({"id":self.id,"time":self.time,"kind":self.kind,"bytes":self.bytes,"pages":self.pages,"assets":self.assets})
    }
}

fn registered(ws: &Workspace) -> Checked<Vec<Entry>> {
    let raw: String = ws
        .db
        .query_row("SELECT backups FROM vault", [], |r| r.get(0))?;
    Ok(serde_json::from_str(&raw)?)
}

pub(super) fn list(ws: &Workspace) -> Checked<Vec<Entry>> {
    let mut entries = registered(ws)?;
    entries.retain(|e| e.path(ws).is_ok());
    Ok(entries)
}

pub(super) fn view(ws: &Workspace) -> Checked<Value> {
    Ok(json!({"backups":list(ws)?.iter().map(Entry::summary).collect::<Vec<_>>()}))
}

pub(super) fn locate(ws: &Workspace, id: &str) -> Checked<PathBuf> {
    list(ws)?
        .iter()
        .find(|e| e.id == id)
        .ok_or("所选备份不可用")?
        .path(ws)
}

fn update(ws: &Workspace, entries: &[Entry]) -> Checked<()> {
    ws.db.execute(
        "UPDATE vault SET backups=?",
        [serde_json::to_string(entries)?],
    )?;
    Ok(())
}

fn inventory(path: &Path) -> Checked<(Vec<PathBuf>, u64)> {
    check_dirs(path)?;
    let assets = path.join("assets");
    check_dirs(&assets)?;
    let manifest = archive::read_manifest(path)?;
    let mut files = vec![path.join(archive::MANIFEST), path.join(archive::DATABASE)];
    files.extend(manifest.images.iter().map(|name| assets.join(name)));
    let mut size = 0;
    for file in &files {
        if !checked(file, false)? {
            return Err("备份不完整".into());
        }
        size += file.metadata()?.len();
    }
    Ok((files, size))
}

// Check the whole deletion plan before deleting even one image. A read-only
// SQLite handle can permit verification while denying FILE_SHARE_DELETE.
#[cfg(windows)]
fn available(path: &Path, directory: bool) -> Checked<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let file = File::options()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if !directory && file.metadata()?.permissions().readonly() {
        return Err("备份含只读文件，未清理".into());
    }
    Ok(())
}

fn erase(ws: &Workspace, entry: &Entry) -> Checked<()> {
    let path = entry.path(ws)?;
    let (files, size) = inventory(&path)?;
    if size != entry.bytes {
        return Err("备份大小已变化".into());
    }
    let assets = path.join("assets");
    let assets_id = file_key(&assets)?;
    let keys = files
        .iter()
        .map(|p| file_key(p))
        .collect::<Checked<Vec<_>>>()?;
    archive::verify(&path)?;
    entry.check(&path)?;
    #[cfg(windows)]
    {
        available(&path, true)?;
        available(&assets, true)?;
        for file in &files {
            available(file, false)?;
        }
    }
    for (file, key) in files.into_iter().zip(keys).rev() {
        check_dirs(&assets)?;
        if file_key(&path)? != entry.identity
            || file_key(&assets)? != assets_id
            || !checked(&file, false)?
            || file_key(&file)? != key
        {
            return Err("备份目录或文件已变化".into());
        }
        fs::remove_file(file)?;
    }
    // Never follow a newly substituted path or recurse through unexpected files.
    check_dirs(&assets)?;
    if file_key(&path)? != entry.identity || file_key(&assets)? != assets_id {
        return Err("备份目录已变化".into());
    }
    fs::remove_dir(assets)?;
    fs::remove_dir(path)?;
    Ok(())
}

pub(super) fn remove(ws: &Workspace, ids: &[String]) -> Checked<Value> {
    // Publishing or removing a different backup must not forget a temporarily
    // locked copy. Only the display list filters unavailable entries.
    let mut entries = registered(ws)?;
    let selected: BTreeSet<_> = ids.iter().collect();
    if ids.is_empty()
        || ids.len() != selected.len()
        || entries.iter().filter(|e| selected.contains(&e.id)).count() != ids.len()
    {
        return Err("所选备份有变化，请刷新并重新确认".into());
    }
    let mut removed = 0;
    entries.retain(|entry| {
        if !selected.contains(&entry.id) || erase(ws, entry).is_err() {
            return true;
        }
        removed += 1;
        false
    });
    update(ws, &entries)?;
    let mut result = view(ws)?;
    result["message"] = json!(format!("已删除 {removed} 份本机备份。"));
    if removed != ids.len() {
        result["warning"] = json!(format!(
            "{} 份备份未能完整清理，请检查文件完整性与占用情况。",
            ids.len() - removed
        ))
    }
    Ok(result)
}

pub(super) fn trim(ws: &Workspace, kind: Kind, settings: &Settings) -> Checked<()> {
    if !settings.cleanup {
        return Ok(());
    }
    let keep = match kind {
        Kind::Auto => settings.keep_auto,
        Kind::Sync => settings.keep_sync,
        _ => return Ok(()),
    };
    let entries = registered(ws)?;
    // Publication order is independent of wall clock changes. Never drop
    // older copies if even the newest member has become inaccessible.
    let group: Vec<_> = entries.iter().filter(|e| e.kind == kind).collect();
    if group.len() <= keep {
        return Ok(());
    }
    for e in &group[..keep] {
        archive::verify(&e.path(ws)?)?;
    }
    let ids: Vec<_> = group[keep..].iter().map(|e| e.id.clone()).collect();
    let result = remove(ws, &ids)?;
    if result["warning"].is_string() {
        return Err("部分旧备份未清理".into());
    }
    Ok(())
}

pub(super) fn record(
    ws: &Workspace,
    path: &Path,
    id: String,
    time: String,
    kind: Kind,
    info: archive::Info,
) -> Checked<()> {
    let entry = Entry {
        id,
        time,
        kind,
        identity: file_key(path)?,
        manifest: digest(&read_file(
            &path.join(archive::MANIFEST),
            archive::MANIFEST_LIMIT,
        )?),
        bytes: inventory(path)?.1,
        pages: info.pages,
        assets: info.assets,
        content: info.content,
    };
    if entry.path(ws)? != path {
        return Err("备份位置不一致".into());
    }
    let mut entries = registered(ws)?;
    entries.insert(0, entry);
    update(ws, &entries)
}

pub(super) fn covered(ws: &Workspace, content: &str) -> Checked<bool> {
    let entries = list(ws)?;
    Ok(entries.first().is_some_and(|e| {
        e.content == content && e.path(ws).and_then(|p| archive::verify(&p)).is_ok()
    }))
}

#[cfg(test)]
mod tests {
    use super::super::tests::Device;
    use super::*;
    use tempfile::tempdir;

    const BYTES: &[u8] = b"GIF89a-isolated";
    fn sample(dir: &Path) -> Checked<(Device, String, PathBuf, PathBuf)> {
        let mut device = Device::new(&dir.join("device"))?;
        let live = folder(dir, "sample")?;
        device.open_scratch(&live)?;
        let name = format!("{}.gif", digest(BYTES));
        create(&live.join("assets").join(&name), BYTES)?;
        current(&device.app, device.id().as_deref(), |ws| {
            ws.db
                .execute("INSERT INTO assets(name) VALUES(?)", [&name])?;
            Ok(())
        })?;
        device.action("backup")?;
        let id = device.action("backups")?["backups"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let path = current(&device.app, device.id().as_deref(), |ws| locate(ws, &id))?;
        let image = path.join("assets").join(&name);
        Ok((device, id, path, image))
    }

    #[test]
    fn cleanup_skips_foreign_entries_links_and_replaced_payloads() -> Checked<()> {
        let dir = tempdir()?;
        let (mut device, id, path, image) = sample(dir.path())?;
        let db = path.join(archive::DATABASE);
        let delete = json!({"action":"removeBackups","ids":[id]});
        let blocked = |device: &mut Device| -> Checked<()> {
            assert!(device.command(delete.clone(), &[])?["warning"].is_string());
            assert_eq!(fs::read(&image)?, BYTES);
            assert!(db.is_file());
            Ok(())
        };
        let extra = path.join("assets").join("personal");
        create(&extra, b"keep")?;
        blocked(&mut device)?;
        assert_eq!(fs::read(&extra)?, b"keep");
        fs::remove_file(&extra)?;
        fs::create_dir(&extra)?;
        blocked(&mut device)?;
        fs::remove_dir(&extra)?;
        let alias = dir.path().join("other.gif");
        fs::hard_link(&image, &alias)?;
        blocked(&mut device)?;
        assert_eq!(fs::read(&alias)?, BYTES);
        fs::remove_file(&alias)?;
        let original = fs::read(&db)?;
        let mut different = original.clone();
        *different.last_mut().unwrap() ^= 1;
        fs::write(&db, &different)?;
        blocked(&mut device)?;
        assert_eq!(fs::read(&db)?, different);
        fs::write(&db, original)?;
        assert!(device.command(delete, &[])?["warning"].is_null());
        assert!(!path.exists());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn locked_database_protects_images_and_locked_manifest_keeps_ownership() -> Checked<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempdir()?;
        let (mut device, id, path, image) = sample(dir.path())?;
        let delete = json!({"action":"removeBackups","ids":[id]});
        let held = File::options()
            .read(true)
            .share_mode(1)
            .open(path.join(archive::DATABASE))?;
        let reply = device.command(delete.clone(), &[])?;
        assert!(reply["warning"].is_string());
        drop(held);
        assert_eq!(fs::read(image)?, BYTES);
        archive::verify(&path)?;
        let held = File::options()
            .read(true)
            .share_mode(0)
            .open(path.join(archive::MANIFEST))?;
        device.action("backup")?;
        drop(held);
        assert_eq!(
            device.action("backups")?["backups"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(device.command(delete, &[])?["warning"].is_null());
        assert!(!path.exists());
        Ok(())
    }
}
