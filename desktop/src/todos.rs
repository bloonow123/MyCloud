//! The only library-local state not present in articles. No writes on open.
use crate::files::{self, Result, Save};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Serialize, Debug)]
pub struct Todos {
    pub items: Vec<String>,
    pub version: Option<String>,
}
fn location(root: &Path) -> Result<PathBuf> {
    let dir = root.join(".mycloud");
    if !files::metadata(root)?.is_some_and(|m| m.is_dir())
        || files::metadata(&dir)?.is_some_and(|m| !m.is_dir())
    {
        return Err("待办目录不可用".into());
    }
    Ok(dir.join("todos.json"))
}
pub fn read(root: &Path) -> Result<Todos> {
    let path = location(root)?;
    if files::metadata(&path)?.is_none() {
        return Ok(Todos {
            items: vec![],
            version: None,
        });
    }
    let doc = files::Document::read(&path)?;
    let items = serde_json::from_str(files::body(&doc.text))
        .map_err(|e| format!("无法读取待办，已保留原文件：{e}"))?;
    Ok(Todos {
        items,
        version: Some(doc.version),
    })
}
pub fn write(root: &Path, items: Vec<String>, version: Option<String>) -> Result<Todos> {
    let path = location(root)?;
    if items
        .iter()
        .any(|s| s.trim().is_empty() || s.contains(['\r', '\n']))
    {
        return Err("请输入待办名称".into());
    }
    let text = serde_json::to_string_pretty(&items).map_err(|e| e.to_string())? + "\n";
    if let Some(old) = version {
        if !matches!(files::save(&path, &old, &text)?, Save::Saved { .. }) {
            return Err("待办文件已变化，请刷新再试".into());
        }
    } else {
        let dir = path.parent().unwrap();
        if !dir.exists() {
            fs::create_dir(dir).map_err(|e| e.to_string())?
        }
        files::create(&path, text.as_bytes())?;
    }
    read(root)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lazy_and_conflicting_todos() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        assert!(read(r).unwrap().items.is_empty());
        assert_eq!(r.read_dir().unwrap().count(), 0);
        let v = write(r, vec!["待整理".into()], None).unwrap().version;
        assert!(write(r, vec![], None).is_err());
        let p = location(r).unwrap();
        fs::write(&p, b"broken").unwrap();
        assert!(read(r).is_err());
        assert!(write(r, vec![], v).is_err());
        assert_eq!(fs::read(p).unwrap(), b"broken");
    }
}
