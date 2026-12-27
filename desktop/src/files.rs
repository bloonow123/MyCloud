//! File boundary shared by editor saves, automatic link edits and the TODO file.
//! IPC paths are always slash-separated and relative to the selected directory.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

pub type Result<T> = std::result::Result<T, String>;
pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn body(raw: &str) -> &str {
    raw.strip_prefix('\u{feff}').unwrap_or(raw)
}
pub fn is_article(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".md")
}
pub fn hidden_dir(name: &str) -> bool {
    name.eq_ignore_ascii_case(".git")
        || name.eq_ignore_ascii_case(".mycloud")
        || name.to_ascii_lowercase().ends_with(".assets")
}
pub fn assets(article: &str) -> String {
    format!("{}.assets", &article[..article.len() - 3])
}
pub fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}
pub fn component(name: &str) -> Result<()> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        || matches!(
            stem.as_str(),
            "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
        )
        || (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(
                &stem[3..],
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
    {
        return Err(format!("文件或目录名无效：{name}"));
    }
    Ok(())
}
pub fn redirected(info: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    info.file_type().is_symlink()
}
pub fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(m) if redirected(&m) => Err("不通过链接或重解析点读写文件".into()),
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
pub fn root(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err("请选择本机目录".into());
    }
    let dir = dunce::canonicalize(path).map_err(|e| e.to_string())?;
    if !dir.is_dir()
        || dir
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case(".git"))
    {
        return Err("请选择普通文件目录".into());
    }
    fs::read_dir(&dir).map_err(|e| format!("无法打开目录：{e}"))?;
    Ok(dir)
}

// A missing leaf is allowed for exclusive creation. A missing parent (None)
// proves a link is broken; access errors and junctions do not.
fn child(root: &Path, rel: &str, allow_assets: bool) -> Result<Option<PathBuf>> {
    if !metadata(root)?.is_some_and(|m| m.is_dir()) {
        return Err("知识库目录已不可用".into());
    }
    let mut p = root.to_owned();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        component(part)?;
        if hidden_dir(part) && !(allow_assets && part.to_ascii_lowercase().ends_with(".assets")) {
            return Err("不能操作资源或保留目录".into());
        }
        p.push(part);
        let m = metadata(&p)?;
        if parts.peek().is_some() {
            let Some(info) = m else { return Ok(None) };
            if !info.is_dir() {
                return Err(format!("父路径不是目录：{part}"));
            }
        }
    }
    Ok(Some(p))
}
pub(crate) fn link_file_exists(root: &Path, rel: &str, image: bool) -> Result<bool> {
    let Some(path) = child(root, rel, image)? else {
        return Ok(false);
    };
    match metadata(&path)? {
        None => Ok(false),
        Some(info) if info.is_file() => Ok(true),
        Some(_) => Err("目标不是普通文件".into()),
    }
}
pub fn entry(root: &Path, rel: &str) -> Result<PathBuf> {
    child(root, rel, false)?.ok_or_else(|| format!("父目录不存在：{rel}"))
}
pub fn article(root: &Path, rel: &str) -> Result<PathBuf> {
    if !is_article(rel) || rel.rsplit('/').next().unwrap().len() <= 3 {
        return Err("请选择 Markdown 文章".into());
    }
    entry(root, rel)
}
pub fn asset(root: &Path, rel: &str) -> Result<PathBuf> {
    child(root, rel, true)?.ok_or_else(|| format!("父目录不存在：{rel}"))
}

fn retry<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for ms in [20, 60, 120] {
        match f() {
            Err(e) if matches!(e.raw_os_error(), Some(32 | 33)) => {
                std::thread::sleep(Duration::from_millis(ms))
            }
            other => return other,
        }
    }
    f()
}
pub fn text(path: &Path) -> Result<String> {
    let bytes = retry(|| fs::read(path)).map_err(|e| format!("无法读取文件：{e}"))?;
    let text = String::from_utf8(bytes).map_err(|_| "文件不是有效的 UTF-8，未转换或覆盖")?;
    if text.contains('\0') {
        return Err("文件包含二进制内容，未作为 Markdown 打开".into());
    }
    Ok(text)
}
#[derive(Serialize, Debug)]
pub struct Document {
    pub text: String,
    pub version: String,
}
impl Document {
    pub fn read(path: &Path) -> Result<Self> {
        let text = text(path)?;
        Ok(Self {
            version: digest(text.as_bytes()),
            text,
        })
    }
}
#[derive(Serialize, Debug)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Save {
    Saved { version: String },
    Conflict { disk: Option<Document> },
}

fn stage(path: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let mut f = tempfile::Builder::new()
        .prefix(".mycloud-write-")
        .tempfile_in(path.parent().ok_or("目标无父目录")?)
        .map_err(|e| format!("无法创建临时文件：{e}"))?;
    f.write_all(bytes)
        .and_then(|_| f.as_file().sync_all())
        .map_err(|e| format!("无法完整写入文件：{e}"))?;
    Ok(f)
}
pub fn create(path: &Path, bytes: &[u8]) -> Result<()> {
    stage(path, bytes)?
        .persist_noclobber(path)
        .map_err(|e| format!("无法新建，目标可能已存在：{}", e.error))?;
    Ok(())
}
pub fn save(path: &Path, base: &str, new: &str) -> Result<Save> {
    if new.contains('\0') {
        return Err("正文含空字符，未写入".into());
    }
    let hash = digest(new.as_bytes());
    let Some(info) = metadata(path)? else {
        return Ok(Save::Conflict { disk: None });
    };
    let disk = Document::read(path)?;
    if disk.text == new {
        return Ok(Save::Saved { version: hash });
    }
    if disk.version != base {
        return Ok(Save::Conflict { disk: Some(disk) });
    }
    if info.permissions().readonly() {
        return Err("文件只读，仍保留未保存内容".into());
    }
    let staged = stage(path, new.as_bytes())?;
    #[cfg(unix)]
    fs::set_permissions(staged.path(), info.permissions()).map_err(|e| e.to_string())?;
    // Staging can take time. Re-read immediately before atomic publication.
    if metadata(path)?.is_none() {
        return Ok(Save::Conflict { disk: None });
    }
    let current = Document::read(path)?;
    if current.text != disk.text {
        return Ok(if current.text == new {
            Save::Saved { version: hash }
        } else {
            Save::Conflict {
                disk: Some(current),
            }
        });
    }
    staged
        .persist(path)
        .map_err(|e| format!("文件可能正被占用，未完成保存：{}", e.error))?;
    Ok(Save::Saved { version: hash })
}

fn image_kind(bytes: &[u8]) -> Result<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok(("image/png", "png"))
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Ok(("image/jpeg", "jpg"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Ok(("image/gif", "gif"))
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Ok(("image/webp", "webp"))
    } else if bytes.starts_with(b"BM") {
        Ok(("image/bmp", "bmp"))
    } else {
        Err("无法识别图片，请使用 PNG、JPEG、GIF、WebP 或 BMP".into())
    }
}
pub fn image_bytes(root: &Path, rel: &str) -> Result<Vec<u8>> {
    let path = asset(root, rel)?;
    let bytes = fs::read(path).map_err(|e| format!("无法读取图片：{e}"))?;
    image_kind(&bytes)?;
    Ok(bytes)
}
pub fn data_url(root: &Path, rel: &str) -> Result<String> {
    let bytes = image_bytes(root, rel)?;
    let (mime, _) = image_kind(&bytes)?;
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}
pub fn insert_image(root: &Path, rel: &str, bytes: &[u8]) -> Result<String> {
    if !article(root, rel)?.is_file() {
        return Err("请先保存或重新打开文章".into());
    }
    let (_, ext) = image_kind(bytes)?;
    let dir = assets(rel);
    let folder = asset(root, &dir)?;
    if !folder.exists() {
        fs::create_dir(&folder).map_err(|e| e.to_string())?
    }
    let target = format!("{dir}/{}.{ext}", digest(bytes));
    let path = asset(root, &target)?;
    if path.exists() {
        if fs::read(&path).map_err(|e| e.to_string())? != bytes {
            return Err("同名图片内容不同，未覆盖".into());
        }
    } else {
        create(&path, bytes)?
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_paths_never_escape() {
        let tmp = tempfile::tempdir().unwrap();
        for bad in [
            "../a.md",
            "C:/a.md",
            "C:a.md",
            "/a.md",
            "..\\a.md",
            ".git/a.md",
            "CON.md",
            "a .",
            "a:b.md",
            "a.assets/x.md",
            "file.jpg",
        ] {
            assert!(article(tmp.path(), bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn exact_save_and_conflicts() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("试写.md");
        let a = "\u{feff}甲 \r\n\n **中文** \r\n";
        create(&p, a.as_bytes()).unwrap();
        assert!(create(&p, b"ignored").is_err());
        let base = Document::read(&p).unwrap().version;
        assert!(matches!(save(&p, &base, a), Ok(Save::Saved { .. })));
        let b = a.replace('甲', "乙");
        fs::write(&p, &b).unwrap();
        assert!(matches!(
            save(&p, &base, "丙"),
            Ok(Save::Conflict { disk: Some(_) })
        ));
        assert_eq!(text(&p).unwrap(), b);
        assert!(matches!(save(&p, &base, &b), Ok(Save::Saved { .. })));
        let ver = digest(b.as_bytes());
        assert!(matches!(save(&p, &ver, a), Ok(Save::Saved { .. })));
        assert_eq!(text(&p).unwrap(), a);
        fs::remove_file(&p).unwrap();
        assert!(matches!(
            save(&p, &base, a),
            Ok(Save::Conflict { disk: None })
        ));
        assert!(!p.exists())
    }
    #[test]
    fn independent_assets() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let png = b"\x89PNG\r\n\x1a\n12345";
        for name in ["甲.md", "乙.md"] {
            create(&root.join(name), b"").unwrap();
            let img = insert_image(root, name, png).unwrap();
            assert_eq!(image_bytes(root, &img).unwrap(), png);
            assert!(img.starts_with(&assets(name)));
        }
    }
}
