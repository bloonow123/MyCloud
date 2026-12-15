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
