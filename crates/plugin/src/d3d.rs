//! 顯示注入：Direct3D 11 與 DXGI 函數攔截。
//!
//! 本模組在遊戲程序內攔截七個圖形函數，分工如下：建立二維紋理時登記紋理種類供診斷；
//! 建立著色器資源檢視、綁定像素著色器資源與設定渲染目標時，通知駕駛室畫面模組接管
//! 平板畫面；交換鏈呈現畫面（Present／Present1）時推進幀計數、心跳與視窗狀態檢查。
//!
//! 待攔截函數的位址優先由程序外的探針程序查得並換算到遊戲內的 DLL，探針不可用時才
//! 在本程序建立一次性裝置與交換鏈讀取虛表。攔截寫入 d3d11.dll／dxgi.dll 的函數本體，
//! 因此對遊戲自己的裝置同樣生效。

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
    D3D11CreateDeviceAndSwapChain, ID3D11Device, ID3D11DeviceContext,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_MODE_DESC, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT_PARAMETERS, DXGI_SWAP_CHAIN_DESC, DXGI_SWAP_EFFECT_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    IDXGIDevice, IDXGISwapChain,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetForegroundWindow, GetWindowRect, IsIconic, IsWindowVisible, WINDOW_EX_STYLE,
    WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, HRESULT, Interface, w};

use crate::hooks::{guarded, hook, vtable_entry};
use crate::{bridge, log, screens};

use yestplay_shared::probe::{
    VTBL_CONTEXT_OM_SET_RENDER_TARGETS, VTBL_CONTEXT_OM_SET_RENDER_TARGETS_AND_UAVS,
    VTBL_CONTEXT_PS_SET_SHADER_RESOURCES, VTBL_DEVICE_CREATE_SHADER_RESOURCE_VIEW, VTBL_DEVICE_CREATE_TEXTURE2D,
    VTBL_SWAPCHAIN_PRESENT, VTBL_SWAPCHAIN1_PRESENT1,
};

// ── 一、函數簽名、跳板槽位與全域狀態 ─────────────────────────────

// 被攔截函數的精確簽名。攔截函數與跳板都必須與原函數逐參數對齊，
// 否則呼叫約定錯位會直接令遊戲崩潰；型別別名把這份合約寫死在一處。
type SigCreateTexture2d = unsafe extern "system" fn(
    *mut c_void,
    *const D3D11_TEXTURE2D_DESC,
    *const D3D11_SUBRESOURCE_DATA,
    *mut *mut c_void,
) -> HRESULT;
type SigCreateSrv =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *const c_void, *mut *mut c_void) -> HRESULT;
type SigPsSetSrv = unsafe extern "system" fn(*mut c_void, u32, u32, *const *mut c_void);
type SigPresent = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;
type SigPresent1 = unsafe extern "system" fn(*mut c_void, u32, u32, *const DXGI_PRESENT_PARAMETERS) -> HRESULT;
type SigOmSetRt = unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void, *mut c_void);
type SigOmSetRtAndUavs = unsafe extern "system" fn(
    *mut c_void,
    u32,
    *const *mut c_void,
    *mut c_void,
    u32,
    u32,
    *const *mut c_void,
    *const u32,
);

// 每個被攔截函數的跳板位址（原函數入口），安裝時寫入、啟用後只讀。
// Present／Present1 各有兩格：虛表入口一格、函數本體一格（見第四節）。
static TRAMPOLINE_CREATE_TEXTURE2D: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_CREATE_SRV: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_PS_SET_SRV: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_PRESENT: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_PRESENT1: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_PRESENT_BODY: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_PRESENT1_BODY: AtomicUsize = AtomicUsize::new(0);
static WATCHED_PRESENT_CODE: Mutex<Vec<WatchedPresentFn>> = Mutex::new(Vec::new());

/// 一個被監看的 Present 類函數本體：我們的攔截裝好後記下首批位元組，
/// 日後若被其他工具覆寫，可憑此察覺並在它前面重新裝上（次數有上限）。
struct WatchedPresentFn {
    fn_addr: usize,
    our_detour: usize,
    trampoline_slot: &'static AtomicUsize,
    label: &'static str,
    bytes_we_left: Option<[u8; 8]>,
    rehook_count: u32,
}

/// 同一函數最多重新攔截的次數；對方每次都寫回的話不與之糾纏。
const MAX_REHOOKS: u32 = 3;
/// 連續多少個遙測幀沒有 Present 進來，才檢查攔截是否被覆寫。
const PRESENT_STALL_FRAMES: u64 = 60;
static TELEMETRY_FRAMES_SINCE_PRESENT: AtomicU64 = AtomicU64::new(0);
static LAST_SEEN_PRESENT_COUNT: AtomicU64 = AtomicU64::new(0);
static TRAMPOLINE_OM_SET_RT: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_OM_SET_RT_AND_UAVS: AtomicUsize = AtomicUsize::new(0);

// 幀計數與視窗狀態：PRESENT_COUNT 是全模組的幀時鐘；GAME_HWND 為 0 表示
// 尚未看過遊戲視窗；LAST_WINDOW_MODE 為 0 表示尚未記錄過模式。
static PRESENT_COUNT: AtomicU64 = AtomicU64::new(0);
static RENDERER_LOGGED: AtomicBool = AtomicBool::new(false);
const WINDOW_CHECK_PERIOD: u64 = 120;
static LAST_WINDOW_MODE: AtomicU8 = AtomicU8::new(0);
static GAME_HWND: AtomicIsize = AtomicIsize::new(0);
static TEXTURE_TABLE_DIRTY: AtomicBool = AtomicBool::new(false);

const TEXTURE_DUMP_PERIOD: u64 = 300;

/// 紋理種類鍵：建立描述中決定種類的全部欄位，欄位次序即排序次序
/// （先尺寸、後格式與旗標），輸出表格因此按大小排列。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct TextureKind {
    width_px: u32,
    height_px: u32,
    mip_levels: u32,
    array_size: u32,
    format_code: i32,
    sample_count: u32,
    usage_code: i32,
    bind_flags: u32,
    cpu_flags: u32,
    misc_flags: u32,
    with_initial_data: bool,
}

/// 某種紋理的出現統計：次數與首次、最近出現的幀號。
#[derive(Clone, Copy)]
struct TextureKindStats {
    seen_count: u64,
    first_seen_frame: u64,
    last_seen_frame: u64,
}

static TEXTURE_KINDS: LazyLock<Mutex<HashMap<TextureKind, TextureKindStats>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 鎖定互斥量；即使先前持有者 panic 而令鎖中毒，也取回內部資料繼續使用，
/// 與原本逐處 `unwrap_or_else(|e| e.into_inner())` 的處理一致。
fn lock_recovering<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 讀出跳板槽位中保存的原函數位址，還原成呼叫端宣告的函數指標型別。
///
/// # Safety
/// 槽位必須已在攔截啟用前存入與 `T` 簽名完全相同的函數位址（見 `install` 與
/// `crate::hooks::enable_all` 的先後次序），且 `T` 為函數指標大小。
unsafe fn load_trampoline<T: Copy>(slot: &AtomicUsize) -> T {
    // SAFETY: 槽位內容與目標型別的對應關係由呼叫端合約保證（見上）；讀取次序
    // 沿用原本的 Acquire，與安裝時的寫入配對。
    unsafe { std::mem::transmute_copy(&slot.load(Ordering::Acquire)) }
}

// ── 二、對外入口 ─────────────────────────────────────────────────

/// 安裝全部攔截（只安裝、不啟用；啟用由 `crate::hooks::enable_all` 負責）。
///
/// 位址來源：先問程序外的探針。在遊戲內自建交換鏈曾令 OptiScaler 與 Steam
/// 覆蓋層在首幀崩潰，故探針可用時不在遊戲內建裝置；探針缺席或失敗才後備。
///
/// Present／Present1 同時攔虛表入口與函數本體：有些圖層在外掛載入前已保存
/// 函數位址、直接呼叫本體，永不經虛表（例如放在遊戲資料夾的 dxgi.dll 層，
/// 曾令駕駛室畫面全黑且遊戲被誤判已關閉）；同一幀先後經過兩處時只處理一次
/// （見 `PresentNesting`）。虛表不在任何模組映像內（堆積記憶體，可能是物件
/// 私有的）時只攔本體。安裝次序固定：裝置函數、Present 類、渲染目標函數。
///
/// # Safety
/// 在遊戲程序內、攔截啟用之前呼叫。
pub unsafe fn install() -> Result<(), String> {
    unsafe {
        let targets = match targets_from_probe() {
            Ok(targets) => {
                log!("the functions to hook found by the probe, outside the game");
                targets
            }
            Err(why) => {
                log!("the probe couldn't find the functions to hook ({why}): found with a throwaway device here");
                targets_from_throwaway()?
            }
        };

        hook(
            targets.addr_create_texture2d,
            detour_create_texture2d as *mut c_void,
            &TRAMPOLINE_CREATE_TEXTURE2D,
            "CreateTexture2D",
        )?;
        hook(
            targets.addr_create_srv,
            detour_create_srv as *mut c_void,
            &TRAMPOLINE_CREATE_SRV,
            "CreateShaderResourceView",
        )?;
        hook(
            targets.addr_ps_set_srv,
            detour_ps_set_srv as *mut c_void,
            &TRAMPOLINE_PS_SET_SRV,
            "PSSetShaderResources",
        )?;
        if crate::hooks::in_a_module(targets.addr_swapchain_vtable) {
            hook_present_entry_and_body(
                targets.addr_swapchain_vtable,
                VTBL_SWAPCHAIN_PRESENT,
                targets.addr_present,
                [detour_present as *mut c_void, detour_present_body as *mut c_void],
                [&TRAMPOLINE_PRESENT, &TRAMPOLINE_PRESENT_BODY],
                "Present",
            )?;
            hook_present_entry_and_body(
                targets.addr_swapchain_vtable,
                VTBL_SWAPCHAIN1_PRESENT1,
                targets.addr_present1,
                [detour_present1 as *mut c_void, detour_present1_body as *mut c_void],
                [&TRAMPOLINE_PRESENT1, &TRAMPOLINE_PRESENT1_BODY],
                "Present1",
            )?;
            remember_present_bodies(&targets);
        } else {
            log!(
                "the swap chain's vtable isn't in a module ({:#x}): Present hooked in its code",
                targets.addr_swapchain_vtable
            );
            hook(targets.addr_present, detour_present as *mut c_void, &TRAMPOLINE_PRESENT, "Present")?;
            hook(targets.addr_present1, detour_present1 as *mut c_void, &TRAMPOLINE_PRESENT1, "Present1")?;
        }
        hook(
            targets.addr_om_set_rt,
            detour_om_set_rt as *mut c_void,
            &TRAMPOLINE_OM_SET_RT,
            "OMSetRenderTargets",
        )?;
        hook(
            targets.addr_om_set_rt_and_uavs,
            detour_om_set_rt_and_uavs as *mut c_void,
            &TRAMPOLINE_OM_SET_RT_AND_UAVS,
            "OMSetRenderTargetsAndUnorderedAccessViews",
        )?;
        Ok(())
    }
}

/// 攔截啟用後，記下 Present／Present1 本體首批位元組作為日後比對基準。
///
/// # Safety
/// 必須在 `install` 與 `crate::hooks::enable_all` 之後呼叫。
pub unsafe fn note_present_code() {
    for watched in lock_recovering(&WATCHED_PRESENT_CODE).iter_mut() {
        watched.bytes_we_left = Some(unsafe { crate::hooks::first_bytes(watched.fn_addr) });
    }
}

/// 每個遙測幀呼叫一次：若 Present 長時間沒有進來，且本體首批位元組已被
/// 他人的跳轉覆寫（例如 RTSS 在遊戲首幀寫入自己的攔截），就在它前面
/// 重新裝上我們的攔截；每函數至多 `MAX_REHOOKS` 次。
pub fn keep_present_hooked() {
    let game_frames = TELEMETRY_FRAMES_SINCE_PRESENT.fetch_add(1, Ordering::Relaxed) + 1;
    let presented = PRESENT_COUNT.load(Ordering::Relaxed);
    if presented != LAST_SEEN_PRESENT_COUNT.swap(presented, Ordering::Relaxed) {
        TELEMETRY_FRAMES_SINCE_PRESENT.store(0, Ordering::Relaxed);
        return;
    }
    if game_frames < PRESENT_STALL_FRAMES {
        return;
    }
    TELEMETRY_FRAMES_SINCE_PRESENT.store(0, Ordering::Relaxed);
    guarded(|| {
        for watched in lock_recovering(&WATCHED_PRESENT_CODE).iter_mut() {
            let Some(bytes_we_left) = watched.bytes_we_left else { continue };
            let now = unsafe { crate::hooks::first_bytes(watched.fn_addr) };
            if now == bytes_we_left
                || watched.rehook_count >= MAX_REHOOKS
                || crate::hooks::jump_of(watched.fn_addr, now).is_none()
            {
                continue;
            }
            watched.rehook_count += 1;
            let rehooked = unsafe {
                crate::hooks::hook_over_jump(
                    watched.fn_addr,
                    watched.our_detour,
                    watched.trampoline_slot,
                    watched.label,
                )
            };
            match rehooked {
                Ok(()) => {
                    watched.bytes_we_left = Some(unsafe { crate::hooks::first_bytes(watched.fn_addr) });
                }
                Err(why) => log!("couldn't hook {} again: {why}", watched.label),
            }
        }
    });
}

/// 卸載時輸出診斷（攔截本身由 `crate::hooks::remove_all` 移除）。
pub fn on_unload() {
    write_texture_table();
    screens::log_stats();
}

/// 遊戲視窗是否正顯示（可見且未最小化，不論是否在最前：縮放工具的視窗
/// 蓋在遊戲前面時遊戲仍算顯示）。尚未知道視窗時回傳否。
pub fn game_shown() -> bool {
    let window = HWND(GAME_HWND.load(Ordering::Relaxed) as *mut c_void);
    !window.is_invalid() && unsafe { IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() }
}

// ── 三、待攔截函數位址的取得（探針優先，一次性裝置後備） ─────────

/// 待攔截函數的位址全集，欄位次序與安裝次序無關、只作清單。
#[derive(Debug)]
struct HookTargets {
    addr_create_texture2d: usize,
    addr_create_srv: usize,
    addr_ps_set_srv: usize,
    addr_om_set_rt: usize,
    addr_om_set_rt_and_uavs: usize,
    addr_present: usize,
    addr_present1: usize,
    addr_swapchain_vtable: usize,
}

/// 探針程序的最長等待時間（它要建裝置，正常遠少於一秒）。
const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// 由外掛旁邊的探針程序查得位址，再換算到遊戲內同一 DLL 的對應位置
/// （探針與遊戲載入的是同一檔案，偏移相同）。
fn targets_from_probe() -> Result<HookTargets, String> {
    use yestplay_shared::probe;
    let plugin = probe::locate(targets_from_probe as *const () as usize).ok_or("the plugin's own file not found")?;
    let path = std::path::Path::new(&plugin.module).with_file_name(probe::FILE_NAME);
    if !path.is_file() {
        return Err(format!("no {} beside the plugin", probe::FILE_NAME));
    }
    run_probe_at(&path)
}

/// 執行指定路徑的探針（無主控台視窗、逾時殺掉），解析並換算其輸出。
fn run_probe_at(path: &std::path::Path) -> Result<HookTargets, String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use yestplay_shared::probe;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = std::process::Command::new(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("it couldn't start: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("no output")?;
    let reading = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < PROBE_TIMEOUT => std::thread::sleep(std::time::Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("it took over {} s", PROBE_TIMEOUT.as_secs()));
            }
            Err(e) => return Err(format!("it couldn't be waited for: {e}")),
        }
    };
    let output = reading.join().unwrap_or_default();
    if !status.success() {
        let mut why = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            let _ = stderr.read_to_string(&mut why);
        }
        return Err(format!("it ended with {status}: {}", why.trim()));
    }
    let found = probe::parse(&output)?;
    let at = |name: &str| probe::resolve(&found[name]).map_err(|why| format!("{name}: {why}"));
    log!(
        "probe: dxgi.dll's Present at +{:#x}, its swap chain vtable at +{:#x}, in {:.0} ms",
        found["present"].offset,
        found["swapchain_vtable"].offset,
        started.elapsed().as_secs_f64() * 1000.0
    );
    Ok(HookTargets {
        addr_create_texture2d: at("create_texture2d")?,
        addr_create_srv: at("create_shader_resource_view")?,
        addr_ps_set_srv: at("ps_set_shader_resources")?,
        addr_om_set_rt: at("om_set_render_targets")?,
        addr_om_set_rt_and_uavs: at("om_set_render_targets_and_uavs")?,
        addr_present: at("present")?,
        addr_present1: at("present1")?,
        addr_swapchain_vtable: at("swapchain_vtable")?,
    })
}

/// 後備路線：在本程序建隱藏視窗與一次性裝置讀虛表。會驚動監看交換鏈的
/// 工具，故只在探針不可用時走。
///
/// # Safety
/// 在可擁有視窗的執行緒（遊戲主執行緒、初始化時）呼叫。
unsafe fn targets_from_throwaway() -> Result<HookTargets, String> {
    unsafe {
        let hinstance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("yestplay-dummy"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            64,
            64,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW: {e}"))?;

        let result = read_targets_from_device(hwnd);
        let _ = DestroyWindow(hwnd);
        result
    }
}

/// 一次性交換鏈的描述：64×64、單緩衝、捨棄式交換效果，只為讀取虛表而存在。
fn throwaway_swapchain_desc(hwnd: HWND) -> DXGI_SWAP_CHAIN_DESC {
    DXGI_SWAP_CHAIN_DESC {
        BufferDesc: DXGI_MODE_DESC {
            Width: 64,
            Height: 64,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ..Default::default()
        },
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 1,
        OutputWindow: hwnd,
        Windowed: BOOL::from(true),
        SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
        Flags: 0,
    }
}

/// 在 `hwnd` 上建一次性裝置與交換鏈，趁物件存活時讀齊虛表入口。
/// 裝置內容的虛表是其私有記憶體，物件釋放後即失效，必須當場讀完。
///
/// # Safety
/// `hwnd` 是本執行緒存活的視窗。
unsafe fn read_targets_from_device(hwnd: HWND) -> Result<HookTargets, String> {
    unsafe {
        let desc = throwaway_swapchain_desc(hwnd);
        let mut swapchain: Option<IDXGISwapChain> = None;
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        D3D11CreateDeviceAndSwapChain(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            D3D11_SDK_VERSION,
            Some(&desc),
            Some(&mut swapchain),
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .map_err(|e| format!("D3D11CreateDeviceAndSwapChain: {e}"))?;

        let device = device.ok_or("no dummy device")?;
        let context = context.ok_or("no dummy context")?;
        let swapchain = swapchain.ok_or("no dummy swap chain")?;
        Ok(HookTargets {
            addr_create_texture2d: vtable_entry(device.as_raw(), VTBL_DEVICE_CREATE_TEXTURE2D),
            addr_create_srv: vtable_entry(device.as_raw(), VTBL_DEVICE_CREATE_SHADER_RESOURCE_VIEW),
            addr_ps_set_srv: vtable_entry(context.as_raw(), VTBL_CONTEXT_PS_SET_SHADER_RESOURCES),
            addr_om_set_rt: vtable_entry(context.as_raw(), VTBL_CONTEXT_OM_SET_RENDER_TARGETS),
            addr_om_set_rt_and_uavs: vtable_entry(context.as_raw(), VTBL_CONTEXT_OM_SET_RENDER_TARGETS_AND_UAVS),
            addr_present: vtable_entry(swapchain.as_raw(), VTBL_SWAPCHAIN_PRESENT),
            addr_present1: vtable_entry(swapchain.as_raw(), VTBL_SWAPCHAIN1_PRESENT1),
            addr_swapchain_vtable: *(swapchain.as_raw() as *const usize),
        })
    }
}

// ── 四、Present／Present1：虛表與函數本體雙路攔截 ───────────────

/// 同時攔截交換鏈函數的虛表入口與函數本體；但若本體在我們之前已被他人
/// 攔截、且虛表入口正指向本體，則只攔本體、入口原樣不動。
///
/// 原因：有工具每見一個交換鏈就攔截入口所指的函數、且全域共用一個跳板
/// （Steam 覆蓋層即如此）。若我們先改入口指向自己的攔截函數，它下次見
/// 交換鏈便會攔截我們的攔截函數，兩者互相呼叫直至堆疊耗盡（曾有玩家
/// 因此崩潰）。入口保持指向已被它攔截的本體，它便不會再動手。
///
/// # Safety
/// `vtable` 是交換鏈類別的虛表，`slot` 是該函數的入口格，`code` 是函數
/// 起始位址，兩個攔截函數簽名與原函數相同並經各自跳板呼叫原函數。
unsafe fn hook_present_entry_and_body(
    vtable: usize,
    slot: usize,
    code: usize,
    detours: [*mut c_void; 2],
    originals: [&'static AtomicUsize; 2],
    label: &str,
) -> Result<(), String> {
    let entry = vtable + slot * size_of::<usize>();
    let (points_at, other) =
        unsafe { (std::ptr::read_volatile(entry as *const usize), crate::hooks::another_hook_at(code)) };
    match other {
        Some(other) if points_at == code => log!(
            "{label}'s code carries another's hook (in {}), made before ours: hooked in its code alone, its vtable \
             entry left pointing at it",
            crate::hooks::module_of(other)
        ),
        _ => unsafe { crate::hooks::hook_vtable(vtable, slot, detours[0], originals[0], label) }?,
    }
    unsafe { hook(code, detours[1], originals[1], &format!("{label} (its code)")) }
}

/// 把 Present／Present1 函數本體的攔截登記入監看清單，供 `note_present_code`
/// 記錄首批位元組、`keep_present_hooked` 日後比對是否被他人覆寫。
fn remember_present_bodies(targets: &HookTargets) {
    let mut watched = lock_recovering(&WATCHED_PRESENT_CODE);
    for (fn_addr, our_detour, trampoline_slot, label) in [
        (
            targets.addr_present,
            detour_present_body as *const () as usize,
            &TRAMPOLINE_PRESENT_BODY,
            "Present (its code)",
        ),
        (
            targets.addr_present1,
            detour_present1_body as *const () as usize,
            &TRAMPOLINE_PRESENT1_BODY,
            "Present1 (its code)",
        ),
    ] {
        watched.push(WatchedPresentFn {
            fn_addr,
            our_detour,
            trampoline_slot,
            label,
            bytes_we_left: None,
            rehook_count: 0,
        });
    }
}

// 本執行緒目前嵌套在幾層 Present／Present1 攔截之內（見 PresentNesting）。
thread_local! {
    static PRESENT_NESTING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

// 已記錄過的最深嵌套層數：每種新深度只記一次，上限見 MAX_NESTING_REPORTED。
static DEEPEST_NESTING_REPORTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
const MAX_NESTING_REPORTED: u32 = 8;

/// 一次經攔截進入的 Present／Present1 呼叫，存活期間計入嵌套深度。
/// 只有最外層處理該幀：內層是同一幀經過第二處攔截（虛表入口後到本體），
/// 或覆蓋在 Present 之上的圖層（升頻／補幀工具）回呼。深度超過兩層的新
/// 深度只記錄一次，曾有此類圖層令遊戲堆疊耗盡崩潰，記錄供事後診斷。
struct PresentNesting {
    is_outermost: bool,
}

impl PresentNesting {
    fn begin(which: &str) -> Self {
        let depth = PRESENT_NESTING.with(|depth| {
            depth.set(depth.get() + 1);
            depth.get()
        });
        if depth > 2
            && depth <= MAX_NESTING_REPORTED
            && DEEPEST_NESTING_REPORTED.fetch_max(depth, Ordering::AcqRel) < depth
        {
            guarded(|| {
                log!(
                    "{which} called again inside itself on one thread: {depth} deep (a layer over Present calling back)"
                )
            });
        }
        PresentNesting { is_outermost: depth == 1 }
    }
}

impl Drop for PresentNesting {
    fn drop(&mut self) {
        PRESENT_NESTING.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Present 經攔截進入：最外層先處理該幀，再經跳板呼叫原函數。
///
/// # Safety
/// `this` 與參數是遊戲本次呼叫的原樣；跳板槽位已存入 Present 簽名的函數。
unsafe fn forward_present(
    this: *mut c_void,
    sync_interval: u32,
    flags: u32,
    trampoline_slot: &AtomicUsize,
) -> HRESULT {
    let depth = PresentNesting::begin("Present");
    unsafe {
        if depth.is_outermost {
            guarded(|| handle_present_frame(this));
        }
        let original: SigPresent = load_trampoline(trampoline_slot);
        original(this, sync_interval, flags)
    }
}

/// Present1 經攔截進入，處理方式與 `forward_present` 相同。
///
/// # Safety
/// 與 `forward_present` 相同，簽名換成 Present1。
unsafe fn forward_present1(
    this: *mut c_void,
    sync_interval: u32,
    flags: u32,
    params: *const DXGI_PRESENT_PARAMETERS,
    trampoline_slot: &AtomicUsize,
) -> HRESULT {
    let depth = PresentNesting::begin("Present1");
    unsafe {
        if depth.is_outermost {
            guarded(|| handle_present_frame(this));
        }
        let original: SigPresent1 = load_trampoline(trampoline_slot);
        original(this, sync_interval, flags, params)
    }
}

// Present／Present1 的四個攔截入口：虛表入口與函數本體各一，
// 分別經各自的跳板轉交 forward_present／forward_present1。
unsafe extern "system" fn detour_present(this: *mut c_void, sync_interval: u32, flags: u32) -> HRESULT {
    unsafe { forward_present(this, sync_interval, flags, &TRAMPOLINE_PRESENT) }
}

unsafe extern "system" fn detour_present_body(this: *mut c_void, sync_interval: u32, flags: u32) -> HRESULT {
    unsafe { forward_present(this, sync_interval, flags, &TRAMPOLINE_PRESENT_BODY) }
}

unsafe extern "system" fn detour_present1(
    this: *mut c_void,
    sync_interval: u32,
    flags: u32,
    params: *const DXGI_PRESENT_PARAMETERS,
) -> HRESULT {
    unsafe { forward_present1(this, sync_interval, flags, params, &TRAMPOLINE_PRESENT1) }
}

unsafe extern "system" fn detour_present1_body(
    this: *mut c_void,
    sync_interval: u32,
    flags: u32,
    params: *const DXGI_PRESENT_PARAMETERS,
) -> HRESULT {
    unsafe { forward_present1(this, sync_interval, flags, params, &TRAMPOLINE_PRESENT1_BODY) }
}

// ── 五、裝置與裝置內容的攔截 ─────────────────────────────────────

/// 攔截 `ID3D11Device::CreateTexture2D`：先讓原函數建立，再登記種類。
///
/// # Safety
/// 以原函數的參數被呼叫，跳板已在啟用前存好。
unsafe extern "system" fn detour_create_texture2d(
    this: *mut c_void,
    desc: *const D3D11_TEXTURE2D_DESC,
    initial_data: *const D3D11_SUBRESOURCE_DATA,
    texture: *mut *mut c_void,
) -> HRESULT {
    unsafe {
        let original: SigCreateTexture2d = load_trampoline(&TRAMPOLINE_CREATE_TEXTURE2D);
        let result = original(this, desc, initial_data, texture);
        if let Some(desc) = desc.as_ref() {
            guarded(|| note_texture_kind(desc, !initial_data.is_null()));
        }
        result
    }
}

/// 攔截 `ID3D11Device::CreateShaderResourceView`：建立成功後通知畫面
/// 模組——平板畫面紋理的檢視正是在此被遊戲建立。
///
/// # Safety
/// 以原函數的參數被呼叫，跳板已在啟用前存好。
unsafe extern "system" fn detour_create_srv(
    this: *mut c_void,
    resource: *mut c_void,
    desc: *const c_void,
    view: *mut *mut c_void,
) -> HRESULT {
    unsafe {
        let original: SigCreateSrv =
            load_trampoline(&TRAMPOLINE_CREATE_SRV);
        let result = original(this, resource, desc, view);
        if result.is_ok() && !resource.is_null() && !view.is_null() && !(*view).is_null() {
            let made = *view;
            guarded(|| screens::on_view_created(resource, made));
        }
        result
    }
}

/// 攔截 `ID3D11DeviceContext::PSSetShaderResources`：綁定前先讓畫面
/// 模組看過，再原樣轉交原函數。
///
/// # Safety
/// 以原函數的參數被呼叫，跳板已在啟用前存好。
unsafe extern "system" fn detour_ps_set_srv(
    this: *mut c_void,
    start_slot: u32,
    count: u32,
    views: *const *mut c_void,
) {
    unsafe {
        guarded(|| screens::on_set_shader_resources(this, count, views));
        let original: SigPsSetSrv =
            load_trampoline(&TRAMPOLINE_PS_SET_SRV);
        original(this, start_slot, count, views)
    }
}

/// 攔截 `ID3D11DeviceContext::OMSetRenderTargets`：同上，先看後轉交。
///
/// # Safety
/// 以原函數的參數被呼叫，跳板已在啟用前存好。
unsafe extern "system" fn detour_om_set_rt(
    this: *mut c_void,
    count: u32,
    views: *const *mut c_void,
    depth_stencil: *mut c_void,
) {
    unsafe {
        guarded(|| screens::on_set_render_targets(count, views));
        let original: SigOmSetRt = load_trampoline(&TRAMPOLINE_OM_SET_RT);
        original(this, count, views, depth_stencil)
    }
}

/// 攔截 `OMSetRenderTargetsAndUnorderedAccessViews`：保持現有目標不變的
/// 特殊計數（u32::MAX）不通知畫面模組，其餘同上。
///
/// # Safety
/// 以原函數的參數被呼叫，跳板已在啟用前存好。
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn detour_om_set_rt_and_uavs(
    this: *mut c_void,
    rtv_count: u32,
    views: *const *mut c_void,
    depth_stencil: *mut c_void,
    uav_start: u32,
    uav_count: u32,
    uavs: *const *mut c_void,
    uav_initial_counts: *const u32,
) {
    unsafe {
        if rtv_count != u32::MAX {
            guarded(|| screens::on_set_render_targets(rtv_count, views));
        }
        let original: SigOmSetRtAndUavs =
            load_trampoline(&TRAMPOLINE_OM_SET_RT_AND_UAVS);
        original(this, rtv_count, views, depth_stencil, uav_start, uav_count, uavs, uav_initial_counts)
    }
}

// ── 六、每一幀的處理：視窗、渲染器與顯示配接器 ───────────────────

/// 處理一幀的呈現：推進幀時鐘、通知畫面與按鍵、寫心跳，並按固定週期
/// 檢查視窗模式與輸出紋理表。
///
/// # Safety
/// `swapchain` 是遊戲存活中的交換鏈，處於其 Present 呼叫之內。
unsafe fn handle_present_frame(swapchain: *mut c_void) {
    unsafe {
        let frame = PRESENT_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
        screens::on_frame(frame);
        crate::input::on_frame();
        crate::keybinds::on_frame();
        if let Some(bridge) = bridge::get() {
            bridge.plugin.heartbeat.store(frame, Ordering::Release);
        }
        if !RENDERER_LOGGED.swap(true, Ordering::Relaxed) {
            report_renderer(swapchain);
        }
        if frame == 1 || frame.is_multiple_of(WINDOW_CHECK_PERIOD) {
            check_window_mode(swapchain);
        }
        if frame.is_multiple_of(TEXTURE_DUMP_PERIOD) {
            if TEXTURE_TABLE_DIRTY.swap(false, Ordering::Relaxed) {
                write_texture_table();
            }
            if frame.is_multiple_of(TEXTURE_DUMP_PERIOD * 10) {
                screens::log_stats();
            }
        }
    }
}

/// 檢查遊戲視窗形態（獨佔全螢幕／無邊框覆蓋螢幕／一般視窗，及是否在
/// 背景），有變化才記錄。不同形態下隱藏畫面的合成方式不同，畫面緩慢或
/// 凍結的日誌需要知道當時是哪一種。
///
/// # Safety
/// 與 `handle_present_frame` 相同。
unsafe fn check_window_mode(swapchain: *mut c_void) {
    unsafe {
        let Some(swapchain) = IDXGISwapChain::from_raw_borrowed(&swapchain) else { return };
        let mut fullscreen = BOOL::default();
        let exclusive = swapchain.GetFullscreenState(Some(&mut fullscreen), None).is_ok() && fullscreen.as_bool();
        let Ok(desc) = swapchain.GetDesc() else { return };
        GAME_HWND.store(desc.OutputWindow.0 as isize, Ordering::Relaxed);
        let mut rect = RECT::default();
        let covers = !exclusive
            && GetWindowRect(desc.OutputWindow, &mut rect).is_ok()
            && swapchain.GetContainingOutput().and_then(|output| output.GetDesc()).is_ok_and(|said| {
                let monitor = said.DesktopCoordinates;
                rect.left <= monitor.left
                    && rect.top <= monitor.top
                    && rect.right >= monitor.right
                    && rect.bottom >= monitor.bottom
            });
        let behind = GetForegroundWindow() != desc.OutputWindow;
        let mode = encode_window_mode(exclusive, covers, behind);
        if LAST_WINDOW_MODE.swap(mode, Ordering::Relaxed) != mode {
            log!("game window: {}", describe_window_mode(mode));
        }
    }
}

/// 視窗模式編碼（永不為 0，0 留給「尚未記錄」）：獨佔 1、無邊框 2、
/// 視窗 3，背景再加 4。
fn encode_window_mode(exclusive: bool, covers: bool, behind: bool) -> u8 {
    (if exclusive {
        1
    } else if covers {
        2
    } else {
        3
    }) | if behind { 4 } else { 0 }
}

/// 視窗模式編碼的人讀文字（日誌用，原文保留）。
fn describe_window_mode(mode: u8) -> String {
    let shape = match mode & 3 {
        1 => "exclusive fullscreen",
        2 => "borderless fullscreen",
        _ => "a window",
    };
    if mode & 4 != 0 { format!("{shape}, in the background") } else { shape.to_owned() }
}

/// 首次 Present 時記錄渲染器與交換鏈形態，並公佈顯示配接器。
///
/// # Safety
/// 與 `handle_present_frame` 相同。
unsafe fn report_renderer(swapchain: *mut c_void) {
    unsafe {
        let d3d12_loaded = GetModuleHandleW(w!("d3d12.dll")).is_ok();
        log!("first Present; d3d12.dll loaded: {d3d12_loaded}");
        let Some(swapchain) = IDXGISwapChain::from_raw_borrowed(&swapchain) else { return };
        if let Ok(desc) = swapchain.GetDesc() {
            log!(
                "swap chain: {}x{} format {} buffers {} swap effect {} windowed {}",
                desc.BufferDesc.Width,
                desc.BufferDesc.Height,
                desc.BufferDesc.Format.0,
                desc.BufferCount,
                desc.SwapEffect.0,
                desc.Windowed.as_bool()
            );
        }
        match swapchain.GetDevice::<ID3D11Device>() {
            Ok(device) => {
                log!("renderer: Direct3D 11 (feature level {:#x})", device.GetFeatureLevel().0);
                share_adapter_with_app(&device);
            }
            Err(_) => log!("renderer: NOT Direct3D 11 (swap chain device is not an ID3D11Device)"),
        }
    }
}

/// 把遊戲渲染所在的 GPU（LUID）告訴主程式，讓它在同一配接器上建立
/// 共享幀紋理；寫入次序與原子序與原版一致，pid 最後以 Release 公佈。
///
/// # Safety
/// `device` 是遊戲存活中的裝置。
unsafe fn share_adapter_with_app(device: &ID3D11Device) {
    unsafe {
        let Some(bridge) = bridge::get() else { return };
        let Ok(adapter) = device.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()) else { return };
        let Ok(desc) = adapter.GetDesc() else { return };
        let plugin = &bridge.plugin;
        plugin.adapter_luid_low.store(desc.AdapterLuid.LowPart, Ordering::Relaxed);
        plugin.adapter_luid_high.store(desc.AdapterLuid.HighPart, Ordering::Relaxed);
        plugin.game.store(yestplay_shared::game_number(crate::game_id()), Ordering::Relaxed);
        plugin.pid.store(std::process::id(), Ordering::Release);
        let name = String::from_utf16_lossy(&desc.Description);
        log!(
            "adapter: {} (LUID {:#x}:{:#x})",
            name.trim_end_matches('\0'),
            desc.AdapterLuid.HighPart,
            desc.AdapterLuid.LowPart
        );
    }
}

// ── 七、紋理種類登記與輸出 ───────────────────────────────────────

impl TextureKind {
    /// 由建立紋理時的描述摘出種類鍵；欄位對應與次序與描述逐項對齊。
    fn from_desc(desc: &D3D11_TEXTURE2D_DESC, with_initial_data: bool) -> Self {
        Self {
            width_px: desc.Width,
            height_px: desc.Height,
            mip_levels: desc.MipLevels,
            array_size: desc.ArraySize,
            format_code: desc.Format.0,
            sample_count: desc.SampleDesc.Count,
            usage_code: desc.Usage.0,
            bind_flags: desc.BindFlags,
            cpu_flags: desc.CPUAccessFlags,
            misc_flags: desc.MiscFlags,
            with_initial_data,
        }
    }
}

/// 登記一次紋理建立：新種類即時記錄，全部種類標記為待輸出。
fn note_texture_kind(desc: &D3D11_TEXTURE2D_DESC, with_initial_data: bool) {
    let key = TextureKind::from_desc(desc, with_initial_data);
    let frame = PRESENT_COUNT.load(Ordering::Relaxed);
    let mut textures = lock_recovering(&TEXTURE_KINDS);
    match textures.get_mut(&key) {
        Some(stat) => {
            stat.seen_count += 1;
            stat.last_seen_frame = frame;
        }
        None => {
            textures.insert(
                key,
                TextureKindStats { seen_count: 1, first_seen_frame: frame, last_seen_frame: frame },
            );
            drop(textures);
            log!("new texture kind @frame {frame}: {}", format_texture_kind(&key));
        }
    }
    TEXTURE_TABLE_DIRTY.store(true, Ordering::Relaxed);
}

/// 把紋理種類表寫到 textures.txt（在日誌執行緒執行；先在鎖內複製表格，
/// 組字與寫檔在鎖外進行，不阻塞紋理建立）。
fn write_texture_table() {
    log::write_file_later("textures.txt", || {
        let mut rows: Vec<(TextureKind, TextureKindStats)> = {
            let textures = lock_recovering(&TEXTURE_KINDS);
            textures.iter().map(|(key, stat)| (*key, *stat)).collect()
        };
        rows.sort_by_key(|(key, _)| *key);
        let mut out = String::from("# texture kinds seen by CreateTexture2D (sorted by size)\n");
        out += &format!("# frame {}\n", PRESENT_COUNT.load(Ordering::Relaxed));
        out += "#   count  first_frame  last_frame  description\n";
        for (key, stat) in rows {
            out +=
                &format!(
                    "{:>9}  {:>11}  {:>10}  {}\n",
                    stat.seen_count,
                    stat.first_seen_frame,
                    stat.last_seen_frame,
                    format_texture_kind(&key)
                );
        }
        out
    });
}

/// 紋理種類的一行文字描述（日誌與表格共用，格式原樣保留）。
fn format_texture_kind(key: &TextureKind) -> String {
    format!(
        "{}x{} mips={} array={} fmt={} samples={} usage={} bind={:#x} cpu={:#x} misc={:#x} init={}",
        key.width_px,
        key.height_px,
        key.mip_levels,
        key.array_size,
        key.format_code,
        key.sample_count,
        key.usage_code,
        key.bind_flags,
        key.cpu_flags,
        key.misc_flags,
        key.with_initial_data
    )
}

// ── 測試 ─────────────────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;

    /// 探針在自己程序查得、換算回來的位址，應與本程序一次性裝置的完全一致。
    #[test]
    #[ignore = "runs the probe: build it first (cargo build -p yestplay-probe)"]
    fn the_probe_finds_what_a_throwaway_device_here_has() {
        let probe = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug")
            .join(yestplay_shared::probe::FILE_NAME);
        assert!(probe.is_file(), "no probe at {}: cargo build -p yestplay-probe", probe.display());
        let probed = run_probe_at(&probe).unwrap();
        let here = unsafe { targets_from_throwaway() }.unwrap();
        assert_eq!(probed.addr_create_texture2d, here.addr_create_texture2d);
        assert_eq!(probed.addr_create_srv, here.addr_create_srv);
        assert_eq!(probed.addr_ps_set_srv, here.addr_ps_set_srv);
        assert_eq!(probed.addr_om_set_rt, here.addr_om_set_rt);
        assert_eq!(probed.addr_om_set_rt_and_uavs, here.addr_om_set_rt_and_uavs);
        assert_eq!(probed.addr_present, here.addr_present);
        assert_eq!(probed.addr_present1, here.addr_present1);
        assert_eq!(probed.addr_swapchain_vtable, here.addr_swapchain_vtable);
        assert!(run_probe_at(std::path::Path::new("no-such-probe.exe")).unwrap_err().contains("couldn't start"));
    }

    /// 兩種交換鏈共用同一虛表；改入口後真 Present 經攔截再入 dxgi 原函數，
    /// 移除後入口回復原樣。
    #[test]
    fn present_hooked_in_the_shared_vtable_reaches_dxgis_own() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn counting(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
            CALLS.fetch_add(1, Ordering::Relaxed);
            unsafe {
                let original: SigPresent = load_trampoline(&ORIGINAL);
                original(this, sync, flags)
            }
        }
        let _one_at_a_time = crate::hooks::VTABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let make = |effect: windows::Win32::Graphics::Dxgi::DXGI_SWAP_EFFECT, count: u32| {
                let hinstance = GetModuleHandleW(None).unwrap();
                let hwnd = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("yestplay-test"),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    64,
                    64,
                    None,
                    None,
                    Some(hinstance.into()),
                    None,
                )
                .unwrap();
                let desc = DXGI_SWAP_CHAIN_DESC {
                    BufferDesc: DXGI_MODE_DESC {
                        Width: 64,
                        Height: 64,
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        ..Default::default()
                    },
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: count,
                    OutputWindow: hwnd,
                    Windowed: BOOL::from(true),
                    SwapEffect: effect,
                    Flags: 0,
                };
                let mut swapchain: Option<IDXGISwapChain> = None;
                D3D11CreateDeviceAndSwapChain(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_FLAG(0),
                    None,
                    D3D11_SDK_VERSION,
                    Some(&desc),
                    Some(&mut swapchain),
                    None,
                    None,
                    None,
                )
                .unwrap();
                (swapchain.unwrap(), hwnd)
            };
            let (throwaway, first) = make(DXGI_SWAP_EFFECT_DISCARD, 1);
            let (flip, second) = make(windows::Win32::Graphics::Dxgi::DXGI_SWAP_EFFECT_FLIP_DISCARD, 2);
            let vtable = *(throwaway.as_raw() as *const usize);
            assert_eq!(*(flip.as_raw() as *const usize), vtable, "one vtable for both kinds");
            assert!(crate::hooks::in_a_module(vtable));
            let entry = vtable + VTBL_SWAPCHAIN_PRESENT * size_of::<usize>();
            let before = *(entry as *const usize);
            crate::hooks::hook_vtable(vtable, VTBL_SWAPCHAIN_PRESENT, counting as *mut c_void, &ORIGINAL, "Present")
                .unwrap();
            assert!(flip.Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0)).is_ok());
            assert_eq!(CALLS.load(Ordering::Relaxed), 1);
            crate::hooks::remove_all();
            assert_eq!(*(entry as *const usize), before);
            assert!(flip.Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0)).is_ok());
            assert_eq!(CALLS.load(Ordering::Relaxed), 1, "no longer through the detour");
            drop((throwaway, flip));
            let _ = DestroyWindow(first);
            let _ = DestroyWindow(second);
        }
    }

    /// Steam 覆蓋層攔截方式的替身：每見交換鏈就攔入口所指函數（已攔則跳過），
    /// 全域共用一個跳板。
    mod steam {
        use super::*;
        use std::sync::atomic::AtomicBool;

        pub static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
        pub static PASSES: AtomicUsize = AtomicUsize::new(0);
        pub static LOOPED: AtomicBool = AtomicBool::new(false);
        static HOOKED: Mutex<Vec<(usize, Vec<u8>)>> = Mutex::new(Vec::new());
        thread_local! {
            static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        }

        pub fn reset() {
            ORIGINAL.store(0, Ordering::Release);
            PASSES.store(0, Ordering::Relaxed);
            LOOPED.store(false, Ordering::Relaxed);
        }

        unsafe extern "system" fn present(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
            PASSES.fetch_add(1, Ordering::Relaxed);
            let depth = DEPTH.with(|depth| {
                depth.set(depth.get() + 1);
                depth.get()
            });
            let result = if depth > 4 {
                LOOPED.store(true, Ordering::Relaxed);
                HRESULT(0)
            } else {
                unsafe {
                    let original: SigPresent = load_trampoline(&ORIGINAL);
                    original(this, sync, flags)
                }
            };
            DEPTH.with(|depth| depth.set(depth.get() - 1));
            result
        }

        unsafe fn hooked(target: usize) -> bool {
            let bytes = unsafe { crate::hooks::first_bytes(target) };
            let starts_with_a_jump = bytes[0] == 0xE9 || (bytes[0] == 0xFF && bytes[1] == 0x25);
            if starts_with_a_jump && HOOKED.lock().unwrap().iter().any(|(at, _)| *at == target) {
                return true;
            }
            let mut at = target;
            for _ in 0..5 {
                let Some(next) = crate::hooks::jump_of(at, unsafe { crate::hooks::first_bytes(at) }) else {
                    return false;
                };
                if crate::hooks::jump_end(next) == present as *const () as usize {
                    return true;
                }
                at = next;
            }
            false
        }

        pub unsafe fn sees(swapchain: &IDXGISwapChain) {
            unsafe {
                let target = crate::hooks::vtable_entry(swapchain.as_raw(), VTBL_SWAPCHAIN_PRESENT);
                if !hooked(target) {
                    ORIGINAL.store(inline_hook(target, present as *const () as usize), Ordering::Release);
                }
            }
        }

        unsafe fn write(at: usize, bytes: &[u8]) {
            use windows::Win32::System::Diagnostics::Debug::FlushInstructionCache;
            use windows::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, PAGE_PROTECTION_FLAGS, VirtualProtect};
            use windows::Win32::System::Threading::GetCurrentProcess;
            let mut was = PAGE_PROTECTION_FLAGS(0);
            unsafe {
                VirtualProtect(at as *const c_void, bytes.len(), PAGE_EXECUTE_READWRITE, &mut was).unwrap();
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len());
                let mut again = PAGE_PROTECTION_FLAGS(0);
                let _ = VirtualProtect(at as *const c_void, bytes.len(), was, &mut again);
                let _ = FlushInstructionCache(GetCurrentProcess(), Some(at as *const c_void), bytes.len());
            }
        }

        unsafe fn inline_hook(target: usize, detour: usize) -> usize {
            use iced_x86::{
                BlockEncoder, BlockEncoderOptions, Code, Decoder, DecoderOptions, Instruction, InstructionBlock,
            };
            unsafe {
                let code = std::slice::from_raw_parts(target as *const u8, 32);
                let mut decoder = Decoder::with_ip(64, code, target as u64, DecoderOptions::NONE);
                let (mut moved, mut length) = (Vec::new(), 0);
                while length < 5 {
                    let instruction = decoder.decode();
                    length += instruction.len();
                    moved.push(instruction);
                }
                moved.push(Instruction::with_branch(Code::Jmp_rel32_64, (target + length) as u64).unwrap());
                let relay = crate::hooks::relay_near(target, detour).unwrap();
                let trampoline = relay + 64;
                let encoded = BlockEncoder::encode(
                    64,
                    InstructionBlock::new(&moved, trampoline as u64),
                    BlockEncoderOptions::NONE,
                )
                .unwrap();
                write(trampoline, &encoded.code_buffer);
                let mut patch = vec![0x90u8; length];
                patch[0] = 0xE9;
                patch[1..5].copy_from_slice(&((relay as isize - (target as isize + 5)) as i32).to_le_bytes());
                HOOKED.lock().unwrap().push((target, code[..length].to_vec()));
                write(target, &patch);
                trampoline
            }
        }

        pub unsafe fn unhook_all() {
            for (target, before) in HOOKED.lock().unwrap().drain(..).rev() {
                unsafe { write(target, &before) };
            }
        }
    }

    unsafe fn swap_chain() -> (IDXGISwapChain, HWND) {
        unsafe {
            let hinstance = GetModuleHandleW(None).unwrap();
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("yestplay-test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                64,
                64,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .unwrap();
            let desc = DXGI_SWAP_CHAIN_DESC {
                BufferDesc: DXGI_MODE_DESC {
                    Width: 64,
                    Height: 64,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    ..Default::default()
                },
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                OutputWindow: hwnd,
                Windowed: BOOL::from(true),
                SwapEffect: windows::Win32::Graphics::Dxgi::DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Flags: 0,
            };
            let mut swapchain: Option<IDXGISwapChain> = None;
            D3D11CreateDeviceAndSwapChain(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                None,
                D3D11_SDK_VERSION,
                Some(&desc),
                Some(&mut swapchain),
                None,
                None,
                None,
            )
            .unwrap();
            (swapchain.unwrap(), hwnd)
        }
    }

    /// 覆蓋層先攔或我們先攔，每幀都只經它一次、經我們一次，不互相回呼。
    #[test]
    fn the_steam_overlays_hook_and_ours_never_call_each_other_round() {
        static HANDLED: AtomicUsize = AtomicUsize::new(0);
        static VIA_VTABLE: AtomicUsize = AtomicUsize::new(0);
        static VIA_CODE: AtomicUsize = AtomicUsize::new(0);
        unsafe fn through(this: *mut c_void, sync: u32, flags: u32, original: &AtomicUsize) -> HRESULT {
            let depth = PresentNesting::begin("Present");
            if depth.is_outermost {
                HANDLED.fetch_add(1, Ordering::Relaxed);
            }
            unsafe {
                let original: SigPresent = load_trampoline(original);
                original(this, sync, flags)
            }
        }
        unsafe extern "system" fn vtable_detour(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
            unsafe { through(this, sync, flags, &VIA_VTABLE) }
        }
        unsafe extern "system" fn code_detour(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
            unsafe { through(this, sync, flags, &VIA_CODE) }
        }
        let _one_at_a_time = crate::hooks::VTABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let present = windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0);
        unsafe {
            for steam_first in [true, false] {
                steam::reset();
                HANDLED.store(0, Ordering::Relaxed);
                let order = if steam_first { "the overlay first" } else { "ours first" };
                let (swapchain, hwnd) = swap_chain();
                let vtable = *(swapchain.as_raw() as *const usize);
                let code = crate::hooks::vtable_entry(swapchain.as_raw(), VTBL_SWAPCHAIN_PRESENT);
                if steam_first {
                    steam::sees(&swapchain);
                }
                hook_present_entry_and_body(
                    vtable,
                    VTBL_SWAPCHAIN_PRESENT,
                    code,
                    [vtable_detour as *mut c_void, code_detour as *mut c_void],
                    [&VIA_VTABLE, &VIA_CODE],
                    "Present",
                )
                .unwrap();
                crate::hooks::enable_all().unwrap();
                if !steam_first {
                    steam::sees(&swapchain);
                }
                assert!(swapchain.Present(0, present).is_ok());
                let (other, other_window) = swap_chain();
                steam::sees(&other);
                assert!(swapchain.Present(0, present).is_ok());
                assert!(other.Present(0, present).is_ok());
                assert!(
                    !steam::LOOPED.load(Ordering::Relaxed),
                    "{order}: the overlay's hook and ours called each other round"
                );
                assert_eq!(
                    steam::PASSES.load(Ordering::Relaxed),
                    3,
                    "{order}: through the overlay's hook once a frame"
                );
                assert_eq!(HANDLED.load(Ordering::Relaxed), 3, "{order}: each frame ours once");
                crate::hooks::remove_all();
                steam::unhook_all();
                assert_eq!(
                    crate::hooks::vtable_entry(swapchain.as_raw(), VTBL_SWAPCHAIN_PRESENT),
                    code,
                    "{order}: put back"
                );
                drop((swapchain, other));
                let _ = DestroyWindow(hwnd);
                let _ = DestroyWindow(other_window);
            }
        }
    }

    /// 圖層保存位址直接呼叫本體、或經虛表再入本體，同一幀都只處理一次；
    /// 本體被他人覆寫後重新攔截，移除後對方的跳轉回復。
    #[test]
    fn a_frame_is_handled_once_whether_through_the_vtable_or_kept_by_a_layer() {
        static HANDLED: AtomicUsize = AtomicUsize::new(0);
        static VIA_VTABLE: AtomicUsize = AtomicUsize::new(0);
        static VIA_CODE: AtomicUsize = AtomicUsize::new(0);
        unsafe fn through(this: *mut c_void, sync: u32, flags: u32, original: &AtomicUsize) -> HRESULT {
            let depth = PresentNesting::begin("Present");
            if depth.is_outermost {
                HANDLED.fetch_add(1, Ordering::Relaxed);
            }
            unsafe {
                let original: SigPresent = load_trampoline(original);
                original(this, sync, flags)
            }
        }
        unsafe extern "system" fn vtable_detour(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
            unsafe { through(this, sync, flags, &VIA_VTABLE) }
        }
        unsafe extern "system" fn code_detour(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
            unsafe { through(this, sync, flags, &VIA_CODE) }
        }
        let _one_at_a_time = crate::hooks::VTABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let hinstance = GetModuleHandleW(None).unwrap();
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("yestplay-test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                64,
                64,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .unwrap();
            let desc = DXGI_SWAP_CHAIN_DESC {
                BufferDesc: DXGI_MODE_DESC {
                    Width: 64,
                    Height: 64,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    ..Default::default()
                },
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                OutputWindow: hwnd,
                Windowed: BOOL::from(true),
                SwapEffect: windows::Win32::Graphics::Dxgi::DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Flags: 0,
            };
            let mut swapchain: Option<IDXGISwapChain> = None;
            D3D11CreateDeviceAndSwapChain(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                None,
                D3D11_SDK_VERSION,
                Some(&desc),
                Some(&mut swapchain),
                None,
                None,
                None,
            )
            .unwrap();
            let swapchain = swapchain.unwrap();
            let vtable = *(swapchain.as_raw() as *const usize);
            let kept: SigPresent =
                std::mem::transmute(crate::hooks::vtable_entry(swapchain.as_raw(), VTBL_SWAPCHAIN_PRESENT));
            crate::hooks::hook_vtable(
                vtable,
                VTBL_SWAPCHAIN_PRESENT,
                vtable_detour as *mut c_void,
                &VIA_VTABLE,
                "Present",
            )
            .unwrap();
            crate::hooks::hook(kept as usize, code_detour as *mut c_void, &VIA_CODE, "Present (its code)").unwrap();
            crate::hooks::enable_all().unwrap();
            let ours = crate::hooks::first_bytes(kept as *const () as usize);
            let present = windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0);
            assert!(swapchain.Present(0, present).is_ok());
            assert_eq!(HANDLED.load(Ordering::Relaxed), 1, "through the vtable, then the code: one frame");
            let now = crate::hooks::first_bytes(kept as *const () as usize);
            if now != ours {
                assert!(crate::hooks::jump_of(kept as *const () as usize, now).is_some(), "another's plain jump");
                crate::hooks::hook_over_jump(
                    kept as *const () as usize,
                    code_detour as *const () as usize,
                    &VIA_CODE,
                    "Present (its code)",
                )
                .unwrap();
            }
            assert!(kept(swapchain.as_raw(), 0, 0).is_ok());
            assert_eq!(HANDLED.load(Ordering::Relaxed), 2, "the layer's own call: caught in the code");
            assert!(swapchain.Present(0, present).is_ok());
            assert_eq!(HANDLED.load(Ordering::Relaxed), 3, "and through the vtable still once");
            crate::hooks::remove_all();
            if now != ours {
                assert_eq!(crate::hooks::first_bytes(kept as *const () as usize), now, "the other's jump put back");
            }
            assert!(swapchain.Present(0, present).is_ok());
            assert!(kept(swapchain.as_raw(), 0, 0).is_ok());
            assert_eq!(HANDLED.load(Ordering::Relaxed), 3, "taken out, neither way through the hooks");
            drop(swapchain);
            let _ = DestroyWindow(hwnd);
        }
    }

    /// 同執行緒嵌套計數正確、每種新深度只記一次，其他執行緒各自計數。
    #[test]
    fn counts_present_inside_present_on_its_thread() {
        let depth = || PRESENT_NESTING.with(|depth| depth.get());
        {
            let outer = PresentNesting::begin("Present");
            assert_eq!(depth(), 1);
            assert!(outer.is_outermost, "the game's own Present handles the frame");
            assert_eq!(DEEPEST_NESTING_REPORTED.load(Ordering::Acquire), 1, "the game's own Present isn't said");
            {
                let code = PresentNesting::begin("Present");
                assert!(!code.is_outermost);
                assert_eq!(DEEPEST_NESTING_REPORTED.load(Ordering::Acquire), 1);
                let innermost = PresentNesting::begin("Present1");
                assert!(!innermost.is_outermost);
                assert_eq!(depth(), 3);
                assert_eq!(DEEPEST_NESTING_REPORTED.load(Ordering::Acquire), 3);
                std::thread::spawn(|| {
                    let other = PresentNesting::begin("Present");
                    assert!(other.is_outermost);
                    assert_eq!(PRESENT_NESTING.with(|depth| depth.get()), 1);
                })
                .join()
                .unwrap();
            }
            assert_eq!(depth(), 1);
        }
        assert_eq!(depth(), 0);
    }

    /// 視窗模式編碼與文字對應正確，且永不為 0。
    #[test]
    fn says_the_games_window_as_it_is() {
        assert_eq!(describe_window_mode(encode_window_mode(true, false, false)), "exclusive fullscreen");
        assert_eq!(describe_window_mode(encode_window_mode(false, true, false)), "borderless fullscreen");
        assert_eq!(describe_window_mode(encode_window_mode(false, false, true)), "a window, in the background");
        assert!((0..8).all(|n| encode_window_mode(n & 1 != 0, n & 2 != 0, n & 4 != 0) != 0));
    }

    /// 邊界：獨佔優先於覆蓋、背景位元獨立疊加、未知編碼落入一般視窗。
    #[test]
    fn window_mode_encoding_boundaries() {
        assert_eq!(encode_window_mode(true, true, true), 1 | 4);
        assert_eq!(encode_window_mode(false, true, true), 2 | 4);
        assert_eq!(encode_window_mode(false, false, false), 3);
        assert_eq!(describe_window_mode(0), "a window");
        assert_eq!(describe_window_mode(7), "exclusive fullscreen, in the background");
        assert_eq!(describe_window_mode(6), "borderless fullscreen, in the background");
    }

    /// 邊界：紋理種類文字格式逐欄對齊（含十六進位旗標與布林值）。
    #[test]
    fn texture_kind_description_format() {
        let kind = TextureKind {
            width_px: 1920,
            height_px: 1080,
            mip_levels: 1,
            array_size: 1,
            format_code: 28,
            sample_count: 1,
            usage_code: 0,
            bind_flags: 8,
            cpu_flags: 0,
            misc_flags: 0,
            with_initial_data: true,
        };
        assert_eq!(
            format_texture_kind(&kind),
            "1920x1080 mips=1 array=1 fmt=28 samples=1 usage=0 bind=0x8 cpu=0x0 misc=0x0 init=true"
        );
    }
}
