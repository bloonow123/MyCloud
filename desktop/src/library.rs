//! Each workspace owns one disposable index. Readers retain their snapshot while
//! another thread reads and parses changed files, then publishes a new snapshot.
use crate::files::{self, Result};
use crate::markdown::{self, Analysis};
use notify::{Event, EventKind, RecursiveMode, Watcher};
use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Entry {
    pub path: String,
    pub dir: bool,
    pub version: Option<String>,
}

pub struct Note {
    pub text: String,
    pub version: String,
    pub data: Analysis,
}

pub(crate) enum TargetStatus {
    Available,
    Missing(&'static str),
    Unverified,
}

#[derive(Default)]
pub struct Catalog {
    pub generation: u64,
    pub entries: Vec<Entry>,
    pub errors: Vec<String>,
    pub notes: HashMap<String, Arc<Note>>,
    pub incoming: HashMap<String, Vec<(String, usize)>>,
    pub names: HashMap<String, String>,
}
impl Catalog {
    pub fn actual<'a>(&'a self, path: &'a str) -> &'a str {
        self.names
            .get(&path.to_lowercase())
            .map(String::as_str)
            .unwrap_or(path)
    }
    pub fn note(&self, path: &str) -> Option<&Note> {
        self.notes.get(self.actual(path)).map(Arc::as_ref)
    }
    // Use the same evidence for showing a repair button and authorizing a rewrite.
    pub(crate) fn target_status(
        &self,
        root: &Path,
        path: &str,
        point: Option<&str>,
        image: bool,
    ) -> TargetStatus {
        use TargetStatus::*;
        if !image && let Some(note) = self.note(path) {
            return if point.is_some_and(|name| !note.data.points.iter().any(|p| p.name == name)) {
                Missing("知识点不存在或有歧义")
            } else {
                Available
            };
        }
        match files::link_file_exists(root, path, image) {
            Ok(false) => Missing(if image {
                "图片不存在"
            } else {
                "文章不存在"
            }),
            Ok(true) if image => Available,
            // An article on disk but absent from the index may just be locked.
            _ => Unverified,
        }
    }
    pub fn complete(&self) -> Result<()> {
        if self.generation == 0 {
            Err("正在索引，请稍后再试".into())
        } else {
            Ok(())
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub session: String,
    pub name: String,
    pub generation: u64,
    pub entries: Vec<Entry>,
    pub errors: Vec<String>,
    pub watching: bool,
}

fn discover(root: &Path) -> Result<Catalog> {
    if !files::metadata(root)?.is_some_and(|m| m.is_dir()) {
        return Err("知识库已不在原来的位置，请重新选择目录".into());
    }
    let mut found = Catalog::default();
    let mut pending = vec![String::new()];
    while let Some(parent) = pending.pop() {
        let children = match fs::read_dir(root.join(&parent)) {
            Ok(c) => c,
            Err(e) if parent.is_empty() => return Err(format!("无法打开知识库：{e}")),
            Err(e) => {
                found.errors.push(format!("{parent}：{e}"));
                continue;
            }
        };
        for item in children {
            let item = match item {
                Ok(i) => i,
                Err(e) => {
                    found.errors.push(format!("{parent}：{e}"));
                    continue;
                }
            };
            let Ok(name) = item.file_name().into_string() else {
                found.errors.push(format!("{parent} 包含无法解码的文件名"));
                continue;
            };
            if files::hidden_dir(&name) || name.starts_with(".mycloud-write-") {
                continue;
            }
            let path = files::join(&parent, &name);
            let info = match item.metadata() {
                Ok(m) => m,
                Err(e) => {
                    found.errors.push(format!("{path}：{e}"));
                    continue;
                }
            };
            let dir = info.is_dir();
            if !dir && (!info.is_file() || !files::is_article(&name)) {
                continue;
            }
            if files::redirected(&info) || files::component(&name).is_err() {
                found.errors.push(format!("已跳过链接或特殊路径：{path}"));
                continue;
            }
            if dir {
                pending.push(path.clone())
            }
            found.names.insert(path.to_lowercase(), path.clone());
            found.entries.push(Entry {
                path,
                dir,
                version: None,
            })
        }
    }
    Ok(found)
}

fn load(root: &Path, path: &str, old: Option<&Arc<Note>>) -> Result<Arc<Note>> {
    let file = files::article(root, path)?;
    let text = files::text(&file)?;
    if let Some(previous) = old
        && previous.text == text
    {
        return Ok(previous.clone());
    }
    let version = files::digest(text.as_bytes());
    let data = markdown::parse(path, files::body(&text));
    Ok(Arc::new(Note {
        text,
        version,
        data,
    }))
}

pub enum Refresh {
    All,
    Paths(Vec<String>),
}
pub struct Workspace {
    pub root: PathBuf,
    pub session: String,
    catalog: RwLock<Arc<Catalog>>,
    scanning: Mutex<()>,
    // Bulk edits must not interleave with saves. Independent files can save together.
    pub mutations: RwLock<()>,
    lanes: [Mutex<()>; 64],
    sender: mpsc::Sender<Refresh>,
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
}
impl Workspace {
    pub fn new(folder: &Path) -> Result<(Arc<Self>, mpsc::Receiver<Refresh>)> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = files::root(folder)?;
        let initial = discover(&root)?;
        let (sender, receiver) = mpsc::channel();
        let ws = Arc::new(Self {
            root,
            session: NEXT.fetch_add(1, Ordering::Relaxed).to_string(),
            catalog: RwLock::new(Arc::new(initial)),
            scanning: Mutex::new(()),
            mutations: RwLock::new(()),
            lanes: std::array::from_fn(|_| Mutex::new(())),
            sender,
            watcher: Mutex::new(None),
        });
        Ok((ws, receiver))
    }
    pub fn snapshot(&self) -> Arc<Catalog> {
        self.catalog.read().unwrap().clone()
    }
    pub fn listing(&self) -> Listing {
        let c = self.snapshot();
        Listing {
            session: self.session.clone(),
            name: self
                .root
                .file_name()
                .unwrap_or(self.root.as_os_str())
                .to_string_lossy()
                .into_owned(),
            generation: c.generation,
            entries: c.entries.clone(),
            errors: c.errors.clone(),
            watching: self.watcher.lock().unwrap().is_some(),
        }
    }
    pub fn change(&self, path: &str) {
        let _ = self.sender.send(Refresh::Paths(vec![path.into()]));
    }
    pub fn edit<T>(&self, path: &str, op: impl FnOnce() -> Result<T>) -> Result<T> {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let key = BuildHasherDefault::<DefaultHasher>::default().hash_one(path.to_lowercase());
        let _shared = self.mutations.read().unwrap();
        let _lane = self.lanes[key as usize % self.lanes.len()].lock().unwrap();
        op()
    }
    pub fn scan(&self, changed: Option<&HashSet<String>>) -> Result<Arc<Catalog>> {
        let _scan = self.scanning.lock().unwrap();
        let previous = self.snapshot();
        let mut next = discover(&self.root)?;
        let docs: Vec<_> = next
            .entries
            .par_iter_mut()
            .filter(|e| !e.dir)
            .map(|entry| {
                let path = &entry.path;
                let old = previous.notes.get(path);
                let changed = changed.is_none_or(|keys| {
                    let key = path.to_lowercase();
                    keys.contains(&key)
                        || key
                            .match_indices('/')
                            .any(|(at, _)| keys.contains(&key[..at]))
                });
                let result = match old {
                    Some(doc) if !changed => Ok(doc.clone()),
                    _ => load(&self.root, path, old),
                };
                if let Ok(note) = &result {
                    entry.version = Some(note.version.clone())
                }
                (path.clone(), result)
            })
            .collect();
        for (path, result) in docs {
            match result {
                Ok(doc) => {
                    next.notes.insert(path, doc);
                }
                Err(e) => next.errors.push(format!("{path}：{e}")),
            }
        }
        if previous.generation > 0
            && next.entries == previous.entries
            && next.errors == previous.errors
        {
            return Ok(previous);
        }
        for (path, note) in &next.notes {
            for (idx, link) in note.data.links.iter().enumerate() {
                next.incoming
                    .entry(link.target.to_lowercase())
                    .or_default()
                    .push((path.clone(), idx))
            }
        }
        next.generation = previous.generation + 1;
        let updated = Arc::new(next);
        *self.catalog.write().unwrap() = updated.clone();
        Ok(updated)
    }
    pub fn watch(
        self: &Arc<Self>,
        rx: mpsc::Receiver<Refresh>,
        publish: impl Fn(Notice) + Send + 'static,
    ) {
        let root = self.root.clone();
        let tx = self.sender.clone();
        if let Ok(mut watcher) = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let Ok(ev) = event else {
                let _ = tx.send(Refresh::All);
                return;
            };
            if matches!(ev.kind, EventKind::Access(_)) {
                return;
            }
            if ev.need_rescan() || ev.paths.is_empty() {
                let _ = tx.send(Refresh::All);
                return;
            }
            let mut paths = Vec::new();
            for file in &ev.paths {
                let Ok(rel) = file.strip_prefix(&root) else {
                    let _ = tx.send(Refresh::All);
                    return;
                };
                let path = rel.to_string_lossy().replace('\\', "/");
                if !path
                    .split('/')
                    .any(|p| p.eq_ignore_ascii_case(".git") || p.starts_with(".mycloud-write-"))
                {
                    paths.push(path)
                }
            }
            if !paths.is_empty() {
                let _ = tx.send(Refresh::Paths(paths));
            }
        }) && watcher.watch(&self.root, RecursiveMode::Recursive).is_ok()
        {
            *self.watcher.lock().unwrap() = Some(watcher);
        }
        let weak = Arc::downgrade(self);
        let audit = if self.watcher.lock().unwrap().is_some() {
            Duration::from_secs(120)
        } else {
            Duration::from_secs(3)
        };
        std::thread::spawn(move || {
            let mut first = true;
            loop {
                let mut all = first;
                let mut paths = HashSet::new();
                if !first {
                    let mut first_event = None;
                    let mut wait = audit;
                    loop {
                        match rx.recv_timeout(wait) {
                            Ok(Refresh::All) => all = true,
                            Ok(Refresh::Paths(list)) => {
                                paths.extend(list.into_iter().map(|s| s.to_lowercase()))
                            }
                            Err(RecvTimeoutError::Disconnected) => return,
                            Err(RecvTimeoutError::Timeout) => {
                                if paths.is_empty() {
                                    all = true
                                };
                                break;
                            }
                        }
                        if first_event.get_or_insert_with(Instant::now).elapsed()
                            > Duration::from_millis(400)
                            || paths.len() > 4096
                        {
                            all = true;
                            break;
                        }
                        wait = Duration::from_millis(115);
                    }
                }
                let Some(ws) = weak.upgrade() else { return };
                let _gate = ws.mutations.read().unwrap();
                let before = ws.snapshot().generation;
                let media = paths.iter().any(|p| !files::is_article(p));
                let result = ws.scan(if all { None } else { Some(&paths) });
                let changed = result.as_ref().is_ok_and(|s| s.generation != before);
                if changed || first || media || result.is_err() {
                    publish(Notice {
                        session: ws.session.clone(),
                        media,
                        error: result.err(),
                    })
                }
                first = false;
            }
        });
    }
}

#[derive(Serialize, Clone)]
pub struct Notice {
    pub session: String,
    pub media: bool,
    pub error: Option<String>,
}
