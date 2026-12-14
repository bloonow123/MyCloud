#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod store;

use std::sync::Mutex;
use store::{Asset, Note, Store};
use tauri::{Manager, State};

struct Library(Mutex<Result<Store, String>>);

impl Library {
    fn with_store(
        &self,
        operation: impl FnOnce(&mut Store) -> Result<Note, String>,
    ) -> Result<Note, String> {
        let mut guard = self.0.lock().map_err(|_| "工作区发生异常，请重新启动")?;
        let store = guard.as_mut().map_err(|message| message.clone())?;
        operation(store)
    }
}

#[tauri::command(async)]
fn read_note(library: State<'_, Library>, id: String) -> Result<Note, String> {
    library.with_store(|store| store.read(&id))
}

#[tauri::command(async)]
fn save_note(
    library: State<'_, Library>,
    id: String,
    base: i64,
    text: String,
    assets: Vec<Asset>,
) -> Result<Note, String> {
    library.with_store(|store| store.save(&id, base, &text, assets))
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let root = app.path().app_local_data_dir()?.join("samples");
            app.manage(Library(Mutex::new(Store::open(&root))));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![read_note, save_note])
        .run(tauri::generate_context!())
        .expect("无法启动 MyCloud 桌面窗口");
}
