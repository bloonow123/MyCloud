use super::*;
use crate::files::digest;
use crate::{discovery, organize, points};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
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
    // A visit split at UTC+08:00 midnight continues without a second entry.
    ws.db.execute(
        "INSERT INTO visits VALUES ('page','scratch',0,57599999,57600000,1,1),
                                   ('page','scratch',1,57600000,57600001,0,1)",
        [],
    )?;
    let graph = points::query(&mut ws, "points.list", &Value::Null)?;
    let dir = tempdir()?;
    let info = export(&ws, dir.path(), &ws.id)?;
    assert_ne!(info.digest, before.digest);
    assert_eq!(info.content, before.content);
    assert_eq!(info.pages, 2);
    assert_eq!(info.assets, 1);
    assert_eq!(info, verify(dir.path())?);
    assert!(dir.path().join(DATABASE).is_file());
    assert!(!dir.path().join("notes").exists());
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
    for table in ["note_operations", "tree_operations", "point_operations"] {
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
    let db = dir.path().join(DATABASE);
    let original = fs::read(&db)?;
    fs::write(&db, b"unexpected")?;
    assert!(materialize(dir.path(), clean.path()).is_err());
    assert!(clean.path().read_dir()?.next().is_none());
    fs::write(&db, &original)?;
    create(
        &dir.path().join("mycloud.sqlite3-journal"),
        b"not a journal",
    )?;
    assert!(verify(dir.path()).is_err());
    fs::remove_file(dir.path().join("mycloud.sqlite3-journal"))?;
    let outside = source.path().join("assets/unknown.md");
    create(&outside, b"only copy")?;
    let next = tempdir()?;
    assert!(export(&ws, next.path(), &ws.id).is_err());
    assert!(!next.path().join(MANIFEST).exists());
    fs::hard_link(&outside, dir.path().join("assets/unknown.md"))?;
    assert!(verify(dir.path()).is_err());
    assert_eq!(fs::read(outside)?, b"only copy");
    Ok(())
}

#[test]
fn database_and_manifest_versions_are_both_checked_before_restore() -> Checked<()> {
    let source = tempdir()?;
    let ws = Workspace::create(source.path())?;
    let snapshot = tempdir()?;
    let info = export(&ws, snapshot.path(), &ws.id)?;
    assert_eq!(verify(snapshot.path())?, info);
    let (db, _) = verified(snapshot.path())?;
    assert!(
        db.execute("UPDATE notes SET title='forbidden'", [])
            .is_err()
    );
    drop(db);
    let mut manifest = read_manifest(snapshot.path())?;
    assert_eq!(manifest.schema, workspace::VERSION);
    let original = fs::read(snapshot.path().join(DATABASE))?;
    for version in [workspace::VERSION - 1, workspace::VERSION + 1] {
        manifest.schema = version;
        fs::write(
            snapshot.path().join(MANIFEST),
            serde_json::to_vec(&manifest)?,
        )?;
        let restore = tempdir()?;
        assert!(
            verify(snapshot.path())
                .unwrap_err()
                .to_string()
                .contains("版本")
        );
        assert!(materialize(snapshot.path(), restore.path()).is_err());
        assert!(restore.path().read_dir()?.next().is_none());
    }
    assert_eq!(fs::read(snapshot.path().join(DATABASE))?, original);
    Ok(())
}

#[test]
fn checksums_alone_cannot_authorize_sql_objects_device_data_or_invalid_metadata() -> Checked<()> {
    let source = tempdir()?;
    let ws = Workspace::with_scratch(source.path(), &[])?;
    for tamper in [
        "PRAGMA user_version=9",
        "PRAGMA user_version=999",
        "CREATE INDEX unexpected ON notes(digest)",
        "CREATE VIEW unexpected AS SELECT title FROM notes",
        "CREATE TRIGGER unexpected AFTER INSERT ON notes BEGIN DELETE FROM notes; END",
        "DROP INDEX inbound",
        "UPDATE notes SET id='../outside'",
        "UPDATE notes SET content='counterfeit'",
        "UPDATE vault SET enabled=1,repo='unexpected'",
        "UPDATE library SET note_count=0",
        "INSERT INTO anchors VALUES('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','scratch','range',0,900,1,'ok')",
        "INSERT INTO visits VALUES('page','missing',0,1,2,1,1)",
        "INSERT INTO visits VALUES('page','scratch',0,1,1,1,1)",
        "INSERT INTO visits VALUES('page','scratch',0,'a','b',1,1)",
        "INSERT INTO visits VALUES('page','scratch',0,1,2,'unknown',1)",
        "INSERT INTO visits VALUES('page','scratch',0,1,2,1,'unknown')",
        "INSERT INTO note_links VALUES('scratch','missing',0,NULL,0)",
    ] {
        let dir = tempdir()?;
        export(&ws, dir.path(), &ws.id)?;
        let mut m = read_manifest(dir.path())?;
        let file = dir.path().join(DATABASE);
        let db = Connection::open(&file)?;
        db.execute_batch(tamper)?;
        if let Ok(forged) = info(&db, &m.info.lineage, m.info.device.clone()) {
            m.info = forged;
        }
        drop(db);
        (m.bytes, m.sha256) = hash_database(&file)?;
        let bytes = fs::read(&file)?;
        fs::write(dir.path().join(MANIFEST), serde_json::to_vec(&m)?)?;
        assert!(verify(dir.path()).is_err(), "{tamper}");
        assert_eq!(fs::read(&file)?, bytes);
    }
    Ok(())
}

#[test]
fn portable_bytes_do_not_retain_freed_records_overflow_pages_or_device_state() -> Checked<()> {
    let source = tempdir()?;
    let ws = Workspace::with_scratch(source.path(), &[])?;
    let lineage = "d".repeat(32);
    let marker = "PRIVATE-SENTINEL-7f541";
    let old = marker.repeat(3000);
    ws.db
        .execute("UPDATE vault SET repo=?,base=?", ["private-repo", &old])?;
    ws.db
        .execute("UPDATE vault SET base=?", ["pending-do-not-share"])?;
    ws.db.execute("UPDATE notes SET content=?", [&old])?;
    ws.db
        .execute("UPDATE notes SET content='',digest=?", [digest(b"")])?;
    let tx = ws.db.unchecked_transaction()?;
    for i in 100..360 {
        tx.execute(
            "INSERT INTO note_operations VALUES(?1,?2,'scratch',1)",
            rusqlite::params![key(i), marker],
        )?;
    }
    tx.commit()?;
    let dir = tempdir()?;
    export(&ws, dir.path(), &lineage)?;
    let bytes = fs::read(dir.path().join(DATABASE))?;
    for forbidden in [
        ws.id.as_str(),
        marker,
        "private-repo",
        "pending-do-not-share",
        &key(110),
    ] {
        assert!(
            !bytes
                .windows(forbidden.len())
                .any(|part| part == forbidden.as_bytes()),
            "{forbidden}"
        );
    }
    verify(dir.path())?;
    assert_eq!(
        ws.db
            .query_row("SELECT count(*) FROM note_operations", [], |r| r
                .get::<_, usize>(0))?,
        260
    );
    let restored = tempdir()?;
    let copy = materialize(dir.path(), restored.path())?;
    assert_ne!(ws.id, copy.id);
    let new_lineage: String = copy
        .db
        .query_row("SELECT lineage FROM vault", [], |r| r.get(0))?;
    assert_ne!(new_lineage, lineage);
    assert_ne!(new_lineage, copy.id);
    Ok(())
}

#[test]
fn identical_text_with_different_local_versions_matches_but_new_anchors_do_not() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    ws.save(serde_json::from_value(
        json!({"library":ws.id,"id":"scratch","requestId":key(1),
        "base":1,"text":"内容","assets":[]}),
    )?)
    .unwrap();
    let before = content(&ws.db)?;
    ws.db.execute_batch(
        "UPDATE notes SET revision=3; UPDATE library SET tree_version=2,tree_floor=2",
    )?;
    assert_eq!(before, content(&ws.db)?);
    references::query(
        &ws,
        "anchors",
        &json!({"id":"scratch","anchor":"b".repeat(32),"base":3,"kind":"range","start":0,"end":1}),
    )?;
    assert_ne!(before, content(&ws.db)?);
    Ok(())
}

#[test]
fn unreferenced_registered_image_is_required_for_restore() -> Checked<()> {
    let dir = tempdir()?;
    let ws = Workspace::create(dir.path())?;
    let bytes = b"GIF89a-unused";
    let name = format!("{}.gif", digest(bytes));
    create(&dir.path().join("assets").join(&name), bytes)?;
    ws.db
        .execute("INSERT INTO assets(name) VALUES(?)", [&name])?;
    let snap = tempdir()?;
    export(&ws, snap.path(), &ws.id)?;
    let path = snap.path().join("assets").join(&name);
    assert_eq!(fs::read(&path)?, bytes);
    fs::write(&path, b"GIF89a-broken")?;
    assert!(verify(snap.path()).is_err());
    fs::remove_file(path)?;
    assert!(verify(snap.path()).is_err());
    Ok(())
}
