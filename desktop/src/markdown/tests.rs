use super::*;

const START: &str = r#"<a name="mycloud:舍入"></a>"#;
const INNER: &str = r#"<a name="mycloud:误差"></a>"#;
const END: &str = "<!-- /mycloud -->";
const LINK: &str = "[看这里](甲.md#mycloud:定义)";

fn note(text: &str) -> Analysis {
    parse("d/记录.md", text)
}

fn origins(analysis: &Analysis) -> Vec<Option<&str>> {
    analysis.links.iter().map(|l| l.origin.as_deref()).collect()
}

#[test]
fn nested_points_use_the_innermost_origin_and_keep_repeated_evidence() {
    let text = [START, LINK, INNER, LINK, END, LINK, END, LINK].join("\n");
    let a = note(&text);
    assert!(a.issues.is_empty());
    assert_eq!(a.points.len(), 2);
    assert_eq!((a.points[0].line, a.points[0].end_line), (1, 7));
    assert_eq!((a.points[1].line, a.points[1].end_line), (3, 5));
    assert_eq!(
        origins(&a),
        [Some("舍入"), Some("误差"), Some("舍入"), None]
    );
    for (i, link) in a.links.iter().enumerate() {
        assert_eq!(link.line, 2 + 2 * i);
        assert_eq!(link.alias, "看这里");
        assert_eq!(link.point.as_deref(), Some("定义"));
        assert_eq!(link.target, "d/甲.md");
        assert!(!link.image);
    }
    let json = serde_json::to_value(&a).unwrap();
    assert_eq!(json["points"][0]["endLine"], 7);
    assert!(json["links"][0].get("destination").is_none());
}

#[test]
fn ambiguous_or_unclosed_markers_do_not_claim_links() {
    let repeated = [START, LINK, END, START, LINK, END].join("\n");
    let a = note(&repeated);
    assert!(a.points.is_empty());
    assert_eq!(origins(&a), [None, None]);
    assert_eq!(a.issues.iter().map(|i| i.line).collect::<Vec<_>>(), [1, 4]);
    let b = note(&[END, START, LINK, INNER, LINK, END].join("\n"));
    assert_eq!(b.points.len(), 1);
    assert_eq!(b.points[0].name, "误差");
    assert_eq!(origins(&b), [None, Some("误差")]);
    assert_eq!(b.issues.iter().map(|i| i.line).collect::<Vec<_>>(), [1, 2]);
    let invalid = r#"<a name="mycloud: "></a>"#;
    let c = note(&[START, invalid, LINK, END, LINK, END].join("\n"));
    assert_eq!(origins(&c), [None, Some("舍入")]);
    assert_eq!(c.issues[0].line, 2);
}

#[test]
fn markers_are_standalone_and_ordinary_anchors_do_not_create_points() {
    let text = format!(
        "前言{START}\n\n<a name=\"abc\"></a>\n\n{INNER}附注\n\n  {START}   \n{LINK}\n  {END} "
    );
    let a = note(&text);
    assert_eq!(a.points.len(), 1);
    assert_eq!(a.points[0].name, "舍入");
    assert_eq!(origins(&a), [Some("舍入")]);
}

#[test]
fn examples_inside_code_comments_and_math_never_leak() {
    for sample in [
        format!("~~~md\n{START}\n{LINK}\n{END}\n$$\n~~~"),
        format!("    {START}\n    {LINK}\n    {END}\n    $$"),
        format!("<!--\n{START}\n{LINK}\n{END}\n-->"),
        format!("<!--\n$$\n{LINK}\n-->"),
        format!("$x+{LINK}$"),
        format!("$$\n{START}\n\n{LINK}\n\n{END}\n$$"),
        format!("$$\n{LINK}\n$$"),
        format!("\u{60}{LINK}\u{60}"),
    ] {
        let text = format!("{sample}\n\n{START}\n{LINK}\n{END}");
        let a = note(&text);
        assert_eq!(a.links.len(), 1, "{text:?}");
        assert_eq!(a.points.len(), 1, "{text:?}");
        assert!(a.issues.is_empty(), "{text:?}: {:?}", a.issues);
        assert_eq!(origins(&a), [Some("舍入")]);
        let out = relocate("d/记录.md", "d/记录.md", &text, |_| "d/乙.md".into());
        assert_eq!(
            out.text,
            format!("{sample}\n\n{START}\n[看这里](乙.md#mycloud:定义)\n{END}")
        );
        assert!(out.warnings.is_empty());
    }
}

#[test]
fn unclosed_formula_and_hidden_definitions_are_protected() {
    for text in [
        format!("$$\n\n{START}\n\n{LINK}\n\n{END}"),
        format!("$$\n{LINK}"),
        "$$\n\n[id]: 甲.md\n\n$$\n\n[外部][id]".to_owned(),
        format!("~~~md\n{START}\n\n{LINK}"),
    ] {
        let analysis = note(&text);
        assert!(
            analysis.links.is_empty() && analysis.points.is_empty(),
            "{text}"
        );
        assert_eq!(
            relocate("old.md", "new.md", &text, |_| "新.md".into()).text,
            text
        );
    }
}

#[test]
fn headings_tables_and_escaped_literals() {
    let text = format!(
        "## 概念 **定义** 与 $x$\n\n小标题\n----\n\n| 甲 | 乙 |\n|---|---|\n| {LINK} | \u{60}{LINK}\u{60} |\n\n\\{LINK}"
    );
    let a = note(&text);
    assert_eq!(a.links.len(), 1);
    assert_eq!(a.links[0].line, 8);
    assert_eq!(a.headings.len(), 2);
    assert_eq!(a.headings[0].title, "概念 定义 与 x");
    assert_eq!(a.headings[0].level, 2);
    assert_eq!(a.headings[1].title, "小标题");
    assert_eq!(a.headings[1].line, 3);
}

#[test]
fn offsets_address_normalized_utf16_but_edits_keep_exact_source_bytes() {
    let text = format!("甲💡  \r\n\r\n{START}\n\n☀ e\u{301}{LINK}{LINK}\r\n{END}\r\n");
    let a = note(&text);
    assert_eq!(a.links.len(), 2);
    let normalized: Vec<_> = text.replace("\r\n", "\n").encode_utf16().collect();
    for link in &a.links {
        assert_eq!(link.line, 5);
        assert_eq!(
            String::from_utf16(&normalized[link.from..link.to]).unwrap(),
            LINK
        );
    }
    let out = repair(
        "d/记录.md",
        &text,
        "d/甲.md",
        Some("定义"),
        "乙.md",
        Some("术语"),
        false,
    );
    assert_eq!(
        out.text,
        text.replace("甲.md#mycloud:定义", "../乙.md#mycloud:术语")
    );
    assert!(out.warnings.is_empty());
}

#[test]
fn urls_round_trip_and_cannot_escape_the_library() {
    let here = "数学/计算 数学/甲.md";
    let target = "数学/C++/文(档) #1%.md";
    let fragment = "mycloud:A&B / 100% 💡";
    let href = relative(here, target, Some(fragment));
    assert_eq!(
        href,
        "../C++/文%28档%29%20%231%25.md#mycloud:A%26B%20/%20100%25%20💡"
    );
    assert_eq!(
        resolve(here, &href),
        Some((target.into(), Some(fragment.into())))
    );
    assert_eq!(
        resolve(here, "./../C%2B%2B/文.md?a=1#章"),
        Some(("数学/C++/文.md".into(), Some("章".into())))
    );
    assert_eq!(relative(here, here, Some("mycloud:内层")), "#mycloud:内层");
    assert_eq!(
        resolve(here, "#mycloud:内层"),
        Some((here.into(), Some("mycloud:内层".into())))
    );
    for url in [
        "",
        "https://x/y.md",
        "file:///d://n.md",
        "mailto:x@y",
        "C:/x",
        "//share/x",
        r"\\share\file",
        "%2Fetc",
        "../../../outside.md",
        "../../%2e%2e/x.md",
        "%ff%ff.md",
        "%00x.md",
    ] {
        assert!(resolve(here, url).is_none(), "{url}");
    }
}

#[test]
fn rewrite_only_the_url_not_alias_title_or_lookalikes() {
    let source = r#"[甲.md](甲.md "甲.md](甲.md)") [甲.md](甲.md#章) [不改](甲.md.bak) 甲.md"#;
    let out = relocate("a.md", "a.md", source, |p| {
        if p == "甲.md" {
            "乙.md".into()
        } else {
            p.into()
        }
    });
    assert!(out.warnings.is_empty());
    assert_eq!(
        out.text,
        r#"[甲.md](乙.md "甲.md](甲.md)") [甲.md](乙.md#章) [不改](甲.md.bak) 甲.md"#
    );
}

#[test]
fn precise_destination_with_nested_images_escapes_entities_and_spaces() {
    let input = r#"[![图](甲.assets/图.png) 原文](<甲 文章.md#mycloud:词> "图") [1](文&amp;章.md) [2](文\(实例\).md#mycloud:术语) [3](x.md?x=1&amp;n=2#%E7%AB%A0)"#;
    let a = note(input);
    assert_eq!(a.links[0].alias, "图 原文");
    assert!(a.links[1].image);
    assert_eq!(a.links[2].target, "d/文&章.md");
    assert_eq!(a.links[3].target, "d/文(实例).md");
    let out = relocate("d/记录.md", "notes/记录.md", input, |target| {
        target.to_owned()
    });
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let b = parse("notes/记录.md", &out.text);
    assert_eq!(a.links.len(), 5);
    assert_eq!(a.links.len(), b.links.len());
    for (before, after) in a.links.iter().zip(b.links.iter()) {
        assert_eq!(before.target, after.target);
        assert_eq!(before.alias, after.alias);
        assert_eq!(before.fragment, after.fragment);
    }
    assert!(
        out.text
            .contains("图](../d/甲.assets/图.png) 原文](<../d/甲%20文章.md#mycloud:词> \"图\")")
    );
    assert!(out.text.ends_with("](../d/x.md?x=1&amp;n=2#%E7%AB%A0)"));
}

#[test]
fn a_shared_definition_changes_once_and_collapsed_span_includes_brackets() {
    let text = "[别名][id] 与 [ID][]、[id]。\r\n\r\n[id]: <含 空格.md#mycloud:定义> \"标题\"";
    let a = note(text);
    assert_eq!(a.links.len(), 3);
    assert_eq!(a.links[1].to - a.links[1].from, 6);
    let out = repair(
        "d/记录.md",
        text,
        "d/含 空格.md",
        Some("定义"),
        "d/甲.md",
        Some("新定义"),
        false,
    );
    assert!(out.warnings.is_empty());
    assert_eq!(
        out.text,
        text.replace("含 空格.md#mycloud:定义", "甲.md#mycloud:新定义")
    );
}

#[test]
fn explicit_move_rebases_both_directions_including_owned_assets() {
    let input = "[自引](#mycloud:甲) [文](../文.md) ![图](旧.assets/图.png)";
    let renamed = |target: &str| match target {
        "d/旧.md" => "d/x/新.md".into(),
        "d/旧.assets/图.png" => "d/x/新.assets/图.png".into(),
        _ => target.to_owned(),
    };
    let out = relocate("d/旧.md", "d/x/新.md", input, renamed);
    assert_eq!(
        out.text,
        "[自引](#mycloud:甲) [文](../../文.md) ![图](新.assets/图.png)"
    );
    let referring = "[查看](d/旧.md#mycloud:甲) [另见](d/旧.md#foo)";
    assert_eq!(
        relocate("文.md", "文.md", referring, renamed).text,
        referring.replace("d/旧.md", "d/x/新.md")
    );
    let pasted = relocate("d/旧.md", "d/x/新.md", input, |target| target.to_owned());
    assert_eq!(
        pasted.text,
        "[自引](../旧.md#mycloud:甲) [文](../../文.md) ![图](../旧.assets/图.png)"
    );
}

#[test]
fn point_repair_is_not_a_broad_file_rename() {
    let input = "[页](甲.md) [节](甲.md#段落) [点](甲.md#mycloud:定义) [他](甲.md#mycloud:其他)";
    let out = repair(
        "记录.md",
        input,
        "甲.md",
        Some("定义"),
        "甲.md",
        Some("新 名"),
        false,
    );
    assert_eq!(out.text, input.replace("定义", "新%20名"));
    let out = repair("记录.md", input, "甲.md", None, "乙.md", None, false);
    assert_eq!(
        out.text,
        "[页](乙.md) [节](乙.md#段落) [点](甲.md#mycloud:定义) [他](甲.md#mycloud:其他)"
    );
}

#[test]
fn no_needless_churn_when_relative_relationships_do_not_change() {
    let markdown = "[文](./x.md#段) ![图](<./a.assets/a b.png>) [锚](#mycloud:自引)";
    let result = relocate("A/x.md", "B/x.md", markdown, |s| s.replacen("A/", "B/", 1));
    assert_eq!(result.text, markdown);
    assert!(result.warnings.is_empty());
}

#[test]
fn image_repair_never_rewrites_other_links() {
    let input = "[查看](丢失.png) ![图片](丢失.png)\n\n[查看][x] ![图][x]\n\n[x]: 丢失.png\n";
    let change = repair("说明.md", input, "丢失.png", None, "图.png", None, true);
    assert_eq!(
        change.text,
        input.replace("![图片](丢失.png)", "![图片](图.png)")
    );
    assert_eq!(change.warnings.len(), 1);
}
