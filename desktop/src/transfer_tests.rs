use super::*;
use crate::{discovery, organize, points, references, vault};
use base64::{Engine, engine::general_purpose::STANDARD};
use tempfile::tempdir;
use uuid::Uuid;

fn id(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

fn local(root: &TempDir) -> Checked<Workspace> {
    let dir = root.path().join("local");
    fs::create_dir(&dir)?;
    Workspace::with_scratch(&dir, &["other"])
}

fn save(ws: &mut Workspace, key: u128, note: &str, text: &str, assets: Value) -> Checked<()> {
    let request = json!({"library":ws.id,"id":note,"requestId":id(key),
        "base":references::active(&ws.db,note)?,"text":text,"assets":assets});
    ws.save(serde_json::from_value(request)?).unwrap();
    Ok(())
}

fn tree(ws: &mut Workspace, key: u128, mut command: Value) -> Checked<()> {
    command["library"] = json!(ws.id);
    command["requestId"] = json!(id(key));
    command["base"] = json!(ws.tree_version()?);
    ws.change_tree(serde_json::from_value(command)?).unwrap();
    Ok(())
}

fn recycle(ws: &mut Workspace, note: &str) -> Checked<()> {
    let preview = organize::query(ws, "organize.deletion", &json!({"id":note}))?;
    tree(
        ws,
        100,
        json!({"id":note,"action":"delete","parent":null,
        "revision":preview["revision"],"token":preview["token"]}),
    )
}

fn purge(ws: &mut Workspace, note: &str) -> Checked<()> {
    recycle(ws, note)?;
    let preview = organize::query(ws, "organize.purge", &json!({"id":note}))?;
    tree(
        ws,
        101,
        json!({"id":note,"action":"purge",
        "revision":preview["revision"],"token":preview["token"]}),
    )
}

// Create one exact comparison base and an independent second installation.
struct Base {
    snapshot: TempDir,
    checkpoint: Checkpoint,
    lineage: String,
}

impl Base {
    fn fork(ws: &Workspace) -> Checked<(Self, Workspace)> {
        let lineage: String = ws
            .db
            .query_row("SELECT lineage FROM vault", [], |r| r.get(0))?;
        let snapshot = tempdir()?;
        let info = archive::export(ws, snapshot.path(), &lineage)?;
        let other = ws.root.with_file_name("remote");
        fs::create_dir(&other)?;
        let remote = archive::materialize(snapshot.path(), &other)?;
        let checkpoint = Checkpoint::new("a".repeat(40), &info);
        ws.db.execute(
            "UPDATE vault SET repo='user/repo',branch='data',enabled=1",
            [],
        )?;
        checkpoint.confirm(&ws.db)?;
        Ok((
            Self {
                snapshot,
                checkpoint,
                lineage,
            },
            remote,
        ))
    }

    fn incoming(&self, ws: &Workspace, remote: &Workspace) -> Checked<Incoming> {
        let (base, _) = archive::verified(self.snapshot.path())?;
        let staged = Builder::new()
            .prefix(".receive-")
            .rand_bytes(16)
            .tempdir_in(vault::backup_dir(ws)?)?;
        let info = archive::export(remote, staged.path(), &self.lineage)?;
        Incoming::new(
            ws,
            ("user/repo", "data"),
            &self.checkpoint,
            &base,
            "b".repeat(40),
            staged,
            info,
        )
    }
}

fn reviewed(
    ws: &Workspace,
    incoming: Incoming,
    mode: Mode,
    choices: &Choices,
) -> Checked<Candidate> {
    let preview = incoming.preview(ws, mode, choices)?;
    assert!(preview["blocked"].is_null(), "{preview}");
    incoming.prepare(ws, mode, choices, preview["token"].as_str().unwrap())
}

#[test]
fn interrupted_receive_resumes_exact_candidate_or_preserves_the_original() -> Checked<()> {
    for phase in [
        "accepted",
        "deleted",
        "written",
        "unexpected",
        "missing",
        "occupied",
    ] {
        let root = tempdir()?;
        let mut ws = local(&root)?;
        let old = b"GIF89a-old";
        let old_name = format!("{}.gif", digest(old));
        let new = b"GIF89a-new";
        let new_name = format!("{}.gif", digest(new));
        let assets = ws.root.join("assets");
        let old_file = assets.join(&old_name);
        let new_file = assets.join(&new_name);
        save(
            &mut ws,
            1,
            "scratch",
            &format!("![旧](assets/{old_name})"),
            json!([{"name":old_name,"data":STANDARD.encode(old)}]),
        )?;
        save(&mut ws, 2, "other", "原稿", json!([]))?;
        let (base, mut remote) = Base::fork(&ws)?;
        purge(&mut remote, "scratch")?;
        let text = format!("更新 ![图](assets/{new_name})");
        save(
            &mut remote,
            3,
            "other",
            &text,
            json!([{"name":new_name,"data":STANDARD.encode(new)}]),
        )?;

        let incoming = base.incoming(&ws, &remote)?;
        let Candidate::Replace(dir, record) =
            reviewed(&ws, incoming, Mode::Remote, &Choices::new())?
        else {
            panic!("expected a replacement")
        };
        let stage = dir.keep();
        ws.db.execute("UPDATE vault SET receiving=?", [&record])?;
        match phase {
            "deleted" => fs::remove_file(&old_file)?,
            "written" => {
                fs::remove_file(&old_file)?;
                fs::write(&new_file, new)?
            }
            "unexpected" => {
                ws.db
                    .execute("UPDATE notes SET content='意外改动' WHERE id='other'", [])?;
            }
            "missing" => fs::remove_file(stage.join(archive::DATABASE))?,
            "occupied" => fs::write(&new_file, b"unrelated")?,
            _ => {}
        }
        let path = ws.root.clone();
        let identity = ws.id.clone();
        drop(ws);
        if matches!(phase, "unexpected" | "missing" | "occupied") {
            assert!(Workspace::open(&path, None).is_err(), "{phase}");
            let db = Connection::open(path.join(archive::DATABASE))?;
            assert!(
                db.prepare("SELECT 1 FROM vault WHERE receiving=?")?
                    .exists([record])?
            );
            assert_eq!(read_base(&db)?.head, base.checkpoint.head);
            assert!(stage.is_dir());
            assert_eq!(fs::read(&old_file)?, old);
            if phase == "occupied" {
                assert_eq!(fs::read(&new_file)?, b"unrelated");
            }
            let before: String =
                db.query_row("SELECT content FROM notes WHERE id='other'", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(
                before,
                if phase == "unexpected" {
                    "意外改动"
                } else {
                    "原稿"
                }
            );
            continue;
        }
        for _ in 0..2 {
            let ws = Workspace::open(&path, None)?;
            assert_eq!(ws.id, identity);
            assert!(store::document(&ws, "scratch").is_err());
            assert_eq!(store::document(&ws, "other")?, (3, text.clone()));
            assert!(!old_file.exists());
            assert_eq!(fs::read(&new_file)?, new);
            assert_eq!(read_base(&ws.db)?.head, "b".repeat(40));
            assert!(
                ws.db
                    .prepare("SELECT 1 FROM vault WHERE receiving IS NULL")?
                    .exists([])?
            );
            assert!(
                !ws.db
                    .prepare("SELECT 1 FROM note_operations WHERE note='scratch'")?
                    .exists([])?
            );
            assert!(
                ws.db
                    .prepare("SELECT 1 FROM note_operations WHERE note='other' AND revision=2")?
                    .exists([])?
            );
        }
    }
    Ok(())
}

#[test]
fn confirmed_purge_distinguishes_exclusive_shared_reimported_and_foreign_images() -> Checked<()> {
    let root = tempdir()?;
    let mut ws = local(&root)?;
    let assets = ws.root.join("assets");
    let exclusive = b"GIF89a-only";
    let shared = b"GIF89a-shared";
    let spare = b"GIF89a-spare";
    let sole = format!("{}.gif", digest(exclusive));
    let both = format!("{}.gif", digest(shared));
    let reused = format!("{}.gif", digest(spare));
    save(
        &mut ws,
        1,
        "scratch",
        &format!("![独](assets/{sole}) ![共](assets/{both}) ![再用](assets/{reused})"),
        json!([{"name":sole,"data":STANDARD.encode(exclusive)},{"name":both,"data":STANDARD.encode(shared)},
            {"name":reused,"data":STANDARD.encode(spare)}]),
    )?;
    let keep = format!("![共](assets/{both})");
    save(&mut ws, 2, "other", &keep, json!([]))?;
    references::query(
        &ws,
        "anchors",
        &json!({"id":"scratch","base":2,"kind":"range","start":0,"end":1,"anchor":"a".repeat(32)}),
    )?;
    discovery::visit(
        &mut ws,
        "visit",
        &json!({"kind":"page","id":"scratch","source":id(3),"sequence":1,"elapsedMs":1200}),
    )?;
    let (base, mut remote) = Base::fork(&ws)?;
    purge(&mut remote, "scratch")?;
    // Same bytes are imported again, then unreferenced. They are still registered.
    save(
        &mut remote,
        4,
        "other",
        &format!("{keep} ![再用](assets/{reused})"),
        json!([{"name":reused,"data":STANDARD.encode(spare)}]),
    )?;
    save(&mut remote, 5, "other", &keep, json!([]))?;
    let before = store::document(&ws, "scratch")?.1;
    let incoming = base.incoming(&ws, &remote)?;
    let choices = Choices::new();
    let preview = incoming.preview(&ws, Mode::Remote, &choices)?;
    let changes = preview["changes"].as_array().unwrap();
    assert!(
        changes
            .iter()
            .any(|v| v["id"] == "page:scratch" && v["removed"] == true)
    );
    assert!(
        changes
            .iter()
            .any(|v| v["id"] == format!("image:{sole}") && v["removed"] == true)
    );
    assert!(assets.join(&sole).exists());
    // Mutation after review cannot authorize any irreversible cleanup.
    ws.db.execute(
        "UPDATE notes SET content='external edit' WHERE id='scratch'",
        [],
    )?;
    assert!(
        incoming
            .prepare(
                &ws,
                Mode::Remote,
                &choices,
                preview["token"].as_str().unwrap()
            )
            .is_err()
    );
    assert!(assets.join(&sole).exists());
    ws.db
        .execute("UPDATE notes SET content=? WHERE id='scratch'", [before])?;
    let outside = root.path().join("outside.gif");
    fs::hard_link(assets.join(&sole), &outside)?;
    assert!(reviewed(&ws, base.incoming(&ws, &remote)?, Mode::Remote, &choices).is_err());
    assert_eq!(fs::read(&outside)?, exclusive);
    fs::remove_file(outside)?;
    let user = assets.join("unrelated.txt");
    fs::write(&user, b"leave me")?;
    let candidate = reviewed(&ws, base.incoming(&ws, &remote)?, Mode::Remote, &choices)?;
    candidate.apply(&mut ws)?;
    assert!(!assets.join(&sole).exists());
    assert_eq!(fs::read(assets.join(&both))?, shared);
    assert_eq!(fs::read(assets.join(&reused))?, spare);
    assert_eq!(fs::read(user)?, b"leave me");
    assert!(store::registered(&ws, &reused)?);
    assert!(
        !ws.db
            .prepare("SELECT 1 FROM anchors WHERE note='scratch'")?
            .exists([])?
    );
    assert!(
        !ws.db
            .prepare("SELECT 1 FROM visits WHERE kind='page' AND subject='scratch'")?
            .exists([])?
    );
    Ok(())
}

#[test]
fn preview_requires_the_same_local_revision_target_and_selection() -> Checked<()> {
    let root = tempdir()?;
    let mut ws = local(&root)?;
    let (base, mut remote) = Base::fork(&ws)?;
    save(&mut remote, 1, "scratch", "云端更新", json!([]))?;
    let choices = Choices::new();
    let incoming = base.incoming(&ws, &remote)?;
    let p = incoming.preview(&ws, Mode::Remote, &choices)?;
    save(&mut ws, 2, "scratch", "检查期间手动保存", json!([]))?;
    assert!(
        incoming
            .prepare(&ws, Mode::Remote, &choices, p["token"].as_str().unwrap())
            .is_err()
    );
    let incoming = base.incoming(&ws, &remote)?;
    let p = incoming.preview(&ws, Mode::Local, &choices)?;
    assert!(
        incoming
            .prepare(&ws, Mode::Remote, &choices, p["token"].as_str().unwrap())
            .is_err()
    );
    let incoming = base.incoming(&ws, &remote)?;
    let p = incoming.preview(&ws, Mode::Remote, &choices)?;
    ws.db.execute("UPDATE vault SET branch='different'", [])?;
    assert!(
        incoming
            .prepare(&ws, Mode::Remote, &choices, p["token"].as_str().unwrap())
            .is_err()
    );
    assert_eq!(store::document(&ws, "scratch")?.1, "检查期间手动保存");
    assert_eq!(read_base(&ws.db)?.head, base.checkpoint.head);
    Ok(())
}

#[test]
fn merge_combines_independent_changes_but_only_the_remote_parent_is_confirmed() -> Checked<()> {
    let root = tempdir()?;
    let mut ws = local(&root)?;
    let (base, mut remote) = Base::fork(&ws)?;
    tree(
        &mut ws,
        1,
        json!({"action":"rename","id":"scratch","title":"本机改页面名"}),
    )?;
    save(&mut ws, 2, "other", "本机改另一篇", json!([]))?;
    save(&mut remote, 3, "scratch", "# 云端改的是正文标题", json!([]))?;
    tree(
        &mut remote,
        4,
        json!({"action":"create","parent":null,"title":"仅在云端新增"}),
    )?;
    let incoming = base.incoming(&ws, &remote)?;
    assert!(incoming.default_mode() == Mode::Merge);
    let choices = Choices::new();
    let p = incoming.preview(&ws, Mode::Merge, &choices)?;
    assert!(
        p["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["title"] == "仅在云端新增" && item["removed"] == false),
        "{p}"
    );
    let candidate = reviewed(&ws, incoming, Mode::Merge, &choices)?;
    assert_eq!(store::document(&ws, "scratch")?.1, "");
    candidate.apply(&mut ws)?;
    let identity = ws.id.clone();
    let path = ws.root.clone();
    drop(ws);
    let ws = Workspace::open(&path, None)?;
    assert_eq!(ws.id, identity);
    assert_eq!(store::document(&ws, "scratch")?.1, "# 云端改的是正文标题");
    assert_eq!(store::document(&ws, "other")?.1, "本机改另一篇");
    let pages = ws.pages()?;
    assert_eq!(pages.len(), 3);
    assert!(
        pages
            .iter()
            .any(|p| p.id == "scratch" && p.title == "本机改页面名")
    );
    let parent = read_base(&ws.db)?;
    assert_eq!(parent.head, "b".repeat(40));
    assert_eq!(parent.content, archive::content(&remote.db)?);
    assert_ne!(parent.content, archive::content(&ws.db)?);
    Ok(())
}

#[test]
fn page_conflict_choices_only_replace_the_conflicting_field() -> Checked<()> {
    // A single edit to the name or body must survive an opposite-side choice
    // for the other field. When both conflict the two decisions are independent.
    for (rename_remote, edit_local) in [(false, true), (true, false), (true, true)] {
        let root = tempdir()?;
        let mut ws = local(&root)?;
        let (base, mut remote) = Base::fork(&ws)?;
        tree(
            &mut ws,
            1,
            json!({"action":"rename","id":"scratch","title":"本机名称"}),
        )?;
        if rename_remote {
            tree(
                &mut remote,
                2,
                json!({"action":"rename","id":"scratch","title":"云端名称"}),
            )?;
        }
        if edit_local {
            save(&mut ws, 3, "scratch", "# 本机正文", json!([]))?;
        }
        save(&mut remote, 4, "scratch", "# 云端正文", json!([]))?;
        let incoming = base.incoming(&ws, &remote)?;
        let mut choices = Choices::new();
        let initial = incoming.preview(&ws, Mode::Merge, &choices)?;
        assert!(initial["blocked"].is_string());
        let rows = initial["changes"].as_array().unwrap();
        let name = rows.iter().find(|v| v["id"] == "title:scratch").unwrap();
        let body = rows.iter().find(|v| v["id"] == "page:scratch").unwrap();
        assert_eq!(name["conflict"], rename_remote);
        assert_eq!(body["conflict"], edit_local);
        assert_eq!(body["body"], true);
        if rename_remote {
            choices.insert("title:scratch".into(), merge::Side::Local);
        }
        if edit_local {
            assert!(incoming.preview(&ws, Mode::Merge, &choices)?["blocked"].is_string());
            choices.insert("page:scratch".into(), merge::Side::Remote);
        }
        let p = incoming.preview(&ws, Mode::Merge, &choices)?;
        assert!(p["blocked"].is_null(), "{p}");
        let changes = p["changes"].as_array().unwrap();
        assert!(
            changes.iter().any(|c| c["id"] == "title:scratch"
                && c["result"].as_str().unwrap().starts_with("保留本机"))
        );
        assert!(
            changes.iter().any(|c| c["id"] == "page:scratch"
                && c["result"].as_str().unwrap().starts_with("采用云端"))
        );
        incoming
            .prepare(&ws, Mode::Merge, &choices, p["token"].as_str().unwrap())?
            .apply(&mut ws)?;
        assert!(
            ws.pages()?
                .iter()
                .any(|p| p.id == "scratch" && p.title == "本机名称")
        );
        assert_eq!(store::document(&ws, "scratch")?.1, "# 云端正文");
    }
    Ok(())
}

#[test]
fn whole_snapshot_choice_does_not_preserve_an_independent_rename() -> Checked<()> {
    let root = tempdir()?;
    let mut ws = local(&root)?;
    let (base, mut remote) = Base::fork(&ws)?;
    tree(
        &mut ws,
        1,
        json!({"action":"rename","id":"scratch","title":"本机名称"}),
    )?;
    save(&mut ws, 2, "scratch", "本机正文", json!([]))?;
    save(&mut remote, 3, "scratch", "云端正文", json!([]))?;
    let incoming = base.incoming(&ws, &remote)?;
    let choices = Choices::new();
    let p = incoming.preview(&ws, Mode::Remote, &choices)?;
    assert_eq!(p["changes"].as_array().unwrap().len(), 1);
    assert_eq!(p["changes"][0]["result"], "采用云端，舍弃本机变化");
    reviewed(&ws, incoming, Mode::Remote, &choices)?.apply(&mut ws)?;
    assert_eq!(archive::content(&ws.db)?, archive::content(&remote.db)?);
    Ok(())
}

fn point(ws: &mut Workspace, n: u128, name: &str, binding: Value) -> Checked<()> {
    let version: i64 = ws
        .db
        .query_row("SELECT point_version FROM library", [], |r| r.get(0))?;
    let request = json!({"library":ws.id,"action":"put","base":version,"name":name,
        "id":id(n),"requestId":id(n+1000),"description":"","binding":binding});
    let result = points::query(ws, "points.change", &request)?;
    assert_eq!(result["id"], id(n), "{result}");
    Ok(())
}

#[test]
fn equal_revision_different_body_requires_a_choice_and_never_rebinds_by_line_number() -> Checked<()>
{
    let root = tempdir()?;
    let mut ws = local(&root)?;
    let (base, mut remote) = Base::fork(&ws)?;
    save(&mut ws, 1, "scratch", "本机第一行", json!([]))?;
    save(&mut remote, 2, "scratch", "云端第一行", json!([]))?;
    let choices = Choices::new();
    let incoming = base.incoming(&ws, &remote)?;
    let body = incoming.diff(&ws, "page:scratch")?;
    assert_eq!(body["local"], "本机第一行");
    assert_eq!(body["remote"], "云端第一行");
    let p = incoming.preview(&ws, Mode::Merge, &choices)?;
    assert!(p["blocked"].is_string());
    assert_eq!(p["changes"][0]["conflict"], true);
    let remote_body = Choices::from([("page:scratch".to_owned(), merge::Side::Remote)]);
    let p = incoming.preview(&ws, Mode::Merge, &remote_body)?;
    assert!(p["blocked"].is_null());
    assert_ne!(p["changes"][0]["result"], "双方一致");
    point(
        &mut ws,
        10,
        "本机知识",
        json!({"note":"scratch","anchor":"a".repeat(32),"revision":2,
        "kind":"range","start":0,"end":1}),
    )?;
    let incoming = base.incoming(&ws, &remote)?;
    let p = incoming.preview(&ws, Mode::Merge, &remote_body)?;
    assert!(p["blocked"].is_string(), "{p}");
    // An explicit whole-cloud choice may discard a local-only point. Its
    // receipt and anchor must disappear together, not attach to remote text.
    let p = incoming.preview(&ws, Mode::Remote, &choices)?;
    assert!(
        p["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == format!("point:{}", id(10)) && v["removed"] == true)
    );
    reviewed(&ws, incoming, Mode::Remote, &choices)?.apply(&mut ws)?;
    assert_eq!(store::document(&ws, "scratch")?, (3, "云端第一行".into()));
    assert!(!ws.db.prepare("SELECT 1 FROM points UNION ALL SELECT 1 FROM point_operations UNION ALL SELECT 1 FROM anchors")?.exists([])?);
    workspace::inspect(&ws.db)?;
    Ok(())
}

#[test]
fn individually_valid_edits_cannot_create_broken_dependencies_or_invalid_trees() -> Checked<()> {
    for case in ["sibling", "point", "cycle", "link", "edit"] {
        let root = tempdir()?;
        let mut ws = local(&root)?;
        let (base, mut remote) = Base::fork(&ws)?;
        let mut choices = Choices::new();
        match case {
            "sibling" => {
                tree(
                    &mut ws,
                    1,
                    json!({"action":"rename","id":"scratch","title":"同名"}),
                )?;
                tree(
                    &mut remote,
                    2,
                    json!({"action":"rename","id":"other","title":"同名"}),
                )?;
            }
            "point" => {
                point(&mut ws, 11, "同名", Value::Null)?;
                point(&mut remote, 12, "同名", Value::Null)?;
            }
            "cycle" => {
                tree(
                    &mut ws,
                    1,
                    json!({"action":"move","id":"scratch","parent":"other","before":null}),
                )?;
                tree(
                    &mut remote,
                    2,
                    json!({"action":"move","id":"other","parent":"scratch","before":null}),
                )?;
                choices.insert("page:other".into(), merge::Side::Remote);
            }
            "link" => {
                save(&mut ws, 1, "scratch", "[依赖](other.md)", json!([]))?;
                purge(&mut remote, "other")?;
            }
            _ => {
                save(&mut ws, 1, "other", "保留这篇", json!([]))?;
                purge(&mut remote, "other")?;
            }
        }
        let before = archive::content(&ws.db)?;
        let incoming = base.incoming(&ws, &remote)?;
        let p = incoming.preview(&ws, Mode::Merge, &choices)?;
        assert!(p["blocked"].is_string(), "{case}: {p}");
        assert!(
            incoming
                .prepare(&ws, Mode::Merge, &choices, p["token"].as_str().unwrap())
                .is_err()
        );
        assert_eq!(archive::content(&ws.db)?, before);
        assert_eq!(read_base(&ws.db)?.head, base.checkpoint.head);
    }
    Ok(())
}

#[test]
fn merge_cannot_bind_new_knowledge_to_a_recycled_or_empty_page() -> Checked<()> {
    for (local_binding, clear) in [(true, false), (false, false), (true, true)] {
        let root = tempdir()?;
        let mut ws = local(&root)?;
        save(&mut ws, 1, "other", "依据", json!([]))?;
        let (base, mut remote) = Base::fork(&ws)?;
        let (binding, removal) = if local_binding {
            (&mut ws, &mut remote)
        } else {
            (&mut remote, &mut ws)
        };
        point(
            binding,
            10,
            "新知识",
            json!({"note":"other","anchor":null,"revision":2}),
        )?;
        if clear {
            save(removal, 2, "other", "  ", json!([]))?;
        } else {
            recycle(removal, "other")?;
        }
        let before = archive::content(&ws.db)?;
        let incoming = base.incoming(&ws, &remote)?;
        let choices = Choices::new();
        let preview = incoming.preview(&ws, Mode::Merge, &choices)?;
        assert!(
            preview["blocked"]
                .as_str()
                .is_some_and(|s| s.contains("新知识")),
            "{preview}"
        );
        for mode in [Mode::Local, Mode::Remote] {
            assert!(incoming.preview(&ws, mode, &choices)?["blocked"].is_null());
        }
        assert!(
            incoming
                .prepare(
                    &ws,
                    Mode::Merge,
                    &choices,
                    preview["token"].as_str().unwrap()
                )
                .is_err()
        );
        assert_eq!(archive::content(&ws.db)?, before);
        assert_eq!(read_base(&ws.db)?.head, base.checkpoint.head);
    }
    Ok(())
}

#[test]
fn merge_keeps_a_binding_already_recycled_on_one_side() -> Checked<()> {
    let root = tempdir()?;
    let mut ws = local(&root)?;
    save(&mut ws, 1, "other", "依据", json!([]))?;
    point(
        &mut ws,
        10,
        "已有知识",
        json!({"note":"other","anchor":null,"revision":2}),
    )?;
    let (base, mut remote) = Base::fork(&ws)?;
    recycle(&mut remote, "other")?;
    save(&mut ws, 2, "scratch", "独立修改", json!([]))?;
    let incoming = base.incoming(&ws, &remote)?;
    reviewed(&ws, incoming, Mode::Merge, &Choices::new())?.apply(&mut ws)?;
    let list = points::query(&mut ws, "points.list", &json!({}))?;
    assert_eq!(list["points"][0]["binding"]["state"], "deleted");
    assert_eq!(store::document(&ws, "scratch")?.1, "独立修改");
    Ok(())
}

#[test]
fn merged_points_do_not_add_the_same_visits_twice() -> Checked<()> {
    let root = tempdir()?;
    let mut ws = local(&root)?;
    point(&mut ws, 10, "旧知识", Value::Null)?;
    let before = archive::content(&ws.db)?;
    discovery::visit(
        &mut ws,
        "visit",
        &json!({"kind":"point","id":id(10),"source":id(80),"sequence":1,"elapsedMs":1200}),
    )?;
    assert_eq!(archive::content(&ws.db)?, before);
    let (base, mut remote) = Base::fork(&ws)?;
    save(&mut ws, 3, "other", "本机更新", json!([]))?;
    point(&mut remote, 11, "新知识", Value::Null)?;
    let preview = points::query(
        &mut remote,
        "points.preview",
        &json!({"id":id(10),"target":id(11)}),
    )?;
    let command = json!({"action":"merge","library":remote.id,"base":preview["version"],
        "id":id(10),"target":id(11),"requestId":id(30),"token":preview["token"]});
    let receipt = points::query(&mut remote, "points.change", &command)?;
    assert_eq!(receipt["id"], id(11), "{receipt}");
    let incoming = base.incoming(&ws, &remote)?;
    reviewed(&ws, incoming, Mode::Merge, &Choices::new())?.apply(&mut ws)?;
    assert_eq!(points::resolve(&ws.db, &id(10))?, Some(id(11)));
    let ms: i64 = ws.db.query_row(
        "SELECT sum(duration_ms) FROM visits WHERE kind='point' AND subject=?",
        [id(11)],
        |r| r.get(0),
    )?;
    assert_eq!(ms, 1200);
    Ok(())
}

#[test]
fn independent_appends_survive_and_name_choices_do_not_discard_other_pages() -> Checked<()> {
    for same_name in [false, true] {
        let root = tempdir()?;
        let mut ws = local(&root)?;
        let (base, mut other) = Base::fork(&ws)?;
        tree(
            &mut ws,
            1,
            json!({"action":"create","parent":null,"title":"甲"}),
        )?;
        let name = if same_name { "甲" } else { "乙" };
        tree(
            &mut other,
            2,
            json!({"action":"create","parent":null,"title":name}),
        )?;
        save(&mut other, 3, "other", "应当保留的修改", json!([]))?;
        let incoming = base.incoming(&ws, &other)?;
        let mut choices = Choices::new();
        if same_name {
            let before = incoming.preview(&ws, Mode::Merge, &choices)?;
            let conflict = before["changes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["conflict"] == true)
                .unwrap();
            choices.insert(conflict["id"].as_str().unwrap().into(), merge::Side::Local);
        }
        let p = incoming.preview(&ws, Mode::Merge, &choices)?;
        assert!(p["blocked"].is_null(), "{p}");
        let candidate =
            incoming.prepare(&ws, Mode::Merge, &choices, p["token"].as_str().unwrap())?;
        candidate.apply(&mut ws)?;
        assert_eq!(ws.pages()?.len(), if same_name { 3 } else { 4 });
        assert_eq!(store::document(&ws, "other")?.1, "应当保留的修改");
    }
    Ok(())
}
