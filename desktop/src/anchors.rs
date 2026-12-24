//! Implicit excerpt identities. The editor uses UTF-16, Markdown uses LF line
//! numbers, and Rust slices by byte. Convert only at verified boundaries.
use crate::files::Checked;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{borrow::Cow, collections::BTreeMap};

pub(crate) fn lf(text: &str) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

pub(super) fn valid_anchor(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
}

#[derive(Clone, Copy)]
struct Block {
    start: usize,
    end: usize,
    name: &'static str,
}

struct Structure<'a> {
    text: &'a str,
    starts: Vec<usize>,
    sections: BTreeMap<usize, usize>,
    blocks: BTreeMap<usize, Block>,
    broken: usize,
}

// Unlike a section reference, a search fragment stops at the very next
// heading regardless of depth. Include the preamble and index each byte once.
pub(crate) fn search_sections(text: &str) -> Vec<(usize, &str, &str)> {
    let doc = Structure::new(text);
    let mut result = Vec::with_capacity(doc.sections.len() + 1);
    let mut start = 0;
    let mut title = "";
    for &line in doc.sections.keys() {
        if line > start {
            result.push((start + 1, title, &text[doc.starts[start]..doc.starts[line]]));
        }
        start = line;
        title = doc.line(line).trim().trim_start_matches('#').trim();
    }
    result.push((start + 1, title, &text[doc.starts[start]..]));
    result
}

fn heading(line: &str) -> Option<usize> {
    let line = line.trim_start_matches(' ');
    let size = line.bytes().take_while(|&b| b == b'#').count();
    ((1..=6).contains(&size)
        && line
            .as_bytes()
            .get(size)
            .is_none_or(u8::is_ascii_whitespace))
    .then_some(size)
}

fn fence(line: &str) -> Option<&str> {
    let line = line.trim_start_matches(' ');
    let first = line.as_bytes().first()?;
    if !matches!(first, b'~' | b'`') {
        return None;
    }
    let length = line.bytes().take_while(|b| b == first).count();
    (length >= 3 && (*first != b'`' || !line.as_bytes()[length..].contains(first)))
        .then(|| &line[..length])
}

fn cells(line: &str) -> Vec<&str> {
    let line = line.trim();
    let mut parts = Vec::new();
    let mut at = 0;
    for (i, _) in line.match_indices('|') {
        if i > 0 && line.as_bytes()[i - 1] == b'\\' {
            continue;
        }
        if i > 0 {
            parts.push(&line[at..i])
        }
        at = i + 1;
    }
    if at > 0 && at < line.len() {
        parts.push(&line[at..])
    }
    parts
}

fn table(first: &str, next: &str) -> bool {
    if !first.contains('|') || !next.contains('|') {
        return false;
    }
    let divider = cells(next);
    !divider.is_empty()
        && cells(first).len() == divider.len()
        && divider.iter().all(|cell| {
            let s = cell.trim();
            let s = s.strip_prefix(':').unwrap_or(s);
            let s = s.strip_suffix(':').unwrap_or(s);
            !s.is_empty() && s.bytes().all(|b| b == b'-')
        })
}

// v10 counted any line containing '|' as a table continuation. Keep existing
// element boundaries, but a standalone knowledge embed at the tail may also
// begin its own range when all its pipes are escaped in the label.
fn embedded_table_tail(line: &str) -> bool {
    if !line.trim_end().ends_with(" \"mc:embed\")") {
        return false;
    }
    let mut bytes = line.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'\\' => {
                bytes.next();
            }
            b'|' => return false,
            _ => {}
        }
    }
    super::citations(line).iter().any(|c| c.embed)
}

impl<'a> Structure<'a> {
    fn new(text: &'a str) -> Self {
        let starts: Vec<_> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let count = starts.len();
        let mut doc = Self {
            text,
            starts,
            sections: BTreeMap::new(),
            blocks: BTreeMap::new(),
            broken: count,
        };
        let mut headings = vec![];
        let mut i = 0;
        while i < count {
            let start = i;
            let row = doc.line(i);
            i += 1;
            if row.starts_with("    ") || row.starts_with('\t') {
                continue;
            }
            let marker = fence(row);
            let name = if marker.is_some() || row.trim() == "$$" {
                let closed = |line: &str| match marker {
                    Some(m) => {
                        !line.starts_with("    ")
                            && line.trim_start_matches(' ').trim_end().starts_with(m)
                            && line.trim().bytes().all(|b| b == m.as_bytes()[0])
                    }
                    None => line.trim() == "$$",
                };
                while i < count && !closed(doc.line(i)) {
                    i += 1;
                }
                if i == count {
                    // No complete section can enclose an unfinished block.
                    doc.broken = start;
                    return doc;
                }
                i += 1;
                if marker.is_some() {
                    "代码块"
                } else {
                    "公式块"
                }
            } else if let Some(level) = heading(row) {
                doc.close(&mut headings, level, start);
                headings.push((level, start));
                continue;
            } else if row.trim().len() > 4
                && row.trim().starts_with("$$")
                && row.trim().ends_with("$$")
            {
                "公式块"
            } else if row.trim().starts_with("![")
                && row.contains("](")
                && row.trim().ends_with(')')
            {
                "图片"
            } else if i < count && table(row, doc.line(i)) {
                i += 1;
                while i < count
                    && doc.line(i).contains('|')
                    && heading(doc.line(i)).is_none()
                    && fence(doc.line(i)).is_none()
                {
                    i += 1;
                }
                "表格"
            } else {
                continue;
            };
            doc.blocks.insert(
                start,
                Block {
                    start,
                    end: i,
                    name,
                },
            );
        }
        doc.close(&mut headings, 1, count);
        doc
    }

    fn close(&mut self, stack: &mut Vec<(usize, usize)>, level: usize, mut end: usize) {
        while stack.last().is_some_and(|(old, _)| *old >= level) {
            let (_, start) = stack.pop().unwrap();
            while end > start + 1 && self.line(end - 1).trim().is_empty() {
                end -= 1
            }
            self.sections.insert(start, end);
        }
    }

    fn stop(&self, end: usize) -> usize {
        self.starts.get(end).map_or(self.text.len(), |at| at - 1)
    }

    fn line(&self, index: usize) -> &'a str {
        &self.text[self.starts[index]..self.stop(index + 1)]
    }

    fn block(&self, index: usize) -> Option<Block> {
        self.blocks
            .range(..=index)
            .next_back()
            .map(|(_, b)| *b)
            .filter(|b| index < b.end)
    }

    fn range(&self, kind: &str, start: usize, end: usize) -> Option<(usize, usize)> {
        match kind {
            "section" => self.sections.get(&start).map(|&stop| (start, stop)),
            "element" => self.block(start).map(|b| (b.start, b.end)),
            "range" if start < end && end <= self.broken => {
                let left = self.block(start).map_or(start, |b| {
                    if b.name == "表格"
                        && b.end == start + 1
                        && embedded_table_tail(self.line(start))
                    {
                        start
                    } else {
                        b.start
                    }
                });
                Some((left, self.block(end - 1).map_or(end, |b| b.end)))
            }
            _ => None,
        }
    }
}

pub(crate) fn choices(text: &str) -> Vec<Value> {
    let normalized = lf(text);
    let doc = Structure::new(&normalized);
    let mut result = Vec::new();
    for (&start, &end) in &doc.sections {
        let label = doc.line(start).trim_start().trim_start_matches('#').trim();
        let label = if label.is_empty() {
            "（空标题）".to_owned()
        } else {
            label.chars().take(120).collect()
        };
        result.push(json!({"kind":"section","start":start,"end":end,"label":label}));
    }
    for b in doc.blocks.values() {
        let label = format!(
            "{} · {}",
            b.name,
            doc.line(b.start)
                .trim()
                .chars()
                .take(60)
                .collect::<String>()
        );
        result.push(json!({"kind":"element","start":b.start,"end":b.end,"label":label}));
    }
    result.sort_unstable_by_key(|v| v["start"].as_u64());
    result
}

fn locate(db: &Connection, id: &str, anchor: &str) -> Checked<Option<Anchor>> {
    use rusqlite::OptionalExtension;
    Ok(db
        .prepare_cached(
            "SELECT id,kind,start,end,revision,state FROM anchors WHERE note=? AND id=?",
        )?
        .query_row(params![id, anchor], Anchor::row)
        .optional()?)
}

struct Anchor {
    id: String,
    kind: String,
    start: usize,
    end: usize,
    revision: i64,
    state: String,
}

impl Anchor {
    fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            kind: r.get(1)?,
            start: r.get(2)?,
            end: r.get(3)?,
            revision: r.get(4)?,
            state: r.get(5)?,
        })
    }
}

// A page with many overlapping ranges is scanned once. The running
// non-blank count also distinguishes an empty range from a broken one.
pub(crate) struct BindingPage<'a> {
    db: &'a Connection,
    id: &'a str,
    title: String,
    revision: i64,
    deleted: bool,
    nonblank: Vec<u32>,
}

impl<'a> BindingPage<'a> {
    pub(crate) fn new(db: &'a Connection, id: &'a str, text: &str) -> Checked<Self> {
        let (title, revision, deleted) = db
            .prepare_cached("SELECT title,revision,deleted_at IS NOT NULL FROM notes WHERE id=?")?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let mut nonblank = vec![0];
        let mut count = 0;
        for line in lf(text).split('\n') {
            count += u32::from(!line.trim().is_empty());
            nonblank.push(count);
        }
        Ok(Self {
            db,
            id,
            title,
            revision,
            deleted,
            nonblank,
        })
    }

    pub(crate) fn binding(&self, key: Option<&str>) -> Checked<Value> {
        let count = self.nonblank.len() - 1;
        let (kind, start, end, mut state) = if let Some(key) = key {
            match locate(self.db, self.id, key)? {
                Some(a) => {
                    let state = if a.state != "ok" {
                        a.state
                    } else if a.revision != self.revision || a.start >= a.end || a.end > count {
                        "unresolved".to_owned()
                    } else if self.nonblank[a.start] == self.nonblank[a.end] {
                        "missing".to_owned()
                    } else {
                        "ok".to_owned()
                    };
                    (a.kind, a.start, a.end, state)
                }
                None => ("range".into(), 0, 0, "missing".into()),
            }
        } else {
            (
                "page".into(),
                0,
                count,
                if self.nonblank[count] == 0 {
                    "missing"
                } else {
                    "ok"
                }
                .to_owned(),
            )
        };
        if self.deleted {
            state = "deleted".into()
        }
        Ok(
            json!({"note":self.id,"title":self.title,"revision":self.revision,"anchor":key,
              "kind":kind,"start":start,"end":end,"state":state}),
        )
    }
}

pub(crate) fn binding(
    db: &Connection,
    id: &str,
    anchor: Option<&str>,
    text: &str,
) -> Checked<Value> {
    BindingPage::new(db, id, text)?.binding(anchor)
}

#[derive(Deserialize)]
struct Selection {
    anchor: String,
    #[serde(alias = "base")]
    revision: i64,
    kind: String,
    start: usize,
    end: usize,
    #[serde(default)]
    repair: bool,
}

pub(crate) fn bind(db: &Connection, id: &str, text: &str, args: &Value) -> Checked<Value> {
    let s: Selection = serde_json::from_value(args.clone()).map_err(|_| "锚点参数无效")?;
    if !valid_anchor(&s.anchor) || super::active(db, id)? != s.revision {
        return Err("来源或定位标识已变化，请重新选择".into());
    }
    let text = lf(text);
    let doc = Structure::new(&text);
    let (start, end) = doc
        .range(&s.kind, s.start, s.end)
        .ok_or("请选择完整且有效的范围")?;
    if text[doc.starts[start]..doc.stop(end)].trim().is_empty() {
        return Err("不能绑定空白范围".into());
    }
    let existing = locate(db, id, &s.anchor)?;
    // A heading can suggest a new range for a broken point, but later
    // headings must not silently redefine a knowledge boundary.
    let kind = if s.repair
        && db
            .prepare("SELECT 1 FROM points WHERE anchor=? AND note=?")?
            .exists(params![s.anchor, id])?
    {
        "range"
    } else {
        &s.kind
    };
    let fields = params![kind, start, end, s.revision, s.anchor, id];
    match existing {
        Some(a)
            if a.kind == kind
                && a.start == start
                && a.end == end
                && a.state == "ok"
                && a.revision == s.revision => {}
        Some(a) if s.repair && a.state != "ok" => {
            db.execute("UPDATE anchors SET kind=?,start=?,end=?,revision=?,state='ok' WHERE id=? AND note=?",fields)?;
        }
        None if !s.repair => {
            if db.execute("INSERT INTO anchors(kind,start,end,revision,id,note,state) VALUES(?,?,?,?,?,?,'ok')
                  ON CONFLICT(id) DO NOTHING",fields)?==0{
                return Err("锚点标识已占用".into())
            }
        }
        _ => return Err("锚点已被占用或已定位，请重新选择".into()),
    }
    binding(db, id, Some(&s.anchor), &text)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Edit {
    from: usize,
    to: usize,
    insert: String,
}

struct Splice<'a> {
    from: usize,
    to: usize,
    insert: &'a str,
}

// Resolve monotone UTF-16 offsets in one pass. Never round an offset that
// splits a surrogate pair, even if replacing the whole character would work.
fn verify_edits<'a>(old: &str, new: &str, edits: &'a [Edit]) -> Checked<Vec<Splice<'a>>> {
    let mut chars = old.chars();
    let mut units = 0;
    let mut byte_at = |target: usize| -> Checked<usize> {
        while units < target {
            units += chars.next().ok_or("编辑范围越界")?.len_utf16();
        }
        if units != target {
            return Err("编辑区间重叠或拆开了字符".into());
        }
        Ok(old.len() - chars.as_str().len())
    };
    let mut tail = new;
    let mut start = 0;
    let mut changes = Vec::with_capacity(edits.len());
    for edit in edits {
        let from = byte_at(edit.from)?;
        let to = byte_at(edit.to)?;
        let insert = edit.insert.as_str();
        tail = tail
            .strip_prefix(&old[start..from])
            .and_then(|rest| rest.strip_prefix(insert))
            .ok_or("编辑记录与正文不一致")?;
        start = to;
        if from != to || !insert.is_empty() {
            changes.push(Splice { from, to, insert })
        }
    }
    if tail != &old[start..] {
        return Err("编辑记录与正文不一致".into());
    }
    Ok(changes)
}

// Reverse iteration keeps every remaining splice in the original coordinates.
// Never reattach text by similarity: a nearby identical paragraph can coexist.
fn follow(
    before: &Structure<'_>,
    after: &Structure<'_>,
    anchor: &Anchor,
    edits: Option<&[Splice<'_>]>,
) -> Checked<(&'static str, usize, usize)> {
    let (start, end) = (anchor.start, anchor.end);
    let kind = anchor.kind.as_str();
    let unknown = ("unresolved", start, end);
    let missing = ("missing", start, end);
    if before.range(kind, start, end) != Some((start, end)) {
        return Err("原锚点的范围无法核实".into());
    }
    let Some(edits) = edits else {
        return Ok(unknown);
    };
    let (mut a, mut b) = (before.starts[start], before.stop(end));
    let old = &before.text[a..b];
    for edit in edits.iter().rev() {
        let (i, j, insert) = (edit.from, edit.to, edit.insert);
        let replaced = j - i;
        if i == j && i == a {
            a += insert.rfind('\n').map_or(0, |n| n + 1);
            b += insert.len();
        } else if i == j && i == b {
            b += insert.find('\n').unwrap_or(insert.len());
        } else if j <= a {
            a = a - replaced + insert.len();
            b = b - replaced + insert.len();
        } else if i >= b {
            continue;
        } else if i <= a && j >= b {
            return Ok(if !insert.is_empty() || after.text.contains(old) {
                unknown
            } else {
                missing
            });
        } else if i < a || j > b || (kind == "section" && i == a && j >= before.stop(start + 1)) {
            return Ok(unknown);
        } else {
            b = b - replaced + insert.len()
        }
    }
    let Ok(first) = after.starts.binary_search(&a) else {
        return Ok(unknown);
    };
    let stop = if b == after.text.len() {
        after.starts.len()
    } else if let Ok(end) = after.starts.binary_search(&(b + 1)) {
        end
    } else {
        return Ok(unknown);
    };
    if after.text[a..b].trim().is_empty() {
        return Ok(missing);
    }
    let Some((left, right)) = after.range(kind, first, stop) else {
        return Ok(unknown);
    };
    if left != first || right < stop {
        return Ok(unknown);
    }
    if kind == "element" || (kind == "range" && right > stop) {
        let Some(previous) = before.block(end - 1) else {
            return Ok(unknown);
        };
        if after
            .block(stop - 1)
            .is_none_or(|b| b.name != previous.name)
        {
            return Ok(unknown);
        }
    }
    Ok(("ok", left, right))
}

pub(crate) fn verify_ranges(db: &Connection, id: &str, text: &str) -> Checked<()> {
    let anchors = live(db, id)?;
    if anchors.is_empty() {
        return Ok(());
    }
    let text = lf(text);
    let doc = Structure::new(&text);
    for a in anchors {
        if doc.range(&a.kind, a.start, a.end) != Some((a.start, a.end))
            || text[doc.starts[a.start]..doc.stop(a.end)].trim().is_empty()
        {
            return Err("有效引用范围与原文不符".into());
        }
    }
    Ok(())
}

fn live(db: &Connection, id: &str) -> Checked<Vec<Anchor>> {
    let mut stmt=db.prepare("SELECT id,kind,start,end,revision,state FROM anchors WHERE note=? AND state='ok' ORDER BY id")?;
    Ok(stmt
        .query_map([id], Anchor::row)?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn plan(
    db: &Connection,
    id: &str,
    old: &str,
    new: &str,
    edits: Option<&[Edit]>,
) -> Checked<Vec<Value>> {
    let old = lf(old);
    let new = lf(new);
    let changes = edits
        .map(|list| verify_edits(&old, &new, list))
        .transpose()?;
    let anchors = live(db, id)?;
    if anchors.is_empty() {
        return Ok(vec![]);
    }
    let revision = super::active(db, id)?;
    let before = Structure::new(&old);
    let after = Structure::new(&new);
    let mut plan = Vec::new();
    for anchor in anchors {
        if anchor.revision != revision {
            return Err("锚点与原文版本不一致".into());
        }
        let (state, start, end) = follow(&before, &after, &anchor, changes.as_deref())?;
        plan.push(json!([anchor.id, state, start, end]));
    }
    Ok(plan)
}

pub(crate) fn extraction(
    db: &Connection,
    id: &str,
    original: &str,
    updated: &str,
    start: usize,
    end: usize,
) -> Checked<Value> {
    let original = lf(original);
    let updated = lf(updated);
    let before = Structure::new(&original);
    let after = Structure::new(&updated);
    if before.sections.get(&start) != Some(&end)
        || after.starts.len() != before.starts.len() - (end - start) + 1
    {
        return Err("章节边界无效".into());
    }
    let revision = super::active(db, id)?;
    let mut plan = Vec::new();
    let mut used = db.prepare(
        "SELECT 1 FROM points WHERE note=?1 AND anchor=?2
         UNION ALL SELECT 1 FROM note_links WHERE target=?1 AND anchor=?2",
    )?;
    for a in live(db, id)? {
        if a.start < end && start < a.end {
            if used.exists(params![id, a.id])? {
                return Err("提取范围与局部锚点重叠，不能自动迁移".into());
            }
            // Rebinding a point must not block extraction forever. Keep a
            // repairable identity for drafts that may still name this anchor.
            plan.push(json!([a.id, "unresolved", a.start, a.end]));
            continue;
        }
        let shift = if a.start >= end { end - start - 1 } else { 0 };
        if a.revision != revision
            || before.range(&a.kind, a.start, a.end) != Some((a.start, a.end))
            || after.range(&a.kind, a.start - shift, a.end - shift)
                != Some((a.start - shift, a.end - shift))
        {
            return Err("提取会改变其他局部锚点的范围".into());
        }
        plan.push(json!([a.id, "ok", a.start - shift, a.end - shift]));
    }
    for item in super::backlinks(db, id)? {
        if !item["anchor"].is_null() && !plan.iter().any(|entry| entry[0] == item["anchor"]) {
            return Err("原页有待定位的引用，请先修复".into());
        }
    }
    Ok(Value::Array(plan))
}

pub(crate) fn apply(db: &Connection, id: &str, revision: i64, plan: &Value) -> Checked<()> {
    let changes = plan.as_array().ok_or("缺少锚点计划")?;
    let mut update=db.prepare(
        "UPDATE anchors SET state=?,start=?,end=?,revision=? WHERE id=? AND note=? AND revision=? AND state='ok'"
    )?;
    for item in changes {
        let (anchor, state, start, end): (String, String, usize, usize) =
            serde_json::from_value(item.clone())?;
        let next = if state == "ok" {
            revision
        } else {
            revision - 1
        };
        if update.execute(params![state, start, end, next, anchor, id, revision - 1])? != 1 {
            return Err("锚点计划与上次修订不符".into());
        }
    }
    if db
        .prepare("SELECT 1 FROM anchors WHERE note=? AND state='ok' AND revision<>?")?
        .exists(params![id, revision])?
    {
        return Err("锚点计划不完整".into());
    }
    Ok(())
}

pub(crate) fn restore(db: &Connection, id: &str, revision: i64) -> Checked<()> {
    db.execute(
        "UPDATE anchors SET revision=? WHERE note=? AND state='ok' AND revision=?",
        params![revision, id, revision - 1],
    )?;
    Ok(())
}
