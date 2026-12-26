//! Rewrite only confirmed URL tokens. Labels, titles, surrounding whitespace
//! and angle brackets remain untouched, even for reference-style destinations.
use super::{ANCHOR, Link, Rewrite, parse, relative, resolve};
use pulldown_cmark::{Event, Parser, Tag};
use std::{collections::BTreeMap, ops::Range};

pub(super) fn inline(source: &str, after_label: Range<usize>, url: &str) -> Option<Range<usize>> {
    // The last label event skips code, escapes and nested images that may
    // themselves contain "](". A title may contain it too; never use rfind.
    let rest = source
        .get(after_label.clone())?
        .trim_ascii_start()
        .strip_prefix("](")?;
    destination(source, after_label.end - rest.len()..after_label.end, url)
}

pub(super) fn definition(source: &str, span: Range<usize>, url: &str) -> Option<Range<usize>> {
    let text = source.get(span.clone())?;
    let mut escape = false;
    for (i, c) in text.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        if c == '\\' {
            escape = true;
            continue;
        }
        if c == ']' && text[i..].starts_with("]:") {
            return destination(source, span.start + i + 2..span.end, url);
        }
    }
    None
}

fn destination(source: &str, span: Range<usize>, url: &str) -> Option<Range<usize>> {
    let rest = source.get(span.clone())?.trim_ascii_start();
    let angled = rest.starts_with('<');
    let body = rest.strip_prefix('<').unwrap_or(rest);
    let start = span.end - body.len();
    let mut depth = 0;
    let mut end = body.len();
    let mut chars = body.char_indices().peekable();
    while let Some((at, ch)) = chars.next() {
        if ch == '\\' && chars.peek().is_some_and(|(_, c)| c.is_ascii_punctuation()) {
            chars.next();
            continue;
        }
        if angled {
            if ch == '>' {
                end = at;
                break;
            }
        } else if ch.is_ascii_whitespace() || (ch == ')' && depth == 0) {
            end = at;
            break;
        } else if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
        }
    }
    let raw = &body[..end];
    if raw.is_empty() || !matches_url(raw, url) {
        return None;
    }
    Some(start..start + end)
}

fn matches_url(raw: &str, url: &str) -> bool {
    if raw == url {
        return true;
    }
    // Use the Markdown parser's own entity and escape rules rather than
    // equating the lengths of the source and the interpreted destination.
    let probe = format!("[x](<{raw}>)");
    Parser::new(&probe)
        .any(|event| matches!(event,Event::Start(Tag::Link{dest_url,..}) if dest_url.as_ref()==url))
}

fn separator(raw: &str, url: &str, delimiter: char) -> Option<usize> {
    let Some(offset) = url.find(delimiter) else {
        return Some(raw.len());
    };
    if raw == url {
        return Some(offset);
    }
    // A literal '#' may be part of an HTML entity. Do not silently mistake
    // it for the fragment separator.
    raw.match_indices(delimiter)
        .map(|(i, _)| i)
        .find(|&i| matches_url(&raw[..i], &url[..offset]))
}

fn replacement(
    new_path: &str,
    link: &Link,
    raw: &str,
    target: &str,
    point: Option<&str>,
    keep_path: bool,
) -> Option<String> {
    let hash = separator(raw, &link.url, '#')?;
    let path_end = if link.url.split('#').next()?.contains('?') {
        separator(raw, &link.url, '?')?
    } else {
        hash
    };
    let mut next = if keep_path {
        raw.get(..path_end)?.to_owned()
    } else {
        relative(new_path, target, None)
    };
    next.push_str(raw.get(path_end..hash)?);
    if point == link.point.as_deref() {
        next.push_str(&raw[hash..]);
    } else if let Some(name) = point {
        next.push_str(&relative(
            new_path,
            new_path,
            Some(&format!("{ANCHOR}{name}")),
        ));
    }
    if next.is_empty() {
        next = relative(new_path, target, None);
    }
    Some(next)
}

fn rewrite(
    path: &str,
    new_path: &str,
    text: &str,
    choose: impl Fn(&Link) -> Option<(String, Option<String>)>,
) -> Rewrite {
    let analysis = parse(path, text);
    let mut edits = BTreeMap::new();
    let mut skipped = std::collections::HashSet::new();
    let mut warnings = Vec::new();
    for link in &analysis.links {
        let Some((target, point)) = choose(link) else {
            if let Some(range) = &link.destination {
                skipped.insert(range.start);
            }
            continue;
        };
        let keep_path = resolve(new_path, &link.url).is_some_and(|(p, _)| p == target);
        if keep_path && point == link.point {
            continue;
        }
        let edit = link.destination.as_ref().and_then(|range| {
            let next = replacement(
                new_path,
                link,
                &text[range.clone()],
                &target,
                point.as_deref(),
                keep_path,
            )?;
            Some((range.clone(), next))
        });
        let Some((range, next)) = edit else {
            warnings.push(format!(
                "第 {} 行的引用目标无法准确定位，未改写：{}",
                link.line, link.url
            ));
            continue;
        };
        // Multiple references may resolve to the same definition, or to
        // identical text at different locations. Deduplicate by range only.
        edits.insert(range.start, (range.end, next));
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, (end, next)) in edits {
        if skipped.contains(&start) {
            warnings.push("引用定义同时用于其他链接，未改写共享目标".into());
            continue;
        }
        if start < cursor {
            warnings.push("链接目标范围发生重叠，本篇未改写".into());
            return Rewrite {
                text: text.to_owned(),
                warnings,
            };
        }
        out.push_str(&text[cursor..start]);
        out.push_str(&next);
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    Rewrite {
        text: out,
        warnings,
    }
}

/// The caller knows which articles and assets actually moved. Map every
/// resolved target, including the implicit article of a fragment-only link.
pub fn relocate(
    path: &str,
    new_path: &str,
    text: &str,
    rename: impl Fn(&str) -> String,
) -> Rewrite {
    rewrite(path, new_path, text, |link| {
        Some((rename(&link.target), link.point.clone()))
    })
}

/// Repair one exact path/point pair. Repairing a plain article doesn't
/// retarget other points in that article, and preserves ordinary fragments.
pub fn repair(
    path: &str,
    text: &str,
    from: &str,
    from_point: Option<&str>,
    to: &str,
    to_point: Option<&str>,
    image: bool,
) -> Rewrite {
    rewrite(path, path, text, |link| {
        (link.image == image && link.target == from && link.point.as_deref() == from_point)
            .then(|| (to.to_owned(), to_point.map(str::to_owned)))
    })
}
