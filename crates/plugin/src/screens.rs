//! 駕駛室畫面接管：把應用程式的畫面填入遊戲自己的螢幕紋理。
//!
//! 原理分工很簡單。螢幕模組（由玩家的遊戲建置）替每個版面在遊戲的 GPS 介面腳本上
//! 疊一張全幅圖片，圖片背後就是該版面的螢幕紋理（B8G8R8A8 sRGB、單層 mip），
//! 放在腳本「螢幕開啟」群組的最上層。遊戲照常以自己的渲染目標池、後處理、翻轉與
//! mip 生成去畫它，電源開關亦由車輛電氣系統決定；我們不碰遊戲的渲染目標，
//! 只負責在遊戲綁定該紋理繪製之前，把最新一幀應用畫面抄進去。
//!
//! 版面靠尺寸辨認：每個版面（清單見 `crates/shared/screen_layouts.txt`）的紋理寬度
//! 固定為 `SCREEN_WIDTH`，高度是 `SCREEN_HEIGHT` 加上版面索引，所以高度本身就
//! 說明遊戲正在畫哪一種螢幕。這個判斷會發布給應用程式，讓它選對螢幕設定檔。
//! 應用幀只有 `SCREEN_WIDTH` x `SCREEN_HEIGHT`，紋理多出的列以幀的底列重複填滿。
//!
//! 平板是例外：它是遊戲 3D 場景中的一個模型，螢幕直接顯示其版面的紋理，
//! 不經任何螢幕渲染目標。因此每個螢幕紋理的檢視（view）建立時都會被記住
//! （見 `on_view_created`），之後無論遊戲綁到哪個目標，只要綁定的檢視地址
//! 對得上就刷新——平板只靠這條路，車輛自身螢幕亦然。當功能關閉、應用未運行，
//! 或當前車輛在該螢幕上不受支援時，紋理填入全透明，讓遊戲原本的畫面透出來。

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

use westplay_shared::{
    CAB_MARK_HEIGHT, CAB_MARK_WIDTH, PARKING_MARK_HEIGHT, PARKING_MARK_WIDTH, SCREEN_HEIGHT, SCREEN_WIDTH,
    ScreenLayout, TABLET, TRUCK_SUPPORTED, TRUCK_UNSUPPORTED, screen_layout_for_texture, screen_layouts,
    screen_supported,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_IMMUTABLE, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Resource,
    ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC,
};
use windows::core::Interface;

use crate::frame::FrameSource;
use crate::{bridge, log};

// ---------------------------------------------------------------------------
// 常數
// ---------------------------------------------------------------------------

/// 螢幕紋理連續這麼多幀沒被遊戲繪製便釋放。換車時遊戲會重新載入紋理，
/// 而我們持有引用，不清理的話舊紋理會一直累積。
const UNUSED_RELEASE_FRAMES: u64 = 600;

/// 已顯示版本欄位取此值，代表紋理內目前是全透明像素。
const TRANSPARENT_VERSION: u64 = u64::MAX;

/// 駕駛室已繪製、電氣開啟、卻一直沒有任何已知版面螢幕出現時，
/// 要等這麼多幀才判定此車不受支援（螢幕通常在電氣開啟後一兩幀內出現）。
const NO_SCREEN_GRACE_FRAMES: u64 = 120;

/// 一塊受支援螢幕在多少幀內被畫過，仍算「最近畫過」：
/// 另一塊螢幕被畫時，車輛仍視為受支援。
const SUPPORTED_RECENT_WINDOW: u64 = 30;

/// 同時記住的螢幕紋理檢視上限（一般一張紋理只有一個檢視，
/// 遊戲通常只為每張紋理建立一次）。
const MAX_KEPT_VIEWS: usize = 8;

// ---------------------------------------------------------------------------
// 跨執行緒狀態（原子旗標）
//
// 繪製執行緒上的 hook 與其他執行緒（遙測、互動鍵）共用這些旗標，
// 故全部以原子型別存放；每處讀寫的 Ordering 沿用原有語意，不可隨意改動。
// ---------------------------------------------------------------------------

/// 當前綁定的渲染目標是否像螢幕介面目標（值得檢查隨後綁定的紋理）。
static TARGET_LOOKS_LIKE_SCREEN: AtomicBool = AtomicBool::new(false);
/// 目前遊戲幀號，由 `on_frame` 推進。
static CURRENT_FRAME: AtomicU64 = AtomicU64::new(0);
/// 遊戲正在畫的螢幕，在玩家所在車輛上是否屬於我們：原廠 GPS 螢幕被多款
/// 不受支援的車輛共用，故不能只看版面。未畫過任何螢幕前為 false。
static TRUCK_HAS_OUR_SCREEN: AtomicBool = AtomicBool::new(false);
/// 我們在當前車輛的螢幕最近一次被畫的幀（0：換車後未畫過）。平板與車輛
/// 自身螢幕並排繪製，後者在此車可能不屬於我們；車輛是否受支援看兩者
/// 任何一塊最近有沒有被畫，而非最後畫的是哪一塊。
static LAST_SUPPORTED_FRAME: AtomicU64 = AtomicU64::new(0);
/// 日誌是否已說過此車螢幕不屬於我們（每輛車只說一次，換車時重置）。
static UNSUPPORTED_LOGGED: AtomicBool = AtomicBool::new(false);
/// 日誌是否已說過駕駛室標記在此車被畫（每輛車只說一次，換車時重置）：
/// 藉此知道相機系統在此車是否以標記為準，而非以平板為準
/// （平板是儀表板擺設的掛件，在駕駛室外亦會被畫）。
static CAB_MARK_LOGGED: AtomicBool = AtomicBool::new(false);
/// 平板在此車是否保持空白（見 `westplay_shared::tablet_apart_file`：
/// 2026-10-26 擁有者決定，任何車輛套裝都可掛平板，但在不該顯示的車輛上
/// 要藏起），隨換車更新。
static TABLET_KEPT_BLANK: AtomicBool = AtomicBool::new(false);
/// 換車以來，車輛自身螢幕（非平板）是否已顯示過我們的畫面：
/// 若已顯示，平板在此車保持空白（2026-10-27 擁有者決定）。兩塊同時顯示時，
/// 頁面會每幀在兩種版面之間來回排版（一名玩家的 Scania S 自身螢幕加平板：
/// 每秒 85 次，頁面變慢甚至凍結）。
static OWN_SCREEN_SHOWN: AtomicBool = AtomicBool::new(false);
/// 換車以來被畫過的車輛自身螢幕是否屬於巴士（見 `westplay_shared::bus_layout`）：
/// 在巴士上，平板一被畫便接管我們的畫面（2026-11-13 擁有者決定：
/// 玩家覺得巴士自身螢幕太小）。
static OWN_SCREEN_IS_BUS: AtomicBool = AtomicBool::new(false);
/// 平板是否已在此巴士接管：由那時起直至換車，巴士自身螢幕交還遊戲
/// （狀態要保持住，否則視線離開平板便會把畫面交回巴士螢幕，
/// 頁面又在兩種版面之間來回排版）。
static TABLET_TOOK_OVER_BUS: AtomicBool = AtomicBool::new(false);
/// 換車以來，任何已知版面的螢幕（不論是否屬於我們）最近一次被畫的幀
/// （0：未畫過）。
static LAST_ANY_LAYOUT_FRAME: AtomicU64 = AtomicU64::new(0);
/// 駕駛室開始在電氣開啟下被繪製、卻沒有這類螢幕的幀（0：不是這情況）。
static CAB_NO_SCREEN_SINCE: AtomicU64 = AtomicU64::new(0);

/// 已記住檢視的地址（0：空槽），與遊戲綁定的每個檢視逐一比對：
/// 一幀有數千次綁定，比對不能呼叫檢視本身的任何方法。
static KEPT_VIEW_ADDRS: [AtomicUsize; MAX_KEPT_VIEWS] = [const { AtomicUsize::new(0) }; MAX_KEPT_VIEWS];

/// 最近一次設定的渲染目標（寬、高、格式打包成一個數；0：無），供日誌使用。
static LAST_TARGET_SIGNATURE: AtomicU64 = AtomicU64::new(0);
/// 日誌是否已說過車輛螢幕被畫進我們不檢查的目標（每輛車只說一次，換車時重置）。
static OTHER_TARGET_LOGGED: AtomicBool = AtomicBool::new(false);

// ---------------------------------------------------------------------------
// 紋理簿記（互斥鎖保護）
// ---------------------------------------------------------------------------

/// 一張已載入的螢幕紋理實例。
struct TrackedScreen {
    handle: ID3D11Texture2D,
    pixel_height: u32,
    /// 最近抄入的應用幀版本、`TRANSPARENT_VERSION`，或 0（模組的初始內容）。
    shown_version: u64,
    last_drawn_frame: u64,
}

#[derive(Default)]
struct ScreenStore {
    tracked: Vec<TrackedScreen>,
    frame_feed: FrameSource,
    /// 功能關閉時抄入的全零紋理，高度與最高的螢幕紋理相同。
    blank_texture: Option<ID3D11Texture2D>,
    /// `frame_feed` 與 `blank_texture` 所屬裝置的地址（未有任何裝置前為 0）。
    device_addr: usize,
}

impl ScreenStore {
    /// 把 `device_addr` 設為本簿記的紋理所屬裝置：若遊戲換了新裝置
    /// （它重建了裝置），舊裝置的紋理全部放掉，之後在新裝置上重建
    /// （跨裝置抄紋理是未定義行為）。持有舊紋理會令舊裝置保持存活，
    /// 其地址在此期間不會被新裝置重用。回傳裝置是否改變。
    fn switch_device_if_needed(&mut self, device_addr: usize) -> bool {
        if self.device_addr == device_addr {
            return false;
        }
        self.device_addr = device_addr;
        self.frame_feed = FrameSource::default();
        self.blank_texture = None;
        true
    }
}

struct GuardedStore(ScreenStore);
// SAFETY: 其 COM 指標只在遊戲的繪製執行緒上使用，且只經它所在的互斥鎖存取。
unsafe impl Send for GuardedStore {}

static STORE: LazyLock<Mutex<GuardedStore>> = LazyLock::new(|| Mutex::new(GuardedStore(ScreenStore::default())));

fn lock_store() -> std::sync::MutexGuard<'static, GuardedStore> {
    STORE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 一個被記住的螢幕紋理檢視：持有我們自己的引用（地址在記住期間不會
/// 被其他物件重用），連同其紋理、高度與版面索引。
struct RememberedView {
    srv: ID3D11ShaderResourceView,
    handle: ID3D11Texture2D,
    pixel_height: u32,
    layout_index: usize,
}

struct RememberedViews(Vec<RememberedView>);
// SAFETY: 與 `GuardedStore` 相同：只在遊戲的繪製執行緒上、經互斥鎖使用。
unsafe impl Send for RememberedViews {}

static REMEMBERED: LazyLock<Mutex<RememberedViews>> =
    LazyLock::new(|| Mutex::new(RememberedViews(Vec::new())));

fn lock_remembered() -> std::sync::MutexGuard<'static, RememberedViews> {
    REMEMBERED.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// 純判斷輔助（不碰全域狀態，方便單元測試）
// ---------------------------------------------------------------------------

/// 把渲染目標的寬、高、格式打包成一個數，供 `LAST_TARGET_SIGNATURE` 存放。
fn pack_target_signature(desc: &D3D11_TEXTURE2D_DESC) -> u64 {
    (desc.Width as u64 & 0xffff) << 32 | (desc.Height as u64 & 0xffff) << 16 | (desc.Format.0 as u64 & 0xffff)
}

/// 判斷一塊螢幕在此刻應否顯示我們的畫面所需的全部輸入。
struct VisibilityInputs {
    is_tablet: bool,
    layout_supported: bool,
    tablet_kept_blank: bool,
    own_screen_shown: bool,
    is_bus: bool,
    tablet_took_over: bool,
}

/// 一塊螢幕是否在此顯示我們的畫面：版面須在此車受支援；平板在被要求
/// 保持空白的車輛上不顯示，車輛自身螢幕已顯示過時亦不顯示，
/// 但巴士例外（平板照樣接管）；巴士自身螢幕在平板接管後不再顯示。
fn decide_shows_here(inputs: VisibilityInputs) -> bool {
    if inputs.is_tablet {
        inputs.layout_supported && !inputs.tablet_kept_blank && (!inputs.own_screen_shown || inputs.is_bus)
    } else {
        inputs.layout_supported && !(inputs.is_bus && inputs.tablet_took_over)
    }
}

/// 一塊屬於我們的螢幕最近一次在 `drawn_frame` 被畫（0：換車後未畫過），
/// 在 `frame` 是否仍算最近畫過。
fn was_drawn_recently(drawn_frame: u64, frame: u64) -> bool {
    drawn_frame != 0 && frame.saturating_sub(drawn_frame) <= SUPPORTED_RECENT_WINDOW
}

/// 紋理描述是否符合模組圖片的基本形狀：單層 mip、單張陣列、指定格式。
fn has_mod_image_shape(desc: &D3D11_TEXTURE2D_DESC) -> bool {
    desc.MipLevels == 1 && desc.ArraySize == 1 && desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
}

/// 若紋理是遊戲由模組載入的螢幕紋理，回傳其版面索引。
fn layout_index_for_texture(desc: &D3D11_TEXTURE2D_DESC) -> Option<usize> {
    if !has_mod_image_shape(desc) {
        return None;
    }
    screen_layout_for_texture(desc.Width, desc.Height)
}

/// 紋理是否為指定尺寸的標記圖（模組檔案格式、尺寸吻合）。
fn is_mark_texture(desc: &D3D11_TEXTURE2D_DESC, width: u32, height: u32) -> bool {
    has_mod_image_shape(desc) && desc.Width == width && desc.Height == height
}

/// 紋理是否為駕駛室標記（尺寸見 `westplay_shared::CAB_MARK_WIDTH`）。
fn is_cab_mark_texture(desc: &D3D11_TEXTURE2D_DESC) -> bool {
    is_mark_texture(desc, CAB_MARK_WIDTH, CAB_MARK_HEIGHT)
}

/// 紋理是否為泊車相機標記（尺寸見 `westplay_shared::PARKING_MARK_WIDTH`）。
fn is_parking_mark_texture(desc: &D3D11_TEXTURE2D_DESC) -> bool {
    is_mark_texture(desc, PARKING_MARK_WIDTH, PARKING_MARK_HEIGHT)
}

/// 螢幕介面目標的特徵：小型、單取樣、RGBA8，且可同時作渲染目標與取樣來源。
fn looks_like_screen_target(desc: &D3D11_TEXTURE2D_DESC) -> bool {
    let rt_and_srv = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
    desc.BindFlags & rt_and_srv == rt_and_srv
        && desc.ArraySize == 1
        && desc.SampleDesc.Count == 1
        && desc.Width <= 2048
        && desc.Height <= 2048
        && (desc.Format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB || desc.Format == DXGI_FORMAT_R8G8B8A8_UNORM)
}

/// 綁定中的紋理屬於哪一類，決定隨後如何處理。
enum BoundTextureKind {
    CabMark,
    ParkingMark,
    Screen(usize),
    Other,
}

/// 分類一張綁定中的紋理：駕駛室標記、泊車標記、螢幕紋理（附版面索引），
/// 或其他。檢查次序與原有流程一致：先標記、後螢幕。
fn classify_bound_texture(desc: &D3D11_TEXTURE2D_DESC) -> BoundTextureKind {
    if is_cab_mark_texture(desc) {
        BoundTextureKind::CabMark
    } else if is_parking_mark_texture(desc) {
        BoundTextureKind::ParkingMark
    } else if let Some(layout) = layout_index_for_texture(desc) {
        BoundTextureKind::Screen(layout)
    } else {
        BoundTextureKind::Other
    }
}

// ---------------------------------------------------------------------------
// 對外入口：車輛狀態
// ---------------------------------------------------------------------------

/// 車輛螢幕是否為我們顯示的螢幕（見 `TRUCK_HAS_OUR_SCREEN`）。
pub fn on_supported_truck() -> bool {
    TRUCK_HAS_OUR_SCREEN.load(Ordering::Acquire)
}

/// 讀取平板在此車是否須保持空白：名單由設定程式寫在模組旁邊
/// （沒有檔案即沒有名單）。
fn read_tablet_kept_blank(id: &str) -> bool {
    let file = westplay_shared::tablet_apart_file(crate::game_id());
    let path = crate::log::log_dir().parent().map(|dir| dir.join(file));
    let marks =
        path.and_then(|path| std::fs::read_to_string(path).ok()).map(|text| westplay_shared::read_marks(&text));
    marks.is_some_and(|marks| westplay_shared::vehicle_marked(id, &marks))
}

/// 重置每輛車一次的旗標與幀記錄，並通知應用程式支援狀態待重新確認。
fn reset_per_truck_state() {
    LAST_SUPPORTED_FRAME.store(0, Ordering::Release);
    UNSUPPORTED_LOGGED.store(false, Ordering::Release);
    CAB_MARK_LOGGED.store(false, Ordering::Release);
    OTHER_TARGET_LOGGED.store(false, Ordering::Release);
    LAST_ANY_LAYOUT_FRAME.store(0, Ordering::Release);
    CAB_NO_SCREEN_SINCE.store(0, Ordering::Release);
    if let Some(bridge) = bridge::get() {
        bridge.plugin.truck_supported.store(0, Ordering::Release);
    }
}

/// 玩家換了另一輛車（或遊戲再次告知同一輛車）：我們是否在其螢幕上，
/// 要等遊戲在新車畫出一塊屬於我們的螢幕才重新得知。在此之前，按住
/// 互動鍵不應從遊戲取走任何東西（一名玩家的記錄，2026-10-21：
/// 由 DAF 2021 換到 Mercedes Actros 後，按鍵仍取走滑鼠）。
pub fn truck_changed(id: &str) {
    // 平板保持空白的車輛名單，以設定程式最後寫在模組旁邊的為準（沒有檔案即沒有）。
    // 車輛 id 為空時（遊戲偶爾會在玩家仍坐在原車時這樣告知，例如 TruckersMP 下，
    // 2026-10-26），保持原狀不動。
    if !id.is_empty() {
        let blank = read_tablet_kept_blank(id);
        if blank && !TABLET_KEPT_BLANK.load(Ordering::Acquire) {
            log!("tablet: kept blank in this truck");
        }
        TABLET_KEPT_BLANK.store(blank, Ordering::Release);
        // 另一輛車：自身螢幕未見顯示我們的畫面、未知是否巴士、平板未接管。
        OWN_SCREEN_SHOWN.store(false, Ordering::Release);
        OWN_SCREEN_IS_BUS.store(false, Ordering::Release);
        TABLET_TOOK_OVER_BUS.store(false, Ordering::Release);
    }
    reset_per_truck_state();
    if TRUCK_HAS_OUR_SCREEN.swap(false, Ordering::AcqRel) {
        log!("screen: another truck, YestPlay's screen not seen in it yet");
    }
}

// ---------------------------------------------------------------------------
// 對外入口：繪製 hook
// ---------------------------------------------------------------------------

/// 在 `OMSetRenderTargets*` 開始時呼叫：記下目標是否像螢幕介面目標，
/// 供隨後的綁定檢查決定是否值得逐一檢查紋理。
///
/// # Safety
/// 由 `OMSetRenderTargets*` 的 hook 以遊戲的引數、在其繪製執行緒上呼叫。
pub unsafe fn on_set_render_targets(count: u32, views: *const *mut c_void) {
    // SAFETY: 遊戲傳給 `OMSetRenderTargets` 的引數（呼叫方的合約）。
    unsafe {
        let target = read_first_target_desc(count, views);
        let candidate = target.as_ref().is_some_and(looks_like_screen_target);
        TARGET_LOOKS_LIKE_SCREEN.store(candidate, Ordering::Relaxed);
        LAST_TARGET_SIGNATURE.store(target.as_ref().map_or(0, pack_target_signature), Ordering::Relaxed);
    }
}

/// 在 `PSSetShaderResources` 開始時、紋理綁定之前呼叫。
/// 若遊戲即將繪製螢幕紋理，先把最新一幀應用畫面填進去。
///
/// # Safety
/// 由 `PSSetShaderResources` 的 hook 以遊戲的引數、在其繪製執行緒上呼叫。
pub unsafe fn on_set_shader_resources(context: *mut c_void, count: u32, views: *const *mut c_void) {
    // SAFETY: 遊戲傳給 `PSSetShaderResources` 的引數（呼叫方的合約）：
    // `count` 個檢視（已檢查數量合理），每個都是存活的檢視或空指標，
    // 連同其存活的裝置內容。
    unsafe {
        if views.is_null() || count == 0 || count > 128 {
            return;
        }
        let views = std::slice::from_raw_parts(views, count as usize);
        if KEPT_VIEW_ADDRS.iter().any(|address| address.load(Ordering::Relaxed) != 0) {
            refresh_remembered(context, views);
        }
        if !TARGET_LOOKS_LIKE_SCREEN.load(Ordering::Relaxed) {
            return;
        }
        for view in views {
            // 已記住檢視的紋理已按地址刷新，不論目標是甚麼。
            if is_remembered_view(*view) {
                continue;
            }
            let Some(view) = ID3D11ShaderResourceView::from_raw_borrowed(view) else { continue };
            let Ok(resource) = view.GetResource() else { continue };
            let Ok(texture) = resource.cast::<ID3D11Texture2D>() else { continue };
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            match classify_bound_texture(&desc) {
                BoundTextureKind::CabMark => note_cab_mark(),
                BoundTextureKind::ParkingMark => note_parking_mark(),
                BoundTextureKind::Screen(layout) => {
                    if let Some(context) = ID3D11DeviceContext::from_raw_borrowed(&context) {
                        refresh_one_screen(context, texture, desc.Height, layout);
                    }
                }
                BoundTextureKind::Other => {}
            }
        }
    }
}

/// 遊戲為 `resource` 建立了檢視 `view`：若它是螢幕紋理（平板的或車輛
/// 螢幕的），便記住它，之後無論遊戲綁到哪裡都以地址認出。平板在 3D
/// 場景中繪製，永遠不進螢幕目標。車輛螢幕會進螢幕目標，但似乎不總是
/// 進 `looks_like_screen_target` 認可的那種：一名玩家的記錄
/// （2026-10-27，TruckersMP 下的 Scania S，1920 x 1080 遊戲配
/// 2880 x 2160 的自家目標）顯示，遊戲由選單重跑後它有 14 分鐘沒被刷新、
/// 凍結在最後一幅畫面，而旁邊儀表板的標記一直被看見；
/// `refresh_remembered` 會在這種情況說出目標。
///
/// # Safety
/// 由 `CreateShaderResourceView` 的 hook 呼叫，`resource` 是遊戲給的資源，
/// `view` 是裝置剛為它建立的存活檢視。
pub unsafe fn on_view_created(resource: *mut c_void, view: *mut c_void) {
    // SAFETY: 遊戲自己的資源與裝置剛為它建立的檢視（呼叫方的合約），
    // 兩者在本次呼叫內都存活；記住的是我們自己的一份引用。
    unsafe {
        let Some(resource) = ID3D11Resource::from_raw_borrowed(&resource) else { return };
        let Ok(texture) = resource.cast::<ID3D11Texture2D>() else { return };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        let Some(layout) = layout_index_for_texture(&desc) else { return };
        let Some(view) = ID3D11ShaderResourceView::from_raw_borrowed(&view) else { return };
        let id = screen_layouts()[layout].id;
        let mut remembered = lock_remembered();
        let Some(slot) = KEPT_VIEW_ADDRS.iter().find(|address| address.load(Ordering::Acquire) == 0) else {
            log!("screen: more than {} views of screen textures at once, {id}'s not kept", MAX_KEPT_VIEWS);
            return;
        };
        remembered.0.push(RememberedView {
            srv: view.clone(),
            handle: texture,
            pixel_height: desc.Height,
            layout_index: layout,
        });
        slot.store(view.as_raw() as usize, Ordering::Release);
        if id == TABLET {
            log!("tablet: its screen texture's view made ({} kept)", remembered.0.len());
        } else {
            log!("screen: {id}'s texture view made ({} kept)", remembered.0.len());
        }
    }
}

/// `view`（遊戲綁定的地址）是否為已記住的檢視之一。
fn is_remembered_view(view: *mut c_void) -> bool {
    !view.is_null() && KEPT_VIEW_ADDRS.iter().any(|address| address.load(Ordering::Relaxed) == view as usize)
}

/// 刷新每一張其已記住檢視在 `views` 之中的螢幕紋理
/// （`views` 是遊戲即將綁定的檢視）。
///
/// # Safety
/// 與 `on_set_shader_resources` 相同：遊戲的存活裝置內容與其檢視地址。
unsafe fn refresh_remembered(context: *mut c_void, views: &[*mut c_void]) {
    // SAFETY: 檢視只以地址比對；被刷新的紋理是我們持有的，
    // 在遊戲的存活裝置內容上操作（呼叫方的合約）。
    unsafe {
        for &bound in views.iter().filter(|view| is_remembered_view(**view)) {
            let found = lock_remembered()
                .0
                .iter()
                .find(|kept| kept.srv.as_raw() == bound)
                .map(|kept| (kept.handle.clone(), kept.pixel_height, kept.layout_index));
            let Some((texture, height, layout)) = found else { continue };
            // 車輛螢幕被畫進先前不檢查的目標：每輛車說一次，連同目標尺寸。
            if layout != westplay_shared::tablet_layout()
                && !TARGET_LOOKS_LIKE_SCREEN.load(Ordering::Relaxed)
                && !OTHER_TARGET_LOGGED.swap(true, Ordering::AcqRel)
            {
                let target = LAST_TARGET_SIGNATURE.load(Ordering::Relaxed);
                log!(
                    "screen: {} drawn into a {}x{} target (format {}), not a screen target's: refreshed by its view",
                    screen_layouts()[layout].id,
                    target >> 32,
                    (target >> 16) & 0xffff,
                    target & 0xffff
                );
            }
            let Some(context) = ID3D11DeviceContext::from_raw_borrowed(&context) else { return };
            refresh_one_screen(context, texture, height, layout);
        }
    }
}

/// 檢視是否仍被我們以外的人持有：讀引用計數的方法是多取一份再交還
/// （IUnknown 的首兩個槽位，任何 COM 物件皆然）。
///
/// # Safety
/// `view` 是我們持有的引用，呼叫期間保持存活。
unsafe fn view_held_by_others(view: &ID3D11ShaderResourceView) -> bool {
    // SAFETY: 我們自己的引用令檢視保持存活（呼叫方的合約）。
    unsafe {
        let raw = view.as_raw();
        let vtable = *(raw as *const *const windows::core::IUnknown_Vtbl);
        ((*vtable).AddRef)(raw);
        ((*vtable).Release)(raw) > 1
    }
}

/// 把地址從記住名單中除名，釋放其槽位。
fn forget_view_address(address: usize) {
    for slot in &KEPT_VIEW_ADDRS {
        let _ = slot.compare_exchange(address, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

/// 放掉遊戲已不再持有的已記住檢視（只剩我們的一份），槽位重新可用。
fn prune_remembered_views() {
    let mut remembered = lock_remembered();
    remembered.0.retain(|kept| {
        // SAFETY: 我們自己的引用令檢視保持存活，引用計數以多取一份再交還讀取。
        let others = unsafe { view_held_by_others(&kept.srv) };
        if !others {
            forget_view_address(kept.srv.as_raw() as usize);
            let id = screen_layouts()[kept.layout_index].id;
            if id == TABLET {
                log!("tablet: a view of its screen let go");
            } else {
                log!("screen: a view of {id}'s texture let go");
            }
        }
        others
    });
}

// ---------------------------------------------------------------------------
// 刷新管線
// ---------------------------------------------------------------------------

/// 在簿記中找出這張紋理的索引；未見過的先登記（並記日誌）。
fn find_or_register_screen(
    store: &mut ScreenStore,
    texture: ID3D11Texture2D,
    height: u32,
    layout: usize,
    frame: u64,
) -> usize {
    match store.tracked.iter().position(|s| s.handle.as_raw() == texture.as_raw()) {
        Some(index) => index,
        None => {
            let id = screen_layouts()[layout].id;
            log!("screen texture loaded: {id} ({} in use)", store.tracked.len() + 1);
            store.tracked.push(TrackedScreen {
                handle: texture,
                pixel_height: height,
                shown_version: 0,
                last_drawn_frame: frame,
            });
            store.tracked.len() - 1
        }
    }
}

/// 判斷這塊螢幕是否屬於巴士：自身螢幕由其版面說明，平板則由先前
/// 自身螢幕留下的記錄得知（自身螢幕確認是巴士時順道記錄）。
fn resolve_is_bus(is_tablet: bool, layout: usize) -> bool {
    if is_tablet {
        OWN_SCREEN_IS_BUS.load(Ordering::Acquire)
    } else {
        let bus = westplay_shared::bus_layout(layout);
        if bus {
            OWN_SCREEN_IS_BUS.store(true, Ordering::Release);
        }
        bus
    }
}

/// 把支援狀態說給應用程式聽（同伴程式會說某輛車不屬於我們）：
/// 只要屬於我們的螢幕曾在此車被畫過一次（包括玩家視線離開的平板，
/// 旁邊是另一塊不屬於我們的自身螢幕），便說受支援，直至換車。
fn publish_truck_supported(visible_here: bool) {
    if let Some(bridge) = bridge::get() {
        let ever = LAST_SUPPORTED_FRAME.load(Ordering::Acquire) != 0;
        let said = if visible_here || ever { TRUCK_SUPPORTED } else { TRUCK_UNSUPPORTED };
        bridge.plugin.truck_supported.store(said, Ordering::Release);
    }
}

/// 發布我們正在哪塊螢幕上，供應用程式排版（不是平板旁邊的自身螢幕，
/// 也不是平板已接管的巴士自身螢幕：玩家視線離開平板時，
/// 頁面仍按平板排版）；並在適當時告知相機系統駕駛室正在繪製。
fn publish_active_layout(layout: usize, visible_here: bool, supported_lately: bool, given_up: bool, is_tablet: bool) {
    if let Some(bridge) = bridge::get() {
        let plugin = &bridge.plugin;
        let on_it = (visible_here || !supported_lately) && !given_up;
        if on_it {
            let published = layout as u32 + 1;
            if plugin.screen_layout.swap(published, Ordering::AcqRel) != published {
                log!("screen layout: {}", screen_layouts()[layout].id);
            }
        }
        // 駕駛室正在繪製，供相機系統使用：在有駕駛室標記的車輛上不以平板為準
        // （平板在駕駛室外亦會被畫，它是擺設的掛件）；巴士自身螢幕則照算，
        // 它只會在車廂內被畫。
        if (on_it && !(is_tablet && CAB_MARK_LOGGED.load(Ordering::Acquire))) || given_up {
            plugin.screen_frame.store(plugin.heartbeat.load(Ordering::Relaxed), Ordering::Release);
        }
    }
}

/// 確保螢幕紋理目前顯示全透明（功能關閉或此螢幕不屬於我們時）：
/// 全零紋理按需要建立，抄入範圍覆蓋螢幕的整個高度。
///
/// # Safety
/// 與 `refresh_one_screen` 相同：遊戲的存活裝置與裝置內容，
/// `index` 是簿記中有效的螢幕索引。
unsafe fn show_blank_if_needed(
    store: &mut ScreenStore,
    index: usize,
    context: &ID3D11DeviceContext,
    device: &ID3D11Device,
) {
    // SAFETY: 遊戲的存活裝置、裝置內容與螢幕紋理（呼叫方的合約）；
    // 抄入範圍在兩張紋理之內（螢幕的整個高度）。
    unsafe {
        let screen = &mut store.tracked[index];
        if screen.shown_version != TRANSPARENT_VERSION {
            if store.blank_texture.is_none() {
                store.blank_texture = make_blank_texture(device);
            }
            if let Some(blank) = &store.blank_texture {
                let all = D3D11_BOX {
                    left: 0,
                    top: 0,
                    front: 0,
                    right: SCREEN_WIDTH,
                    bottom: screen.pixel_height,
                    back: 1,
                };
                context.CopySubresourceRegion(&screen.handle, 0, 0, 0, 0, blank, 0, Some(&all));
                screen.shown_version = TRANSPARENT_VERSION;
            }
        }
    }
}

/// 刷新一張即將被遊戲繪製的螢幕紋理：判斷它在此車是否顯示我們的畫面，
/// 是的話抄入最新應用幀，否則填透明；同時更新支援狀態與發布資訊。
///
/// # Safety
/// 在遊戲的繪製執行緒上，`context` 是其存活裝置內容，
/// `texture` 是它的一張螢幕紋理。
unsafe fn refresh_one_screen(context: &ID3D11DeviceContext, texture: ID3D11Texture2D, height: u32, layout: usize) {
    // SAFETY: 遊戲的存活裝置內容與螢幕紋理（呼叫方的合約）；
    // 抄入範圍在兩張紋理之內（整幀，或螢幕高度的方框）。
    unsafe {
        let frame = CURRENT_FRAME.load(Ordering::Relaxed);
        let mut guard = lock_store();
        let store = &mut guard.0;
        let index = find_or_register_screen(store, texture, height, layout, frame);
        store.tracked[index].last_drawn_frame = frame;

        let Ok(device) = store.tracked[index].handle.GetDevice() else { return };
        if store.switch_device_if_needed(device.as_raw() as usize) && store.device_addr != 0 {
            log!("screens: on device {:#x}", store.device_addr);
        }
        // 遙測執行緒寫入車輛 id 時讀不到：期間沿用上一個答案。
        let truck = bridge::get().and_then(|b| b.plugin.truck.read());
        let is_tablet = layout == westplay_shared::tablet_layout();
        let layout_supported =
            truck.as_ref().map_or_else(on_supported_truck, |truck| screen_supported(layout, truck.id.as_str()));
        let is_bus = resolve_is_bus(is_tablet, layout);
        if layout_supported && !is_tablet && !OWN_SCREEN_SHOWN.swap(true, Ordering::AcqRel) {
            let id = screen_layouts()[layout].id;
            if is_bus {
                log!("screen: {id} shows YestPlay in this bus, until a YestPlay tablet in it is drawn");
            } else {
                log!("screen: {id} shows YestPlay in this truck: the tablet kept blank in it");
            }
        }
        let tablet_took_over = TABLET_TOOK_OVER_BUS.load(Ordering::Acquire);
        let shows_here = decide_shows_here(VisibilityInputs {
            is_tablet,
            layout_supported,
            tablet_kept_blank: TABLET_KEPT_BLANK.load(Ordering::Acquire),
            own_screen_shown: OWN_SCREEN_SHOWN.load(Ordering::Acquire),
            is_bus,
            tablet_took_over,
        });
        if is_tablet && shows_here && is_bus && !TABLET_TOOK_OVER_BUS.swap(true, Ordering::AcqRel) {
            log!("tablet: shows YestPlay in this bus, the bus's own screen the game's again");
            // 巴士螢幕曾顯示的泊車相機，不再覆蓋在我們的畫面之上。
            if let Some(bridge) = bridge::get() {
                bridge.plugin.parking_frame.store(0, Ordering::Release);
            }
        }
        // 巴士自身螢幕、平板已接管：交還遊戲，只用來告知駕駛室正在繪製。
        let given_up = !is_tablet && is_bus && tablet_took_over;
        let supported_lately = was_drawn_recently(LAST_SUPPORTED_FRAME.load(Ordering::Acquire), frame);
        if shows_here {
            LAST_SUPPORTED_FRAME.store(frame.max(1), Ordering::Release);
        }
        // 屬於我們的螢幕最近被畫過（包括自身螢幕旁邊的平板），
        // 或平板已從巴士自身螢幕接管，車輛都算受支援。
        let truck_supported_now = shows_here || supported_lately || given_up;
        let was_supported = TRUCK_HAS_OUR_SCREEN.swap(truck_supported_now, Ordering::AcqRel);
        LAST_ANY_LAYOUT_FRAME.store(frame.max(1), Ordering::Release);
        publish_truck_supported(shows_here);
        // 每輛車說一次（或在它停止受支援時說）：一開始就不受支援的車輛
        // 先前甚麼都沒說（一名玩家的 Actros MP4，2026-10-24：
        // 日誌從未說明為何沒有顯示）。
        if !truck_supported_now && (was_supported || !UNSUPPORTED_LOGGED.swap(true, Ordering::AcqRel)) {
            let truck_name = truck.map(|truck| truck.id.as_str().to_owned()).unwrap_or_default();
            log!("screen: {} isn't YestPlay's in {}, the game's own shows", screen_layouts()[layout].id, truck_name);
        }
        // 這塊螢幕本身是否顯示我們的畫面：平板旁邊的自身螢幕保持遊戲原樣。
        let enabled = shows_here && bridge::get().is_some_and(|b| b.host.screen_enabled.load(Ordering::Acquire) == 1);
        let latest = if enabled { store.frame_feed.update(&device, context) } else { None };
        match latest {
            Some((latest, version)) => {
                let screen = &mut store.tracked[index];
                if screen.shown_version != version {
                    blit_app_frame(context, &screen.handle, screen.pixel_height, &latest);
                    screen.shown_version = version;
                }
            }
            None => show_blank_if_needed(store, index, context, &device),
        }

        publish_active_layout(layout, shows_here, supported_lately, given_up, is_tablet);
    }
}

/// 把一幀應用畫面（`SCREEN_WIDTH` x `SCREEN_HEIGHT`）抄入指定高度的
/// 螢幕紋理，多出的列重複幀的底列。
///
/// # Safety
/// 與 `refresh_one_screen` 相同：遊戲裝置上的存活紋理，
/// `height` 是螢幕紋理的高度。
unsafe fn blit_app_frame(
    context: &ID3D11DeviceContext,
    screen: &ID3D11Texture2D,
    height: u32,
    frame: &ID3D11Texture2D,
) {
    // SAFETY: 遊戲的存活裝置內容與紋理（呼叫方的合約）；幀的寬度與螢幕相同，
    // 超出幀高的列重複其最後一列，範圍在螢幕高度之內。
    unsafe {
        context.CopySubresourceRegion(screen, 0, 0, 0, 0, frame, 0, None);
        let bottom_row = D3D11_BOX {
            left: 0,
            top: SCREEN_HEIGHT - 1,
            front: 0,
            right: SCREEN_WIDTH,
            bottom: SCREEN_HEIGHT,
            back: 1,
        };
        for row in SCREEN_HEIGHT..height {
            context.CopySubresourceRegion(screen, 0, 0, row, 0, frame, 0, Some(&bottom_row));
        }
    }
}

/// 建立全零紋理，關閉時抄入螢幕紋理令其透明。
///
/// # Safety
/// 遊戲的存活裝置，在其繪製執行緒上呼叫。
unsafe fn make_blank_texture(device: &ID3D11Device) -> Option<ID3D11Texture2D> {
    // SAFETY: 遊戲的存活裝置（呼叫方的合約）；`zeros` 覆蓋整張紋理，
    // 並在呼叫期間保持存活。
    unsafe {
        // 與最高的螢幕紋理（最後一個版面）同高，足以覆蓋任何一張。
        let height = ScreenLayout::texture_height(screen_layouts().len() - 1);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: SCREEN_WIDTH,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_TYPELESS,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let zeros = vec![0u8; (SCREEN_WIDTH * height * 4) as usize];
        let initial = D3D11_SUBRESOURCE_DATA {
            pSysMem: zeros.as_ptr() as *const c_void,
            SysMemPitch: SCREEN_WIDTH * 4,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        match device.CreateTexture2D(&desc, Some(&initial), Some(&mut texture)) {
            Ok(()) => texture,
            Err(e) => {
                log!("cannot create transparent screen texture: {e}");
                None
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 標記圖處理
// ---------------------------------------------------------------------------

/// 泊車相機標記被畫：遊戲相機在本幀覆蓋在我們的螢幕之上，說給應用程式聽
/// （其螢幕在此期間不接受點擊）。開始顯示時記日誌，久未顯示後再顯示亦然。
/// 平板已在巴士接管後不算：那時相機顯示在巴士自身螢幕上，不在我們之上。
fn note_parking_mark() {
    if TABLET_TOOK_OVER_BUS.load(Ordering::Acquire) {
        return;
    }
    let Some(bridge) = bridge::get() else { return };
    let plugin = &bridge.plugin;
    let frame = plugin.heartbeat.load(Ordering::Relaxed);
    let last = plugin.parking_frame.swap(frame, Ordering::AcqRel);
    if !westplay_shared::parking_camera_shown(last, frame) {
        log!("screen: the parking camera shown over YestPlay's screen");
    }
}

/// 駕駛室標記被畫進儀表板螢幕：相機在本幀位於駕駛室內，說給應用程式聽。
fn note_cab_mark() {
    let Some(bridge) = bridge::get() else { return };
    let plugin = &bridge.plugin;
    plugin.cab_frame.store(plugin.heartbeat.load(Ordering::Relaxed), Ordering::Release);
    if !CAB_MARK_LOGGED.swap(true, Ordering::AcqRel) {
        log!("cab: the dashboard's mark drawn: the camera in the cab is told by it");
    }
    // 完全沒有已知版面螢幕的車輛（改裝車自家的 GPS 螢幕）：駕駛室在電氣
    // 開啟下被畫了一段時間（電氣關閉時任何車都不畫螢幕）、卻沒有這類螢幕，
    // 便判定不受支援。
    let frame = CURRENT_FRAME.load(Ordering::Relaxed);
    let electrics = plugin.telemetry.read().is_some_and(|telemetry| telemetry.electric_enabled);
    // 屬於我們的螢幕曾在此車被畫過（例如玩家視線離開的平板）便永不判定。
    if !electrics
        || LAST_SUPPORTED_FRAME.load(Ordering::Acquire) != 0
        || was_drawn_recently(LAST_ANY_LAYOUT_FRAME.load(Ordering::Acquire), frame)
    {
        CAB_NO_SCREEN_SINCE.store(0, Ordering::Release);
        return;
    }
    let since = CAB_NO_SCREEN_SINCE.load(Ordering::Acquire);
    if since == 0 {
        CAB_NO_SCREEN_SINCE.store(frame.max(1), Ordering::Release);
    } else if frame.saturating_sub(since) > NO_SCREEN_GRACE_FRAMES
        && plugin.truck_supported.swap(TRUCK_UNSUPPORTED, Ordering::AcqRel) != TRUCK_UNSUPPORTED
    {
        log!("screen: no screen of YestPlay's layouts in this truck: not YestPlay's");
    }
}

/// 讀取第一個渲染目標的紋理描述（沒有或引數不合理時回傳 None）。
///
/// # Safety
/// 與 `on_set_render_targets` 相同。
unsafe fn read_first_target_desc(count: u32, views: *const *mut c_void) -> Option<D3D11_TEXTURE2D_DESC> {
    // SAFETY: 遊戲的引數（呼叫方的合約）：`count` 非零時至少有一個檢視
    // （已檢查數量）。
    unsafe {
        if views.is_null() || count == 0 || count > 8 {
            return None;
        }
        let view = ID3D11RenderTargetView::from_raw_borrowed(&*views)?;
        let texture = view.GetResource().ok()?.cast::<ID3D11Texture2D>().ok()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        Some(desc)
    }
}

// ---------------------------------------------------------------------------
// 對外入口：每幀維護與統計
// ---------------------------------------------------------------------------

/// 釋放久未被繪製的螢幕紋理；全部釋放後，不再視為在我們的螢幕上。
fn prune_stale_screens(frame: u64) {
    let mut guard = lock_store();
    let before = guard.0.tracked.len();
    guard.0.tracked.retain(|s| frame.saturating_sub(s.last_drawn_frame) < UNUSED_RELEASE_FRAMES);
    if guard.0.tracked.len() != before {
        log!("released {} unused screen textures, {} in use", before - guard.0.tracked.len(), guard.0.tracked.len());
        // 一段時間沒有任何螢幕被畫：不論是甚麼車，都不再在我們的螢幕上。
        if guard.0.tracked.is_empty() {
            TRUCK_HAS_OUR_SCREEN.store(false, Ordering::Release);
        }
    }
}

/// 每呈現一幀遊戲畫面呼叫一次。
pub fn on_frame(frame: u64) {
    CURRENT_FRAME.store(frame, Ordering::Relaxed);
    if !frame.is_multiple_of(300) {
        return;
    }
    prune_remembered_views();
    prune_stale_screens(frame);
}

pub fn log_stats() {
    log!("screen textures in use: {}", lock_store().0.tracked.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 以位置引數組裝可見性輸入，令斷言保持簡潔：
    /// 平板、版面受支援、平板保持空白、自身螢幕已顯示、巴士、平板已接管。
    fn visibility(
        is_tablet: bool,
        layout_supported: bool,
        tablet_kept_blank: bool,
        own_screen_shown: bool,
        is_bus: bool,
        tablet_took_over: bool,
    ) -> VisibilityInputs {
        VisibilityInputs { is_tablet, layout_supported, tablet_kept_blank, own_screen_shown, is_bus, tablet_took_over }
    }

    #[test]
    fn 換車後未畫過屬於我們的螢幕便不算受支援() {
        TRUCK_HAS_OUR_SCREEN.store(true, Ordering::Release);
        truck_changed("scania.s_2016");
        assert!(!on_supported_truck());
        // 再次告知、無可清除：仍然不算。
        truck_changed("scania.s_2016");
        assert!(!on_supported_truck());
    }

    #[test]
    fn 平板在自身螢幕旁邊仍令車輛算受支援() {
        // 平板在第 100 幀被畫；車輛自身螢幕（不屬於我們）在同一幀、
        // 下一幀、或 60 fps 下半秒後被畫：車輛仍算受支援。
        for frame in [100, 101, 130] {
            assert!(was_drawn_recently(100, frame), "{frame}");
        }
        // 平板更久沒被畫（相機在車外、平板被拆下），或換車後從未被畫。
        assert!(!was_drawn_recently(100, 131));
        assert!(!was_drawn_recently(0, 10));
        // 在同一幀次序中較後被畫：算是最最近。
        assert!(was_drawn_recently(101, 100));
    }

    #[test]
    fn 最近畫過的窗口邊界() {
        // 窗口恰好 30 幀：邊界內算最近，邊界外不算。
        assert!(was_drawn_recently(1, 31));
        assert!(!was_drawn_recently(1, 32));
        // 幀號倒退時飽和相減為 0，仍算最近（與原有語意一致）。
        assert!(was_drawn_recently(5, 0));
    }

    #[test]
    fn 自身螢幕顯示後平板保持空白() {
        // 屬於我們的自身螢幕顯示畫面；在此車不受支援的自身螢幕不顯示。
        assert!(decide_shows_here(visibility(false, true, false, true, false, false)));
        assert!(!decide_shows_here(visibility(false, false, false, false, false, false)));
        // 平板在自身螢幕未顯示的車輛上顯示（沒有屬於我們的自身螢幕，或未見）……
        assert!(decide_shows_here(visibility(true, true, false, false, false, false)));
        // ……但自身螢幕已顯示後不顯示，被要求保持空白的車輛上亦然。
        assert!(!decide_shows_here(visibility(true, true, false, true, false, false)));
        assert!(!decide_shows_here(visibility(true, true, true, false, false, false)));
        // 平板版面不受支援時，不論其他條件都不顯示。
        assert!(!decide_shows_here(visibility(true, false, false, false, true, false)));
    }

    #[test]
    fn 巴士上平板由自身螢幕接管() {
        // 巴士自身螢幕在平板接管前顯示，之後不顯示。
        assert!(decide_shows_here(visibility(false, true, false, true, true, false)));
        assert!(!decide_shows_here(visibility(false, true, false, true, true, true)));
        // 巴士上的平板即使自身螢幕已顯示仍照樣顯示。
        assert!(decide_shows_here(visibility(true, true, false, true, true, false)));
        assert!(decide_shows_here(visibility(true, true, false, true, true, true)));
        // 被要求保持空白時，巴士與否都不顯示。
        assert!(!decide_shows_here(visibility(true, true, true, true, true, false)));
        // 貨車自身螢幕不論平板如何都保持顯示。
        assert!(decide_shows_here(visibility(false, true, false, true, false, true)));
    }

    #[test]
    fn 真換車忘記自身螢幕狀態無名告知不忘記() {
        OWN_SCREEN_SHOWN.store(true, Ordering::Release);
        // TruckersMP 偶爾告知的無 id 車輛，玩家仍坐在原車。
        truck_changed("");
        assert!(OWN_SCREEN_SHOWN.load(Ordering::Acquire));
        truck_changed("scania.s_2016");
        assert!(!OWN_SCREEN_SHOWN.load(Ordering::Acquire));
    }

    #[test]
    fn 目標尺寸與格式打包成一個數() {
        // 玩家記錄中的 2880 x 2160 sRGB 目標，按日誌行的方式讀回。
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 2880,
            Height: 2160,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
            ..Default::default()
        };
        let said = pack_target_signature(&desc);
        assert_eq!((said >> 32, (said >> 16) & 0xffff, said & 0xffff), (2880, 2160, 29));
        assert!(!looks_like_screen_target(&desc));
    }

    #[test]
    fn 目標打包截斷超出十六位的欄位() {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 0x1_0001,
            Height: 0x2_0002,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
            ..Default::default()
        };
        let said = pack_target_signature(&desc);
        assert_eq!((said >> 32, (said >> 16) & 0xffff, said & 0xffff), (1, 2, 29));
    }

    #[test]
    fn 螢幕目標的邊界條件() {
        let bind = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        let make_base = || D3D11_TEXTURE2D_DESC {
            Width: 2048,
            Height: 2048,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BindFlags: bind,
            ..Default::default()
        };
        assert!(looks_like_screen_target(&make_base()));
        // 超出尺寸上限、多重取樣、缺取樣綁定、陣列多於一張：都不算。
        assert!(!looks_like_screen_target(&D3D11_TEXTURE2D_DESC { Width: 2049, ..make_base() }));
        assert!(!looks_like_screen_target(&D3D11_TEXTURE2D_DESC { Height: 2049, ..make_base() }));
        assert!(!looks_like_screen_target(&D3D11_TEXTURE2D_DESC {
            SampleDesc: DXGI_SAMPLE_DESC { Count: 2, Quality: 0 },
            ..make_base()
        }));
        assert!(!looks_like_screen_target(&D3D11_TEXTURE2D_DESC {
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..make_base()
        }));
        assert!(!looks_like_screen_target(&D3D11_TEXTURE2D_DESC { ArraySize: 2, ..make_base() }));
    }

    #[test]
    fn 標記圖須格式與尺寸同時吻合() {
        let make_cab = || D3D11_TEXTURE2D_DESC {
            Width: CAB_MARK_WIDTH,
            Height: CAB_MARK_HEIGHT,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
            ..Default::default()
        };
        assert!(is_cab_mark_texture(&make_cab()));
        assert!(!is_cab_mark_texture(&D3D11_TEXTURE2D_DESC { Height: CAB_MARK_HEIGHT + 1, ..make_cab() }));
        assert!(!is_cab_mark_texture(&D3D11_TEXTURE2D_DESC { Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, ..make_cab() }));
        assert!(!is_cab_mark_texture(&D3D11_TEXTURE2D_DESC { MipLevels: 2, ..make_cab() }));

        let make_parking = || D3D11_TEXTURE2D_DESC {
            Width: PARKING_MARK_WIDTH,
            Height: PARKING_MARK_HEIGHT,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
            ..Default::default()
        };
        assert!(is_parking_mark_texture(&make_parking()));
        assert!(!is_parking_mark_texture(&D3D11_TEXTURE2D_DESC { Width: PARKING_MARK_WIDTH + 1, ..make_parking() }));
    }

    #[test]
    fn 螢幕紋理形狀不符便沒有版面() {
        // 格式、mip、陣列任何一項不符，都不是模組的螢幕紋理。
        let make_wrong_format = || D3D11_TEXTURE2D_DESC {
            Width: SCREEN_WIDTH,
            Height: SCREEN_HEIGHT,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
            ..Default::default()
        };
        assert_eq!(layout_index_for_texture(&make_wrong_format()), None);
        let make_right_format =
            || D3D11_TEXTURE2D_DESC { Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, ..make_wrong_format() };
        assert_eq!(layout_index_for_texture(&D3D11_TEXTURE2D_DESC { MipLevels: 2, ..make_right_format() }), None);
        assert_eq!(layout_index_for_texture(&D3D11_TEXTURE2D_DESC { ArraySize: 2, ..make_right_format() }), None);
        // 尺寸細得不可能是螢幕紋理。
        assert_eq!(
            layout_index_for_texture(&D3D11_TEXTURE2D_DESC { Width: 1, Height: 1, ..make_right_format() }),
            None
        );
    }

    #[test]
    fn 遊戲換裝置時放掉舊裝置的紋理() {
        let mut store = ScreenStore::default();
        assert!(store.switch_device_if_needed(0x1000));
        // 同一裝置：保留。
        assert!(!store.switch_device_if_needed(0x1000));
        // 新裝置：舊裝置上建立的一切都放掉。
        store.frame_feed = FrameSource::default();
        assert!(store.switch_device_if_needed(0x2000));
        assert_eq!(store.device_addr, 0x2000);
        assert!(store.blank_texture.is_none());
    }
}
