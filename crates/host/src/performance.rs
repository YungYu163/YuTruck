//! 遊戲運行期間，YestPlay 本身的開銷記錄：每 10 秒往日誌寫一行，方便低配電腦的玩家回報時，
 //! 與在高配電腦上量到的數字用同一格式直接對照。窗口刻意短，幾秒的卡頓才不會被平均掉
//! （2026-10-27 曾有玩家畫面只有數 fps，卻被一分鐘平均掩蓋）。
//!
//! 一行裡同時有：遊戲幀率、遊戲畫面顯示中控的比例、駕駛室頁面自己的動畫幀、Windows
//! 擷取到多少幀、送進遊戲多少幀、各個自家程序佔用的處理器時間（以核心數計：一個核心
//! 全程忙碌即 1.0），以及 Chromium 用甚麼繪製駕駛室（顯卡，或因不信任驅動而用處理器
//! 軟件繪製）。頁面幀與擷取幀並列，畫面慢時便能分清是頁面本身慢，還是擷取慢。
//!
//! 另外按工作管理員的口徑記錄顯卡 3D 引擎的忙碌程度，以及其中遊戲與 YestPlay 各佔
//! 多少：頁面在等、遊戲把顯卡佔滿的情況（2026-11-09 有玩家地圖只有 5-15 fps、頁面
//! 幾乎不用處理器）要看得出來。還記頁面當時顯示哪個畫面、多少幀遲到。
//!
//! 私隱界線：只按頁面種類命名（駕駛室、YouTube），從不記錄玩家看的地址或內容。
//! 每局另記一次 Windows 版本與顯示器刷新率，因為兩者會改變這些數字的含意。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use webview2_com::GetProcessExtendedInfosCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_PROCESS_KIND, COREWEBVIEW2_PROCESS_KIND_BROWSER, COREWEBVIEW2_PROCESS_KIND_GPU,
    COREWEBVIEW2_PROCESS_KIND_RENDERER, ICoreWebView2Environment, ICoreWebView2Environment13,
    ICoreWebView2ProcessExtendedInfo, ICoreWebView2ProcessExtendedInfoCollection,
};
use westplay_setup::places::registry_text;
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICEW, ENUM_CURRENT_SETTINGS, EnumDisplayDevicesW,
    EnumDisplaySettingsW,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Threading::{
    GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::core::{BOOL, Interface, PCWSTR, PWSTR, w};

use crate::webview::OffscreenWebView;

/// 兩行記錄之間相隔多久。
const REPORT_SPAN: Duration = Duration::from_secs(10);
/// 頁面幀數的插入位置：先佔位，等頁面回覆後才填入（見 [`splice_page`]）。
const PAGE_SLOT: &str = "\u{1}page\u{1}";
/// 一個核心忙碌一秒所對應的 100 奈秒單位數。
const TICKS_PER_CORE_SECOND: f64 = 10_000_000.0;

/// 本程式運行的一個 WebView2 設定檔，其程序按此名稱歸類統計。
#[derive(Clone, Copy)]
pub enum Profile {
    /// 駕駛室本身的設定檔，YouTube 與 YouTube Music 共用。
    Cab,
    Spotify,
    AppleMusic,
}

/// 遊戲運行時，主機每秒得知的累計數字。
pub struct Sample {
    /// 遊戲至今呈現的幀數（插件的心跳計數）。
    pub game_frames: u64,
    /// 遊戲近日有否繪製 YestPlay 的畫面。
    pub in_view: bool,
    /// 至今送進遊戲的幀數。
    pub sent: u64,
    /// Windows 擷取至今交付的幀數，以及有多少次擷取到的幀要等遊戲（期間複製上一幀）：
    /// 畫面凍結不是擷取得太疏，就是送不進遊戲，兩者靠這兩個數字分辨。
    pub captured: u64,
    pub waited: u64,
}

pub struct Meter {
    /// 駕駛室頁面的主機名（`westplay.cabin`，或開發伺服器的），用來認出其渲染程序。
    cab_host: String,
    /// 正在量度的窗口；遊戲未運行時為空。
    tally: Option<Tally>,
    /// 每個 WebView2 程序屬於哪一部分（程序編號 → 部分名稱），以 WebView2 最近一次
    /// 回覆為準；回覆是非同步的，故放在共享格子裡。
    roles: Rc<RefCell<HashMap<u32, &'static str>>>,
    /// Chromium 繪製駕駛室所用的渲染器（WebGL 所報），頁面回覆後才有。
    renderer: Rc<RefCell<Option<String>>>,
    /// 是否已問過渲染器（每局只問一次）。
    renderer_asked: bool,
    /// 顯卡引擎用量計數器；在此機讀不到時為空。
    engines: Option<EngineCounters>,
    /// 是否已嘗試開啟上述計數器（只試一次，失敗不重試）。
    engines_tried: bool,
}

/// 一個量度窗口的起點快照：各累計數字在窗口開始時的值，結尾相減即窗口內的增量。
struct Tally {
    opened_at: Instant,
    game_frames_at_open: u64,
    sent_at_open: u64,
    captured_at_open: u64,
    waited_at_open: u64,
    /// 窗口內收到多少次每秒取樣，其中多少次畫面在顯示中。
    ticks: u32,
    ticks_in_view: u32,
    /// 窗口開始時自家各程序的處理器時間。
    cpu_at_open: HashMap<u32, u64>,
    /// 窗口開始時全機處理器時間（閒置、總忙碌，含所有程式，Windows 自己的口徑）。
    machine_at_open: Option<(u64, u64)>,
    /// 窗口開始時遊戲各程序的處理器時間。
    game_cpu_at_open: HashMap<u32, u64>,
}

impl Meter {
    pub fn new(cab_host: String) -> Self {
        Self {
            cab_host,
            tally: None,
            roles: Rc::default(),
            renderer: Rc::default(),
            renderer_asked: false,
            engines: None,
            engines_tried: false,
        }
    }

    /// 每秒呼叫一次：遊戲運行時傳入 `sample`，未運行時傳 `None`（不量度）。
    /// `profiles` 是正在運行的 WebView2 設定檔，用來為其程序命名。
    pub fn second(
        &mut self,
        now: Instant,
        sample: Option<Sample>,
        cab: &OffscreenWebView,
        profiles: &[(Profile, &ICoreWebView2Environment)],
    ) {
        let Some(sample) = sample else {
            self.tally = None;
            return;
        };
        if !self.renderer_asked {
            self.renderer_asked = true;
            self.probe_renderer(cab);
            crate::log!("this PC: Windows {}; displays {}", os_build_label(), display_labels());
        }
        let Some(tally) = self.tally.as_mut() else {
            self.open_tally(now, &sample, profiles);
            return;
        };
        tally.ticks += 1;
        tally.ticks_in_view += u32::from(sample.in_view);
        if now.duration_since(tally.opened_at) >= REPORT_SPAN {
            let seconds = now.duration_since(tally.opened_at).as_secs_f64();
            let line = self.compose_line(now, &sample);
            // 向頁面取自上一行以來的幀數、遲到幀與顯示過的畫面（取走後其計數重新開始，
            // 見 state/frameMeter.ts）；問不到就照樣寫一行，只是沒有頁面數字。
            let asked = cab.run_script("window.westplayReport?.() ?? null", {
                let line = line.clone();
                move |json| {
                    let report = serde_json::from_str::<PageTally>(&json).ok();
                    crate::log!("{}", splice_page(&line, report.as_ref(), seconds));
                }
            });
            if asked.is_err() {
                crate::log!("{}", splice_page(&line, None, seconds));
            }
            self.open_tally(now, &sample, profiles);
        }
    }

    /// 開新窗口：拍下各累計數字的起點，並重新向各設定檔查詢其程序歸屬。
    fn open_tally(&mut self, now: Instant, sample: &Sample, profiles: &[(Profile, &ICoreWebView2Environment)]) {
        if !self.engines_tried {
            self.engines_tried = true;
            self.engines = EngineCounters::open();
            if self.engines.is_none() {
                crate::log!("the graphics card's use can't be read here (Windows' GPU counters)");
            }
        }
        // 顯卡計數由現在起算，下一行的數字才只涵蓋這個窗口。
        if let Some(engines) = &self.engines {
            engines.rebase();
        }
        self.tally = Some(Tally {
            opened_at: now,
            game_frames_at_open: sample.game_frames,
            sent_at_open: sample.sent,
            captured_at_open: sample.captured,
            waited_at_open: sample.waited,
            ticks: 0,
            ticks_in_view: 0,
            cpu_at_open: cpu_ticks(&own_subtree()),
            machine_at_open: machine_times(),
            game_cpu_at_open: cpu_ticks(&game_pids()),
        });
        self.roles.borrow_mut().clear();
        for &(profile, environment) in profiles {
            self.query_roles(profile, environment);
        }
    }

    /// 組出本窗口的一行（頁面幀數留待 [`splice_page`] 填入）。
    fn compose_line(&self, now: Instant, sample: &Sample) -> String {
        let Some(tally) = &self.tally else { return String::new() };
        let seconds = now.duration_since(tally.opened_at).as_secs_f64();
        // 四個累計計數各自換算成每秒速率；計數倒退（重啟）時以飽和減法歸零。
        let per_second = |now_total: u64, at_open: u64| now_total.saturating_sub(at_open) as f64 / seconds;
        let game = per_second(sample.game_frames, tally.game_frames_at_open);
        let sent = per_second(sample.sent, tally.sent_at_open);
        let captured = per_second(sample.captured, tally.captured_at_open);
        let waited = per_second(sample.waited, tally.waited_at_open);
        let in_view = 100 * tally.ticks_in_view / tally.ticks.max(1);
        let ours = std::process::id();
        let roles = self.roles.borrow();
        let table = parent_table();
        let browsers = crate::webview::host_browsers();
        let used = fold_cores(&tally.cpu_at_open, &cpu_ticks(&subtree(ours, &table)), seconds, |pid| {
            role_of(pid, ours, &table, &roles, &browsers)
        });
        let total: f64 = used.iter().map(|(_, cores)| cores).sum();
        let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
        let each = used
            .iter()
            .filter(|(_, cores)| *cores >= 0.005)
            .map(|(part, cores)| format!("{part} {cores:.2}"))
            .collect::<Vec<_>>()
            .join(", ");
        let renderer = self.renderer.borrow().clone().unwrap_or_else(|| "not known yet".into());
        let system = self.machine_clause(tally, seconds);
        let gpu = self.engine_clause(ours, &table);
        #[allow(non_snake_case)]
        let PAGE = PAGE_SLOT;
        format!(
            "performance, the last {seconds:.0} s: the game {game:.0} fps; WestPlay's screen in view {in_view}% of \
             the time, {PAGE}{sent:.0} frames a second sent ({captured:.0} captured, {waited:.0} waited for the game); \
             WestPlay used {total:.2} of {threads} processor threads ({each}){system}{gpu}; the cab is drawn with \
             {renderer}"
        )
    }

    /// 全機處理器忙碌比例（所有程式合計）與遊戲自身的份額：頁面在等空閒核心時看得出來
    /// （2026-11-09 有玩家處理器忙碌、顯卡 96%）。遊戲以執行緒數計：一條執行緒全程忙碌
    /// （ETS2 本身被其模組拖住）是全機比例會掩蓋的瓶頸。
    fn machine_clause(&self, tally: &Tally, seconds: f64) -> String {
        let system = tally
            .machine_at_open
            .zip(machine_times())
            .and_then(|((idle0, busy0), (idle1, busy1))| {
                let (idle, busy) = (idle1.saturating_sub(idle0), busy1.saturating_sub(busy0));
                (busy > 0).then(|| 100.0 * busy.saturating_sub(idle) as f64 / busy as f64)
            })
            .map_or(String::new(), |percent| format!("; the processor {percent:.0}% busy (every program)"));
        let game_now = cpu_ticks(&game_pids());
        if game_now.is_empty() {
            return system;
        }
        let game_cpu: u64 = game_now
            .iter()
            .filter_map(|(pid, now)| tally.game_cpu_at_open.get(pid).map(|then| now.saturating_sub(*then)))
            .sum();
        format!("{system}, the game {:.2} threads", game_cpu as f64 / 1e7 / seconds)
    }

    /// 顯卡 3D 引擎忙碌比例的子句；計數器讀不到時為空字串。
    fn engine_clause(&self, ours: u32, table: &[(u32, u32)]) -> String {
        self.engines.as_ref().and_then(|engines| engines.read()).map_or(String::new(), |used| {
            let own: Vec<u32> = subtree(ours, table);
            let games = game_pids();
            engine_clause_text(&used, &games, &own)
        })
    }

    /// 問駕駛室頁面 Chromium 用甚麼繪製：WebGL 所在的顯卡，或其軟件渲染器。
    fn probe_renderer(&self, cab: &OffscreenWebView) {
        let renderer = self.renderer.clone();
        let script = "(() => { try { const gl = document.createElement('canvas').getContext('webgl'); \
                      if (!gl) return 'no WebGL'; \
                      const info = gl.getExtension('WEBGL_debug_renderer_info'); \
                      return gl.getParameter(info ? info.UNMASKED_RENDERER_WEBGL : gl.RENDERER) } \
                      catch (e) { return 'no WebGL' } })()";
        let asked = cab.run_script(script, move |json| {
            let named = serde_json::from_str::<String>(&json).unwrap_or(json);
            crate::log!("the cab is drawn with {named}");
            *renderer.borrow_mut() = Some(renderer_label(named));
        });
        if let Err(e) = asked {
            crate::log!("the cab's renderer couldn't be asked: {e}");
        }
    }

    /// 問 WebView2 `profile` 的各程序分別是甚麼（答案稍後在本執行緒送達）。
    fn query_roles(&self, profile: Profile, environment: &ICoreWebView2Environment) {
        // 較舊的 WebView2 執行環境答不出來：其程序歸入「other」。
        let Ok(environment) = environment.cast::<ICoreWebView2Environment13>() else { return };
        let roles = self.roles.clone();
        let cab_host = self.cab_host.clone();
        let handler = GetProcessExtendedInfosCompletedHandler::create(Box::new(move |error, infos| {
            if let (Ok(()), Some(infos)) = (error, infos) {
                for (pid, part) in classify_profile(&infos, profile, &cab_host) {
                    roles.borrow_mut().insert(pid, part);
                }
            }
            Ok(())
        }));
        // SAFETY: handler 是呼叫期間的本地變量；WebView2 會自行保留其引用。
        let _ = unsafe { environment.GetProcessExtendedInfos(&handler) };
    }
}

/// Windows 版本標籤：擷取行為隨版本而異（Windows 10 對不變的頁面仍全速交付，
/// 某玩家電腦上則完全不交付），故要記下。
fn os_build_label() -> String {
    let key = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let build = registry_text(HKEY_LOCAL_MACHINE, key, w!("CurrentBuild"));
    let version = registry_text(HKEY_LOCAL_MACHINE, key, w!("DisplayVersion"));
    match (build, version) {
        (Some(build), Some(version)) => format!("build {build} ({version})"),
        (Some(build), None) => format!("build {build}"),
        (None, _) => "of an unknown build".into(),
    }
}

/// 使用中的顯示器及其刷新率：刷新率高的，駕駛室地圖繪製得更頻密。
fn display_labels() -> String {
    let mut found = Vec::new();
    let mut index = 0;
    loop {
        let mut display = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        // SAFETY: `display` 是供呼叫填寫的本地變量，已表明其大小。
        if !unsafe { EnumDisplayDevicesW(None, index, &mut display, 0) }.as_bool() {
            break;
        }
        index += 1;
        if !display.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) {
            continue;
        }
        let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        let name = PCWSTR(display.DeviceName.as_ptr());
        // SAFETY: `name` 是該顯示器的名稱，以零結尾（Windows 寫入時如此）；
        // `mode` 是供呼叫填寫的本地變量，已表明其大小。
        if unsafe { EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool() {
            found.push(format!("{}x{} at {} Hz", mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency));
        }
    }
    found.join(", ")
}

/// 渲染器在記錄行中的寫法：軟件渲染器要點明其含意（沒有用到顯卡）。
fn renderer_label(renderer: String) -> String {
    let software = ["SwiftShader", "Microsoft Basic Render", "llvmpipe"];
    if software.iter().any(|name| renderer.contains(name)) {
        format!("{renderer} (no GPU: Chromium draws on the processor)")
    } else {
        renderer
    }
}

/// 一個 WebView2 設定檔的每個程序，及其屬於本程式的哪一部分。
fn classify_profile(
    infos: &ICoreWebView2ProcessExtendedInfoCollection,
    profile: Profile,
    cab_host: &str,
) -> Vec<(u32, &'static str)> {
    let mut count = 0;
    // SAFETY: `count` 是供呼叫寫入的本地變量。
    if unsafe { infos.Count(&mut count) }.is_err() {
        return Vec::new();
    }
    (0..count)
        .filter_map(|index| {
            // SAFETY: 索引小於集合的數量。
            let info = unsafe { infos.GetValueAtIndex(index) }.ok()?;
            let (pid, kind) = pid_and_kind(&info)?;
            let part = match profile {
                Profile::Spotify => "Spotify",
                Profile::AppleMusic => "Apple Music",
                Profile::Cab => match kind {
                    COREWEBVIEW2_PROCESS_KIND_BROWSER => "browser",
                    COREWEBVIEW2_PROCESS_KIND_GPU => "GPU",
                    COREWEBVIEW2_PROCESS_KIND_RENDERER => renderer_role(&hosts_in_frames(&info), cab_host),
                    _ => "helpers",
                },
            };
            Some((pid, part))
        })
        .collect()
}

/// 駕駛室設定檔的一個渲染程序在畫甚麼，按其頁面的主機名判斷。
fn renderer_role(hosts: &[String], cab_host: &str) -> &'static str {
    if hosts.iter().any(|host| host == cab_host) {
        "cab page"
    } else if hosts.iter().any(|host| host == "youtube.com" || host.ends_with(".youtube.com")) {
        "YouTube"
    } else {
        "other pages"
    }
}

fn pid_and_kind(info: &ICoreWebView2ProcessExtendedInfo) -> Option<(u32, COREWEBVIEW2_PROCESS_KIND)> {
    // SAFETY: 純查詢；`pid` 與 `kind` 是供呼叫寫入的本地變量。
    unsafe {
        let process = info.ProcessInfo().ok()?;
        let (mut pid, mut kind) = (0, COREWEBVIEW2_PROCESS_KIND::default());
        process.ProcessId(&mut pid).ok()?;
        process.Kind(&mut kind).ok()?;
        Some((pid as u32, kind))
    }
}

/// 一個渲染程序所畫頁面的主機名清單。
fn hosts_in_frames(info: &ICoreWebView2ProcessExtendedInfo) -> Vec<String> {
    let mut hosts = Vec::new();
    // SAFETY: 對 WebView2 自家集合的純查詢；它寫入的字串由 `CoTaskMemPWSTR` 釋放。
    unsafe {
        let Ok(frames) = info.AssociatedFrameInfos() else { return hosts };
        let Ok(frames) = frames.GetIterator() else { return hosts };
        let mut more = BOOL::default();
        while frames.HasCurrent(&mut more).is_ok() && more.as_bool() {
            if let Ok(frame) = frames.GetCurrent() {
                let mut source = PWSTR::null();
                if frame.Source(&mut source).is_ok() {
                    hosts.extend(host_of(&webview2_com::CoTaskMemPWSTR::from(source).to_string()));
                }
            }
            if frames.MoveNext(&mut more).is_err() {
                break;
            }
        }
    }
    hosts
}

/// 地址的主機名部分（`https://westplay.cabin/index.html` → `westplay.cabin`）。
pub fn host_of(address: &str) -> Option<String> {
    let (_, rest) = address.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = authority.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// 各部分在 `before` 與 `after` 之間（按程序編號對照）用掉的處理器時間，
/// 以 `seconds` 內的平均核心數計，由多至少排列。`before` 之後才出現的程序，
/// 其全部時間都計入。
fn fold_cores<'a>(
    before: &HashMap<u32, u64>,
    after: &HashMap<u32, u64>,
    seconds: f64,
    part: impl Fn(u32) -> &'a str,
) -> Vec<(&'a str, f64)> {
    let mut parts: Vec<(&str, f64)> = Vec::new();
    for (&pid, &time) in after {
        let used = time.saturating_sub(before.get(&pid).copied().unwrap_or(0));
        let cores = used as f64 / TICKS_PER_CORE_SECOND / seconds;
        let name = part(pid);
        match parts.iter_mut().find(|(each, _)| *each == name) {
            Some((_, sum)) => *sum += cores,
            None => parts.push((name, cores)),
        }
    }
    // 核心數相同時按名稱排序，令輸出次序穩定。
    parts.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    parts
}

/// 頁面隨每行回報的數字（state/frameMeter.ts 的 `FrameReport`）。
#[derive(Debug, Default, serde::Deserialize)]
struct PageTally {
    frames: f64,
    #[serde(default)]
    slow: f64,
    /// 每個畫面顯示了多少秒。
    #[serde(default)]
    screens: std::collections::BTreeMap<String, u32>,
}

/// 把頁面幀數（`seconds` 內的速率）、遲到幀與顯示過的畫面（顯示最久者在先）
/// 填入記錄行的佔位處；`None` 表示頁面沒有回覆，該處留空。
fn splice_page(line: &str, report: Option<&PageTally>, seconds: f64) -> String {
    let page = report.map_or(String::new(), |report| {
        let mut screens: Vec<(&String, &u32)> = report.screens.iter().collect();
        screens.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        let shown = screens
            .iter()
            // 只保留畫面自身名稱（應用編號）的字母、數字與連字號，最多 24 字：
            // 玩家輸入或播放的內容絕不入日誌。
            .map(|(name, seconds)| {
                let cleaned: String =
                    name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(24).collect();
                format!("{} {seconds} s", cleaned)
            })
            .collect::<Vec<_>>()
            .join(", ");
        let shown = if shown.is_empty() { String::new() } else { format!(", showing {shown}") };
        format!(
            "the page drew {:.0} frames a second ({:.0} of them late, 50 ms or more){shown}, ",
            report.frames / seconds,
            report.slow
        )
    });
    line.replacen(PAGE_SLOT, &page, 1)
}

/// 顯卡 3D 引擎在窗口內的忙碌程度（Windows 按程序計的百分比）：全部、遊戲的、
/// 以及本程式的（`ours`）。
fn engine_clause_text(used: &HashMap<u32, f64>, games: &[u32], ours: &[u32]) -> String {
    let all: f64 = used.values().sum();
    let of = |pids: &[u32]| pids.iter().filter_map(|pid| used.get(pid)).sum::<f64>();
    format!(
        "; the graphics card's 3D engine busy {:.0}% of the time (the game {:.0}%, WestPlay {:.0}%)",
        all.min(100.0),
        of(games),
        of(ours)
    )
}

/// `FILETIME` 換算成 100 奈秒單位的整數。
fn ticks_of(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// 全機處理器的閒置時間與總時間（核心時間包含閒置），所有核心合計，100 奈秒單位。
fn machine_times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: 三個時間都是供呼叫寫入的本地變量。
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()? };
    Some((ticks_of(idle), ticks_of(kernel) + ticks_of(user)))
}

/// 走一遍 Windows 目前的程序清單快照，每個程序呼叫一次 `visit`。
/// 快照開不到就甚麼都不做。是否解碼執行檔名由呼叫者決定，不需要的路徑零配置。
fn walk_processes(mut visit: impl FnMut(&PROCESSENTRY32W)) {
    // SAFETY: 程序清單快照，以呼叫要求的結構大小逐項走訪，走完關閉。
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            visit(&entry);
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
}

/// 遊戲的程序（Euro Truck Simulator 2、American Truck Simulator），按 Windows 現時清單。
fn game_pids() -> Vec<u32> {
    let mut found = Vec::new();
    walk_processes(|entry| {
        let length = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..length]).to_ascii_lowercase();
        if name == "eurotrucks2.exe" || name == "amtrucks.exe" {
            found.push(entry.th32ProcessID);
        }
    });
    found
}

/// 每個程序的編號與其父程序編號，按 Windows 現時清單。
fn parent_table() -> Vec<(u32, u32)> {
    let mut parents: Vec<(u32, u32)> = Vec::new();
    walk_processes(|entry| parents.push((entry.th32ProcessID, entry.th32ParentProcessID)));
    parents
}

/// 顯卡 3D 引擎的逐程序用量，按 Windows 的計法（`\GPU Engine(*)\Utilization Percentage`，
/// 即工作管理員所用）：量的是兩次收集之間的時段。
struct EngineCounters {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl EngineCounters {
    fn open() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        let mut counter = PDH_HCOUNTER::default();
        // SAFETY: 自家的查詢，控制代碼寫入本地變量；丟棄時關閉。
        unsafe {
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            if PdhAddEnglishCounterW(query, w!("\\GPU Engine(*engtype_3D)\\Utilization Percentage"), 0, &mut counter)
                != 0
            {
                let _ = PdhCloseQuery(query);
                return None;
            }
        }
        let engines = Self { query, counter };
        engines.rebase();
        Some(engines)
    }

    /// 由現在起重新計時。
    fn rebase(&self) {
        // SAFETY: 查詢是自家的且已開啟。
        unsafe {
            let _ = PdhCollectQueryData(self.query);
        }
    }

    /// 自上次 [`EngineCounters::rebase`] 以來的逐程序用量（時間百分比），並由現在起重新計時。
    fn read(&self) -> Option<HashMap<u32, f64>> {
        // SAFETY: 查詢與計數器都是自家的且已開啟；項目在 PDH 填好的緩衝區內讀取，
        // 大小按其要求，名稱是緩衝區內的字串。
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let (mut size, mut count) = (0u32, 0u32);
            let status = PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
            if status != PDH_MORE_DATA || size == 0 {
                return None;
            }
            let item = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let mut buffer = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (size as usize).div_ceil(item)];
            let status = PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                Some(buffer.as_mut_ptr()),
            );
            if status != 0 {
                return None;
            }
            let mut used: HashMap<u32, f64> = HashMap::new();
            for item in buffer.iter().take(count as usize) {
                let Ok(name) = item.szName.to_string() else { continue };
                let Some(pid) = engine_pid(&name) else { continue };
                let value = item.FmtValue.Anonymous.doubleValue;
                if item.FmtValue.CStatus == 0 && value.is_finite() && value > 0.0 {
                    *used.entry(pid).or_default() += value;
                }
            }
            Some(used)
        }
    }
}

impl Drop for EngineCounters {
    fn drop(&mut self) {
        // SAFETY: 查詢是自家的，只關閉一次。
        unsafe {
            let _ = PdhCloseQuery(self.query);
        }
    }
}

/// 引擎計數器實例所屬的程序（`pid_1234_luid_0x0_0xA0AAED6_phys_0_eng_0_engtype_3D`）。
fn engine_pid(instance: &str) -> Option<u32> {
    instance.strip_prefix("pid_")?.split('_').next()?.parse().ok()
}

/// 一個程序屬於本程式的哪一部分：程式本身、WebView2 已命名的部分，否則按它掛在哪個
/// 瀏覽器之下判斷。本程式啟動、但不屬於主機的 WebView2 瀏覽器（`browsers` 以外）
/// 是伴隨視窗（Tauri）自己的，它以下全部歸伴隨視窗；其餘歸「other」
/// （WebView2 尚未命名、或舊執行環境根本答不出來）。
fn role_of(
    pid: u32,
    ours: u32,
    parents: &[(u32, u32)],
    named: &HashMap<u32, &'static str>,
    browsers: &[u32],
) -> &'static str {
    if pid == ours {
        return "WestPlay app";
    }
    if let Some(part) = named.get(&pid) {
        return part;
    }
    // 向上追溯到本程式直接啟動的那個程序（即某個瀏覽器）；樹很淺，
    // 最多追 16 層，循環不跟。
    let mut at = pid;
    for _ in 0..16 {
        let Some(&(_, parent)) = parents.iter().find(|(each, _)| *each == at) else { break };
        if parent == ours {
            return if browsers.contains(&at) { "other" } else { "companion" };
        }
        if parent == at {
            break;
        }
        at = parent;
    }
    "other"
}

/// 本程式的全部程序：自己，以及由自己啟動的一切（WebView2 的），不限深度。
fn own_subtree() -> Vec<u32> {
    subtree(std::process::id(), &parent_table())
}

/// `root` 以及 `parents`（每個程序的編號與父編號）中它以下的全部程序。
fn subtree(root: u32, parents: &[(u32, u32)]) -> Vec<u32> {
    let mut found = vec![root];
    let mut at = 0;
    while at < found.len() {
        let parent = found[at];
        for &(pid, of) in parents {
            if of == parent && pid != parent && !found.contains(&pid) {
                found.push(pid);
            }
        }
        at += 1;
    }
    found
}

/// 每個程序至今的處理器時間（100 奈秒單位）；開不到的程序略過。
fn cpu_ticks(pids: &[u32]) -> HashMap<u32, u64> {
    pids.iter()
        .filter_map(|&pid| {
            // SAFETY: 以純查詢方式開啟控制代碼，查完關閉；時間是供呼叫寫入的本地變量。
            unsafe {
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
                let (mut created, mut exited, mut kernel, mut user) = Default::default();
                let read = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
                let _ = CloseHandle(process);
                read.ok()?;
                Some((pid, ticks_of(kernel) + ticks_of(user)))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_pc_says_its_windows_build() {
        let build = os_build_label();
        println!("this PC: Windows {build}; displays {}", display_labels());
        assert!(build.starts_with("build "), "{build}");
    }

    #[test]
    fn a_process_tree_is_followed_to_any_depth() {
        // 1 啟動 2（瀏覽器），2 啟動 3 與 4；5 是別人的；6 自稱父程序是自己。
        let parents = [(2, 1), (3, 2), (4, 2), (5, 9), (6, 6), (1, 0)];
        let mut found = subtree(1, &parents);
        found.sort();
        assert_eq!(found, [1, 2, 3, 4]);
    }

    #[test]
    fn processor_time_is_summed_by_part_in_cores() {
        let before = HashMap::from([(1, 0), (2, 10_000_000), (3, 0)]);
        // 10 秒內：1 用了 6 秒、2 用了 2 秒、3 用了 1 秒、4 是新程序用了 2 秒。
        let after = HashMap::from([(1, 60_000_000), (2, 30_000_000), (3, 10_000_000), (4, 20_000_000)]);
        let parts = fold_cores(&before, &after, 10.0, |pid| if pid == 1 { "cab page" } else { "GPU" });
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].0, "cab page");
        assert!((parts[0].1 - 0.6).abs() < 1e-9);
        assert!((parts[1].1 - 0.5).abs() < 1e-9);
    }

    #[test]
    fn pages_are_named_by_what_they_are() {
        assert_eq!(host_of("https://westplay.cabin/index.html").as_deref(), Some("westplay.cabin"));
        assert_eq!(host_of("http://localhost:5173/?game=off").as_deref(), Some("localhost"));
        assert_eq!(host_of("about:blank"), None);
        let hosts = |list: &[&str]| list.iter().map(|host| host.to_string()).collect::<Vec<_>>();
        assert_eq!(renderer_role(&hosts(&["westplay.cabin"]), "westplay.cabin"), "cab page");
        assert_eq!(renderer_role(&hosts(&["www.youtube.com"]), "westplay.cabin"), "YouTube");
        assert_eq!(renderer_role(&hosts(&["music.youtube.com"]), "westplay.cabin"), "YouTube");
        assert_eq!(renderer_role(&hosts(&["accounts.google.com"]), "westplay.cabin"), "other pages");
    }

    #[test]
    fn names_the_companion_windows_processes_by_its_browser() {
        // 本程式（1）啟動了駕駛室瀏覽器（2，主機的）與伴隨視窗瀏覽器（5），
        // 各自再啟動渲染程序。WebView2 已命名駕駛室瀏覽器與其渲染程序 3；4 尚未命名。
        let parents = [(1, 0), (2, 1), (3, 2), (4, 2), (5, 1), (6, 5), (7, 6), (9, 8)];
        let named = HashMap::from([(2, "browser"), (3, "cab page")]);
        let part = |pid| role_of(pid, 1, &parents, &named, &[2]);
        assert_eq!(part(1), "WestPlay app");
        assert_eq!(part(3), "cab page");
        assert_eq!(part(4), "other");
        assert_eq!([part(5), part(6), part(7)], ["companion"; 3]);
        // 根本不是本程式的，或清單裡有循環：other。
        assert_eq!(part(9), "other");
        assert_eq!(role_of(7, 1, &[(7, 7)], &named, &[2]), "other");
    }

    #[test]
    fn the_pages_frames_go_in_the_line_once_it_says_them() {
        #[allow(non_snake_case)]
        let PAGE = PAGE_SLOT;
        let line = format!("the time, {PAGE}30 frames a second sent");
        let report: PageTally =
            serde_json::from_str(r#"{"frames":580,"slow":12,"screens":{"home":3,"maps":7}}"#).unwrap();
        assert_eq!(
            splice_page(&line, Some(&report), 10.0),
            "the time, the page drew 58 frames a second (12 of them late, 50 ms or more), showing maps 7 s, home 3 s, \
             30 frames a second sent"
        );
        assert_eq!(splice_page(&line, None, 10.0), "the time, 30 frames a second sent");
    }

    #[test]
    fn says_how_busy_the_graphics_card_was_and_whose_it_was() {
        assert_eq!(engine_pid("pid_1234_luid_0x00000000_0x0A0AAED6_phys_0_eng_0_engtype_3D"), Some(1234));
        assert_eq!(engine_pid("luid_0x0_phys_0"), None);
        let used = HashMap::from([(10, 80.0), (20, 6.5), (21, 2.0), (30, 4.0)]);
        assert_eq!(
            engine_clause_text(&used, &[10], &[20, 21]),
            "; the graphics card's 3D engine busy 92% of the time (the game 80%, WestPlay 8%)"
        );
    }

    /// 全機處理器用量，在本機實讀。
    #[test]
    fn reads_the_whole_processors_use() {
        let (idle0, total0) = machine_times().unwrap();
        // 製造一點可計量的工作。
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            std::hint::black_box(0u64.wrapping_add(1));
        }
        let (idle1, total1) = machine_times().unwrap();
        assert!(total1 > total0 && idle1 >= idle0 && total1 - total0 >= idle1 - idle0);
    }

    /// Windows 的顯卡計數器，在本機實讀。
    #[test]
    #[ignore = "reads this PC's counters"]
    fn reads_the_graphics_cards_use() {
        let engines = EngineCounters::open().expect("counters");
        std::thread::sleep(Duration::from_secs(2));
        let used = engines.read().expect("read");
        println!("3D engine use by process: {used:?}; the game's: {:?}", game_pids());
    }

    #[test]
    fn a_software_renderer_says_so() {
        assert!(renderer_label("ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device))".into()).contains("no GPU"));
        assert!(!renderer_label("ANGLE (NVIDIA, NVIDIA GeForce RTX 4080 SUPER)".into()).contains("no GPU"));
    }

    // 以下為邊界補測：主機名解析、引擎實例解析、排序同分、畫面名清洗、總量封頂。

    #[test]
    fn host_of_strips_userinfo_port_and_case() {
        assert_eq!(host_of("https://user:pw@Example.COM:8443/x?y#z").as_deref(), Some("example.com"));
        assert_eq!(host_of("https:///path-only"), None);
        assert_eq!(host_of("westplay.cabin/index.html"), None);
        assert_eq!(host_of("https://westplay.cabin").as_deref(), Some("westplay.cabin"));
    }

    #[test]
    fn engine_pid_rejects_malformed_instances() {
        assert_eq!(engine_pid("pid__luid_0x0"), None);
        assert_eq!(engine_pid("pid_abc_luid_0x0"), None);
        assert_eq!(engine_pid("pid_7"), Some(7));
        assert_eq!(engine_pid(""), None);
    }

    #[test]
    fn fold_cores_breaks_ties_by_name_and_saturates() {
        // 兩部分同為 0.1 核心：按名稱排序；計數倒退的程序計 0。
        let before = HashMap::from([(1, 50_000_000), (2, 0), (3, 0)]);
        let after = HashMap::from([(1, 10_000_000), (2, 10_000_000), (3, 10_000_000)]);
        let parts = fold_cores(&before, &after, 10.0, |pid| match pid {
            1 => "zzz",
            2 => "bbb",
            _ => "aaa",
        });
        assert_eq!(parts.iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["aaa", "bbb", "zzz"]);
        assert_eq!(parts[2].1, 0.0);
    }

    #[test]
    fn splice_page_cleans_screen_names_and_handles_defaults() {
        // 畫面名只留字母、數字與連字號並截到 24 字；缺 slow/screens 時用預設值。
        let report: PageTally = serde_json::from_str(r#"{"frames":100}"#).unwrap();
        assert_eq!(
            splice_page(&format!("x {PAGE_SLOT}y"), Some(&report), 10.0),
            "x the page drew 10 frames a second (0 of them late, 50 ms or more), y"
        );
        let report: PageTally = serde_json::from_str(
            r#"{"frames":0,"slow":0,"screens":{"a b/c:d e f g h i j k l m n o p q r s t u v w x y z":1}}"#,
        )
        .unwrap();
        let line = splice_page(&format!("{PAGE_SLOT}"), Some(&report), 1.0);
        assert!(line.contains("showing abcdefghijklmnopqrstuvwx 1 s"), "{line}");
    }

    #[test]
    fn engine_clause_caps_the_total_at_a_hundred() {
        let used = HashMap::from([(10, 90.0), (20, 30.0)]);
        assert_eq!(
            engine_clause_text(&used, &[10], &[20]),
            "; the graphics card's 3D engine busy 100% of the time (the game 90%, WestPlay 30%)"
        );
        assert_eq!(
            engine_clause_text(&HashMap::new(), &[], &[]),
            "; the graphics card's 3D engine busy 0% of the time (the game 0%, WestPlay 0%)"
        );
    }

    #[test]
    fn subtree_ignores_self_parenting_root() {
        assert_eq!(subtree(6, &[(6, 6), (7, 6)]), [6, 7]);
        assert_eq!(subtree(9, &[]), [9]);
    }
}
