use super::*;
use crate::store::Save;
use std::fs;
use tempfile::tempdir;

const KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn save(ws: &mut Workspace, id: &str, text: &str, key: u128) {
    let request = serde_json::from_value(json!({
        "library":ws.id,"id":id,"text":text,"base":active(&ws.db,id).unwrap(),
        "requestId":uuid::Uuid::from_u128(key).to_string(),"assets":[]
    }))
    .unwrap();
    ws.save(request).unwrap();
}

fn bind_line(ws: &Workspace, line: usize) -> Checked<Value> {
    query(
        ws,
        "anchors",
        &json!({"id":"scratch","anchor":KEY,"base":2,"kind":"range","start":line,"end":line+1}),
    )
}

#[test]
fn targets_exclude_unfinished_fences_and_grow_complete_blocks() -> Checked<()> {
    let original = "# 题\n## 章\n|列|值|\n|---|---|\n|a|1|\n\n## 尾\n末";
    let extra = "\n|b|2|\n\n### 补充\n正文";
    let i = original.find("\n\n").unwrap();
    let changed = format!("{}{extra}{}", &original[..i], &original[i..]);
    let at = original[..i].encode_utf16().count();
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE notes(id TEXT PRIMARY KEY,title TEXT,revision INTEGER,deleted_at TEXT);
        INSERT INTO notes VALUES ('scratch','试验',2,NULL)",
    )?;
    db.execute_batch(SCHEMA)?;
    for (key, kind, start, end) in [
        ("a", "section", 1, 5),
        ("b", "element", 2, 5),
        ("c", "range", 3, 4),
    ] {
        bind(
            &db,
            "scratch",
            original,
            &json!({
                "anchor":key.repeat(32),"kind":kind,"revision":2,"start":start,"end":end
            }),
        )?;
    }
    let changes = serde_json::from_value::<Vec<Edit>>(json!([{"from":at,"to":at,"insert":extra}]))?;
    let plan = anchors::plan(&db, "scratch", original, &changed, Some(&changes))?;
    assert_eq!(
        plan.iter()
            .map(|item| item[3].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [9, 6, 6]
    );
    let ranges = choices("# 甲\n$$\nx\n$$\n## 乙\n~~~\n# 示意\n~~~\n# 未闭合\n~~~rust");
    assert_eq!(ranges.len(), 4);
    assert_eq!(ranges[0]["end"], 8);
    Ok(())
}

#[test]
fn edits_use_utf16_and_cannot_reuse_receipts_with_different_positions() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), false)?;
    save(&mut ws, "scratch", "😀\r\n原句\r\n后", 1);
    let bound = bind_line(&ws, 1)?;
    assert_eq!(bound, bind_line(&ws, 1)?);
    let mut arg = json!({"library":ws.id,"id":"scratch","base":2,
        "requestId":uuid::Uuid::from_u128(2).to_string(),"text":"😀\n相邻\n原文\n补充\n后","assets":[],
        "edits":[{"from":3,"to":3,"insert":"相邻\n"},{"from":4,"to":5,"insert":"文"},{"from":5,"to":5,"insert":"\n补充"}]
    });
    for offset in [1, 4, 500] {
        let mut invalid = arg.clone();
        invalid["edits"][0]["from"] = json!(offset);
        assert!(ws.save(serde_json::from_value(invalid)?).is_err());
    }
    assert_eq!(active(&ws.db, "scratch")?, 2);
    ws.save(serde_json::from_value(arg.clone())?).unwrap();
    arg["edits"] = Value::Null;
    assert!(ws.lookup(&serde_json::from_value(arg)?).is_err());
    let item = query(&ws, "preview", &json!({"id":"scratch","anchor":KEY}))?;
    assert_eq!(item["start"], 2);
    assert_eq!(item["parts"], json!([{"text":"原文"}]));
    Ok(())
}

#[test]
fn impact_is_invalidated_by_new_backlinks_and_repair_keeps_page_bytes() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), true)?;
    save(&mut ws, "scratch", "前\n正文\n后", 1);
    bind_line(&ws, 1)?;
    let link = format!("[示例](scratch.md#mc-{KEY})");
    save(
        &mut ws,
        "long",
        &format!(
            "{} 与 {}\n~~~md\n{}\n~~~\n`{}`\n<!-- {} -->",
            link, link, link, link, link
        ),
        2,
    );
    let mut req = json!({"library":ws.id,"id":"scratch","assets":[],"text":"前\n后","base":2,
        "requestId":uuid::Uuid::from_u128(3).to_string(),"edits":[{"from":2,"to":5,"insert":""}]});
    let failure = ws.save(serde_json::from_value(req.clone())?).unwrap_err();
    let impact = serde_json::to_value(failure)?["impact"].clone();
    assert_eq!(impact["items"].as_array().unwrap().len(), 2);
    req["confirmation"] = impact["token"].clone();
    save(&mut ws, "welcome", &link, 4);
    let failure = ws.save(serde_json::from_value(req.clone())?).unwrap_err();
    let next = serde_json::to_value(failure)?["impact"].clone();
    assert_ne!(next["token"], impact["token"]);
    req["confirmation"] = next["token"].clone();
    req["requestId"] = json!(uuid::Uuid::from_u128(5).to_string());
    ws.save(serde_json::from_value::<Save>(req)?).unwrap();
    let preview = json!({"id":"scratch","anchor":KEY});
    assert_eq!(query(&ws, "preview", &preview)?["state"], "missing");
    query(
        &ws,
        "anchors",
        &json!({"id":"scratch","base":3,"anchor":KEY,"repair":true,"kind":"range","start":0,"end":1}),
    )?;
    assert_eq!(query(&ws, "preview", &preview)?["state"], "ok");
    assert_eq!(
        fs::read_to_string(dir.path().join("notes/scratch.md"))?,
        "前\n后"
    );
    Ok(())
}

#[test]
fn embedding_reuses_siblings_but_blocks_cycles_missing_images_and_stale_detach() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), true)?;
    let child = "[读取](long.md \"mc:embed\")";
    save(&mut ws, "scratch", &format!("序\n{child}\n{child}\n尾"), 1);
    save(&mut ws, "long", "内容", 2);
    let args = json!({"id":"scratch"});
    let first = query(&ws, "preview", &args)?;
    let detach = json!({"id":"scratch","token":first["token"]});
    assert_eq!(query(&ws, "detach", &detach)?["text"], "序\n内容\n内容\n尾");
    save(&mut ws, "long", "[返回](scratch.md \"mc:embed\")", 3);
    let cycle = query(&ws, "preview", &args)?;
    assert_eq!(
        cycle["parts"][1]["embed"]["parts"][0]["embed"]["state"],
        "cycle"
    );
    assert!(cycle["token"].is_null());
    save(&mut ws, "long", "已更新", 4);
    assert!(query(&ws, "detach", &detach).is_err());
    save(&mut ws, "long", "![图](../outside.png)", 5);
    assert!(query(&ws, "preview", &args)?["token"].is_null());
    Ok(())
}

#[test]
fn incomplete_index_fails_closed_and_rebuild_preserves_anchors() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), true)?;
    save(&mut ws, "scratch", "甲", 1);
    bind_line(&ws, 0)?;
    save(&mut ws, "long", "[见](scratch.md)", 2);
    ws.db
        .execute("DELETE FROM note_links WHERE source='long'", [])?;
    assert!(backlinks(&ws.db, "scratch").is_err());
    let tx = ws.db.transaction()?;
    rebuild(&tx, &ws.root)?;
    tx.commit()?;
    assert_eq!(backlinks(&ws.db, "scratch")?.len(), 1);
    assert_eq!(bind_line(&ws, 0)?["revision"], 2);
    ws.change_tree(serde_json::from_value(json!({
        "library":ws.id,"base":1,"requestId":uuid::Uuid::from_u128(3).to_string(),
        "action":"create","title":"空页","parent":null
    }))?)
    .unwrap();
    let page = ws
        .pages()?
        .into_iter()
        .find(|p| p.title == "空页")
        .unwrap()
        .id;
    assert!(backlinks(&ws.db, &page)?.is_empty());
    ws.db
        .execute("DELETE FROM link_index WHERE source='long'", [])?;
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert_eq!(backlinks(&ws.db, "scratch")?.len(), 1);
    save(&mut ws, &page, "[入口](scratch.md)", 4);
    assert_eq!(backlinks(&ws.db, "scratch")?.len(), 2);
    save(&mut ws, &page, "", 5);
    assert_eq!(backlinks(&ws.db, "scratch")?.len(), 1);
    Ok(())
}
