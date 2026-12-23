use super::*;
use crate::{discovery, organize, points};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use tempfile::tempdir;
use uuid::Uuid;

fn key(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

#[test]
fn restore_keeps_authoritative_data_but_not_device_state() -> Checked<()> {
    let source = tempdir()?;
    let mut ws = Workspace::with_scratch(source.path(), &[])?;
    let photo = b"GIF89a-test";
    let image = format!("{}.gif", digest(photo));
    let body = format!("原文🙂\r\n\r\n![图](assets/{image})\r\n");
    let save = json!({"library":ws.id,"id":"scratch","requestId":key(1),"base":1,"text":body,
        "assets":[{"name":image,"data":STANDARD.encode(photo)}]});
    ws.save(serde_json::from_value(save.clone())?).unwrap();
    let create_page = json!({"library":ws.id,"action":"create","requestId":key(2),"base":1,"parent":"scratch","title":"第二页"});
    ws.change_tree(serde_json::from_value(create_page)?)
        .unwrap();
    let child = ws.pages()?[1].id.clone();
    ws.save(serde_json::from_value(
        json!({"library":ws.id,"id":child,"requestId":key(3),"base":1,
        "text":"[来源](scratch.md)","assets":[]}),
    )?)
    .unwrap();
    let issue = json!({"action":"put","id":key(5),"library":ws.id,"requestId":key(4),"base":1,
        "name":"灰点","description":"哪里不懂？","binding":null});
    assert_eq!(
        points::query(&mut ws, "points.change", &issue)?["version"],
        2
    );
    let point = json!({"action":"put","id":key(7),"library":ws.id,"requestId":key(6),"base":2,
        "name":"亮点","description":"",
        "binding":{"note":"scratch","anchor":"a".repeat(32),"kind":"range","start":0,"end":1,"revision":2}});
    assert_eq!(
        points::query(&mut ws, "points.change", &point)?["version"],
        3
    );
    let link = format!("[灰点](mc:{}/{})", key(7), key(5));
    let body = body.replacen("原文🙂", &format!("原文🙂{link}"), 1);
    ws.save(serde_json::from_value(
        json!({"library":ws.id,"id":"scratch","requestId":key(41),"base":2,
        "text":body,"assets":[],"edits":[{"from":4,"to":4,"insert":link}]}),
    )?)
    .unwrap();
    let before = snapshot(&ws, &ws.id)?;
    discovery::visit(
        &mut ws,
        "visit",
        &json!({"kind":"point","id":key(7),"sequence":1,"source":key(8),"elapsedMs":1900}),
    )?;
    let graph = points::query(&mut ws, "points.list", &Value::Null)?;
    let dir = tempdir()?;
    let info = export(&ws, dir.path(), &ws.id)?;
    assert_ne!(info.digest, before.digest);
    assert_eq!(info.content, before.content);
    assert_eq!(info.pages, 2);
    assert_eq!(info.assets, 1);
    assert_eq!(info, verify(dir.path())?);
    assert!(!dir.path().join("mycloud.sqlite3").exists());
    let copy = tempdir()?;
    let mut restored = materialize(dir.path(), copy.path())?;
    assert_ne!(restored.id, ws.id);
    assert!(!copy.path().join("notes").exists());
    assert_eq!(
        restored
            .db
            .query_row("SELECT count(*) FROM point_references", [], |r| r
                .get::<_, i64>(0))?,
        1
    );
    assert_eq!(
        points::query(&mut restored, "points.list", &Value::Null)?,
        graph
    );
    assert_eq!(
        store::document(&restored, "scratch")?.1.as_bytes(),
        body.as_bytes()
    );
    assert_eq!(fs::read(copy.path().join("assets").join(&image))?, photo);
    assert_eq!(restored.pages()?[1].parent.as_deref(), Some("scratch"));
    assert_eq!(restored.tree_version()?, 2);
    assert!(
        restored
            .db
            .prepare("SELECT 1 FROM note_links WHERE source=? AND target='scratch'")?
            .exists([&child])?
    );
    for table in [
        "operations",
        "tree_operations",
        "point_operations",
        "visit_sources",
    ] {
        assert!(
            !restored
                .db
                .prepare(&format!("SELECT 1 FROM {table}"))?
                .exists([])?
        );
    }
    assert!(restored.save(serde_json::from_value(save)?).is_err());
    let again = tempdir()?;
    assert_eq!(export(&restored, again.path(), &ws.id)?, info);
    drop(restored);
    let mut reopened = Workspace::open(copy.path(), None)?;
    let rename = json!({"library":reopened.id,"action":"rename","requestId":key(9),"base":2,"id":child,"title":"改名"});
    reopened
        .change_tree(serde_json::from_value(rename)?)
        .unwrap();
    reopened.reconnect()?;
    assert_eq!(reopened.tree_version()?, 3);
    Ok(())
}

#[test]
fn empty_tree_and_deleted_original_survive_but_temporary_files_do_not() -> Checked<()> {
    let source = tempdir()?;
    let mut ws = Workspace::with_scratch(source.path(), &[])?;
    let body = "原文依据";
    ws.save(serde_json::from_value(
        json!({"library":ws.id,"id":"scratch","requestId":key(3),"base":1,
        "text":body,"assets":[]}),
    )?)
    .unwrap();
    let anchor = "a".repeat(32);
    references::query(
        &ws,
        "anchors",
        &json!({"id":"scratch","anchor":anchor,"base":2,"kind":"range","start":0,"end":1}),
    )?;
    let deletion = organize::query(&mut ws, "organize.deletion", &json!({"id":"scratch"}))?;
    ws.change_tree(serde_json::from_value(
        json!({"library":ws.id,"action":"delete","requestId":key(1),
        "base":1,"id":"scratch","parent":null,"revision":2,"token":deletion["token"]}),
    )?)
    .unwrap();
    let stage = format!("assets/.{}-{}.png", "a".repeat(32), "b".repeat(64));
    create(&source.path().join(&stage), b"not accepted")?;
    let transfer = "assets/.mycloud-receive-1234567890abcdEf";
    create(&source.path().join(transfer), b"incomplete")?;
    let dir = tempdir()?;
    export(&ws, dir.path(), &ws.id)?;
    assert!(!dir.path().join(&stage).exists());
    assert!(
        !dir.path()
            .join("assets/.mycloud-receive-1234567890abcdEf")
            .exists()
    );
    fs::remove_dir(dir.path().join("assets"))?; // Git omits empty directories.
    let copy = tempdir()?;
    let mut restored = materialize(dir.path(), copy.path())?;
    assert!(restored.pages()?.is_empty());
    let deleted = references::binding(&restored.db, "scratch", Some(&anchor), body)?;
    assert_eq!(deleted["revision"], 2);
    assert_eq!(deleted["state"], "deleted");
    assert_eq!(
        organize::query(&mut restored, "organize.trash", &json!({}))?["notes"][0]["id"],
        "scratch"
    );
    let change = json!({"library":restored.id,"action":"restore","requestId":key(2),"base":2,"id":"scratch","parent":null,"title":"还原"});
    restored
        .change_tree(serde_json::from_value(change)?)
        .unwrap();
    assert_eq!(restored.pages()?[0].id, "scratch");
    let active = references::binding(&restored.db, "scratch", Some(&anchor), body)?;
    assert_eq!(active["revision"], 3);
    assert_eq!(active["state"], "ok");
    Ok(())
}

#[test]
fn extra_or_damaged_payloads_do_not_create_a_restored_database() -> Checked<()> {
    let source = tempdir()?;
    let ws = Workspace::with_scratch(source.path(), &[])?;
    let dir = tempdir()?;
    export(&ws, dir.path(), &ws.id)?;
    assert!(export(&ws, dir.path(), &ws.id).is_err());
    let copy = tempdir()?;
    create(&copy.path().join("keep.md"), b"existing")?;
    assert!(materialize(dir.path(), copy.path()).is_err());
    assert_eq!(fs::read(copy.path().join("keep.md"))?, b"existing");
    let clean = tempdir()?;
    fs::write(dir.path().join("notes/scratch.md"), b"unexpected")?;
    assert!(materialize(dir.path(), clean.path()).is_err());
    assert!(clean.path().read_dir()?.next().is_none());
    fs::write(dir.path().join("notes/scratch.md"), b"")?;
    let outside = source.path().join("assets/unknown.md");
    create(&outside, b"only copy")?;
    let next = tempdir()?;
    assert!(export(&ws, next.path(), &ws.id).is_err());
    assert!(!next.path().join(MANIFEST).exists());
    fs::hard_link(&outside, dir.path().join("notes/unknown.md"))?;
    assert!(verify(dir.path()).is_err());
    assert_eq!(fs::read(outside)?, b"only copy");
    Ok(())
}

#[test]
fn checksums_alone_cannot_authorize_untrusted_paths_or_bindings() -> Checked<()> {
    let source = tempdir()?;
    let ws = Workspace::with_scratch(source.path(), &[])?;
    for (table, bad) in [
        (
            "pages.json",
            r#"[{"deleted_at":null,"digest":"x","id":"../outside","parent":null,"position":1,"revision":1,"title":"test"}]"#,
        ),
        (
            "anchors.json",
            r#"[{"end":900,"id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","kind":"range","note":"scratch","revision":1,"start":0,"state":"ok"}]"#,
        ),
        (
            "visits.json",
            r#"[{"day":0,"duration_ms":1,"entries":1,"first_ms":1,"kind":"page","last_ms":2,"subject":"missing"}]"#,
        ),
    ] {
        let dir = tempdir()?;
        export(&ws, dir.path(), &ws.id)?;
        let bytes = format!("[\n{}\n]\n", &bad[1..bad.len() - 1]);
        fs::write(dir.path().join(table), &bytes)?;
        let file = dir.path().join(MANIFEST);
        let mut m: Manifest = serde_json::from_slice(&fs::read(&file)?)?;
        m.state
            .tables
            .insert(table.into(), digest(bytes.as_bytes()));
        m.digest = m.state.hash()?;
        fs::write(file, serde_json::to_vec(&m)?)?;
        assert!(verify(dir.path()).is_err(), "{table}");
    }
    Ok(())
}

#[test]
fn snapshot_requires_current_schema_and_all_tables_even_when_empty() -> Checked<()> {
    let source = tempdir()?;
    let ws = Workspace::create(source.path())?;
    let dir = tempdir()?;
    let info = export(&ws, dir.path(), &ws.id)?;
    let file = dir.path().join(MANIFEST);
    let mut manifest: Manifest = serde_json::from_slice(&fs::read(&file)?)?;
    assert_eq!(manifest.state.schema, workspace::VERSION);
    for name in ["purged.json", "purged-assets.json", "points.json"] {
        assert!(dir.path().join(name).is_file());
    }
    assert_eq!(verify(dir.path())?, info);

    let dest = tempdir()?;
    manifest.state.schema -= 1;
    manifest.digest = manifest.state.hash()?;
    fs::write(&file, serde_json::to_vec(&manifest)?)?;
    assert!(verify(dir.path()).unwrap_err().to_string().contains("版本"));
    assert!(materialize(dir.path(), dest.path()).is_err());
    assert!(dest.path().read_dir()?.next().is_none());

    manifest.state.schema = workspace::VERSION;
    manifest.state.tables.remove("purged-assets.json");
    manifest.digest = manifest.state.hash()?;
    fs::write(file, serde_json::to_vec(&manifest)?)?;
    fs::remove_file(dir.path().join("purged-assets.json"))?;
    assert!(verify(dir.path()).is_err());
    Ok(())
}

#[test]
fn purged_notes_round_trip_and_reject_overlapping_id() -> Checked<()> {
    let source = tempdir()?;
    let mut ws = Workspace::with_scratch(source.path(), &[])?;
    ws.change_tree(serde_json::from_value(json!({
        "library":ws.id,"action":"create","requestId":key(10),"base":1,"parent":null,"title":"临时页"
    }))?)
    .unwrap();
    let created = ws
        .pages()?
        .into_iter()
        .find(|p| p.title == "临时页")
        .unwrap()
        .id;
    let del = organize::query(&mut ws, "organize.deletion", &json!({"id":created}))?;
    ws.change_tree(serde_json::from_value(json!({
        "library":ws.id,"action":"delete","requestId":key(11),"base":2,"id":created,
        "parent":null,"revision":del["revision"],"token":del["token"]
    }))?)
    .unwrap();
    let purge = organize::query(&mut ws, "organize.purge", &json!({"id":created}))?;
    ws.change_tree(serde_json::from_value(json!({
        "library":ws.id,"action":"purge","requestId":key(12),"base":3,"id":created,
        "revision":purge["revision"],"token":purge["token"]
    }))?)
    .unwrap();

    let dir = tempdir()?;
    let info = export(&ws, dir.path(), &ws.id)?;
    assert_eq!(verify(dir.path())?, info);

    let copy = tempdir()?;
    let restored = materialize(dir.path(), copy.path())?;
    assert!(
        restored
            .db
            .prepare("SELECT 1 FROM purged_notes WHERE id=?")?
            .exists([&created])?
    );
    let again = tempdir()?;
    assert_eq!(export(&restored, again.path(), &ws.id)?, info);

    // A live page cannot also be a tombstone.
    let bad = "[\n{\"id\":\"scratch\",\"purged_at\":\"2026-12-19 10:00:00.000\"}\n]\n";
    let tampered = tempdir()?;
    export(&ws, tampered.path(), &ws.id)?;
    fs::write(tampered.path().join("purged.json"), bad)?;
    let file = tampered.path().join(MANIFEST);
    let mut m: Manifest = serde_json::from_slice(&fs::read(&file)?)?;
    m.state
        .tables
        .insert("purged.json".into(), digest(bad.as_bytes()));
    m.digest = m.state.hash()?;
    fs::write(file, serde_json::to_vec(&m)?)?;
    assert!(verify(tampered.path()).is_err());
    Ok(())
}
