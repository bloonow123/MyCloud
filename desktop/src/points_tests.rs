use super::*;
use tempfile::tempdir;
use uuid::Uuid;

fn id(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

fn point(ws: &Workspace, n: u128, name: &str, binding: Value) -> Value {
    json!({"action":"put","id":id(n),"library":ws.id,"requestId":id(n+100),
        "base":version(&ws.db).unwrap(),"name":name,"description":"","binding":binding})
}

fn add(ws: &mut Workspace, n: u128, name: &str, binding: Value) -> Checked<()> {
    let req = point(ws, n, name, binding);
    let response = query(ws, "points.change", &req)?;
    assert_eq!(response["id"], id(n), "{response}");
    Ok(())
}

fn whole(note: &str, revision: i64) -> Value {
    json!({"note":note,"anchor":null,"revision":revision})
}

fn local(key: &str, start: usize, end: usize) -> Value {
    json!({"note":"scratch","anchor":key.repeat(32),"revision":2,"kind":"range","start":start,"end":end})
}

fn write(ws: &mut Workspace, n: u128, note: &str, text: &str) -> Checked<()> {
    let req = json!({"library":ws.id,"id":note,"text":text,"requestId":id(n),"assets":[],
        "base":references::active(&ws.db,note)?});
    ws.save(serde_json::from_value(req)?).unwrap();
    Ok(())
}

#[test]
fn point_receipt_dispatch_reconnects_before_recovery() -> Checked<()> {
    let dir = tempdir()?;
    let ws = Workspace::create(dir.path())?;
    let library = ws.id.clone();
    let request = point(&ws, 1, "待核知识", Value::Null);
    let state = crate::Desktop::default();
    *state.active()? = Some(ws);
    let receipt = crate::dispatch_knowledge(&state, &library, "points.change", &request)?;
    assert_eq!(receipt["id"], id(1));

    // Simulate an unusable handle after commit without altering the real file.
    state.active()?.as_mut().unwrap().db = Connection::open_in_memory()?;
    assert!(crate::dispatch_knowledge(&state, &library, "points.list", &json!({})).is_err());
    assert_eq!(
        crate::dispatch_knowledge(&state, &library, "points.lookup", &request)?,
        receipt
    );
    Ok(())
}

#[test]
fn release_one_point_receipt_without_invalidating_an_unacknowledged_operation() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path())?;
    let unresolved = point(&ws, 1, "疑问", Value::Null);
    let first = query(&mut ws, "points.change", &unresolved)?;
    let prior = point(&ws, 2, "甲", Value::Null);
    query(&mut ws, "points.change", &prior)?;
    let mut next = point(&ws, 3, "乙", Value::Null);
    next["release"] = prior["requestId"].clone();
    let last = query(&mut ws, "points.change", &next)?;
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert_eq!(query(&mut ws, "points.lookup", &unresolved)?, first);
    assert!(query(&mut ws, "points.lookup", &prior).is_err());
    assert!(query(&mut ws, "points.change", &prior)?["rejected"].is_string());
    next.as_object_mut().unwrap().remove("release");
    assert_eq!(query(&mut ws, "points.lookup", &next)?, last);
    assert_eq!(version(&ws.db)?, 4);
    Ok(())
}

#[test]
fn one_binding_rejects_stale_or_ambiguous_writes_without_leaving_an_anchor() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    write(
        &mut ws,
        200,
        "scratch",
        "标题\n| 列 |\n| -- |\n| 数据 |\n末段",
    )?;
    add(&mut ws, 1, "示例", Value::Null)?;
    let duplicate = point(&ws, 2, "示例", whole("scratch", 2));
    assert!(query(&mut ws, "points.change", &duplicate)?["rejected"].is_string());
    let mut input = point(&ws, 2, "列", local("a", 1, 2));
    assert!(query(&mut ws, "points.change", &input)?["rejected"].is_string());
    assert!(!ws.db.prepare("SELECT 1 FROM anchors")?.exists([])?);
    input["binding"] = local("a", 1, 4);
    let receipt = query(&mut ws, "points.change", &input)?;
    assert_eq!(receipt["version"], 3, "{receipt}");
    assert_eq!(query(&mut ws, "points.lookup", &input)?, receipt);
    assert_eq!(query(&mut ws, "points.change", &input)?, receipt);
    input["name"] = json!("同号不同内容");
    assert!(query(&mut ws, "points.lookup", &input).is_err());
    assert!(query(&mut ws, "points.change", &input).is_err());
    let mut stale = point(&ws, 3, "待核", whole("scratch", 1));
    assert!(query(&mut ws, "points.change", &stale)?["rejected"].is_string());
    stale["base"] = json!(1);
    stale["binding"] = Value::Null;
    assert!(query(&mut ws, "points.change", &stale)?["rejected"].is_string());
    assert!(!exists(&ws.db, &id(3))?);
    let mut args = json!({"id":id(2),"note":"scratch","anchor":"a".repeat(32),"revision":2});
    assert!(
        query(&mut ws, "points.excerpt", &args)?["text"]
            .as_str()
            .unwrap()
            .contains("数据")
    );
    args["anchor"] = Value::Null;
    assert!(query(&mut ws, "points.excerpt", &args).is_err());
    Ok(())
}

#[test]
fn crossed_ranges_keep_explicit_origins_and_only_publish_checked_occurrences() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["welcome"])?;
    write(&mut ws, 210, "scratch", "甲\n交叉\n乙")?;
    add(&mut ws, 1, "前段", local("a", 0, 2))?;
    add(&mut ws, 2, "后段", local("b", 1, 3))?;
    add(&mut ws, 3, "极限", Value::Null)?;
    let one = format!("[极限](mc:{}/{})", id(1), id(3));
    let two = format!("[前段](mc:{}/{})", id(2), id(1));
    let three = format!("[后段](mc:{}/{})", id(1), id(2));
    let inserted = format!(" {one} {two} {three} {one}");
    let text = format!("甲\n交叉{inserted}\n乙");
    let req = json!({"library":ws.id,"id":"scratch","text":text,"requestId":id(211),
        "base":2,"assets":[],"edits":[{"from":4,"to":4,"insert":inserted}]});
    ws.save(serde_json::from_value(req.clone())?).unwrap();
    let list = load(&ws)?;
    assert_eq!(list.points[0].references.len(), 3);
    assert_eq!(list.points[1].references.len(), 1);
    assert!(list.points[2].binding.is_none());
    assert_eq!(list.points[0].references[1].target, id(2));
    assert_eq!(list.points[1].references[0].target, id(1));
    assert!(list.detached.is_empty());
    let mut read = json!({"id":id(1),"note":"scratch","revision":3,"kind":"range","start":0,"end":2,
        "anchor":"a".repeat(32),"citation":{"target":id(3),"line":1,"embed":false}});
    assert_eq!(query(&mut ws, "points.read", &read)?["state"], "ok");
    read["citation"]["line"] = json!(0);
    assert!(query(&mut ws, "points.read", &read).is_err());

    let pasted =
        json!({"library":ws.id,"id":"welcome","text":one,"requestId":id(212),"base":1,"assets":[]});
    assert!(ws.save(serde_json::from_value(pasted)?).is_err());
    assert_eq!(document(&ws, "welcome")?.0, 1);
    let mut light = point(&ws, 3, "数列极限", whole("welcome", 1));
    light["description"] = json!("收敛的含义");
    light["requestId"] = json!(id(213));
    assert_eq!(query(&mut ws, "points.change", &light)?["id"], id(3));
    assert_eq!(search(&ws, "收敛")?[0]["lit"], true);
    assert_eq!(document(&ws, "scratch")?, (3, text));
    ws.db.execute("UPDATE point_references SET line=8", [])?;
    assert!(!references::projection_matches(
        &ws.db,
        "scratch",
        req["text"].as_str().unwrap()
    )?);
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    let list = query(&mut ws, "points.list", &json!({}))?;
    assert_eq!(list["detached"], json!([]));
    assert_eq!(list["points"][0]["references"][0]["line"], 1);
    assert_eq!(list["points"][2]["binding"]["state"], "ok");
    Ok(())
}

#[test]
fn merge_keeps_ids_in_markdown_redirects_links_and_moves_visits_once() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["long", "welcome"])?;
    add(&mut ws, 1, "保留", Value::Null)?;
    add(&mut ws, 2, "旧点", whole("welcome", 1))?;
    add(&mut ws, 3, "其他", whole("long", 1))?;
    let mut merge = json!({"action":"merge","library":ws.id,"id":id(2),"target":id(1),
        "requestId":id(500),"base":version(&ws.db)?,"token":preview(&ws,&id(2),&id(1))?["token"]});
    let link = format!("[旧点](mc:{}/{})", id(3), id(2));
    write(&mut ws, 201, "long", &link)?;
    assert!(query(&mut ws, "points.change", &merge)?["rejected"].is_string());
    let info = preview(&ws, &id(2), &id(1))?;
    assert_eq!(info["incoming"], 1);
    assert_eq!(info["binding"]["note"], "welcome");
    merge["token"] = info["token"].clone();
    discovery::visit(
        &mut ws,
        "visit",
        &json!({"kind":"point","id":id(2),"source":id(80),"sequence":1,"elapsedMs":5000}),
    )?;
    let receipt = query(&mut ws, "points.change", &merge)?;
    assert_eq!(receipt["id"], id(1));
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert_eq!(query(&mut ws, "points.change", &merge)?, receipt);
    let list = load(&ws)?;
    assert_eq!(list.points.len(), 2);
    assert_eq!(list.points[0].visits["count"], 1);
    assert_eq!(list.points[1].references[0].target, id(1));
    assert_eq!(list.redirects.get(&id(2)), Some(&id(1)));
    assert_eq!(document(&ws, "long")?.1, link);
    let mut stale = point(&ws, 2, "不应复活", Value::Null);
    stale["requestId"] = json!(id(105));
    assert!(query(&mut ws, "points.change", &stale)?["rejected"].is_string());
    Ok(())
}

#[test]
fn adjacent_knowledge_embed_grows_only_its_origin_and_damage_preserves_a_repair_path() -> Checked<()>
{
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    write(&mut ws, 301, "scratch", "微分\n总结")?;
    add(&mut ws, 1, "微分", local("a", 0, 1))?;
    add(&mut ws, 2, "极限", Value::Null)?;
    let embed = format!("[极限](mc:{}/{} \"mc:embed\")", id(1), id(2));
    let edit = json!({"library":ws.id,"id":"scratch","base":2,"requestId":id(302),"assets":[],
        "text":format!("微分\n\n{embed}\n总结"),"edits":[{"from":2,"to":2,"insert":format!("\n\n{embed}")}]});
    ws.save(serde_json::from_value(edit)?).unwrap();
    let list = load(&ws)?;
    assert_eq!(list.points[0].binding.as_ref().unwrap()["end"], 3);
    assert!(list.points[0].references[0].embed);

    let mut replace = json!({"library":ws.id,"id":"scratch","base":3,"requestId":id(303),"assets":[],
        "text":format!("整段替换后重排\n{embed}")});
    let failure = ws
        .save(serde_json::from_value(replace.clone())?)
        .unwrap_err();
    let impact = serde_json::to_value(failure)?["impact"].clone();
    assert_eq!(impact["items"][0]["evidenceCount"], 1);
    replace["confirmation"] = impact["token"].clone();
    ws.save(serde_json::from_value(replace)?).unwrap();
    let list = load(&ws)?;
    assert_eq!(
        list.points[0].binding.as_ref().unwrap()["state"],
        "unresolved"
    );
    assert!(list.points[0].references.is_empty());
    assert_eq!(list.detached.len(), 1);
    references::query(
        &ws,
        "anchors",
        &json!({"id":"scratch","anchor":"a".repeat(32),
        "base":4,"kind":"range","start":0,"end":2,"repair":true}),
    )?;
    assert_eq!(load(&ws)?.points[0].references.len(), 1);
    Ok(())
}

#[test]
fn knowledge_embed_after_a_table_reopens_without_absorbing_the_table() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    let table = "| A |\n| --- |\n";
    write(&mut ws, 301, "scratch", &format!("{table}原文"))?;
    add(&mut ws, 1, "起点", local("a", 2, 3))?;
    add(&mut ws, 2, "X|Y", Value::Null)?;
    let insert = format!("[X\\|Y](mc:{}/{} \"mc:embed\")\n\n", id(1), id(2));
    let at = table.encode_utf16().count();
    let text = format!("{table}{insert}原文");
    let request = json!({"library":ws.id,"id":"scratch","base":2,"requestId":id(302),"assets":[],
        "text":text,"edits":[{"from":at,"to":at,"insert":insert}]});
    ws.save(serde_json::from_value(request)?).unwrap();
    // The v10 element parser included this row. Both the complete element
    // and the narrower knowledge range must still open without relabelling.
    ws.db.execute(
        "INSERT INTO anchors(id,note,kind,start,end,revision,state)
        VALUES(?,'scratch','element',0,3,3,'ok')",
        ["b".repeat(32)],
    )?;
    let before = crate::archive::content(&ws.db)?;
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert_eq!(crate::archive::content(&ws.db)?, before);
    let list = load(&ws)?;
    let origin = &list.points[0];
    let binding = origin.binding.as_ref().unwrap();
    assert_eq!(binding["start"], 2);
    assert_eq!(binding["end"], 5);
    assert_eq!(origin.references[0].line, 2);
    assert!(origin.references[0].embed);
    let end = text.encode_utf16().count();
    let append = json!({"library":ws.id,"id":"scratch","base":3,"requestId":id(303),"assets":[],
        "text":format!("{text}续写"),"edits":[{"from":end,"to":end,"insert":"续写"}]});
    ws.save(serde_json::from_value(append)?).unwrap();
    let snapshot = tempdir()?;
    let info = crate::archive::export(&ws, snapshot.path(), &ws.id)?;
    assert_eq!(crate::archive::verify(snapshot.path())?, info);
    Ok(())
}

#[test]
fn a_real_table_separator_cannot_split_an_element_on_save() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    // The structural scanner recognises a table, while Markdown sees an
    // HTML comment followed by ordinary lines, so the embed is an actual link.
    let prefix = "<!-- | x | -->\n---|---|---\n";
    let original = format!("{prefix}原文");
    write(&mut ws, 301, "scratch", &original)?;
    add(&mut ws, 1, "起点", local("a", 2, 3))?;
    add(&mut ws, 2, "X|Y", Value::Null)?;
    let insert = format!("[X|Y](mc:{}/{} \"mc:embed\")\n\n", id(1), id(2));
    let at = prefix.encode_utf16().count();
    let request = json!({"library":ws.id,"id":"scratch","base":2,"requestId":id(302),"assets":[],
        "text":format!("{prefix}{insert}原文"),"edits":[{"from":at,"to":at,"insert":insert}]});
    assert!(ws.save(serde_json::from_value(request)?).is_err());
    drop(ws);
    let ws = Workspace::open(dir.path(), None)?;
    assert_eq!(document(&ws, "scratch")?, (2, original));
    assert!(load(&ws)?.points[0].references.is_empty());
    Ok(())
}

#[test]
fn multiple_boundary_embeds_follow_document_order_without_crossing_other_text() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    write(&mut ws, 301, "scratch", "原文")?;
    add(&mut ws, 1, "起点", local("a", 0, 1))?;
    add(&mut ws, 2, "远", Value::Null)?;
    add(&mut ws, 3, "近", Value::Null)?;
    let far = format!("[远](mc:{}/{} \"mc:embed\")", id(1), id(2));
    let near = format!("[近](mc:{}/{} \"mc:embed\")", id(1), id(3));
    let prefix = format!("{far}\n\n{near}\n\n");
    let save = |ws: &mut Workspace, n, gap: &str| {
        let suffix = format!("\n\n{near}\n{gap}\n{far}");
        let request = json!({"library":ws.id,"id":"scratch","base":2,"assets":[],"requestId":id(n),
            "text":format!("{prefix}原文{suffix}"),"edits":[
                {"from":0,"to":0,"insert":prefix},{"from":2,"to":2,"insert":suffix}]});
        ws.save(serde_json::from_value(request).unwrap())
    };
    assert!(save(&mut ws, 302, "无关正文").is_err());
    assert_eq!(document(&ws, "scratch")?.1, "原文");
    save(&mut ws, 303, "").unwrap();
    let list = load(&ws)?;
    let binding = list.points[0].binding.as_ref().unwrap();
    assert_eq!(binding["start"], 0);
    assert_eq!(binding["end"], 9);
    assert_eq!(list.points[0].references.len(), 4);
    assert!(list.detached.is_empty());
    Ok(())
}

#[test]
fn rebind_after_edits_keeps_id_without_silently_moving_an_old_origin() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    write(
        &mut ws,
        301,
        "scratch",
        "前言\n# 章节\n正文\n# 另一章\n结语",
    )?;
    add(&mut ws, 1, "原文", local("a", 1, 3))?;
    let (_, old) = document(&ws, "scratch")?;
    let edited = format!("新行\n{old}");
    let req = json!({"library":ws.id,"id":"scratch","base":2,"assets":[],"text":edited,
        "edits":[{"from":0,"to":0,"insert":"新行\n"}],"requestId":id(302)});
    ws.save(serde_json::from_value(req)?).unwrap();
    let list = load(&ws)?;
    assert_eq!(list.points[0].binding.as_ref().unwrap()["start"], 2);
    let extract = "新行\n前言\n[章节](child.md)\n# 另一章\n结语";
    assert!(references::extraction(&ws.db, "scratch", &edited, extract, 2, 4).is_err());

    let mut unbind = point(&ws, 1, "原文", Value::Null);
    unbind["requestId"] = json!(id(303));
    assert_eq!(query(&mut ws, "points.change", &unbind)?["id"], id(1));
    assert!(load(&ws)?.points[0].binding.is_none());
    let mut attach = point(&ws, 1, "更新", local("b", 4, 6));
    attach["binding"]["revision"] = json!(3);
    attach["requestId"] = json!(id(304));
    assert_eq!(query(&mut ws, "points.change", &attach)?["id"], id(1));
    let mapping = references::extraction(&ws.db, "scratch", &edited, extract, 2, 4)?;
    assert_eq!(mapping[0][1], "unresolved");
    assert_eq!(mapping[1][1], "ok");
    assert_eq!(load(&ws)?.points[0].binding.as_ref().unwrap()["start"], 4);
    Ok(())
}

#[test]
fn cyclic_embeds_convert_to_links_without_hidden_or_duplicate_origins() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["long", "welcome"])?;
    add(&mut ws, 1, "A", whole("welcome", 1))?;
    add(&mut ws, 2, "B", whole("long", 1))?;
    add(&mut ws, 3, "C", Value::Null)?;
    let ab = format!("[B](mc:{}/{} \"mc:embed\")", id(1), id(2));
    let ba = format!("[A](mc:{}/{} \"mc:embed\")", id(2), id(1));
    let ac = format!("[C](mc:{}/{})", id(1), id(3));
    let external = "[a](https://example.test) [b](https://example.org) [普通](long.md)";
    let literal = format!("\\{ac}\n`{ac}`\n~~~\n{ac}\n~~~\n<!-- {ac} -->\n$$\n{ac}\n$$");
    let text = format!("{ab}\n{external}\n{ac}\n{literal}");
    assert_eq!(references::citations(&text).len(), 2);
    assert_eq!(references::links(&text).len(), 1);
    write(&mut ws, 200, "welcome", &text)?;
    write(&mut ws, 201, "long", &ba)?;
    let list = load(&ws)?;
    assert_eq!(list.points[0].references.len(), 2);
    assert_eq!(list.points[1].references.len(), 1);
    assert!(list.detached.is_empty());
    let preview = references::query(&ws, "preview", &json!({"id":"welcome"}))?;
    assert_eq!(preview["state"], "ok");
    assert_eq!(preview["parts"], json!([{"text":text}]));
    let detached = references::query(
        &ws,
        "detach",
        &json!({"id":"welcome","token":preview["token"],"draft":"[原文](welcome.md \"mc:embed\")","line":0}),
    )?;
    assert_eq!(
        detached["text"],
        format!("[B](long.md)\n{external}\nC\n{literal}")
    );
    let mut rename = point(&ws, 2, "改名", whole("long", 2));
    rename["requestId"] = json!(id(202));
    assert_eq!(query(&mut ws, "points.change", &rename)?["id"], id(2));
    assert_eq!(document(&ws, "welcome")?.1, text);
    assert_eq!(load(&ws)?.points[0].references[0].target, id(2));
    Ok(())
}

#[test]
fn changing_a_binding_checks_only_origins_that_will_detach_and_their_note_revision() -> Checked<()>
{
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["welcome"])?;
    add(&mut ws, 1, "起点", whole("welcome", 1))?;
    add(&mut ws, 2, "终点", Value::Null)?;
    let link = format!("[终点](mc:{}/{})", id(1), id(2));
    let text = format!("{link}\n{link} {link}");
    write(&mut ws, 201, "welcome", &text)?;
    let mut range = local("d", 0, 1);
    range["note"] = json!("welcome");
    let mut narrow = point(&ws, 1, "起点", range);
    narrow["requestId"] = json!(id(202));
    assert!(query(&mut ws, "points.change", &narrow)?["rejected"].is_string());
    assert!(!ws.db.prepare("SELECT 1 FROM anchors")?.exists([])?);
    narrow["detaching"] = json!({"note":"welcome","revision":2,"lines":[1,1]});
    let receipt = query(&mut ws, "points.change", &narrow)?;
    assert_eq!(receipt["id"], id(1));
    assert_eq!(query(&mut ws, "points.lookup", &narrow)?, receipt);
    assert_eq!(load(&ws)?.detached.len(), 2);

    let mut unbind = point(&ws, 1, "起点", Value::Null);
    unbind["requestId"] = json!(id(203));
    unbind["detaching"] = json!({"note":"welcome","revision":2,"lines":[0]});
    let extra = "\n尾注";
    let pos = text.encode_utf16().count();
    let request = json!({"library":ws.id,"id":"welcome","base":2,"assets":[],
        "requestId":id(204),"text":format!("{text}{extra}"),
        "edits":[{"from":pos,"to":pos,"insert":extra}]});
    ws.save(serde_json::from_value(request)?).unwrap();
    assert!(query(&mut ws, "points.change", &unbind)?["rejected"].is_string());
    assert_eq!(load(&ws)?.detached.len(), 2);
    unbind["detaching"]["revision"] = json!(3);
    assert_eq!(query(&mut ws, "points.change", &unbind)?["id"], id(1));
    assert_eq!(load(&ws)?.detached.len(), 3);
    assert_eq!(document(&ws, "welcome")?.1, format!("{text}{extra}"));
    Ok(())
}
