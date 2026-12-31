use crate::{
    files::{self, Result},
    library::{Catalog, Note, TargetStatus},
    markdown,
};
use rayon::prelude::*;
use serde::Serialize;
use std::path::Path;

const PAGE: usize = 100;
#[derive(Serialize)]
pub struct Group {
    pub path: String,
    pub version: String,
    pub count: usize,
}
#[derive(Serialize)]
pub struct Results {
    pub total: usize,
    pub files: usize,
    pub groups: Vec<Group>,
}

pub fn search(c: &Catalog, q: &str, scope: &str, offset: usize) -> Result<Results> {
    c.complete()?;
    if q.is_empty() {
        return Err("请输入搜索内容".into());
    }
    let dir = format!("{scope}/");
    let groups: Vec<_> = c
        .entries
        .par_iter()
        .filter(|e| !e.dir && (scope.is_empty() || e.path.starts_with(&dir)))
        .filter_map(|e| {
            let n = c.notes.get(&e.path)?;
            let count = files::body(&n.text).matches(q).count();
            (count > 0).then(|| Group {
                path: e.path.clone(),
                version: n.version.clone(),
                count,
            })
        })
        .collect();
    Ok(Results {
        total: groups.iter().map(|g| g.count).sum(),
        files: groups.len(),
        groups: groups.into_iter().skip(offset).take(PAGE).collect(),
    })
}
#[derive(Serialize)]
pub struct Hit {
    line: usize,
    column: usize,
    before: String,
    after: String,
}
pub fn hits(c: &Catalog, path: &str, version: &str, q: &str, offset: usize) -> Result<Vec<Hit>> {
    let note = c.note(path).ok_or("目标已移动或被删除")?;
    if note.version != version || q.is_empty() {
        return Err("内容已变化，请刷新搜索结果".into());
    }
    let text = markdown::normalize_cr(files::body(&note.text));
    let mut hits = Vec::new();
    let mut number = 0;
    // Keep byte cursors for slicing, but give CodeMirror one-based UTF-16 columns.
    for (row, line) in text.lines().enumerate() {
        let mut last = 0;
        let mut column = 1;
        for (at, _) in line.match_indices(q) {
            column += line[last..at].encode_utf16().count();
            last = at;
            number += 1;
            if number <= offset {
                continue;
            }
            let before = &line[..at];
            let start = before.char_indices().rev().nth(35).map_or(0, |t| t.0);
            hits.push(Hit {
                line: row + 1,
                column,
                before: before[start..].to_string(),
                after: line[at + q.len()..].chars().take(55).collect(),
            });
            if hits.len() == PAGE {
                return Ok(hits);
            }
        }
    }
    Ok(hits)
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    version: String,
    path: String,
    name: String,
    line: usize,
    end_line: usize,
    references: Vec<Edge>,
}
#[derive(Serialize, Clone)]
pub struct Edge {
    path: String,
    name: String,
    line: usize,
}

pub fn points(c: &Catalog) -> Result<Vec<Point>> {
    c.complete()?;
    let mut points = Vec::new();
    let mut index = std::collections::HashMap::new();
    for entry in &c.entries {
        let Some(doc) = c.notes.get(&entry.path) else {
            continue;
        };
        for point in &doc.data.points {
            index.insert((entry.path.as_str(), point.name.as_str()), points.len());
            points.push(Point {
                version: doc.version.clone(),
                path: entry.path.clone(),
                name: point.name.clone(),
                line: point.line,
                end_line: point.end_line,
                references: vec![],
            })
        }
    }
    for (path, note) in &c.notes {
        for link in &note.data.links {
            if link.image {
                continue;
            }
            let (Some(origin), Some(name)) = (&link.origin, &link.point) else {
                continue;
            };
            let target = c.actual(&link.target);
            if let Some(&from) = index.get(&(path.as_str(), origin.as_str()))
                && index.contains_key(&(target, name.as_str()))
            {
                points[from].references.push(Edge {
                    path: target.into(),
                    name: name.clone(),
                    line: link.line,
                });
            }
        }
    }
    Ok(points)
}
#[derive(Serialize)]
#[serde(untagged)]
pub enum Destination {
    Folder { folder: String },
    Article(Location),
}

pub fn follow(c: &Catalog, source: &str, url: &str) -> Result<Destination> {
    let (path, fragment) = markdown::resolve_navigation(source, url).ok_or("不是库内链接")?;
    let actual = c.actual(&path);
    // Only directories already discovered by the library are navigable.
    // Never send a local link to the OS or guess an index article.
    if actual.is_empty()
        || (!c.notes.contains_key(actual) && c.entries.iter().any(|e| e.dir && e.path == actual))
    {
        if fragment.is_some_and(|s| !s.is_empty()) {
            return Err("目录链接不支持章节或知识点定位".into());
        }
        return Ok(Destination::Folder {
            folder: actual.into(),
        });
    }
    if url.split(['?', '#']).next().unwrap().ends_with(['/', '\\']) {
        return Err("未在知识库中找到该目录".into());
    }
    if !files::is_article(actual) {
        return Err("未找到对应目录，或暂不支持打开此类型的文件".into());
    }
    locate(c, actual, fragment.as_deref()).map(Destination::Article)
}

#[derive(Serialize)]
pub struct Location {
    path: String,
    line: usize,
    version: String,
    excerpt: String,
}
fn heading_line(doc: &Note, fragment: &str) -> Option<usize> {
    doc.data
        .headings
        .iter()
        .find(|h| h.title == fragment || h.title.replace(' ', "-").eq_ignore_ascii_case(fragment))
        .map(|h| h.line)
}
pub fn locate(c: &Catalog, path: &str, fragment: Option<&str>) -> Result<Location> {
    let doc = c.note(path).ok_or_else(|| {
        if c.generation == 0 {
            "正在索引，请稍后再试"
        } else if c.names.contains_key(&path.to_lowercase()) {
            "目标文章暂时无法读取，请检查文件后刷新"
        } else {
            "目标文章不存在"
        }
    })?;
    let (line, start, end) = match fragment.filter(|s| !s.is_empty()) {
        Some(f) if f.starts_with("mycloud:") => {
            let p = doc
                .data
                .points
                .iter()
                .find(|p| p.name == f[8..])
                .ok_or("目标知识点不存在或有歧义")?;
            (p.line, p.line + 1, p.end_line.saturating_sub(1))
        }
        Some(f) => {
            let line = heading_line(doc, f).ok_or("未找到对应的章节")?;
            (line, line, usize::MAX)
        }
        None => (1, 1, usize::MAX),
    };
    let excerpt = markdown::normalize_cr(files::body(&doc.text))
        .lines()
        .skip(start - 1)
        .take(end.saturating_sub(start - 1))
        .take(60)
        .filter(|l| !l.starts_with("<a name=\"mycloud:") && l.trim() != "<!-- /mycloud -->")
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .take(2400)
        .collect();
    Ok(Location {
        path: c.actual(path).to_string(),
        line,
        version: doc.version.clone(),
        excerpt,
    })
}
#[derive(Serialize)]
pub struct Occurrence {
    path: String,
    line: usize,
    version: String,
    target: String,
    point: Option<String>,
    image: bool,
    alias: String,
    origin: Option<String>,
    message: String,
    repairable: bool,
}
fn occurrence(path: &str, n: &Note, link: &markdown::Link, status: TargetStatus) -> Occurrence {
    Occurrence {
        path: path.into(),
        line: link.line,
        version: n.version.clone(),
        target: link.target.clone(),
        point: link.point.clone(),
        image: link.image,
        alias: link.alias.clone(),
        origin: link.origin.clone(),
        repairable: matches!(status, TargetStatus::Missing(_)),
        message: match status {
            TargetStatus::Available => "",
            TargetStatus::Missing(reason) => reason,
            TargetStatus::Unverified => "暂时无法核对目标，请刷新后重试",
        }
        .into(),
    }
}
pub fn backlinks(c: &Catalog, path: &str) -> Result<Vec<Occurrence>> {
    c.complete()?;
    let mut list = Vec::new();
    for (source, i) in c.incoming.get(&path.to_lowercase()).into_iter().flatten() {
        let doc = &c.notes[source];
        let link = &doc.data.links[*i];
        if !link.image {
            list.push(occurrence(source, doc, link, TargetStatus::Available))
        }
    }
    list.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    Ok(list)
}
pub fn problems(c: &Catalog, root: &Path) -> Result<Vec<Occurrence>> {
    c.complete()?;
    let mut list = Vec::new();
    for entry in &c.entries {
        let Some(note) = c.notes.get(&entry.path) else {
            continue;
        };
        for issue in &note.data.issues {
            list.push(Occurrence {
                path: entry.path.clone(),
                line: issue.line,
                version: note.version.clone(),
                target: String::new(),
                point: None,
                image: false,
                alias: String::new(),
                origin: None,
                message: issue.message.clone(),
                repairable: false,
            })
        }
        for link in &note.data.links {
            if !link.image && !files::is_article(&link.target) {
                continue;
            }
            let status = c.target_status(root, &link.target, link.point.as_deref(), link.image);
            if !matches!(status, TargetStatus::Available) {
                list.push(occurrence(&entry.path, note, link, status));
            } else if !link.image
                && link.point.is_none()
                && let Some(fragment) = link.fragment.as_deref().filter(|f| !f.is_empty())
                && let Some(target) = c.note(&link.target)
                && heading_line(target, fragment).is_none()
            {
                // The article exists. File-level repair would also retarget valid links.
                list.push(Occurrence {
                    message: format!("未找到章节「{fragment}」"),
                    ..occurrence(&entry.path, note, link, status)
                });
            }
        }
    }
    Ok(list)
}
