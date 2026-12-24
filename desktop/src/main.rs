#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod archive;
mod discovery;
mod files;
#[cfg(windows)]
mod fonts;
mod markdown_export;
mod organize;
mod points;
mod references;
mod station;
mod store;
mod transfer;
mod tree;
mod vault;
mod workspace;

use files::Checked;
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
};
use store::{Failure, Note, Page, Receipt, Save};
use tauri::{State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tree::{Change, TreeReceipt};
use workspace::Workspace;

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum Action {
    Open,
    Create,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Library {
    id: String,
    name: String,
    pages: Vec<Page>,
    tree_version: i64,
}

fn describe(ws: &Workspace) -> Checked<Library> {
    Ok(Library {
        id: ws.id.clone(),
        name: ws
            .root
            .file_name()
            .ok_or("目录名无效")?
            .to_string_lossy()
            .into_owned(),
        pages: ws.pages()?,
        tree_version: ws.tree_version()?,
    })
}

#[derive(Default)]
struct Desktop(Mutex<Option<Workspace>>);

impl Desktop {
    fn active(&self) -> Checked<MutexGuard<'_, Option<Workspace>>> {
        self.0
            .lock()
            .map_err(|_| "本机工作区异常，请重新启动".into())
    }

    fn select(&self, current: Option<&str>, action: Action, folder: &Path) -> Checked<Library> {
        let mut active = self.active()?;
        if active.as_ref().map(|w| w.id.as_str()) != current {
            return Err("工作区已切换，请重新加载".into());
        }
        // Keep the old lock and editor valid until the candidate has recovered
        // and passed the complete library checks.
        let candidate = match action {
            Action::Open => Workspace::open(folder, current)?,
            Action::Create => Workspace::create(folder)?,
        };
        let info = describe(&candidate)?;
        *active = Some(candidate);
        Ok(info)
    }
}

#[tauri::command(async)]
fn list_fonts() -> Result<Vec<String>, String> {
    #[cfg(windows)]
    {
        fonts::families()
    }
    #[cfg(not(windows))]
    Err("当前系统不支持读取字体列表".into())
}

#[tauri::command(async)]
fn current_library(state: State<'_, Desktop>) -> Result<Option<Library>, String> {
    state
        .active()
        .and_then(|mut guard| {
            let Some(ws) = guard.as_mut() else {
                return Ok(None);
            };
            // A WebView reload can interrupt a tree command without closing the library.
            ws.recover()?;
            describe(ws).map(Some)
        })
        .map_err(store::describe)
}

#[tauri::command(async)]
fn select_library(
    window: WebviewWindow,
    state: State<'_, Desktop>,
    current: Option<String>,
    action: Action,
) -> Result<Option<Library>, String> {
    let title = match action {
        Action::Open => "打开本地知识库",
        Action::Create => "选择空文件夹以新建知识库",
    };
    // No filesystem path or general filesystem permission crosses the IPC boundary.
    let Some(selection) = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(title)
        .blocking_pick_folder()
    else {
        return Ok(None);
    };
    let root = selection.into_path().map_err(|_| "请选择本机目录")?;
    state
        .select(current.as_deref(), action, &root)
        .map(Some)
        .map_err(store::describe)
}

#[tauri::command(async)]
fn knowledge(
    state: State<'_, Desktop>,
    library: String,
    op: String,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    dispatch_knowledge(&state, &library, &op, &args).map_err(store::describe)
}

fn dispatch_knowledge(
    state: &Desktop,
    library: &str,
    op: &str,
    args: &serde_json::Value,
) -> Checked<serde_json::Value> {
    let mut guard = state.active()?;
    let ws = guard
        .as_mut()
        .filter(|ws| ws.id == library)
        .ok_or("知识库已切换")?;
    // A lost point receipt may leave the previous connection unusable.
    // Its lookup reconnects before recovery, just like note and tree lookups.
    if op != "points.lookup" {
        ws.recover()?;
    }
    let mut result = match op {
        "visit" | "recent" => discovery::visit(ws, op, args),
        "search" | "rebuild" => {
            if op == "rebuild" {
                let tx = ws.db.transaction().map_err(|_| "无法准备重建")?;
                references::rebuild(&tx)?;
                tx.commit().map_err(|_| "未能确认反链重建结果")?;
            }
            let index = ws.index.clone();
            drop(guard);
            discovery::search(state, library, index, op, args)
        }
        "targets" | "anchors" | "preview" | "detach" | "image" | "backlinks" => {
            references::query(ws, op, args)
        }
        name if name.starts_with("points.") => points::query(ws, op, args),
        name if name.starts_with("organize.") => organize::query(ws, op, args),
        _ => return Err("未知的知识库操作".into()),
    }?;
    result["library"] = library.into();
    Ok(result)
}

#[tauri::command(async)]
fn read_tree(state: State<'_, Desktop>, library: String) -> Result<TreeSnapshot, String> {
    let mut guard = state.active().map_err(store::describe)?;
    let ws = guard
        .as_mut()
        .filter(|w| w.id == library)
        .ok_or("知识库已切换")?;
    ws.recover().map_err(store::describe)?;
    Ok(TreeSnapshot {
        library,
        tree_version: ws.tree_version().map_err(store::describe)?,
        notes: ws.pages().map_err(store::describe)?,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TreeSnapshot {
    library: String,
    tree_version: i64,
    notes: Vec<Page>,
}

#[tauri::command(async)]
fn change_tree(state: State<'_, Desktop>, request: Change) -> Result<TreeReceipt, Failure> {
    let mut guard = state.active().map_err(|_| Failure::unknown())?;
    let ws = guard
        .as_mut()
        .ok_or_else(|| Failure::rejected("未打开知识库".into()))?;
    ws.change_tree(request)
}

#[tauri::command(async)]
fn lookup_tree(state: State<'_, Desktop>, request: Change) -> Result<Option<TreeReceipt>, String> {
    let mut guard = state.active().map_err(store::describe)?;
    let ws = guard.as_mut().ok_or("未打开知识库")?;
    ws.lookup_tree(&request).map_err(store::describe)
}

#[tauri::command(async)]
fn read_note(state: State<'_, Desktop>, library: String, id: String) -> Result<Note, String> {
    let mut active = state.active().map_err(store::describe)?;
    let ws = active
        .as_mut()
        .filter(|w| w.id == library)
        .ok_or("知识库已切换")?;
    ws.read(&id).map_err(store::describe)
}

#[tauri::command(async)]
fn save_note(state: State<'_, Desktop>, request: Save) -> Result<Receipt, Failure> {
    let mut active = state.active().map_err(|_| Failure::unknown())?;
    let ws = active
        .as_mut()
        .ok_or_else(|| Failure::rejected("未打开知识库".into()))?;
    ws.save(request)
}

#[tauri::command(async)]
fn lookup_save(state: State<'_, Desktop>, request: Save) -> Result<store::SaveLookup, String> {
    let mut active = state.active().map_err(store::describe)?;
    let ws = active.as_mut().ok_or("未打开知识库")?;
    ws.lookup(&request).map_err(store::describe)
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Desktop::default())
        .manage(vault::Service::default())
        .invoke_handler(tauri::generate_handler![
            list_fonts,
            current_library,
            vault::vault,
            knowledge,
            select_library,
            read_tree,
            change_tree,
            lookup_tree,
            read_note,
            save_note,
            lookup_save
        ])
        .run(tauri::generate_context!())
        .expect("无法启动 MyCloud 桌面窗口");
}
