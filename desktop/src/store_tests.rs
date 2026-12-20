use super::*;
use crate::{Action, Desktop};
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
    let mut ws = Workspace::create(dir.path(), false).unwrap();
    let receipt = ws.save(illustrated(&ws)).unwrap();
    assert_eq!(receipt.revision, 2);
    drop(ws);
    let mut ws = Workspace::open(dir.path(), None).unwrap();
    let note = ws.read("scratch").unwrap();
    assert_eq!(note.text, illustrated(&ws).text);
    assert_eq!(note.assets.len(), 1);
    assert_eq!(ws.lookup(&illustrated(&ws)).unwrap(), Some(receipt));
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

fn accept_illustrated(ws: &Workspace) -> String {
    let request = illustrated(ws);
    let verified = request.validate(&ws.id).unwrap();
    let plan = ws.prepare(&request, &verified).unwrap();
    let batch = plan.batch.clone();
    ws.accept(&request, &verified, plan).unwrap();
    batch
}

#[test]
fn old_workspace_is_rejected_before_publishing_pending_save() -> Checked<()> {
    for version in [5, 7] {
        let dir = tempdir()?;
        let root = dir.path().join("old");
        fs::create_dir(&root)?;
        let ws = Workspace::create(&root, false)?;
        let batch = accept_illustrated(&ws);
        let request = illustrated(&ws);
        // Leave the entire pending plan usable: the format gate alone must stop it.
        ws.db.pragma_update(None, "user_version", version)?;
        drop(ws);
        let path = root.join("mycloud.sqlite3");
        let before = fs::read(&path)?;
        let notes = root.join("notes");
        let assets = notes.join("assets");
        let name = &request.assets[0].name;
        let error = Workspace::open(&root, None)
            .err()
            .expect("old format accepted");
        assert!(error.to_string().contains("新建知识库"));
        assert!(Workspace::create(&root, false).is_err());
        assert_eq!(fs::read(path)?, before);
        assert_eq!(fs::read(notes.join("scratch.md"))?, b"");
        assert_eq!(
            fs::read_to_string(notes.join(format!(".{batch}-scratch.md")))?,
            request.text
        );
        assert_eq!(
            fs::read(assets.join(format!(".{batch}-{name}")))?,
            b"GIF89a-test"
        );
        assert!(!assets.join(name).exists());
        assert!(!dir.path().join("old.backups").exists());
    }
    Ok(())
}

#[test]
fn a_pasted_image_inside_a_code_block_is_not_silently_dropped() {
    let dir = tempdir().unwrap();
    let mut ws = Workspace::create(dir.path(), false).unwrap();
    let mut request = illustrated(&ws);
    request.text = format!("~~~\n{}\n~~~", request.text);
    assert_eq!(ws.save(request).unwrap_err().kind, "rejected");
    assert_eq!(ws.read("scratch").unwrap().revision, 1);
    let mut total = PAGE_LIMIT - 4;
    count_image(&mut total, 3).unwrap();
    assert!(count_image(&mut total, 1).is_err());
}

#[test]
fn interrupted_publication_resumes_before_image_after_image_and_after_markdown() {
    for phase in 0..3 {
        let dir = tempdir().unwrap();
        let ws = Workspace::create(dir.path(), false).unwrap();
        let batch = accept_illustrated(&ws);
        let request = illustrated(&ws);
        let notes = dir.path().join("notes");
        let images = notes.join("assets");
        let name = &request.assets[0].name;
        if phase >= 1 {
            fs::rename(images.join(format!(".{batch}-{name}")), images.join(name)).unwrap();
        }
        if phase == 2 {
            fs::rename(
                notes.join(format!(".{batch}-scratch.md")),
                notes.join("scratch.md"),
            )
            .unwrap();
        }
        drop(ws);
        for _ in 0..2 {
            let mut ws = Workspace::open(dir.path(), None).unwrap();
            assert_eq!(ws.lookup(&request).unwrap().unwrap().revision, 2);
            let note = ws.read("scratch").unwrap();
            assert_eq!(note.revision, 2);
            assert_eq!(note.text, request.text);
            assert_eq!(note.assets[0].name, *name);
        }
    }
}

#[test]
fn third_version_or_missing_dependency_never_publishes() {
    for damage in ["markdown", "image", "intent"] {
        let dir = tempdir().unwrap();
        let ws = Workspace::create(dir.path(), false).unwrap();
        let batch = accept_illustrated(&ws);
        let original = dir.path().join("notes/scratch.md");
        let images = dir.path().join("notes/assets");
        let name = &illustrated(&ws).assets[0].name;
        match damage {
            "markdown" => fs::write(&original, b"external").unwrap(),
            "image" => fs::remove_file(images.join(format!(".{batch}-{name}"))).unwrap(),
            _ => {
                ws.db
                    .execute("UPDATE operations SET fingerprint='damaged'", [])
                    .unwrap();
            }
        }
        let before = fs::read(&original).unwrap();
        drop(ws);
        assert!(Workspace::open(dir.path(), None).is_err());
        assert_eq!(fs::read(&original).unwrap(), before);
        assert!(!images.join(name).exists());
    }
}

#[test]
fn pending_reference_plan_recovers_once_and_rejects_altered_coordinates() {
    for phase in ["accepted", "published", "corrupt"] {
        let dir = tempdir().unwrap();
        let mut ws = Workspace::create(dir.path(), false).unwrap();
        ws.save(edit(&ws, "原文")).unwrap();
        let anchor = "b".repeat(32);
        let target = serde_json::json!({"id":"scratch","anchor":anchor,"base":2,
                                     "kind":"range","start":0,"end":1});
        references::query(&ws, "anchors", &target).unwrap();
        let mut req = edit(&ws, "标题\n原文");
        req.request_id = SECOND.into();
        req.base = 2;
        req.edits = Some(
            serde_json::from_value(serde_json::json!([
                {"from":0,"to":0,"insert":"标题\n"}
            ]))
            .unwrap(),
        );
        let verified = req.validate(&ws.id).unwrap();
        let plan = ws.prepare(&req, &verified).unwrap();
        let notes = dir.path().join("notes");
        let stage = notes.join(format!(".{}-scratch.md", plan.batch));
        let original = notes.join("scratch.md");
        ws.accept(&req, &verified, plan).unwrap();
        match phase {
            "published" => fs::rename(stage, &original).unwrap(),
            "corrupt" => {
                ws.db.execute(
                    "UPDATE operations SET pending=json_set(pending,'$.anchors[0][2]',0) WHERE request=?",
                    [SECOND],
                ).unwrap();
            }
            _ => {}
        }
        drop(ws);
        if phase == "corrupt" {
            assert!(Workspace::open(dir.path(), None).is_err());
            assert_eq!(fs::read_to_string(original).unwrap(), "原文");
            continue;
        }
        let mut ws = Workspace::open(dir.path(), None).unwrap();
        assert_eq!(ws.save(req).unwrap().revision, 3);
        let preview = references::query(&ws, "preview", &target).unwrap();
        assert_eq!(preview["start"], 1);
        assert_eq!(preview["parts"][0]["text"], "原文");
    }
}

#[test]
fn loose_images_are_not_library_assets_and_paths_cannot_escape() {
    let dir = tempdir().unwrap();
    let mut ws = Workspace::create(dir.path(), false).unwrap();
    let request = illustrated(&ws);
    let notes = dir.path().join("notes");
    fs::write(
        notes.join("assets").join(&request.assets[0].name),
        b"GIF89a-test",
    )
    .unwrap();
    assert!(ws.save(edit(&ws, &request.text)).is_err());
    assert!(ws.save(request).is_err());
    assert!(ws.read("../outside").is_err());
    let mut change = edit(&ws, "新稿");
    change.id = "../outside".into();
    assert_eq!(ws.save(change).unwrap_err().kind, "rejected");
    assert_eq!(ws.read("scratch").unwrap().revision, 1);
    let other = dir.path().join("outside");
    fs::hard_link(notes.join("scratch.md"), &other).unwrap();
    assert!(ws.save(edit(&ws, "新内容")).is_err());
    assert!(fs::read(other).unwrap().is_empty());
}

#[test]
fn failed_switch_keeps_old_lock_and_old_edits_cannot_target_a_new_library() {
    let a = tempdir().unwrap();
    let b = tempdir().unwrap();
    let desktop = Desktop::default();
    let first = desktop.select(None, Action::Create, a.path()).unwrap();
    let request = edit(desktop.active().unwrap().as_ref().unwrap(), "仅属于甲");
    assert!(
        desktop
            .select(Some(&first.id), Action::Open, b.path())
            .is_err()
    );
    assert!(Workspace::open(a.path(), None).is_err());
    assert_eq!(desktop.active().unwrap().as_ref().unwrap().id, first.id);
    let second = desktop
        .select(Some(&first.id), Action::Samples, b.path())
        .unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(second.pages.len(), 3);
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
