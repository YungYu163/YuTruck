//! 服務登入視窗：在桌面開啟服務自己的登入頁，使用與駕駛室頁面相同的
//! WebView2 設定檔，因此登入狀態兩邊共用。帳號資料不經過程式本身，
//! Cookie 由 WebView2 保管；程式只觀察視窗狀態：仍在登入、已回到服務
//! 頁面，或已被關閉。
//!
//! Apple Music 的登入是其播放器內的對話框，網址不隨登入改變，改由頁面
//! 內腳本開啟對話框並回報是否已登入。WebView 以合成視覺方式嵌入視窗，
//! 滑鼠訊息由視窗轉交，游標跟隨頁面，鍵盤由焦點決定。
//!
//! 本檔的 `unsafe` 集中於 Win32 與 WebView2 呼叫；呼叫前均已確認視窗、
//! 控制器與處理常式的存活期間及執行緒一致性，各處另有安全前提註解。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS, COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
    ICoreWebView2, ICoreWebView2CompositionController, ICoreWebView2Controller, ICoreWebView2Environment,
    ICoreWebView2Environment3,
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoTaskMemPWSTR,
    CreateCoreWebView2CompositionControllerCompletedHandler, CursorChangedEventHandler,
    NavigationCompletedEventHandler, WebMessageReceivedEventHandler, WindowCloseRequestedEventHandler,
};
use windows::UI::Composition::{Compositor, ContainerVisual, Desktop::DesktopWindowTarget};
use windows::Win32::Foundation::{E_POINTER, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetSystemMetrics, HCURSOR, HTCLIENT,
    IDC_ARROW, IsWindow, LoadCursorW, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SetCursor,
    SetForegroundWindow, ShowWindow, WINDOW_EX_STYLE, WM_ACTIVATE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS,
    WM_SIZE, WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use windows::core::{HSTRING, Interface, PWSTR, w};
use windows_numerics::Vector2;

use crate::webview;

/// 一個可登入的服務：登入頁、視窗標題、登入完成後回到的頁面，
/// 以及途中仍不算完成的中繼步驟或頁面回報腳本。
pub struct Site {
    pub sign_in: &'static str,
    pub title: &'static str,
    pub home: &'static str,
    pub not_yet: Option<&'static str>,
    pub page_says: Option<&'static str>,
}

/// YouTube 的 Google 登入，完成後回到 YouTube。
pub const YOUTUBE: Site = Site {
    sign_in: "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fwww.youtube.com%2F",
    title: "Sign in to YouTube - YestPlay",
    home: "https://www.youtube.com/",
    not_yet: Some("signin"),
    page_says: None,
};

/// YouTube Music 共用 YouTube 登入，只換視窗標題。
pub const YOUTUBE_MUSIC: Site = Site { title: "Sign in to YouTube Music - YestPlay", ..YOUTUBE };

/// Spotify 登入，完成後回到其網頁播放器。
pub const SPOTIFY: Site = Site {
    sign_in: "https://accounts.spotify.com/login?continue=https%3A%2F%2Fopen.spotify.com%2F",
    title: "Sign in to Spotify - YestPlay",
    home: "https://open.spotify.com/",
    not_yet: None,
    page_says: None,
};

/// Spotify 註冊，完成後以新帳號回到網頁播放器。
pub const SPOTIFY_SIGN_UP: Site = Site {
    sign_in: "https://www.spotify.com/signup?forward_url=https%3A%2F%2Fopen.spotify.com%2F",
    title: "Sign up for Spotify - YestPlay",
    home: "https://open.spotify.com/",
    not_yet: None,
    page_says: None,
};

/// Apple Music 登入：播放器內對話框，由腳本開啟並回報。
pub const APPLE_MUSIC: Site = Site {
    sign_in: "https://music.apple.com/",
    title: "Sign in to Apple Music - YestPlay",
    home: "https://music.apple.com/",
    not_yet: None,
    page_says: Some(include_str!("apple_music_sign_in.js")),
};
const WINDOW_CLASS: windows::core::PCWSTR = w!("WestPlaySignIn");
const WINDOW_SIZE: (i32, i32) = (520, 760);
const MSG_MOUSE_LEAVE: u32 = 0x02A3;

/// 系統箭頭游標，由 Windows 擁有，不需釋放。
fn arrow_cursor() -> Result<HCURSOR, webview::Error> {
    // 安全前提：以系統游標識別碼查詢，不涉及自有資源。
    Ok(unsafe { LoadCursorW(None, IDC_ARROW)? })
}

/// 登入視窗左上角位置：在主螢幕置中，螢幕太小時交由 Windows 決定。
fn window_origin() -> (i32, i32) {
    // 安全前提：純查詢呼叫，不傳指標。
    let (screen_width, screen_height) =
        unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    if screen_width > WINDOW_SIZE.0 && screen_height > WINDOW_SIZE.1 {
        ((screen_width - WINDOW_SIZE.0) / 2, (screen_height - WINDOW_SIZE.1) / 2)
    } else {
        (CW_USEDEFAULT, CW_USEDEFAULT)
    }
}

/// 已開啟視窗的 WebView 狀態，供視窗程序調整大小、轉交滑鼠與顯示游標。
struct WindowHost {
    handle_value: isize,
    controller: ICoreWebView2Controller,
    composition: ICoreWebView2CompositionController,
    visual_root: ContainerVisual,
    cursor: Cell<HCURSOR>,
    leave_tracking: Cell<bool>,
}

thread_local! {
    static OPEN_HOSTS: RefCell<Vec<Rc<WindowHost>>> = const { RefCell::new(Vec::new()) };
}

/// 以視窗控制代碼值找出對應的 WebView 狀態。
fn find_host(window: HWND) -> Option<Rc<WindowHost>> {
    OPEN_HOSTS.with(|host_state| host_state.borrow().iter().find(|h| h.handle_value == window.0 as isize).cloned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// 登入進度：進行中、已登入或視窗已關閉。
pub enum Progress {
    Signing,
    SignedIn,
    Closed,
}

/// 一個開啟中的登入視窗。
pub struct SignInWindow {
    window: HWND,
    host_state: Rc<WindowHost>,
    webview: ICoreWebView2,
    _target: DesktopWindowTarget,
    last_loaded_url: Rc<RefCell<String>>,
    site: &'static Site,
    page_closed: Rc<Cell<bool>>,
    page_reported_signed_in: Rc<Cell<bool>>,
}

impl SignInWindow {
    /// 在桌面前景開啟指定服務的登入視窗，使用該服務頁面的 WebView2 環境。
    pub fn open(environment: &ICoreWebView2Environment, site: &'static Site) -> Result<Self, webview::Error> {
        let instance = unsafe { GetModuleHandleW(None)? };
        let class = WNDCLASSW {
            lpfnWndProc: Some(signin_window_proc),
            hInstance: instance.into(),
            lpszClassName: WINDOW_CLASS,
            hCursor: arrow_cursor()?,
            ..Default::default()
        };
        // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
        unsafe { RegisterClassW(&class) };
        let (x, y) = window_origin();
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                WINDOW_CLASS,
                &HSTRING::from(site.title),
                WS_OVERLAPPEDWINDOW,
                x,
                y,
                WINDOW_SIZE.0,
                WINDOW_SIZE.1,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };
        match Self::attach_webview(environment, window, site) {
            Ok(this) => Ok(this),
            Err(e) => {
                // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
                unsafe {
                    let _ = DestroyWindow(window);
                }
                Err(e)
            }
        }
    }

    /// 把 WebView 嵌入視窗的合成視覺樹並導向登入頁。
    fn attach_webview(environment: &ICoreWebView2Environment, window: HWND, site: &'static Site) -> Result<Self, webview::Error> {
        let compositor = Compositor::new()?;
        let target =
            // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
            unsafe { compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(window, false)? };
        let visual_root = compositor.CreateContainerVisual()?;
        target.SetRoot(&visual_root)?;

        let environment: ICoreWebView2Environment3 = environment.cast()?;
        let (tx, rx) = mpsc::channel();
        CreateCoreWebView2CompositionControllerCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| unsafe {
                environment
                    .CreateCoreWebView2CompositionController(window, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |error, composition| {
                error?;
                tx.send(composition.ok_or_else(|| windows::core::Error::from(E_POINTER))).expect("send controller");
                Ok(())
            }),
        )?;
        let composition: ICoreWebView2CompositionController = rx.recv()??;
        let controller: ICoreWebView2Controller = composition.cast()?;
        // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
        unsafe { composition.SetRootVisualTarget(&visual_root)? };
        let webview = unsafe { controller.CoreWebView2()? };
        crate::webview::note_browser(&webview);

        let host_state = Rc::new(WindowHost {
            handle_value: window.0 as isize,
            controller,
            composition: composition.clone(),
            visual_root,
            cursor: Cell::new(arrow_cursor()?),
            leave_tracking: Cell::new(false),
        });
        OPEN_HOSTS.with(|all| all.borrow_mut().push(host_state.clone()));

        let cursor_host = host_state.clone();
        let handler = CursorChangedEventHandler::create(Box::new(move |sender, _| {
            if let Some(sender) = sender {
                let mut cursor = HCURSOR::default();
                if unsafe { sender.Cursor(&mut cursor) }.is_ok() {
                    cursor_host.cursor.set(cursor);
                    // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
                    unsafe { SetCursor(Some(cursor)) };
                }
            }
            Ok(())
        }));
        let mut registration_token = 0;
        // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
        unsafe { composition.add_CursorChanged(&handler, &mut registration_token)? };

        let last_loaded_url = Rc::new(RefCell::new(String::new()));
        let state_sink = last_loaded_url.clone();
        let handler = NavigationCompletedEventHandler::create(Box::new(move |webview, _args| {
            if let Some(webview) = webview {
                let mut source = PWSTR::null();
                if unsafe { webview.Source(&mut source) }.is_ok() {
                    *state_sink.borrow_mut() = webview2_com::CoTaskMemPWSTR::from(source).to_string();
                }
            }
            Ok(())
        }));
        let mut registration_token = 0;
        // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
        unsafe { webview.add_NavigationCompleted(&handler, &mut registration_token)? };

        let page_reported_signed_in = Rc::new(Cell::new(false));
        if let Some(script) = site.page_says {
            let target = webview.clone();
            let script = HSTRING::from(script);
            AddScriptToExecuteOnDocumentCreatedCompletedHandler::wait_for_async_operation(
                Box::new(move |handler| unsafe {
                    target
                        .AddScriptToExecuteOnDocumentCreated(&script, &handler)
                        .map_err(webview2_com::Error::WindowsError)
                }),
                Box::new(|error, _id| error),
            )?;
            let report_sink = page_reported_signed_in.clone();
            let handler = WebMessageReceivedEventHandler::create(Box::new(move |_webview, args| {
                if let Some(args) = args {
                    let mut message = PWSTR::null();
                    if unsafe { args.WebMessageAsJson(&mut message) }.is_ok()
                        && message_reports_signed_in(&CoTaskMemPWSTR::from(message).to_string())
                    {
                        report_sink.set(true);
                    }
                }
                Ok(())
            }));
            let mut registration_token = 0;
            // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
            unsafe { webview.add_WebMessageReceived(&handler, &mut registration_token)? };
        }

        let page_closed = Rc::new(Cell::new(false));
        let state_sink = page_closed.clone();
        let handler = WindowCloseRequestedEventHandler::create(Box::new(move |_webview, _args| {
            state_sink.set(true);
            Ok(())
        }));
        let mut registration_token = 0;
        // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
        unsafe { webview.add_WindowCloseRequested(&handler, &mut registration_token)? };

        let this = Self { window, host_state, webview, _target: target, last_loaded_url, site, page_closed, page_reported_signed_in };
        // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
        unsafe {
            resize_to_client(window, &this.host_state);
            this.host_state.controller.SetIsVisible(true)?;
            this.webview.Navigate(&HSTRING::from(site.sign_in))?;
            let _ = ShowWindow(window, SW_SHOW);
        }
        this.bring_forward();
        Ok(this)
    }

    /// 把視窗帶到前景並讓頁面取得鍵盤焦點。
    pub fn bring_forward(&self) {
        // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
        unsafe {
            let _ = SetForegroundWindow(self.window);
            let _ = self.host_state.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }

    /// 目前登入進度。
    pub fn progress(&self) -> Progress {
        if self.page_closed.get() || !unsafe { IsWindow(Some(self.window)) }.as_bool() {
            return Progress::Closed;
        }
        match (self.page_reported_signed_in.get(), self.site.page_says.is_some()) {
            (true, _) => Progress::SignedIn,
            (false, true) => Progress::Signing,
            (false, false) => progress_for_url(self.site, &self.last_loaded_url.borrow()),
        }
    }
}

/// 依最後載入完成的網址判斷進度：回到服務頁面才算登入完成，
/// 中繼步驟頁面仍算進行中。
fn progress_for_url(site: &Site, last_loaded_url: &str) -> Progress {
    let Some(path) = last_loaded_url.strip_prefix(site.home) else {
        return Progress::Signing;
    };
    let still_on_step = site.not_yet.is_some_and(|step| path.starts_with(step));
    if still_on_step { Progress::Signing } else { Progress::SignedIn }
}

/// 頁面訊息是否回報已登入（`{"signedIn":true}`）。
fn message_reports_signed_in(message: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(message) else {
        return false;
    };
    value.get("signedIn").and_then(serde_json::Value::as_bool) == Some(true)
}

/// 讓 WebView 覆蓋整個視窗客戶區。
unsafe fn resize_to_client(window: HWND, host_state: &WindowHost) {
    let mut bounds = RECT::default();
    // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
    unsafe {
        if GetClientRect(window, &mut bounds).is_ok() {
            let size = Vector2 { X: (bounds.right - bounds.left) as f32, Y: (bounds.bottom - bounds.top) as f32 };
            let _ = host_state.visual_root.SetSize(size);
            let _ = host_state.controller.SetBounds(bounds);
        }
    }
}

impl Drop for SignInWindow {
    fn drop(&mut self) {
        let window = self.window.0 as isize;
        OPEN_HOSTS.with(|host_state| host_state.borrow_mut().retain(|h| h.handle_value != window));
        // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
        unsafe {
            let _ = self.host_state.controller.Close();
            if IsWindow(Some(self.window)).as_bool() {
                let _ = DestroyWindow(self.window);
            }
        }
    }
}

/// 登入視窗的視窗程序：大小、焦點、游標與滑鼠訊息處理。
unsafe extern "system" fn signin_window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(host_state) = find_host(window) else {
        return unsafe { DefWindowProcW(window, message, wparam, lparam) };
    };
    match message {
        WM_SIZE => {
            // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
            unsafe { resize_to_client(window, &host_state) };
            LRESULT(0)
        }
        WM_SETFOCUS | WM_ACTIVATE => {
            let _ = unsafe { host_state.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
            // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }
        WM_SETCURSOR if (lparam.0 & 0xffff) as u32 == HTCLIENT => {
            // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
            unsafe { SetCursor(Some(host_state.cursor.get())) };
            LRESULT(1)
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN
        | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP | WM_MOUSEWHEEL | WM_MOUSEHWHEEL | MSG_MOUSE_LEAVE => {
            // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
            unsafe { forward_mouse_message(window, &host_state, message, wparam, lparam) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// 滑鼠訊息座標：低高兩字各為有號 16 位元。
fn point_from_lparam(lparam: LPARAM) -> POINT {
    POINT { x: (lparam.0 & 0xffff) as i16 as i32, y: ((lparam.0 >> 16) & 0xffff) as i16 as i32 }
}

/// 滑鼠訊息的按鍵狀態在 `wparam` 低字。
fn keys_from_wparam(wparam: WPARAM) -> COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS {
    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS((wparam.0 & 0xffff) as i32)
}

/// 滾輪轉動量或 X 按鈕編號在 `wparam` 高字，其餘訊息為零。
fn extra_mouse_data(message: u32, wparam: WPARAM) -> u32 {
    match message {
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_XBUTTONDOWN | WM_XBUTTONUP => {
            ((wparam.0 >> 16) & 0xffff) as i16 as i32 as u32
        }
        _ => 0,
    }
}

/// 把視窗滑鼠訊息轉交 WebView；按住按鈕時捕捉滑鼠，拖出視窗仍能結束。
unsafe fn forward_mouse_message(window: HWND, host_state: &WindowHost, message: u32, wparam: WPARAM, lparam: LPARAM) {
    let mut point = point_from_lparam(lparam);
    let keys = keys_from_wparam(wparam);
    let data = extra_mouse_data(message, wparam);
    // 安全前提：視窗與控制器在此執行緒上存活，參數皆為區域值或靜態字串。
    unsafe {
        match message {
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let _ = ScreenToClient(window, &mut point);
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
                SetCapture(window);
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => {
                let _ = ReleaseCapture();
            }
            WM_MOUSEMOVE if !host_state.leave_tracking.get() => {
                let mut leave = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: window,
                    dwHoverTime: 0,
                };
                if TrackMouseEvent(&mut leave).is_ok() {
                    host_state.leave_tracking.set(true);
                }
            }
            MSG_MOUSE_LEAVE => host_state.leave_tracking.set(false),
            _ => {}
        }
        let _ = host_state.composition.SendMouseInput(COREWEBVIEW2_MOUSE_EVENT_KIND(message as i32), keys, data, point);
    }
}

/// 登入視窗關閉後，等待服務頁面確認已登入的最長時間。
pub const CONFIRM_WAIT: Duration = Duration::from_secs(20);

#[derive(Debug, Default)]
/// 登入視窗已關閉但仍在確認的狀態：等服務頁面回報已登入或逾時。
pub struct Confirming(Cell<Option<Instant>>);

impl Confirming {
    /// 開始確認計時。
    pub fn start(&self) {
        self.0.set(Some(Instant::now()));
    }

    /// 確認是否剛結束：頁面已回報登入，或等待逾時。
    pub fn ended(&self, signed_in: Option<bool>) -> bool {
        let Some(since) = self.0.get() else { return false };
        let confirmed = signed_in == Some(true);
        let timed_out = since.elapsed() >= CONFIRM_WAIT;
        if confirmed || timed_out {
            self.0.set(None);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirms_a_sign_in_once_the_page_says_so() {
        let confirming = Confirming::default();
        assert!(!confirming.ended(Some(true)), "nothing to confirm before the window closed");
        confirming.start();
        assert!(!confirming.ended(None));
        assert!(!confirming.ended(Some(false)));
        assert!(confirming.ended(Some(true)));
        assert!(!confirming.ended(Some(true)), "ended once");
    }

    #[test]
    fn is_signed_in_once_back_on_youtube() {
        assert_eq!(progress_for_url(&YOUTUBE, YOUTUBE.sign_in), Progress::Signing);
        assert_eq!(
            progress_for_url(&YOUTUBE, "https://accounts.google.com/v3/signin/challenge/pwd?flowName=x"),
            Progress::Signing
        );
        assert_eq!(progress_for_url(&YOUTUBE, "https://www.youtube.com/"), Progress::SignedIn);
        assert_eq!(
            progress_for_url(&YOUTUBE, "https://www.youtube.com/signin?action_handle_signin=true&app=desktop"),
            Progress::Signing
        );
        assert_eq!(progress_for_url(&YOUTUBE, "https://evil.example/?https://www.youtube.com/"), Progress::Signing);
        assert_eq!(progress_for_url(&YOUTUBE, ""), Progress::Signing);
    }

    #[test]
    fn is_signed_in_to_spotify_once_back_on_its_web_player() {
        assert_eq!(progress_for_url(&SPOTIFY, SPOTIFY.sign_in), Progress::Signing);
        assert_eq!(progress_for_url(&SPOTIFY, "https://accounts.spotify.com/en/status"), Progress::Signing);
        assert_eq!(progress_for_url(&SPOTIFY, "https://open.spotify.com/"), Progress::SignedIn);
        assert_eq!(progress_for_url(&SPOTIFY, "https://open.spotify.com/collection/tracks"), Progress::SignedIn);
        assert_eq!(progress_for_url(&SPOTIFY, "https://evil.example/?https://open.spotify.com/"), Progress::Signing);
        assert_eq!(progress_for_url(&SPOTIFY_SIGN_UP, SPOTIFY_SIGN_UP.sign_in), Progress::Signing);
        assert_eq!(progress_for_url(&SPOTIFY_SIGN_UP, "https://open.spotify.com/"), Progress::SignedIn);
    }

    #[test]
    fn hears_a_page_say_its_signed_in() {
        assert!(message_reports_signed_in(r#"{"signedIn":true}"#));
        assert!(!message_reports_signed_in(r#"{"signedIn":false}"#));
        assert!(!message_reports_signed_in(r#"{"signedIn":"yes"}"#));
        assert!(!message_reports_signed_in("not json"));
        assert!(APPLE_MUSIC.page_says.is_some(), "its address says nothing");
    }

    #[test]
    fn passes_mouse_messages_as_webview2_numbers_them() {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
            COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL,
            COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_UP,
        };
        for (message, kind) in [
            (WM_MOUSEMOVE, COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE),
            (WM_LBUTTONDOWN, COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN),
            (WM_MOUSEWHEEL, COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL),
            (WM_XBUTTONUP, COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_UP),
            (MSG_MOUSE_LEAVE, COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE),
        ] {
            assert_eq!(COREWEBVIEW2_MOUSE_EVENT_KIND(message as i32), kind);
        }
    }

    #[test]
    fn mouse_message_fields_are_split_as_windows_packs_them() {
        let packed = (((-2i32 as u32) as usize) << 16) | 0xffffusize;
        let point = point_from_lparam(LPARAM(packed as isize));
        assert_eq!((point.x, point.y), (-1, -2));
        assert_eq!(keys_from_wparam(WPARAM(0x1234_5678)).0, 0x5678);
        assert_eq!(extra_mouse_data(WM_MOUSEWHEEL, WPARAM(0xff88_0000)), (-120i32) as u32);
        assert_eq!(extra_mouse_data(WM_MOUSEMOVE, WPARAM(0xff88_0000)), 0);
    }

    #[test]
    fn confirming_can_start_again_after_ending() {
        let confirming = Confirming::default();
        confirming.start();
        assert!(confirming.ended(Some(true)));
        confirming.start();
        assert!(!confirming.ended(None));
        assert!(message_reports_signed_in(r#"{"signedIn":true,"extra":1}"#));
        assert!(!message_reports_signed_in(r#"{"signedIn":null}"#));
    }
}
