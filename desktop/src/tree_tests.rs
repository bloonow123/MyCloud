use super::*;
use crate::store::Save;
use serde_json::{Value, json};
use std::fs;
use tempfile::tempdir;
use uuid::Uuid;

fn command(ws: &Workspace, key: u128, mut fields: Value) -> Change {
    fields["requestId"] = json!(Uuid::from_u128(key).to_string());
    fields["base"] = json!(ws.tree_version().unwrap());
    fields["library"] = json!(ws.id);
    serde_json::from_value(fields).unwrap()
}

fn add(ws: &mut Workspace, key: u128, parent: Option<&str>, name: &str) -> String {
    let request = command(
        ws,
        key,
        json!({"action":"create","parent":parent,"title":name}),
    );
    ws.change_tree(request).unwrap().id
}

fn siblings(ws: &Workspace, parent: Option<&str>) -> Vec<String> {
    ws.pages()
        .unwrap()
        .into_iter()
        .filter(|p| p.parent.as_deref() == parent)
        .enumerate()
        .map(|(i, p)| {
            assert_eq!(p.position, i as i64 + 1);
            p.title
        })
        .collect()
}

fn save(ws: &Workspace, key: u128, id: &str) -> Save {
    serde_json::from_value(json!({"library":ws.id,"id":id,"base":1,
        "requestId":Uuid::from_u128(key).to_string(),"text":"正文\r\n","assets":[]}))
    .unwrap()
}

#[test]
fn order_and_move_preserve_the_subtree_and_its_published_markdown() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), false)?;
    let a = add(&mut ws, 1, None, "甲");
    let b = add(&mut ws, 2, None, "乙");
    let c = add(&mut ws, 3, None, "丙");
    let child = add(&mut ws, 4, Some(&b), "子");
    let grandchild = add(&mut ws, 5, Some(&child), "孙");
    let version = ws.tree_version()?;
    ws.save(save(&ws, 6, &b)).unwrap();
    assert_eq!(ws.tree_version()?, version);
    let move_to = |id: &str, parent: Option<&str>, before: Option<&str>| json!({"action":"move","id":id,"parent":parent,"before":before});
    ws.change_tree(command(&ws, 7, move_to(&a, None, Some(&c))))
        .unwrap();
    assert_eq!(siblings(&ws, None), ["随手记", "乙", "甲", "丙"]);
    ws.change_tree(command(&ws, 8, move_to(&c, None, Some("scratch"))))
        .unwrap();
    assert_eq!(siblings(&ws, None), ["丙", "随手记", "乙", "甲"]);
    ws.change_tree(command(&ws, 9, move_to(&c, None, None)))
        .unwrap();
    let other = add(&mut ws, 10, Some(&a), "子");
    ws.change_tree(command(&ws, 11, move_to(&b, Some(&a), Some(&other))))
        .unwrap();
    ws.change_tree(command(
        &ws,
        12,
        json!({"action":"rename","id":b,"title":" 新名 "}),
    ))
    .unwrap();
    drop(ws);
    let ws = Workspace::open(dir.path(), None)?;
    assert_eq!(siblings(&ws, None), ["随手记", "甲", "丙"]);
    assert_eq!(siblings(&ws, Some(&a)), ["新名", "子"]);
    assert_eq!(siblings(&ws, Some(&b)), ["子"]);
    assert_eq!(siblings(&ws, Some(&child)), ["孙"]);
    assert!(ws.pages()?.iter().any(|p| p.id == grandchild));
    assert_eq!(ws.pages()?.iter().find(|p| p.id == b).unwrap().revision, 2);
    assert_eq!(
        fs::read(dir.path().join("notes").join(format!("{b}.md")))?,
        "正文\r\n".as_bytes()
    );
    Ok(())
}

#[test]
fn invalid_mutations_do_not_advance_the_version_or_leave_files() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), false)?;
    let a = add(&mut ws, 1, None, "甲");
    let b = add(&mut ws, 2, Some(&a), "乙");
    let c = add(&mut ws, 3, Some(&b), "丙");
    let old = ws.tree_version()?;
    let rows = serde_json::to_value(ws.pages()?)?;
    for fields in [
        json!({"action":"create","parent":null,"title":" 甲 "}),
        json!({"action":"create","parent":"missing","title":"x"}),
        json!({"action":"rename","id":"scratch","title":"甲"}),
        json!({"action":"rename","id":"scratch","title":"a\nb"}),
        json!({"action":"create","parent":null,"title":" "}),
        json!({"action":"create","parent":null,"title":"x".repeat(121)}),
        json!({"action":"move","id":a,"parent":a,"before":null}),
        json!({"action":"move","id":a,"parent":c,"before":null}),
        json!({"action":"move","id":a,"parent":null,"before":a}),
        json!({"action":"move","id":a,"parent":null,"before":b}),
        json!({"action":"move","id":"scratch","parent":"missing","before":null}),
    ] {
        assert!(ws.change_tree(command(&ws, 4, fields)).is_err());
    }
    let mut stale = command(&ws, 4, json!({"action":"rename","id":a,"title":"新"}));
    stale.base -= 1;
    assert!(ws.change_tree(stale).is_err());
    let mut foreign = command(&ws, 5, json!({"action":"rename","id":a,"title":"新"}));
    foreign.library = "another".into();
    assert!(ws.change_tree(foreign).is_err());
    assert_eq!(ws.tree_version()?, old);
    assert_eq!(serde_json::to_value(ws.pages()?)?, rows);
    assert_eq!(dir.path().join("notes").read_dir()?.count(), 5);
    Ok(())
}

#[test]
fn lost_receipt_is_reused_and_request_ids_cannot_cross_write_types() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), false)?;
    let req = command(
        &ws,
        1,
        json!({"action":"create","parent":null,"title":"子"}),
    );
    let sent = serde_json::to_value(&req)?;
    let result = ws.change_tree(req).unwrap();
    ws.change_tree(command(
        &ws,
        2,
        json!({"action":"rename","id":result.id,"title":"改名"}),
    ))
    .unwrap();
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert_eq!(
        ws.change_tree(serde_json::from_value(sent.clone())?)
            .unwrap(),
        result
    );
    assert_eq!(
        ws.lookup_tree(&serde_json::from_value(sent.clone())?)?,
        Some(result)
    );
    let mut changed = sent;
    changed["title"] = json!("其它");
    assert!(ws.change_tree(serde_json::from_value(changed)?).is_err());
    assert!(ws.save(save(&ws, 1, "scratch")).is_err());
    ws.save(save(&ws, 3, "scratch")).unwrap();
    assert!(
        ws.change_tree(command(
            &ws,
            3,
            json!({"action":"create","parent":null,"title":"另一篇"})
        ))
        .is_err()
    );
    assert_eq!(siblings(&ws, None), ["随手记", "改名"]);
    assert_eq!(ws.tree_version()?, 3);
    Ok(())
}

#[test]
fn creation_recovers_on_both_sides_of_file_publication_or_stops_on_unexpected_bytes() -> Checked<()>
{
    for phase in ["occupied", "accepted", "published", "external", "corrupt"] {
        let dir = tempdir()?;
        let mut ws = Workspace::create(dir.path(), false)?;
        let change = command(
            &ws,
            1,
            json!({"action":"create","parent":"scratch","title":"下页"}),
        );
        let (receipt, hash) = change.identify(&ws)?;
        let path = dir.path().join("notes").join(format!("{}.md", receipt.id));
        if phase == "occupied" {
            create(&path, b"")?;
            assert!(ws.change_tree(change).is_err());
            assert_eq!(ws.tree_version()?, 1);
            assert!(fs::read(path)?.is_empty());
            continue;
        }
        ws.db.execute(
            "INSERT INTO tree_operations(request,fingerprint,action,note,tree_version,pending)
            VALUES(?,?,'create',?,2,?)",
            params![
                receipt.request_id,
                hash,
                receipt.id,
                serde_json::to_string(&change)?
            ],
        )?;
        match phase {
            "published" => create(&path, b"")?,
            "external" => create(&path, b"do not overwrite")?,
            "corrupt" => {
                ws.db
                    .execute("UPDATE tree_operations SET fingerprint='bad'", [])?;
            }
            _ => {}
        }
        drop(ws);
        if phase == "external" || phase == "corrupt" {
            assert!(Workspace::open(dir.path(), None).is_err());
            if phase == "external" {
                assert_eq!(fs::read(path)?, b"do not overwrite");
            } else {
                assert!(!path.exists());
            }
            continue;
        }
        for _ in 0..2 {
            let mut ws = Workspace::open(dir.path(), None)?;
            assert_eq!(ws.tree_version()?, 2);
            assert_eq!(siblings(&ws, Some("scratch")), ["下页"]);
            assert_eq!(ws.lookup_tree(&change)?.as_ref(), Some(&receipt));
            assert!(fs::read(&path)?.is_empty());
        }
    }
    Ok(())
}

fn change_text(ws: &mut Workspace, key: u128, id: &str, text: &str) -> Checked<()> {
    let (base, _) = crate::store::document(ws, id)?;
    let request = serde_json::from_value(json!({"library":ws.id,"id":id,"base":base,
        "requestId":Uuid::from_u128(key).to_string(),"text":text,"assets":[]}))?;
    ws.save(request).unwrap();
    Ok(())
}

fn removal(ws: &mut Workspace, id: &str, parent: Option<&str>) -> Checked<Value> {
    let info = organize::query(ws, "organize.deletion", &json!({"id":id}))?;
    Ok(
        json!({"action":"delete","id":id,"token":info["token"],"revision":info["revision"],"parent":parent}),
    )
}

#[test]
fn delete_rechecks_impact_rehomes_only_direct_children_and_restore_preserves_identity()
-> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), false)?;
    let parent = add(&mut ws, 1, None, "上级");
    let a = add(&mut ws, 2, Some(&parent), "甲");
    add(&mut ws, 3, Some(&parent), "乙");
    add(&mut ws, 4, Some(&a), "孙");
    add(&mut ws, 5, Some("scratch"), "甲");
    change_text(&mut ws, 6, &parent, "原文明细")?;
    let first = removal(&mut ws, &parent, None)?;
    change_text(&mut ws, 7, "scratch", &format!("[入口]({parent}.md)"))?;
    assert!(ws.change_tree(command(&ws, 8, first)).is_err());
    for invalid in [Some(a.as_str()), Some("scratch")] {
        let change = removal(&mut ws, &parent, invalid)?;
        assert!(ws.change_tree(command(&ws, 9, change)).is_err());
    }
    let change = removal(&mut ws, &parent, None)?;
    let deleted = command(&ws, 10, change);
    let sent = serde_json::to_value(&deleted)?;
    let receipt = ws.change_tree(deleted).unwrap();
    assert!(ws.read(&parent).is_err());
    assert_eq!(siblings(&ws, None), ["随手记", "甲", "乙"]);
    assert_eq!(siblings(&ws, Some(&a)), ["孙"]);
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert_eq!(
        ws.lookup_tree(&serde_json::from_value(sent)?)?,
        Some(receipt)
    );
    let trash = organize::query(&mut ws, "organize.trash", &json!({}))?;
    assert_eq!(trash["notes"][0]["id"], parent);
    add(&mut ws, 11, None, "上级");
    let restore = |title: &str| json!({"action":"restore","id":parent,"title":title,"parent":null});
    assert!(ws.change_tree(command(&ws, 12, restore("上级"))).is_err());
    ws.change_tree(command(&ws, 13, restore("复原"))).unwrap();
    assert_eq!(
        crate::store::document(&ws, &parent)?,
        (3, "原文明细".to_owned())
    );
    assert_eq!(siblings(&ws, None), ["随手记", "甲", "乙", "上级", "复原"]);
    assert!(siblings(&ws, Some(&parent)).is_empty());
    Ok(())
}

#[test]
fn an_empty_active_tree_is_not_an_uninitialized_library() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), false)?;
    let change = removal(&mut ws, "scratch", None)?;
    ws.change_tree(command(&ws, 1, change)).unwrap();
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert!(ws.pages()?.is_empty());
    assert!(ws.save(save(&ws, 2, "scratch")).is_err());
    ws.change_tree(command(
        &ws,
        3,
        json!({"action":"restore","id":"scratch","title":"随手记","parent":null}),
    ))
    .unwrap();
    assert!(ws.save(save(&ws, 2, "scratch")).is_err());
    Ok(())
}

fn extraction(ws: &mut Workspace) -> Checked<Change> {
    let info = organize::query(
        ws,
        "organize.extraction",
        &json!({"id":"scratch","start":1}),
    )?;
    Ok(command(
        ws,
        4,
        json!({"action":"extract","id":"scratch","start":1,"title":"子[一]",
        "revision":info["revision"],"token":info["token"]}),
    ))
}

#[test]
fn extraction_preserves_line_endings_and_resumes_at_both_publish_boundaries() -> Checked<()> {
    for phase in ["normal", "intent", "child", "both", "external", "corrupt"] {
        let dir = tempdir()?;
        let mut ws = Workspace::create(dir.path(), false)?;
        let notes = dir.path().join("notes");
        let source = notes.join("scratch.md");
        let target = add(&mut ws, 1, None, "目标");
        let text = format!("前言📝\r\n# 章节\n[入口]({target}.md)\r\n\r\n# 下一章\n说明");
        change_text(&mut ws, 2, "scratch", &text)?;
        let change = extraction(&mut ws)?;
        let (receipt, hash) = change.identify(&ws)?;
        let child = notes.join(format!("{}.md", receipt.id));
        if phase == "normal" {
            let replay = serde_json::to_value(&change)?;
            assert_eq!(ws.change_tree(change).unwrap(), receipt);
            assert_eq!(
                ws.change_tree(serde_json::from_value(replay)?).unwrap(),
                receipt
            );
        } else {
            let pending = change.prepare(&ws, &receipt, &hash)?.unwrap();
            let mut data: Value = serde_json::from_str(&pending)?;
            if phase == "corrupt" {
                data[1]["mapping"] = json!([["unexpected"]]);
            }
            ws.db.execute(
                "INSERT INTO tree_operations VALUES(?,?,'extract',?,?,?)",
                params![
                    receipt.request_id,
                    hash,
                    receipt.id,
                    receipt.tree_version,
                    data.to_string()
                ],
            )?;
            let batch = data[1]["batch"].as_str().unwrap();
            if matches!(phase, "child" | "both") {
                fs::rename(notes.join(format!(".{batch}-{}.md", receipt.id)), &child)?;
            }
            if phase == "both" {
                fs::rename(notes.join(format!(".{batch}-scratch.md")), &source)?;
            }
            if phase == "external" {
                fs::write(&source, b"other")?;
            }
        }
        drop(ws);
        if matches!(phase, "external" | "corrupt") {
            assert!(Workspace::open(dir.path(), None).is_err());
            assert!(!child.exists());
            if phase == "external" {
                assert_eq!(fs::read(&source)?, b"other");
            } else {
                assert_eq!(fs::read_to_string(&source)?, text);
            }
            continue;
        }
        let ws = Workspace::open(dir.path(), None)?;
        assert_eq!(ws.tree_version()?, 3);
        assert_eq!(siblings(&ws, Some("scratch")), ["子[一]"]);
        assert_eq!(
            fs::read_to_string(&child)?,
            format!("# 章节\n[入口]({target}.md)")
        );
        assert_eq!(
            fs::read_to_string(&source)?,
            format!(
                "前言📝\r\n[子\\[一\\]]({}.md)\r\n\r\n# 下一章\n说明",
                receipt.id
            )
        );
        let links = crate::references::backlinks(&ws.db, &target)?;
        assert_eq!(links[0]["id"], receipt.id);
        assert_eq!(links[0]["line"], 1);
    }
    Ok(())
}

#[test]
fn a_new_anchor_stops_an_older_section_confirmation_before_publication() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), false)?;
    let original = "开头\n# 章节\n正文";
    change_text(&mut ws, 1, "scratch", original)?;
    let change = extraction(&mut ws)?;
    crate::references::query(
        &ws,
        "anchors",
        &json!({"id":"scratch","revision":2,"kind":"range",
        "start":2,"end":3,"anchor":"12345678901234567890123456789012"}),
    )?;
    assert!(ws.change_tree(change).is_err());
    assert_eq!(ws.tree_version()?, 1);
    assert_eq!(
        fs::read_to_string(dir.path().join("notes/scratch.md"))?,
        original
    );
    assert_eq!(ws.pages()?.len(), 1);
    Ok(())
}

#[test]
fn extraction_reuses_registered_images_but_not_out_of_section_definitions() -> Checked<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), false)?;
    let bytes = b"GIF89a-test";
    let name = format!("{}.gif", digest(bytes));
    let inline = format!("![图](assets/{name})");
    let text = format!("{inline}\n# 章节\n![图][ref]\n\n# 其他\n[ref]: assets/{name}");
    let request = serde_json::from_value(json!({"library":ws.id,"id":"scratch","base":1,
        "requestId":Uuid::from_u128(1).to_string(),"text":text,
        "assets":[{"name":name,"data":STANDARD.encode(bytes)}]}))?;
    ws.save(request).unwrap();
    assert!(extraction(&mut ws).is_err());
    // Reverse the dependency: the child still uses the same asset, but
    // taking its definition would break one of two copies in the parent.
    let original = format!("{inline} ![图][ref]\n# 章节\n{inline}\n\n[ref]: assets/{name}");
    change_text(&mut ws, 2, "scratch", &original)?;
    assert!(extraction(&mut ws).is_err());
    assert_eq!(crate::store::document(&ws, "scratch")?.1, original);
    assert_eq!(ws.pages()?.len(), 1);
    change_text(
        &mut ws,
        3,
        "scratch",
        &format!("{inline}\r\n# 章节\n{inline}\r\n# 下一章\n{inline}"),
    )?;
    let command = extraction(&mut ws)?;
    let child = ws.change_tree(command).unwrap().id;
    assert_eq!(
        crate::store::document(&ws, &child)?.1,
        format!("# 章节\n{inline}")
    );
    assert_eq!(fs::read_dir(dir.path().join("notes/assets"))?.count(), 1);
    assert!(ws.read(&child).is_ok());
    assert!(ws.read("scratch").is_ok());
    Ok(())
}

fn purge_command(ws: &mut Workspace, key: u128, id: &str) -> Checked<Change> {
    let info = organize::query(ws, "organize.purge", &json!({"id":id}))?;
    Ok(command(
        ws,
        key,
        json!({"action":"purge","id":id,"revision":info["revision"],"token":info["token"]}),
    ))
}

#[test]
fn purge_removes_files_orphan_assets_and_blocks_point_dependencies() -> Checked<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), false)?;
    let victim = add(&mut ws, 1, None, "待清页");
    let child = add(&mut ws, 2, Some(&victim), "已删子页");
    let keeper = add(&mut ws, 3, None, "保留页");

    let only_bytes = b"GIF89a-only";
    let only_img = format!("{}.gif", digest(only_bytes));
    let shared_bytes = b"GIF89a-shared";
    let shared_img = format!("{}.gif", digest(shared_bytes));

    ws.save(serde_json::from_value(json!({
        "library":ws.id,"id":victim,"base":1,"requestId":Uuid::from_u128(4).to_string(),
        "text":format!("正文\n![独](assets/{only_img})\n![共](assets/{shared_img})"),
        "assets":[
            {"name":only_img,"data":STANDARD.encode(only_bytes)},
            {"name":shared_img,"data":STANDARD.encode(shared_bytes)}
        ]
    }))?)
    .unwrap();
    ws.save(serde_json::from_value(json!({
        "library":ws.id,"id":keeper,"base":1,"requestId":Uuid::from_u128(5).to_string(),
        "text":format!("引用 [旧页]({victim}.md) 和 ![共](assets/{shared_img})"),
        "assets":[]
    }))?)
    .unwrap();
    crate::discovery::visit(
        &mut ws,
        "visit",
        &json!({"kind":"page","id":victim,"source":Uuid::from_u128(6).to_string(),"sequence":1,"elapsedMs":1500}),
    )?;

    // Active point bound to victim, plus a merged point whose tombstone home points to victim.
    let p_active = Uuid::from_u128(70).to_string();
    let p_merged = Uuid::from_u128(71).to_string();
    let p_target = Uuid::from_u128(72).to_string();
    let lib = ws.id.clone();
    crate::points::query(
        &mut ws,
        "points.change",
        &json!({
            "library":lib,"action":"put","base":1,"id":p_active,"requestId":Uuid::from_u128(7).to_string(),
            "name":"依赖点","question":"","lit":true,"home":victim,"aliases":[],
            "bindings":[{"note":victim,"anchor":null,"revision":2}],"references":[]
        }),
    )?;
    crate::points::query(
        &mut ws,
        "points.change",
        &json!({
            "library":lib,"action":"put","base":2,"id":p_merged,"requestId":Uuid::from_u128(8).to_string(),
            "name":"将合并点","question":"","lit":false,"home":victim,"aliases":[],
            "bindings":[],"references":[]
        }),
    )?;
    crate::points::query(
        &mut ws,
        "points.change",
        &json!({
            "library":lib,"action":"put","base":3,"id":p_target,"requestId":Uuid::from_u128(9).to_string(),
            "name":"目标点","question":"","lit":false,"home":keeper,"aliases":[],
            "bindings":[],"references":[]
        }),
    )?;
    let merge_info = crate::points::query(
        &mut ws,
        "points.preview",
        &json!({"id":p_merged,"target":p_target}),
    )?;
    crate::points::query(
        &mut ws,
        "points.change",
        &json!({
            "library":lib,"action":"merge","base":4,"id":p_merged,"requestId":Uuid::from_u128(10).to_string(),
            "target":p_target,"token":merge_info["token"]
        }),
    )?;

    // Trash child first (so its trashed parent points to victim), then trash victim.
    let del_child = removal(&mut ws, &child, None)?;
    ws.change_tree(command(&ws, 11, del_child)).unwrap();
    let del_victim = removal(&mut ws, &victim, None)?;
    ws.change_tree(command(&ws, 12, del_victim)).unwrap();

    // Blocked while active point depends on victim.
    let preview = organize::query(&mut ws, "organize.purge", &json!({"id":victim}))?;
    assert!(preview["blocked"].is_string());
    assert_eq!(preview["blockingPoints"].as_array().unwrap().len(), 2);
    assert_eq!(preview["backlinks"].as_array().unwrap().len(), 1);
    assert_eq!(preview["orphanAssets"], 1);
    let blocked_req = command(
        &ws,
        13,
        json!({"action":"purge","id":victim,"revision":preview["revision"],"token":preview["token"]}),
    );
    assert!(ws.change_tree(blocked_req).is_err());

    // Unbind active point from victim; merged tombstone still holds home=victim.
    crate::points::query(
        &mut ws,
        "points.change",
        &json!({
            "library":lib,"action":"put","base":5,"id":p_active,"requestId":Uuid::from_u128(14).to_string(),
            "name":"依赖点","question":"","lit":false,"home":keeper,"aliases":[],
            "bindings":[],"references":[]
        }),
    )?;
    let ready = organize::query(&mut ws, "organize.purge", &json!({"id":victim}))?;
    assert!(ready["blocked"].is_null());
    assert!(ready["blockingPoints"].as_array().unwrap().is_empty());
    assert_eq!(ready["orphanAssets"], 1);
    let req = purge_command(&mut ws, 15, &victim)?;
    let replay = serde_json::to_value(&req)?;
    let receipt = ws.change_tree(req).unwrap();
    assert_eq!(
        ws.change_tree(serde_json::from_value(replay)?).unwrap(),
        receipt
    );

    // Files and metadata cleaned up; shared image and trashed child preserved.
    assert!(
        !dir.path()
            .join("notes")
            .join(format!("{victim}.md"))
            .exists()
    );
    assert!(!dir.path().join("notes/assets").join(&only_img).exists());
    assert!(dir.path().join("notes/assets").join(&shared_img).exists());
    assert!(
        ws.db
            .prepare("SELECT 1 FROM purged_notes WHERE id=?")?
            .exists([&victim])?
    );
    let removed = ws
        .db
        .prepare("SELECT name FROM purged_assets WHERE note=?")?
        .query_map([&victim], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(removed, [only_img]);
    assert!(
        !ws.db
            .prepare("SELECT 1 FROM visits WHERE kind='page' AND subject=?")?
            .exists([&victim])?
    );
    assert!(
        !ws.db
            .prepare("SELECT 1 FROM operations WHERE note=?")?
            .exists([&victim])?
    );

    // Reopening verifies full DB & disk integrity; trashed child can still be restored.
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    ws.change_tree(command(
        &ws,
        16,
        json!({"action":"restore","id":child,"title":"已删子页","parent":null}),
    ))
    .unwrap();
    assert!(ws.pages()?.iter().any(|p| p.id == child));

    // Keeping existing dead link works, adding a new link to purged page is rejected.
    change_text(
        &mut ws,
        17,
        &keeper,
        &format!("更新后仍含 [旧页]({victim}.md) 和 ![共](assets/{shared_img})"),
    )?;
    let (rev, _) = crate::store::document(&ws, &keeper)?;
    let bad_link = serde_json::from_value(json!({
        "library":ws.id,"id":keeper,"base":rev,"requestId":Uuid::from_u128(18).to_string(),
        "text":format!("更新后仍含 [旧页]({victim}.md) 和 [再引]({victim}.md) ![共](assets/{shared_img})"),
        "assets":[]
    }))?;
    assert!(ws.save(bad_link).is_err());

    // Purging every remaining page leaves a valid reopenable workspace.
    for (k, id) in [(19, "scratch"), (20, keeper.as_str()), (21, child.as_str())] {
        let del = removal(&mut ws, id, None)?;
        ws.change_tree(command(&ws, k * 2, del)).unwrap();
        let req = purge_command(&mut ws, k * 2 + 1, id)?;
        // Unbind p_active & p_target home before purging keeper.
        if id == keeper {
            let lib = ws.id.clone();
            crate::points::query(
                &mut ws,
                "points.change",
                &json!({
                    "library":lib,"action":"put","base":6,"id":p_active,"requestId":Uuid::from_u128(50).to_string(),
                    "name":"依赖点","question":"","lit":false,"home":null,"aliases":[],
                    "bindings":[],"references":[]
                }),
            )?;
            crate::points::query(
                &mut ws,
                "points.change",
                &json!({
                    "library":lib,"action":"put","base":7,"id":p_target,"requestId":Uuid::from_u128(51).to_string(),
                    "name":"目标点","question":"","lit":false,"home":null,"aliases":[],
                    "bindings":[],"references":[]
                }),
            )?;
            let req = purge_command(&mut ws, k * 2 + 1, id)?;
            ws.change_tree(req).unwrap();
        } else {
            ws.change_tree(req).unwrap();
        }
    }
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert!(ws.pages()?.is_empty());
    let fresh = add(&mut ws, 99, None, "全新开始");
    assert_eq!(ws.pages()?.len(), 1);
    assert_eq!(ws.pages()?[0].id, fresh);
    Ok(())
}

#[test]
fn purge_recovers_across_crash_boundaries_and_stops_on_external_edits() -> Checked<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    for phase in [
        "accepted",
        "md_removed",
        "asset_removed",
        "external",
        "external_image",
        "corrupt",
    ] {
        let dir = tempdir()?;
        let mut ws = Workspace::create(dir.path(), false)?;
        let victim = add(&mut ws, 1, None, "待删");
        let bytes = b"GIF89a-crash";
        let image = format!("{}.gif", digest(bytes));
        ws.save(serde_json::from_value(json!({
            "library":ws.id,"id":victim,"base":1,"requestId":Uuid::from_u128(2).to_string(),
            "text":format!("![图](assets/{image})"),
            "assets":[{"name":image,"data":STANDARD.encode(bytes)}]
        }))?)
        .unwrap();
        let del = removal(&mut ws, &victim, None)?;
        ws.change_tree(command(&ws, 3, del)).unwrap();
        let req = purge_command(&mut ws, 4, &victim)?;
        let (receipt, hash) = req.identify(&ws)?;
        let pending = req.prepare(&ws, &receipt, &hash)?.unwrap();
        let mut data: Value = serde_json::from_str(&pending)?;
        if phase == "corrupt" {
            data[1]["seal"] = json!("bad");
        }
        ws.db.execute(
            "INSERT INTO tree_operations(request,fingerprint,action,note,tree_version,pending)
            VALUES(?,?,'purge',?,?,?)",
            params![
                receipt.request_id,
                hash,
                receipt.id,
                receipt.tree_version,
                data.to_string()
            ],
        )?;
        let md = dir.path().join("notes").join(format!("{victim}.md"));
        let img = dir.path().join("notes/assets").join(&image);
        match phase {
            "md_removed" => fs::remove_file(&md)?,
            "asset_removed" => {
                fs::remove_file(&md)?;
                fs::remove_file(&img)?;
            }
            "external" => fs::write(&md, b"edited externally")?,
            "external_image" => fs::write(&img, b"changed image")?,
            _ => {}
        }
        drop(ws);
        if matches!(phase, "external" | "external_image" | "corrupt") {
            assert!(Workspace::open(dir.path(), None).is_err(), "{phase}");
            assert!(md.exists());
            assert!(img.exists());
            if phase == "external" {
                assert_eq!(fs::read(&md)?, b"edited externally");
            } else if phase == "external_image" {
                assert_eq!(fs::read(&img)?, b"changed image");
                assert_eq!(fs::read_to_string(&md)?, format!("![图](assets/{image})"));
            }
            continue;
        }
        for _ in 0..2 {
            let mut ws = Workspace::open(dir.path(), None)?;
            assert!(!md.exists());
            assert!(!img.exists());
            assert!(
                ws.db
                    .prepare("SELECT 1 FROM purged_notes WHERE id=?")?
                    .exists([&victim])?
            );
            assert!(
                ws.db
                    .prepare("SELECT 1 FROM purged_assets WHERE note=? AND name=?")?
                    .exists([&victim, &image])?
            );
            assert_eq!(ws.lookup_tree(&req)?.as_ref(), Some(&receipt));
        }
    }
    Ok(())
}

#[test]
fn islands_pin_unpin_follow_hierarchy_moves_trash_restore_and_purge() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::create(dir.path(), false)?;
    let root_a = add(&mut ws, 1, None, "数学");
    let root_b = add(&mut ws, 2, None, "计算机");
    let child_a = add(&mut ws, 3, Some(&root_a), "数值分析");
    let grand = add(&mut ws, 4, Some(&child_a), "浮点数");

    let is_island = |ws: &Workspace, id: &str| -> bool {
        ws.pages()
            .unwrap()
            .into_iter()
            .find(|p| p.id == id)
            .unwrap()
            .island
    };

    // Depth-3 page cannot be pinned as an island.
    assert!(
        ws.change_tree(command(
            &ws,
            10,
            json!({"action":"island","id":grand,"pinned":true})
        ))
        .is_err()
    );

    // Pinning depth-2 page auto-pins its depth-1 parent, and replay is idempotent.
    let pin_req = command(
        &ws,
        11,
        json!({"action":"island","id":child_a,"pinned":true}),
    );
    let pin_replay = serde_json::to_value(&pin_req)?;
    let receipt = ws.change_tree(pin_req).unwrap();
    assert_eq!(
        ws.change_tree(serde_json::from_value(pin_replay)?).unwrap(),
        receipt
    );
    assert!(is_island(&ws, &root_a));
    assert!(is_island(&ws, &child_a));
    assert!(!is_island(&ws, &root_b));

    // Moving pinned root_a under root_b makes root_a depth-2 (auto-pins root_b) and clears now-depth-3 child_a.
    ws.change_tree(command(
        &ws,
        12,
        json!({"action":"move","id":root_a,"parent":root_b,"before":null}),
    ))
    .unwrap();
    assert!(is_island(&ws, &root_b));
    assert!(is_island(&ws, &root_a));
    assert!(!is_island(&ws, &child_a));

    // Moving pinned root_a back to root keeps it pinned as a mother island; unpinning root_b clears nothing else.
    ws.change_tree(command(
        &ws,
        13,
        json!({"action":"move","id":root_a,"parent":null,"before":null}),
    ))
    .unwrap();
    assert!(is_island(&ws, &root_a));
    assert!(is_island(&ws, &root_b));

    // Pin child_a again, then unpin root_a -> clears root_a AND its active pinned child_a.
    ws.change_tree(command(
        &ws,
        14,
        json!({"action":"island","id":child_a,"pinned":true}),
    ))
    .unwrap();
    assert!(is_island(&ws, &child_a));
    ws.change_tree(command(
        &ws,
        15,
        json!({"action":"island","id":root_a,"pinned":false}),
    ))
    .unwrap();
    assert!(!is_island(&ws, &root_a));
    assert!(!is_island(&ws, &child_a));

    // Pin root_b, move to trash, restore to depth 2 under root_a -> restored as island and auto-pins root_a.
    let del_b = removal(&mut ws, &root_b, None)?;
    ws.change_tree(command(&ws, 16, del_b)).unwrap();
    ws.change_tree(command(
        &ws,
        17,
        json!({"action":"restore","id":root_b,"title":"计算机","parent":root_a}),
    ))
    .unwrap();
    assert!(is_island(&ws, &root_b));
    assert!(is_island(&ws, &root_a));

    // Move pinned root_b to trash again and restore to depth 3 under child_a -> clears its island flag.
    let del_b2 = removal(&mut ws, &root_b, None)?;
    ws.change_tree(command(&ws, 18, del_b2)).unwrap();
    ws.change_tree(command(
        &ws,
        19,
        json!({"action":"restore","id":root_b,"title":"计算机","parent":child_a}),
    ))
    .unwrap();
    assert!(!is_island(&ws, &root_b));

    // Pinning and purging a page clears map_islands cleanly without FK errors.
    ws.change_tree(command(
        &ws,
        20,
        json!({"action":"island","id":"scratch","pinned":true}),
    ))
    .unwrap();
    let del_s = removal(&mut ws, "scratch", None)?;
    ws.change_tree(command(&ws, 21, del_s)).unwrap();
    let purge_s = purge_command(&mut ws, 22, "scratch")?;
    ws.change_tree(purge_s).unwrap();
    assert!(
        !ws.db
            .prepare("SELECT 1 FROM map_islands WHERE note='scratch'")?
            .exists([])?
    );
    drop(ws);
    Workspace::open(dir.path(), None)?;
    Ok(())
}
