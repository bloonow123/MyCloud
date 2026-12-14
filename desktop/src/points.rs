//! Knowledge points own judgments and citations, not a second copy of the original text.
use crate::{
    discovery,
    files::{Checked, digest, valid_id},
    references,
    store::{describe, document, request_valid},
    workspace::Workspace,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

#[cfg(test)]
#[path = "points_tests.rs"]
mod tests;

pub(crate) const SCHEMA: &str = "
    ALTER TABLE library ADD COLUMN point_version INTEGER NOT NULL DEFAULT 1 CHECK(point_version>0);
    CREATE TABLE points(
        id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, question TEXT NOT NULL,
        lit INTEGER NOT NULL CHECK(lit IN (0,1)), home TEXT REFERENCES notes(id),
        merged_into TEXT REFERENCES points(id) CHECK(merged_into IS NOT id)
    );
    CREATE UNIQUE INDEX active_point_names ON points(name) WHERE merged_into IS NULL;
    CREATE INDEX point_home ON points(home);
    CREATE TABLE point_aliases(
        point TEXT NOT NULL REFERENCES points(id), alias TEXT NOT NULL,
        PRIMARY KEY(point,alias)
    );
    CREATE TABLE point_bindings(
        point TEXT NOT NULL REFERENCES points(id), note TEXT NOT NULL REFERENCES notes(id),
        anchor TEXT REFERENCES anchors(id)
    );
    CREATE UNIQUE INDEX binding_identity ON point_bindings(point,note,ifnull(anchor,''));
    CREATE INDEX bound_source ON point_bindings(note,anchor);
    CREATE TABLE point_references(
        source TEXT NOT NULL REFERENCES points(id), target TEXT NOT NULL REFERENCES points(id),
        context TEXT NOT NULL, note TEXT REFERENCES notes(id), anchor TEXT REFERENCES anchors(id),
        CHECK(note IS NOT NULL OR anchor IS NULL)
    );
    CREATE UNIQUE INDEX citation_identity
        ON point_references(source,target,context,ifnull(note,''),ifnull(anchor,''));
    CREATE INDEX cited_source ON point_references(note,anchor);
    CREATE INDEX cited_point ON point_references(target);
    CREATE TABLE point_operations(
        request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
        action TEXT NOT NULL CHECK(action IN ('put','merge')),
        point TEXT NOT NULL REFERENCES points(id), version INTEGER NOT NULL UNIQUE
    );";

const LIMIT: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    note: String,
    #[serde(deserialize_with = "Option::deserialize")]
    anchor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    target: String,
    context: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<Source>,
}

#[derive(Serialize, Clone)]
struct Point {
    id: String,
    name: String,
    question: String,
    lit: bool,
    home: Option<String>,
    aliases: Vec<String>,
    bindings: Vec<Value>,
    references: Vec<Link>,
    visits: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Command {
    library: String,
    request_id: String,
    base: i64,
    id: String,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Put {
        name: String,
        question: String,
        lit: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        home: Option<String>,
        aliases: Vec<String>,
        bindings: Vec<Value>,
        references: Vec<Link>,
    },
    Merge {
        target: String,
        token: String,
    },
}

fn version(db: &Connection) -> Checked<i64> {
    Ok(db.query_row(
        "SELECT point_version FROM library WHERE singleton=1",
        [],
        |r| r.get(0),
    )?)
}

pub(crate) fn exists(db: &Connection, id: &str) -> Checked<bool> {
    Ok(db
        .prepare("SELECT 1 FROM points WHERE id=? AND merged_into IS NULL")?
        .exists([id])?)
}

// Global search need not load the graph or any source files.
pub(crate) fn search(ws: &Workspace, q: &str) -> Checked<Vec<Value>> {
    let needle = q.trim().to_lowercase();
    let mut query = ws.db.prepare(
        "SELECT p.id,p.name,p.question,p.lit,a.alias FROM points p
         LEFT JOIN point_aliases a ON a.point=p.id WHERE p.merged_into IS NULL ORDER BY p.rowid",
    )?;
    let mut rows = query.query([])?;
    let mut hits = vec![];
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if hits.last().is_some_and(|v: &Value| v["id"] == id) {
            continue;
        }
        let name: String = row.get(1)?;
        let question: String = row.get(2)?;
        let alias: Option<String> = row.get(4)?;
        if let Some(text) = [Some(&name), Some(&question), alias.as_ref()]
            .into_iter()
            .flatten()
            .find(|value| value.to_lowercase().contains(&needle))
        {
            hits.push(json!({"id":id,"title":name,"lit":row.get::<_,bool>(3)?,
                "snippet":if *text==name {""} else {text}}));
            if hits.len() >= 20 {
                break;
            }
        }
    }
    Ok(hits)
}

// Binding and classification use different semantics when a page is removed.
// Include the explanation digest so a changed citation invalidates an old preview.
pub(crate) fn backlinks(db: &Connection, id: &str) -> Checked<Vec<Value>> {
    type PointAnchor = (String, Option<String>);
    let mut citations: HashMap<PointAnchor, Vec<(String, String)>> = HashMap::new();
    let mut links = db.prepare(
        "SELECT source,anchor,target,context FROM point_references WHERE note=?
         ORDER BY source,anchor,target,context",
    )?;
    let mut rows = links.query([id])?;
    while let Some(row) = rows.next()? {
        citations
            .entry((row.get(0)?, row.get(1)?))
            .or_default()
            .push((row.get(2)?, row.get(3)?));
    }
    let mut query = db.prepare(
        "SELECT p.id,p.name,p.lit,b.anchor,a.start,a.state,n.revision
         FROM point_bindings b JOIN points p ON p.id=b.point JOIN notes n ON n.id=b.note
         LEFT JOIN anchors a ON a.id=b.anchor AND a.note=b.note
         WHERE b.note=? AND p.merged_into IS NULL ORDER BY p.id,b.anchor",
    )?;
    let mut rows = query.query([id])?;
    let mut impact = vec![];
    while let Some(row) = rows.next()? {
        let point: String = row.get(0)?;
        let anchor: Option<String> = row.get(3)?;
        let mut item = json!({
            "point":true,"id":point,"title":row.get::<_,String>(1)?,"lit":row.get::<_,bool>(2)?,
            "anchor":anchor,"line":row.get::<_,Option<i64>>(4)?,
            "state":row.get::<_,Option<String>>(5)?,"revision":row.get::<_,i64>(6)?
        });
        if let Some(refs) = citations.get(&(point, anchor)) {
            item["evidenceCount"] = json!(refs.len());
            item["evidenceHash"] = json!(digest(&serde_json::to_vec(refs)?));
        }
        impact.push(item);
    }
    let mut homes =
        db.prepare("SELECT id,name FROM points WHERE home=? AND merged_into IS NULL ORDER BY id")?;
    let mut rows = homes.query([id])?;
    while let Some(row) = rows.next()? {
        impact.push(
            json!({"point":true,"home":true,"id":row.get::<_,String>(0)?,
            "title":row.get::<_,String>(1)?,"anchor":null}),
        );
    }
    Ok(impact)
}

// Read one document at a time even for a large graph. Resolve identical
// bindings once, then return each point's sources in the author's order.
fn load(ws: &Workspace, pair: Option<(&str, &str)>) -> Checked<Vec<Point>> {
    let db = &ws.db;
    let filter = pair
        .map(|(a, b)| [Some(a), Some(b)])
        .unwrap_or([None, None]);
    let mut stats = if pair.is_none() {
        discovery::point_stats(db)?
    } else {
        HashMap::new()
    };
    let mut points = vec![];
    let mut positions = HashMap::new();
    let mut stmt = db.prepare(
        "SELECT id,name,question,lit,home FROM points
         WHERE merged_into IS NULL AND (?1 IS NULL OR id IN (?1,?2)) ORDER BY rowid",
    )?;
    let mut rows = stmt.query(filter)?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        positions.insert(id.clone(), points.len());
        points.push(Point {
            visits: stats.remove(&id).unwrap_or(Value::Null),
            id,
            name: row.get(1)?,
            question: row.get(2)?,
            lit: row.get(3)?,
            home: row.get(4)?,
            aliases: vec![],
            bindings: vec![],
            references: vec![],
        });
    }
    let index = |id: String| positions.get(&id).copied().ok_or("知识点关系不完整");
    let mut stmt = db.prepare(
        "SELECT point,alias FROM point_aliases WHERE ?1 IS NULL OR point IN (?1,?2) ORDER BY rowid",
    )?;
    let mut rows = stmt.query(filter)?;
    while let Some(row) = rows.next()? {
        points[index(row.get(0)?)?].aliases.push(row.get(1)?);
    }
    let mut stmt = db.prepare(
        "SELECT source,target,context,note,anchor FROM point_references
         WHERE ?1 IS NULL OR source IN (?1,?2) ORDER BY rowid",
    )?;
    let mut rows = stmt.query(filter)?;
    while let Some(row) = rows.next()? {
        let note: Option<String> = row.get(3)?;
        let anchor = row.get(4)?;
        points[index(row.get(0)?)?].references.push(Link {
            target: row.get(1)?,
            context: row.get(2)?,
            evidence: note.map(|note| Source { note, anchor }),
        });
    }
    let mut stmt = db.prepare(
        "SELECT b.point,b.note,b.anchor,n.deleted_at IS NOT NULL FROM point_bindings b
         JOIN notes n ON n.id=b.note WHERE ?1 IS NULL OR b.point IN (?1,?2) ORDER BY b.rowid",
    )?;
    let mut rows = stmt.query(filter)?;
    struct Sources {
        deleted: bool,
        slots: Vec<(usize, usize, Option<String>)>,
    }
    let mut bindings: HashMap<String, Sources> = HashMap::new();
    while let Some(row) = rows.next()? {
        let pos = index(row.get(0)?)?;
        let slot = points[pos].bindings.len();
        points[pos].bindings.push(Value::Null);
        let deleted = row.get(3)?;
        bindings
            .entry(row.get(1)?)
            .or_insert_with(|| Sources {
                deleted,
                slots: vec![],
            })
            .slots
            .push((pos, slot, row.get(2)?));
    }
    for (note, Sources { deleted, slots }) in bindings {
        // Preserve the owner's judgment if the file no longer matches its digest;
        // show the point but do not advertise its evidence as readable.
        let text = if deleted {
            None
        } else {
            document(ws, &note).ok().map(|(_, s)| s)
        };
        let mut resolved = HashMap::new();
        for (idx, slot, anchor) in slots {
            let item = match resolved.entry(anchor) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let mut item = references::binding(
                        db,
                        &note,
                        entry.key().as_deref(),
                        text.as_deref().unwrap_or(""),
                    )?;
                    if !deleted && text.is_none() {
                        item["state"] = json!("missing")
                    }
                    entry.insert(item)
                }
            };
            points[idx].bindings[slot] = item.clone();
        }
    }
    Ok(points)
}

fn read_source(ws: &Workspace, args: &Value, excerpt: bool) -> Checked<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Citation {
        target: String,
        context: String,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        id: String,
        note: String,
        #[serde(deserialize_with = "Option::deserialize")]
        anchor: Option<String>,
        revision: i64,
        start: Option<usize>,
        end: Option<usize>,
        kind: Option<String>,
        citation: Option<Citation>,
    }
    let Request {
        id,
        note,
        anchor,
        revision,
        start: expected_start,
        end: expected_end,
        kind,
        citation,
    } = serde_json::from_value(args.clone())?;
    if !ws.db.prepare(
        "SELECT 1 FROM point_bindings b JOIN points p ON p.id=b.point JOIN notes n ON n.id=b.note
         WHERE b.point=? AND b.note=? AND b.anchor IS ? AND p.merged_into IS NULL
         AND n.deleted_at IS NULL AND n.revision=?"
    )?.exists(params![id,note,anchor,revision])? {
        return Err("原文依据已变化，请刷新云图".into());
    }
    if let Some(link)=citation
        && !ws.db.prepare(
            "SELECT 1 FROM point_references WHERE source=? AND target=? AND context=? AND note=? AND anchor IS ?"
        )?.exists(params![id,link.target,link.context,note,anchor])?
    {
        return Err("引用出处已变化，请刷新云图".into());
    }
    let (_, text) = document(ws, &note)?;
    let bound = references::binding(&ws.db, &note, anchor.as_deref(), &text)?;
    if bound["state"] != "ok" {
        return Err("原文依据失效或待定位".into());
    }
    let start = bound["start"].as_u64().ok_or("原文范围无效")? as usize;
    let end = bound["end"].as_u64().ok_or("原文范围无效")? as usize;
    if !excerpt {
        // Repositioning a broken anchor need not change the source revision.
        if expected_start != Some(start)
            || expected_end != Some(end)
            || bound["kind"].as_str() != kind.as_deref()
        {
            return Err("原文范围已变化，请刷新云图".into());
        }
        return Ok(bound);
    }
    let lf = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = lf
        .split('\n')
        .enumerate()
        .take(end)
        .skip(start)
        .skip_while(|(_, s)| s.trim().is_empty())
        .peekable();
    let first = lines.peek().ok_or("原文为空")?.0;
    let raw = lines.take(6).map(|(_, s)| s).collect::<Vec<_>>().join("\n");
    let text: String = raw.chars().take(500).collect();
    let truncated = first > start || end > first + 6 || raw.len() > text.len();
    Ok(
        json!({"id":id,"note":note,"revision":revision,"anchor":anchor,
        "start":start,"end":end,"text":text,"truncated":truncated}),
    )
}

fn label(value: &str, limit: usize, optional: bool) -> Checked<String> {
    let text = value.trim();
    if !optional && text.is_empty()
        || text.chars().count() > limit
        || value.chars().any(char::is_control)
    {
        return Err(format!("请填写单行可显示文字，最多 {limit} 字").into());
    }
    Ok(text.to_owned())
}

fn location(item: &Value) -> Checked<Source> {
    let note = item["note"].as_str().ok_or("依据页面无效")?;
    let anchor: Option<String> =
        serde_json::from_value(item.get("anchor").ok_or("缺少依据范围")?.clone())?;
    if !valid_id(note)
        || anchor.as_ref().is_some_and(|s| {
            s.len() != 32 || !s.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f'))
        })
    {
        return Err("依据标识无效".into());
    }
    Ok(Source {
        note: note.to_string(),
        anchor,
    })
}

fn previous(ws: &Workspace, id: &str) -> Checked<Option<Point>> {
    if !request_valid(id) {
        return Err("知识点标识无效".into());
    }
    let old = load(ws, Some((id, id)))?.pop();
    if old.is_none()
        && ws
            .db
            .prepare("SELECT 1 FROM points WHERE id=?")?
            .exists([id])?
    {
        return Err("知识点已合并".into());
    }
    Ok(old)
}

fn put(ws: &Workspace, request: &Command) -> Checked<Point> {
    let Action::Put {
        name,
        question,
        lit,
        home,
        aliases,
        bindings,
        references,
    } = &request.action
    else {
        unreachable!()
    };
    let db = &ws.db;
    let id = &request.id;
    let old = previous(ws, id)?;
    if [aliases.len(), bindings.len(), references.len()]
        .into_iter()
        .any(|n| n > LIMIT)
    {
        return Err("每项列表最多 128 条".into());
    }
    let name = label(name, 120, false)?;
    if db
        .prepare("SELECT 1 FROM points WHERE name=? AND id<>? AND merged_into IS NULL")?
        .exists(params![name, id])?
    {
        return Err("已有同名知识点".into());
    }
    if let Some(home) = home
        && old.as_ref().and_then(|p| p.home.as_ref()) != Some(home)
        && !db
            .prepare("SELECT 1 FROM notes WHERE id=? AND deleted_at IS NULL")?
            .exists([home])?
    {
        return Err("归属页面已不可用，请重新选择".into());
    }
    let mut point = Point {
        id: id.to_owned(),
        name,
        question: label(question, 500, true)?,
        lit: *lit,
        home: home.clone(),
        aliases: vec![],
        bindings: vec![],
        references: vec![],
        visits: Value::Null,
    };
    for alias in aliases {
        let alias = label(alias, 500, false)?;
        if alias != point.name && !point.aliases.contains(&alias) {
            point.aliases.push(alias)
        }
    }
    let old_keys = old
        .iter()
        .flat_map(|p| &p.bindings)
        .map(location)
        .collect::<Checked<Vec<_>>>()?;
    let mut valid = HashMap::new();
    for arg in bindings {
        let key = location(arg)?;
        let (revision, deleted): (i64, bool) = db.query_row(
            "SELECT revision,deleted_at IS NOT NULL FROM notes WHERE id=?",
            [&key.note],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if arg["revision"] != revision || valid.contains_key(&key) {
            return Err("依据重复或已变化，请核对原文".into());
        }
        let old_binding = old_keys.contains(&key);
        let text = if deleted {
            String::new()
        } else {
            document(ws, &key.note)?.1
        };
        // A provisional anchor belongs to this write transaction. A later invalid
        // reference or stale merge must roll it back with the rest of the edit.
        let count = arg.as_object().ok_or("依据格式无效")?.len();
        let bound = if count == 6
            && key.anchor.is_some()
            && arg.get("kind").is_some()
            && arg.get("start").is_some()
            && arg.get("end").is_some()
            && !deleted
            && !old_binding
        {
            let registered = references::bind(db, &key.note, &text, arg)?;
            if registered["start"] != arg["start"] || registered["end"] != arg["end"] {
                return Err("依据范围与预览不符，请重新选择".into());
            }
            registered
        } else if count == 3 {
            references::binding(db, &key.note, key.anchor.as_deref(), &text)?
        } else {
            return Err("依据范围格式无效".into());
        };
        let ok = bound["state"] == "ok";
        if !ok && !old_binding {
            return Err("依据已失效或为空，请重新选择".into());
        }
        valid.insert(key, ok);
        point.bindings.push(bound);
    }
    let unchanged = old.as_ref().is_some_and(|p| p.lit)
        && !old_keys.is_empty()
        && valid.len() == old_keys.len()
        && old_keys.iter().all(|k| valid.contains_key(k));
    if *lit && !unchanged && !valid.values().any(|ok| *ok) {
        return Err("点亮需要至少一处有效的原文依据".into());
    }
    for link in references {
        let mut link = link.clone();
        link.context = label(&link.context, 500, false)?;
        if !exists(db, &link.target)? {
            return Err("引用目标不存在或已合并".into());
        }
        let kept = old.as_ref().is_some_and(|p| p.references.contains(&link));
        if link.target == *id && !kept {
            return Err("不能新增对自身的引用".into());
        }
        if let Some(key) = &link.evidence {
            let ok = valid.get(key).ok_or("引用出处必须属于当前点的原文依据")?;
            if !ok && !kept {
                return Err("引用出处已失效，请重新选择".into());
            }
        }
        if !point.references.contains(&link) {
            point.references.push(link)
        }
    }
    Ok(point)
}

fn replace(db: &Connection, p: &Point) -> Checked<()> {
    db.execute(
        "INSERT INTO points(id,name,question,lit,home) VALUES(?,?,?,?,?)
         ON CONFLICT(id) DO UPDATE SET name=excluded.name,question=excluded.question,
         lit=excluded.lit,home=excluded.home",
        params![p.id, p.name, p.question, p.lit, p.home],
    )?;
    clear(db, &p.id)?;
    for alias in &p.aliases {
        db.execute(
            "INSERT INTO point_aliases(point,alias) VALUES(?,?)",
            params![p.id, alias],
        )?;
    }
    for b in &p.bindings {
        let Source { note, anchor } = location(b)?;
        db.execute(
            "INSERT INTO point_bindings(point,note,anchor) VALUES(?,?,?)",
            params![p.id, note, anchor],
        )?;
    }
    for r in &p.references {
        db.execute(
            "INSERT INTO point_references(source,target,context,note,anchor) VALUES(?,?,?,?,?)",
            params![
                p.id,
                r.target,
                r.context,
                r.evidence.as_ref().map(|s| &s.note),
                r.evidence.as_ref().and_then(|s| s.anchor.as_ref())
            ],
        )?;
    }
    Ok(())
}

fn clear(db: &Connection, id: &str) -> Checked<()> {
    db.execute("DELETE FROM point_references WHERE source=?", [id])?;
    db.execute("DELETE FROM point_bindings WHERE point=?", [id])?;
    db.execute("DELETE FROM point_aliases WHERE point=?", [id])?;
    Ok(())
}

fn preview(ws: &Workspace, id: &str, target: &str) -> Checked<(Value, Point)> {
    if id == target || !request_valid(id) || !request_valid(target) {
        return Err("请选择不同的知识点合并".into());
    }
    let pair = load(ws, Some((id, target)))?;
    let old = pair
        .iter()
        .find(|p| p.id == id)
        .ok_or("原知识点不存在或已合并")?;
    let mut keep = pair
        .iter()
        .find(|p| p.id == target)
        .ok_or("目标不存在或已合并")?
        .clone();
    let mut aliases = vec![];
    for alias in keep
        .aliases
        .iter()
        .chain([&old.name, &old.question])
        .chain(&old.aliases)
    {
        if !alias.is_empty() && alias != &keep.name && !aliases.contains(alias) {
            aliases.push(alias.clone())
        }
    }
    keep.aliases = aliases;
    if keep.home.is_none() {
        keep.home = old.home.clone()
    }
    for binding in &old.bindings {
        if !keep.bindings.contains(binding) {
            keep.bindings.push(binding.clone())
        }
    }
    let mut collapsed = vec![];
    let mut links = vec![];
    for point in [&keep, old] {
        for link in &point.references {
            let mut link = link.clone();
            if link.target == id || link.target == target {
                if link.target != point.id {
                    collapsed.push(link.context.clone())
                }
                link.target = target.to_owned();
            }
            if !links.contains(&link) {
                links.push(link)
            }
        }
    }
    keep.references = links;
    if [
        keep.aliases.len(),
        keep.bindings.len(),
        keep.references.len(),
    ]
    .into_iter()
    .any(|n| n > LIMIT)
    {
        return Err("合并后单项列表超过 128 条，请先整理".into());
    }
    let incoming: i64 = ws.db.query_row(
        "SELECT count(*) FROM point_references WHERE target=?",
        [id],
        |r| r.get(0),
    )?;
    let mut info = json!({"id":id,"target":target,"home":keep.home,"aliases":keep.aliases,
        "version":version(&ws.db)?,"bindings":keep.bindings.len(),"incoming":incoming,
        "outgoing":old.references.len(),"collapsed":collapsed});
    // Page edits, tree moves and anchor repairs are independent of point_version.
    // Access heartbeats are not part of an author's merge decision.
    info["token"] = json!(digest(&serde_json::to_vec(&(
        &ws.id,
        &info,
        &pair,
        ws.tree_version()?
    ))?));
    Ok((info, keep))
}

fn apply(ws: &Workspace, request: &Command, hash: &str) -> Checked<Value> {
    let db = &ws.db;
    if version(db)? != request.base {
        return Err("知识点已有新版本，请重新核对".into());
    }
    let (action, point) = match &request.action {
        Action::Put { .. } => {
            let point = put(ws, request)?;
            replace(db, &point)?;
            ("put", &request.id)
        }
        Action::Merge { target, token } => {
            let source = &request.id;
            let (info, keep) = preview(ws, source, target)?;
            if info["token"] != *token {
                return Err("合并影响已变化，请重新核对".into());
            }
            clear(db, source)?;
            replace(db, &keep)?;
            db.execute("INSERT INTO point_references(source,target,context,note,anchor)
                        SELECT source,?,context,note,anchor FROM point_references WHERE target=?
                        ON CONFLICT(source,target,context,ifnull(note,''),ifnull(anchor,'')) DO NOTHING",
                        params![target,source])?;
            db.execute("DELETE FROM point_references WHERE target=?", [source])?;
            discovery::merge_visits(db, source, target)?;
            db.execute(
                "UPDATE points SET merged_into=? WHERE id=? OR merged_into=?",
                params![target, source, source],
            )?;
            ("merge", target)
        }
    };
    let version = request.base + 1;
    db.execute(
        "UPDATE library SET point_version=? WHERE singleton=1",
        [version],
    )?;
    db.execute(
        "INSERT INTO point_operations(request,fingerprint,action,point,version) VALUES(?,?,?,?,?)",
        params![request.request_id, hash, action, point, version],
    )?;
    Ok(json!({"id":point,"requestId":request.request_id,"version":version,"action":action}))
}

fn receipt(db: &Connection, request: &Command, hash: &str) -> Checked<Option<Value>> {
    if db.prepare("SELECT 1 FROM operations WHERE request=?1 UNION ALL SELECT 1 FROM tree_operations WHERE request=?1")?
        .exists([&request.request_id])? {
        return Err("此标识已用于笔记或页面树变更".into());
    }
    let found = db
        .query_row(
            "SELECT fingerprint,point,version,action FROM point_operations WHERE request=?",
            [&request.request_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((fingerprint, id, version, action)) = found else {
        return Ok(None);
    };
    let (expected_id, expected_action) = match &request.action {
        Action::Put { .. } => (&request.id, "put"),
        Action::Merge { target, .. } => (target, "merge"),
    };
    if hash != fingerprint
        || id != *expected_id
        || version != request.base + 1
        || action != expected_action
    {
        return Err("知识点凭据与原操作不一致".into());
    }
    Ok(Some(
        json!({"id":id,"version":version,"requestId":request.request_id,"action":action}),
    ))
}

fn change(ws: &Workspace, args: &Value, lookup: bool) -> Checked<Value> {
    let request: Command =
        serde_json::from_value(args.clone()).map_err(|_| "知识点变更格式无效")?;
    if request.library != ws.id
        || !request_valid(&request.request_id)
        || !request_valid(&request.id)
        || !(1..9_007_199_254_740_991).contains(&request.base)
    {
        return Err("知识库、知识点或操作标识无效".into());
    }
    let hash = digest(&serde_json::to_vec(args)?);
    if let Some(found) = receipt(&ws.db, &request, &hash)? {
        return Ok(found);
    }
    if lookup {
        return Ok(json!({"found":false}));
    }
    let tx = ws.db.unchecked_transaction()?;
    let result = match apply(ws, &request, &hash) {
        Ok(receipt) => receipt,
        Err(error) => {
            tx.rollback()?;
            return Ok(json!({"rejected":describe(error)}));
        }
    };
    // A commit error is ambiguous: the client must check the original receipt.
    tx.commit()?;
    Ok(result)
}

pub(crate) fn query(ws: &mut Workspace, op: &str, args: &Value) -> Checked<Value> {
    match op {
        "points.list" => Ok(json!({"version":version(&ws.db)?,"points":load(ws,None)?})),
        "points.excerpt" | "points.read" => read_source(ws, args, op == "points.excerpt"),
        "points.preview" => Ok(preview(
            ws,
            args["id"].as_str().ok_or("缺少原知识点")?,
            args["target"].as_str().ok_or("缺少目标点")?,
        )?
        .0),
        "points.change" => change(ws, args, false),
        "points.lookup" => {
            ws.reconnect()?;
            ws.recover()?;
            change(ws, args, true)
        }
        _ => Err("未知知识点操作".into()),
    }
}
