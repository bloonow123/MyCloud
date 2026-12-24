use super::*;
use crate::{Action, Desktop};
use std::{fs, path::PathBuf};
use tempfile::tempdir;

const REQUEST: &str = "7c519a80-f53e-4275-831f-d2c61db73aaa";
const SECOND: &str = "027dbb17-b8b5-4ad5-bc96-5dc29ba580fe";

fn edit(ws: &Workspace, text: &str) -> Save {
    Save {
        library: ws.id.clone(),
        id: "scratch".into(),
        request_id: REQUEST.into(),
        base: 1,
        text: text.into(),
        assets: vec![],
        release: None,
        edits: None,
        confirmation: None,
    }
}

fn illustrated(ws: &Workspace) -> Save {
    let bytes = b"GIF89a-test";
    let name = format!("{}.gif", digest(bytes));
    let mut request = edit(ws, &format!("正文\r\n\r\n![图](assets/{name})"));
    request.assets.push(Asset {
        name,
        data: STANDARD.encode(bytes),
    });
    request
}

#[test]
fn lost_confirmation_and_late_replay_do_not_republish() {
    let dir = tempdir().unwrap();
    let mut ws = Workspace::with_scratch(dir.path(), &[]).unwrap();
    let receipt = ws.save(illustrated(&ws)).unwrap();
    assert_eq!(receipt.revision, 2);
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None).unwrap();
    let note = ws.read("scratch").unwrap();
    assert_eq!(note.text, illustrated(&ws).text);
    assert_eq!(note.assets.len(), 1);
    assert_eq!(
        ws.lookup(&illustrated(&ws)).unwrap(),
        SaveLookup::Found(receipt)
    );
    assert!(ws.lookup(&edit(&ws, "不同正文")).is_err());
    assert_eq!(ws.save(edit(&ws, "不同正文")).unwrap_err().kind, "rejected");
    let mut next = edit(&ws, "下一版");
    next.request_id = SECOND.into();
    assert_eq!(ws.save(next).unwrap_err().kind, "rejected");
    let mut next = edit(&ws, "下一版");
    next.request_id = SECOND.into();
    next.base = 2;
    assert_eq!(ws.save(next).unwrap().revision, 3);
    assert_eq!(ws.save(illustrated(&ws)).unwrap().revision, 2);
    assert_eq!(ws.read("scratch").unwrap().text, "下一版");
}

#[test]
fn a_failed_preflight_only_releases_the_exact_unaccepted_request() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["another"])?;
    let mut over = edit(&ws, "");
    over.text = "x".repeat(TEXT_LIMIT as usize + 1);
    assert_eq!(ws.save(edit(&ws, &over.text)).unwrap_err().kind, "rejected");
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    let result = serde_json::to_value(ws.lookup(&over)?)?;
    assert_eq!(result["library"], ws.id);
    assert_eq!(result["id"], "scratch");
    assert_eq!(result["requestId"], REQUEST);
    assert_eq!(result["base"], 1);
    assert!(result["notAccepted"].as_str().unwrap().contains("超出限制"));
    assert!(serde_json::to_value(ws.lookup(&edit(&ws, "正常请求"))?)?.is_null());

    let mut invalid = illustrated(&ws);
    invalid.assets[0].data = STANDARD.encode(b"not a GIF");
    assert!(matches!(
        ws.lookup(&invalid)?,
        SaveLookup::NotAccepted { .. }
    ));
    invalid.library = "other".into();
    assert!(ws.lookup(&invalid).is_err());
    invalid.library = ws.id.clone();
    invalid.request_id = "bad".into();
    assert!(ws.lookup(&invalid).is_err());
    invalid.request_id = REQUEST.into();

    // An existing receipt for the same request ID must not be interpreted
    // as absence even when its page differs and the new payload is invalid.
    let mut other = edit(&ws, "另一篇");
    other.id = "another".into();
    ws.save(other).unwrap();
    assert!(ws.lookup(&invalid).is_err());
    let mut saved = edit(&ws, "原文");
    saved.request_id = SECOND.into();
    ws.save(saved).unwrap();
    invalid.request_id = Uuid::from_u128(3).to_string();
    assert!(ws.lookup(&invalid).is_err());
    assert_eq!(ws.read("scratch")?.revision, 2);
    Ok(())
}

#[test]
fn only_an_acknowledged_save_of_the_same_page_is_released_on_commit() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &["another"])?;
    ws.save(edit(&ws, "第一稿")).unwrap();
    let mut other = edit(&ws, "其他页");
    other.id = "another".into();
    other.request_id = uuid::Uuid::from_u128(1).to_string();
    other.release = Some(REQUEST.into());
    ws.save(other).unwrap();
    assert!(matches!(
        ws.lookup(&edit(&ws, "第一稿"))?,
        SaveLookup::Found(_)
    ));

    let mut next = edit(&ws, "第二稿");
    next.base = 2;
    next.request_id = SECOND.into();
    next.release = Some(REQUEST.into());
    let verified = next.validate(&ws.id)?;
    drop(ws.prepare(&next, &verified)?);
    assert!(matches!(
        ws.lookup(&edit(&ws, "第一稿"))?,
        SaveLookup::Found(_)
    ));
    ws.save(next).unwrap();
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    let mut replay = edit(&ws, "第二稿");
    replay.base = 2;
    replay.request_id = SECOND.into();
    // The new request fingerprint does not include receipt maintenance.
    assert!(matches!(
        ws.lookup(&replay)?,
        SaveLookup::Found(Receipt { revision: 3, .. })
    ));
    assert!(ws.lookup(&edit(&ws, "第一稿")).is_err());
    assert!(ws.save(edit(&ws, "第一稿")).is_err());
    assert_eq!(ws.read("scratch")?.text, "第二稿");
    Ok(())
}

fn accept_illustrated(ws: &mut Workspace) -> Checked<(PathBuf, PathBuf)> {
    let request = illustrated(ws);
    let verified = request.validate(&ws.id)?;
    ws.prepare(&request, &verified)?.commit()?;
    let name = &request.assets[0].name;
    let batch: String =
        ws.db
            .query_row("SELECT pending FROM assets WHERE name=?", [name], |r| {
                r.get(0)
            })?;
    let assets = ws.root.join("assets");
    Ok((assets.join(format!(".{batch}-{name}")), assets.join(name)))
}

#[test]
fn old_workspace_is_rejected_before_file_recovery() -> Checked<()> {
    let dir = tempdir()?;
    let root = dir.path().join("old");
    fs::create_dir(&root)?;
    let mut ws = Workspace::with_scratch(&root, &[])?;
    let (stage, target) = accept_illustrated(&mut ws)?;
    ws.db.pragma_update(None, "user_version", 8)?;
    drop(ws);
    let path = root.join("mycloud.sqlite3");
    // A v8 workspace has no top-level assets directory. The format error
    // must come first, without repairing the layout or resuming work.
    let notes = root.join("notes");
    fs::create_dir(&notes)?;
    fs::rename(root.join("assets"), notes.join("assets"))?;
    let before = fs::read(&path)?;
    let error = Workspace::open(&root, None)
        .err()
        .expect("old format accepted");
    assert!(error.to_string().contains("新建知识库"));
    assert!(Workspace::create(&root).is_err());
    assert_eq!(fs::read(path)?, before);
    assert_eq!(
        fs::read(notes.join("assets").join(stage.file_name().unwrap()))?,
        b"GIF89a-test"
    );
    assert!(
        !notes
            .join("assets")
            .join(target.file_name().unwrap())
            .exists()
    );
    assert!(!root.join("assets").exists());
    Ok(())
}

#[test]
fn a_pasted_image_inside_a_code_block_is_not_silently_dropped() {
    let dir = tempdir().unwrap();
    let mut ws = Workspace::with_scratch(dir.path(), &[]).unwrap();
    let mut request = illustrated(&ws);
    request.text = format!("~~~\n{}\n~~~", request.text);
    assert_eq!(ws.save(request).unwrap_err().kind, "rejected");
    assert_eq!(ws.read("scratch").unwrap().revision, 1);
    let mut total = PAGE_LIMIT - 4;
    count_image(&mut total, 3).unwrap();
    assert!(count_image(&mut total, 1).is_err());
}

#[test]
fn unpublished_images_do_not_change_the_page_before_commit() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    let request = illustrated(&ws);
    let verified = request.validate(&ws.id)?;
    let target = ws.root.join("assets").join(&request.assets[0].name);
    let prepared = ws.prepare(&request, &verified)?;
    assert_eq!(document_at(&prepared.tx, "scratch")?.1, request.text);
    drop(prepared);
    assert_eq!(fs::read_dir(ws.root.join("assets"))?.count(), 0);
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert_eq!(ws.lookup(&request)?, SaveLookup::Missing);
    assert_eq!(document(&ws, "scratch")?, (1, String::new()));
    assert!(!registered(&ws, &request.assets[0].name)?);
    assert!(!target.exists());
    ws.save(request).unwrap();
    assert_eq!(fs::read(target)?, b"GIF89a-test");
    Ok(())
}

#[test]
fn a_rejected_second_image_removes_both_uncommitted_stages() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    let mut request = illustrated(&ws);
    let bytes = b"GIF89a-second";
    let name = format!("{}.gif", digest(bytes));
    request
        .text
        .push_str(&format!("\n\n![second](assets/{name})"));
    request.assets.push(Asset {
        name,
        data: STANDARD.encode(bytes),
    });
    ws.db.execute_batch(
        "CREATE TEMP TRIGGER reject_second BEFORE INSERT ON assets
         WHEN EXISTS(SELECT 1 FROM assets)
         BEGIN SELECT RAISE(ABORT,'second image'); END;",
    )?;
    let error = ws.save(request).unwrap_err();
    assert_eq!(error.kind, "rejected");
    assert_eq!(fs::read_dir(ws.root.join("assets"))?.count(), 0);
    assert_eq!(document(&ws, "scratch")?, (1, String::new()));
    assert_eq!(
        ws.db
            .query_row("SELECT count(*) FROM assets", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn stage_cleanup_preserves_replacements_and_names_it_did_not_create() -> Checked<()> {
    let dir = tempdir()?;
    let path = dir.path().join(".stage");
    let moved = dir.path().join(".moved");
    let occupied = dir.path().join(".occupied");
    fs::write(&occupied, b"existing")?;
    let mut stages = StagedImages::default();
    stages.write(path.clone(), b"created")?;
    fs::rename(&path, &moved)?;
    fs::write(&path, b"replacement")?;
    assert!(stages.write(occupied.clone(), b"other").is_err());
    drop(stages);
    assert_eq!(fs::read(path)?, b"replacement");
    assert_eq!(fs::read(moved)?, b"created");
    assert_eq!(fs::read(occupied)?, b"existing");
    Ok(())
}

#[test]
fn committed_images_resume_before_and_after_file_publish() -> Checked<()> {
    for moved in [false, true] {
        let dir = tempdir()?;
        let mut ws = Workspace::with_scratch(dir.path(), &[])?;
        let (stage, target) = accept_illustrated(&mut ws)?;
        let request = illustrated(&ws);
        assert_eq!(document(&ws, "scratch")?, (2, request.text.clone()));
        if moved {
            fs::rename(&stage, &target)?;
        }
        drop(ws);
        for _ in 0..2 {
            let mut ws = Workspace::open(dir.path(), None)?;
            assert!(matches!(
                ws.lookup(&request)?,
                SaveLookup::Found(Receipt { revision: 2, .. })
            ));
            let note = ws.read("scratch")?;
            assert_eq!(note.text, request.text);
            assert_eq!(note.assets[0].name, request.assets[0].name);
            assert!(!stage.exists());
            assert!(target.exists());
            assert!(
                !ws.db
                    .prepare("SELECT 1 FROM assets WHERE pending IS NOT NULL")?
                    .exists([])?
            );
            assert_eq!(ws.save(illustrated(&ws)).unwrap().revision, 2);
        }
    }
    Ok(())
}

#[test]
fn damaged_missing_or_occupied_image_never_acknowledges_or_clobbers() -> Checked<()> {
    for damage in ["occupied", "staged", "missing", "batch", "published"] {
        let dir = tempdir()?;
        let mut ws = Workspace::with_scratch(dir.path(), &[])?;
        let (stage, target) = accept_illustrated(&mut ws)?;
        let request = illustrated(&ws);
        match damage {
            "occupied" => fs::write(&target, b"foreign")?,
            "staged" => fs::write(&stage, b"other")?,
            "missing" => fs::remove_file(&stage)?,
            "batch" => {
                ws.db
                    .execute("UPDATE assets SET pending='../outside'", [])?;
            }
            _ => {
                fs::rename(&stage, &target)?;
                fs::write(&target, b"changed after publication")?;
            }
        }
        let originals = (fs::read(&stage).ok(), fs::read(&target).ok());
        assert!(ws.lookup(&request).is_err());
        drop(ws);
        assert!(Workspace::open(dir.path(), None).is_err());
        assert_eq!((fs::read(&stage).ok(), fs::read(&target).ok()), originals);
    }
    Ok(())
}

#[test]
fn text_and_reference_updates_are_atomic_and_replay_once() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    ws.save(edit(&ws, "原文")).unwrap();
    let target = serde_json::json!({"id":"scratch","anchor":"b".repeat(32),"revision":2,
                                    "kind":"range","start":0,"end":1});
    references::query(&ws, "anchors", &target)?;
    let mut req = edit(&ws, "标题\n原文");
    req.request_id = SECOND.into();
    req.base = 2;
    req.edits = Some(serde_json::from_value(serde_json::json!([
        {"from":0,"to":0,"insert":"标题\n"}
    ]))?);
    let verified = req.validate(&ws.id)?;
    drop(ws.prepare(&req, &verified)?);
    assert_eq!(ws.read("scratch")?.text, "原文");
    assert_eq!(ws.lookup(&req)?, SaveLookup::Missing);
    assert_eq!(references::query(&ws, "preview", &target)?["start"], 0);
    ws.prepare(&req, &verified)?.commit()?;
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None)?;
    assert_eq!(ws.save(req).unwrap().revision, 3);
    let preview = references::query(&ws, "preview", &target)?;
    assert_eq!(preview["start"], 1);
    assert_eq!(preview["parts"][0]["text"], "原文");
    Ok(())
}

#[test]
fn loose_images_are_not_library_assets_and_paths_cannot_escape() -> Checked<()> {
    let dir = tempdir()?;
    let mut ws = Workspace::with_scratch(dir.path(), &[])?;
    let request = illustrated(&ws);
    let image = ws.root.join("assets").join(&request.assets[0].name);
    fs::write(&image, b"GIF89a-test")?;
    assert!(ws.save(edit(&ws, &request.text)).is_err());
    assert!(ws.save(request).is_err());
    assert!(ws.read("../outside").is_err());
    let mut change = edit(&ws, "新稿");
    change.id = "../outside".into();
    assert_eq!(ws.save(change).unwrap_err().kind, "rejected");
    assert_eq!(ws.read("scratch")?.revision, 1);
    let outside = tempdir()?;
    let alias = outside.path().join("outside");
    fs::hard_link(&image, &alias)?;
    assert!(ws.save(illustrated(&ws)).is_err());
    assert_eq!(fs::read(alias)?, b"GIF89a-test");
    Ok(())
}

#[test]
fn failed_switch_keeps_old_lock_and_old_edits_cannot_target_a_new_library() {
    let a = tempdir().unwrap();
    let b = tempdir().unwrap();
    let desktop = Desktop::default();
    drop(Workspace::with_scratch(a.path(), &[]).unwrap());
    let first = desktop.select(None, Action::Open, a.path()).unwrap();
    let request = edit(desktop.active().unwrap().as_ref().unwrap(), "仅属于甲");
    assert!(
        desktop
            .select(Some(&first.id), Action::Open, b.path())
            .is_err()
    );
    assert!(Workspace::open(a.path(), None).is_err());
    assert_eq!(desktop.active().unwrap().as_ref().unwrap().id, first.id);
    // Use the same page ID and revision so only the library ID rejects the old edit.
    drop(Workspace::with_scratch(b.path(), &[]).unwrap());
    let second = desktop
        .select(Some(&first.id), Action::Open, b.path())
        .unwrap();
    assert_ne!(first.id, second.id);
    assert!(
        desktop
            .select(Some(&first.id), Action::Open, a.path())
            .is_err()
    );
    let mut lock = desktop.active().unwrap();
    let current = lock.as_mut().unwrap();
    assert_eq!(current.save(request).unwrap_err().kind, "rejected");
    assert!(current.read("scratch").unwrap().text.is_empty());
    assert!(Workspace::open(a.path(), None).is_ok());
}
