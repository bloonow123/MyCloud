use super::*;
use crate::store::Save;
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
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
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
    let mut ws = Workspace::with_scratch(dir.path(), &["long", "welcome"])?;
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
    // Existing broken links can move, but copying another one is a new use.
    save(&mut ws, "welcome", &format!("[说明](README.md)\n{link}"), 6);
    assert!(check_new_links(&ws.db, &link, &format!("{link} {link}"), &BTreeSet::new()).is_err());
    query(
        &ws,
        "anchors",
        &json!({"id":"scratch","base":3,"anchor":KEY,"repair":true,"kind":"range","start":0,"end":1}),
    )?;
    assert_eq!(query(&ws, "preview", &preview)?["state"], "ok");
    assert_eq!(store::document(&ws, "scratch")?.1, "前\n后");
    Ok(())
}

#[test]
fn a_draft_cannot_publish_a_new_link_after_its_source_was_removed() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["long"])?;
    save(&mut ws, "scratch", "前\n正文\n后", 1);
    bind_line(&ws, 1)?;
    let link = format!("[引用](scratch.md#mc-{KEY})");
    let draft = json!({"library":ws.id,"id":"long","assets":[],"text":link,"base":1,
        "requestId":uuid::Uuid::from_u128(2).to_string()});
    let remove = json!({"library":ws.id,"id":"scratch","assets":[],"text":"前\n后","base":2,
        "requestId":uuid::Uuid::from_u128(3).to_string(),"edits":[{"from":2,"to":5,"insert":""}]});
    ws.save(serde_json::from_value(remove)?).unwrap();
    assert_eq!(
        query(&ws, "preview", &json!({"id":"scratch","anchor":KEY}))?["state"],
        "missing"
    );
    let failure = ws.save(serde_json::from_value(draft.clone())?).unwrap_err();
    assert!(
        serde_json::to_value(failure)?["message"]
            .as_str()
            .unwrap()
            .contains("局部引用")
    );
    assert_eq!(active(&ws.db, "long")?, 1);
    assert!(backlinks(&ws.db, "scratch")?.is_empty());
    query(
        &ws,
        "anchors",
        &json!({"id":"scratch","base":3,"anchor":KEY,
        "repair":true,"kind":"range","start":0,"end":1}),
    )?;
    ws.save(serde_json::from_value(draft)?).unwrap();
    assert_eq!(backlinks(&ws.db, "scratch")?.len(), 1);
    Ok(())
}

#[test]
fn reopening_repairs_a_substituted_backlink_before_impact_checks() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["long"])?;
    save(&mut ws, "scratch", "前\n正文\n后", 1);
    bind_line(&ws, 1)?;
    let link = format!("[引用](scratch.md#mc-{KEY})");
    save(&mut ws, "long", &link, 2);
    ws.db.execute(
        "UPDATE note_links SET anchor=? WHERE source='long'",
        ["b".repeat(32)],
    )?;
    assert!(!projection_matches(&ws.db, "long", &link)?);
    drop(ws);

    let mut ws = Workspace::open(dir.path(), None)?;
    assert_eq!(backlinks(&ws.db, "scratch")?[0]["anchor"], KEY);
    let request = serde_json::from_value(json!({"library":ws.id,"id":"scratch","assets":[],
        "text":"前\n后","base":2,"requestId":uuid::Uuid::from_u128(3).to_string(),
        "edits":[{"from":2,"to":5,"insert":""}]}))?;
    let failure = ws.save(request).unwrap_err();
    assert_eq!(
        serde_json::to_value(failure)?["impact"]["items"][0]["id"],
        "long"
    );
    assert_eq!(store::document(&ws, "long")?, (2, link));
    Ok(())
}

#[test]
fn detach_preserves_each_image_but_keeps_nested_markdown_as_a_link() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["long", "welcome"])?;
    let bytes = b"GIF89a-test";
    let name = format!("{}.gif", digest(bytes));
    let image = format!("![图](assets/{name})");
    let text = format!("{image} ![图][ref]\n\n[ref]: assets/{name}");
    ws.save(serde_json::from_value(
        json!({"library":ws.id,"id":"scratch","base":1,
        "requestId":uuid::Uuid::from_u128(1).to_string(),"text":text,
        "assets":[{"name":name,"data":STANDARD.encode(bytes)}]}),
    )?)
    .unwrap();
    bind_line(&ws, 0)?;
    let excerpt = json!({"id":"scratch","anchor":KEY});
    assert!(query(&ws, "preview", &excerpt)?["token"].is_null());
    assert!(query(&ws, "detach", &excerpt).is_err());
    assert!(query(&ws, "preview", &json!({"id":"scratch"}))?["token"].is_string());

    let embed = "[见](welcome.md \"mc:embed\")";
    save(&mut ws, "long", &format!("{image}\n{embed}\n{image}"), 2);
    save(&mut ws, "welcome", &format!("内文\n{image}"), 3);
    let args = json!({"id":"long"});
    let preview = query(&ws, "preview", &args)?;
    let detached = query(
        &ws,
        "detach",
        &json!({"id":"long","token":preview["token"],"draft":"[原文](long.md \"mc:embed\")","line":0}),
    )?;
    assert_eq!(
        detached["text"],
        format!("{image}\n[见](welcome.md)\n{image}")
    );
    // Changing the child must neither re-read it nor affect the copied bytes.
    save(&mut ws, "welcome", "~~~\n代码", 4);
    assert_eq!(query(&ws, "preview", &args)?["token"], preview["token"]);
    Ok(())
}

#[test]
fn detach_checks_both_sides_of_reference_definitions_in_the_live_draft() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["other"])?;
    let a = b"GIF89a-source";
    let b = b"GIF89a-receiver";
    let source_name = format!("{}.gif", digest(a));
    let receiving_name = format!("{}.gif", digest(b));
    let text = format!("![原图][k]\n\n[k]: assets/{source_name}");
    let own = format!("![本页][K]\n\n[K]: assets/{receiving_name}");
    let embed = "[原文](scratch.md \"mc:embed\")";
    for (key, id, body, name, data) in [
        (1, "scratch", text.clone(), source_name, a.as_slice()),
        (
            2,
            "other",
            format!("{own}\n\n{embed}"),
            receiving_name,
            b.as_slice(),
        ),
    ] {
        ws.save(serde_json::from_value(
            json!({"library":ws.id,"id":id,"base":1,"text":body,
            "requestId":uuid::Uuid::from_u128(key).to_string(),
            "assets":[{"name":name,"data":STANDARD.encode(data)}]}),
        )?)
        .unwrap();
    }
    let preview = query(&ws, "preview", &json!({"id":"scratch"}))?;
    assert!(preview["token"].is_string());
    let detach = |draft: &str, line: usize| {
        query(
            &ws,
            "detach",
            &json!({"id":"scratch","token":preview["token"],"draft":draft,"line":line}),
        )
    };
    // Earlier definitions win, including when only the *receiving* image changes.
    assert!(
        detach(&format!("{own}\n\n{embed}"), 4)
            .unwrap_err()
            .to_string()
            .contains("图片引用")
    );
    assert!(
        detach(&format!("{embed}\n\n{own}"), 0)
            .unwrap_err()
            .to_string()
            .contains("图片引用")
    );
    // Unicode before the entry and images awaiting their first save are valid.
    let pending = format!("{}.gif", digest(b"GIF89a-new"));
    let valid = format!("草稿🙂\n\n{embed}\n\n![新图](assets/{pending})");
    assert_eq!(detach(&valid, 2)?["text"], text);
    assert!(detach(&valid, 0).is_err());
    assert!(detach(&valid, 90).is_err());
    Ok(())
}

#[test]
fn one_level_embed_ignores_nested_cycles_and_rejects_missing_images_and_stale_detach() -> Checked<()>
{
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["long"])?;
    let child = "[读取](long.md \"mc:embed\")";
    save(&mut ws, "scratch", &format!("序\n{child}\n{child}\n尾"), 1);
    save(&mut ws, "long", "内容", 2);
    let args = json!({"id":"scratch"});
    let first = query(&ws, "preview", &args)?;
    let detach = json!({"id":"scratch","token":first["token"],"draft":"[原文](scratch.md \"mc:embed\")","line":0});
    assert_eq!(
        query(&ws, "detach", &detach)?["text"],
        "序\n[读取](long.md)\n[读取](long.md)\n尾"
    );
    save(&mut ws, "long", "[返回](scratch.md \"mc:embed\")", 3);
    let cycle = query(&ws, "preview", &args)?;
    assert_eq!(cycle, first);
    assert_eq!(cycle["parts"].as_array().unwrap().len(), 1);
    save(&mut ws, "scratch", "已更新", 4);
    assert!(query(&ws, "detach", &detach).is_err());
    save(&mut ws, "scratch", "![图](../outside.png)", 5);
    assert!(query(&ws, "preview", &args)?["token"].is_null());
    Ok(())
}

#[test]
fn ordinary_relative_files_and_missing_internal_targets_remain_distinct() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    save(&mut ws, "scratch", "[原文件](intro.md)", 1);
    for (i, text) in [
        "[已删](n0123456789abcdef0123456789abcdef.md)",
        "[嵌入](missing.md \"mc:embed\")",
    ]
    .iter()
    .enumerate()
    {
        let command = json!({"library":ws.id,"id":"scratch","assets":[],"text":text,
            "base":2,"requestId":uuid::Uuid::from_u128(i as u128+2).to_string()});
        assert!(ws.save(serde_json::from_value(command)?).is_err());
    }
    assert_eq!(active(&ws.db, "scratch")?, 2);
    Ok(())
}

#[test]
fn destructive_preview_repairs_missing_or_substituted_rows_without_changing_anchors() -> Checked<()>
{
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["long"])?;
    save(&mut ws, "scratch", "甲", 1);
    bind_line(&ws, 0)?;
    save(&mut ws, "long", "[见](scratch.md)", 2);
    ws.db
        .execute("DELETE FROM note_links WHERE source='long'", [])?;
    let preview = crate::organize::query(&mut ws, "organize.deletion", &json!({"id":"scratch"}))?;
    assert_eq!(preview["backlinks"][0]["id"], "long");
    ws.db.execute(
        "UPDATE note_links SET target='other' WHERE source='long'",
        [],
    )?;
    let preview = crate::organize::query(&mut ws, "organize.deletion", &json!({"id":"scratch"}))?;
    assert_eq!(preview["backlinks"][0]["id"], "long");
    let tx = ws.db.transaction()?;
    rebuild(&tx)?;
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
        .execute("DELETE FROM note_links WHERE source='long'", [])?;
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert_eq!(backlinks(&ws.db, "scratch")?.len(), 1);
    save(&mut ws, &page, "[入口](scratch.md)", 4);
    assert_eq!(backlinks(&ws.db, "scratch")?.len(), 2);
    save(&mut ws, &page, "", 5);
    assert_eq!(backlinks(&ws.db, "scratch")?.len(), 1);
    Ok(())
}

#[test]
fn repairing_a_shared_point_anchor_replays_the_same_section_or_element_only() -> Checked<()> {
    for (kind, start, end) in [("section", 0, 6), ("element", 3, 6)] {
        let dir = tempdir()?;
        let mut ws = Workspace::with_scratch(dir.path(), &["long"])?;
        let text = "# 标题\n内容\n\n~~~\n代码\n~~~\n\n# 其他\n末段";
        save(&mut ws, "scratch", text, 1);
        bind_line(&ws, 1)?;
        save(&mut ws, "long", &format!("[引用](scratch.md#mc-{KEY})"), 2);
        // A detached embed can leave an ordinary link and a point sharing
        // the same lost anchor. Repair is initiated from the ordinary link.
        ws.db.execute(
            "INSERT INTO points VALUES(?, '示例', '', 'scratch', ?, NULL)",
            params![uuid::Uuid::from_u128(3).to_string(), KEY],
        )?;
        ws.db
            .execute("UPDATE anchors SET state='missing' WHERE id=?", [KEY])?;
        let args = json!({"id":"scratch","base":2,"anchor":KEY,"repair":true,"kind":kind,
            "start":start,"end":end});
        let saved = query(&ws, "anchors", &args)?;
        assert_eq!(saved["kind"], "range");
        assert_eq!(saved["start"], start);
        assert_eq!(saved["end"], end);
        assert_eq!(query(&ws, "anchors", &args)?, saved);
        let other = json!({"id":"scratch","base":2,"anchor":KEY,"repair":true,"kind":"section",
            "start":7,"end":9});
        assert!(query(&ws, "anchors", &other).is_err());
        assert_eq!(query(&ws, "anchors", &args)?, saved);
        assert_eq!(store::document(&ws, "scratch")?.1, text);
    }
    Ok(())
}
