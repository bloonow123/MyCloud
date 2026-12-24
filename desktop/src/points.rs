//! A point has at most one source. Its visible links come from committed
//! Markdown, not a second editable list of relations.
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
    CREATE TABLE points(
        id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, description TEXT NOT NULL,
        note TEXT REFERENCES notes(id), anchor TEXT REFERENCES anchors(id),
        merged_into TEXT REFERENCES points(id) CHECK(merged_into IS NOT id),
        CHECK(anchor IS NULL OR note IS NOT NULL),
        CHECK(merged_into IS NULL OR note IS NULL)
    );
    CREATE UNIQUE INDEX active_point_names ON points(name) WHERE merged_into IS NULL;
    CREATE INDEX point_note ON points(note,anchor);
    CREATE TABLE point_operations(
        request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
        action TEXT NOT NULL CHECK(action IN ('put','merge')),
        point TEXT NOT NULL REFERENCES points(id), version INTEGER NOT NULL UNIQUE
    );";

pub(crate) fn parse_target(url: &str) -> Option<(&str, &str)> {
    let (from, to) = url.strip_prefix("mc:")?.split_once('/')?;
    (request_valid(from) && request_valid(to)).then_some((from, to))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    note: String,
    #[serde(deserialize_with = "Option::deserialize")]
    anchor: Option<String>,
    revision: i64,
    kind: Option<String>,
    start: Option<usize>,
    end: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    target: String,
    line: usize,
    embed: bool,
}

#[derive(Serialize)]
struct Point {
    id: String,
    name: String,
    description: String,
    binding: Option<Value>,
    references: Vec<Link>,
    visits: Value,
}

#[derive(Serialize)]
struct Snapshot {
    version: i64,
    points: Vec<Point>,
    redirects: HashMap<String, String>,
    detached: Vec<Value>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Command {
    library: String,
    request_id: String,
    base: i64,
    id: String,
    #[serde(skip_serializing)]
    release: Option<String>,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize, Serialize, PartialEq)]
struct Detaching {
    note: String,
    revision: i64,
    lines: Vec<usize>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Put {
        name: String,
        description: String,
        #[serde(deserialize_with = "Option::deserialize")]
        binding: Option<Evidence>,
        // Preserve the fingerprint of existing v10 requests without a preview.
        #[serde(skip_serializing_if = "Option::is_none")]
        detaching: Option<Detaching>,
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

// A merge rewrites earlier redirects in the same transaction. IDs in
// Markdown remain stable; resolving a redirect never requires a chain.
pub(crate) fn resolve(db: &Connection, id: &str) -> Checked<Option<String>> {
    Ok(db
        .query_row(
            "SELECT coalesce(merged_into,id) FROM points WHERE id=?",
            [id],
            |r| r.get(0),
        )
        .optional()?)
}

pub(crate) fn search(ws: &Workspace, q: &str) -> Checked<Vec<Value>> {
    let needle = q.to_lowercase();
    let mut query = ws.db.prepare(
        "SELECT p.id,p.name,p.description,p.note,p.anchor
         FROM points p WHERE p.merged_into IS NULL ORDER BY p.rowid",
    )?;
    let mut rows = query.query([])?;
    let mut hits = vec![];
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        let description: String = row.get(2)?;
        if let Some(text) = [&name, &description]
            .into_iter()
            .find(|v| v.to_lowercase().contains(&needle))
        {
            let lit = if let Some(note) = row.get::<_, Option<String>>(3)? {
                let anchor: Option<String> = row.get(4)?;
                let (_, body) = document(ws, &note)?;
                references::binding(&ws.db, &note, anchor.as_deref(), &body)?["state"] == "ok"
            } else {
                false
            };
            hits.push(json!({"id":row.get::<_,String>(0)?,"title":name,"lit":lit,
                "snippet":if *text==name{""}else{text.as_str()}}));
            if hits.len() >= 20 {
                break;
            }
        }
    }
    Ok(hits)
}

// Include each actual occurrence in the impact token. Editing a citation
// changes its page revision, not necessarily the knowledge collection version.
pub(crate) fn backlinks(db: &Connection, id: &str) -> Checked<Vec<Value>> {
    let mut impacts = vec![];
    let mut query = db.prepare(
        "SELECT p.id,p.name,p.anchor,a.start,a.state,n.revision
          FROM points p JOIN notes n ON n.id=p.note
          LEFT JOIN anchors a ON a.id=p.anchor AND a.note=p.note
          WHERE p.note=? ORDER BY p.id",
    )?;
    let mut refs = db.prepare(
        "SELECT r.note,n.revision,r.from_id,r.to_id,r.line,r.embed
           FROM point_references r JOIN notes n ON r.note=n.id
           WHERE r.from_id IN (SELECT id FROM points WHERE id=?1 OR merged_into=?1)
              OR r.to_id IN (SELECT id FROM points WHERE id=?1 OR merged_into=?1)
           ORDER BY r.note,r.line,r.rowid",
    )?;
    let mut rows = query.query([id])?;
    while let Some(row) = rows.next()? {
        let point: String = row.get(0)?;
        let links = refs
            .query_map([&point], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, bool>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        impacts.push(json!({
            "point":true,"id":point,"title":row.get::<_,String>(1)?,
            "anchor":row.get::<_,Option<String>>(2)?,"line":row.get::<_,Option<i64>>(3)?,
            "state":row.get::<_,Option<String>>(4)?,"revision":row.get::<_,i64>(5)?,
            "evidenceCount":links.len(),"evidenceHash":digest(&serde_json::to_vec(&links)?)
        }));
    }
    Ok(impacts)
}

fn covers(binding: &Value, note: &str, line: usize) -> bool {
    binding["note"] == note
        && binding["state"] == "ok"
        && binding["start"].as_u64().is_some_and(|a| a <= line as u64)
        && binding["end"].as_u64().is_some_and(|b| (line as u64) < b)
}

fn load(ws: &Workspace) -> Checked<Snapshot> {
    let db = &ws.db;
    let mut stats = discovery::point_stats(db)?;
    let mut redirects = HashMap::new();
    let mut points = vec![];
    let mut positions = HashMap::new();
    let mut bindings: HashMap<String, Vec<(usize, Option<String>)>> = HashMap::new();
    let mut stmt = db
        .prepare("SELECT id,name,description,note,anchor,merged_into FROM points ORDER BY rowid")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if let Some(target) = row.get::<_, Option<String>>(5)? {
            redirects.insert(id, target);
            continue;
        }
        let pos = points.len();
        positions.insert(id.clone(), pos);
        if let Some(note) = row.get::<_, Option<String>>(3)? {
            bindings.entry(note).or_default().push((pos, row.get(4)?));
        }
        points.push(Point {
            visits: stats.remove(&id).unwrap_or(Value::Null),
            id,
            name: row.get(1)?,
            description: row.get(2)?,
            binding: None,
            references: vec![],
        });
    }
    // Never load a document once per knowledge point. Crossed ranges are
    // independent, and the explicit from ID disambiguates their shared text.
    for (note, slots) in bindings {
        let text = document(ws, &note).map(|(_, s)| s);
        let doc = references::BindingPage::new(db, &note, text.as_deref().unwrap_or(""))?;
        for (pos, key) in slots {
            let mut binding = doc.binding(key.as_deref())?;
            if text.is_err() && binding["state"] != "deleted" {
                binding["state"] = json!("missing")
            }
            points[pos].binding = Some(binding);
        }
    }
    let mut detached = vec![];
    let mut stmt = db.prepare(
        "SELECT r.note,r.from_id,r.to_id,r.line,r.embed
        FROM point_references r JOIN notes n ON n.id=r.note WHERE n.deleted_at IS NULL
        ORDER BY r.note,r.line,r.rowid",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let note: String = row.get(0)?;
        let from: String = row.get(1)?;
        let to: String = row.get(2)?;
        let from = redirects.get(&from).unwrap_or(&from);
        let target = redirects.get(&to).unwrap_or(&to);
        let line: usize = row.get(3)?;
        let embed: bool = row.get(4)?;
        if let Some(&index) = positions.get(from)
            && positions.contains_key(target)
            && points[index]
                .binding
                .as_ref()
                .is_some_and(|b| covers(b, &note, line))
        {
            points[index].references.push(Link {
                target: target.clone(),
                line,
                embed,
            });
        } else {
            detached
                .push(json!({"note":note,"from":from,"target":target,"line":line,"embed":embed}))
        }
    }
    Ok(Snapshot {
        version: version(db)?,
        points,
        redirects,
        detached,
    })
}
fn read_source(ws: &Workspace, args: &Value, excerpt: bool) -> Checked<Value> {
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
        citation: Option<Link>,
    }
    let req: Request = serde_json::from_value(args.clone())?;
    let Request {
        id,
        note,
        anchor,
        revision,
        start: expected_start,
        end: expected_end,
        kind,
        citation,
    } = req;
    if !ws
        .db
        .prepare(
            "SELECT 1 FROM points p JOIN notes n ON n.id=p.note
         WHERE p.id=? AND p.note=? AND p.anchor IS ? AND p.merged_into IS NULL
         AND n.deleted_at IS NULL AND n.revision=?",
        )?
        .exists(params![id, note, anchor, revision])?
    {
        return Err("原文依据已变化，请刷新云图".into());
    }
    let (_, text) = document(ws, &note)?;
    let bound = references::binding(&ws.db, &note, anchor.as_deref(), &text)?;
    if bound["state"] != "ok" {
        return Err("原文依据失效或待定位".into());
    }
    if let Some(link)=citation
      && (!covers(&bound,&note,link.line) || !ws.db.prepare(
          "SELECT 1 FROM point_references r JOIN points f ON f.id=r.from_id JOIN points t ON t.id=r.to_id
           WHERE coalesce(f.merged_into,f.id)=? AND coalesce(t.merged_into,t.id)=?
           AND r.note=? AND r.line=? AND r.embed=?"
      )?.exists(params![id,link.target,note,link.line,link.embed])?)
    {return Err("引用位置已变化，请刷新云图".into());}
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

fn validate_binding(ws: &Workspace, id: &str, selected: &Evidence) -> Checked<Value> {
    let Evidence {
        note,
        anchor,
        revision,
        kind,
        start,
        end,
    } = selected;
    let db = &ws.db;
    if !valid_id(note) {
        return Err("原文页面标识无效".into());
    }
    let (current, text) = document(ws, note)?;
    if current != *revision {
        return Err("原文修订已变化，请重新选择".into());
    }
    let unchanged = db
        .prepare("SELECT 1 FROM points WHERE id=? AND note=? AND anchor IS ?")?
        .exists(params![id, note, anchor])?;
    let bound = if anchor.is_some() && !unchanged {
        // Newly collected knowledge always stores a continuous range; an
        // editorial heading only suggested its initial boundaries.
        if kind.as_deref() != Some("range") {
            return Err("请选择一处连续的原文范围".into());
        }
        references::bind(db, note, &text, &serde_json::to_value(selected)?)?
    } else {
        references::binding(db, note, anchor.as_deref(), &text)?
    };
    if !unchanged && bound["state"] != "ok" {
        return Err("原文已失效或为空，请重新选择".into());
    }
    if (anchor.is_some() || kind.is_some() || start.is_some() || end.is_some())
        && (bound["kind"] != json!(kind)
            || bound["start"] != json!(start)
            || bound["end"] != json!(end))
    {
        return Err("原文范围与预览不符，请重新选择".into());
    }
    Ok(bound)
}

// Only outgoing occurrences covered before but not after the change lose
// their lines. A note edit alone need not advance the point collection version.
fn detaching(ws: &Workspace, id: &str, next: Option<&Value>) -> Checked<Option<Detaching>> {
    let db = &ws.db;
    let old = db
        .query_row(
            "SELECT p.note,p.anchor FROM points p JOIN notes n ON n.id=p.note
             WHERE p.id=? AND n.deleted_at IS NULL",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    let Some((note, anchor)) = old else {
        return Ok(None);
    };
    if next.is_some_and(|b| b["note"] == note && b["anchor"].as_str() == anchor.as_deref()) {
        return Ok(None);
    }
    let (revision, text) = document(ws, &note)?;
    let before = references::binding(db, &note, anchor.as_deref(), &text)?;
    let mut lines = Vec::new();
    for link in references::citations(&text) {
        if covers(&before, &note, link.line)
            && !next.is_some_and(|b| covers(b, &note, link.line))
            && resolve(db, &link.from)?.as_deref() == Some(id)
            && resolve(db, &link.target)?.is_some()
        {
            lines.push(link.line);
        }
    }
    Ok((!lines.is_empty()).then_some(Detaching {
        note,
        revision,
        lines,
    }))
}

fn put(
    ws: &Workspace,
    id: &str,
    name: &str,
    description: &str,
    binding: Option<&Evidence>,
    confirmed: Option<&Detaching>,
) -> Checked<()> {
    let db = &ws.db;
    if db
        .prepare("SELECT 1 FROM points WHERE id=? AND merged_into IS NOT NULL")?
        .exists([id])?
    {
        return Err("知识点已合并".into());
    }
    let name = label(name, 120, false)?;
    let description = label(description, 500, true)?;
    if db
        .prepare("SELECT 1 FROM points WHERE name=? AND id<>? AND merged_into IS NULL")?
        .exists(params![name, id])?
    {
        return Err("已有同名知识点，请选择已有知识点或更换名称".into());
    }
    let bound = binding.map(|b| validate_binding(ws, id, b)).transpose()?;
    if detaching(ws, id, bound.as_ref())?.as_ref() != confirmed {
        return Err("引用影响已变化，请重新打开知识点核对原文范围".into());
    }
    db.execute(
        "INSERT INTO points(id,name,description,note,anchor) VALUES(?,?,?,?,?)
         ON CONFLICT(id) DO UPDATE SET name=excluded.name,description=excluded.description,
             note=excluded.note,anchor=excluded.anchor",
        params![
            id,
            name,
            description,
            binding.map(|b| &b.note),
            binding.and_then(|b| b.anchor.as_ref())
        ],
    )?;
    Ok(())
}

fn preview(ws: &Workspace, id: &str, target: &str) -> Checked<Value> {
    if id == target || !request_valid(id) || !request_valid(target) {
        return Err("请选择不同的知识点合并".into());
    }
    references::verify_projection(&ws.db)?;
    let list = load(ws)?;
    let old = list
        .points
        .iter()
        .find(|p| p.id == id)
        .ok_or("知识点不存在或已合并")?;
    let keep = list
        .points
        .iter()
        .find(|p| p.id == target)
        .ok_or("保留的知识点不存在或已合并")?;
    let mut incoming = vec![];
    for p in &list.points {
        for link in &p.references {
            if link.target == id {
                incoming.push((&p.id, &p.binding, link))
            }
        }
    }
    let binding = keep.binding.as_ref().or(old.binding.as_ref());
    let description = if keep.description.is_empty() {
        &old.description
    } else {
        &keep.description
    };
    let dropped = old.binding.is_some() && keep.binding.is_some() && old.binding != keep.binding;
    let mut info = json!({"id":id,"target":target,"version":list.version,
          "incoming":incoming.len(),"outgoing":old.references.len(),
          "binding":binding,"description":description,"droppedBinding":dropped});
    // Visits do not affect a merge decision. A changed range or reference
    // does, even though it need not advance the collection version.
    let token = digest(&serde_json::to_vec(&(
        &ws.id,
        ws.tree_version()?,
        &info,
        &incoming,
        &old.binding,
        &old.references,
        &keep.binding,
        &keep.references,
        &list.detached,
    ))?);
    info["token"] = json!(token);
    Ok(info)
}

fn apply(ws: &Workspace, request: &Command, hash: &str) -> Checked<Value> {
    let db = &ws.db;
    if version(db)? != request.base {
        return Err("知识点已有新版本，请重新核对".into());
    }
    let (action, point) = match &request.action {
        Action::Put {
            name,
            description,
            binding,
            detaching,
        } => {
            put(
                ws,
                &request.id,
                name,
                description,
                binding.as_ref(),
                detaching.as_ref(),
            )?;
            ("put", &request.id)
        }
        Action::Merge { target, token } => {
            let source = &request.id;
            let info = preview(ws, source, target)?;
            if info["token"] != *token {
                return Err("合并影响已变化，请重新核对".into());
            }
            // Keep one binding, never rewrite a user's Markdown. Source
            // occurrences outside that binding become explicitly detached.
            db.execute(
                "UPDATE points SET description=?,note=?,anchor=? WHERE id=?",
                params![
                    info["description"].as_str(),
                    info["binding"]["note"].as_str(),
                    info["binding"]["anchor"].as_str(),
                    target
                ],
            )?;
            discovery::merge_visits(db, source, target)?;
            db.execute(
                "UPDATE points SET merged_into=?,note=NULL,anchor=NULL WHERE id=? OR merged_into=?",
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
    if let Some(release) = &request.release {
        db.execute(
            "DELETE FROM point_operations WHERE request=? AND version<=?",
            params![release, request.base],
        )?;
    }
    Ok(json!({"id":point,"requestId":request.request_id,"version":version,"action":action}))
}

fn receipt(db: &Connection, request: &Command, hash: &str) -> Checked<Option<Value>> {
    if db.prepare("SELECT 1 FROM note_operations WHERE request=?1 UNION ALL SELECT 1 FROM tree_operations WHERE request=?1")?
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
    let hash = digest(&serde_json::to_vec(&request)?);
    if let Some(found) = receipt(&ws.db, &request, &hash)? {
        return Ok(found);
    }
    if lookup {
        if version(&ws.db)? != request.base {
            return Err("查无凭据且知识点版本已变化，请核对，不能重试".into());
        }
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
        "points.list" => Ok(serde_json::to_value(load(ws)?)?),
        "points.excerpt" | "points.read" => read_source(ws, args, op == "points.excerpt"),
        "points.preview" => Ok(preview(
            ws,
            args["id"].as_str().ok_or("缺少原知识点")?,
            args["target"].as_str().ok_or("缺少目标点")?,
        )?),
        "points.change" => change(ws, args, false),
        "points.lookup" => {
            ws.reconnect()?;
            ws.recover()?;
            change(ws, args, true)
        }
        _ => Err("未知知识点操作".into()),
    }
}
