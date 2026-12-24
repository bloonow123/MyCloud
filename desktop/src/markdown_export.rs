//! A portable reading copy, not a restore format. Only published pages and
//! their images leave the workspace. Names below never address live files.
use crate::{
    files::{Checked, check_dirs, create, sync_dir, valid_image_name},
    points, references, store,
    workspace::Workspace,
};
use pulldown_cmark::{Event, LinkType, Tag, TagEnd};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

const INDEX: &str = "知识索引.md";
const MAX_OUTPUT: usize = 64 * 1024 * 1024;

fn stem(title: &str) -> String {
    // Leave room for an extension and the disambiguating suffix on Windows.
    let safe: String = title
        .chars()
        .take(70)
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let s = safe.trim_matches(['.', ' ']);
    if s.is_empty() {
        return "未命名".into();
    }
    let device = s.split('.').next().unwrap().trim_end().to_ascii_uppercase();
    if matches!(
        device.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONOUT$" | "CONIN$"
    ) || device
        .strip_prefix("COM")
        .or_else(|| device.strip_prefix("LPT"))
        .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    {
        return format!("_{s}");
    }
    s.to_owned()
}

fn label(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\')
        }
        out.push(c)
    }
    out
}

// Paths are generated here, not copied from Markdown or the knowledge IDs.
fn href(prefix: &str, file: &Path) -> String {
    let mut out = prefix.to_owned();
    for (i, part) in file.iter().enumerate() {
        if i > 0 {
            out.push('/')
        }
        for c in part.to_string_lossy().chars() {
            if c.is_ascii() && !c.is_ascii_alphanumeric() && !"-_.".contains(c) {
                out.push_str(&format!("%{:02X}", c as u8));
            } else {
                out.push(c)
            }
        }
    }
    out
}

struct Knowledge {
    name: String,
    description: String,
    page: Option<String>,
    anchor: Option<String>,
    merged: Option<String>,
}

struct Book<'a> {
    ws: &'a Workspace,
    dest: &'a Path,
    pages: HashMap<String, PathBuf>,
    removed: HashSet<String>,
    points: HashMap<String, Knowledge>,
    images: HashSet<String>,
}

impl Book<'_> {
    fn outline(&mut self) -> Checked<String> {
        let mut children: HashMap<Option<String>, Vec<store::Page>> = HashMap::new();
        for page in self.ws.pages()? {
            children.entry(page.parent.clone()).or_default().push(page);
        }
        let mut out = format!("# 笔记目录\n\n[知识索引]({INDEX})\n\n");
        let mut occupied = HashSet::from([
            "assets".to_owned(),
            "readme.md".to_owned(),
            INDEX.to_lowercase(),
        ]);
        let mut stack: Vec<_> = children
            .remove(&None)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .map(|p| (p, PathBuf::new()))
            .collect();
        while let Some((page, dir)) = stack.pop() {
            // Reserve both the filename and the matching child folder.
            let base = stem(&page.title);
            let mut name = base.clone();
            for i in 2.. {
                let key = dir.join(&name).to_string_lossy().to_lowercase();
                if !occupied.contains(&key) && !occupied.contains(&format!("{key}.md")) {
                    occupied.insert(format!("{key}.md"));
                    occupied.insert(key);
                    break;
                }
                name = format!("{base} ({i})");
            }
            let file = dir.join(format!("{name}.md"));
            let indent = "    ".repeat(dir.components().count());
            out.push_str(&format!(
                "{indent}- [{}]({})\n",
                label(&page.title),
                href("", &file)
            ));
            if let Some(next) = children.remove(&Some(page.id.clone())) {
                let child = dir.join(name);
                check_dirs(&self.dest.join(&child))?;
                fs::create_dir(self.dest.join(&child))?;
                stack.extend(next.into_iter().rev().map(|p| (p, child.clone())));
            }
            self.pages.insert(page.id, file);
        }
        if !children.is_empty() {
            return Err("页面树不完整，导出已停止".into());
        }
        Ok(out)
    }

    fn knowledge(&self, id: &str) -> Option<(&str, &Knowledge)> {
        let (id, p) = self.points.get_key_value(id)?;
        let (id, p) = if let Some(next) = &p.merged {
            self.points.get_key_value(next)?
        } else {
            (id, p)
        };
        Some((id, p))
    }

    fn article(
        &self,
        prefix: &str,
        note: &str,
        anchor: Option<&str>,
        caption: &str,
        expand: bool,
    ) -> Checked<String> {
        let Some(file) = self.pages.get(note) else {
            return Ok(format!("{caption}（页面不可用）"));
        };
        let path = href(prefix, file);
        if anchor.is_none() && !expand {
            return Ok(format!("[{caption}]({path})"));
        }
        let (_, body) = store::document(self.ws, note)?;
        let info = references::binding(&self.ws.db, note, anchor, &body)?;
        if info["state"] != "ok" {
            return Ok(format!("[{caption}]({path})（原文待定位）"));
        }
        let first = info["start"].as_u64().ok_or("定位范围无效")? as usize;
        let end = info["end"].as_u64().ok_or("定位范围无效")? as usize;
        let where_ = if anchor.is_some() {
            format!("（原文第 {}–{} 行）", first + 1, end)
        } else {
            String::new()
        };
        let mut link = format!("[{caption}]({path}){where_}");
        if expand {
            let text = references::lf(&body);
            let mut breaks = text.match_indices('\n');
            let low = if first == 0 {
                0
            } else {
                breaks.nth(first - 1).ok_or("范围超出正文")?.0 + 1
            };
            let high = breaks.nth(end - first - 1).map_or(text.len(), |(i, _)| i);
            let rendered = self.render(&text, prefix, Some(low..high))?;
            link.push_str("\n\n");
            for line in rendered.lines() {
                link.push_str("> ");
                link.push_str(line);
                link.push('\n');
            }
        }
        Ok(link)
    }

    fn render(
        &self,
        text: &str,
        prefix: &str,
        excerpt: Option<std::ops::Range<usize>>,
    ) -> Checked<String> {
        // Parse in the original context: a reference-style image may be
        // defined outside the selected lines. Never expand a second level.
        let expand = excerpt.is_none();
        let span = excerpt.unwrap_or(0..text.len());
        let mut out = String::new();
        let mut pos = span.start;
        let mut open = Vec::new();
        let mut previous = pos;
        for (event, range) in references::markdown(text) {
            if range.start < span.start || range.end > span.end {
                continue;
            }
            let child_end = previous;
            previous = range.end;
            // Finish children before their parent. In [![alt](...)](...)
            // the outer caption must include the already relocated image.
            let (tag, start) = match event {
                Event::Start(tag @ (Tag::Image { .. } | Tag::Link { .. })) => {
                    out.push_str(&text[pos..range.start]);
                    pos = range.start;
                    previous = pos;
                    open.push((tag, out.len()));
                    continue;
                }
                Event::End(TagEnd::Image | TagEnd::Link) => open.pop().ok_or("导出链接结构无效")?,
                _ => continue,
            };
            // The first ']' after the last child closes the label; earlier
            // ones can be escaped, inside backticks, or part of a nested tag.
            let close = || -> Checked<usize> {
                let tail = text.get(child_end..range.end).ok_or("导出标签范围无效")?;
                Ok(child_end + tail.find(']').ok_or("导出标签缺少右括号")?)
            };
            match tag {
                Tag::Image {
                    dest_url, title, ..
                } => {
                    let Some(name) = dest_url.strip_prefix("assets/") else {
                        continue;
                    };
                    if !self.images.contains(name) {
                        return Err("无法核对导出图片".into());
                    }
                    out.push_str(&text[pos..close()?]);
                    out.push_str(&format!("]({prefix}assets/{name}"));
                    if !title.is_empty() {
                        out.push_str(&format!(" \"{}\"", label(&title)));
                    }
                    out.push(')');
                }
                Tag::Link {
                    dest_url,
                    title,
                    link_type: LinkType::Inline,
                    ..
                } => {
                    let embed = expand && references::embedded(text, &range, &title);
                    let target = points::parse_target(&dest_url);
                    let page = references::target(&dest_url);
                    if target.is_none() && page.is_none() {
                        continue;
                    }
                    // A handwritten relative link such as intro.md is not
                    // necessarily a MyCloud page. Keep unknown paths intact.
                    if let Some((id, None)) = page
                        && !self.pages.contains_key(id)
                        && !references::page_id(id)
                        && !self.removed.contains(id)
                        && title.as_ref() != "mc:embed"
                    {
                        continue;
                    }
                    out.push_str(&text[pos..close()?]);
                    let caption = out[start..].strip_prefix('[').ok_or("导出链接标签无效")?;
                    let replacement = if let Some((note, anchor)) = page {
                        self.article(prefix, note, anchor, caption, embed)?
                    } else if let Some((id, k)) = target.and_then(|(_, to)| self.knowledge(to)) {
                        let mut name = label(&k.name);
                        if caption.contains("![") {
                            name = format!("{caption} {name}");
                        }
                        if let Some(note) = &k.page {
                            self.article(prefix, note, k.anchor.as_deref(), &name, embed)?
                        } else {
                            format!("[{name}]({prefix}{INDEX}#k-{id})")
                        }
                    } else {
                        format!("{caption}（知识已失效）")
                    };
                    out.truncate(start);
                    out.push_str(&replacement);
                }
                _ => continue,
            }
            pos = range.end;
            if out.len() > MAX_OUTPUT {
                return Err("单页展开后超过 64 MiB，请减少嵌入后导出".into());
            }
        }
        if out.len() + (span.end - pos) > MAX_OUTPUT {
            return Err("单页展开后超过 64 MiB，请减少嵌入后导出".into());
        }
        out.push_str(&text[pos..span.end]);
        Ok(out)
    }
}

pub(crate) fn write(ws: &Workspace, dest: &Path) -> Checked<usize> {
    ws.check()?;
    check_dirs(dest)?;
    let mut book = Book {
        ws,
        dest,
        pages: HashMap::new(),
        removed: ws
            .db
            .prepare("SELECT id FROM notes WHERE deleted_at IS NOT NULL")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?,
        points: HashMap::new(),
        images: HashSet::new(),
    };
    let overview = book.outline()?;
    let assets = dest.join("assets");
    fs::create_dir(&assets)?;
    let mut stmt = ws.db.prepare(
        "SELECT id,name,description,note,anchor,merged_into FROM points ORDER BY name,id",
    )?;
    let mut index = String::from("# 知识索引\n\n[笔记目录](README.md)\n");
    let mut entries = Vec::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            Knowledge {
                name: r.get(1)?,
                description: r.get(2)?,
                page: r.get(3)?,
                anchor: r.get(4)?,
                merged: r.get(5)?,
            },
        ))
    })? {
        let (id, point) = row?;
        if !store::request_valid(&id) {
            return Err("知识 ID 无效".into());
        }
        if point.merged.is_none() {
            entries.push(id.clone())
        }
        book.points.insert(id, point);
    }
    for id in entries {
        let point = &book.points[&id];
        index.push_str(&format!(
            "\n<a id=\"k-{id}\"></a>\n\n## {}\n\n",
            label(&point.name)
        ));
        if !point.description.is_empty() {
            index.push_str(&format!("{}\n\n", label(&point.description)))
        }
        if let Some(page) = &point.page {
            index.push_str(&book.article("", page, point.anchor.as_deref(), "查看原文", false)?);
        } else {
            index.push_str("尚无原文。")
        }
        index.push('\n');
    }
    for id in book.pages.keys() {
        let (_, text) = store::document(ws, id)?;
        book.images.extend(crate::files::images(&text)?);
    }
    for name in &book.images {
        if !valid_image_name(name) || !store::registered(ws, name)? {
            return Err("未登记的图片不能导出".into());
        }
        let bytes = store::read_image(&ws.root.join("assets").join(name), name)?;
        create(&assets.join(name), &bytes)?;
    }
    for (id, file) in &book.pages {
        let (_, text) = store::document(ws, id)?;
        let prefix = "../".repeat(file.components().count() - 1);
        let output = book.render(&text, &prefix, None)?;
        let path = dest.join(file);
        check_dirs(path.parent().ok_or("无效导出路径")?)?;
        create(&path, output.as_bytes())?;
    }
    create(&dest.join(INDEX), index.as_bytes())?;
    create(&dest.join("README.md"), overview.as_bytes())?;
    sync_dir(&assets)?;
    sync_dir(dest)?;
    ws.check()?;
    Ok(book.pages.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn relocated_images_keep_their_label_title_and_enclosing_link() -> Checked<()> {
        let home = tempdir()?;
        let ws = Workspace::create(home.path())?;
        let name = format!("{}.gif", "a".repeat(64));
        let book = Book {
            ws: &ws,
            dest: home.path(),
            pages: HashMap::from([("scratch".into(), PathBuf::from("随手记.md"))]),
            removed: HashSet::from(["missing".into()]),
            points: HashMap::new(),
            images: HashSet::from([name.clone()]),
        };
        let text = format!(
            "[![空 格 \\[图\\]](assets/{name} \"图 1\")](scratch.md)\n\n\
             ![**另一幅**][x]\n\n[x]: assets/{name} \"图 2\"\n\n\
             [外部](intro.md \"原链接\") [失效](missing.md) [已删](n0123456789abcdef0123456789abcdef.md)\n\n\
             ~~~\n![代码](assets/bogus)\n~~~"
        );
        let output = book.render(&text, "../", None)?;
        assert!(output.starts_with(&format!(
            "[![空 格 \\[图\\]](../assets/{name} \"图 1\")](../随手记.md)"
        )));
        assert!(output.contains("~~~\n![代码](assets/bogus)\n~~~"));
        assert!(
            output.contains("[外部](intro.md \"原链接\") 失效（页面不可用） 已删（页面不可用）")
        );
        let start = text.find("![**").unwrap();
        let end = text[start..].find('\n').unwrap() + start;
        assert_eq!(
            book.render(&text, "../", Some(start..end))?,
            format!("![**另一幅**](../assets/{name} \"图 2\")")
        );
        Ok(())
    }
}
