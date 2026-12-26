use mycloud::{
    files,
    library::{Refresh, Workspace},
    organize::{self, Action},
    query,
};
use std::{
    fs,
    sync::{Arc, mpsc},
    time::Duration,
};
const ARTICLE: &str = "数学/推导.md";
const TARGET: &str = "数学/概念.md";
const TEXT: &str = "\u{feff}<a name=\"mycloud:推导\"></a>\r\n\r\n💡 [引用](概念.md#mycloud:定义)  \r\n\r\n<!-- /mycloud -->\r\n\r\n~~~md\n[不改](概念.md#mycloud:定义)\n~~~\n";
const DEFINITION: &str = "<a name=\"mycloud:定义\"></a>\n\n公式 $x$。\n\n<!-- /mycloud -->\n";
fn fixture() -> (tempfile::TempDir, Arc<Workspace>, mpsc::Receiver<Refresh>) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("数学")).unwrap();
    fs::write(root.join(TARGET), DEFINITION).unwrap();
    fs::write(root.join(ARTICLE), TEXT).unwrap();
    fs::write(root.join("无关.txt"), "未涉及").unwrap();
    fs::create_dir(root.join("数学/概念.assets")).unwrap();
    fs::write(root.join("数学/概念.assets/例.md"), "不应索引").unwrap();
    let (ws, rx) = Workspace::new(root).unwrap();
    (dir, ws, rx)
}
#[test]
fn saved_queries_are_literal_but_graph_only_uses_semantic_links() {
    let (dir, ws, _) = fixture();
    assert_eq!(ws.listing().entries.len(), 3);
    assert_eq!(ws.listing().generation, 0);
    assert!(query::search(&ws.snapshot(), "字", "", 0).is_err());
    let c = ws.scan(None).unwrap();
    let hits = query::search(&c, "概念.md#mycloud:定义", "数学", 0).unwrap();
    assert_eq!(hits.total, 2);
    assert_eq!(hits.files, 1);
    let g = &hits.groups[0];
    let h = query::hits(&c, &g.path, &g.version, "引用", 0).unwrap();
    let json = serde_json::to_value(h).unwrap();
    assert_eq!(json[0]["column"], 5);
    assert_eq!(json[0]["line"], 3);
    assert_eq!(query::search(&c, "义", "", 0).unwrap().total, 3);
    assert_eq!(query::backlinks(&c, TARGET).unwrap().len(), 1);
    assert_eq!(query::points(&c).unwrap().len(), 2);
    let points = serde_json::to_value(query::points(&c).unwrap()).unwrap();
    assert!(
        points
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["references"][0]["name"] == "定义")
    );
    assert!(query::problems(&c, &ws.root).unwrap().is_empty());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    assert_eq!(fs::read_to_string(dir.path().join(ARTICLE)).unwrap(), TEXT);
}
#[test]
fn incremental_and_full_reads_agree_after_source_and_target_changes() {
    let (_dir, ws, _) = fixture();
    let old = ws.scan(None).unwrap();
    fs::write(ws.root.join(TARGET), DEFINITION.replace("定义", "更名")).unwrap();
    let c = ws.scan(Some(&[TARGET.to_lowercase()].into())).unwrap();
    assert!(Arc::ptr_eq(&old.notes[ARTICLE], &c.notes[ARTICLE]));
    assert_eq!(query::problems(&c, &ws.root).unwrap().len(), 1);
    assert!(query::hits(&c, TARGET, &old.notes[TARGET].version, "公式", 0).is_err());
    let full = Workspace::new(&ws.root).unwrap().0.scan(None).unwrap();
    assert_eq!(c.entries, full.entries);
    assert_eq!(
        serde_json::to_value(query::points(&c).unwrap()).unwrap(),
        serde_json::to_value(query::points(&full).unwrap()).unwrap()
    );
    let fix = organize::perform(
        &ws,
        Action::Repair {
            generation: c.generation,
            from: TARGET.into(),
            point: Some("定义".into()),
            to: TARGET.into(),
            replacement: Some("更名".into()),
            image: false,
        },
    )
    .unwrap();
    assert_eq!(fix.updated, [ARTICLE]);
    assert_eq!(
        files::text(&ws.root.join(ARTICLE)).unwrap(),
        TEXT.replacen("定义", "更名", 1)
    );
    assert!(
        query::problems(&ws.scan(None).unwrap(), &ws.root)
            .unwrap()
            .is_empty()
    );
}
#[test]
fn directory_move_article_copy_and_image_paste_preserve_targets() {
    let (_dir, ws, _) = fixture();
    let root = &ws.root;
    let filename = files::insert_image(root, TARGET, b"\xff\xd8\xffabc").unwrap();
    fs::write(
        root.join(TARGET),
        format!(
            "{DEFINITION}\n![例]({})\n\n[推导](推导.md)\n",
            filename.strip_prefix("数学/").unwrap()
        ),
    )
    .unwrap();
    let move_to = |src: &str, dst: &str| {
        organize::perform(
            &ws,
            Action::Move {
                path: src.into(),
                to: dst.into(),
            },
        )
        .unwrap()
    };
    assert!(move_to(TARGET, "关键.md").warnings.is_empty());
    let raw = files::text(&root.join("关键.md")).unwrap();
    assert!(raw.contains("关键.assets/"));
    assert!(raw.contains("(数学/推导.md)"));
    assert_eq!(
        files::text(&root.join(ARTICLE)).unwrap(),
        TEXT.replacen("概念.md", "../关键.md", 1)
    );
    let pasted = organize::paste(&ws, "关键.md", ARTICLE, &raw).unwrap();
    assert!(pasted.contains("推导.assets/"));
    assert!(root.join("数学/推导.assets").is_dir());
    assert!(move_to("数学", "方法").warnings.is_empty());
    assert!(
        files::text(&root.join("关键.md"))
            .unwrap()
            .contains("(方法/推导.md)")
    );
    organize::perform(
        &ws,
        Action::Copy {
            path: "关键.md".into(),
            to: "方法/副本.md".into(),
        },
    )
    .unwrap();
    assert!(root.join("方法/副本.assets").is_dir());
    assert!(
        files::text(&root.join("方法/副本.md"))
            .unwrap()
            .contains("副本.assets/")
    );
    assert_eq!(files::text(&root.join("无关.txt")).unwrap(), "未涉及");
    assert!(
        organize::perform(
            &ws,
            Action::Move {
                path: "关键.md".into(),
                to: "方法/副本.md".into()
            }
        )
        .is_err()
    );
}
#[test]
fn notification_reloads_same_size_edit_rename_and_removal() {
    let (_dir, ws, rx) = fixture();
    let (tx, events) = mpsc::channel();
    ws.watch(rx, move |notice| {
        let _ = tx.send(notice);
    });
    let wait = |predicate: &dyn Fn() -> bool| {
        let until = std::time::Instant::now() + Duration::from_secs(8);
        while !predicate() {
            let n = events
                .recv_timeout(until.saturating_duration_since(std::time::Instant::now()))
                .unwrap();
            assert_eq!(n.error, None);
        }
    };
    wait(&|| ws.snapshot().note(TARGET).is_some());
    fs::write(ws.root.join(TARGET), DEFINITION.replace("定义", "定理")).unwrap();
    wait(&|| ws.snapshot().note(TARGET).unwrap().text.contains("定理"));
    fs::rename(ws.root.join(TARGET), ws.root.join("改名.md")).unwrap();
    wait(&|| ws.snapshot().note("改名.md").is_some());
    fs::remove_file(ws.root.join("改名.md")).unwrap();
    wait(&|| ws.snapshot().note("改名.md").is_none());
}

#[test]
fn stale_recycle_confirmation_rejects_changed_type_before_shell_call() {
    let (_tmp, ws, _rx) = fixture();
    let c = ws.scan(None).unwrap();
    let path = ws.root.join(TARGET);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let current = ws.scan(None).unwrap();
    assert_ne!(current.generation, c.generation);
    let err = organize::perform(
        &ws,
        Action::Recycle {
            path: TARGET.into(),
            assets: false,
            dir: false,
            generation: c.generation,
        },
    )
    .unwrap_err();
    assert!(err.contains("重新确认"));
    assert!(path.is_dir());
}
