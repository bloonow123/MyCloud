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
fn local_links_distinguish_folders_articles_and_non_articles() {
    let (dir, ws, _) = fixture();
    fs::create_dir(dir.path().join("参考 A")).unwrap();
    let c = ws.scan(None).unwrap();
    for (url, expected) in [
        ("../参考%20a/", "参考 A"),
        ("../参考%20A", "参考 A"),
        ("./", "数学"),
        ("../", ""),
    ] {
        let target = query::follow(&c, ARTICLE, url).unwrap();
        assert_eq!(
            serde_json::to_value(target).unwrap(),
            serde_json::json!({"folder":expected})
        );
    }
    let article = query::follow(&c, ARTICLE, "概念.md#mycloud:定义").unwrap();
    assert_eq!(serde_json::to_value(article).unwrap()["path"], TARGET);
    for (url, message) in [
        ("../不存在/", "目录"),
        ("不存在.md", "文章不存在"),
        ("../无关.txt", "不支持"),
        ("../.mycloud/", "目录"),
        ("概念.assets/", "目录"),
        ("../../越界/", "不是库内"),
        ("../数学/#章节", "目录链接"),
    ] {
        let error = query::follow(&c, ARTICLE, url).err().unwrap();
        assert!(error.contains(message), "{url}: {error}");
    }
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
fn standalone_math_after_list_protects_only_the_example_on_rename() {
    let (_dir, ws, _) = fixture();
    let source = include_str!("fixtures/list-math.md");
    fs::write(ws.root.join(ARTICLE), source).unwrap();
    let c = ws.scan(None).unwrap();
    let data = &c.notes[ARTICLE].data;
    assert!(data.issues.is_empty(), "{:?}", data.issues);
    assert_eq!(data.points[0].name, "本篇");
    assert_eq!(data.links.len(), 1);
    assert_eq!(data.links[0].origin.as_deref(), Some("本篇"));
    let outcome = organize::perform(
        &ws,
        Action::Move {
            path: TARGET.into(),
            to: "数学/改名.md".into(),
        },
    )
    .unwrap();
    assert!(outcome.warnings.is_empty());
    assert_eq!(
        fs::read_to_string(ws.root.join(ARTICLE)).unwrap(),
        source.replace("[正文](概念.md", "[正文](改名.md")
    );
}

#[test]
fn search_and_excerpts_share_editor_lines_without_converting_the_file() {
    let (_dir, ws, _) = fixture();
    for [a, b, c] in [["\n"; 3], ["\r\n"; 3], ["\r"; 3], ["\r", "\r\n", "\n"]] {
        let raw = format!("\u{feff}甲{a}# 乙{b}💡乙{c}");
        let file = ws.root.join(ARTICLE);
        fs::write(&file, &raw).unwrap();
        let catalog = ws.scan(None).unwrap();
        let hits =
            query::hits(&catalog, ARTICLE, &catalog.notes[ARTICLE].version, "乙", 0).unwrap();
        assert_eq!(
            serde_json::to_value(hits).unwrap(),
            serde_json::json!([
                {"line":2,"column":3,"before":"# ","after":""},
                {"line":3,"column":3,"before":"💡","after":""}
            ])
        );
        let section =
            serde_json::to_value(query::locate(&catalog, ARTICLE, Some("乙")).unwrap()).unwrap();
        assert_eq!(section["line"], 2);
        assert_eq!(section["excerpt"], "# 乙\n💡乙");
        assert_eq!(fs::read(file).unwrap(), raw.as_bytes());
    }
}

#[test]
fn chapter_diagnostics_follow_navigation_without_offering_article_repair() {
    let (_dir, ws, _) = fixture();
    let source = "# 本篇\n\n[本章](#本篇) [目录](概念.md#) [点](概念.md#mycloud:定义)\n\
                  [缩写](概念.md#getting-started) [旧章](概念.md#旧%20章节)";
    fs::write(ws.root.join(ARTICLE), source).unwrap();
    let target = format!("{DEFINITION}\n# Getting Started\n\n# 旧 章节\n");
    fs::write(ws.root.join(TARGET), &target).unwrap();
    let before = ws.scan(None).unwrap();
    assert!(query::locate(&before, TARGET, Some("getting-started")).is_ok());
    assert!(query::locate(&before, TARGET, Some("旧 章节")).is_ok());
    assert!(query::problems(&before, &ws.root).unwrap().is_empty());

    fs::write(ws.root.join(TARGET), target.replace("旧", "新")).unwrap();
    let c = ws.scan(Some(&[TARGET.to_lowercase()].into())).unwrap();
    assert!(query::locate(&c, TARGET, Some("旧 章节")).is_err());
    let issues = query::problems(&c, &ws.root).unwrap();
    assert_eq!(issues.len(), 1);
    let issue = serde_json::to_value(&issues[0]).unwrap();
    assert_eq!(issue["path"], ARTICLE);
    assert_eq!(issue["line"], 4);
    assert_eq!(issue["target"], TARGET);
    assert_eq!(issue["message"], "未找到章节「旧 章节」");
    assert_eq!(issue["repairable"], false);

    let repair = Action::Repair {
        generation: c.generation,
        from: TARGET.into(),
        to: ARTICLE.into(),
        point: None,
        replacement: None,
        image: false,
    };
    assert!(organize::perform(&ws, repair).is_err());
    assert_eq!(files::text(&ws.root.join(ARTICLE)).unwrap(), source);
}

#[test]
fn chapter_checks_require_an_indexed_article_not_an_image_or_missing_file() {
    let (_dir, ws, _) = fixture();
    fs::write(ws.root.join(TARGET), [0xff]).unwrap();
    fs::write(ws.root.join("图.svg"), "<svg/>").unwrap();
    fs::write(
        ws.root.join(ARTICLE),
        "[不可读](概念.md#章节) [缺文](缺文.md#章节) ![图](../图.svg#图层)",
    )
    .unwrap();
    let c = ws.scan(None).unwrap();
    let issues = query::problems(&c, &ws.root).unwrap();
    assert_eq!(issues.len(), 2);
    let issues = serde_json::to_value(issues).unwrap();
    assert_eq!(issues[0]["message"], "暂时无法核对目标，请刷新后重试");
    assert_eq!(issues[0]["repairable"], false);
    assert_eq!(issues[1]["message"], "文章不存在");
    assert_eq!(issues[1]["repairable"], true);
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
#[cfg(windows)]
#[test]
fn an_exclusively_locked_article_is_not_a_repairable_missing_target() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_dir, ws, _) = fixture();
    fs::write(ws.root.join("替代.md"), DEFINITION).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(ws.root.join(TARGET))
        .unwrap();
    let c = ws.scan(None).unwrap();
    let problems = serde_json::to_value(query::problems(&c, &ws.root).unwrap()).unwrap();
    assert_eq!(problems[0]["target"], TARGET);
    assert_eq!(problems[0]["repairable"], false);
    let request = |generation| Action::Repair {
        generation,
        from: TARGET.into(),
        point: Some("定义".into()),
        to: "替代.md".into(),
        replacement: Some("定义".into()),
        image: false,
    };
    assert!(
        organize::perform(&ws, request(c.generation))
            .unwrap_err()
            .contains("核对")
    );
    assert_eq!(fs::read_to_string(ws.root.join(ARTICLE)).unwrap(), TEXT);
    drop(lock);
    let restored = ws.scan(None).unwrap();
    assert!(query::problems(&restored, &ws.root).unwrap().is_empty());
    assert!(organize::perform(&ws, request(restored.generation)).is_err());
    fs::remove_file(ws.root.join(TARGET)).unwrap();
    let missing = ws.scan(None).unwrap();
    let problems = serde_json::to_value(query::problems(&missing, &ws.root).unwrap()).unwrap();
    assert_eq!(problems[0]["repairable"], true);
    assert_eq!(
        organize::perform(&ws, request(missing.generation))
            .unwrap()
            .updated,
        [ARTICLE]
    );
}

#[test]
fn image_diagnostics_distinguish_missing_files_from_unsupported_previews() {
    let (_dir, ws, _) = fixture();
    let svg = "数学/概念.assets/示意.svg";
    fs::write(ws.root.join(svg), "<svg/>").unwrap();
    fs::write(
        ws.root.join(ARTICLE),
        "![图](概念.assets/示意.svg)\n\n![另图](旧目录/缺图.png)",
    )
    .unwrap();
    let c = ws.scan(None).unwrap();
    assert!(files::image_bytes(&ws.root, svg).is_err());
    let issues = query::problems(&c, &ws.root).unwrap();
    assert_eq!(issues.len(), 1);
    let issue = serde_json::to_value(&issues[0]).unwrap();
    assert_eq!(issue["target"], "数学/旧目录/缺图.png");
    assert_eq!(issue["repairable"], true);
}

#[test]
fn move_rebases_a_just_saved_draft_before_the_watcher_runs() {
    let (_dir, ws, _) = fixture();
    let root = &ws.root;
    let draft = root.join("草稿.md");
    fs::write(&draft, "").unwrap();
    fs::write(root.join("概念.md"), "原目标").unwrap();
    let c = ws.scan(None).unwrap();
    let image = files::insert_image(root, "草稿.md", b"\xff\xd8\xffabc").unwrap();
    let input = format!("[引用](概念.md) ![图]({image})");
    let version = &c.notes["草稿.md"].version;
    assert!(matches!(
        files::save(&draft, version, &input).unwrap(),
        files::Save::Saved { .. }
    ));
    let moved = "数学/新名.md";
    let out = organize::perform(
        &ws,
        Action::Move {
            path: "草稿.md".into(),
            to: moved.into(),
        },
    )
    .unwrap();
    assert!(out.warnings.is_empty());
    let c = ws.scan(None).unwrap();
    let links = &c.notes[moved].data.links;
    assert_eq!(links[0].target, "概念.md"); // Not the other 数学/概念.md.
    assert_eq!(links[1].target, image.replace("草稿.", "数学/新名."));
    assert_eq!(
        files::image_bytes(root, &links[1].target).unwrap(),
        b"\xff\xd8\xffabc"
    );
    assert!(query::problems(&c, root).unwrap().is_empty());
}

#[test]
fn cross_article_paste_keeps_resolved_references_and_the_existing_image_distinct() {
    let (_dir, ws, _) = fixture();
    let root = &ws.root;
    fs::write(root.join("数学/图.png"), b"\x89PNG\r\n\x1a\nred").unwrap();
    fs::write(root.join("图.png"), b"\x89PNG\r\n\x1a\nblue").unwrap();
    let original = "![旧图][id]\n\n[id]: 图.png\n\n";
    fs::write(root.join("乙.md"), original).unwrap();
    // The editor expands out-of-selection definitions and disambiguates
    // selected definitions before sending the fragment to paste_markdown.
    let fragment = "[文](概念.md) ![图](图.png) ![同图][id-2]\n\n[id-2]: 图.png \"图注\"";
    let paste = organize::paste(&ws, ARTICLE, "乙.md", fragment).unwrap();
    assert!(paste.ends_with("\"图注\""));
    fs::write(root.join("乙.md"), format!("{original}{paste}")).unwrap();
    let c = ws.scan(None).unwrap();
    let links = &c.notes["乙.md"].data.links;
    assert_eq!(links[0].target, "图.png");
    assert_eq!(links[1].target, TARGET);
    assert!(links[2].target.starts_with("乙.assets/"));
    assert_eq!(links[2].target, links[3].target);
    assert_eq!(
        files::image_bytes(root, &links[2].target).unwrap(),
        b"\x89PNG\r\n\x1a\nred"
    );
    assert_eq!(
        files::image_bytes(root, "图.png").unwrap(),
        b"\x89PNG\r\n\x1a\nblue"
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
