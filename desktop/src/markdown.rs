//! The on-disk Markdown projection. All spans belong to this version of the
//! source: destinations stay in UTF-8 bytes for surgical edits, while UI
//! occurrences are expressed in UTF-16 units with one LF per line break.
mod paths;
mod rewrite;

pub(crate) use paths::resolve_navigation;
pub use paths::{relative, resolve};
pub use rewrite::{relocate, repair};

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use serde::Serialize;
use std::{borrow::Cow, collections::HashMap, ops::Range};

const OPTIONS: Options = Options::ENABLE_MATH
    .union(Options::ENABLE_TABLES)
    .union(Options::ENABLE_STRIKETHROUGH);
const END_MARKER: &str = "<!-- /mycloud -->";
const ANCHOR: &str = "mycloud:";

#[derive(Clone, Debug, Default, Serialize)]
pub struct Analysis {
    pub points: Vec<Point>,
    pub links: Vec<Link>,
    pub issues: Vec<Issue>,
    pub headings: Vec<Heading>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    pub name: String,
    pub line: usize,
    pub end_line: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Issue {
    pub line: usize,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Heading {
    pub line: usize,
    pub level: u8,
    pub title: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Link {
    pub target: String,
    pub point: Option<String>,
    pub origin: Option<String>,
    pub image: bool,
    pub alias: String,
    pub fragment: Option<String>,
    pub line: usize,
    pub from: usize,
    pub to: usize,
    #[serde(skip)]
    url: String,
    #[serde(skip)]
    destination: Option<Range<usize>>,
}

pub struct Rewrite {
    pub text: String,
    pub warnings: Vec<String>,
}

struct Lines<'a> {
    source: &'a str,
    // Raw byte offset and CodeMirror offset at each line start.
    starts: Vec<(usize, usize)>,
}

impl<'a> Lines<'a> {
    fn new(source: &'a str) -> Self {
        let mut starts = vec![(0, 0)];
        let (mut byte, mut units) = (0, 0);
        for row in source.split_inclusive('\n') {
            byte += row.len();
            units += row.encode_utf16().count() - usize::from(row.ends_with("\r\n"));
            if row.ends_with('\n') {
                starts.push((byte, units));
            }
        }
        Self { source, starts }
    }

    fn number(&self, byte: usize) -> usize {
        self.starts.partition_point(|&(from, _)| from <= byte)
    }

    fn row(&self, line: usize) -> &'a str {
        let start = self.starts[line - 1].0;
        let end = self.starts.get(line).map_or(self.source.len(), |r| r.0);
        self.source[start..end].trim_end()
    }

    fn offset(&self, byte: usize) -> usize {
        let (start, units) = self.starts[self.number(byte) - 1];
        units + self.source[start..byte].encode_utf16().count()
    }
}

pub(crate) fn normalize_cr(text: &str) -> Cow<'_, str> {
    // LF and CRLF work directly with pulldown. Translate only standalone CR,
    // whose replacement has the same byte length as the original.
    let mut source = Cow::Borrowed(text);
    for (at, _) in text.match_indices('\r') {
        if text.as_bytes().get(at + 1) != Some(&b'\n') {
            source.to_mut().replace_range(at..at + 1, "\n");
        }
    }
    source
}

fn standalone(row: &str) -> Option<&str> {
    let trimmed = row.trim_start_matches(' ');
    (row.len() - trimmed.len() <= 3).then_some(trimmed)
}

fn protect_math<'a>(source: &'a str, lines: &Lines, issues: &mut Vec<Issue>) -> Cow<'a, str> {
    if !source.contains("$$") {
        return Cow::Borrowed(source);
    }
    let mut candidates = (1..=lines.starts.len())
        .filter(|&line| standalone(lines.row(line)) == Some("$$"))
        .peekable();
    if candidates.peek().is_none() {
        return Cow::Borrowed(source);
    }

    // The built-in math option stops at paragraph breaks. A standalone $$
    // fence spans blank lines, and a missing closing fence protects to EOF.
    // Exclude literal examples, not whole list items or quotes: a standalone
    // opener can be parsed as a lazy continuation of the preceding paragraph.
    let mut protected = Parser::new_ext(source, OPTIONS)
        .into_offset_iter()
        .filter_map(|(event, span)| match event {
            Event::Start(Tag::CodeBlock(_) | Tag::HtmlBlock)
            | Event::Code(_)
            | Event::InlineHtml(_) => Some(span),
            _ => None,
        })
        .peekable();
    let mut masked = None;
    while let Some(line) = candidates.next() {
        let start = lines.starts[line - 1].0;
        let at = start + lines.row(line).find('$').unwrap();
        while protected.peek().is_some_and(|r| r.end <= at) {
            protected.next();
        }
        if protected.peek().is_some_and(|r| r.contains(&at)) {
            continue;
        }
        let end = if let Some(closing) = candidates.next() {
            lines.starts.get(closing).map_or(source.len(), |r| r.0)
        } else {
            issues.push(Issue {
                line,
                message: "块公式缺少结束标记 $$".into(),
            });
            source.len()
        };
        // Mask before parsing so a reference definition in the formula can't
        // make a shortcut outside the formula resolve. Preserve all offsets.
        let bytes = masked.get_or_insert_with(|| source.as_bytes().to_vec());
        for byte in &mut bytes[start..end] {
            if !matches!(*byte, b'\n' | b'\r') {
                *byte = b' ';
            }
        }
    }
    masked.map_or(Cow::Borrowed(source), |b| {
        Cow::Owned(String::from_utf8(b).unwrap())
    })
}

#[derive(Default)]
struct Points {
    stack: Vec<usize>,
    entries: Vec<Point>,
    counts: HashMap<String, usize>,
}

impl Points {
    fn marker(&mut self, lines: &Lines, byte: usize, issues: &mut Vec<Issue>) {
        let line = lines.number(byte);
        let Some(row) = standalone(lines.row(line)) else {
            return;
        };
        if row == END_MARKER {
            if let Some(id) = self.stack.pop() {
                self.entries[id].end_line = line;
            } else {
                issues.push(Issue {
                    line,
                    message: "知识点结束标记没有对应的开始标记".into(),
                });
            }
        } else if let Some(name) = row
            .strip_prefix("<a name=\"mycloud:")
            .and_then(|s| s.strip_suffix("\"></a>"))
        {
            let name = name.trim();
            let valid = !name.is_empty()
                && !name.contains(['"', '<', '>'])
                && !name.chars().any(char::is_control);
            if !valid {
                issues.push(Issue {
                    line,
                    message: "知识点名称为空或含无效字符".into(),
                });
            }
            // Keep an invalid opening on the stack: its end must not close
            // the enclosing valid range, or give that range its inner links.
            let name = if valid { name } else { "" };
            *self.counts.entry(name.to_owned()).or_default() += 1;
            self.stack.push(self.entries.len());
            self.entries.push(Point {
                name: name.to_owned(),
                line,
                end_line: 0,
            });
        }
    }

    fn finish(self, analysis: &mut Analysis) {
        let mut valid = self.counts;
        for point in self.entries {
            if point.name.is_empty() {
                continue;
            }
            let message = if point.end_line == 0 {
                format!("知识点「{}」缺少结束标记", point.name)
            } else if valid[&point.name] > 1 {
                format!("篇内知识点「{}」重名", point.name)
            } else {
                analysis.points.push(point);
                continue;
            };
            valid.insert(point.name, 2);
            analysis.issues.push(Issue {
                line: point.line,
                message,
            });
        }
        for link in &mut analysis.links {
            if link
                .origin
                .as_ref()
                .is_some_and(|name| name.is_empty() || valid[name] != 1)
            {
                link.origin = None;
            }
        }
    }
}

struct Label {
    index: Option<usize>,
    end: usize,
    inline: bool,
}

/// Project a BOM-free UTF-8 article. No filesystem access or cross-file lookup.
pub fn parse(path: &str, text: &str) -> Analysis {
    let mut result = Analysis::default();
    let source = normalize_cr(text);
    let lines = Lines::new(&source);
    let masked = protect_math(&source, &lines, &mut result.issues);
    let mut events = Parser::new_ext(&masked, OPTIONS).into_offset_iter();
    let mut points = Points::default();
    let mut labels: Vec<Label> = Vec::new();
    let mut heading: Option<Heading> = None;
    while let Some((event, span)) = events.next() {
        if let Some(label) = labels.last_mut()
            && !matches!(event, Event::End(TagEnd::Link | TagEnd::Image))
        {
            label.end = label.end.max(span.end);
        }
        let image = matches!(event, Event::Start(Tag::Image { .. }));
        match event {
            Event::InlineHtml(ref html)
                if labels.is_empty() && html.starts_with("<a name=\"mycloud:") =>
            {
                points.marker(&lines, span.start, &mut result.issues)
            }
            Event::Start(Tag::HtmlBlock)
                if labels.is_empty() && masked[span.clone()].trim() == END_MARKER =>
            {
                points.marker(&lines, span.start, &mut result.issues)
            }
            Event::Start(Tag::Heading { level, .. }) => {
                heading = Some(Heading {
                    line: lines.number(span.start),
                    level: level as u8,
                    title: String::new(),
                })
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(mut h) = heading.take() {
                    h.title = h.title.trim().to_owned();
                    result.headings.push(h);
                }
            }
            Event::Start(
                Tag::Link {
                    link_type,
                    dest_url,
                    id,
                    ..
                }
                | Tag::Image {
                    link_type,
                    dest_url,
                    id,
                    ..
                },
            ) => {
                let mut label = Label {
                    index: None,
                    end: span.start + 1 + usize::from(image),
                    inline: link_type == LinkType::Inline,
                };
                if !matches!(link_type, LinkType::Email | LinkType::Autolink)
                    && let Some((target, fragment)) = resolve(path, &dest_url)
                {
                    let destination = if label.inline {
                        None
                    } else {
                        events.reference_definitions().get(&id).and_then(|def| {
                            rewrite::definition(&masked, def.span.clone(), &dest_url)
                        })
                    };
                    let line = lines.number(span.start);
                    let end = if link_type == LinkType::Collapsed
                        && masked[span.end..].starts_with("[]")
                    {
                        span.end + 2
                    } else {
                        span.end
                    };
                    let point = fragment
                        .as_deref()
                        .and_then(|s| s.strip_prefix(ANCHOR))
                        .map(str::to_owned);
                    let origin = points.stack.last().map(|i| points.entries[*i].name.clone());
                    label.index = Some(result.links.len());
                    result.links.push(Link {
                        target,
                        point,
                        origin,
                        image,
                        line,
                        alias: String::new(),
                        fragment,
                        from: lines.offset(span.start),
                        to: lines.offset(end),
                        url: dest_url.to_string(),
                        destination,
                    });
                }
                labels.push(label);
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                let label = labels.pop().unwrap();
                if label.inline
                    && let Some(index) = label.index
                {
                    let link = &mut result.links[index];
                    link.destination = rewrite::inline(&masked, label.end..span.end, &link.url);
                }
            }
            Event::Text(_)
            | Event::Code(_)
            | Event::InlineMath(_)
            | Event::DisplayMath(_)
            | Event::SoftBreak
            | Event::HardBreak => {
                let piece = match &event {
                    Event::Text(x)
                    | Event::Code(x)
                    | Event::InlineMath(x)
                    | Event::DisplayMath(x) => x.as_ref(),
                    _ => " ",
                };
                if let Some(h) = &mut heading {
                    h.title.push_str(piece)
                }
                for i in labels.iter().filter_map(|label| label.index) {
                    result.links[i].alias.push_str(piece);
                }
            }
            _ => {}
        }
    }
    points.finish(&mut result);
    result.issues.sort_by_key(|issue| issue.line);
    result
}

#[cfg(test)]
mod tests;
