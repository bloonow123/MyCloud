//! Markdown is authoritative. Backlinks are a derived projection; implicit
//! anchors are not. The latter change only with a checked binding or save.
#[path = "anchors.rs"]
mod anchors;
use crate::files::{Checked, TEXT_LIMIT, digest, valid_id, valid_image_name};
use crate::{points, store, workspace::Workspace};
use anchors::valid_anchor;
pub(crate) use anchors::{
    BindingPage, Edit, apply, bind, binding, choices, extraction, lf, restore, search_sections,
    verify_ranges,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use pulldown_cmark::{CowStr, Event, LinkType, Options, Parser, Tag};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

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
    CREATE TABLE point_references(
        note TEXT NOT NULL REFERENCES notes(id),
        from_id TEXT NOT NULL, to_id TEXT NOT NULL, line INTEGER NOT NULL, embed INTEGER NOT NULL
    );
    CREATE INDEX by_page ON point_references(note);
    CREATE INDEX by_origin ON point_references(from_id);
    CREATE INDEX by_destination ON point_references(to_id);";

pub(crate) fn active(db: &Connection, id: &str) -> Checked<i64> {
    db.query_row(
        "SELECT revision FROM notes WHERE id=? AND deleted_at IS NULL",
        [id],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| "找不到这篇笔记，或页面已移入回收站".into())
}

pub(crate) fn target(url: &str) -> Option<(&str, Option<&str>)> {
    let (page, anchor) = match url.split_once("#mc-") {
        Some((page, key)) if valid_anchor(key) => (page, Some(key)),
        Some(_) => return None,
        None => (url, None),
    };
    let id = page.strip_suffix(".md")?;
    valid_id(id).then_some((id, anchor))
}

// Plain links such as intro.md are files. Only generated page IDs reserve a
// namespace even after the last row for a page has been removed.
pub(crate) fn page_id(id: &str) -> bool {
    id.strip_prefix('n').is_some_and(|hex| {
        hex.len() == 32 && hex.bytes().all(|c| matches!(c,b'a'..=b'f' | b'0'..=b'9'))
    })
}

#[derive(Eq, Ord, PartialOrd, PartialEq)]
struct Link {
    note: String,
    anchor: Option<String>,
    embed: bool,
    line: usize,
}

pub(crate) fn markdown(text: &str) -> impl Iterator<Item = (Event<'_>, std::ops::Range<usize>)> {
    let options = Options::ENABLE_MATH | Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    Parser::new_ext(text, options).into_offset_iter()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Citation {
    pub from: String,
    pub target: String,
    pub line: usize,
    pub embed: bool,
}

struct Occurrences {
    pages: Vec<Link>,
    citations: Vec<Citation>,
}

pub(crate) fn embedded(text: &str, range: &std::ops::Range<usize>, title: &str) -> bool {
    title == "mc:embed"
        && text[range.clone()].ends_with(" \"mc:embed\")")
        && matches!(
            text[..range.start].rsplit('\n').next(),
            Some("" | " " | "  " | "   ")
        )
        && text[range.end..]
            .split('\n')
            .next()
            .is_some_and(|s| s.trim().is_empty())
}

// Parse actual inline links in the full document. Looking at a line in
// isolation would incorrectly count sample syntax inside a code fence.
fn occurrences(text: &str) -> Occurrences {
    let mut links = Occurrences {
        pages: vec![],
        citations: vec![],
    };
    if !text.contains(".md") && !text.contains("mc:") {
        return links;
    }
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
        if text[range.clone()].contains('\n') {
            continue;
        }
        line += text[previous..range.start].matches('\n').count();
        previous = range.start;
        let embed = embedded(text, &range, &title);
        if let Some((id, anchor)) = target(&dest_url) {
            links.pages.push(Link {
                note: id.to_owned(),
                anchor: anchor.map(str::to_owned),
                embed,
                line,
            });
        } else if let Some((from, to)) = points::parse_target(&dest_url) {
            links.citations.push(Citation {
                from: from.to_owned(),
                target: to.to_owned(),
                line,
                embed,
            });
        }
    }
    links
}

pub(crate) fn citations(text: &str) -> Vec<Citation> {
    if !text.contains("mc:") {
        return vec![];
    }
    occurrences(&lf(text)).citations
}

pub(crate) fn links(text: &str) -> Vec<Value> {
    occurrences(&lf(text))
        .pages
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
    db.execute("DELETE FROM point_references WHERE note=?", [id])?;
    let links = occurrences(&lf(text));
    let mut insert = db.prepare_cached(
        "INSERT INTO note_links(source,target,line,anchor,embed) VALUES(?,?,?,?,?)",
    )?;
    for link in &links.pages {
        insert.execute(params![id, link.note, link.line, link.anchor, link.embed])?;
    }
    let mut cite = db.prepare_cached(
        "INSERT INTO point_references(note,from_id,to_id,line,embed) VALUES(?,?,?,?,?)",
    )?;
    for item in &links.citations {
        cite.execute(params![id, item.from, item.target, item.line, item.embed])?;
    }
    Ok(())
}

pub(crate) fn rebuild(db: &Connection) -> Checked<()> {
    let mut notes = db.prepare("SELECT id FROM notes")?;
    for row in notes.query_map([], |r| r.get::<_, String>(0))? {
        let id = row?;
        let (_, text) = store::document_at(db, &id)?;
        reindex(db, &id, &text)?;
    }
    Ok(())
}

// Called for destructive previews and again inside their transaction. Ordinary
// reads use the projection verified at open and maintained by the writer.
pub(crate) fn verify_projection(db: &Connection) -> Checked<()> {
    let mut notes = db.prepare("SELECT id FROM notes")?;
    for row in notes.query_map([], |r| r.get::<_, String>(0))? {
        let id = row?;
        let (_, text) = store::document_at(db, &id)?;
        if !projection_matches(db, &id, &text)? {
            if db.is_autocommit() {
                let tx = db.unchecked_transaction()?;
                reindex(&tx, &id, &text)?;
                tx.commit()?;
            } else {
                reindex(db, &id, &text)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn projection_matches(db: &Connection, id: &str, text: &str) -> Checked<bool> {
    let expected = occurrences(&lf(text));
    let mut stmt = db.prepare_cached(
        "SELECT target,line,anchor,embed FROM note_links WHERE source=? ORDER BY rowid",
    )?;
    let mut rows = stmt.query([id])?;
    for link in expected.pages {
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
    if rows.next()?.is_some() {
        return Ok(false);
    }
    let mut stmt = db.prepare_cached(
        "SELECT from_id,to_id,line,embed FROM point_references WHERE note=? ORDER BY rowid",
    )?;
    let mut rows = stmt.query([id])?;
    for item in expected.citations {
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        if row.get::<_, String>(0)? != item.from
            || row.get::<_, String>(1)? != item.target
            || row.get::<_, usize>(2)? != item.line
            || row.get::<_, bool>(3)? != item.embed
        {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}

pub(crate) fn incoming_any(db: &Connection, id: &str) -> Checked<Vec<Value>> {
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
        for mut link in occurrences(&lf(text)).pages {
            link.line = 0;
            *counts.entry(link).or_default() += step;
        }
    }
    let mut deleted = db.prepare("SELECT 1 FROM notes WHERE id=? AND deleted_at IS NOT NULL")?;
    let mut present = db.prepare("SELECT 1 FROM notes WHERE id=?")?;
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
        if (page_id(&link.note) || link.embed) && !present.exists([&link.note])? {
            return Err("新增引用指向不存在的页面，请移除该入口".into());
        }
        if let Some(key) = link.anchor
            && (damaged.contains(key.as_str()) || !valid.exists([&link.note, &key])?)
        {
            return Err("新增局部引用已失效，请先重新定位来源或移除该入口".into());
        }
    }
    Ok(())
}

// A new knowledge reference needs an existing end point (including a
// grey one) and one explicit origin which covers this occurrence in the
// *new* document. Invalid old entries may be kept for manual repair.
fn check_citations(
    db: &Connection,
    id: &str,
    old: &str,
    new: &str,
    changes: &mut [Value],
) -> Checked<BTreeSet<String>> {
    let mut displaced = BTreeSet::new();
    if !new.contains("mc:") {
        return Ok(displaced);
    }
    let current = citations(new);
    if current.is_empty() {
        return Ok(displaced);
    }
    let mut previous = BTreeMap::<_, Vec<usize>>::new();
    for link in citations(old) {
        previous
            .entry((link.from, link.target, link.embed))
            .or_default()
            .push(link.line);
    }
    let mut groups = BTreeMap::<_, Vec<usize>>::new();
    for link in current {
        groups
            .entry((link.from, link.target, link.embed))
            .or_default()
            .push(link.line);
    }
    let lines = lf(new);
    let lines: Vec<_> = lines.split('\n').collect();
    let mut source = db.prepare(
        "SELECT p.anchor,a.start,a.end,a.state
         FROM points f JOIN points p ON p.id=coalesce(f.merged_into,f.id)
         LEFT JOIN anchors a ON a.id=p.anchor AND a.note=p.note
         WHERE f.id=? AND p.note=?",
    )?;
    let updated: HashMap<_, _> = changes
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c[0].as_str().map(|s| (s.to_owned(), i)))
        .collect();
    struct Check {
        from: String,
        occurrences: Vec<usize>,
        increased: bool,
        was_invalid: usize,
        new_embeds: usize,
    }
    let mut by_anchor = BTreeMap::<usize, Vec<Check>>::new();
    for ((from, to, embed), occurrences) in groups {
        let before = previous
            .remove(&(from.clone(), to.clone(), embed))
            .unwrap_or_default();
        let added = occurrences.len().saturating_sub(before.len());
        if added > 0 && points::resolve(db, &to)?.is_none() {
            return Err("新增知识引用的终点不存在，请重新选择".into());
        }
        let Some((anchor, start, end, state)) = source
            .query_row(params![from, id], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<usize>>(1)?,
                    r.get::<_, Option<usize>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .optional()?
        else {
            if added > 0 {
                return Err("新增知识引用不在起点原文内，请重新选择起点或移除引用".into());
            }
            continue;
        };
        let Some(anchor) = anchor else { continue }; // whole page
        let Some(&at) = updated.get(&anchor) else {
            if added > 0 {
                return Err("知识引用起点待定位，请先重新绑定原文".into());
            }
            continue;
        };
        let was_invalid = before
            .iter()
            .filter(|line| {
                state.as_deref() != Some("ok")
                    || !(start.unwrap_or(0)..end.unwrap_or(0)).contains(*line)
            })
            .count();
        by_anchor.entry(at).or_default().push(Check {
            from,
            occurrences,
            increased: added > 0,
            was_invalid,
            new_embeds: if embed { added } else { 0 },
        });
    }
    for (at, mut checks) in by_anchor {
        let item = &mut changes[at];
        let (mut left, mut right) = (
            item[2].as_u64().ok_or("知识定位无效")? as usize,
            item[3].as_u64().ok_or("知识定位无效")? as usize,
        );
        let ok = item[1] == "ok";
        // Consume new standalone embeds outward in document order, not by
        // destination ID. Never cross unrelated text or another origin.
        if ok {
            let mut adjacent = BTreeMap::new();
            for (i, check) in checks.iter().enumerate() {
                if check.new_embeds > 0 {
                    adjacent.extend(check.occurrences.iter().map(|&line| (line, i)));
                }
            }
            for (&line, &i) in adjacent.range(right..) {
                if checks[i].new_embeds == 0
                    || lines[right..line].iter().any(|s| !s.trim().is_empty())
                {
                    break;
                }
                right = line + 1;
                checks[i].new_embeds -= 1;
            }
            for (&line, &i) in adjacent.range(..left).rev() {
                if checks[i].new_embeds == 0
                    || lines[line + 1..left].iter().any(|s| !s.trim().is_empty())
                {
                    break;
                }
                left = line;
                checks[i].new_embeds -= 1;
            }
            item[2] = json!(left);
            item[3] = json!(right);
        }
        for check in checks {
            let invalid = check
                .occurrences
                .iter()
                .filter(|line| !ok || !(left..right).contains(*line))
                .count();
            if invalid > check.was_invalid && check.increased {
                return Err("新增知识引用不在起点原文内，请重新选择起点或移除引用".into());
            }
            if invalid > check.was_invalid
                && let Some(key) = points::resolve(db, &check.from)?
            {
                displaced.insert(key);
            }
        }
    }
    Ok(displaced)
}
pub(crate) fn save_plan(
    db: &Connection,
    id: &str,
    old: &str,
    new: &str,
    edits: Option<&[Edit]>,
    confirmation: Option<&str>,
) -> Checked<Value> {
    let mut changes = anchors::plan(db, id, old, new, edits)?;
    let displaced = check_citations(db, id, old, new, &mut changes)?;
    let damaged: BTreeSet<_> = changes
        .iter()
        .filter(|item| item[1] != "ok")
        .filter_map(|item| item[0].as_str())
        .collect();
    check_new_links(db, old, new, &damaged)?;
    let cleared = !old.trim().is_empty() && new.trim().is_empty();
    if cleared || !damaged.is_empty() || !displaced.is_empty() {
        verify_projection(db)?;
        let items: Vec<_> = backlinks(db, id)?
            .into_iter()
            .filter(|item| {
                if item["point"] == true
                    && item["id"].as_str().is_some_and(|p| displaced.contains(p))
                {
                    return true;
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
    store::read_image(&ws.root.join("assets").join(name), name)
}

// Keep each byte offset, not just the set of files: losing one of two
// references to the same image must invalidate a transformation. None marks
// an unmanaged image, allowed to stay in place but not to move or detach.
type ImageUse = (usize, Option<String>);

pub(crate) fn image_uses(text: &str) -> Vec<ImageUse> {
    image_targets(text)
        .into_iter()
        .map(|(at, target)| {
            let name = target
                .strip_prefix("assets/")
                .filter(|name| valid_image_name(name));
            (at, name.map(str::to_owned))
        })
        .collect()
}

fn image_targets(text: &str) -> Vec<(usize, CowStr<'_>)> {
    let mut uses = Vec::new();
    if text.contains("![") || text.contains('<') {
        for (event, range) in markdown(text) {
            let target = match event {
                Event::Start(Tag::Image { dest_url, .. }) => dest_url,
                Event::Html(html) | Event::InlineHtml(html)
                    if html.to_ascii_lowercase().contains("<img") =>
                {
                    html
                }
                _ => continue,
            };
            uses.push((range.start, target));
        }
    }
    uses
}

// Reference definitions are document-wide. Either side of a splice can
// silently redirect images on the other side, even without changing counts.
fn check_detach(draft: &str, line: usize, converted: &str) -> Checked<()> {
    // CodeMirror supplies LF lines; compute byte offsets here, not from a UTF-16 cursor.
    let start = draft
        .split('\n')
        .take(line)
        .map(|s| s.len() + 1)
        .sum::<usize>();
    let row = draft
        .get(start..)
        .and_then(|s| s.split('\n').next())
        .ok_or("嵌入行不存在")?;
    let links = occurrences(row);
    if !links.pages.iter().any(|l| l.embed) && !links.citations.iter().any(|l| l.embed) {
        return Err("未找到独占一行的嵌入".into());
    }
    let end = start + row.len();
    if (draft.len() - row.len() + converted.len()) as u64 > TEXT_LIMIT {
        return Err("转写后正文超过 16 MiB".into());
    }
    let mut expected = image_targets(draft);
    let split = expected.partition_point(|(at, _)| *at < start);
    for (at, _) in &mut expected[split..] {
        if *at < end {
            return Err("嵌入行包含无法保留的图片".into());
        }
        *at = *at - row.len() + converted.len();
    }
    expected.splice(
        split..split,
        image_targets(converted)
            .into_iter()
            .map(|(at, url)| (start + at, url)),
    );
    let joined = [&draft[..start], converted, &draft[end..]].concat();
    if image_targets(&joined) != expected {
        return Err("转写会改变图片引用，请核对两篇文章中的图片定义".into());
    }
    Ok(())
}

// Embed exactly one source. Nested entries remain links; neither preview nor
// conversion recursively reads their Markdown or expands a citation cycle.
fn preview(ws: &Workspace, id: &str, args: &Value, detach: bool) -> Checked<Value> {
    let anchor = match &args["anchor"] {
        Value::Null => None,
        Value::String(key) if valid_anchor(key) => Some(key.as_str()),
        _ => return Err("锚点标识无效".into()),
    };
    let db = &ws.db;
    let mut source = json!({"id":id,"title":id,"anchor":anchor,"start":null,"end":null,
        "state":"missing","parts":[],"token":null});
    let mut detached = None;
    if db
        .prepare("SELECT 1 FROM notes WHERE id=? AND deleted_at IS NULL")?
        .exists([id])?
    {
        let (_, text) = store::document(ws, id)?;
        let text = lf(&text);
        let pos = binding(db, id, anchor, &text)?;
        for k in ["title", "revision", "state", "start", "end"] {
            source[k] = pos[k].clone();
        }
        if pos["state"] == "ok" {
            let start = pos["start"].as_u64().ok_or("缺少定位起点")? as usize;
            let end = pos["end"].as_u64().ok_or("缺少定位终点")? as usize;
            let mut breaks = text.match_indices('\n');
            let low = if start == 0 {
                0
            } else {
                breaks.nth(start - 1).ok_or("范围超出正文")?.0 + 1
            };
            let high = breaks.nth(end - start - 1).map_or(text.len(), |(i, _)| i);
            let body = &text[low..high];
            if body.chars().count() > 512_000 {
                source["state"] = json!("limit");
            } else {
                source["parts"] = json!([{"text":body}]);
                let mut images = image_uses(&text);
                images.retain_mut(|(at, _)| {
                    if !(low..high).contains(at) {
                        return false;
                    }
                    *at -= low;
                    true
                });
                let mut checked = BTreeSet::new();
                let incomplete = images != image_uses(body)
                    || images.iter().any(|(_, name)| {
                        name.as_ref().is_none_or(|name| {
                            checked.insert(name.clone()) && image(ws, name).is_err()
                        })
                    });
                if !incomplete
                    && let Ok(converted) = standalone(db, body)
                    && image_uses(&converted)
                        .into_iter()
                        .map(|(_, name)| name)
                        .eq(images.into_iter().map(|(_, name)| name))
                {
                    source["token"] =
                        json!(digest(&serde_json::to_vec(&(&ws.id, &source, &converted))?));
                    detached = Some(converted);
                } else {
                    source["state"] = json!("incomplete")
                }
            }
        } else if anchor.is_none() {
            source["state"] = json!("incomplete");
        }
    }
    if !detach {
        return Ok(source);
    }
    if source["token"].is_null() || source["token"] != args["token"] {
        return Err("预览不完整或来源已变化，请重新核对".into());
    }
    let converted = detached.ok_or("缺少转写内容")?;
    let draft = args["draft"].as_str().ok_or("缺少目标草稿")?;
    let line = args["line"].as_u64().ok_or("缺少嵌入行")?;
    check_detach(draft, usize::try_from(line)?, &converted)?;
    Ok(json!({"text":converted}))
}

// A point's origin belongs to the source, not the page receiving the copy.
// Convert managed citations to ordinary page links where possible; without
// an active, resolved page keep their readable label as text.
fn standalone(db: &Connection, body: &str) -> Checked<String> {
    let mut out = String::new();
    let mut copied = 0;
    for (event, range) in markdown(body) {
        let Event::Start(Tag::Link {
            link_type: LinkType::Inline,
            dest_url,
            title,
            ..
        }) = event
        else {
            continue;
        };
        let raw = &body[range.clone()];
        if raw.contains('\n') {
            continue;
        }
        let page = target(&dest_url);
        let knowledge = points::parse_target(&dest_url);
        if knowledge.is_none() && !(page.is_some() && embedded(body, &range, &title)) {
            continue;
        }
        let (label, _) = raw.rsplit_once("](").ok_or("引用文字格式无效")?;
        out.push_str(&body[copied..range.start]);
        let mut href = page.map(|_| dest_url.to_string());
        if let Some((_, target)) = knowledge {
            href=db.query_row(
                "SELECT p.note,p.anchor FROM points t JOIN points p ON p.id=coalesce(t.merged_into,t.id)
                 JOIN notes n ON n.id=p.note LEFT JOIN anchors a ON a.id=p.anchor
                 WHERE t.id=? AND n.deleted_at IS NULL
                 AND (p.anchor IS NULL OR (a.note=p.note AND a.state='ok' AND a.revision=n.revision))",
                [target],|r|{
                    let note:String=r.get(0)?;
                    let anchor:Option<String>=r.get(1)?;
                    Ok(match anchor{Some(key)=>format!("{note}.md#mc-{key}"),None=>format!("{note}.md")})
                }).optional()?
        }
        if let Some(url) = href {
            out.push_str(&format!("{label}]({url})"))
        } else {
            out.push_str(label.strip_prefix('[').ok_or("引用文字格式无效")?)
        }
        copied = range.end;
    }
    out.push_str(&body[copied..]);
    if !citations(&out).is_empty() || occurrences(&out).pages.iter().any(|l| l.embed) {
        return Err("引用内存在无法转写的入口".into());
    }
    Ok(out)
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
