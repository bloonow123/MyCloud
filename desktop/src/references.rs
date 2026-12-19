//! Markdown is authoritative. Backlinks are a derived projection; implicit
//! anchors are not. The latter change only with a checked binding or save.
#[path = "anchors.rs"]
mod anchors;
use crate::files::{Checked, digest, valid_id, valid_image_name};
use crate::{points, store, workspace::Workspace};
use anchors::valid_anchor;
pub(crate) use anchors::{
    Edit, apply, bind, binding, choices, extraction, lf, restore, search_sections, verify_ranges,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[cfg(test)]
#[path = "references_tests.rs"]
mod tests;

pub(crate) const SCHEMA: &str = "
    CREATE TABLE anchors(
        id TEXT PRIMARY KEY NOT NULL, note TEXT NOT NULL REFERENCES notes(id),
        kind TEXT NOT NULL CHECK(kind IN ('range','section','element')),
        start INTEGER NOT NULL CHECK(start>=0), end INTEGER NOT NULL CHECK(end>start),
        revision INTEGER NOT NULL CHECK(revision>0),
        state TEXT NOT NULL CHECK(state IN ('ok','unresolved','missing'))
    );
    CREATE INDEX note_anchors ON anchors(note,state);
    CREATE TABLE note_links(
        source TEXT NOT NULL REFERENCES notes(id), target TEXT NOT NULL,
        line INTEGER NOT NULL, anchor TEXT, embed INTEGER NOT NULL
    );
    CREATE INDEX outbound ON note_links(source);
    CREATE INDEX inbound ON note_links(target);
    CREATE TABLE link_index(
        source TEXT PRIMARY KEY NOT NULL REFERENCES notes(id),
        digest TEXT NOT NULL, total INTEGER NOT NULL
    );";

pub(crate) fn active(db: &Connection, id: &str) -> Checked<i64> {
    db.query_row(
        "SELECT revision FROM notes WHERE id=? AND deleted_at IS NULL",
        [id],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| "找不到这篇笔记，或页面已移入回收站".into())
}

fn target(url: &str) -> Option<(&str, Option<&str>)> {
    let (page, anchor) = match url.split_once("#mc-") {
        Some((page, key)) if valid_anchor(key) => (page, Some(key)),
        Some(_) => return None,
        None => (url, None),
    };
    let id = page.strip_suffix(".md")?;
    valid_id(id).then_some((id, anchor))
}

#[derive(Eq, Ord, PartialOrd, PartialEq)]
struct Link {
    note: String,
    anchor: Option<String>,
    embed: bool,
    line: usize,
}

fn markdown(text: &str) -> impl Iterator<Item = (Event<'_>, std::ops::Range<usize>)> {
    let options = Options::ENABLE_MATH | Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    Parser::new_ext(text, options).into_offset_iter()
}

fn occurrences(text: &str) -> Vec<Link> {
    if !text.contains(".md") {
        return vec![];
    }
    let mut result = vec![];
    let mut line = 0;
    let mut previous = 0;
    for (event, range) in markdown(text) {
        let Event::Start(Tag::Link {
            link_type: LinkType::Inline,
            dest_url,
            title,
            ..
        }) = event
        else {
            continue;
        };
        let Some((id, anchor)) = target(&dest_url) else {
            continue;
        };
        let raw = &text[range.clone()];
        if raw.contains('\n') {
            continue;
        }
        line += text[previous..range.start].matches('\n').count();
        previous = range.start;
        let embed = title.as_ref() == "mc:embed"
            && raw.ends_with(" \"mc:embed\")")
            && matches!(
                text[..range.start].rsplit('\n').next(),
                Some("" | " " | "  " | "   ")
            )
            && text[range.end..]
                .split('\n')
                .next()
                .is_some_and(|s| s.trim().is_empty());
        result.push(Link {
            note: id.to_owned(),
            anchor: anchor.map(str::to_owned),
            embed,
            line,
        })
    }
    result
}

pub(crate) fn links(text: &str) -> Vec<Value> {
    occurrences(&lf(text))
        .into_iter()
        .map(|l| {
            json!({
                "note":l.note,"anchor":l.anchor,"line":l.line,"embed":l.embed
            })
        })
        .collect()
}

pub(crate) fn reindex(db: &Connection, id: &str, text: &str) -> Checked<()> {
    db.execute("DELETE FROM note_links WHERE source=?", [id])?;
    let links = occurrences(&lf(text));
    let mut insert =
        db.prepare("INSERT INTO note_links(source,target,line,anchor,embed) VALUES(?,?,?,?,?)")?;
    for link in &links {
        insert.execute(params![id, link.note, link.line, link.anchor, link.embed])?;
    }
    db.execute(
        "INSERT OR REPLACE INTO link_index(source,digest,total) VALUES(?,?,?)",
        params![id, digest(text.as_bytes()), links.len()],
    )?;
    Ok(())
}

pub(crate) fn rebuild(db: &Connection, root: &Path) -> Checked<()> {
    let mut notes = db.prepare("SELECT id FROM notes")?;
    for row in notes.query_map([], |r| r.get::<_, String>(0))? {
        let id = row?;
        let (_, text) = store::document_at(db, root, &id)?;
        reindex(db, &id, &text)?;
    }
    Ok(())
}

pub(crate) fn stale(db: &Connection) -> Checked<bool> {
    // An empty, newly created file has no links and needs no index row.
    // Reject stale or partial projections rather than reporting zero impact.
    Ok(db
        .prepare(
            "SELECT 1 FROM notes n LEFT JOIN link_index x ON x.source=n.id
        WHERE n.digest<>coalesce(x.digest,?) OR
        coalesce(x.total,0)<>(SELECT count(*) FROM note_links l WHERE l.source=n.id)",
        )?
        .exists([digest(b"")])?)
}

// On open the caller already has the verified source. Checking row contents
// here catches substitutions that the cheaper digest/count guard cannot see.
pub(crate) fn projection_matches(db: &Connection, id: &str, text: &str) -> Checked<bool> {
    let mut stmt = db.prepare_cached(
        "SELECT target,line,anchor,embed FROM note_links WHERE source=? ORDER BY rowid",
    )?;
    let mut rows = stmt.query([id])?;
    for link in occurrences(&lf(text)) {
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        if row.get::<_, String>(0)? != link.note
            || row.get::<_, i64>(1)? != link.line as i64
            || row.get::<_, Option<String>>(2)? != link.anchor
            || row.get::<_, i64>(3)? != i64::from(link.embed)
        {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}

pub(crate) fn incoming_any(db: &Connection, id: &str) -> Checked<Vec<Value>> {
    if stale(db)? {
        return Err("反链索引不完整，请先重建索引".into());
    }
    let mut stmt = db.prepare(
        "SELECT n.id,n.title,n.revision,l.line,l.anchor,l.embed
      FROM note_links l JOIN notes n ON n.id=l.source WHERE l.target=? AND n.deleted_at IS NULL
      ORDER BY n.id,l.line,l.rowid",
    )?;
    Ok(stmt.query_map([id],|r|Ok(json!({
        "id":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,"revision":r.get::<_,i64>(2)?,
        "line":r.get::<_,usize>(3)?,"anchor":r.get::<_,Option<String>>(4)?,"embed":r.get::<_,bool>(5)?
    })))?.collect::<rusqlite::Result<_>>()?)
}

fn incoming(db: &Connection, id: &str) -> Checked<Vec<Value>> {
    active(db, id)?;
    incoming_any(db, id)
}

pub(crate) fn backlinks(db: &Connection, id: &str) -> Checked<Vec<Value>> {
    let mut items = incoming(db, id)?;
    items.extend(points::backlinks(db, id)?);
    Ok(items)
}

fn check_new_links(db: &Connection, old: &str, new: &str, damaged: &BTreeSet<&str>) -> Checked<()> {
    if !new.contains(".md") || old == new {
        return Ok(());
    }
    // Moving an existing broken link is allowed, adding another copy isn't.
    let mut counts = BTreeMap::<_, i64>::new();
    for (text, step) in [(old, -1), (new, 1)] {
        for mut link in occurrences(&lf(text)) {
            link.line = 0;
            *counts.entry(link).or_default() += step;
        }
    }
    let mut deleted = db.prepare("SELECT 1 FROM notes WHERE id=? AND deleted_at IS NOT NULL")?;
    let has_purged = db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? >= 6;
    let mut purged = if has_purged {
        Some(db.prepare("SELECT 1 FROM purged_notes WHERE id=?")?)
    } else {
        None
    };
    let mut valid = db.prepare(
        "SELECT 1 FROM anchors a JOIN notes n ON n.id=a.note
         WHERE a.note=? AND a.id=? AND a.state='ok' AND a.revision=n.revision",
    )?;
    for (link, count) in counts {
        if count <= 0 {
            continue;
        }
        if deleted.exists([&link.note])? {
            return Err("新增引用指向回收站，请先恢复来源或移除该入口".into());
        }
        if let Some(stmt) = purged.as_mut()
            && stmt.exists([&link.note])?
        {
            return Err("新增引用指向已彻底删除的页面，请移除该入口".into());
        }
        if let Some(key) = link.anchor
            && (damaged.contains(key.as_str()) || !valid.exists([&link.note, &key])?)
        {
            return Err("新增局部引用已失效，请先重新定位来源或移除该入口".into());
        }
    }
    Ok(())
}

pub(crate) fn save_plan(
    db: &Connection,
    id: &str,
    old: &str,
    new: &str,
    edits: Option<&[Edit]>,
    confirmation: Option<&str>,
) -> Checked<Value> {
    let changes = anchors::plan(db, id, old, new, edits)?;
    let damaged: BTreeSet<_> = changes
        .iter()
        .filter(|item| item[1] != "ok")
        .filter_map(|item| item[0].as_str())
        .collect();
    check_new_links(db, old, new, &damaged)?;
    let cleared = !old.trim().is_empty() && new.trim().is_empty();
    if cleared || !damaged.is_empty() {
        let items: Vec<_> = backlinks(db, id)?
            .into_iter()
            .filter(|item| {
                if item["home"] == true {
                    return false;
                }
                match item["anchor"].as_str() {
                    Some(key) => damaged.contains(key),
                    None => cleared && item["point"] == true,
                }
            })
            .collect();
        if !items.is_empty() {
            // Confirmation may carry a new request id. Scope it to the actual
            // revision, proposed bytes, mapping and affected occurrences.
            let library: String = db.query_row("SELECT id FROM library", [], |r| r.get(0))?;
            let token = digest(&serde_json::to_vec(&(
                library,
                id,
                active(db, id)?,
                digest(new.as_bytes()),
                &changes,
                &items,
            ))?);
            if confirmation != Some(&token) {
                return Err(Box::new(Impact(json!({"token":token,"items":items}))));
            }
        }
    }
    Ok(Value::Array(changes))
}

#[derive(Debug)]
pub(crate) struct Impact(pub Value);

impl std::fmt::Display for Impact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("这次保存会使部分引用失效或需要重新定位，请确认影响范围")
    }
}

impl std::error::Error for Impact {}

fn image(ws: &Workspace, name: &str) -> Checked<Vec<u8>> {
    if !valid_image_name(name) || !store::registered(ws, name)? {
        return Err("图片不属于当前库".into());
    }
    store::read_image(&ws.root.join("notes/assets").join(name), name)
}

struct Expansion<'a> {
    ws: &'a Workspace,
    path: Vec<(String, Option<String>)>,
    nodes: usize,
    remaining: usize,
    checked: BTreeSet<String>,
    text: String,
    expected: Vec<ImageUse>,
}

// Keep each byte offset, not just the set of files: losing one of two
// references to the same image must invalidate a transformation. None marks
// an unmanaged image, allowed to stay in place but not to move or detach.
type ImageUse = (usize, Option<String>);

pub(crate) fn image_uses(text: &str) -> Vec<ImageUse> {
    let mut uses = Vec::new();
    if text.contains("![") || text.contains('<') {
        for (event, range) in markdown(text) {
            let name = match event {
                Event::Start(Tag::Image { dest_url, .. }) => dest_url
                    .strip_prefix("assets/")
                    .filter(|name| valid_image_name(name))
                    .map(str::to_owned),
                Event::Html(html) | Event::InlineHtml(html)
                    if html.to_ascii_lowercase().contains("<img") =>
                {
                    None
                }
                _ => continue,
            };
            uses.push((range.start, name));
        }
    }
    uses
}

impl Expansion<'_> {
    fn expand(&mut self, id: &str, anchor: Option<&str>) -> Checked<Value> {
        let mut source = json!({"id":id,"title":id,"anchor":anchor,"start":null,"end":null,
                              "state":"ok","parts":[],"token":null});
        let key = (id.to_owned(), anchor.map(str::to_owned));
        self.nodes += 1;
        if self.path.len() >= 8 || self.nodes > 64 {
            source["state"] = json!("limit");
        } else if self.path.contains(&key) {
            source["state"] = json!("cycle");
        } else {
            self.path.push(key);
            self.populate(id, anchor, &mut source)?;
            self.path.pop();
        }
        Ok(source)
    }

    fn populate(&mut self, id: &str, anchor: Option<&str>, source: &mut Value) -> Checked<()> {
        let db = &self.ws.db;
        if !db
            .prepare("SELECT 1 FROM notes WHERE id=? AND deleted_at IS NULL")?
            .exists([id])?
        {
            source["state"] = json!("missing");
            return Ok(());
        }
        let Ok((_, text)) = store::document(self.ws, id) else {
            source["state"] = json!("incomplete");
            return Ok(());
        };
        let text = lf(&text);
        let position = binding(db, id, anchor, &text)?;
        source["title"] = position["title"].clone();
        source["revision"] = position["revision"].clone();
        if position["state"] != "ok" {
            source["state"] = if anchor.is_some() {
                position["state"].clone()
            } else {
                json!("incomplete")
            };
            return Ok(());
        }
        let start = position["start"].as_u64().ok_or("缺少定位起点")? as usize;
        let end = position["end"].as_u64().ok_or("缺少定位终点")? as usize;
        source["start"] = json!(start);
        source["end"] = json!(end);
        let mut breaks = text.match_indices('\n');
        let low = if start == 0 {
            0
        } else {
            breaks.nth(start - 1).ok_or("范围超出正文")?.0 + 1
        };
        let high = breaks.nth(end - start - 1).map_or(text.len(), |(i, _)| i);
        let body = &text[low..high];
        let Some(remaining) = self.remaining.checked_sub(body.chars().count()) else {
            self.remaining = 0;
            source["state"] = json!("limit");
            return Ok(());
        };
        self.remaining = remaining;
        if body.trim().is_empty() {
            source["state"] = json!("incomplete");
            return Ok(());
        }
        let mut images = image_uses(&text);
        if body.len() != text.len() {
            images.retain_mut(|(at, _)| {
                if !(low..high).contains(at) {
                    return false;
                }
                *at -= low;
                true
            });
            // Definitions outside the excerpt are not part of the copy.
            if images != image_uses(body) {
                source["state"] = json!("incomplete");
            }
        }
        if images.iter().any(|(_, name)| {
            name.as_ref().is_none_or(|name| {
                self.checked.insert(name.clone()) && image(self.ws, name).is_err()
            })
        }) {
            source["state"] = json!("incomplete")
        }
        let mut images = images.into_iter().peekable();
        let mut parts = vec![];
        let mut cursor = 0;
        // Parse the entire revision; an excerpt may start inside a comment.
        let starts: Vec<_> = std::iter::once(0)
            .chain(body.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        for link in occurrences(&text)
            .into_iter()
            .filter(|l| l.embed && start <= l.line && l.line < end)
        {
            let line = link.line - start;
            let at = starts[line];
            self.append(&mut parts, &body[cursor..at], cursor, &mut images);
            // Only replace the link line itself, preserving both separators.
            cursor = starts.get(line + 1).map_or(body.len(), |next| next - 1);
            if images.peek().is_some_and(|(pos, _)| *pos < cursor) {
                source["state"] = json!("incomplete");
                return Ok(());
            }
            let child = self.expand(&link.note, link.anchor.as_deref())?;
            if child["state"] != "ok" {
                source["state"] = json!("incomplete")
            }
            parts.push(json!({"embed":child}));
            if self.nodes > 64 || (self.remaining == 0 && cursor < body.len()) {
                source["state"] = json!("incomplete");
                source["parts"] = Value::Array(parts);
                return Ok(());
            }
        }
        self.append(&mut parts, &body[cursor..], cursor, &mut images);
        source["parts"] = Value::Array(parts);
        Ok(())
    }

    // Translate source offsets as chunks and nested expansions are assembled.
    fn append(
        &mut self,
        parts: &mut Vec<Value>,
        chunk: &str,
        start: usize,
        images: &mut std::iter::Peekable<impl Iterator<Item = ImageUse>>,
    ) {
        if chunk.is_empty() {
            return;
        }
        while let Some((at, name)) = images.next_if(|(at, _)| *at < start + chunk.len()) {
            self.expected.push((self.text.len() + (at - start), name));
        }
        self.text.push_str(chunk);
        parts.push(json!({"text":chunk}));
    }
}

fn preview(ws: &Workspace, id: &str, args: &Value, detach: bool) -> Checked<Value> {
    let anchor = match &args["anchor"] {
        Value::Null => None,
        Value::String(key) if valid_anchor(key) => Some(key.as_str()),
        _ => return Err("锚点标识无效".into()),
    };
    let mut expansion = Expansion {
        ws,
        path: vec![],
        nodes: 0,
        remaining: 512_000,
        checked: BTreeSet::new(),
        text: String::new(),
        expected: Vec::new(),
    };
    let mut node = expansion.expand(id, anchor)?;
    let text = expansion.text;
    if node["state"] == "ok" {
        if occurrences(&text).iter().any(|link| link.embed)
            || image_uses(&text) != expansion.expected
        {
            node["state"] = json!("incomplete")
        } else {
            node["token"] = json!(digest(&serde_json::to_vec(&(&ws.id, &node))?));
        }
    }
    if !detach {
        return Ok(node);
    }
    if node["token"].is_null() || node["token"] != args["token"] {
        return Err("预览不完整或来源已变化，请重新核对".into());
    }
    Ok(json!({"text":text}))
}

pub fn query(ws: &Workspace, op: &str, args: &Value) -> Checked<Value> {
    if op == "image" {
        let name = args["name"].as_str().ok_or("请指定受管图片")?;
        return Ok(json!({"data":STANDARD.encode(image(ws,name)?)}));
    }
    let id = args["id"]
        .as_str()
        .filter(|id| valid_id(id))
        .ok_or("页面标识无效")?;
    match op {
        "targets" => {
            active(&ws.db, id)?;
            let (revision, text) = store::document(ws, id)?;
            let text = lf(&text);
            Ok(json!({"id":id,"revision":revision,"text":text,"choices":choices(&text)}))
        }
        "anchors" => {
            let (_, text) = store::document(ws, id)?;
            let tx = ws.db.unchecked_transaction()?;
            let mut result = bind(&tx, id, &text, args)?;
            tx.commit()?;
            result["id"] = json!(id);
            Ok(result)
        }
        "backlinks" => Ok(json!({"items":backlinks(&ws.db,id)?})),
        "preview" | "detach" => preview(ws, id, args, op == "detach"),
        _ => Err("未知的引用操作".into()),
    }
}
