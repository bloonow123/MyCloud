//! Only explicit file operations may update other saved articles. Free edits never
//! call these routines. A partial multi-file operation reports each failed path.
use crate::{
    files::{self, Result, Save},
    library::{Catalog, Note, TargetStatus, Workspace},
    markdown,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, path::Path};

#[derive(Deserialize, Debug)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Action {
    Create {
        path: String,
        dir: bool,
    },
    Move {
        path: String,
        to: String,
    },
    Copy {
        path: String,
        to: String,
    },
    Recycle {
        path: String,
        assets: bool,
        dir: bool,
        generation: u64,
    },
    Repair {
        from: String,
        point: Option<String>,
        to: String,
        replacement: Option<String>,
        image: bool,
        generation: u64,
    },
}
#[derive(Default, Serialize, Debug)]
pub struct Outcome {
    pub updated: Vec<String>,
    pub warnings: Vec<String>,
}
fn require_absent(path: &Path) -> Result<()> {
    if files::metadata(path)?.is_some() {
        return Err("目标位置已有同名文件或目录，未覆盖".into());
    }
    Ok(())
}
fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir(dst).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(src).map_err(|e| e.to_string())? {
        let item = entry.map_err(|e| e.to_string())?;
        let info = files::metadata(&item.path())?.ok_or("资源已变化")?;
        let to = dst.join(item.file_name());
        if info.is_dir() {
            copy_tree(&item.path(), &to)?
        } else if info.is_file() {
            files::create(&to, &fs::read(item.path()).map_err(|e| e.to_string())?)?
        }
    }
    Ok(())
}

fn rename(src: &Path, to: &Path) -> Result<()> {
    require_absent(to)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        // Unlike fs::rename, MoveFileW does not replace a concurrently created destination.
        let old = wide(src);
        let new = wide(to);
        if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileW(old.as_ptr(), new.as_ptr()) }
            == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    fs::rename(src, to).map_err(|e| e.to_string())
}
fn recycle(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        trash::delete(path).map_err(|e| format!("无法移入系统回收站：{e}"))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("当前平台未启用系统回收站".into())
    }
}

fn mapped(value: &str, from: &str, to: &str) -> Option<String> {
    if value.eq_ignore_ascii_case(from) {
        return Some(to.to_owned());
    }
    let head = value.get(..from.len())?;
    if head.eq_ignore_ascii_case(from) && value[from.len()..].starts_with('/') {
        Some(format!("{to}{}", &value[from.len()..]))
    } else {
        None
    }
}
fn rewrite(root: &Path, path: &str, n: &Note, change: markdown::Rewrite, result: &mut Outcome) {
    for warning in change.warnings {
        result.warnings.push(format!("{path}：{warning}"))
    }
    if change.text == files::body(&n.text) {
        return;
    }
    let new = if n.text.starts_with('\u{feff}') {
        format!("\u{feff}{}", change.text)
    } else {
        change.text
    };
    match files::article(root, path).and_then(|p| files::save(&p, &n.version, &new)) {
        Ok(Save::Saved { .. }) => result.updated.push(path.into()),
        Ok(Save::Conflict { .. }) => result
            .warnings
            .push(format!("{path}：文件已变化，未覆盖，请核对引用")),
        Err(e) => result.warnings.push(format!("{path}：{e}")),
    }
}
fn relocate(
    root: &Path,
    c: &Catalog,
    from: &str,
    to: &str,
    copy: bool,
    out: &mut Outcome,
) -> Result<()> {
    let source = files::entry(root, from)?;
    let dir = files::metadata(&source)?.ok_or("源文件已不存在")?.is_dir();
    if !c.entries.iter().any(|e| e.path == from) {
        return Err("来源不在当前目录树中".into());
    }
    if dir && copy {
        return Err("请选择要复制的文章".into());
    }
    let dest = if dir {
        files::entry(root, to)?
    } else {
        files::article(root, to)?
    };
    require_absent(&dest)?;
    if dir && mapped(to, from, from).is_some() {
        return Err("不能移动到自身或子目录中".into());
    }
    let mut paired = None;
    if !dir {
        let a = files::assets(from);
        let b = files::assets(to);
        let src = files::asset(root, &a)?;
        let dst = files::asset(root, &b)?;
        require_absent(&dst)?;
        if let Some(info) = files::metadata(&src)? {
            if !info.is_dir() {
                return Err("配套资源路径并非目录，请先核对".into());
            }
            paired = Some((src, dst, a, b));
        }
    }
    if copy {
        let note = c.note(from).ok_or("源文章无法读取")?;
        files::create(&dest, note.text.as_bytes())?;
    } else {
        rename(&source, &dest)?
    }
    if let Some((src, dst, ..)) = &paired {
        let result = if copy {
            copy_tree(src, dst)
        } else {
            rename(src, dst)
        };
        if let Err(e) = result {
            if !copy && rename(&dest, &source).is_ok() {
                return Err(format!("移动资源目录失败，已撤回文章移动：{e}"));
            }
            out.warnings.push(format!(
                "{to} 已创建，但配套图片未能全部处理：{e}。请检查原位置和目标位置。"
            ));
            return Ok(());
        }
    }
    let mapping = |target: &str| {
        let actual = c.actual(target);
        mapped(actual, from, to)
            .or_else(|| {
                paired
                    .as_ref()
                    .and_then(|(_, _, a, b)| mapped(target, a, b))
            })
            .unwrap_or_else(|| target.to_owned())
    };
    for (path, n) in &c.notes {
        if copy && path != from {
            continue;
        }
        let new = mapping(path);
        if new == *path && !n.data.links.iter().any(|l| mapping(&l.target) != l.target) {
            continue;
        }
        let change = markdown::relocate(path, &new, files::body(&n.text), mapping);
        rewrite(root, &new, n, change, out);
    }
    Ok(())
}
pub fn perform(ws: &Workspace, action: Action) -> Result<Outcome> {
    let _gate = ws.mutations.write().unwrap();
    let root = &ws.root;
    let mut out = Outcome::default();
    if let Action::Create { path, dir } = action {
        if dir {
            fs::create_dir(files::entry(root, &path)?).map_err(|e| format!("目录未创建：{e}"))?
        } else {
            files::create(&files::article(root, &path)?, b"")?
        }
        ws.change(&path);
        return Ok(out);
    }
    let c = ws.scan(None)?;
    out.warnings
        .extend(c.errors.iter().map(|e| format!("未核对：{e}")));
    match action {
        Action::Create { .. } => unreachable!(),
        Action::Move { path, to } => relocate(root, &c, &path, &to, false, &mut out)?,
        Action::Copy { path, to } => relocate(root, &c, &path, &to, true, &mut out)?,
        Action::Recycle {
            path,
            assets,
            dir,
            generation,
        } => {
            if generation != c.generation {
                return Err("目录内容已变化，请刷新后重新确认回收范围".into());
            }
            let item = c
                .entries
                .iter()
                .find(|e| e.path == path)
                .ok_or("目标已移动或删除")?;
            let target = files::entry(root, &path)?;
            if files::metadata(&target)?.is_none_or(|m| m.is_dir() != item.dir || item.dir != dir) {
                return Err("目标类型发生变化，请刷新".into());
            }
            let pair = if !item.dir && assets {
                let p = files::asset(root, &files::assets(&path))?;
                if files::metadata(&p)?.is_some_and(|m| m.is_dir()) {
                    Some(p)
                } else {
                    None
                }
            } else {
                None
            };
            recycle(&target)?;
            if let Some(pair) = pair
                && let Err(e) = recycle(&pair)
            {
                out.warnings
                    .push(format!("文章已移入回收站，资源目录未移动：{e}"))
            }
        }
        Action::Repair {
            from,
            point,
            to,
            replacement,
            image,
            generation,
        } => {
            if generation != c.generation {
                return Err("索引已发生变化，请重新检查需要修复的引用".into());
            }
            if image {
                files::image_bytes(root, &to)?;
            } else {
                let target = c.note(&to).ok_or("替换目标文章不存在")?;
                if let Some(name) = &replacement
                    && !target.data.points.iter().any(|p| p.name == *name)
                {
                    return Err("替换目标知识点不存在".into());
                }
            }
            match c.target_status(root, &from, point.as_deref(), image) {
                TargetStatus::Available => return Err("原目标已经恢复，不再需要修复".into()),
                TargetStatus::Unverified => {
                    return Err("暂时无法核对原目标，未改写引用，请刷新后重试".into());
                }
                TargetStatus::Missing(_) => {}
            }
            for (path, n) in &c.notes {
                if !n
                    .data
                    .links
                    .iter()
                    .any(|l| l.target == from && l.point == point && l.image == image)
                {
                    continue;
                }
                let result = markdown::repair(
                    path,
                    files::body(&n.text),
                    &from,
                    point.as_deref(),
                    &to,
                    replacement.as_deref(),
                    image,
                );
                rewrite(root, path, n, result, &mut out);
            }
        }
    }
    Ok(out)
}

pub fn paste(ws: &Workspace, source: &str, target: &str, text: &str) -> Result<String> {
    let root = &ws.root;
    files::article(root, source)?;
    files::article(root, target)?;
    if source == target {
        return Ok(text.into());
    }
    let mut assets = HashMap::new();
    for link in markdown::parse(source, text).links {
        if link.image && !assets.contains_key(&link.target) {
            let bytes = files::image_bytes(root, &link.target)?;
            assets.insert(link.target, files::insert_image(root, target, &bytes)?);
        }
    }
    let changed = markdown::relocate(source, target, text, |name| {
        assets.get(name).cloned().unwrap_or_else(|| name.into())
    });
    if !changed.warnings.is_empty() {
        return Err(changed.warnings.join("；"));
    }
    Ok(changed.text)
}
