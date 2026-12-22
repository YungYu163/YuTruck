//! 伴隨視窗的自訂外觀頁面後端：玩家自己的桌布與圖示集經 Windows 檔案
//! 選擇器加入、列出與移除。選擇器關閉且確有選擇時先發出 `customize-adding`
//! 事件，讓介面顯示處理中（大圖或壓縮檔的複製與檢查需要時間）；每次真正
//! 變更後遞增主機監看的計數，主機再通知駕駛室頁面。正在顯示的桌布或
//! 圖示集被移除時，外觀設定退回內建預設。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tauri::{AppHandle, Emitter, State, WebviewWindow};
use westplay_host::customize::{self, Added, Customizations};
use westplay_setup::pick;

use crate::SettingsStore;

/// 自訂素材資料夾，以及主機監看其變更的計數器。
pub struct Customize {
    pub dir: PathBuf,
    pub changed: Arc<AtomicU64>,
}

impl Customize {
    /// 通知主機素材已變更（計數加一，原子順序與原版一致）。
    fn bump_counter(&self) {
        self.changed.fetch_add(1, Ordering::AcqRel);
    }
}

/// 桌布可接受的圖片副檔名，供檔案選擇器過濾。
const WALLPAPER_EXTENSIONS: [&str; 7] = ["jpg", "jpeg", "png", "webp", "gif", "bmp", "svg"];

/// 列出玩家目前的桌布與圖示集。
#[tauri::command]
pub async fn customize_list(customize: State<'_, Customize>) -> Result<Customizations, String> {
    let dir = customize.dir.clone();
    offload(move || Ok(customize::list(&dir))).await
}

/// 加入桌布：`folder` 為真時選一個資料夾，否則選多張圖片（每張可連同
/// 另一種明暗版本的同名檔一併加入）。玩家取消時回 `None`。
#[tauri::command]
pub async fn add_wallpapers(
    window: WebviewWindow,
    folder: bool,
    title: String,
    kinds: String,
    customize: State<'_, Customize>,
) -> Result<Option<Added>, String> {
    let owner = window_owner(&window);
    let dir = customize.dir.clone();
    let added = offload(move || {
        let outcome = if folder {
            let Some(source) = pick::folder(owner, &title) else { return Ok(None) };
            announce_adding(&window);
            customize::add_wallpapers_from_folder(&dir, &source)
        } else {
            let files = pick::files(owner, &title, &kinds, &WALLPAPER_EXTENSIONS, true);
            if files.is_empty() {
                return Ok(None);
            }
            announce_adding(&window);
            customize::add_wallpapers(&dir, &files)
        };
        outcome.map(Some).map_err(|e| e.to_string())
    })
    .await?;
    Ok(finish_add(&customize, added))
}

/// 加入圖示集：`zip` 為真時選一個壓縮檔，否則選一個資料夾。
/// 玩家取消時回 `None`。
#[tauri::command]
pub async fn add_icon_set(
    window: WebviewWindow,
    zip: bool,
    title: String,
    kinds: String,
    customize: State<'_, Customize>,
) -> Result<Option<Added>, String> {
    let owner = window_owner(&window);
    let dir = customize.dir.clone();
    let added = offload(move || {
        let picked =
            if zip { pick::files(owner, &title, &kinds, &["zip"], false).pop() } else { pick::folder(owner, &title) };
        let Some(source) = picked else { return Ok(None) };
        announce_adding(&window);
        let outcome = if zip {
            customize::add_icon_set_from_zip(&dir, &source)
        } else {
            customize::add_icon_set_from_folder(&dir, &source)
        };
        outcome.map(Some).map_err(|e| e.to_string())
    })
    .await?;
    Ok(finish_add(&customize, added))
}

/// 移除一張桌布；若移除的正是顯示中那張，外觀設定退回內建桌布。
#[tauri::command]
pub async fn remove_wallpaper(
    id: String,
    customize: State<'_, Customize>,
    store: State<'_, SettingsStore>,
    app: AppHandle,
) -> Result<(), String> {
    let dir = customize.dir.clone();
    let target = id.clone();
    offload(move || customize::remove_wallpaper(&dir, &target).map_err(|e| e.to_string())).await?;
    customize.bump_counter();
    clear_look_reference(&store, &app, |look| {
        if look.wallpaper.as_deref() == Some(id.as_str()) {
            look.wallpaper = None;
        }
    })
}

/// 移除一套圖示集；若移除的正是顯示中那套，外觀設定退回內建圖示。
#[tauri::command]
pub async fn remove_icon_set(
    name: String,
    customize: State<'_, Customize>,
    store: State<'_, SettingsStore>,
    app: AppHandle,
) -> Result<(), String> {
    let dir = customize.dir.clone();
    let target = name.clone();
    offload(move || customize::remove_icon_set(&dir, &target).map_err(|e| e.to_string())).await?;
    customize.bump_counter();
    clear_look_reference(&store, &app, |look| {
        if look.icon_set.as_deref() == Some(name.as_str()) {
            look.icon_set = None;
        }
    })
}

/// 加入流程的收尾：確有新素材加入才通知主機，結果原樣交回介面。
fn finish_add(customize: &Customize, added: Option<Added>) -> Option<Added> {
    if added.as_ref().is_some_and(|added| !added.added.is_empty()) {
        customize.bump_counter();
    }
    added
}

/// 選擇器已關閉、開始複製與檢查前，通知介面顯示處理中狀態。
fn announce_adding(window: &WebviewWindow) {
    let _ = window.emit("customize-adding", ());
}

/// 套用外觀設定的修改：有實際變化才存檔、更新共享設定並廣播，
/// 步驟與 `update_settings` 命令一致；無變化則什麼都不做。
fn clear_look_reference(
    store: &SettingsStore,
    app: &AppHandle,
    change: impl FnOnce(&mut westplay_host::settings::LookSettings),
) -> Result<(), String> {
    let mut settings = store.shared.get();
    let before = settings.look.clone();
    change(&mut settings.look);
    if settings.look == before {
        return Ok(());
    }
    store.file.save(&settings).map_err(|e| format!("Couldn't save the settings: {e}"))?;
    store.shared.set(settings.clone());
    let _ = app.emit("settings-changed", &settings);
    Ok(())
}

/// 檔案選擇器所需的擁有者視窗代碼；取不到時以 0 表示無擁有者。
fn window_owner(window: &WebviewWindow) -> isize {
    window.hwnd().map(|hwnd| hwnd.0 as isize).unwrap_or(0)
}

/// 把阻塞工作（選擇器、檔案、圖片解碼）移到非同步執行緒之外執行。
async fn offload<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| e.to_string())?
}
