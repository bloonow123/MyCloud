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
    let mut ws = Workspace::create(source.path(), false)?;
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
        "name":"灰点","question":"哪里不懂？","aliases":["Z","A"],"home":null,"lit":false,"bindings":[],"references":[]});
    assert_eq!(
        points::query(&mut ws, "points.change", &issue)?["version"],
        2
    );
    let point = json!({"action":"put","id":key(7),"library":ws.id,"requestId":key(6),"base":2,
        "name":"亮点","question":"","aliases":["说明","A"],"home":"scratch","lit":true,
        "bindings":[{"note":"scratch","anchor":"a".repeat(32),"kind":"range","start":0,"end":1,"revision":2},
                    {"note":"scratch","anchor":null,"revision":2}],
        "references":[{"target":key(5),"context":"推导","evidence":{"note":"scratch","anchor":"a".repeat(32)}}]});
    assert_eq!(
        points::query(&mut ws, "points.change", &point)?["version"],
        3
    );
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
    assert_eq!(
        points::query(&mut restored, "points.list", &Value::Null)?,
        graph
    );
    assert_eq!(
        fs::read(copy.path().join("notes/scratch.md"))?,
        body.as_bytes()
    );
    assert_eq!(
        fs::read(copy.path().join("notes/assets").join(&image))?,
        photo
    );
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
    let mut ws = Workspace::create(source.path(), false)?;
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
    let stage = format!("notes/.{}-scratch.md", "a".repeat(32));
    create(&source.path().join(&stage), b"not accepted")?;
    let transfer = "notes/assets/.mycloud-receive-1234567890abcdEf";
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
    let ws = Workspace::create(source.path(), false)?;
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
    let outside = source.path().join("notes/unknown.md");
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
    let ws = Workspace::create(source.path(), false)?;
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
fn purged_notes_round_trip_in_v6_snapshot_and_reject_overlap_or_empty_v6() -> Checked<()> {
    let source = tempdir()?;
    let mut ws = Workspace::create(source.path(), false)?;
    // Empty purged_notes keeps the canonical v5 snapshot format.
    let v5_dir = tempdir()?;
    export(&ws, v5_dir.path(), &ws.id)?;
    let v5_manifest: Manifest = serde_json::from_slice(&fs::read(v5_dir.path().join(MANIFEST))?)?;
    assert_eq!(v5_manifest.state.schema, 5);
    assert!(!v5_dir.path().join("purged.json").exists());
    let v5_copy = tempdir()?;
    let restored_v5 = materialize(v5_dir.path(), v5_copy.path())?;
    assert_eq!(restored_v5.version, 7);

    // Purging a page switches snapshot canonically to schema 6 with purged.json.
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

    let v6_dir = tempdir()?;
    let info = export(&ws, v6_dir.path(), &ws.id)?;
    let v6_manifest: Manifest = serde_json::from_slice(&fs::read(v6_dir.path().join(MANIFEST))?)?;
    assert_eq!(v6_manifest.state.schema, 6);
    assert!(v6_dir.path().join("purged.json").exists());
    assert_eq!(verify(v6_dir.path())?, info);

    let copy = tempdir()?;
    let restored = materialize(v6_dir.path(), copy.path())?;
    assert!(
        restored
            .db
            .prepare("SELECT 1 FROM purged_notes WHERE id=?")?
            .exists([&created])?
    );
    let again = tempdir()?;
    assert_eq!(export(&restored, again.path(), &ws.id)?, info);

    // Reject overlapping ID between notes and purged_notes, and reject empty schema-6 purged.json.
    for bad in [
        "[\n{\"id\":\"scratch\",\"purged_at\":\"2026-12-19 10:00:00.000\"}\n]\n",
        "[\n\n]\n",
    ] {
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
    }
    Ok(())
}

#[test]
fn map_islands_round_trip_in_v7_snapshot_and_reject_invalid_depth_or_empty_v7() -> Checked<()> {
    let source = tempdir()?;
    let mut ws = Workspace::create(source.path(), false)?;
    ws.change_tree(serde_json::from_value(json!({
        "library":ws.id,"action":"create","requestId":key(20),"base":1,"parent":null,"title":"数学"
    }))?)
    .unwrap();
    let math = ws
        .pages()?
        .into_iter()
        .find(|p| p.title == "数学")
        .unwrap()
        .id;
    ws.change_tree(serde_json::from_value(json!({
        "library":ws.id,"action":"create","requestId":key(21),"base":2,"parent":math,"title":"数值分析"
    }))?)
    .unwrap();
    let num = ws
        .pages()?
        .into_iter()
        .find(|p| p.title == "数值分析")
        .unwrap()
        .id;
    ws.change_tree(serde_json::from_value(json!({
        "library":ws.id,"action":"create","requestId":key(22),"base":3,"parent":num,"title":"浮点数"
    }))?)
    .unwrap();
    let fp = ws
        .pages()?
        .into_iter()
        .find(|p| p.title == "浮点数")
        .unwrap()
        .id;

    // Pin depth-2 page -> auto-pins depth-1 parent -> canonical v7 snapshot with islands.json (no purged.json).
    ws.change_tree(serde_json::from_value(json!({
        "library":ws.id,"action":"island","requestId":key(23),"base":4,"id":num,"pinned":true
    }))?)
    .unwrap();

    let v7_dir = tempdir()?;
    let info = export(&ws, v7_dir.path(), &ws.id)?;
    let v7_manifest: Manifest = serde_json::from_slice(&fs::read(v7_dir.path().join(MANIFEST))?)?;
    assert_eq!(v7_manifest.state.schema, 7);
    assert!(v7_dir.path().join("islands.json").exists());
    assert!(!v7_dir.path().join("purged.json").exists());
    assert_eq!(verify(v7_dir.path())?, info);

    let copy = tempdir()?;
    let restored = materialize(v7_dir.path(), copy.path())?;
    let restored_pages = restored.pages()?;
    assert!(restored_pages.iter().find(|p| p.id == math).unwrap().island);
    assert!(restored_pages.iter().find(|p| p.id == num).unwrap().island);
    assert!(!restored_pages.iter().find(|p| p.id == fp).unwrap().island);
    let again = tempdir()?;
    assert_eq!(export(&restored, again.path(), &ws.id)?, info);

    // Also verify v7 with BOTH purged.json and islands.json present.
    let del = organize::query(&mut ws, "organize.deletion", &json!({"id":"scratch"}))?;
    ws.change_tree(serde_json::from_value(json!({
        "library":ws.id,"action":"delete","requestId":key(24),"base":5,"id":"scratch",
        "parent":null,"revision":del["revision"],"token":del["token"]
    }))?)
    .unwrap();
    let purge = organize::query(&mut ws, "organize.purge", &json!({"id":"scratch"}))?;
    ws.change_tree(serde_json::from_value(json!({
        "library":ws.id,"action":"purge","requestId":key(25),"base":6,"id":"scratch",
        "revision":purge["revision"],"token":purge["token"]
    }))?)
    .unwrap();
    let both_dir = tempdir()?;
    let both_info = export(&ws, both_dir.path(), &ws.id)?;
    let both_manifest: Manifest =
        serde_json::from_slice(&fs::read(both_dir.path().join(MANIFEST))?)?;
    assert_eq!(both_manifest.state.schema, 7);
    assert!(both_dir.path().join("islands.json").exists());
    assert!(both_dir.path().join("purged.json").exists());
    assert_eq!(verify(both_dir.path())?, both_info);

    // Reject empty islands.json, depth-3 island, and orphan depth-2 island without parent.
    for bad in [
        "[\n\n]\n".to_owned(),
        format!("[\n{{\"note\":\"{math}\"}},\n{{\"note\":\"{num}\"}},\n{{\"note\":\"{fp}\"}}\n]\n"),
        format!("[\n{{\"note\":\"{num}\"}}\n]\n"),
    ] {
        let tampered = tempdir()?;
        export(&ws, tampered.path(), &ws.id)?;
        fs::write(tampered.path().join("islands.json"), &bad)?;
        let file = tampered.path().join(MANIFEST);
        let mut m: Manifest = serde_json::from_slice(&fs::read(&file)?)?;
        m.state
            .tables
            .insert("islands.json".into(), digest(bad.as_bytes()));
        m.digest = m.state.hash()?;
        fs::write(file, serde_json::to_vec(&m)?)?;
        assert!(verify(tampered.path()).is_err());
    }
    Ok(())
}
