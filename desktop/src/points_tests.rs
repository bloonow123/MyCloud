use super::*;
use tempfile::tempdir;
use uuid::Uuid;

fn id(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

fn point(ws: &Workspace, n: u128, name: &str) -> Value {
    json!({"action":"put","id":id(n),"library":ws.id,"requestId":id(n+100),
        "base":version(&ws.db).unwrap(),"name":name,"question":"","aliases":[],"home":null,
        "lit":false,"bindings":[],"references":[]})
}

fn whole() -> Value {
    json!({"note":"welcome","anchor":null,"revision":1})
}

fn paragraph() -> Value {
    json!({"note":"welcome","anchor":"c".repeat(32),"revision":1,"kind":"range","start":2,"end":3})
}

#[test]
fn provisional_anchors_roll_back_and_lighting_requires_valid_evidence() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), true)?;
    let mut input = point(&ws, 1, "舍入");
    input["lit"] = json!(true);
    input["home"] = json!("welcome");
    assert!(query(&mut ws, "points.change", &input)?["rejected"].is_string());
    input["bindings"] = json!([paragraph()]);
    input["references"] = json!([{"target":id(2),"context":"不存在"}]);
    assert!(query(&mut ws, "points.change", &input)?["rejected"].is_string());
    assert!(!ws.db.prepare("SELECT 1 FROM anchors")?.exists([])?);
    assert_eq!(version(&ws.db)?, 1);

    input["references"] = json!([]);
    let receipt = query(&mut ws, "points.change", &input)?;
    assert_eq!(receipt["version"], 2);
    assert_eq!(query(&mut ws, "points.lookup", &input)?, receipt);
    let mut edit = point(&ws, 2, "待核");
    edit["base"] = json!(1);
    assert!(query(&mut ws, "points.change", &edit)?["rejected"].is_string());
    assert!(!exists(&ws.db, &id(2))?);
    assert_eq!(query(&mut ws, "points.change", &input)?, receipt);
    input["name"] = json!("不同名称");
    assert!(query(&mut ws, "points.lookup", &input).is_err());
    assert!(query(&mut ws, "points.change", &input).is_err());
    let mut excerpt = json!({"id":id(1),"note":"welcome","anchor":"c".repeat(32),"revision":1});
    assert!(
        query(&mut ws, "points.excerpt", &excerpt)?["text"]
            .as_str()
            .unwrap()
            .contains("单精度")
    );
    excerpt["anchor"] = Value::Null;
    assert!(query(&mut ws, "points.excerpt", &excerpt).is_err());
    let links = backlinks(&ws.db, "welcome")?;
    assert_eq!(links.len(), 2);
    assert_eq!(links[1]["home"], true);
    Ok(())
}

#[test]
fn damaged_source_retains_judgment_but_cannot_count_as_new_evidence() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), true)?;
    let mut original = point(&ws, 1, "单精度");
    original["bindings"] = json!([whole(), paragraph()]);
    original["lit"] = json!(true);
    assert_eq!(query(&mut ws, "points.change", &original)?["version"], 2);
    std::fs::write(dir.path().join("notes/welcome.md"), "被其他程序写入")?;
    let snapshot = query(&mut ws, "points.list", &Value::Null)?;
    let stored = &snapshot["points"][0];
    assert_eq!(stored["lit"], true);
    assert_eq!(stored["bindings"][0]["state"], "missing");
    assert_eq!(stored["bindings"][1]["state"], "missing");
    let mut later = point(&ws, 2, "浮点数");
    later["bindings"] = json!([whole()]);
    later["lit"] = json!(true);
    assert!(query(&mut ws, "points.change", &later)?["rejected"].is_string());
    assert!(
        query(
            &mut ws,
            "points.excerpt",
            &json!({"id":id(1),"note":"welcome","anchor":null,"revision":1})
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn merge_protects_distinct_citations_and_moves_aliases_and_visits_once() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), true)?;
    let keep = point(&ws, 1, "保留");
    query(&mut ws, "points.change", &keep)?;
    let mut source = point(&ws, 2, "原问题");
    source["home"] = json!("welcome");
    source["question"] = json!("为什么舍入");
    source["lit"] = json!(true);
    source["bindings"] = json!([whole(), paragraph()]);
    source["references"] = json!([
        {"target":id(1),"context":"同一解释","evidence":{"note":"welcome","anchor":null}},
        {"target":id(1),"context":"同一解释","evidence":{"note":"welcome","anchor":"c".repeat(32)}}
    ]);
    assert_eq!(query(&mut ws, "points.change", &source)?["version"], 3);
    let impacts = backlinks(&ws.db, "welcome")?;
    let selected = json!({"id":id(2),"note":"welcome","anchor":"c".repeat(32),"revision":1,
        "kind":"range","start":2,"end":3,"citation":{"target":id(1),"context":"同一解释"}});
    assert_eq!(query(&mut ws, "points.read", &selected)?["state"], "ok");
    let mut stale_source = selected.clone();
    stale_source["start"] = json!(1);
    assert!(query(&mut ws, "points.read", &stale_source).is_err());
    stale_source = selected.clone();
    stale_source["citation"]["context"] = json!("已移除的说明");
    assert!(query(&mut ws, "points.read", &stale_source).is_err());
    assert_eq!(impacts[0]["evidenceCount"], 1);
    assert!(impacts[1]["evidenceHash"].is_string());
    let mut preview = query(
        &mut ws,
        "points.preview",
        &json!({"id":id(2),"target":id(1)}),
    )?;
    assert_eq!(preview["bindings"], 2);
    let mut third = point(&ws, 3, "另一个");
    third["references"] = json!([{"target":id(2),"context":"入边"}]);
    query(&mut ws, "points.change", &third)?;
    let mut merge = json!({"action":"merge","id":id(2),"target":id(1),"token":preview["token"],
        "base":version(&ws.db)?,"library":ws.id,"requestId":id(104)});
    assert!(query(&mut ws, "points.change", &merge)?["rejected"].is_string());
    preview = query(
        &mut ws,
        "points.preview",
        &json!({"id":id(2),"target":id(1)}),
    )?;
    merge["token"] = preview["token"].clone();
    discovery::visit(
        &mut ws,
        "visit",
        &json!({"kind":"point","id":id(2),"source":id(80),"sequence":1,"elapsedMs":5000}),
    )?;
    let receipt = query(&mut ws, "points.change", &merge)?;
    assert_eq!(receipt["id"], id(1));
    assert!(query(&mut ws, "points.read", &selected).is_err());
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert_eq!(query(&mut ws, "points.change", &merge)?, receipt);
    let points = load(&ws, None)?;
    assert_eq!(points.len(), 2);
    assert!(!points[0].lit);
    assert_eq!(points[0].visits["count"], 1);
    assert_eq!(points[0].references.len(), 2);
    assert_eq!(points[0].references[0].target, id(1));
    assert_eq!(points[1].references[0].target, id(1));
    assert_eq!(points[0].home.as_deref(), Some("welcome"));
    assert_eq!(search(&ws, "为什么")?[0]["id"], id(1));
    assert_eq!(search(&ws, "原问题")?[0]["id"], id(1));
    let mut stale = point(&ws, 2, "不应复活");
    stale["requestId"] = json!(id(105));
    assert!(query(&mut ws, "points.change", &stale)?["rejected"].is_string());
    Ok(())
}
