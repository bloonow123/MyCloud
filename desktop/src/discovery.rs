//! Derived, per-open-library text index. It never shares a transaction with a save.
use crate::{Desktop, files::Checked, points, store, workspace::Workspace};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) const SCHEMA:&str="
    CREATE TABLE visits(kind TEXT NOT NULL, subject TEXT NOT NULL, day INTEGER NOT NULL,
      first_ms INTEGER NOT NULL, last_ms INTEGER NOT NULL, entries INTEGER NOT NULL, duration_ms INTEGER NOT NULL,
      PRIMARY KEY(kind,subject,day));
    CREATE TABLE visit_sources(source TEXT PRIMARY KEY, seq INTEGER NOT NULL, updated INTEGER NOT NULL);";

pub(crate) fn merge_visits(db: &Connection, from: &str, to: &str) -> Checked<()> {
    db.execute(
        "INSERT INTO visits SELECT 'point',?1,day,first_ms,last_ms,entries,duration_ms
        FROM visits WHERE kind='point' AND subject=?2 ON CONFLICT(kind,subject,day) DO UPDATE SET
        first_ms=min(first_ms,excluded.first_ms),last_ms=max(last_ms,excluded.last_ms),
        entries=entries+excluded.entries,duration_ms=duration_ms+excluded.duration_ms",
        [to, from],
    )?;
    db.execute(
        "DELETE FROM visits WHERE kind='point' AND subject=?",
        [from],
    )?;
    Ok(())
}

fn summary(db: &Connection, kind: &str) -> Checked<Vec<(String, Value)>> {
    let mut stmt=db.prepare(
        "SELECT subject, strftime('%Y-%m-%d %H:%M:%f', min(first_ms)/1000.0,'unixepoch','+8 hours'),
         strftime('%Y-%m-%d %H:%M:%f', max(last_ms)/1000.0,'unixepoch','+8 hours'),
         sum(entries), sum(duration_ms)/1000.0, n.title FROM visits v
         LEFT JOIN notes n ON n.id=v.subject AND n.deleted_at IS NULL
         WHERE kind=?1 AND (?1='point' OR n.id IS NOT NULL)
         GROUP BY subject ORDER BY max(last_ms) DESC LIMIT CASE WHEN ?1='page' THEN 30 ELSE -1 END")?;
    let mut out = Vec::new();
    let mut rows = stmt.query([kind])?;
    while let Some(r) = rows.next()? {
        let id: String = r.get(0)?;
        let mut stats = json!({"firstAt":r.get::<_,String>(1)?,"lastAt":r.get::<_,String>(2)?,
            "count":r.get::<_,i64>(3)?,"seconds":r.get::<_,f64>(4)?});
        if kind == "page" {
            stats["id"] = json!(id);
            stats["title"] = json!(r.get::<_, String>(5)?);
        }
        out.push((id, stats));
    }
    Ok(out)
}
pub(crate) fn point_stats(db: &Connection) -> Checked<HashMap<String, Value>> {
    Ok(summary(db, "point")?.into_iter().collect())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Visit {
    id: String,
    kind: Option<String>,
    source: String,
    sequence: i64,
    elapsed_ms: i64,
}

pub(crate) fn visit(ws: &mut Workspace, op: &str, args: &Value) -> Checked<Value> {
    if op == "recent" {
        let results: Vec<_> = summary(&ws.db, "page")?
            .into_iter()
            .map(|(_, v)| v)
            .collect();
        return Ok(json!({"results":results}));
    }
    let event: Visit = serde_json::from_value(args.clone())?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
    record(&mut ws.db, event, now)?;
    Ok(json!({}))
}

fn record(db: &mut Connection, event: Visit, end: i64) -> Checked<()> {
    let kind = event.kind.as_deref().unwrap_or("page");
    let id = &event.id;
    if !store::request_valid(&event.source)
        || !(1..=60_000).contains(&event.elapsed_ms)
        || event.sequence < 1
    {
        return Err("访问区间无效".into());
    }
    let tx = db.transaction()?;
    match kind {
        "page"
            if tx
                .prepare("SELECT 1 FROM notes WHERE id=? AND deleted_at IS NULL")?
                .exists([id])? => {}
        "point" if points::exists(&tx, id)? => {}
        _ => return Err("访问对象不可用".into()),
    }
    if tx.execute(
        "INSERT INTO visit_sources VALUES(?,?,?) ON CONFLICT(source)
        DO UPDATE SET seq=excluded.seq, updated=excluded.updated WHERE excluded.seq>seq",
        params![event.source, event.sequence, end],
    )? == 0
    {
        return Ok(());
    }
    tx.execute(
        "DELETE FROM visit_sources WHERE updated<?",
        [end - 43_200_000],
    )?;
    let last: Option<i64> = tx.query_row(
        "SELECT max(last_ms) FROM visits WHERE kind=? AND subject=?",
        [kind, id],
        |r| r.get(0),
    )?;
    let mut start = (end - event.elapsed_ms).max(last.unwrap_or(0));
    let mut count = i64::from(last.is_none_or(|last| start - last >= 300_000));
    while start < end {
        let day = (start + 28_800_000) / 86_400_000;
        let stop = end.min((day + 1) * 86_400_000 - 28_800_000);
        tx.execute("INSERT INTO visits VALUES(?,?,?,?,?,?,?) ON CONFLICT(kind,subject,day) DO UPDATE SET
            last_ms=excluded.last_ms,entries=entries+excluded.entries,duration_ms=duration_ms+excluded.duration_ms",
            params![kind,id,day,start,stop,count,stop-start])?;
        start = stop;
        count = 0;
    }
    tx.commit()?;
    Ok(())
}

pub(crate) type Index = Arc<Mutex<Option<Connection>>>;

fn build() -> Checked<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE indexed(note TEXT PRIMARY KEY,revision INTEGER NOT NULL,first_id INTEGER NOT NULL,last_id INTEGER NOT NULL);
        CREATE VIRTUAL TABLE sections USING fts5(note UNINDEXED, line UNINDEXED, heading UNINDEXED, body, tokenize='trigram');")?;
    Ok(db)
}

fn refresh(
    db: &mut Connection,
    pages: &[store::Page],
    mut read: impl FnMut(&str, i64) -> Checked<String>,
) -> Checked<()> {
    let tx = db.transaction()?;
    let mut old = tx
        .prepare("SELECT note,revision,first_id,last_id FROM indexed")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ),
            ))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let mut changed = Vec::new();
    for p in pages {
        if old.get(&p.id).is_some_and(|row| row.0 == p.revision) {
            old.remove(&p.id);
        } else {
            changed.push(p)
        }
    }
    for (id, (_, first, last)) in old {
        tx.execute(
            "DELETE FROM sections WHERE rowid BETWEEN ? AND ?",
            [first, last],
        )?;
        tx.execute("DELETE FROM indexed WHERE note=?", [id])?;
    }
    if !changed.is_empty() {
        let mut next: i64 =
            tx.query_row("SELECT coalesce(max(last_id),0)+1 FROM indexed", [], |r| {
                r.get(0)
            })?;
        let mut add =
            tx.prepare("INSERT INTO sections(rowid,note,line,heading,body) VALUES(?,?,?,?,?)")?;
        for p in changed {
            let raw = read(&p.id, p.revision)?;
            let text = crate::references::lf(&raw);
            let first = next;
            for (line, heading, body) in crate::references::search_sections(&text) {
                add.execute(params![
                    next,
                    p.id,
                    line,
                    heading.chars().take(160).collect::<String>(),
                    body
                ])?;
                next += 1;
            }
            tx.execute(
                "INSERT INTO indexed VALUES(?,?,?,?)",
                params![p.id, p.revision, first, next - 1],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn find(
    db: &Connection,
    pages: &[store::Page],
    q: &str,
    offset: usize,
    limit: usize,
) -> Checked<Value> {
    let term = q.to_lowercase();
    let mut skip = offset;
    let mut hits = Vec::new();
    let short = q.chars().count() < 3;
    let partial = short
        && db.query_row(
            "SELECT coalesce(sum(last_id-first_id+1),0)>25000 FROM indexed",
            [],
            |r| r.get::<_, bool>(0),
        )?;
    for page in pages
        .iter()
        .filter(|p| p.title.to_lowercase().contains(&term))
    {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        hits.push(json!({"id":page.id,"title":page.title,"revision":page.revision,"heading":"","line":0,"snippet":page.title}));
        if hits.len() > limit {
            break;
        }
    }
    if hits.len() <= limit {
        let by_id: HashMap<_, _> = pages.iter().map(|p| (p.id.as_str(), p)).collect();
        // Interleave pages so one long notebook cannot hide all other sources
        // on the map. Only sort row IDs, not the full Markdown fragments.
        let candidates = if short {
            "SELECT rowid AS rid,note FROM sections ORDER BY rowid LIMIT 25000"
        } else {
            "SELECT rowid AS rid,note FROM sections WHERE sections MATCH ?"
        };
        let mut stmt = db.prepare(&format!(
            "WITH candidates AS ({candidates}), ranked AS (
              SELECT rid,row_number() OVER(PARTITION BY note ORDER BY rid) AS n FROM candidates
             ) SELECT rid FROM ranked ORDER BY n,rid"
        ))?;
        let pattern = format!("\"{}\"", q.replace('"', "\"\""));
        let mut rows = if short {
            stmt.query([])?
        } else {
            stmt.query([pattern])?
        };
        let mut read = db.prepare("SELECT note,line,heading,body FROM sections WHERE rowid=?")?;
        while let Some(hit) = rows.next()? {
            let mut fragments = read.query([hit.get::<_, i64>(0)?])?;
            let row = fragments.next()?.ok_or("检索片段已失效，请重建索引")?;
            let id: String = row.get(0)?;
            let page = by_id[id.as_str()];
            let body = std::str::from_utf8(row.get_ref(3)?.as_bytes()?)?;
            let Some((i, line)) = body
                .lines()
                .enumerate()
                .find(|(_, s)| s.to_lowercase().contains(&term))
            else {
                continue;
            };
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let folded = line.to_lowercase();
            let pos = folded[..folded.find(&term).unwrap()].chars().count();
            let start = pos.saturating_sub(40);
            let mut snippet: String = line
                .chars()
                .skip(start)
                .take(120 + q.chars().count())
                .collect();
            if start > 0 {
                snippet.insert(0, '…')
            }
            hits.push(json!({"id":id,"title":page.title,"revision":page.revision,
                "heading":row.get::<_,String>(2)?,"line":row.get::<_,usize>(1)?+i,"snippet":snippet}));
            if hits.len() > limit {
                break;
            }
        }
    }
    let next = (hits.len() > limit).then_some(offset + limit);
    hits.truncate(limit);
    Ok(json!({"results":hits,"next":next,"partial":partial}))
}

// Never hold the workspace while waiting on the index or while tokenizing.
// The index belongs to this particular opening, even if the same ID is reopened.
pub(crate) fn search(
    state: &Desktop,
    library: &str,
    index: Index,
    op: &str,
    args: &Value,
) -> Checked<Value> {
    let q = args["q"].as_str().unwrap_or("").trim();
    if op == "search" && (q.is_empty() || q.chars().count() > 160 || q.contains(['\0', '\n', '\r']))
    {
        return Err("请输入单行关键词".into());
    }
    let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 80) as usize;
    let offset = args["offset"]
        .as_u64()
        .unwrap_or(0)
        .min(9_007_199_254_740_991) as usize;
    let mut cache = index.lock().map_err(|_| "请重新打开知识库")?;
    let active = |f: &Workspace| Arc::ptr_eq(&f.index, &index) && f.id == library;
    let (pages, points) = {
        let mut guard = state.active()?;
        let ws = guard.as_mut().filter(|w| active(w)).ok_or("知识库已切换")?;
        ws.recover()?;
        (
            ws.pages()?,
            if op == "search" && offset == 0 {
                points::search(ws, q)?
            } else {
                vec![]
            },
        )
    };
    if cache.is_none() || op == "rebuild" {
        *cache = Some(build()?)
    }
    let db = cache.as_mut().unwrap();
    refresh(db, &pages, |id, revision| {
        let guard = state.active()?;
        let ws = guard.as_ref().filter(|w| active(w)).ok_or("知识库已切换")?;
        let (actual, text) = store::document(ws, id)?;
        if actual != revision {
            return Err("检索期间页面已更新，请重试".into());
        }
        Ok(text)
    })?;
    if op == "rebuild" {
        return Ok(json!({"count":pages.len(),"partial":false}));
    }
    let mut data = find(db, &pages, q, offset, limit)?;
    data["points"] = json!(points);
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn title_body_short_symbol_and_index_rollback() -> Checked<()> {
        let mut db = build()?;
        let mut pages = vec![store::Page {
            id: "first".into(),
            title: "监听端口".into(),
            parent: None,
            position: 1,
            revision: 1,
            island: false,
        }];
        let original =
            "# 一\r\n\r\n监听端口 C++\n~~~\n# 代码\n~~~\nHTTP_2\n## 二\n监听端口 \"局域网\"";
        refresh(&mut db, &pages, |_, _| Ok(original.to_owned()))?;
        let first = find(&db, &pages, "监听端口", 0, 2)?;
        assert_eq!(first["results"][0]["line"], 0);
        assert_eq!(first["results"][1]["line"], 3);
        assert_eq!(first["next"], 2);
        assert_eq!(
            find(&db, &pages, "监听端口", 2, 2)?["results"][0]["heading"],
            "二"
        );
        assert_eq!(find(&db, &pages, "端口", 0, 10)?["results"][1]["line"], 3);
        assert_eq!(
            find(&db, &pages, "http_2", 0, 10)?["results"][0]["heading"],
            "一"
        );
        for key in ["\"局域网\"", "C++"] {
            assert_eq!(
                find(&db, &pages, key, 0, 2)?["results"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
        }
        pages[0].title = "改名".into();
        refresh(&mut db, &pages, |_, _| panic!("rename read the body"))?;
        assert_eq!(
            find(&db, &pages, "监听端口", 0, 1)?["results"][0]["title"],
            "改名"
        );
        pages[0].revision = 2;
        assert!(refresh(&mut db, &pages, |_, _| Err("unreadable".into())).is_err());
        assert_eq!(
            db.query_row("SELECT revision FROM indexed", [], |r| r.get::<_, i64>(0))?,
            1
        );
        refresh(&mut db, &pages, |_, _| Ok("改写后的原文".into()))?;
        assert_eq!(find(&db, &pages, "监听端口", 0, 1)?["results"], json!([]));
        assert_eq!(
            find(&db, &pages, "后的原文", 0, 1)?["results"][0]["revision"],
            2
        );
        refresh(&mut db, &[], |_, _| unreachable!())?;
        assert_eq!(find(&db, &[], "原文", 0, 10)?["results"], json!([]));
        Ok(())
    }

    #[test]
    fn first_screen_includes_other_pages_even_after_a_long_document() -> Checked<()> {
        let mut db = build()?;
        let pages: Vec<_> = ["long", "scratch"]
            .into_iter()
            .map(|id| store::Page {
                id: id.into(),
                title: id.into(),
                parent: None,
                position: 1,
                revision: 1,
                island: false,
            })
            .collect();
        refresh(&mut db, &pages, |id, _| {
            Ok(if id == "long" {
                "# 多段\nbinary32\n".repeat(60)
            } else {
                "另一个 binary32".into()
            })
        })?;
        let first = find(&db, &pages, "binary32", 0, 2)?;
        assert_eq!(first["results"][1]["id"], "scratch");
        assert_eq!(first["next"], 2);
        Ok(())
    }

    #[test]
    fn visits_merge_overlaps_without_double_counting_at_midnight() -> Checked<()> {
        let dir = tempdir()?;
        let mut ws = Workspace::create(dir.path(), false)?;
        let event = |sequence| Visit {
            id: "scratch".into(),
            kind: None,
            source: "815e3029-ace8-4902-a42c-e483770e478e".into(),
            sequence,
            elapsed_ms: 2000,
        };
        let midnight = 86_400_000 - 28_800_000;
        record(&mut ws.db, event(1), midnight + 1000)?;
        record(&mut ws.db, event(1), midnight + 1500)?;
        record(&mut ws.db, event(2), midnight + 2000)?;
        let rows = summary(&ws.db, "page")?;
        assert_eq!(rows[0].1["count"], 1);
        assert_eq!(rows[0].1["seconds"], 3.0);
        assert_eq!(
            ws.db
                .query_row("SELECT count(*) FROM visits", [], |r| r.get::<_, i64>(0))?,
            2
        );
        record(&mut ws.db, event(3), midnight + 305000)?;
        assert_eq!(summary(&ws.db, "page")?[0].1["count"], 2);
        ws.db.execute("UPDATE notes SET deleted_at='removed'", [])?;
        assert!(summary(&ws.db, "page")?.is_empty());
        assert!(record(&mut ws.db, event(4), midnight + 307000).is_err());
        Ok(())
    }
}
