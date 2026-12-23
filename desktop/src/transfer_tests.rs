use super::*;
use crate::{files::digest, points, vault};
use serde_json::json;
use std::fs;
use tempfile::tempdir;
use uuid::Uuid;

fn save(ws: &mut Workspace, n: u128, text: &str) -> Checked<()> {
    ws.save(serde_json::from_value(
        json!({"library":ws.id,"id":"scratch",
        "requestId":Uuid::from_u128(n).to_string(),"base":ws.pages()?[0].revision,
        "text":text,"assets":[]}),
    )?)
    .unwrap();
    Ok(())
}

fn common(ws: &Workspace) -> Checked<()> {
    let seed = tempdir()?;
    let info = archive::export(ws, seed.path(), &ws.id)?;
    Checkpoint::read("a".repeat(40), &info, seed.path())?.confirm(&ws.db)
}

#[test]
fn interrupted_receive_finishes_once_or_preserves_an_unexpected_file() -> Checked<()> {
    for state in ["accepted", "unexpected", "missing"] {
        let dir = tempdir()?;
        let root = dir.path().join("test");
        fs::create_dir(&root)?;
        let mut ws = Workspace::with_scratch(&root, &[])?;
        save(&mut ws, 1, "本机旧版本")?;
        common(&ws)?;
        let other = tempdir()?;
        let mut remote = Workspace::with_scratch(other.path(), &[])?;
        save(&mut remote, 1, "本机旧版本")?;
        save(&mut remote, 2, "同步更新\n")?;
        let incoming = Builder::new()
            .prefix(".receive-")
            .rand_bytes(16)
            .tempdir_in(vault::backup_dir(&ws)?)?;
        let info = archive::export(&remote, incoming.path(), &ws.id)?;
        let intent = Intent {
            folder: incoming
                .path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .into(),
            lineage: ws.id.clone(),
            previous: "a".repeat(40),
            head: "b".repeat(40),
            digest: info.digest,
        };
        ws.db.execute(
            "UPDATE vault SET receiving=?",
            [serde_json::to_string(&intent)?],
        )?;
        match state {
            "unexpected" => {
                ws.db
                    .execute("UPDATE notes SET content='外部写入' WHERE id='scratch'", [])?;
            }
            "missing" => fs::remove_file(incoming.path().join("notes/scratch.md"))?,
            _ => {}
        }
        let before: String =
            ws.db
                .query_row("SELECT content FROM notes WHERE id='scratch'", [], |r| {
                    r.get(0)
                })?;
        drop(ws);
        if matches!(state, "unexpected" | "missing") {
            assert!(Workspace::open(&root, None).is_err());
            let db = Connection::open(root.join("mycloud.sqlite3"))?;
            assert_eq!(
                before,
                db.query_row("SELECT content FROM notes WHERE id='scratch'", [], |r| {
                    r.get::<_, String>(0)
                })?
            );
        } else {
            for _ in 0..2 {
                let ws = Workspace::open(&root, None)?;
                assert_eq!(store::document(&ws, "scratch")?, (3, "同步更新\n".into()));
                assert_eq!(read_base(&ws.db)?.head, intent.head);
                assert!(
                    ws.db
                        .prepare("SELECT 1 FROM vault WHERE receiving IS NULL")?
                        .exists([])?
                );
                assert!(
                    ws.db
                        .prepare("SELECT 1 FROM operations WHERE revision=2")?
                        .exists([])?
                );
            }
        }
    }
    Ok(())
}

#[test]
fn individually_valid_remote_must_also_preserve_local_point_and_anchor_identities() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    let point = json!({"library":ws.id,"action":"put","base":1,"name":"待理解",
        "id":Uuid::from_u128(19).to_string(),"requestId":Uuid::from_u128(25).to_string(),
        "description":"","binding":null});
    let result = points::query(&mut ws, "points.change", &point)?;
    assert_eq!(result["version"], 2);
    common(&ws)?;
    let other = tempdir()?;
    let mut remote = Workspace::with_scratch(other.path(), &[])?;
    remote
        .db
        .execute("UPDATE library SET point_floor=2,point_version=2", [])?;
    save(&mut remote, 9, "不应写入")?;
    let stage = Builder::new()
        .prefix(".receive-")
        .rand_bytes(16)
        .tempdir_in(vault::backup_dir(&ws)?)?;
    let info = archive::export(&remote, stage.path(), &ws.id)?;
    let change = Incoming {
        library: ws.id.clone(),
        dir: stage,
        previous: "a".repeat(40),
        head: "b".repeat(40),
        info,
    };
    assert!(change.apply(&mut ws).is_err());
    assert_eq!(store::document(&ws, "scratch")?.1, "");
    assert!(
        ws.db
            .prepare("SELECT 1 FROM vault WHERE receiving IS NULL")?
            .exists([])?
    );
    drop(ws);
    Workspace::open(dir.path(), None)?;
    Ok(())
}

#[test]
fn receiving_remote_purge_removes_files_orphan_assets_and_blocks_external_edits() -> Checked<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let root = tempdir()?;
    let a_dir = root.path().join("A");
    let b_dir = root.path().join("B");
    fs::create_dir(&a_dir)?;
    fs::create_dir(&b_dir)?;
    let mut remote = Workspace::with_scratch(&a_dir, &[])?;
    remote
        .change_tree(serde_json::from_value(json!({
            "library":remote.id,"action":"create","requestId":Uuid::from_u128(1).to_string(),
            "base":1,"parent":null,"title":"远端待清"
        }))?)
        .unwrap();
    let victim = remote
        .pages()?
        .into_iter()
        .find(|p| p.title == "远端待清")
        .unwrap()
        .id;
    let only_bytes = b"GIF89a-sync-only";
    let only_img = format!("{}.gif", digest(only_bytes));
    let shared_bytes = b"GIF89a-sync-shared";
    let shared_img = format!("{}.gif", digest(shared_bytes));
    let spare_bytes = b"GIF89a-spare";
    let spare = format!("{}.gif", digest(spare_bytes));
    // This image was purged once before being imported again. The old
    // record must not authorize deleting the re-imported copy.
    remote.db.execute(
        "INSERT INTO purged_notes VALUES('retired',strftime('%Y-%m-%d %H:%M:%f','now','+8 hours'))",
        [],
    )?;
    remote
        .db
        .execute("INSERT INTO purged_assets VALUES('retired',?)", [&spare])?;
    remote
        .save(serde_json::from_value(json!({
            "library":remote.id,"id":victim,"base":1,"requestId":Uuid::from_u128(2).to_string(),
            "text":format!("![独](assets/{only_img})\n![共](assets/{shared_img})"),
            "assets":[
                {"name":only_img,"data":STANDARD.encode(only_bytes)},
                {"name":shared_img,"data":STANDARD.encode(shared_bytes)}
            ]
        }))?)
        .unwrap();
    remote
        .save(serde_json::from_value(json!({
            "library":remote.id,"id":"scratch","base":1,"requestId":Uuid::from_u128(3).to_string(),
            "text":format!("保留 ![共](assets/{shared_img}) ![另](assets/{spare})"),
            "assets":[{"name":spare,"data":STANDARD.encode(spare_bytes)}]
        }))?)
        .unwrap();
    // No page uses this image now, but the library still owns it.
    remote
        .save(serde_json::from_value(json!({
            "library":remote.id,"id":"scratch","base":2,"requestId":Uuid::from_u128(30).to_string(),
            "text":format!("保留 ![共](assets/{shared_img})"),
            "assets":[]
        }))?)
        .unwrap();
    crate::references::query(
        &remote,
        "anchors",
        &json!({"id":victim,"base":2,"kind":"range","start":0,"end":1,"anchor":"a".repeat(32)}),
    )?;
    crate::discovery::visit(
        &mut remote,
        "visit",
        &json!({"kind":"page","id":victim,"source":Uuid::from_u128(4).to_string(),"sequence":1,"elapsedMs":1200}),
    )?;

    // Seed local B from A's snapshot and record a shared checkpoint + local operation + extra local visit.
    let seed = tempdir()?;
    let seed_info = archive::export(&remote, seed.path(), &remote.id)?;
    let mut local = archive::materialize(seed.path(), &b_dir)?;
    Checkpoint::read("a".repeat(40), &seed_info, seed.path())?.confirm(&local.db)?;
    let lineage = remote.id.clone();
    local
        .db
        .execute("UPDATE vault SET lineage=? WHERE singleton=1", [&lineage])?;
    // Add an existing local completed operation on victim (testing FK cleanup on receive).
    local.db.execute(
        "INSERT INTO operations(request,fingerprint,note,revision) VALUES(?,'fp',?,2)",
        params![Uuid::from_u128(5).to_string(), &victim],
    )?;
    // Add extra local visit on victim after common base.
    crate::discovery::visit(
        &mut local,
        "visit",
        &json!({"kind":"page","id":victim,"source":Uuid::from_u128(6).to_string(),"sequence":1,"elapsedMs":900}),
    )?;

    // Now delete & purge victim on remote A.
    let del = crate::organize::query(&mut remote, "organize.deletion", &json!({"id":victim}))?;
    remote
        .change_tree(serde_json::from_value(json!({
            "library":remote.id,"action":"delete","requestId":Uuid::from_u128(7).to_string(),
            "base":2,"id":victim,"parent":null,"revision":del["revision"],"token":del["token"]
        }))?)
        .unwrap();
    let purge = crate::organize::query(&mut remote, "organize.purge", &json!({"id":victim}))?;
    remote
        .change_tree(serde_json::from_value(json!({
            "library":remote.id,"action":"purge","requestId":Uuid::from_u128(8).to_string(),
            "base":3,"id":victim,"revision":purge["revision"],"token":purge["token"]
        }))?)
        .unwrap();

    // A modified SQLite body must be detected before any local image deletion.
    let original = store::document(&local, &victim)?.1;
    local.db.execute(
        "UPDATE notes SET content='external edit' WHERE id=?",
        [&victim],
    )?;
    let stage1 = Builder::new()
        .prefix(".receive-")
        .rand_bytes(16)
        .tempdir_in(vault::backup_dir(&local)?)?;
    let info1 = archive::export(&remote, stage1.path(), &lineage)?;
    assert!(
        Incoming {
            library: local.id.clone(),
            dir: stage1,
            previous: "a".repeat(40),
            head: "b".repeat(40),
            info: info1,
        }
        .apply(&mut local)
        .is_err()
    );
    assert_eq!(
        local
            .db
            .query_row("SELECT content FROM notes WHERE id=?", [&victim], |r| {
                r.get::<_, String>(0)
            })?,
        "external edit"
    );
    local.db.execute(
        "UPDATE notes SET content=? WHERE id=?",
        params![original, victim],
    )?;

    // Clean receive removes the page and exclusive image but keeps shared images.
    let stage2 = Builder::new()
        .prefix(".receive-")
        .rand_bytes(16)
        .tempdir_in(vault::backup_dir(&local)?)?;
    let info2 = archive::export(&remote, stage2.path(), &lineage)?;
    // Even an internally consistent snapshot with a real purge cannot use
    // that purge to silently drop another registered image.
    remote
        .db
        .execute("DELETE FROM assets WHERE name=?", [&spare])?;
    fs::remove_file(a_dir.join("assets").join(&spare))?;
    let damaged = Builder::new()
        .prefix(".receive-")
        .rand_bytes(16)
        .tempdir_in(vault::backup_dir(&local)?)?;
    let info = archive::export(&remote, damaged.path(), &lineage)?;
    let error = Incoming {
        library: local.id.clone(),
        dir: damaged,
        previous: "a".repeat(40),
        head: "b".repeat(40),
        info,
    }
    .apply(&mut local)
    .unwrap_err();
    assert!(error.to_string().contains("清理记录"));
    assert_eq!(store::document(&local, &victim)?.1, original);
    assert!(b_dir.join("assets").join(&only_img).exists());
    assert_eq!(fs::read(b_dir.join("assets").join(&spare))?, spare_bytes);

    Incoming {
        library: local.id.clone(),
        dir: stage2,
        previous: "a".repeat(40),
        head: "b".repeat(40),
        info: info2,
    }
    .apply(&mut local)?;
    assert!(store::document(&local, &victim).is_err());
    assert!(!b_dir.join("assets").join(&only_img).exists());
    assert!(b_dir.join("assets").join(&shared_img).exists());
    assert!(b_dir.join("assets").join(&spare).exists());
    assert!(
        local
            .db
            .prepare("SELECT 1 FROM purged_assets WHERE note=? AND name=?")?
            .exists(params![victim, only_img])?
    );
    assert!(
        local
            .db
            .prepare("SELECT 1 FROM purged_notes WHERE id=?")?
            .exists([&victim])?
    );
    assert!(
        !local
            .db
            .prepare("SELECT 1 FROM operations WHERE note=?")?
            .exists([&victim])?
    );
    assert!(
        !local
            .db
            .prepare("SELECT 1 FROM visits WHERE kind='page' AND subject=?")?
            .exists([&victim])?
    );
    drop(local);
    let mut local = Workspace::open(&b_dir, None)?;

    // Neither dropping an old record nor retroactively expanding a past
    // deletion can be used to justify a missing image.
    remote
        .db
        .execute("DELETE FROM purged_assets WHERE note='retired'", [])?;
    assert!(
        matches!(plan(&local, &remote.db, false), Err(e) if e.to_string().contains("缺少已有的附件清理记录"))
    );
    remote.db.execute(
        "INSERT INTO purged_assets VALUES(?,?)",
        params![victim, spare],
    )?;
    assert!(
        matches!(plan(&local, &remote.db, false), Err(e) if e.to_string().contains("改写了已有的附件清理记录"))
    );

    // Remote cannot un-purge a page that local already recorded in purged_notes.
    let unpurged_dir = tempdir()?;
    let unpurged = Workspace::with_scratch(unpurged_dir.path(), &[])?;
    unpurged
        .db
        .execute("UPDATE library SET tree_version=10,tree_floor=10", [])?;
    let stage3 = Builder::new()
        .prefix(".receive-")
        .rand_bytes(16)
        .tempdir_in(vault::backup_dir(&local)?)?;
    let info3 = archive::export(&unpurged, stage3.path(), &lineage)?;
    assert!(
        Incoming {
            library: local.id.clone(),
            dir: stage3,
            previous: "b".repeat(40),
            head: "c".repeat(40),
            info: info3,
        }
        .apply(&mut local)
        .is_err()
    );
    Ok(())
}

#[test]
fn interrupted_remote_purge_receive_resumes_across_file_deletions() -> Checked<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    for phase in ["accepted", "image_deleted"] {
        let root = tempdir()?;
        let a_dir = root.path().join("A");
        let b_dir = root.path().join("B");
        fs::create_dir(&a_dir)?;
        fs::create_dir(&b_dir)?;
        let mut remote = Workspace::with_scratch(&a_dir, &[])?;
        remote
            .change_tree(serde_json::from_value(json!({
                "library":remote.id,"action":"create","requestId":Uuid::from_u128(101).to_string(),
                "base":1,"parent":null,"title":"中断清页"
            }))?)
            .unwrap();
        let victim = remote
            .pages()?
            .into_iter()
            .find(|p| p.title == "中断清页")
            .unwrap()
            .id;
        let only_bytes = b"GIF89a-resume-only";
        let only_img = format!("{}.gif", digest(only_bytes));
        remote
            .save(serde_json::from_value(json!({
                "library":remote.id,"id":victim,"base":1,"requestId":Uuid::from_u128(102).to_string(),
                "text":format!("![独](assets/{only_img})"),
                "assets":[{"name":only_img,"data":STANDARD.encode(only_bytes)}]
            }))?)
            .unwrap();

        let seed = tempdir()?;
        let seed_info = archive::export(&remote, seed.path(), &remote.id)?;
        let local = archive::materialize(seed.path(), &b_dir)?;
        Checkpoint::read("a".repeat(40), &seed_info, seed.path())?.confirm(&local.db)?;
        let lineage = remote.id.clone();
        local
            .db
            .execute("UPDATE vault SET lineage=? WHERE singleton=1", [&lineage])?;

        let del = crate::organize::query(&mut remote, "organize.deletion", &json!({"id":victim}))?;
        remote
            .change_tree(serde_json::from_value(json!({
                "library":remote.id,"action":"delete","requestId":Uuid::from_u128(103).to_string(),
                "base":2,"id":victim,"parent":null,"revision":del["revision"],"token":del["token"]
            }))?)
            .unwrap();
        let purge = crate::organize::query(&mut remote, "organize.purge", &json!({"id":victim}))?;
        remote
            .change_tree(serde_json::from_value(json!({
                "library":remote.id,"action":"purge","requestId":Uuid::from_u128(104).to_string(),
                "base":3,"id":victim,"revision":purge["revision"],"token":purge["token"]
            }))?)
            .unwrap();

        let incoming = Builder::new()
            .prefix(".receive-")
            .rand_bytes(16)
            .tempdir_in(vault::backup_dir(&local)?)?;
        let info = archive::export(&remote, incoming.path(), &lineage)?;
        let intent = Intent {
            folder: incoming
                .path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .into(),
            lineage: lineage.clone(),
            previous: "a".repeat(40),
            head: "b".repeat(40),
            digest: info.digest,
        };
        local.db.execute(
            "UPDATE vault SET receiving=?",
            [serde_json::to_string(&intent)?],
        )?;
        let img = b_dir.join("assets").join(&only_img);
        if phase == "image_deleted" {
            fs::remove_file(&img)?;
        }
        drop(local);
        for _ in 0..2 {
            let ws = Workspace::open(&b_dir, None)?;
            assert!(store::document(&ws, &victim).is_err(), "{phase}");
            assert!(!img.exists(), "{phase}");
            assert!(
                ws.db
                    .prepare("SELECT 1 FROM purged_notes WHERE id=?")?
                    .exists([&victim])?,
                "{phase}"
            );
            assert!(
                ws.db
                    .prepare("SELECT 1 FROM vault WHERE receiving IS NULL")?
                    .exists([])?,
                "{phase}"
            );
            assert_eq!(read_base(&ws.db)?.head, intent.head);
        }
    }
    Ok(())
}
