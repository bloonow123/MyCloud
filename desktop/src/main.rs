#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod caption;
#[cfg(windows)]
mod fonts;
mod git;

use base64::{Engine, engine::general_purpose::STANDARD};
use mycloud::{
    files::{self, Document, Result, Save},
    library::{Listing, Workspace},
    markdown, organize, query, todos,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};
use tauri::{Emitter, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

#[derive(Default)]
struct Desktop(RwLock<Option<Arc<Workspace>>>);

impl Desktop {
    // Readers only pin the old session. Writes also hold a shared lease so a
    // workspace switch cannot retire their destination mid-operation.
    fn current(&self, session: &str) -> Result<Arc<Workspace>> {
        self.with(session, |ws| Ok(ws.clone()))
    }
    fn with<T>(&self, session: &str, f: impl FnOnce(&Arc<Workspace>) -> Result<T>) -> Result<T> {
        let active = self.0.read().unwrap();
        let ws = active
            .as_ref()
            .filter(|w| w.session == session)
            .ok_or("知识库已经切换")?;
        f(ws)
    }
    fn open(
        &self,
        window: &WebviewWindow,
        current: Option<&str>,
        folder: &Path,
    ) -> Result<Listing> {
        let (ws, rx) = Workspace::new(folder)?;
        let mut previous = self.0.write().unwrap();
        if previous.as_ref().map(|w| w.session.as_str()) != current {
            return Err("知识库已经切换".into());
        }
        let handle = window.clone();
        ws.watch(rx, move |notice| {
            let _ = handle.emit("library-changed", notice);
        });
        let listing = ws.listing();
        *previous = Some(ws);
        Ok(listing)
    }
}
fn folder(window: &WebviewWindow, title: &str) -> Result<Option<PathBuf>> {
    window
        .dialog()
        .file()
        .set_parent(window)
        .set_title(title)
        .blocking_pick_folder()
        .map(|p| p.into_path().map_err(|_| "请选择本机目录".to_string()))
        .transpose()
}
#[tauri::command(async)]
fn list_fonts() -> Result<Vec<String>> {
    #[cfg(windows)]
    {
        fonts::families()
    }
    #[cfg(not(windows))]
    {
        Ok(vec![])
    }
}
#[tauri::command(async)]
fn current_library(state: State<'_, Desktop>) -> Option<Listing> {
    state.0.read().unwrap().as_ref().map(|w| w.listing())
}
#[tauri::command(async)]
fn select_library(
    window: WebviewWindow,
    state: State<'_, Desktop>,
    current: Option<String>,
    name: Option<String>,
) -> Result<Option<Listing>> {
    if let Some(n) = &name {
        files::component(n)?;
        if files::hidden_dir(n) {
            return Err("请使用普通目录名".into());
        }
    }
    let Some(parent) = folder(
        &window,
        if name.is_some() {
            "选择新知识库的上级目录"
        } else {
            "打开普通 Markdown 目录"
        },
    )?
    else {
        return Ok(None);
    };
    let root = if let Some(n) = name {
        let dir = files::entry(&files::root(&parent)?, &n)?;
        std::fs::create_dir(&dir).map_err(|e| format!("无法新建目录：{e}"))?;
        dir
    } else {
        parent
    };
    state.open(&window, current.as_deref(), &root).map(Some)
}
#[tauri::command(async)]
fn clone_repository(
    window: WebviewWindow,
    state: State<'_, Desktop>,
    current: Option<String>,
    url: String,
    name: String,
) -> Result<Option<Listing>> {
    let Some(parent) = folder(&window, "选择克隆目标的上级目录")? else {
        return Ok(None);
    };
    let dir = git::clone_repository(&files::root(&parent)?, &url, &name)?;
    state.open(&window, current.as_deref(), &dir).map(Some)
}
#[tauri::command(async)]
fn article_changes(state: State<'_, Desktop>, session: String) -> Result<Vec<git::Change>> {
    let ws = state.current(&session)?;
    let _shared = ws.mutations.read().unwrap();
    git::article_changes(&ws.root)
}
#[tauri::command(async)]
fn git_operation(
    state: State<'_, Desktop>,
    session: String,
    request: git::GitRequest,
) -> Result<git::GitResult> {
    state.with(&session, |ws| {
        let _exclusive = ws.mutations.write().unwrap();
        git::execute(&ws.root, request)
    })
}
#[tauri::command(async)]
fn list_library(state: State<'_, Desktop>, session: String, rescan: bool) -> Result<Listing> {
    let ws = state.current(&session)?;
    if rescan {
        let _shared = ws.mutations.read().unwrap();
        ws.scan(None)?;
    }
    Ok(ws.listing())
}
#[tauri::command(async)]
fn read_article(state: State<'_, Desktop>, session: String, path: String) -> Result<Document> {
    let ws = state.current(&session)?;
    Document::read(&files::article(&ws.root, &path)?)
}
#[tauri::command(async)]
fn save_article(
    state: State<'_, Desktop>,
    session: String,
    path: String,
    version: String,
    text: String,
) -> Result<Save> {
    state.with(&session, |ws| {
        ws.edit(&path, || {
            let result = files::save(&files::article(&ws.root, &path)?, &version, &text)?;
            ws.change(&path);
            Ok(result)
        })
    })
}
#[tauri::command(async)]
fn restore_article(
    state: State<'_, Desktop>,
    session: String,
    path: String,
    text: String,
) -> Result<String> {
    state.with(&session, |ws| {
        ws.edit(&path, || {
            files::create(&files::article(&ws.root, &path)?, text.as_bytes())?;
            ws.change(&path);
            Ok(files::digest(text.as_bytes()))
        })
    })
}
#[tauri::command(async)]
fn organize_files(
    state: State<'_, Desktop>,
    session: String,
    request: organize::Action,
) -> Result<organize::Outcome> {
    state.with(&session, |ws| organize::perform(ws, request))
}
#[tauri::command(async)]
fn read_image(
    state: State<'_, Desktop>,
    session: String,
    path: String,
    url: String,
) -> Result<String> {
    let ws = state.current(&session)?;
    let (target, _) = markdown::resolve(&path, &url).ok_or("仅显示库内相对路径图片")?;
    files::data_url(&ws.root, &target)
}
#[tauri::command(async)]
fn write_image(
    state: State<'_, Desktop>,
    session: String,
    path: String,
    data: String,
) -> Result<String> {
    state.with(&session, |ws| {
        ws.edit(&path, || {
            let bytes = STANDARD.decode(data).map_err(|_| "图片数据无效")?;
            let target = files::insert_image(&ws.root, &path, &bytes)?;
            Ok(markdown::relative(&path, &target, None))
        })
    })
}
#[tauri::command(async)]
fn paste_markdown(
    state: State<'_, Desktop>,
    session: String,
    source: String,
    path: String,
    text: String,
) -> Result<String> {
    state.with(&session, |ws| {
        ws.edit(&path, || organize::paste(ws, &source, &path, &text))
    })
}
#[tauri::command(async)]
fn search_library(
    state: State<'_, Desktop>,
    session: String,
    query: String,
    scope: String,
    offset: usize,
) -> Result<query::Results> {
    query::search(&state.current(&session)?.snapshot(), &query, &scope, offset)
}
#[tauri::command(async)]
fn search_hits(
    state: State<'_, Desktop>,
    session: String,
    path: String,
    version: String,
    query: String,
    offset: usize,
) -> Result<Vec<query::Hit>> {
    query::hits(
        &state.current(&session)?.snapshot(),
        &path,
        &version,
        &query,
        offset,
    )
}
#[tauri::command(async)]
fn list_points(state: State<'_, Desktop>, session: String) -> Result<Vec<query::Point>> {
    query::points(&state.current(&session)?.snapshot())
}
#[tauri::command(async)]
fn backlinks(
    state: State<'_, Desktop>,
    session: String,
    path: String,
) -> Result<Vec<query::Occurrence>> {
    query::backlinks(&state.current(&session)?.snapshot(), &path)
}
#[tauri::command(async)]
fn diagnostics(state: State<'_, Desktop>, session: String) -> Result<Vec<query::Occurrence>> {
    let ws = state.current(&session)?;
    query::problems(&ws.snapshot(), &ws.root)
}
#[tauri::command(async)]
fn locate(
    state: State<'_, Desktop>,
    session: String,
    path: String,
    url: Option<String>,
    point: Option<String>,
) -> Result<query::Destination> {
    let c = state.current(&session)?.snapshot();
    if let Some(url) = url {
        return query::follow(&c, &path, &url);
    }
    let fragment = point.map(|name| format!("mycloud:{name}"));
    query::locate(&c, &path, fragment.as_deref()).map(query::Destination::Article)
}
#[tauri::command]
fn link_url(path: String, target: String, point: Option<String>) -> String {
    markdown::relative(
        &path,
        &target,
        point.map(|name| format!("mycloud:{name}")).as_deref(),
    )
}
#[tauri::command(async)]
fn read_todos(state: State<'_, Desktop>, session: String) -> Result<todos::Todos> {
    todos::read(&state.current(&session)?.root)
}
#[tauri::command(async)]
fn write_todos(
    state: State<'_, Desktop>,
    session: String,
    items: Vec<String>,
    version: Option<String>,
) -> Result<todos::Todos> {
    state.with(&session, |ws| {
        ws.edit(".mycloud/todos.json", || {
            todos::write(&ws.root, items, version)
        })
    })
}

// Only an explicit click can reach this command. Never shell-open arbitrary
// Markdown destinations (notably file: URIs or executable paths).
#[tauri::command(async)]
fn open_web(url: String) -> Result<()> {
    let uri = tauri::Url::parse(&url).map_err(|_| "网址无效")?;
    if !matches!(uri.scheme(), "https" | "http")
        || !uri.has_host()
        || !uri.username().is_empty()
        || uri.password().is_some()
    {
        return Err("仅允许打开不带凭据的 HTTP 或 HTTPS 网址".into());
    }
    #[cfg(windows)]
    {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let wide: Vec<_> = uri.as_str().encode_utf16().chain([0]).collect();
        // SAFETY: the URL has been parsed and re-serialized, and its UTF-16
        // buffer, including the terminator, outlives this synchronous call.
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                null(),
                wide.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
        if result as usize > 32 {
            return Ok(());
        }
    }
    Err("无法打开系统浏览器".into())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Desktop::default())
        .invoke_handler(tauri::generate_handler![
            #[cfg(windows)]
            caption::snap_button,
            list_fonts,
            current_library,
            select_library,
            clone_repository,
            article_changes,
            git_operation,
            list_library,
            read_article,
            save_article,
            restore_article,
            organize_files,
            read_image,
            write_image,
            paste_markdown,
            search_library,
            search_hits,
            list_points,
            backlinks,
            diagnostics,
            locate,
            link_url,
            open_web,
            read_todos,
            write_todos
        ])
        .run(tauri::generate_context!())
        .expect("无法启动 MyCloud 桌面窗口");
}
