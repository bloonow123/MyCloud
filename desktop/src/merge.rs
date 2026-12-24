//! Three-way comparison of logical objects. Bodies are fetched only for a diff or
//! a changed row. Physical SQLite layout and device-local revision numbers do not vote.
use crate::{
    files::{Checked, images},
    references, store,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq, Eq, Debug)]
struct Anchor {
    kind: String,
    start: i64,
    end: i64,
    state: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Body {
    digest: String,
    anchors: BTreeMap<String, Anchor>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Page {
    title: String,
    place: (Option<String>, i64),
    deleted: Option<String>,
    body: Body,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Point {
    name: String,
    description: String,
    note: Option<String>,
    anchor: Option<String>,
    merged: Option<String>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct State {
    pages: BTreeMap<String, Page>,
    points: BTreeMap<String, Point>,
    pub assets: BTreeSet<String>,
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    #[default]
    Merge,
    Local,
    Remote,
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Side {
    Local,
    Remote,
}

pub(crate) type Choices = BTreeMap<String, Side>;

pub(super) struct Proposal {
    pub state: State,
    pub changes: Vec<Value>,
    pub blocked: Option<String>,
}

impl State {
    pub fn read(db: &Connection) -> Checked<Self> {
        let mut data = Self::default();
        let mut stmt =
            db.prepare("SELECT id,title,parent,position,deleted_at,digest FROM notes")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            data.pages.insert(
                r.get(0)?,
                Page {
                    title: r.get(1)?,
                    place: (r.get(2)?, r.get(3)?),
                    deleted: r.get(4)?,
                    body: Body {
                        digest: r.get(5)?,
                        anchors: BTreeMap::new(),
                    },
                },
            );
        }
        let mut stmt = db.prepare("SELECT note,id,kind,start,end,state FROM anchors")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let page = data
                .pages
                .get_mut(&r.get::<_, String>(0)?)
                .ok_or("原文缺失")?;
            page.body.anchors.insert(
                r.get(1)?,
                Anchor {
                    kind: r.get(2)?,
                    start: r.get(3)?,
                    end: r.get(4)?,
                    state: r.get(5)?,
                },
            );
        }
        let mut stmt =
            db.prepare("SELECT id,name,description,note,anchor,merged_into FROM points")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            data.points.insert(
                r.get(0)?,
                Point {
                    name: r.get(1)?,
                    description: r.get(2)?,
                    note: r.get(3)?,
                    anchor: r.get(4)?,
                    merged: r.get(5)?,
                },
            );
        }
        data.assets = db
            .prepare("SELECT name FROM assets")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(data)
    }

    fn path(&self, id: &str) -> String {
        let mut parts = vec![];
        let mut next = Some(id);
        let mut seen = BTreeSet::new();
        while let Some(key) = next {
            let Some(page) = self.pages.get(key) else {
                break;
            };
            if !seen.insert(key) {
                break;
            }
            parts.push(page.title.as_str());
            next = page.place.0.as_deref();
        }
        parts.reverse();
        parts.join(" / ")
    }

    fn describe(&self, id: &str, previous: Option<&Page>) -> String {
        let next = self.pages.get(id);
        if previous == next {
            return String::new();
        }
        let Some(page) = next else {
            return "彻底删除".into();
        };
        let path = self.path(id);
        let Some(old) = previous else {
            return format!("新增：{path}（第 {} 项）", page.place.1);
        };
        let mut changes = Vec::new();
        if page.deleted != old.deleted {
            changes.push(
                if page.deleted.is_some() {
                    "移入回收站"
                } else {
                    "恢复"
                }
                .to_owned(),
            )
        }
        if page.place != old.place {
            changes.push(format!("移动 / 排序：{path}（第 {} 项）", page.place.1))
        }
        if page.title != old.title {
            changes.push(format!("改名为「{}」", page.title))
        }
        if page.body != old.body {
            changes.push(body_change(&old.body, &page.body).into())
        }
        changes.join("、")
    }

    fn validate(&self) -> Result<(), String> {
        let mut siblings = BTreeSet::new();
        let mut positions = BTreeMap::new();
        let mut reached = BTreeSet::new();
        for (id, page) in &self.pages {
            let parent = &page.place.0;
            if parent.as_ref().is_some_and(|p| !self.pages.contains_key(p)) {
                return Err(format!("「{}」缺少父页", page.title));
            }
            if page.deleted.is_some() {
                continue;
            }
            if !siblings.insert((parent, &page.title)) {
                return Err(format!("同级页面「{}」重名", page.title));
            }
            let order = positions.entry(parent).or_insert_with(BTreeSet::new);
            if !order.insert(page.place.1) {
                return Err(format!("「{}」所在页面的排序有冲突", page.title));
            }
            let mut seen = BTreeSet::new();
            let mut current = Some(id);
            while let Some(k) = current {
                if reached.contains(k) {
                    break;
                }
                if !seen.insert(k) {
                    return Err(format!("「{}」的父子关系形成环路", page.title));
                }
                let p = self
                    .pages
                    .get(k)
                    .filter(|p| p.deleted.is_none())
                    .ok_or_else(|| format!("「{}」的父页不可用", page.title))?;
                current = p.place.0.as_ref();
            }
            reached.extend(seen);
        }
        if positions
            .values()
            .any(|s| s.first() != Some(&1) || s.last().copied() != Some(s.len() as i64))
        {
            return Err("页面顺序不连续".into());
        }
        let mut names = BTreeSet::new();
        for point in self.points.values() {
            if let Some(dest) = &point.merged {
                if self.points.get(dest).is_none_or(|p| p.merged.is_some()) {
                    return Err(format!("「{}」合并目标不一致", point.name));
                }
            } else if !names.insert(&point.name) {
                return Err(format!("知识「{}」重名", point.name));
            }
            if let Some(note) = &point.note {
                let page = self
                    .pages
                    .get(note)
                    .ok_or_else(|| format!("知识「{}」缺少页面", point.name))?;
                if point
                    .anchor
                    .as_ref()
                    .is_some_and(|key| page.body.anchors.get(key).is_none_or(|a| a.kind != "range"))
                {
                    return Err(format!("知识「{}」的原文定位不匹配", point.name));
                }
            }
        }
        Ok(())
    }
}

fn point_change(old: Option<&Point>, next: Option<&Point>) -> String {
    if old == next {
        return String::new();
    }
    let Some(p) = next else {
        return "移除知识".into();
    };
    if old.is_none() {
        return format!("新增知识「{}」", p.name);
    }
    if p.merged.is_some() {
        return format!("合并知识「{}」", p.name);
    }
    let mut result = vec![];
    if let Some(old) = old {
        if old.name != p.name {
            result.push(format!("改名为「{}」", p.name))
        }
        if old.description != p.description {
            result.push("修改简介".to_owned())
        }
        if old.note != p.note || old.anchor != p.anchor {
            result.push("调整绑定".to_owned())
        }
        if old.merged.is_some() {
            result.push("恢复独立知识".to_owned())
        }
    }
    result.join("、")
}

fn field<T: Eq + Clone>(b: &T, l: &T, r: &T) -> Result<T, ()> {
    if l == r || r == b {
        Ok(l.clone())
    } else if l == b {
        Ok(r.clone())
    } else {
        Err(())
    }
}

fn body_change(old: &Body, next: &Body) -> &'static str {
    match (old.digest != next.digest, old.anchors != next.anchors) {
        (true, true) => "修改正文、调整原文范围",
        (true, false) => "修改正文",
        (false, true) => "调整原文范围",
        (false, false) => "",
    }
}

fn merge_page(b: Option<&Page>, l: Option<&Page>, r: Option<&Page>) -> Result<Option<Page>, ()> {
    if let (Some(b), Some(l), Some(r)) = (b, l, r) {
        if (l.deleted != b.deleted && r != b && r != l)
            || (r.deleted != b.deleted && l != b && r != l)
        {
            return Err(());
        }
        return Ok(Some(Page {
            title: field(&b.title, &l.title, &r.title)?,
            place: field(&b.place, &l.place, &r.place)?,
            deleted: field(&b.deleted, &l.deleted, &r.deleted)?,
            body: field(&b.body, &l.body, &r.body)?,
        }));
    }
    field(&b, &l, &r).map(|p| p.cloned())
}

// A decision applies to one field, not the whole page. Text and the anchors
// on that text are one field so a selection cannot transplant line numbers.
fn page_field<T: Eq + Clone>(
    [base, local, remote]: [&T; 3],
    key: String,
    mut row: Value,
    choices: &Choices,
    changes: &mut Vec<Value>,
    blocked: &mut Option<String>,
) -> T {
    if local == base && remote == base {
        return base.clone();
    }
    let merged = field(base, local, remote);
    let conflict = merged.is_err();
    let choice = choices.get(&key);
    let selected = merged.unwrap_or_else(|_| match decision(choice, blocked) {
        Side::Remote => remote.clone(),
        Side::Local => local.clone(),
    });
    row["result"] = json!(outcome(
        base,
        local,
        remote,
        &selected,
        "",
        conflict && choice.is_none()
    ));
    row["id"] = json!(key);
    row["conflict"] = json!(conflict);
    row["removed"] = json!(false);
    changes.push(row);
    selected
}

fn keys<'a, T>(
    b: &'a BTreeMap<String, T>,
    l: &'a BTreeMap<String, T>,
    r: &'a BTreeMap<String, T>,
) -> BTreeSet<&'a String> {
    b.keys().chain(l.keys()).chain(r.keys()).collect()
}

fn decision(choice: Option<&Side>, blocked: &mut Option<String>) -> Side {
    choice.copied().unwrap_or_else(|| {
        // The provisional local value is never eligible for application.
        *blocked = Some("请先为每个冲突选择一侧".into());
        Side::Local
    })
}

fn choose<T: Clone>(
    mode: Mode,
    side: Option<&Side>,
    l: Option<&T>,
    r: Option<&T>,
    merged: Result<Option<T>, ()>,
    blocked: &mut Option<String>,
) -> Option<T> {
    match mode {
        Mode::Local => l.cloned(),
        Mode::Remote => r.cloned(),
        Mode::Merge => merged.unwrap_or_else(|_| match decision(side, blocked) {
            Side::Remote => r.cloned(),
            Side::Local => l.cloned(),
        }),
    }
}

fn outcome<T: Eq>(
    base: T,
    local: T,
    remote: T,
    choice: T,
    label: &str,
    unresolved: bool,
) -> String {
    if unresolved {
        "待选择".into()
    } else if choice == local && choice == remote {
        "双方一致".into()
    } else if choice == local {
        if remote == base {
            "保留本机".into()
        } else {
            "保留本机，舍弃云端变化".into()
        }
    } else if choice == remote {
        if local == base {
            "采用云端".into()
        } else {
            "采用云端，舍弃本机变化".into()
        }
    } else {
        format!("合并：{label}")
    }
}

// Independent creations or renames can compete for the same unique name.
// When both are one-sided changes, the pair forms a single choice. More
// entangled cases still have to pass the full tree and binding checks.
fn name_conflicts(
    base: &State,
    local: &State,
    remote: &State,
    choices: &Choices,
    changes: &mut Vec<Value>,
    blocked: &mut Option<String>,
) -> BTreeMap<String, Mode> {
    let mut occupied = BTreeMap::new();
    let mut resolved = BTreeMap::new();
    for (s, other) in [(local, remote), (remote, local)] {
        let mut register = |kind: &str, parent: Option<&String>, name: &str, id: &String| {
            let key = format!("{kind}:{id}");
            if let Some(first) = occupied.insert(
                (kind.to_owned(), parent.cloned(), name.to_owned()),
                key.clone(),
            ) {
                let group = format!("pair:{first}:{key}");
                let (mode, label) = match choices.get(&group) {
                    Some(Side::Local) => (Mode::Local, "整组保留本机"),
                    Some(Side::Remote) => (Mode::Remote, "整组保留云端"),
                    None => {
                        *blocked = Some("请为重名的关联项选择一侧".into());
                        (Mode::Merge, "待选择")
                    }
                };
                let noun = if kind == "page" {
                    "同级页面"
                } else {
                    "知识"
                };
                changes.push(json!({"id":group,"title":format!("{noun}重名 · {name}"),
                    "local":"保留本机这一组","remote":"保留云端这一组",
                    "removed":true,"body":false,"conflict":true,"result":label}));
                resolved.insert(first, mode);
                resolved.insert(key, mode);
            }
        };
        for (id, p) in &s.pages {
            let old = base.pages.get(id);
            if p.deleted.is_none()
                && other.pages.get(id) == old
                && old.is_none_or(|b| {
                    b.title != p.title || b.place.0 != p.place.0 || b.deleted.is_some()
                })
            {
                register("page", p.place.0.as_ref(), &p.title, id);
            }
        }
        for (id, p) in &s.points {
            let old = base.points.get(id);
            if p.merged.is_none()
                && other.points.get(id) == old
                && old.is_none_or(|b| b.name != p.name)
            {
                register("point", None, &p.name, id);
            }
        }
    }
    resolved
}

pub(super) fn compare(
    base: &State,
    local: &State,
    remote: &State,
    mode: Mode,
    choices: &Choices,
) -> Proposal {
    let mut state = State::default();
    let mut changes = Vec::new();
    let mut blocked = None;
    let groups = if mode == Mode::Merge {
        name_conflicts(base, local, remote, choices, &mut changes, &mut blocked)
    } else {
        BTreeMap::new()
    };
    let mut page_rows = Vec::new();
    for id in keys(&base.pages, &local.pages, &remote.pages) {
        let (b, l, r) = (
            base.pages.get(id),
            local.pages.get(id),
            remote.pages.get(id),
        );
        let merge = merge_page(b, l, r);
        let key = format!("page:{id}");
        let mode = groups.get(&key).copied().unwrap_or(mode);
        let conflict = merge.is_err();
        // Missing pages, recycling and incompatible placements still require a
        // whole-side decision. A whole-library choice bypasses this branch too.
        if mode == Mode::Merge
            && conflict
            && let (Some(b), Some(l), Some(r)) = (b, l, r)
            && b.deleted.is_none()
            && l.deleted.is_none()
            && r.deleted.is_none()
            && let Ok(place) = field(&b.place, &l.place, &r.place)
        {
            let path = base.path(id);
            let title = page_field(
                [&b.title, &l.title, &r.title],
                format!("title:{id}"),
                json!({"title":format!("{path} · 页面名称"),"local":l.title,"remote":r.title,"body":false}),
                choices,
                &mut changes,
                &mut blocked,
            );
            let body = page_field(
                [&b.body, &l.body, &r.body],
                key,
                json!({"title":format!("{path} · 正文与定位"),"local":body_change(&b.body,&l.body),
                    "remote":body_change(&b.body,&r.body),"body":l.body.digest!=r.body.digest}),
                choices,
                &mut changes,
                &mut blocked,
            );
            if place != b.place {
                let moved = |s: &State, p: &Page| {
                    if p.place == b.place {
                        String::new()
                    } else {
                        format!("{}（第 {} 项）", s.path(id), p.place.1)
                    }
                };
                changes.push(json!({"id":format!("place:{id}"),"title":format!("{path} · 移动 / 排序"),
                    "local":moved(local,l),"remote":moved(remote,r),"body":false,"conflict":false,"removed":false,
                    "result":outcome(&b.place,&l.place,&r.place,&place,"",false)}));
            }
            state.pages.insert(
                id.clone(),
                Page {
                    title,
                    place,
                    body,
                    deleted: None,
                },
            );
            continue;
        }
        let choice = choices.get(&key);
        if let Some(page) = choose(mode, choice, l, r, merge, &mut blocked) {
            state.pages.insert(id.clone(), page);
        }
        if b == l && b == r {
            continue;
        }
        page_rows.push((id, key, b, l, r, conflict));
    }
    if mode == Mode::Merge {
        // New pages are appended by the editor. Both devices can legitimately
        // have allocated the same next position. Keep the order within each
        // appended run; do not repair conflicting moves of pre-existing pages.
        let mut ends = BTreeMap::<_, i64>::new();
        let mut added = Vec::new();
        for (id, p) in &state.pages {
            if p.deleted.is_some() {
                continue;
            }
            let (parent, pos) = &p.place;
            if base.pages.contains_key(id) {
                let end = ends.entry(parent.clone()).or_default();
                *end = (*end).max(*pos);
            } else {
                added.push((
                    parent.clone(),
                    !local.pages.contains_key(id),
                    *pos,
                    id.clone(),
                ));
            }
        }
        added.retain(|(parent, _, pos, _)| *pos > ends.get(parent).copied().unwrap_or(0));
        added.sort_unstable();
        for (parent, _, _, id) in added {
            let end = ends.entry(parent).or_default();
            *end += 1;
            state.pages.get_mut(&id).unwrap().place.1 = *end;
        }
    }
    for (id, key, b, l, r, conflict) in page_rows {
        let title = if b.is_some() {
            base.path(id)
        } else if l.is_some() {
            local.path(id)
        } else {
            remote.path(id)
        };
        let selected = state.pages.get(id);
        let lost = selected.is_none_or(|p| p.deleted.is_some())
            || b.is_some() && [l, r].contains(&None)
            || [l, r].into_iter().flatten().any(|p| p.deleted.is_some());
        let result = outcome(
            b,
            l,
            r,
            selected,
            &state.describe(id, b),
            groups.get(&key) == Some(&Mode::Merge)
                || (mode == Mode::Merge && conflict && !choices.contains_key(&key)),
        );
        changes.push(json!({"id":key,"title":title,"local":local.describe(id,b),"remote":remote.describe(id,b),
            "removed":lost,"body":l.map(|p|&p.body.digest)!=r.map(|p|&p.body.digest),"conflict":conflict,"result":result}));
    }
    for id in keys(&base.points, &local.points, &remote.points) {
        let (b, l, r) = (
            base.points.get(id),
            local.points.get(id),
            remote.points.get(id),
        );
        let key = format!("point:{id}");
        let mode = groups.get(&key).copied().unwrap_or(mode);
        let merge = field(&b, &l, &r).map(|p| p.cloned());
        let conflict = merge.is_err();
        let choice = choices.get(&key);
        let selected = choose(mode, choice, l, r, merge, &mut blocked);
        if b != l || b != r {
            let left = point_change(b, l);
            let right = point_change(b, r);
            let result = outcome(
                b,
                l,
                r,
                selected.as_ref(),
                &point_change(b, selected.as_ref()),
                groups.get(&key) == Some(&Mode::Merge)
                    || (mode == Mode::Merge && conflict && choice.is_none()),
            );
            changes.push(json!({"id":key,"title":format!("知识 · {}",b.or(l).or(r).unwrap().name),"local":left,"remote":right,
                "removed":b.is_some()&&(l.is_none()||r.is_none())||selected.is_none(),"body":false,"conflict":conflict,"result":result}));
        }
        if let Some(point) = selected {
            state.points.insert(id.clone(), point);
        }
    }
    for id in base
        .assets
        .iter()
        .chain(&local.assets)
        .chain(&remote.assets)
        .collect::<BTreeSet<_>>()
    {
        let (b, l, r) = (
            base.assets.contains(id),
            local.assets.contains(id),
            remote.assets.contains(id),
        );
        let keep = match mode {
            Mode::Local => l,
            Mode::Remote => r,
            Mode::Merge => {
                if l == b {
                    r
                } else {
                    l
                }
            }
        };
        if keep {
            state.assets.insert(id.clone());
        }
        if b == l && b == r {
            continue;
        }
        let label = |v| {
            if v == b {
                ""
            } else if v {
                "新增图片"
            } else {
                "移除图片"
            }
        };
        changes.push(json!({"id":format!("image:{id}"),"title":id,"local":label(l),"remote":label(r),
            "removed":!keep||b,"body":false,"conflict":false,"result":outcome(b,l,r,keep,label(keep),false)}));
    }
    if mode == Mode::Merge
        && blocked.is_none()
        && let Err(reason) = state.validate()
    {
        blocked = Some(format!(
            "{reason}，无法安全拆分，请整库选择一侧或先在原库处理。"
        ))
    }
    Proposal {
        state,
        changes,
        blocked,
    }
}

impl State {
    // If a body and its dependencies never coexisted on either device, do not
    // create new dangling links by combining otherwise unrelated changes.
    pub fn check_dependencies(
        &self,
        l: &State,
        r: &State,
        left: &Connection,
        right: &Connection,
    ) -> Checked<()> {
        let mut empty_pages = BTreeSet::new();
        for (id, page) in &self.pages {
            let matches = |s: &State| s.pages.get(id).is_some_and(|p| p.body == page.body);
            let local = matches(l);
            let remote = matches(r);
            let affected =
                |test: &dyn Fn(&State) -> bool| (!local || test(l)) && (!remote || test(r));
            let (_, text) = store::document_at(if local { left } else { right }, id)?;
            if text.trim().is_empty() {
                empty_pages.insert(id);
            }
            let mut broken = images(&text)?
                .iter()
                .any(|name| !self.assets.contains(name));
            for link in references::links(&text) {
                let target = link["note"].as_str().ok_or("页面引用无效")?;
                let valid = |s: &State| {
                    s.pages.get(target).is_some_and(|p| {
                        p.deleted.is_none()
                            && link["anchor"].as_str().is_none_or(|a| {
                                p.body.anchors.get(a).is_some_and(|x| x.state == "ok")
                            })
                    })
                };
                if !valid(self) && affected(&valid) {
                    broken = true;
                    break;
                }
            }
            for link in references::citations(&text) {
                let valid = |s: &State| {
                    let Some(origin) = s.points.get(&link.from) else {
                        return false;
                    };
                    let Some(origin) = origin
                        .merged
                        .as_ref()
                        .map_or(Some(origin), |p| s.points.get(p))
                    else {
                        return false;
                    };
                    s.points.contains_key(&link.target)
                        && origin.note.as_deref() == Some(id)
                        && origin.anchor.as_ref().is_none_or(|a| {
                            page.body.anchors.get(a).is_some_and(|x| {
                                x.state == "ok"
                                    && x.start <= link.line as i64
                                    && (link.line as i64) < x.end
                            })
                        })
                };
                if !valid(self) && affected(&valid) {
                    broken = true;
                    break;
                }
            }
            if broken {
                return Err(format!(
                    "合并会使「{}」的图片或引用失效，请整库选择一侧或先整理引用。",
                    page.title
                )
                .into());
            }
        }
        // A point can depend on a page without a single Markdown link. Allow
        // an existing grey binding, but never create one by mixing the sides.
        for (id, point) in &self.points {
            let Some(note) = &point.note else { continue };
            let page = &self.pages[note]; // validate() already checked existence and ownership.
            let unavailable = |p: &Page| {
                if page.deleted.is_some() {
                    p.deleted.is_some()
                } else if let Some(key) = &point.anchor {
                    p.body.anchors.get(key).is_some_and(|a| a.state != "ok")
                } else {
                    empty_pages.contains(note) && p.body.digest == page.body.digest
                }
            };
            if unavailable(page)
                && ![l, r].iter().any(|side| {
                    side.points
                        .get(id)
                        .is_some_and(|p| p.note == point.note && p.anchor == point.anchor)
                        && side.pages.get(note).is_some_and(unavailable)
                })
            {
                return Err(format!(
                    "合并会使知识「{}」在「{}」中的原文失效，请整库选择一侧或先调整绑定。",
                    point.name, page.title
                )
                .into());
            }
        }
        Ok(())
    }
}

fn versions(db: &Connection) -> Checked<(i64, i64)> {
    Ok(
        db.query_row("SELECT tree_version,point_version FROM library", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?,
    )
}

fn advance(old: i64, other: i64) -> Checked<i64> {
    let next = old.checked_add(1).ok_or("修订已达上限")?.max(other);
    if next > 9_007_199_254_740_991 {
        return Err("修订已达上限".into());
    }
    Ok(next)
}

// A merged candidate starts from the remote copy, then takes local statistics
// for each surviving group touched by this device. A plain receive takes only
// the candidate's statistics. Never add two copies of a common history.
fn install_visits(db: &Connection, source: &Connection, state: &State, merge: bool) -> Checked<()> {
    let mut local = BTreeSet::new();
    if merge {
        for id in source
            .prepare("SELECT id FROM notes")?
            .query_map([], |r| r.get::<_, String>(0))?
        {
            local.insert(("page", id?));
        }
        for id in source
            .prepare("SELECT id FROM points")?
            .query_map([], |r| r.get::<_, String>(0))?
        {
            let id = id?;
            if let Some(p) = state.points.get(&id) {
                local.insert(("point", p.merged.clone().unwrap_or(id)));
            }
        }
    }
    let mut visits = BTreeMap::new();
    for from_local in [false, true] {
        if !merge && !from_local {
            continue;
        }
        let src = if from_local { source } else { db };
        let mut stmt = src
            .prepare("SELECT kind,subject,day,first_ms,last_ms,entries,duration_ms FROM visits")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?;
            let id: String = row.get(1)?;
            let subject = if kind == "point" {
                let Some(p) = state.points.get(&id) else {
                    continue;
                };
                p.merged.clone().unwrap_or(id)
            } else if state.pages.contains_key(&id) {
                id
            } else {
                continue;
            };
            if merge && local.contains(&(kind.as_str(), subject.clone())) != from_local {
                continue;
            }
            let day: i64 = row.get(2)?;
            let stats = visits
                .entry((kind, subject, day))
                .or_insert((i64::MAX, 0i64, 0i64, 0i64));
            stats.0 = stats.0.min(row.get(3)?);
            stats.1 = stats.1.max(row.get(4)?);
            stats.2 = stats.2.checked_add(row.get(5)?).ok_or("访问统计超限")?;
            stats.3 = stats.3.checked_add(row.get(6)?).ok_or("访问统计超限")?;
        }
    }
    // Visits are spread over many database pages. Rewriting the unchanged
    // history here would invalidate most 1 MiB chunks on every hand-off.
    let mut removed = Vec::new();
    let mut stmt =
        db.prepare("SELECT kind,subject,day,first_ms,last_ms,entries,duration_ms FROM visits")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let key = (row.get(0)?, row.get(1)?, row.get(2)?);
        match visits.get(&key) {
            None => removed.push(key),
            Some(values) if *values == (row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?) => {
                visits.remove(&key);
            }
            _ => {}
        }
    }
    drop(rows);
    let mut delete = db.prepare("DELETE FROM visits WHERE kind=? AND subject=? AND day=?")?;
    for (kind, subject, day) in removed {
        delete.execute(params![kind, subject, day])?;
    }
    let mut upsert = db.prepare("INSERT INTO visits VALUES(?,?,?,?,?,?,?)
        ON CONFLICT(kind,subject,day) DO UPDATE SET first_ms=excluded.first_ms,last_ms=excluded.last_ms,
        entries=excluded.entries,duration_ms=excluded.duration_ms")?;
    for ((kind, subject, day), (first, last, count, duration)) in visits {
        upsert.execute(params![kind, subject, day, first, last, count, duration])?;
    }
    Ok(())
}

impl State {
    // Write only changed business rows. Clear uniqueness constraints on all
    // affected names first, so a valid rename swap is independent of ID order.
    pub fn install(
        &self,
        tx: &rusqlite::Transaction<'_>,
        source: &Connection,
        merge: bool,
    ) -> Checked<()> {
        let old = State::read(tx)?;
        let (mut tree, mut points) = versions(tx)?;
        let (other_tree, other_points) = versions(source)?;
        let mut tree_changed = self.pages.len() != old.pages.len();
        tx.execute_batch("PRAGMA defer_foreign_keys=ON")?;
        for (id, p) in &old.points {
            if self.points.get(id) != Some(p) {
                if !self.points.contains_key(id) {
                    tx.execute("DELETE FROM point_operations WHERE point=?", [id])?;
                }
                tx.execute("DELETE FROM points WHERE id=?", [id])?;
            }
        }
        for (id, page) in &old.pages {
            let next = self.pages.get(id);
            if next.is_none_or(|p| p.body != page.body) {
                tx.execute("DELETE FROM anchors WHERE note=?", [id])?;
            }
            match next {
                None => {
                    tree_changed = true;
                    tx.execute("DELETE FROM note_operations WHERE note=?", [id])?;
                    tx.execute("DELETE FROM note_links WHERE source=?", [id])?;
                    tx.execute("DELETE FROM point_references WHERE note=?", [id])?;
                    tx.execute("DELETE FROM notes WHERE id=?", [id])?;
                }
                Some(p)
                    if p.place != page.place
                        || p.deleted != page.deleted
                        || p.title != page.title =>
                {
                    tree_changed = true;
                    tx.execute("UPDATE notes SET deleted_at='staging' WHERE id=?", [id])?;
                }
                _ => {}
            }
        }
        for (id, p) in &self.pages {
            let previous = old.pages.get(id);
            if previous == Some(p) {
                continue;
            }
            if previous.is_none() {
                tree_changed = true
            }
            let (source_rev, text) = if previous.is_some_and(|a| a.body.digest == p.body.digest) {
                store::document_at(tx, id)?
            } else {
                store::document_at(source, id)?
            };
            let revision = if let Some(old) = previous {
                let rev: i64 =
                    tx.query_row("SELECT revision FROM notes WHERE id=?", [id], |r| r.get(0))?;
                if old.body != p.body || old.deleted != p.deleted {
                    advance(rev, source_rev)?
                } else {
                    rev
                }
            } else {
                source_rev
            };
            tx.execute("INSERT INTO notes(id,title,revision,digest,parent,position,deleted_at,content) VALUES(?,?,?,?,?,?,?,?)
                ON CONFLICT(id) DO UPDATE SET title=excluded.title,revision=excluded.revision,digest=excluded.digest,
                parent=excluded.parent,position=excluded.position,deleted_at=excluded.deleted_at,content=excluded.content",
                params![id,p.title,revision,p.body.digest,p.place.0,p.place.1,p.deleted,text])?;
            if previous.is_none_or(|a| a.body != p.body) {
                for (key, a) in &p.body.anchors {
                    tx.execute("INSERT INTO anchors(id,note,kind,start,end,revision,state) VALUES(?,?,?,?,?,?,?)",
                        params![key,id,a.kind,a.start,a.end,revision,a.state])?;
                }
                references::reindex(tx, id, &text)?;
            } else if previous.is_some_and(|a| a.deleted != p.deleted) {
                tx.execute(
                    "UPDATE anchors SET revision=? WHERE note=? AND state='ok'",
                    params![revision, id],
                )?;
            }
        }
        for (id, p) in &self.points {
            if old.points.get(id) != Some(p) {
                tx.execute("INSERT INTO points(id,name,description,note,anchor,merged_into) VALUES(?,?,?,?,?,?)",
                    params![id,p.name,p.description,p.note,p.anchor,p.merged])?;
            }
        }
        for name in old.assets.difference(&self.assets) {
            tx.execute("DELETE FROM assets WHERE name=?", [name])?;
        }
        for name in self.assets.difference(&old.assets) {
            tx.execute("INSERT INTO assets(name) VALUES(?)", [name])?;
        }
        if tree_changed {
            tree = advance(tree, other_tree)?
        }
        if old.points != self.points {
            points = advance(points, other_points)?
        }
        tx.execute("UPDATE library SET tree_version=?1,tree_floor=?1,point_version=?2,point_floor=?2,note_count=?3",
            params![tree,points,self.pages.len()])?;
        install_visits(tx, source, self, merge)?;
        Ok(())
    }
}
