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
