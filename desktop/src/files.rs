//! Managed files only. Validate directory ancestors before opening the workspace
//! or publishing a batch; derive every leaf name from a validated ID or digest.
use pulldown_cmark::{Event, Options, Parser, Tag};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    error::Error,
    fs::File,
    io::{self, Read, Write},
    path::{Component, Path},
};

pub(crate) type Checked<T> = Result<T, Box<dyn Error>>;
pub(crate) const TEXT_LIMIT: u64 = 16 * 1024 * 1024;
pub(crate) const IMAGE_LIMIT: u64 = 8 * 1024 * 1024;

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() <= 64
        && bytes.first().is_some_and(u8::is_ascii_lowercase)
        && id
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
        && !matches!(id, "con" | "prn" | "aux" | "nul")
        && !matches!(
            bytes,
            [b'c', b'o', b'm', b'0'..=b'9'] | [b'l', b'p', b't', b'0'..=b'9']
        )
}

pub(crate) fn checked(path: &Path, directory: bool) -> Checked<bool> {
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

pub(crate) fn check_dirs(root: &Path) -> Checked<()> {
    if !root.is_absolute() {
        return Err("请选择本机独立目录".into());
    }
    for component in root.components() {
        match component {
            Component::ParentDir | Component::CurDir => return Err("工作区路径不能跳转".into()),
            #[cfg(windows)]
            Component::Prefix(p) => {
                use std::path::Prefix;
                if !matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
                    return Err("请选择本机磁盘上的目录".into());
                }
            }
            #[cfg(windows)]
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                if name.ends_with(['.', ' ']) || name.contains(':') {
                    return Err("工作区目录名无效".into());
                }
            }
            _ => {}
        }
    }
    // Resolving first would follow an ancestor link before we could reject it.
    for parent in root.ancestors().collect::<Vec<_>>().into_iter().rev() {
        checked(parent, true)?;
    }
    Ok(())
}

pub(crate) fn sync_dir(_dir: &Path) -> Checked<()> {
    #[cfg(unix)]
    File::open(_dir)?.sync_all()?;
    Ok(())
}

pub(crate) fn create(path: &Path, bytes: &[u8]) -> Checked<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

// Never overwrite an existing name, and do not discard a durable stage if
// the rename fails: it may already be named in a committed image record.
pub(crate) fn publish_new(stage: &Path, target: &Path) -> Checked<()> {
    let mut file = tempfile::TempPath::try_from_path(stage)?;
    file.disable_cleanup(true);
    file.persist_noclobber(target).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn read_file(path: &Path, limit: u64) -> Checked<Vec<u8>> {
    if !checked(path, false)? {
        return Err("工作区缺少文件，请保留现场".into());
    }
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    if size > limit {
        return Err("文件超出大小限制".into());
    }
    let mut data = Vec::with_capacity(size as usize);
    file.take(limit.saturating_add(1)).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err("文件超出大小限制".into());
    }
    Ok(data)
}

pub(crate) fn valid_image_name(name: &str) -> bool {
    let Some((hash, ext)) = name.split_once('.') else {
        return false;
    };
    hash.len() == 64
        && hash.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9'))
        && matches!(ext, "png" | "jpg" | "gif" | "webp")
}

pub(crate) fn images(text: &str) -> Checked<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    if !text.contains("![") {
        return Ok(names);
    }
    let options = Options::ENABLE_MATH | Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    for event in Parser::new_ext(text, options) {
        let Event::Start(Tag::Image { dest_url, .. }) = event else {
            continue;
        };
        // Other links stay in the Markdown; they never become filesystem reads.
        if let Some(name) = dest_url.strip_prefix("assets/") {
            if !valid_image_name(name) {
                return Err("受管图片必须使用有效的摘要文件名".into());
            }
            names.insert(name.to_owned());
        }
    }
    Ok(names)
}

pub(crate) fn check_image(name: &str, data: &[u8]) -> Checked<()> {
    if data.len() as u64 > IMAGE_LIMIT || !valid_image_name(name) {
        return Err("图片大小或文件名无效".into());
    }
    let valid = match &name[65..] {
        "png" => data.starts_with(b"\x89PNG\r\n\x1a\n"),
        "jpg" => data.starts_with(b"\xff\xd8\xff"),
        "gif" => data.starts_with(b"GIF89a") || data.starts_with(b"GIF87a"),
        "webp" => data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP"),
        _ => false,
    };
    if !valid || name[..64] != digest(data) {
        return Err("图片类型或内容摘要不符".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn identifiers_are_safe_leaf_components_on_all_hosts() {
        for id in [
            "", "ABC", "2id", "_x", "../x", "/x", r"..\x", "x:stream", "con", "nul", "aux", "prn",
            "com1", "lpt9",
        ] {
            assert!(!valid_id(id), "{id:?}");
        }
        assert!(valid_id("com1-safe_note"));
        assert!(valid_id(&"a".repeat(64)));
        assert!(!valid_id(&"a".repeat(65)));
        assert!(check_dirs(Path::new("relative")).is_err());
        let dir = tempdir().unwrap();
        assert!(check_dirs(&dir.path().join("nested/../sibling")).is_err());
    }

    #[test]
    fn managed_reads_preserve_bytes_bound_size_and_reject_file_aliases() {
        let dir = tempdir().unwrap();
        let note = dir.path().join("note.md");
        let raw = "原文\r\n".as_bytes();
        create(&note, raw).unwrap();
        assert!(create(&note, b"replacement").is_err());
        assert!(read_file(&note, raw.len() as u64 - 1).is_err());
        assert_eq!(read_file(&note, raw.len() as u64).unwrap(), raw);
        assert!(check_dirs(&note.join("assets")).is_err());
        std::fs::hard_link(&note, dir.path().join("alias.md")).unwrap();
        assert!(read_file(&note, TEXT_LIMIT).is_err());
    }

    #[test]
    fn only_markdown_images_reference_managed_files() {
        let name = format!("{}.png", digest(b"sample"));
        let second = format!("{}.jpg", digest(b"second"));
        let text = format!(
            "![空 格 \\[图\\]](assets/{name} \"图 1\")\n\n![](assets/{second})\n\n![远程](https://example.org/a.png)"
        );
        assert_eq!(images(&text).unwrap(), BTreeSet::from([name, second]));
        let example = "![仅示例](assets/not-a-real-file.png)";
        let literal = format!(
            "\\{example}\n\n<!-- {example} -->\n\n~~~md\n{example}\n~~~\n\n    {example}\n\n`{example}`\n\n${example}$\n\n[普通链接](assets/sample.png)"
        );
        assert!(images(&literal).unwrap().is_empty());
        for path in ["../x", r"..\a.png", "/x", "a.svg", "x.png?cache"] {
            assert!(images(&format!("![](assets/{path})")).is_err());
        }
    }

    #[test]
    fn image_hash_extension_and_file_signature_must_all_agree() {
        let gif = b"GIF89aexample";
        let hash = digest(gif);
        let name = format!("{hash}.gif");
        check_image(&name, gif).unwrap();
        assert!(check_image(&name, b"GIF89achanged").is_err());
        assert!(check_image(&format!("{hash}.webp"), gif).is_err());
        assert!(check_image(&format!("{hash}.gif:extra.gif"), gif).is_err());
        assert!(check_image(&format!("{hash}0.gif"), gif).is_err());
        assert!(check_image(&name, &vec![0; IMAGE_LIMIT as usize + 1]).is_err());
    }
}
