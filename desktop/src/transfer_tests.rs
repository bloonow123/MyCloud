use super::*;
use crate::{points, store, vault};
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
    for state in ["accepted", "replaced", "unexpected", "missing"] {
        let dir = tempdir()?;
        let root = dir.path().join("test");
        fs::create_dir(&root)?;
        let mut ws = Workspace::create(&root, false)?;
        save(&mut ws, 1, "本机旧版本")?;
        common(&ws)?;
        let other = tempdir()?;
        let mut remote = Workspace::create(other.path(), false)?;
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
        let page = root.join("notes/scratch.md");
        match state {
            "unexpected" => fs::write(&page, b"unrecognized")?,
            "replaced" => fs::write(&page, "同步更新\n")?,
            "missing" => fs::remove_file(incoming.path().join("notes/scratch.md"))?,
            _ => {}
        }
        drop(ws);
        let before = fs::read(&page)?;
        if matches!(state, "unexpected" | "missing") {
            assert!(Workspace::open(&root, None).is_err());
            assert_eq!(before, fs::read(&page)?);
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
    let mut ws = Workspace::create(dir.path(), false)?;
    let point = json!({"library":ws.id,"action":"put","base":1,"name":"待理解",
        "id":Uuid::from_u128(19).to_string(),"requestId":Uuid::from_u128(25).to_string(),
        "question":"","lit":false,"aliases":[],"home":null,"bindings":[],"references":[]});
    let result = points::query(&mut ws, "points.change", &point)?;
    assert_eq!(result["version"], 2);
    common(&ws)?;
    let other = tempdir()?;
    let mut remote = Workspace::create(other.path(), false)?;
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
    let mut remote = Workspace::create(&a_dir, false)?;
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
        "INSERT INTO operations(request,fingerprint,note,revision,pending) VALUES(?,'fp',?,2,NULL)",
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

    // Tampered local file must block remote purge receive without deleting the file.
    let local_victim_md = b_dir.join("notes").join(format!("{victim}.md"));
    let original_md = fs::read(&local_victim_md)?;
    fs::write(&local_victim_md, b"external edit")?;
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
    assert_eq!(fs::read(&local_victim_md)?, b"external edit");
    fs::write(&local_victim_md, &original_md)?;

    // Clean receive succeeds and removes victim.md, only_img, visits, and operations while keeping shared_img.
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
    fs::remove_file(a_dir.join("notes/assets").join(&spare))?;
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
    assert_eq!(fs::read(&local_victim_md)?, original_md);
    assert!(b_dir.join("notes/assets").join(&only_img).exists());
    assert_eq!(
        fs::read(b_dir.join("notes/assets").join(&spare))?,
        spare_bytes
    );

    Incoming {
        library: local.id.clone(),
        dir: stage2,
        previous: "a".repeat(40),
        head: "b".repeat(40),
        info: info2,
    }
    .apply(&mut local)?;
    assert!(!local_victim_md.exists());
    assert!(!b_dir.join("notes/assets").join(&only_img).exists());
    assert!(b_dir.join("notes/assets").join(&shared_img).exists());
    assert!(b_dir.join("notes/assets").join(&spare).exists());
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
    let unpurged = Workspace::create(unpurged_dir.path(), false)?;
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
    for phase in ["accepted", "md_deleted", "all_deleted"] {
        let root = tempdir()?;
        let a_dir = root.path().join("A");
        let b_dir = root.path().join("B");
        fs::create_dir(&a_dir)?;
        fs::create_dir(&b_dir)?;
        let mut remote = Workspace::create(&a_dir, false)?;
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
        let md = b_dir.join("notes").join(format!("{victim}.md"));
        let img = b_dir.join("notes/assets").join(&only_img);
        match phase {
            "md_deleted" => fs::remove_file(&md)?,
            "all_deleted" => {
                fs::remove_file(&md)?;
                fs::remove_file(&img)?;
            }
            _ => {}
        }
        drop(local);
        for _ in 0..2 {
            let ws = Workspace::open(&b_dir, None)?;
            assert!(!md.exists(), "{phase}");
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

#[test]
fn receiving_remote_island_changes_updates_local_islands_cleanly() -> Checked<()> {
    let root = tempdir()?;
    let a_dir = root.path().join("A");
    let b_dir = root.path().join("B");
    fs::create_dir(&a_dir)?;
    fs::create_dir(&b_dir)?;
    let mut remote = Workspace::create(&a_dir, false)?;
    remote
        .change_tree(serde_json::from_value(json!({
            "library":remote.id,"action":"create","requestId":Uuid::from_u128(201).to_string(),
            "base":1,"parent":null,"title":"数学"
        }))?)
        .unwrap();
    let math = remote
        .pages()?
        .into_iter()
        .find(|p| p.title == "数学")
        .unwrap()
        .id;
    remote
        .change_tree(serde_json::from_value(json!({
            "library":remote.id,"action":"create","requestId":Uuid::from_u128(202).to_string(),
            "base":2,"parent":math,"title":"线性代数"
        }))?)
        .unwrap();
    let la = remote
        .pages()?
        .into_iter()
        .find(|p| p.title == "线性代数")
        .unwrap()
        .id;

    let seed = tempdir()?;
    let seed_info = archive::export(&remote, seed.path(), &remote.id)?;
    let mut local = archive::materialize(seed.path(), &b_dir)?;
    Checkpoint::read("a".repeat(40), &seed_info, seed.path())?.confirm(&local.db)?;
    let lineage = remote.id.clone();
    local
        .db
        .execute("UPDATE vault SET lineage=? WHERE singleton=1", [&lineage])?;

    // Remote pins depth-2 island (auto-pins parent).
    remote
        .change_tree(serde_json::from_value(json!({
            "library":remote.id,"action":"island","requestId":Uuid::from_u128(203).to_string(),
            "base":3,"id":la,"pinned":true
        }))?)
        .unwrap();
    let stage1 = Builder::new()
        .prefix(".receive-")
        .rand_bytes(16)
        .tempdir_in(vault::backup_dir(&local)?)?;
    let info1 = archive::export(&remote, stage1.path(), &lineage)?;
    Incoming {
        library: local.id.clone(),
        dir: stage1,
        previous: "a".repeat(40),
        head: "b".repeat(40),
        info: info1,
    }
    .apply(&mut local)?;
    assert!(local.pages()?.iter().find(|p| p.id == math).unwrap().island);
    assert!(local.pages()?.iter().find(|p| p.id == la).unwrap().island);

    // Remote unpins mother island (clears child too) -> local clears both markers.
    remote
        .change_tree(serde_json::from_value(json!({
            "library":remote.id,"action":"island","requestId":Uuid::from_u128(204).to_string(),
            "base":4,"id":math,"pinned":false
        }))?)
        .unwrap();
    let stage2 = Builder::new()
        .prefix(".receive-")
        .rand_bytes(16)
        .tempdir_in(vault::backup_dir(&local)?)?;
    let info2 = archive::export(&remote, stage2.path(), &lineage)?;
    Incoming {
        library: local.id.clone(),
        dir: stage2,
        previous: "b".repeat(40),
        head: "c".repeat(40),
        info: info2,
    }
    .apply(&mut local)?;
    assert!(!local.pages()?.iter().find(|p| p.id == math).unwrap().island);
    assert!(!local.pages()?.iter().find(|p| p.id == la).unwrap().island);
    drop(local);
    Workspace::open(&b_dir, None)?;
    Ok(())
}
