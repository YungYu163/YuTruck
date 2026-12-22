//! TruckersMP 聯機環境的周邊玩家橋接。
//!
//! 在 TruckersMP 之下，本插件會被其客戶端以 SDK 插件身分再載入一次
//! （入口為 `truckersmp_init`）。這條通道只做一件事：把玩家身邊其他
//! 玩家的伺服器編號、車輛位置與朝向，逐幀送到應用程式的地圖上；
//! 較遠的玩家則由應用程式那邊的地圖資料補上。只使用 SDK 公開的
//! players／vehicles／network 模組，不讀取任何帳戶資料，玩家只以
//! 其在伺服器上的編號出現。
//!
//! 依 SDK 的建議做法：啟動時以 `GetAllPlayers` 一次取齊已串流進來
//! 的玩家，之後靠 stream-in／stream-out 事件追蹤增減；車輛位置在
//! pre-render 事件中讀取。所有呼叫都在遊戲執行緒、於 SDK 回呼之內
//! 完成，而且立即返回，不阻塞遊戲。

use std::collections::HashSet;
use std::ffi::{c_char, c_void};
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use westplay_shared::{NEARBY_MAX, Nearby, NearbyPlayer};

use crate::{bridge, hooks, log};

// 本插件向客戶端申報的 SDK 版本（1.1.0），以及各函數表與事件的識別碼。
const DECLARED_SDK_VERSION: u32 = 0x0100_0100;
const TABLE_CORE: u64 = 0x611c_12f8_a745_65ec;
const TABLE_PLAYERS: u64 = 0x91bf_40df_ad9c_41eb;
const TABLE_PLAYER_HANDLE: u64 = 0x8ee2_7b0c_cfae_e795;
const TABLE_VEHICLE: u64 = 0x246b_095f_1033_3d2f;
const TABLE_NETWORK: u64 = 0x9c2c_7fb5_0b69_537d;
const EVENT_STREAM_IN: u64 = 0x095c_1192_f5da_21cd;
const EVENT_STREAM_OUT: u64 = 0x702c_3c15_a6df_f3ee;
const EVENT_PRE_RENDER: u64 = 0x62b8_aff3_0797_6b31;
// SDK 的成功碼與資訊級日誌等級。
const SDK_OK: i32 = 0;
const SDK_LOG_INFO: i32 = 0;

/// 客戶端交給插件的不透明上下文指標。
type SdkContext = *mut c_void;
/// SDK 事件回呼的簽名。
type SdkEventCallback =
    unsafe extern "C" fn(user: *mut c_void, event: u64, payload: *mut c_void, size: u32);

/// 客戶端啟動插件時交出的主機結構（`TruckersMP_Host`）。
#[repr(C)]
pub struct Host {
    struct_size: u32,
    context: SdkContext,
    declare_fn: Option<unsafe extern "C" fn(SdkContext, u32) -> i32>,
    lookup_fn: Option<unsafe extern "C" fn(SdkContext, u64) -> *const c_void>,
    release_fn: Option<unsafe extern "C" fn(SdkContext, *mut c_void)>,
}

/// 插件在客戶端清單中的自我介紹（`TruckersMP_PluginDesc`）。
#[repr(C)]
pub struct PluginDesc {
    struct_size: u32,
    title: [u8; 64],
    maker: [u8; 64],
    release: [u8; 32],
    summary: [u8; 512],
}

/// SDK 的清單回傳形狀：`count` 個元素，每個佔 `stride` 位元組。
#[repr(C)]
struct SdkList {
    elements: *const c_void,
    count: u32,
    stride: u32,
}

/// SDK 的借用字串：位元組加長度，不以 NUL 結尾。
#[repr(C)]
struct BorrowedText {
    bytes: *const c_char,
    len: u32,
}

/// 核心函數表（`TruckersMP_Core`）；用不到的槽位以佔位欄位保留版面。
#[repr(C)]
struct CoreTable {
    subscribe: unsafe extern "C" fn(SdkContext, u64, SdkEventCallback, *mut c_void) -> i32,
    unsubscribe: unsafe extern "C" fn(SdkContext, u64, SdkEventCallback, *mut c_void) -> i32,
    _intent_slot: usize,
    write_log: unsafe extern "C" fn(SdkContext, i32, BorrowedText) -> i32,
    _game_id_slot: usize,
    _client_version_slot: usize,
}

/// 玩家函數表（`TruckersMP_Players`）。玩家句柄是 `uint64_t`（0 代表無），按值傳遞。
#[repr(C)]
struct PlayersTable {
    local_player: unsafe extern "C" fn(SdkContext, *mut u64) -> bool,
    _by_id_slot: usize,
    all_players: unsafe extern "C" fn(SdkContext, *mut SdkList) -> bool,
}

/// 玩家句柄函數表（`TruckersMP_PlayerHandle`）：只型別化本插件用到的兩個 getter，
/// 其餘十二個（帳戶、名稱、標籤、等級、串流狀態、延遲等）一概不讀。
#[repr(C)]
struct HandleTable {
    player_id: unsafe extern "C" fn(SdkContext, u64, *mut i32) -> bool,
    _unread_getters: [usize; 12],
    player_vehicle: unsafe extern "C" fn(SdkContext, u64, *mut u64) -> bool,
}

/// 車輛函數表（`TruckersMP_Vehicle`）。
#[repr(C)]
struct VehicleTable {
    _trailer_slot: usize,
    vehicle_pose: unsafe extern "C" fn(SdkContext, u64, *mut WorldPose) -> bool,
}

/// 網絡函數表（`TruckersMP_Network`）。
#[repr(C)]
struct NetworkTable {
    _connected_slot: usize,
    _ping_slot: usize,
    server_id: unsafe extern "C" fn(SdkContext, *mut u64) -> bool,
}

/// 車輛在世界中的姿態（`TruckersMP_Placement`）：位置（米）加四元數旋轉。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct WorldPose {
    pos_x: f64,
    pos_y: f64,
    pos_z: f64,
    quat_w: f32,
    quat_x: f32,
    quat_y: f32,
    quat_z: f32,
}

/// 把姿態的旋轉換成遊戲的朝向（圈數，0..1：0 為北，即 −z，向西轉）。
/// 做法是取繞垂直軸的偏航角，看它把遊戲的前方（−z）轉到哪裡。
fn heading_turns(pose: &WorldPose) -> f32 {
    let yaw_numerator: f32 = 2.0 * (pose.quat_w * pose.quat_y + pose.quat_x * pose.quat_z);
    let yaw_denominator: f32 = 1.0 - 2.0 * (pose.quat_x * pose.quat_x + pose.quat_y * pose.quat_y);
    let yaw: f32 = yaw_numerator.atan2(yaw_denominator);
    (yaw / std::f32::consts::TAU).rem_euclid(1.0)
}

/// 一次已開啟的 SDK 工作階段：客戶端的上下文與各函數表（在插件以
/// TruckersMP 插件身分載入期間有效），加上目前串流進來的玩家集合。
struct OpenSession {
    context: SdkContext,
    core: &'static CoreTable,
    players: &'static PlayersTable,
    handle: &'static HandleTable,
    vehicle: &'static VehicleTable,
    network: Option<&'static NetworkTable>,
    streamed_in: HashSet<u64>,
}

// SAFETY: 上下文與函數表屬於客戶端，只在遊戲執行緒上使用（每個 SDK
// 回呼都在該執行緒運行）；互斥鎖只負責把工作階段由啟動交到回呼手上。
unsafe impl Send for OpenSession {}

static CURRENT_SESSION: Mutex<Option<OpenSession>> = Mutex::new(None);

fn lock_session() -> std::sync::MutexGuard<'static, Option<OpenSession>> {
    CURRENT_SESSION.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 把文字寫入固定長度欄位，過長截斷，並以 NUL 結尾。
fn write_fixed_field(field: &mut [u8], text: &str) {
    let usable: usize = text.len().min(field.len() - 1);
    field[..usable].copy_from_slice(&text.as_bytes()[..usable]);
    field[usable] = 0;
}

/// 把客戶端交回的裸指標看成某張函數表的參照；空指標即缺表。
///
/// # Safety
/// 指標須由客戶端按 SDK 標頭的版面交回，且在插件載入期間保持有效。
unsafe fn table_ref<'a, T>(raw: *const c_void) -> Option<&'a T> {
    // SAFETY: 由呼叫者保證版面與生命期（見上）。
    unsafe { (raw as *const T).as_ref() }
}

/// 在描述結構夠大時填入插件的自我介紹。
fn describe_plugin(desc: *mut PluginDesc) {
    // SAFETY: `desc` 由客戶端交出，在呼叫期間有效；大小檢查確保欄位都在其範圍內。
    let Some(desc) = (unsafe { desc.as_mut() }) else { return };
    if (desc.struct_size as usize) < size_of::<PluginDesc>() {
        return;
    }
    write_fixed_field(&mut desc.title, "WestPlay");
    write_fixed_field(&mut desc.maker, "WestPlay");
    write_fixed_field(&mut desc.release, env!("CARGO_PKG_VERSION"));
    write_fixed_field(
        &mut desc.summary,
        "The truck's screen as CarPlay: shows the players around you on its map.",
    );
}

/// 訂閱三個事件；中途被拒時把已訂閱的逐一退掉，返回被拒的事件與錯誤碼。
///
/// # Safety
/// 在遊戲執行緒上，以客戶端自己的函數表與上下文呼叫。
unsafe fn subscribe_events(
    core: &CoreTable,
    context: SdkContext,
) -> Result<(), (u64, i32)> {
    let wanted: [u64; 3] = [EVENT_STREAM_IN, EVENT_STREAM_OUT, EVENT_PRE_RENDER];
    for (position, &event) in wanted.iter().enumerate() {
        // SAFETY: 客戶端自己的函數表與上下文（見上）。
        let outcome: i32 = unsafe {
            (core.subscribe)(context, event, dispatch_event, std::ptr::null_mut())
        };
        if outcome == SDK_OK {
            continue;
        }
        for &already in &wanted[..position] {
            // SAFETY: 同上，退掉先前已成功訂閱的事件。
            unsafe {
                (core.unsubscribe)(context, already, dispatch_event, std::ptr::null_mut());
            }
        }
        return Err((event, outcome));
    }
    Ok(())
}

/// 啟動時一次取齊已串流進來的玩家句柄；清單用完交回客戶端釋放。
///
/// # Safety
/// 在遊戲執行緒上，以客戶端自己的函數表、上下文與釋放函數呼叫。
unsafe fn seed_streamed_players(
    host: &Host,
    players: &PlayersTable,
) -> HashSet<u64> {
    let mut collected: HashSet<u64> = HashSet::new();
    let mut listing = SdkList { elements: std::ptr::null(), count: 0, stride: 0 };
    // SAFETY: 客戶端自己的函數表與上下文；清單元素按其 stride 逐個讀取。
    unsafe {
        if (players.all_players)(host.context, &mut listing) && !listing.elements.is_null() {
            for position in 0..listing.count as usize {
                let element = (listing.elements as *const u8)
                    .add(position * listing.stride as usize) as *const u64;
                collected.insert(std::ptr::read_unaligned(element));
            }
            if let Some(release) = host.release_fn {
                release(host.context, listing.elements as *mut c_void);
            }
        }
    }
    collected.remove(&0);
    collected
}

/// 客戶端以 TruckersMP 插件身分啟動本插件。返回是否保持載入；恐慌即拒絕。
///
/// # Safety
/// 由 TruckersMP 客戶端在遊戲執行緒上呼叫，`host` 與 `desc` 在呼叫期間有效。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn truckersmp_init(host: *const Host, desc: *mut PluginDesc) -> bool {
    // SAFETY: 按客戶端的呼叫約定（見上）。
    hooks::contained("truckersmp_init", false, || unsafe { open_session(host, desc) })
}

/// # Safety
/// 與 [`truckersmp_init`] 相同。
unsafe fn open_session(host: *const Host, desc: *mut PluginDesc) -> bool {
    log::init();
    // SAFETY: `host` 與 `desc` 屬於客戶端，在呼叫期間有效；它交回的每張
    // 函數表都按 SDK 標頭的版面排列，在插件載入期間保持有效；只以它
    // 自己的上下文呼叫它自己的函數。
    unsafe {
        let Some(host) = host.as_ref() else { return false };
        let (Some(declare), Some(lookup)) = (host.declare_fn, host.lookup_fn) else {
            return false;
        };
        if (host.struct_size as usize) < size_of::<Host>() {
            log!("TruckersMP: its client hands a host older than SDK 1.1: not used");
            return false;
        }
        describe_plugin(desc);
        let declared: i32 = declare(host.context, DECLARED_SDK_VERSION);
        if declared != SDK_OK {
            log!("TruckersMP: its client refused SDK 1.1.0 ({declared}): not used");
            return false;
        }
        let core: Option<&CoreTable> = table_ref(lookup(host.context, TABLE_CORE));
        let players: Option<&PlayersTable> = table_ref(lookup(host.context, TABLE_PLAYERS));
        let handle: Option<&HandleTable> =
            table_ref(lookup(host.context, TABLE_PLAYER_HANDLE));
        let vehicle: Option<&VehicleTable> = table_ref(lookup(host.context, TABLE_VEHICLE));
        let network: Option<&NetworkTable> = table_ref(lookup(host.context, TABLE_NETWORK));
        let (Some(core), Some(players), Some(handle), Some(vehicle)) =
            (core, players, handle, vehicle)
        else {
            log!("TruckersMP: its client has no players or vehicles module: not used");
            return false;
        };
        if let Err((event, added)) = subscribe_events(core, host.context) {
            log!("TruckersMP: its client refused an event ({event:#x}: {added}): not used");
            return false;
        }
        // 已串流進來的玩家先取齊一次，之後由事件追蹤增減。
        let streamed_in: HashSet<u64> = seed_streamed_players(host, players);
        let greeting: String = format!(
            "WestPlay {}: the players around you go to its map",
            env!("CARGO_PKG_VERSION")
        );
        (core.write_log)(
            host.context,
            SDK_LOG_INFO,
            BorrowedText { bytes: greeting.as_ptr().cast(), len: greeting.len() as u32 },
        );
        log!("TruckersMP: SDK session open, {} players streamed in", streamed_in.len());
        *lock_session() = Some(OpenSession {
            context: host.context,
            core,
            players,
            handle,
            vehicle,
            network,
            streamed_in,
        });
        true
    }
}

/// 客戶端卸載以 TruckersMP 插件身分載入的本插件。
///
/// # Safety
/// 由 TruckersMP 客戶端在遊戲執行緒上呼叫，之前有一次返回 true 的
/// `truckersmp_init`。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn truckersmp_shutdown() {
    hooks::contained("truckersmp_shutdown", (), || {
        if let Some(open) = lock_session().take() {
            for event in [EVENT_STREAM_IN, EVENT_STREAM_OUT, EVENT_PRE_RENDER] {
                // SAFETY: 客戶端自己的函數表與上下文，在其關閉呼叫期間仍然有效。
                unsafe {
                    (open.core.unsubscribe)(
                        open.context,
                        event,
                        dispatch_event,
                        std::ptr::null_mut(),
                    )
                };
            }
        }
        // 就應用程式所知，周邊再無其他玩家。
        if let Some(bridge) = bridge::get() {
            bridge.plugin.nearby.write(&Nearby::default());
        }
        log!("TruckersMP: SDK session closed");
    });
}

/// 從串流事件的載荷中取出玩家句柄；載荷不足或句柄為 0 時視為無。
fn payload_player(payload: *mut c_void, size: u32) -> Option<u64> {
    if payload.is_null() || (size as usize) < size_of::<u64>() {
        return None;
    }
    // SAFETY: 載荷屬於該事件，在呼叫期間有效，大小已確認至少容納一個句柄。
    let handle: u64 = unsafe { std::ptr::read_unaligned(payload as *const u64) };
    (handle != 0).then_some(handle)
}

/// 本插件訂閱的每個 SDK 事件，都在遊戲執行緒上處理。
///
/// # Safety
/// 由 TruckersMP 客戶端呼叫，事件載荷（`size` 位元組）在呼叫期間有效。
unsafe extern "C" fn dispatch_event(
    _user: *mut c_void,
    event: u64,
    payload: *mut c_void,
    size: u32,
) {
    hooks::contained("a TruckersMP event", (), || {
        let mut guard = lock_session();
        let Some(open) = guard.as_mut() else { return };
        match event {
            EVENT_STREAM_IN => {
                if let Some(handle) = payload_player(payload, size) {
                    open.streamed_in.insert(handle);
                }
            }
            EVENT_STREAM_OUT => {
                if let Some(handle) = payload_player(payload, size) {
                    open.streamed_in.remove(&handle);
                }
            }
            // SAFETY: 在遊戲執行緒、客戶端回呼之內，正是 SDK 容許呼叫之處。
            EVENT_PRE_RENDER => unsafe { push_nearby(open) },
            _ => {}
        }
    });
}

/// 目前所連伺服器的編號；沒有網絡表或查詢失敗時為 0。
///
/// # Safety
/// 在遊戲執行緒、客戶端回呼之內，以其自己的函數表與上下文呼叫。
unsafe fn current_server(open: &OpenSession) -> u64 {
    let Some(network) = open.network else { return 0 };
    let mut server: u64 = 0;
    // SAFETY: 客戶端自己的函數表與上下文（見上）。
    if !unsafe { (network.server_id)(open.context, &mut server) } {
        server = 0;
    }
    server
}

/// 本地玩家自己的伺服器編號；查不到時為 −1（地圖上不畫自己）。
///
/// # Safety
/// 與 [`current_server`] 相同。
unsafe fn local_player_id(open: &OpenSession) -> i32 {
    let mut local: i32 = -1;
    let mut me: u64 = 0;
    // SAFETY: 客戶端自己的函數表與上下文（見上）。
    unsafe {
        if (open.players.local_player)(open.context, &mut me)
            && me != 0
            && !(open.handle.player_id)(open.context, me, &mut local)
        {
            local = -1;
        }
    }
    local
}

/// 一位周邊玩家此刻的地圖條目；編號查不到、是本地玩家本人、沒有車輛
/// 或姿態查不到時返回 `None`，該玩家這一幀不畫。
///
/// # Safety
/// 與 [`current_server`] 相同，句柄來自串流集合。
unsafe fn nearby_entry(open: &OpenSession, player: u64, local: i32) -> Option<NearbyPlayer> {
    let context: SdkContext = open.context;
    let mut id: i32 = -1;
    let mut vehicle: u64 = 0;
    let mut pose = WorldPose::default();
    // SAFETY: 客戶端自己的函數表與上下文，每個句柄都按其原意使用（見上）。
    unsafe {
        if !(open.handle.player_id)(context, player, &mut id)
            || id == local
            || !(open.handle.player_vehicle)(context, player, &mut vehicle)
            || vehicle == 0
            || !(open.vehicle.vehicle_pose)(context, vehicle, &mut pose)
        {
            return None;
        }
    }
    Some(NearbyPlayer { id, heading: heading_turns(&pose), x: pose.pos_x, z: pose.pos_z })
}

/// 把玩家周邊其他玩家此刻的車輛位置送到應用程式。
///
/// # Safety
/// 在遊戲執行緒、客戶端回呼之內。
unsafe fn push_nearby(open: &OpenSession) {
    let Some(bridge) = bridge::get() else { return };
    // SAFETY: 在客戶端回呼之內呼叫其函數表（各輔助函數的約定）。
    let (server, local): (u64, i32) =
        unsafe { (current_server(open), local_player_id(open)) };
    let mut nearby = Nearby {
        frame: bridge.plugin.heartbeat.load(Ordering::Relaxed),
        server,
        local,
        ..Nearby::default()
    };
    for &player in &open.streamed_in {
        if nearby.count as usize == NEARBY_MAX {
            break;
        }
        // SAFETY: 同上。
        if let Some(entry) = unsafe { nearby_entry(open, player, local) } {
            nearby.players[nearby.count as usize] = entry;
            nearby.count += 1;
        }
    }
    bridge.plugin.nearby.write(&nearby);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_out_the_sdks_structures_as_its_header_asserts() {
        assert_eq!(size_of::<Host>(), 40);
        assert_eq!(size_of::<PluginDesc>(), 676);
        assert_eq!(size_of::<SdkList>(), 16);
        assert_eq!(size_of::<BorrowedText>(), 16);
        assert_eq!(size_of::<WorldPose>(), 40);
        assert_eq!(std::mem::offset_of!(WorldPose, quat_w), 24);
        // 玩家句柄表：取車輛是第十四個函數。
        assert_eq!(std::mem::offset_of!(HandleTable, player_vehicle), 13 * 8);
        assert_eq!(std::mem::offset_of!(CoreTable, write_log), 3 * 8);
        assert_eq!(std::mem::offset_of!(PlayersTable, all_players), 2 * 8);
        assert_eq!(std::mem::offset_of!(VehicleTable, vehicle_pose), 8);
        assert_eq!(std::mem::offset_of!(NetworkTable, server_id), 2 * 8);
    }

    #[test]
    fn turns_a_rotation_into_the_games_heading() {
        // 繞垂直軸（y）轉 `turns` 圈：w = cos(θ/2)，y = sin(θ/2)。
        let turned = |turns: f32| {
            let half: f32 = turns * std::f32::consts::PI;
            WorldPose { quat_w: half.cos(), quat_y: half.sin(), ..WorldPose::default() }
        };
        for turns in [0.0, 0.25, 0.5, 0.75, 0.1] {
            assert!((heading_turns(&turned(turns)) - turns).abs() < 1e-5, "{turns}");
        }
        // 接近整圈的朝向仍落在 0..1 之內，不溢出成 1。
        let almost_full: f32 = heading_turns(&turned(0.999));
        assert!((0.0..1.0).contains(&almost_full), "{almost_full}");
    }

    #[test]
    fn fills_a_descriptors_field_cut_and_terminated() {
        let mut field = [0xffu8; 8];
        write_fixed_field(&mut field, "WestPlay plugin");
        assert_eq!(&field, b"WestPla\0");
        // 空文字只寫終止符，其餘原樣保留。
        let mut blank = [0xffu8; 4];
        write_fixed_field(&mut blank, "");
        assert_eq!(&blank, b"\0\xff\xff\xff");
    }
}
