//! 離屏 WebView2 宿主：以 `CompositionController` 把頁面畫進 Windows.UI.Composition
//! 視覺樹，該視覺樹不掛到任何視窗上，只供擷取成幀。
//!
//! 使用約束：建立與操作必須在同一條 STA 執行緒上，且該執行緒要持續泵送視窗訊息。
//! 同一執行緒的全部 WebView 共用一個 [`Stage`]；舞台上各視覺的疊放次序
//! （駕駛室頁在上、播放中的影片頁在下）決定擷取到的畫面。

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_COLOR, COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW, COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS,
    COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS, COREWEBVIEW2_PROCESS_FAILED_KIND,
    COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED, COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE, CreateCoreWebView2EnvironmentWithOptions,
    ICoreWebView2, ICoreWebView2_2, ICoreWebView2_3, ICoreWebView2CompositionController, ICoreWebView2Controller,
    ICoreWebView2Controller2, ICoreWebView2Controller3, ICoreWebView2Environment, ICoreWebView2Environment3,
    ICoreWebView2EnvironmentOptions, ICoreWebView2Settings5, ICoreWebView2Settings6,
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoTaskMemPWSTR, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2CompositionControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    ProcessFailedEventHandler, WebMessageReceivedEventHandler,
};
use windows::System::DispatcherQueueController;
use windows::UI::Composition::{Compositor, ContainerVisual, Visual};
use windows::Win32::Foundation::{E_POINTER, HWND, POINT, RECT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};
use windows_numerics::{Vector2, Vector3};

/// 本模組對外統一的錯誤型別：裝箱的動態錯誤，呼叫方只判成敗與少數已知碼。
pub type Error = Box<dyn std::error::Error>;

// ---------------------------------------------------------------------------
// 程序級狀態：選定的 GPU 參數，以及本程序啟動過的瀏覽器程序
// ---------------------------------------------------------------------------

/// 隱藏宿主視窗停放的座標（橫直同值）：落在任何螢幕之外，
/// Windows 最小化視窗亦停在附近，故不會被玩家看見或點中。
const PARKED_COORD: i32 = -32000;

/// 指定全部 WebView2 在哪張 GPU 上繪製的瀏覽器參數（由 graphics 模組產生）。
/// 必須在第一個 WebView 建立前定下：多個 WebView 共用一個瀏覽器時只認一套參數。
static CHOSEN_GPU_ARG: Mutex<Option<String>> = Mutex::new(None);

/// 本程序啟動過的 WebView2 瀏覽器程序編號。用途有二：換參數重啟前等它們退出
/// （見 [`wait_for_browsers`]），以及分辨哪些瀏覽器不屬於主機（見 [`host_browsers`]）。
static STARTED_BROWSERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// 取鎖；若先前持鎖者恐慌令鎖中毒，仍取回內值繼續用——這兩份狀態只是登記表，
/// 中毒不代表內容損壞，沒必要令整個宿主跟著倒下。
fn grab<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 把 `webview` 所屬的瀏覽器程序登記進本程序的名單（重複登記不重複入列）。
pub fn note_browser(webview: &ICoreWebView2) {
    let mut pid = 0;
    // 安全前提：呼叫只往本地變數寫一個純值。
    let queried = unsafe { webview.BrowserProcessId(&mut pid) };
    if queried.is_err() || pid == 0 {
        return;
    }
    let mut known = grab(&STARTED_BROWSERS);
    if !known.contains(&pid) {
        known.push(pid);
    }
}

/// 本程序（主機）啟動過的瀏覽器程序編號，包括各 WebView 與登入視窗的；
/// 名單以外的 WebView2 瀏覽器即屬同伴視窗自己。
pub fn host_browsers() -> Vec<u32> {
    grab(&STARTED_BROWSERS).clone()
}

/// 指定往後建立的 WebView 在哪張 GPU 上繪製；傳 `None` 即用 Windows 列出的第一張。
pub fn draw_on(argument: Option<String>) {
    *grab(&CHOSEN_GPU_ARG) = argument;
}

/// 在其 WebView 已消失的前提下，最多等 `timeout` 讓本程序啟動的瀏覽器程序退出。
/// 同一設定檔若仍有舊參數的瀏覽器在跑，新 WebView 會被拒，故換參數前必須等清。
pub fn wait_for_browsers(timeout: Duration) {
    use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

    let began = Instant::now();
    // 先把名單整份取走：等過的程序不論結果都不再登記。
    let pending = std::mem::take(&mut *grab(&STARTED_BROWSERS));
    for pid in pending {
        // 安全前提：句柄只用來等待，等待後即關閉一次，不外洩不重用。
        unsafe {
            let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { continue };
            let left_ms = timeout.saturating_sub(began.elapsed()).as_millis() as u32;
            if WaitForSingleObject(process, left_ms) == WAIT_TIMEOUT {
                log!("WebView2's browser {pid} hasn't exited");
            }
            let _ = CloseHandle(process);
        }
    }
}

// ---------------------------------------------------------------------------
// 對外資料型別
// ---------------------------------------------------------------------------

/// 一個設定檔裏的 cookie 原樣抄本，用於在兩個設定檔之間搬運
/// （見 [`OffscreenWebView::cookies`] 與 [`OffscreenWebView::add_cookies`]）。
#[derive(Clone)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    /// 到期時刻，1970 年起計的秒數；工作階段 cookie 則以 `session` 標示、隨瀏覽器消失。
    pub expires: f64,
    pub http_only: bool,
    pub secure: bool,
    pub session: bool,
    /// WebView2 的同站種類原值（`COREWEBVIEW2_COOKIE_SAME_SITE_KIND`）。
    pub same_site: i32,
}

/// WebView2 程序失效的分類，只保留對宿主有處置意義的兩種
/// （GPU 程序等 WebView2 會自行重啟，不在此列）。
/// 變體次序即嚴重程度：越後越難恢復，比較大小即可取最壞者。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Failure {
    /// 頁面自身程序退出或無回應：頁面變空白，重新載入即可。
    Page,
    /// 瀏覽器程序退出：整個 WebView 消失，必須重建。
    Browser,
}

/// 頁面現行尺寸（寬、高）的共享格：舞台改版面時更新，播放器據此把影片收在頁內。
pub type PageSize = Rc<Cell<(u32, u32)>>;

// ---------------------------------------------------------------------------
// 舞台：一條執行緒共用的合成樹與被擷取的幀
// ---------------------------------------------------------------------------

/// 一條執行緒上全部 WebView 的渲染舞台，幀尺寸為 `width` × `height`：
/// 一個合成器，加上被擷取的根視覺，根下掛著頁面容器。
pub struct Stage {
    /// 持有本執行緒的 DispatcherQueue，舞台存活期間不可放掉。
    _queue_owner: DispatcherQueueController,
    composer: Compositor,
    /// 被擷取的那一幀。
    frame_visual: ContainerVisual,
    /// 幀上實際內容（駕駛室頁、各播放器）的容器：按頁面尺寸排版，
    /// 頁面較高時縱向壓進幀裏（見 [`Stage::set_page_place`]）。
    page_visual: ContainerVisual,
    shared_page_size: PageSize,
}

/// 在合成器上造一個指定尺寸的容器視覺。
fn sized_container(composer: &Compositor, width: u32, height: u32) -> windows::core::Result<ContainerVisual> {
    let visual = composer.CreateContainerVisual()?;
    visual.SetSize(Vector2 { X: width as f32, Y: height as f32 })?;
    Ok(visual)
}

impl Stage {
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        // Windows.UI.Composition 要求本執行緒先有 DispatcherQueue。
        // 安全前提：選項完整且描述本執行緒；每條執行緒只建一個舞台，故尚無佇列。
        let queue_owner = unsafe {
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })?
        };
        let composer = Compositor::new()?;
        let frame_visual = sized_container(&composer, width, height)?;
        let page_visual = sized_container(&composer, width, height)?;
        frame_visual.Children()?.InsertAtTop(&page_visual)?;
        Ok(Self {
            _queue_owner: queue_owner,
            composer,
            frame_visual,
            page_visual,
            shared_page_size: Rc::new(Cell::new((width, height))),
        })
    }

    /// 整幀的視覺，供擷取。
    pub fn visual(&self) -> windows::core::Result<Visual> {
        self.frame_visual.cast()
    }

    /// 把一個 WebView 的視覺放上幀：`on_top` 為真壓在最上，否則墊在最底。
    pub fn add(&self, view: &OffscreenWebView, on_top: bool) -> windows::core::Result<()> {
        let siblings = self.page_visual.Children()?;
        if on_top {
            siblings.InsertAtTop(&view.visual)
        } else {
            siblings.InsertAtBottom(&view.visual)
        }
    }

    /// 把 WebView 的視覺移離幀面（在其被銷毀之前呼叫）。
    pub fn remove(&self, view: &OffscreenWebView) -> windows::core::Result<()> {
        self.page_visual.Children()?.Remove(&view.visual)
    }

    /// 頁面尺寸的共享格，尺寸變化時由此得知。
    pub fn page_size(&self) -> PageSize {
        self.shared_page_size.clone()
    }

    /// 按 `place`（`yestplay_shared::page_place` 的結果）排版幀面內容：
    /// 內容以 `place.width` × `place.height` 排版，落在幀的 `place.rows` 列高、
    /// 自 `place.left`／`place.top` 起的矩形裏並縱向壓進去——遊戲在另一形狀的
    /// 螢幕上顯示此幀時會把它拉回原形；巴士的 Gps 部件則只露出玻璃那部分。
    /// 舞台上各 WebView 的尺寸由其主人負責，本函數不動。
    pub fn set_page_place(&self, place: yestplay_shared::PagePlace) -> windows::core::Result<()> {
        let (width, height) = (place.width.max(1), place.height.max(1));
        self.page_visual.SetSize(Vector2 { X: width as f32, Y: height as f32 })?;
        let squeeze = place.rows as f32 / height as f32;
        self.page_visual.SetScale(Vector3 { X: 1.0, Y: squeeze, Z: 1.0 })?;
        self.page_visual.SetOffset(Vector3 { X: place.left as f32, Y: place.top as f32, Z: 0.0 })?;
        self.shared_page_size.set((width, height));
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 離屏 WebView 本體
// ---------------------------------------------------------------------------

pub struct OffscreenWebView {
    /// 建立時所用的 WebView2 環境：同一設定檔的另一個 WebView 須由此環境建立，
    /// 再開一個同設定檔的環境會被拒。
    env: ICoreWebView2Environment,
    visual: ContainerVisual,
    host_hwnd: HWND,
    comp_ctl: ICoreWebView2CompositionController,
    ctl: ICoreWebView2Controller,
    view: ICoreWebView2,
    /// 頁面以 `chrome.webview.postMessage` 寄來的 JSON 訊息佇列，
    /// 由 `take_page_messages` 整批取走。
    inbox: Rc<RefCell<Vec<String>>>,
    /// 自上次取走以來最嚴重的程序失效（見 `take_failure`）。
    worst_failure: Rc<Cell<Option<Failure>>>,
    pub version: String,
}

/// 以原點為左上角、寬高如給定的矩形（控制器邊界的形狀）。
fn bounds_rect(width: u32, height: u32) -> RECT {
    RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 }
}

/// 造隱藏宿主視窗並停用之，回傳其句柄。
fn make_hidden_host(width: u32, height: u32) -> Result<HWND, Error> {
    // WebView2 需要一個父 HWND 處理焦點與 DPI，但此窗永不顯示。必須停在桌面之外：
    // WebView2 會在宿主客戶區上蓋一個自己的視窗並顯示它，雖不畫東西卻會吃點擊；
    // 曾停在 (0, 0) 蓋住玩家主螢幕左上角的桌面圖示（玩家回報、2026-10-21 實機重現）。
    // 頁面尺寸與縮放不跟隨宿主位置（下方 SetRasterizationScale 固定、輸入由宿主轉送），
    // 視窗不在視野內亦不會暫停渲染（環境參數已關遮擋判定，見 make_environment）。
    // 安全前提：系統內建 STATIC 類別、字串為靜態字面量、無父窗無選單。
    let host_hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("yestplay-offscreen-host"),
            WS_OVERLAPPEDWINDOW,
            PARKED_COORD,
            PARKED_COORD,
            width as i32,
            height as i32,
            None,
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )?
    };
    // 頁面只接受宿主轉送的輸入（send_mouse）。停用宿主窗後，其內 WebView 的視窗
    // 一併收不到真實滑鼠：否則一次點擊令 WebView 擷取滑鼠後，玩家在遊戲裏的
    // 真實點擊與真實游標位置（不論遊戲把游標停在哪）都會漏進頁面。
    // 安全前提：宿主窗剛在本執行緒建立。
    unsafe {
        let _ = EnableWindow(host_hwnd, false);
    }
    Ok(host_hwnd)
}

/// 把合成控制器接到視覺樹，並定死渲染尺寸、透明底色與可見狀態。
fn wire_controller(
    comp_ctl: &ICoreWebView2CompositionController,
    ctl: &ICoreWebView2Controller,
    visual: &ContainerVisual,
    width: u32,
    height: u32,
) -> windows::core::Result<()> {
    // 安全前提：控制器與視覺剛建立且存活；顏色與邊界皆為純值。
    unsafe {
        comp_ctl.SetRootVisualTarget(visual)?;
        // 不論螢幕 DPI，恆以 width × height 像素渲染。
        let ctl3: ICoreWebView2Controller3 = ctl.cast()?;
        ctl3.SetShouldDetectMonitorScaleChanges(false)?;
        ctl3.SetRasterizationScale(1.0)?;
        // 全透明底：頁面留白處在幀裏保持透明，遊戲自己的螢幕由其下透出
        // （例如 CarPlay 四周的原廠飾條）。
        ctl.cast::<ICoreWebView2Controller2>()?.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
            A: 0,
            R: 0,
            G: 0,
            B: 0,
        })?;
        ctl.SetBounds(bounds_rect(width, height))?;
        ctl.SetIsVisible(true)?;
    }
    Ok(())
}

/// 車機螢幕不是瀏覽器：關掉右鍵選單、縮放、角落連結預覽與滑動返回。
fn apply_car_screen_settings(view: &ICoreWebView2) -> windows::core::Result<()> {
    // 安全前提：設定物件隨 WebView 存活；只寫純值。
    unsafe {
        let settings = view.Settings()?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetIsZoomControlEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.cast::<ICoreWebView2Settings5>()?.SetIsPinchZoomEnabled(false)?;
        settings.cast::<ICoreWebView2Settings6>()?.SetIsSwipeNavigationEnabled(false)?;
    }
    Ok(())
}

/// 訂閱頁面寄來的訊息，逐則以 JSON 字串存入 `inbox`。
fn attach_message_sink(view: &ICoreWebView2, inbox: &Rc<RefCell<Vec<String>>>) -> windows::core::Result<()> {
    let queue = inbox.clone();
    let handler = WebMessageReceivedEventHandler::create(Box::new(move |_sender, args| {
        if let Some(args) = args {
            let mut message = PWSTR::null();
            // 安全前提：WebView2 把 CoTaskMem 字串寫入 message，由 CoTaskMemPWSTR 負責釋放。
            if unsafe { args.WebMessageAsJson(&mut message) }.is_ok() {
                queue.borrow_mut().push(CoTaskMemPWSTR::from(message).to_string());
            }
        }
        Ok(())
    }));
    let mut token = 0;
    // 安全前提：處理器與 token 皆為呼叫期間的本地值；WebView2 自行持有處理器的引用。
    unsafe { view.add_WebMessageReceived(&handler, &mut token) }
}

/// 訂閱程序失效事件，把最嚴重的一次記入 `worst_failure`。
fn attach_failure_sink(view: &ICoreWebView2, worst_failure: &Rc<Cell<Option<Failure>>>) -> windows::core::Result<()> {
    let slot = worst_failure.clone();
    let handler = ProcessFailedEventHandler::create(Box::new(move |_sender, args| {
        if let Some(args) = args {
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            // 安全前提：args 在回呼期間存活；kind 是供其寫入的本地值。
            unsafe { args.ProcessFailedKind(&mut kind)? };
            if let Some(classified) = classify_failure(kind) {
                // 瀏覽器失效壓過先前記下的頁面失效，取較嚴重者。
                slot.set(slot.get().max(Some(classified)));
            }
        }
        Ok(())
    }));
    let mut token = 0;
    // 安全前提：同 attach_message_sink。
    unsafe { view.add_ProcessFailed(&handler, &mut token) }
}

impl OffscreenWebView {
    /// 在 `stage` 的合成器上造一個 `width` × `height` 的 WebView；
    /// 未經 [`Stage::add`] 前不上幀面。
    pub fn new(stage: &Stage, width: u32, height: u32, user_data: &Path) -> Result<Self, Error> {
        Self::in_environment(stage, width, height, make_environment(user_data)?)
    }

    /// 同 [`OffscreenWebView::new`]，但用既有環境建立——
    /// 設定檔已被佔用時，另一個 WebView 須走此路（見 [`OffscreenWebView::environment`]）。
    pub fn in_environment(
        stage: &Stage,
        width: u32,
        height: u32,
        environment: ICoreWebView2Environment,
    ) -> Result<Self, Error> {
        Self::build_hosted(stage, width, height, environment)
    }

    fn build_hosted(
        stage: &Stage,
        width: u32,
        height: u32,
        env: ICoreWebView2Environment,
    ) -> Result<Self, Error> {
        let visual = sized_container(&stage.composer, width, height)?;
        let host_hwnd = make_hidden_host(width, height)?;

        // 安全前提：WebView2 把 CoTaskMem 字串寫入 raw，在其失效前讀出。
        let version = unsafe {
            let mut raw = PWSTR::null();
            env.BrowserVersionString(&mut raw)?;
            raw.to_string()?
        };
        let comp_ctl = make_composition_controller(&env.cast()?, host_hwnd)?;
        let ctl: ICoreWebView2Controller = comp_ctl.cast()?;
        wire_controller(&comp_ctl, &ctl, &visual, width, height)?;
        // 安全前提：控制器剛建立、未關閉。
        let view = unsafe { ctl.CoreWebView2()? };
        note_browser(&view);
        apply_car_screen_settings(&view)?;

        let inbox = Rc::new(RefCell::new(Vec::new()));
        attach_message_sink(&view, &inbox)?;
        let worst_failure = Rc::new(Cell::new(None));
        attach_failure_sink(&view, &worst_failure)?;

        Ok(Self { env, visual, host_hwnd, comp_ctl, ctl, view, inbox, worst_failure, version })
    }

    /// 自上次呼叫以來最嚴重的 WebView2 程序失效（若有），取走後清空。
    pub fn take_failure(&self) -> Option<Failure> {
        self.worst_failure.take()
    }

    /// 以 `name` 為前綴記錄此 WebView 頁面的動靜（`[spotify] …`）：
    /// 每次載入完成或失敗（附瀏覽器給的原因，如名稱解析不到、連線被切——
    /// DNS 或 VPN 擋路時正是這些），以及程序失效（2026-10-21 有玩家的
    /// YouTube 一直打不開而日誌隻字未提，故補此記錄）。網址只記主機名。
    pub fn log_as(&self, name: &'static str) -> windows::core::Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_ERROR_STATUS;
        use webview2_com::NavigationCompletedEventHandler;
        use windows::core::BOOL;
        let loaded = NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
            let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
            let mut source = PWSTR::null();
            let mut success = BOOL::default();
            // 安全前提：sender 與 args 在回呼期間存活；WebView2 把 CoTaskMem 字串
            // 寫入 source，由 CoTaskMemPWSTR 隨用隨釋。
            let address = unsafe {
                sender.Source(&mut source)?;
                args.IsSuccess(&mut success)?;
                CoTaskMemPWSTR::from(source).to_string()
            };
            let host = log_host(&address);
            if success.as_bool() {
                log!("[{name}] page loaded ({host})");
            } else {
                let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                // 安全前提：同上；status 是供其寫入的本地值。
                unsafe { args.WebErrorStatus(&mut status)? };
                log!("[{name}] page didn't load ({host}): {}", web_error(status));
            }
            Ok(())
        }));
        let mut token = 0;
        // 安全前提：處理器與 token 皆為呼叫期間的本地值；WebView2 自行持有處理器的引用。
        unsafe { self.view.add_NavigationCompleted(&loaded, &mut token)? };
        let failed = ProcessFailedEventHandler::create(Box::new(move |_sender, args| {
            if let Some(args) = args {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                // 安全前提：args 在回呼期間存活；kind 是供其寫入的本地值。
                unsafe { args.ProcessFailedKind(&mut kind)? };
                log!("[{name}] browser process failed: {}", describe_process_failure(kind));
            }
            Ok(())
        }));
        // 安全前提：同上。
        unsafe { self.view.add_ProcessFailed(&failed, &mut token) }
    }

    /// 重新載入頁面（其程序失效之後）。
    pub fn reload(&self) -> windows::core::Result<()> {
        // 安全前提：WebView 隨 self 存活。
        unsafe { self.view.Reload() }
    }

    /// 定下 WebView 在舞台上的位置與尺寸：頁面按此尺寸排版。
    pub fn place(&self, x: f32, y: f32, width: u32, height: u32) -> windows::core::Result<()> {
        self.visual.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
        self.visual.SetScale(Vector3 { X: 1.0, Y: 1.0, Z: 1.0 })?;
        self.visual.SetSize(Vector2 { X: width as f32, Y: height as f32 })?;
        // 安全前提：控制器隨 self 存活；邊界為純值。
        unsafe { self.ctl.SetBounds(bounds_rect(width, height)) }
    }

    /// 頁面以大尺寸排版：形狀跟隨舞台上 `x, y, width, height` 矩形，
    /// 大小以塞滿 `room`（寬、高）為限，畫面再等比縮回矩形裏——
    /// 小視窗裏的頁面保持大尺寸，影片畫質與形狀不變（影片收在頁內）。
    pub fn fit(&self, room: (u32, u32), x: f32, y: f32, width: u32, height: u32) -> windows::core::Result<()> {
        let (page_width, page_height, scale) = fit_geometry(room, width, height);
        self.place(x, y, page_width, page_height)?;
        self.visual.SetScale(Vector3 { X: scale, Y: scale, Z: 1.0 })
    }

    /// 其 WebView2 環境，供同一設定檔的另一個 WebView（例如登入視窗）共用。
    pub fn environment(&self) -> &ICoreWebView2Environment {
        &self.env
    }

    /// 忘掉此 WebView 設定檔的全部 cookie（登出所有已登入的服務），
    /// 等它們確實消失才返回：其後載入的頁面即為登出狀態。
    /// （經 cookie 管理器刪除只是啟動刪除，緊接載入的頁面仍可能找到登入狀態
    /// 並自報已登入，故須等清除完成。）只清 cookie：駕駛室頁與 YouTube
    /// 共用設定檔，其設定存在自己的儲存裏，不受影響。
    pub fn delete_cookies(&self) -> windows::core::Result<()> {
        use webview2_com::ClearBrowsingDataCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES, ICoreWebView2_13, ICoreWebView2Profile2,
        };
        // 安全前提：WebView 隨 self 存活，其給出的設定檔物件亦然。
        let profile: ICoreWebView2Profile2 = unsafe { self.view.cast::<ICoreWebView2_13>()?.Profile()? }.cast()?;
        let cleared = ClearBrowsingDataCompletedHandler::wait_for_async_operation(
            // 安全前提：設定檔活在閉包裏直至呼叫完成；處理器在 WebView2 回呼前保持存活。
            Box::new(move |handler| unsafe {
                profile
                    .ClearBrowsingData(COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(|error| error),
        );
        if cleared.is_ok() {
            return Ok(());
        }
        // 等不到完成通知時退而求其次：經 cookie 管理器至少啟動刪除。
        // 安全前提：WebView 隨 self 存活，其給出的 cookie 管理器亦然。
        unsafe { self.view.cast::<ICoreWebView2_2>()?.CookieManager()?.DeleteAllCookies() }
    }

    /// 在 `domain` 上設定 cookie `name`（值 `value`），效期一年、僅限安全連線，
    /// 如網站自己的頁面所設；但若設定檔對 `url` 已有同名 cookie 且其值令
    /// `kept` 為真（先前在該站作出的選擇），則不覆蓋。等設定完成才返回，
    /// 其後載入的頁面即帶有此 cookie。
    pub fn set_cookie_unless(
        &self,
        url: &str,
        domain: &str,
        name: &str,
        value: &str,
        kept: impl Fn(&str) -> bool,
    ) -> Result<(), Error> {
        use webview2_com::GetCookiesCompletedHandler;
        // 安全前提：WebView 隨 self 存活，其給出的 cookie 管理器亦然。
        let manager = unsafe { self.view.cast::<ICoreWebView2_2>()?.CookieManager()? };
        let asked = manager.clone();
        let uri = HSTRING::from(url);
        let wanted = name.to_owned();
        let found: Rc<RefCell<Option<String>>> = Rc::default();
        let seen = found.clone();
        GetCookiesCompletedHandler::wait_for_async_operation(
            // 安全前提：uri 活至呼叫完成；處理器在 WebView2 回呼前保持存活。
            Box::new(move |handler| unsafe {
                asked.GetCookies(&uri, &handler).map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |error, list| {
                error?;
                let Some(list) = list else { return Ok(()) };
                let mut count = 0;
                // 安全前提：清單由 WebView2 交出、回呼期間存活；其交出的每個字串
                // 歸我們釋放，take_pwstr 正是做此事。
                unsafe {
                    list.Count(&mut count)?;
                    for index in 0..count {
                        let cookie = list.GetValueAtIndex(index)?;
                        let mut named = PWSTR::null();
                        cookie.Name(&mut named)?;
                        if webview2_com::take_pwstr(named) == wanted {
                            let mut set = PWSTR::null();
                            cookie.Value(&mut set)?;
                            *seen.borrow_mut() = Some(webview2_com::take_pwstr(set));
                        }
                    }
                }
                Ok(())
            }),
        )?;
        if found.borrow().as_deref().is_some_and(kept) {
            return Ok(());
        }
        let year = one_year_from_now();
        // 安全前提：cookie 管理器存活（如上）；字串皆為呼叫期間的本地值。
        unsafe {
            let cookie =
                manager.CreateCookie(&HSTRING::from(name), &HSTRING::from(value), &HSTRING::from(domain), w!("/"))?;
            cookie.SetIsSecure(true)?;
            cookie.SetExpires(year)?;
            manager.AddOrUpdateCookie(&cookie)?;
        }
        Ok(())
    }

    /// WebView 是否在舞台上顯示（隱藏時頁面照常運行，影片聲音照播）。
    pub fn show(&self, shown: bool) -> windows::core::Result<()> {
        self.visual.SetIsVisible(shown)
    }

    /// 在聲音離開往電腦喇叭之處靜音（頁面仍在發聲，其量度不受影響）。
    #[cfg(test)]
    pub fn set_muted(&self, muted: bool) -> windows::core::Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
        // 安全前提：WebView 隨 self 存活；只寫純值。
        unsafe { self.view.cast::<ICoreWebView2_8>()?.SetIsMuted(muted) }
    }

    /// 在 WebView 載入的每個頁面、其自身腳本之前，先執行 `script`。
    pub fn add_startup_script(&self, script: &str) -> Result<(), Error> {
        let view = self.view.clone();
        let script = HSTRING::from(script);
        AddScriptToExecuteOnDocumentCreatedCompletedHandler::wait_for_async_operation(
            // 安全前提：script 活至呼叫完成；處理器在 WebView2 回呼前保持存活。
            Box::new(move |handler| unsafe {
                view.AddScriptToExecuteOnDocumentCreated(&script, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(|error, _id| error),
        )?;
        Ok(())
    }

    /// 測試用：把頁面畫面如 WebView2 所繪寫成 PNG 到 `path`（看頁面實際顯示甚麼）。
    #[cfg(test)]
    pub fn capture_png(&self, path: &Path) -> Result<(), Error> {
        use webview2_com::CapturePreviewCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
        let stream = png_file_stream(path)?;
        let view = self.view.clone();
        CapturePreviewCompletedHandler::wait_for_async_operation(
            // 安全前提：串流活在閉包裏直至呼叫完成；處理器在 WebView2 回呼前保持存活。
            Box::new(move |handler| unsafe {
                view.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(|error| error),
        )?;
        Ok(())
    }

    /// 在頁面執行 `script` 而不等待：WebView2 拿到結果後以 JSON 交給 `done`
    /// （腳本跑不起來則不交）。
    pub fn run_script(&self, script: &str, done: impl FnOnce(String) + 'static) -> windows::core::Result<()> {
        use webview2_com::ExecuteScriptCompletedHandler;
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |error, json| {
            if error.is_ok() {
                done(json);
            }
            Ok(())
        }));
        // 安全前提：腳本字串為呼叫期間的本地值；WebView2 自行持有處理器的引用。
        unsafe { self.view.ExecuteScript(&HSTRING::from(script), &handler) }
    }

    /// 測試用：在頁面執行 `script` 並等其 JSON 結果（量度頁面排版）。
    #[cfg(test)]
    pub fn evaluate(&self, script: &str) -> Result<String, Error> {
        use webview2_com::ExecuteScriptCompletedHandler;
        let view = self.view.clone();
        let script = HSTRING::from(script);
        let (result, written) = string_slot();
        ExecuteScriptCompletedHandler::wait_for_async_operation(
            // 安全前提：script 活至呼叫完成；處理器在 WebView2 回呼前保持存活。
            Box::new(move |handler| unsafe {
                view.ExecuteScript(&script, &handler).map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |error, json| {
                *written.borrow_mut() = json;
                error
            }),
        )?;
        Ok(result.take())
    }

    /// 把 `folder` 供應在 `https://{host_name}/`，只供由該處載入的頁面取用。
    pub fn map_folder(&self, host_name: &str, folder: &Path) -> windows::core::Result<()> {
        self.map_folder_with_access(host_name, folder, false)
    }

    /// 停止在 `https://{host_name}/` 供應任何東西（先前映射在該處的資料夾，
    /// 如玩家的音樂資料夾隨遊戲更換而撤下）。
    pub fn unmap_folder(&self, host_name: &str) {
        // 安全前提：WebView 隨 self 存活；名稱字串活至呼叫完成。
        unsafe {
            if let Ok(view) = self.view.cast::<ICoreWebView2_3>() {
                let _ = view.ClearVirtualHostNameToFolderMapping(&HSTRING::from(host_name));
            }
        }
    }

    /// 把 `folder` 供應在 `https://{host_name}/` 供 WebView 的任何頁面取用，
    /// 跨來源擷取亦可（地圖磚塊由 MapLibre 的 worker 自駕駛室頁擷取）。
    pub fn map_folder_to_any_page(&self, host_name: &str, folder: &Path) -> windows::core::Result<()> {
        self.map_folder_with_access(host_name, folder, true)
    }

    fn map_folder_with_access(&self, host_name: &str, folder: &Path, any_page: bool) -> windows::core::Result<()> {
        // WebView2 不供應 Windows 長路徑形式（`\\?\C:\…`，已安裝版本自身資料夾正是此形）
        // 命名的資料夾：每個檔案都以 ERR_INVALID_URL 失敗。改用平常寫法即可。
        let folder = yestplay_setup::places::plain(folder);
        let access = if any_page {
            COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW
        } else {
            COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS
        };
        // 安全前提：WebView 隨 self 存活；字串活至呼叫完成。
        unsafe {
            self.view.cast::<ICoreWebView2_3>()?.SetVirtualHostNameToFolderMapping(
                &HSTRING::from(host_name),
                &HSTRING::from(folder.as_os_str()),
                access,
            )
        }
    }

    pub fn navigate(&self, url: &str) -> windows::core::Result<()> {
        // 安全前提：WebView 隨 self 存活；網址字串活至呼叫完成。
        unsafe { self.view.Navigate(&HSTRING::from(url)) }
    }

    pub fn navigate_to_string(&self, html: &str) -> windows::core::Result<()> {
        // 安全前提：WebView 隨 self 存活；頁面字串活至呼叫完成。
        unsafe { self.view.NavigateToString(&HSTRING::from(html)) }
    }

    /// 自上次呼叫以來頁面寄來的訊息，最舊在前，取走後清空。
    pub fn take_page_messages(&self) -> Vec<String> {
        std::mem::take(&mut self.inbox.borrow_mut())
    }

    pub fn post_json(&self, json: &str) -> windows::core::Result<()> {
        // 安全前提：WebView 隨 self 存活；訊息字串活至呼叫完成。
        unsafe { self.view.PostWebMessageAsJson(&HSTRING::from(json)) }
    }

    /// 把滑鼠輸入送進頁面，位置為頁面像素座標的 `point`
    /// （`data` 為滾輪增量，或哪個 X 按鈕）。
    pub fn send_mouse(
        &self,
        kind: COREWEBVIEW2_MOUSE_EVENT_KIND,
        keys: COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS,
        data: u32,
        point: POINT,
    ) -> windows::core::Result<()> {
        // 安全前提：合成控制器隨 self 存活；只傳純值。
        unsafe { self.comp_ctl.SendMouseInput(kind, keys, data, point) }
    }

    /// 此 WebView 設定檔會送往 `uri` 的全部 cookie（等 WebView2 回答後讀回）。
    pub fn cookies(&self, uri: &str) -> Result<Vec<Cookie>, Error> {
        use webview2_com::GetCookiesCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_COOKIE_SAME_SITE_KIND, ICoreWebView2_2};
        // 安全前提：WebView 自己的 cookie 管理器，隨其存活。
        let manager = unsafe { self.view.cast::<ICoreWebView2_2>()?.CookieManager()? };
        let uri = HSTRING::from(uri);
        let read: Rc<RefCell<Vec<Cookie>>> = Rc::default();
        let into = read.clone();
        GetCookiesCompletedHandler::wait_for_async_operation(
            // 安全前提：uri 活至呼叫完成；處理器在 WebView2 回呼前保持存活。
            Box::new(move |handler| unsafe {
                manager.GetCookies(&uri, &handler).map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |error, list| {
                error?;
                let Some(list) = list else { return Ok(()) };
                // 安全前提：清單由 WebView2 交出，在其計數範圍內讀取；每個 cookie 的
                // 字串為 CoTaskMem（由 CoTaskMemPWSTR 釋放），其餘為純值。
                unsafe {
                    let mut count = 0;
                    list.Count(&mut count)?;
                    for at in 0..count {
                        let cookie = list.GetValueAtIndex(at)?;
                        let mut expires = 0.0;
                        let _ = cookie.Expires(&mut expires);
                        let mut same_site = COREWEBVIEW2_COOKIE_SAME_SITE_KIND::default();
                        let _ = cookie.SameSite(&mut same_site);
                        into.borrow_mut().push(Cookie {
                            name: read_cookie_text(&|value| cookie.Name(value)),
                            value: read_cookie_text(&|value| cookie.Value(value)),
                            domain: read_cookie_text(&|value| cookie.Domain(value)),
                            path: read_cookie_text(&|value| cookie.Path(value)),
                            expires,
                            http_only: read_cookie_flag(&|value| cookie.IsHttpOnly(value)),
                            secure: read_cookie_flag(&|value| cookie.IsSecure(value)),
                            session: read_cookie_flag(&|value| cookie.IsSession(value)),
                            same_site: same_site.0,
                        });
                    }
                }
                Ok(())
            }),
        )?;
        Ok(read.take())
    }

    /// 把 `cookies` 加入此 WebView 的設定檔（同名、同域、同路徑者即更新）。
    pub fn add_cookies(&self, cookies: &[Cookie]) -> windows::core::Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_COOKIE_SAME_SITE_KIND, ICoreWebView2_2};
        // 安全前提：WebView 自己的 cookie 管理器隨其存活；字串活至每次呼叫完成。
        unsafe {
            let manager = self.view.cast::<ICoreWebView2_2>()?.CookieManager()?;
            for cookie in cookies {
                let made = manager.CreateCookie(
                    &HSTRING::from(&cookie.name),
                    &HSTRING::from(&cookie.value),
                    &HSTRING::from(&cookie.domain),
                    &HSTRING::from(&cookie.path),
                )?;
                if !cookie.session {
                    made.SetExpires(cookie.expires)?;
                }
                made.SetIsHttpOnly(cookie.http_only)?;
                made.SetIsSecure(cookie.secure)?;
                made.SetSameSite(COREWEBVIEW2_COOKIE_SAME_SITE_KIND(cookie.same_site))?;
                manager.AddOrUpdateCookie(&made)?;
            }
        }
        Ok(())
    }

    /// 頁面繪製的縮放，如螢幕的縮放：其 CSS 像素佔 WebView 像素的倍數，
    /// 即頁面自己的像素比（`devicePixelRatio`），邊界仍以 WebView 像素計。
    pub fn set_rasterization_scale(&self, scale: f64) -> windows::core::Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller3;
        // 安全前提：控制器隨 self 存活；只寫純值。
        unsafe { self.ctl.cast::<ICoreWebView2Controller3>()?.SetRasterizationScale(scale) }
    }

    /// 頁面縮放：其 CSS 像素佔 WebView 像素的倍數（令網頁文字大如駕駛室自身文字）。
    pub fn set_zoom(&self, zoom: f64) -> windows::core::Result<()> {
        // 安全前提：控制器隨 self 存活；只寫純值。
        unsafe { self.ctl.SetZoomFactor(zoom) }
    }

    /// 在頁面執行一個 Chrome DevTools Protocol 方法（`params` 為其 JSON），不等回答。
    pub fn devtools(&self, method: &str, params: &str) -> windows::core::Result<()> {
        use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
        let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_error, _json| Ok(())));
        // 安全前提：字串為呼叫期間的本地值；WebView2 自行持有處理器的引用。
        unsafe { self.view.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(params), &handler) }
    }

    /// 呼叫一個 DevTools Protocol 方法並等其回答（JSON）。
    pub fn devtools_answer(&self, method: &str, params: &str) -> Result<String, Error> {
        use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
        let view = self.view.clone();
        let (method, params) = (HSTRING::from(method), HSTRING::from(params));
        let (result, written) = string_slot();
        CallDevToolsProtocolMethodCompletedHandler::wait_for_async_operation(
            // 安全前提：字串活至呼叫完成；處理器在 WebView2 回呼前保持存活。
            Box::new(move |handler| unsafe {
                view.CallDevToolsProtocolMethod(&method, &params, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |error, json| {
                *written.borrow_mut() = json;
                error
            }),
        )?;
        Ok(result.take())
    }

    /// 把頁面畫面如 WebView2 所繪寫成 PNG 到 `path`，不等待：
    /// 寫畢（`true`）或失敗時呼叫 `done`。
    pub fn capture_png_later(&self, path: &Path, done: impl FnOnce(bool) + 'static) -> Result<(), Error> {
        use webview2_com::CapturePreviewCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
        let stream = png_file_stream(path)?;
        let mut done = Some(done);
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |error| {
            if let Some(done) = done.take() {
                done(error.is_ok());
            }
            Ok(())
        }));
        // 安全前提：串流為呼叫期間的本地值（WebView2 寫入期間自行持有引用，
        // 寫畢放開）；WebView2 自行持有處理器的引用。
        unsafe { self.view.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler)? };
        Ok(())
    }
}

impl Drop for OffscreenWebView {
    fn drop(&mut self) {
        // 安全前提：控制器在建立它的執行緒上關閉一次，之後才銷毀其宿主窗。
        unsafe {
            let _ = self.ctl.Close();
            let _ = DestroyWindow(self.host_hwnd);
        }
    }
}

// ---------------------------------------------------------------------------
// 私有 helper：幾何、分類、文字與環境建立
// ---------------------------------------------------------------------------

/// 一個供非同步回呼寫入字串、呼叫方事後取走的共享格，連同其寫入端副本。
fn string_slot() -> (Rc<RefCell<String>>, Rc<RefCell<String>>) {
    let slot = Rc::new(RefCell::new(String::new()));
    let writer = slot.clone();
    (slot, writer)
}

/// 現在起一年後的時刻（1970 年起計秒數）；系統時鐘異常時回 -1.0。
fn one_year_from_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|now| now.as_secs_f64() + 365.0 * 86_400.0)
        .unwrap_or(-1.0)
}

/// 開一個供寫入 PNG 的檔案串流（新建或覆寫）。
fn png_file_stream(path: &Path) -> windows::core::Result<windows::Win32::System::Com::IStream> {
    use windows::Win32::System::Com::{STGM_CREATE, STGM_WRITE};
    use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;
    // 安全前提：路徑活至呼叫完成；回傳的串流歸我們所有。
    unsafe { SHCreateStreamOnFileEx(&HSTRING::from(path.as_os_str()), (STGM_CREATE | STGM_WRITE).0, 0, true, None) }
}

/// 讀一個 cookie 的文字欄位：讀不到或空指標一律作空字串。
fn read_cookie_text(read: &dyn Fn(&mut PWSTR) -> windows::core::Result<()>) -> String {
    let mut value = PWSTR::null();
    if read(&mut value).is_err() || value.is_null() {
        return String::new();
    }
    CoTaskMemPWSTR::from(value).to_string()
}

/// 讀一個 cookie 的布林欄位：讀不到作假。
fn read_cookie_flag(read: &dyn Fn(&mut windows::core::BOOL) -> windows::core::Result<()>) -> bool {
    let mut value = windows::core::BOOL::default();
    read(&mut value).is_ok() && value.as_bool()
}

/// [`OffscreenWebView::fit`] 的幾何：把 `width` × `height` 等比放大至塞滿
/// `room` 的一邊為止，回傳放大後的頁面尺寸，以及縮回原尺寸所需的倍率。
/// 浮點運算次序與捨入方式不可更動，否則像素結果會漂移。
fn fit_geometry((room_width, room_height): (u32, u32), width: u32, height: u32) -> (u32, u32, f32) {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let grow = (room_width as f32 / width).min(room_height as f32 / height).max(1.0);
    ((width * grow).round() as u32, (height * grow).round() as u32, 1.0 / grow)
}

/// WebView2 程序失效對宿主的意義（依微軟指引：頁面程序退出或掛起後重新載入，
/// 瀏覽器程序退出後重建 WebView；其餘程序 WebView2 自行重啟，
/// 無框架的頁面亦不關心框架程序）。
fn classify_failure(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> Option<Failure> {
    match kind {
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => Some(Failure::Browser),
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
        | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => Some(Failure::Page),
        _ => None,
    }
}

/// 日誌裏的頁面網址只留主機名（`https://www.youtube.com/watch?v=…` → `www.youtube.com`）。
fn log_host(address: &str) -> &str {
    let after_scheme = match address.find("://") {
        Some(at) => &address[at + 3..],
        None => address,
    };
    let end = after_scheme.find(['/', '?', '#']).unwrap_or(after_scheme.len());
    &after_scheme[..end]
}

/// 頁面載入失敗的原因，如 WebView2 所報，譯作日誌用語。
pub(crate) fn web_error(
    status: webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_ERROR_STATUS,
) -> String {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    let wording: Option<&str> = match status {
        COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED => Some("host name not resolved"),
        COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT => Some("can't connect"),
        COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE => Some("server unreachable"),
        COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT => Some("timed out"),
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED => Some("connection aborted"),
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET => Some("connection reset"),
        COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED => Some("disconnected"),
        COREWEBVIEW2_WEB_ERROR_STATUS_ERROR_HTTP_INVALID_SERVER_RESPONSE => Some("invalid server response"),
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID
        | COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS => Some("certificate refused"),
        COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED => Some("cancelled"),
        COREWEBVIEW2_WEB_ERROR_STATUS_REDIRECT_FAILED => Some("redirect failed"),
        COREWEBVIEW2_WEB_ERROR_STATUS_VALID_PROXY_AUTHENTICATION_REQUIRED => Some("proxy sign-in required"),
        _ => None,
    };
    match wording {
        Some(text) => text.to_owned(),
        None => format!("error {}", status.0),
    }
}

/// WebView 的哪個程序失效了，如 WebView2 所報，譯作日誌用語。
fn describe_process_failure(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> String {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    let wording: Option<&str> = match kind {
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => Some("the browser exited"),
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => Some("the page's process exited"),
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => Some("the page stopped responding"),
        COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => Some("a frame's process exited"),
        COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => Some("the GPU process exited"),
        _ => None,
    };
    match wording {
        Some(text) => text.to_owned(),
        None => format!("kind {}", kind.0),
    }
}

/// 從錯誤裏取出其 HRESULT（若它本是 Windows 或 WebView2 的錯誤）。
fn hresult_of(error: &Error) -> Option<windows::core::HRESULT> {
    if let Some(webview2_com::Error::WindowsError(inner)) = error.downcast_ref::<webview2_com::Error>() {
        return Some(inner.code());
    }
    error.downcast_ref::<windows::core::Error>().map(windows::core::Error::code)
}

/// `error` 是否 WebView2 的「狀態無效」（`HRESULT_FROM_WIN32(ERROR_INVALID_STATE)`）：
/// 同一設定檔已有另一套選項的瀏覽器在跑，重啟亦改變不了。
/// 微軟範例程式在其餘失效後會重新啟動 WebView2，此種則不會。
pub fn invalid_state(error: &Error) -> bool {
    const INVALID_STATE: windows::core::HRESULT = windows::core::HRESULT(0x8007_139F_u32 as i32);
    hresult_of(error) == Some(INVALID_STATE)
}

/// 組裝瀏覽器啟動參數：關遮擋與背景節流、允許無手勢自動播放，
/// 末尾接上選定的 GPU 參數（若有）。字串內容與次序不可更動。
fn browser_arguments() -> String {
    // Chromium 會節流甚至停止隱藏／被遮擋視窗的渲染；我們的視窗永不顯示。
    let mut arguments = "--disable-features=CalculateNativeWinOcclusion --disable-background-timer-throttling \
                         --disable-renderer-backgrounding --disable-backgrounding-occluded-windows"
        .to_string();
    // 頁面無須先被點擊即可播放聲音（宿主自己的播放器按駕駛室指示播放）。
    arguments.push_str(" --autoplay-policy=no-user-gesture-required");
    // 繪製所用的 GPU（graphics 模組選定）。
    if let Some(gpu) = grab(&CHOSEN_GPU_ARG).as_deref() {
        arguments = format!("{arguments} {gpu}");
    }
    arguments
}

/// 以 `user_data` 為設定檔資料夾建立 WebView2 環境，等其就緒才返回。
fn make_environment(user_data: &Path) -> Result<ICoreWebView2Environment, Error> {
    let options = CoreWebView2EnvironmentOptions::default();
    // 安全前提：選項物件歸我們所有且存活；參數為普通字串。
    unsafe {
        options.set_additional_browser_arguments(browser_arguments());
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let user_data = HSTRING::from(user_data.as_os_str());

    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        // 安全前提：設定檔資料夾與選項活至呼叫完成；處理器在 WebView2 回呼前保持存活。
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &user_data, &options, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |error, environment| {
            error?;
            tx.send(environment.ok_or_else(|| windows::core::Error::from(E_POINTER))).expect("send environment");
            Ok(())
        }),
    )?;
    Ok(rx.recv()??)
}

/// 在 `host` 宿主窗上建立合成控制器，等其就緒才返回。
fn make_composition_controller(
    environment: &ICoreWebView2Environment3,
    host: HWND,
) -> Result<ICoreWebView2CompositionController, Error> {
    let environment = environment.clone();
    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2CompositionControllerCompletedHandler::wait_for_async_operation(
        // 安全前提：host 為 WebView 存活中的宿主窗；處理器在 WebView2 回呼前保持存活。
        Box::new(move |handler| unsafe {
            environment
                .CreateCoreWebView2CompositionController(host, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |error, controller| {
            error?;
            tx.send(controller.ok_or_else(|| windows::core::Error::from(E_POINTER))).expect("send controller");
            Ok(())
        }),
    )?;
    Ok(rx.recv()??)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_invalid_state_is_a_failure_starting_again_cant_help() {
        let code = |hresult: u32| windows::core::Error::from(windows::core::HRESULT(hresult as i32));
        let invalid: Error = Box::new(webview2_com::Error::WindowsError(code(0x8007_139F)));
        assert!(invalid_state(&invalid));
        let invalid: Error = Box::new(code(0x8007_139F));
        assert!(invalid_state(&invalid));
        // 玩家實例（2026-11-11）：逾時失效碼。
        let timed_out: Error = Box::new(webview2_com::Error::WindowsError(code(0x8007_05B4)));
        assert!(!invalid_state(&timed_out));
        assert!(!invalid_state(&Error::from("something else")));
    }

    #[test]
    fn logs_only_a_pages_host() {
        assert_eq!(log_host("https://www.youtube.com/watch?v=abc&t=1"), "www.youtube.com");
        assert_eq!(log_host("https://open.spotify.com"), "open.spotify.com");
        assert_eq!(log_host("https://music.apple.com?x=1"), "music.apple.com");
        assert_eq!(log_host("about:blank"), "about:blank");
    }

    /// 如宿主般供應並載入已建置的駕駛室頁（`YESTPLAY_UI`：含 `cabin.html` 的資料夾，如已安裝版），
    /// 看它自報甚麼：腳本有否跑起、途中全部錯誤。
    #[test]
    #[ignore = "loads a built cab page (YESTPLAY_UI)"]
    fn a_built_cab_page_runs() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        let Some(ui) = std::env::var_os("YESTPLAY_UI") else { panic!("YESTPLAY_UI: the built UI's folder") };
        // 安全前提：COM 在本測試自己的執行緒上、任何使用之前初始化一次。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        // 用專屬設定檔，或玩家的（YESTPLAY_PROFILE：其 `webview2` 資料夾，須先關閉程式）。
        let user_data = std::env::var_os("YESTPLAY_PROFILE").map_or_else(
            || std::env::temp_dir().join(format!("yestplay-built-cab-{}", std::process::id())),
            std::path::PathBuf::from,
        );
        let stage = Stage::new(1280, 720).unwrap();
        let view = OffscreenWebView::new(&stage, 1280, 720, &user_data).unwrap();
        view.add_startup_script(
            r#"window.__errors = [];
            addEventListener('error', (e) => __errors.push('error: ' + (e.message || (e.target && (e.target.src || e.target.href)) || e.type)), true);
            addEventListener('unhandledrejection', (e) => __errors.push('rejection: ' + String(e.reason && (e.reason.stack || e.reason))));
            const error = console.error.bind(console);
            console.error = (...a) => { __errors.push('console: ' + a.map(String).join(' ')); error(...a) };"#,
        )
        .unwrap();
        view.map_folder("yestplay.cabin", Path::new(&ui)).unwrap();
        view.navigate("https://yestplay.cabin/cabin.html").unwrap();
        // 如宿主運行時（crate::run）：地圖與玩家自訂外觀的資料夾，隨頁面載入映射。
        for (host, name) in [("yestplay.maps", "maps"), ("yestplay.customize", "customize")] {
            let dir = std::env::temp_dir().join(format!("yestplay-built-cab-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            view.map_folder_to_any_page(host, &dir).unwrap();
        }
        let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while std::time::Instant::now() < until {
            crate::pump_messages();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let state = view
            .evaluate(
                r#"({ url: location.href, ready: document.readyState, root: document.getElementById('root')?.innerHTML.length,
                     shell: !!document.querySelector('.shell'), errors: window.__errors })"#,
            )
            .unwrap();
        println!("page messages: {:?}\n{state}", view.take_page_messages());
    }

    /// 登出：頁面設下的 cookie 在 `delete_cookies` 返回後即消失，緊接載入的頁面亦然
    /// （專屬設定檔；無真實登入）。
    #[test]
    #[ignore = "runs WebView2"]
    fn a_page_loaded_after_deleting_the_cookies_has_none() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全前提：COM 在本測試自己的執行緒上、任何使用之前初始化一次。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let root = std::env::temp_dir().join(format!("yestplay-cookies-{}", std::process::id()));
        let site = root.join("site");
        std::fs::create_dir_all(&site).unwrap();
        std::fs::write(site.join("index.html"), "<!doctype html><title>cookies</title>").unwrap();
        let stage = Stage::new(320, 200).unwrap();
        let view = OffscreenWebView::new(&stage, 320, 200, &root.join("profile")).unwrap();
        view.map_folder("yestplay.cookies", &site).unwrap();
        let pump = |seconds: f64| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        view.navigate("https://yestplay.cookies/index.html").unwrap();
        pump(2.0);
        view.evaluate("document.cookie = 'signed=in; max-age=3600; path=/'").unwrap();
        view.navigate("https://yestplay.cookies/index.html").unwrap();
        pump(1.5);
        assert!(view.evaluate("document.cookie").unwrap().contains("signed=in"), "the cookie wasn't kept");
        view.delete_cookies().unwrap();
        view.navigate("https://yestplay.cookies/index.html").unwrap();
        pump(1.5);
        assert_eq!(view.evaluate("document.cookie").unwrap(), "\"\"", "a cookie outlived the sign-out");
    }

    /// 駕駛室輪流在電腦每張 GPU 上繪製（graphics 模組），共用一個設定檔，如搬移 GPU 時：
    /// 每個 WebView2 都待上一個的瀏覽器退出後才啟動，頁面 WebGL 落在指定 GPU 上
    /// （其渲染器名稱可證）。只有一張 GPU 的電腦只驗那張。
    #[test]
    #[ignore = "runs WebView2 on each GPU"]
    fn draws_on_the_gpu_it_is_told() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全前提：COM 在本測試自己的執行緒上、任何使用之前初始化一次。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let profile = std::env::temp_dir().join(format!("yestplay-gpu-{}", std::process::id()));
        let pump = |seconds: f64| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let renderer = "(() => { const gl = document.createElement('canvas').getContext('webgl'); \
            const info = gl.getExtension('WEBGL_debug_renderer_info'); \
            return gl.getParameter(info.UNMASKED_RENDERER_WEBGL) })()";
        let adapters = crate::graphics::adapters();
        assert!(!adapters.is_empty(), "no GPU listed");
        // 每張 GPU 各一次，最後回到第一張：搬回去亦須可行。
        for adapter in adapters.iter().chain(adapters.first()) {
            draw_on(Some(crate::graphics::browser_argument(adapter.luid)));
            let stage = Stage::new(320, 200).unwrap();
            let view = OffscreenWebView::new(&stage, 320, 200, &profile).unwrap();
            view.navigate_to_string("<!doctype html><title>gpu</title>").unwrap();
            pump(2.0);
            let drawn = view.evaluate(renderer).unwrap();
            println!("asked for {}: {drawn}", adapter.name);
            // 渲染器名稱帶 GPU 的 PCI 裝置編號（ANGLE 的「…RTX 4080 SUPER (0x00002702)…」），
            // 與配接器編號（「10de:2702:…」）對應。
            let device = adapter.id.split(':').nth(1).unwrap();
            assert!(
                drawn.to_lowercase().contains(&format!("(0x0000{device})")),
                "asked for {}, drawn on {drawn}",
                adapter.name
            );
            drop(view);
            drop(stage);
            pump(0.5);
            wait_for_browsers(std::time::Duration::from_secs(10));
        }
        draw_on(None);
    }

    /// 貨車喇叭（cab_sound.js）跟隨頁面先後由一個元素、另一個元素、再回到第一個元素播放
    /// （如 Spotify 播放器暫停前後）：聲音經喇叭持續、不曾靜默。
    /// 純音訊正弦音、專屬設定檔；靜音播放（喇叭仍量度得到）。
    #[test]
    #[ignore = "runs WebView2"]
    fn the_speakers_follow_a_page_back_to_an_element_it_played_before() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全前提：COM 在本測試自己的執行緒上、任何使用之前初始化一次。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let root = std::env::temp_dir().join(format!("yestplay-speakers-switch-{}", std::process::id()));
        let site = root.join("site");
        std::fs::create_dir_all(&site).unwrap();
        // 十秒 440 Hz 正弦音，16 位元單聲道、44.1 kHz。
        let rate = 44_100u32;
        let samples: Vec<u8> = (0..rate * 10)
            .flat_map(|i| {
                (((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 12_000.0) as i16).to_le_bytes()
            })
            .collect();
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        for value in [16u32, 1 | (1 << 16), rate, rate * 2, 2 | (16 << 16)] {
            wav.extend_from_slice(&value.to_le_bytes());
        }
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        wav.extend_from_slice(&samples);
        std::fs::write(site.join("tone.wav"), wav).unwrap();
        let speakers = serde_json::to_string(&crate::speakers::in_truck("scania.s_2016").unwrap()).unwrap();
        std::fs::write(
            site.join("index.html"),
            format!(
                "<!doctype html><audio id=a src=tone.wav loop></audio><audio id=b src=tone.wav loop></audio><script>{}\n\
                 let now = null\n\
                 const cab = window.yestplayCabSound(() => now)\n\
                 cab.speakers({speakers})\n\
                 cab.head({{ x: -0.47, y: 1.33, z: 0.32, heading: 0, pitch: 0 }})\n\
                 window.playFrom = (id) => {{ for (const e of document.querySelectorAll('audio')) e.pause(); now = document.getElementById(id); now.play(); cab.tick() }}\n\
                 setInterval(() => cab.tick(), 250)\n\
                 window.level = () => cab.level()\n\
                 </script>",
                include_str!("cab_sound.js")
            ),
        )
        .unwrap();
        let stage = Stage::new(320, 200).unwrap();
        let view = OffscreenWebView::new(&stage, 320, 200, &root.join("profile")).unwrap();
        view.set_muted(true).unwrap();
        view.map_folder("yestplay.speakers", &site).unwrap();
        let pump = |seconds: f64| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        view.navigate("https://yestplay.speakers/index.html").unwrap();
        pump(2.0);
        let mut heard = Vec::new();
        for id in ["a", "b", "a"] {
            view.evaluate(&format!("playFrom('{id}')")).unwrap();
            pump(1.5);
            let level = view.evaluate("JSON.stringify(window.level() ?? null)").unwrap();
            println!("playing from {id}: {level}");
            let ears: Vec<f64> = serde_json::from_str::<String>(&level)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
            heard.push(ears.iter().take(2).any(|ear| *ear > 0.0005));
        }
        assert_eq!(heard, [true, true, true], "silent through the speakers at some point (a, b, then a again)");
    }

    #[test]
    fn fits_a_small_view_in_its_own_shape() {
        // 16:9 卡片放 16:9 螢幕：整屏、縮小顯示。
        assert_eq!(fit_geometry((1280, 720), 142, 80), (1278, 720, 80.0 / 720.0));
        // 16:9 卡片放較方螢幕：與螢幕同寬、保持卡片形狀。
        let (w, h, scale) = fit_geometry((1024, 768), 160, 90);
        assert_eq!((w, h), (1024, 576));
        assert!((w as f32 * scale - 160.0).abs() < 0.5 && (h as f32 * scale - 90.0).abs() < 0.5);
        // 永不放大過螢幕，亦不縮小至視圖自身尺寸以下。
        assert_eq!(fit_geometry((1280, 720), 2000, 1000).2, 1.0);
    }
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED,
    };

    #[test]
    fn reloads_after_the_page_fails_and_starts_over_after_the_browser_does() {
        assert_eq!(classify_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED), Some(Failure::Page));
        assert_eq!(classify_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE), Some(Failure::Page));
        assert_eq!(classify_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED), Some(Failure::Browser));
        // GPU 程序由 WebView2 自行重啟；頁面沒有框架。
        assert_eq!(classify_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED), None);
        assert_eq!(classify_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED), None);
        // 瀏覽器失效壓過頁面失效。
        assert_eq!(Some(Failure::Page).max(Some(Failure::Browser)), Some(Failure::Browser));
    }

    #[test]
    fn fit_geometry_boundary_cases() {
        // 房間為零：放大倍率下限為 1，頁面保持原尺寸。
        assert_eq!(fit_geometry((0, 0), 10, 10), (10, 10, 1.0));
        // 視圖為零：先夾到 1x1 再放大塞滿房間。
        assert_eq!(fit_geometry((100, 100), 0, 0), (100, 100, 1.0 / 100.0));
        // 房間比視圖小：不縮小排版尺寸，倍率為 1。
        assert_eq!(fit_geometry((50, 50), 200, 100), (200, 100, 1.0));
        // 恰好塞滿：放大至房間尺寸。
        assert_eq!(fit_geometry((640, 480), 320, 240), (640, 480, 0.5));
    }

    #[test]
    fn log_host_boundary_cases() {
        assert_eq!(log_host(""), "");
        assert_eq!(log_host("https://"), "");
        assert_eq!(log_host("https://a.example/path?x=1#frag"), "a.example");
        assert_eq!(log_host("a.example/path"), "a.example");
        assert_eq!(log_host("a.example?x=1"), "a.example");
        assert_eq!(log_host("a.example#frag"), "a.example");
        // 無 scheme 而以斜線開頭：第一段為空。
        assert_eq!(log_host("//a.example/path"), "");
    }

    #[test]
    fn failure_ordering_and_wording() {
        assert!(Failure::Page < Failure::Browser);
        assert_eq!(Some(Failure::Browser).max(Some(Failure::Page)), Some(Failure::Browser));
        assert_eq!(None::<Failure>.max(Some(Failure::Page)), Some(Failure::Page));
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT, COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED,
            COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT,
        };
        assert_eq!(web_error(COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT), "timed out");
        assert_eq!(web_error(COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT), "can't connect");
        assert_eq!(web_error(COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED), "certificate refused");
        assert_eq!(
            describe_process_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED),
            "the browser exited"
        );
        assert_eq!(
            describe_process_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE),
            "the page stopped responding"
        );
    }

    #[test]
    fn invalid_state_rejects_other_codes() {
        let code = |hresult: u32| windows::core::Error::from(windows::core::HRESULT(hresult as i32));
        assert!(!invalid_state(&Error::from(code(0))));
        assert!(!invalid_state(&Error::from(code(0x8007_139E))));
        assert!(!invalid_state(&Error::from(code(0x8007_13A0))));
    }
}
