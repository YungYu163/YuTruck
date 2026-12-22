//! 把 SCS 遙測整理成橋接層的 [`yestplay_shared::Telemetry`]。
//!
//! 通道回呼逐項更新一份本機快照；每幀結束時把快照發佈到共享記憶體。
//! 車輛身分來自 "truck" 配置事件，變化時即時發佈。所有 SDK 回呼都在
//! 遊戲的主執行緒上到達。

use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use yestplay_shared::{FixedStr, JobInfo, Telemetry, TruckInfo};

use crate::scs::{
    ChannelCallback, ConfigurationEvent, EventCallback, SCS_RESULT_OK, SCS_TELEMETRY_EVENT_CONFIGURATION,
    SCS_TELEMETRY_EVENT_FRAME_END, SCS_TELEMETRY_EVENT_PAUSED, SCS_TELEMETRY_EVENT_STARTED, SCS_U32_NIL,
    SCS_VALUE_TYPE_BOOL, SCS_VALUE_TYPE_DPLACEMENT, SCS_VALUE_TYPE_FLOAT, SCS_VALUE_TYPE_FPLACEMENT,
    SCS_VALUE_TYPE_S32, SCS_VALUE_TYPE_U32, ScsValue, TelemetryInitParamsV100,
};
use crate::{bridge, log};

// ---------------------------------------------------------------------------
// 跨執行緒可見的暫停狀態，與只在遊戲主執行緒更新的快照。
// ---------------------------------------------------------------------------

/// 遊戲是否暫停（其選單、地圖會佔用滑鼠），以事件最後所述為準；
/// 在遊戲表明運行之前，先當作暫停。
static GAME_PAUSED: AtomicBool = AtomicBool::new(true);

/// 遊戲是否暫停（任何執行緒皆可查詢）。
pub fn paused() -> bool {
    GAME_PAUSED.load(Ordering::Acquire)
}

/// 通道回呼累積中的快照，幀末整份發佈。
static LIVE_SNAPSHOT: Mutex<Telemetry> = Mutex::new(Telemetry {
    x: 0.0,
    y: 0.0,
    z: 0.0,
    heading: 0.0,
    pitch: 0.0,
    roll: 0.0,
    speed: 0.0,
    engine_rpm: 0.0,
    gear: 0,
    displayed_gear: 0,
    cruise_control_speed: 0.0,
    fuel: 0.0,
    fuel_range: 0.0,
    navigation_distance: 0.0,
    navigation_time: 0.0,
    navigation_speed_limit: 0.0,
    game_time: 0,
    local_scale: 0.0,
    dashboard_backlight: 0.0,
    electric_enabled: false,
    engine_enabled: false,
    parking_brake: false,
    low_beam: false,
    high_beam: false,
    left_blinker: false,
    right_blinker: false,
    paused: true,
    head_x: 0.0,
    head_y: 0.0,
    head_z: 0.0,
    head_heading: 0.0,
    head_pitch: 0.0,
    camera_known: false,
    camera_x: 0.0,
    camera_y: 0.0,
    camera_z: 0.0,
    cabin_x: 0.0,
    cabin_y: 0.0,
    cabin_z: 0.0,
    steering: 0.0,
    multiplayer_time_offset: 0,
});

/// 駕駛頭部在駕駛室中的預設位置（"truck" 配置的 `head.position`）。
/// 快照存的是頭部相對此處的偏移（`truck.head.offset` 通道），
/// 發佈時兩者相加。
static HEAD_HOME: Mutex<[f32; 3]> = Mutex::new([0.0; 3]);

/// 駕駛室在車輛中的轉動中心（"truck" 配置的 `cabin.position`），
/// 隨每份快照一併發佈。
static CABIN_PIVOT: Mutex<[f32; 3]> = Mutex::new([0.0; 3]);

/// 鎖住快照；鎖中毒時取回其中的資料繼續用，不讓一次 panic 癱瘓遙測。
fn lock_snapshot() -> std::sync::MutexGuard<'static, Telemetry> {
    LIVE_SNAPSHOT.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 讀出目前記錄的頭部預設位置。
fn head_home() -> [f32; 3] {
    *HEAD_HOME.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 讀出目前記錄的駕駛室轉動中心。
fn cabin_pivot() -> [f32; 3] {
    *CABIN_PIVOT.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ---------------------------------------------------------------------------
// 通道表：SDK 通道名稱、值型別，與它在快照中對應的欄位。
// 註冊時以表中的序號作回呼的內容指標，回呼再以序號查回欄位。
// ---------------------------------------------------------------------------

/// 快照中可由單一通道更新的欄位。
#[derive(Clone, Copy)]
enum ChannelSlot {
    WorldPlacement,
    Speed,
    EngineRpm,
    Gear,
    DisplayedGear,
    CruiseControl,
    Fuel,
    FuelRange,
    NavigationDistance,
    NavigationTime,
    NavigationSpeedLimit,
    GameTime,
    LocalScale,
    DashboardBacklight,
    ElectricEnabled,
    EngineEnabled,
    ParkingBrake,
    LowBeam,
    HighBeam,
    LeftBlinker,
    RightBlinker,
    HeadOffset,
    Steering,
    MultiplayerTimeOffset,
}

const CHANNEL_TABLE: &[(&str, u32, ChannelSlot)] = &[
    ("truck.world.placement", SCS_VALUE_TYPE_DPLACEMENT, ChannelSlot::WorldPlacement),
    ("truck.speed", SCS_VALUE_TYPE_FLOAT, ChannelSlot::Speed),
    ("truck.engine.rpm", SCS_VALUE_TYPE_FLOAT, ChannelSlot::EngineRpm),
    ("truck.engine.gear", SCS_VALUE_TYPE_S32, ChannelSlot::Gear),
    ("truck.displayed.gear", SCS_VALUE_TYPE_S32, ChannelSlot::DisplayedGear),
    ("truck.cruise_control", SCS_VALUE_TYPE_FLOAT, ChannelSlot::CruiseControl),
    ("truck.fuel.amount", SCS_VALUE_TYPE_FLOAT, ChannelSlot::Fuel),
    ("truck.fuel.range", SCS_VALUE_TYPE_FLOAT, ChannelSlot::FuelRange),
    ("truck.navigation.distance", SCS_VALUE_TYPE_FLOAT, ChannelSlot::NavigationDistance),
    ("truck.navigation.time", SCS_VALUE_TYPE_FLOAT, ChannelSlot::NavigationTime),
    ("truck.navigation.speed.limit", SCS_VALUE_TYPE_FLOAT, ChannelSlot::NavigationSpeedLimit),
    ("game.time", SCS_VALUE_TYPE_U32, ChannelSlot::GameTime),
    ("local.scale", SCS_VALUE_TYPE_FLOAT, ChannelSlot::LocalScale),
    ("truck.dashboard.backlight", SCS_VALUE_TYPE_FLOAT, ChannelSlot::DashboardBacklight),
    ("truck.electric.enabled", SCS_VALUE_TYPE_BOOL, ChannelSlot::ElectricEnabled),
    ("truck.engine.enabled", SCS_VALUE_TYPE_BOOL, ChannelSlot::EngineEnabled),
    ("truck.brake.parking", SCS_VALUE_TYPE_BOOL, ChannelSlot::ParkingBrake),
    ("truck.light.beam.low", SCS_VALUE_TYPE_BOOL, ChannelSlot::LowBeam),
    ("truck.light.beam.high", SCS_VALUE_TYPE_BOOL, ChannelSlot::HighBeam),
    ("truck.light.lblinker", SCS_VALUE_TYPE_BOOL, ChannelSlot::LeftBlinker),
    ("truck.light.rblinker", SCS_VALUE_TYPE_BOOL, ChannelSlot::RightBlinker),
    ("truck.head.offset", SCS_VALUE_TYPE_FPLACEMENT, ChannelSlot::HeadOffset),
    ("truck.effective.steering", SCS_VALUE_TYPE_FLOAT, ChannelSlot::Steering),
    ("multiplayer.time.offset", SCS_VALUE_TYPE_S32, ChannelSlot::MultiplayerTimeOffset),
];

// ---------------------------------------------------------------------------
// 註冊：先事件，後通道，與 SDK 交回的兩個註冊函數逐一對接。
// ---------------------------------------------------------------------------

type RegisterEventFn = unsafe extern "system" fn(u32, EventCallback, *mut c_void) -> i32;
type RegisterChannelFn =
    unsafe extern "system" fn(*const c_char, u32, u32, u32, ChannelCallback, *mut c_void) -> i32;

/// 註冊遙測事件與通道。由 `scs_telemetry_init` 呼叫。
///
/// # Safety
/// 須在 `scs_telemetry_init` 期間呼叫，`params` 為遊戲交給它的參數。
pub unsafe fn register(params: &TelemetryInitParamsV100) {
    // SAFETY: 遊戲的兩個註冊函數，簽名與 SDK 所定一致（`RegisterEventFn`、
    // `RegisterChannelFn`）；回呼是我們自己的、符合 SDK 呼叫的簽名，
    // 通道名稱在註冊時由 SDK 複製。
    unsafe {
        let register_event: RegisterEventFn = std::mem::transmute(params.register_for_event);
        subscribe_events(register_event);

        let register_channel: RegisterChannelFn = std::mem::transmute(params.register_for_channel);
        let registered = subscribe_channels(register_channel);
        log!("telemetry: {registered}/{} channels registered", CHANNEL_TABLE.len());
    }
}

/// 訂閱四種事件；個別失敗只記日誌，不阻礙其餘註冊。
///
/// # Safety
/// `register_event` 須是遊戲交出的事件註冊函數。
unsafe fn subscribe_events(register_event: RegisterEventFn) {
    // SAFETY: 呼叫端的約定保證此為 SDK 的註冊函數；回呼簽名相符，
    // 內容指標傳空，我們的回呼不讀它。
    unsafe {
        for event in [
            SCS_TELEMETRY_EVENT_FRAME_END,
            SCS_TELEMETRY_EVENT_PAUSED,
            SCS_TELEMETRY_EVENT_STARTED,
            SCS_TELEMETRY_EVENT_CONFIGURATION,
        ] {
            let result = register_event(event, event_entry, std::ptr::null_mut());
            if result != SCS_RESULT_OK {
                log!("telemetry: event {event} registration failed ({result})");
            }
        }
    }
}

/// 按通道表逐一註冊，回傳成功數目。序號隨註冊交回，作回呼查表之用。
///
/// # Safety
/// `register_channel` 須是遊戲交出的通道註冊函數。
unsafe fn subscribe_channels(register_channel: RegisterChannelFn) -> usize {
    // SAFETY: 呼叫端的約定保證此為 SDK 的註冊函數；名稱在註冊期間由 SDK
    // 複製，回呼簽名相符，內容指標是通道表序號。
    unsafe {
        let mut registered = 0;
        for (index, &(name, value_type, _)) in CHANNEL_TABLE.iter().enumerate() {
            let Ok(c_name) = CString::new(name) else { continue };
            // SDK 在註冊期間複製名稱，之後便可放下這份 C 字串。
            let result =
                register_channel(c_name.as_ptr(), SCS_U32_NIL, value_type, 0, channel_entry, index as *mut c_void);
            if result == SCS_RESULT_OK {
                registered += 1;
            } else {
                log!("telemetry: channel {name} registration failed ({result})");
            }
        }
        registered
    }
}

// ---------------------------------------------------------------------------
// 事件處理：配置變化即時發佈；暫停／運行更新狀態；幀末發佈快照。
// ---------------------------------------------------------------------------

/// # Safety
/// 由遊戲按 SDK 約定呼叫：在其主執行緒上，`info` 為事件資料（或空指標），
/// 在呼叫期間存活。
unsafe extern "system" fn event_entry(event: u32, info: *const c_void, _context: *mut c_void) {
    // SAFETY: 遊戲按 SDK 約定呼叫（見下），故可轉交 `handle_event`；
    // 外層以 `contained` 攔住 panic，不讓它穿過 FFI 邊界。
    unsafe {
        crate::hooks::contained("a telemetry event", (), || handle_event(event, info));
    }
}

/// # Safety
/// 與 [`event_entry`] 相同。
unsafe fn handle_event(event: u32, info: *const c_void) {
    // SAFETY: 配置事件的 `info` 是 SDK 的 `ConfigurationEvent`，在呼叫期間
    // 存活；導航服務在遊戲主執行緒上處理，此處正是該執行緒
    // （`serve` 的約定）。
    unsafe {
        if event == SCS_TELEMETRY_EVENT_CONFIGURATION {
            if let Some(configuration) = (info as *const ConfigurationEvent).as_ref() {
                handle_configuration(configuration);
            }
            return;
        }
        let mut snapshot = lock_snapshot();
        match event {
            // 暫停與運行即時記日誌：畫面的使用與音樂都隨之停、隨之起。
            SCS_TELEMETRY_EVENT_PAUSED => note_pause_state(&mut snapshot, true, "the game paused"),
            SCS_TELEMETRY_EVENT_STARTED => note_pause_state(&mut snapshot, false, "the game runs again"),
            SCS_TELEMETRY_EVENT_FRAME_END => {
                crate::d3d::keep_present_hooked();
                publish_snapshot(&snapshot);
                let (speed, paused) = (snapshot.speed, snapshot.paused);
                drop(snapshot);
                // 玩家的按鍵是否打進車機的輸入欄：車一動便即時停止。
                crate::typing::update(speed, paused);
                // 幀末在遊戲主執行緒上，正可更改其導航。
                crate::navigation::serve();
            }
            _ => {}
        }
    }
}

/// 把暫停狀態的變化寫入快照與跨執行緒旗標；狀態真的改變時才記日誌。
fn note_pause_state(snapshot: &mut Telemetry, paused: bool, message: &str) {
    if snapshot.paused != paused {
        log!("{message}");
    }
    snapshot.paused = paused;
    GAME_PAUSED.store(paused, Ordering::Release);
}

/// 把快照補上頭部絕對位置、相機位置與駕駛室轉動中心後發佈到橋接層。
fn publish_snapshot(snapshot: &Telemetry) {
    let Some(bridge) = bridge::get() else { return };
    let [x, y, z] = head_home();
    let [cabin_x, cabin_y, cabin_z] = cabin_pivot();
    let camera = crate::camera::position();
    let [camera_x, camera_y, camera_z] = camera.unwrap_or_default();
    let published = Telemetry {
        head_x: snapshot.head_x + x,
        head_y: snapshot.head_y + y,
        head_z: snapshot.head_z + z,
        camera_known: camera.is_some(),
        camera_x,
        camera_y,
        camera_z,
        cabin_x,
        cabin_y,
        cabin_z,
        ..*snapshot
    };
    bridge.plugin.telemetry.write(&published);
}

// ---------------------------------------------------------------------------
// 配置事件：車輛身分與玩家任務，屬性集合為空即目前沒有。
// ---------------------------------------------------------------------------

/// 發佈遊戲（重新）配置的內容：車輛身分與玩家的任務。
///
/// # Safety
/// `configuration` 為遊戲所有，在呼叫期間存活（事件的 `info`）。
unsafe fn handle_configuration(configuration: &ConfigurationEvent) {
    // SAFETY: SDK 的字串以 nul 結尾並在呼叫期間存活；先查空指標。
    unsafe {
        if configuration.id.is_null() {
            return;
        }
        match CStr::from_ptr(configuration.id).to_bytes() {
            b"truck" => apply_truck_configuration(configuration),
            b"job" => apply_job_configuration(configuration),
            _ => {}
        }
    }
}

/// # Safety
/// 與 [`handle_configuration`] 相同。
unsafe fn apply_truck_configuration(configuration: &ConfigurationEvent) {
    // SAFETY: 屬性名稱是 SDK 的字串，以 nul 結尾並在呼叫期間存活。
    unsafe {
        let mut truck = TruckInfo::default();
        let mut head = [0.0; 3];
        let mut cabin = [0.0; 3];
        // 每個車輪沿車身的位置（z，公分）：同一車軸的車輪共用一處
        // （雙胎亦然）。
        let mut wheels_along: Vec<i32> = Vec::new();
        for attribute in configuration.attributes() {
            let key = CStr::from_ptr(attribute.name).to_bytes();
            match key {
                b"wheel.position" => {
                    if let Some([_, _, z]) = attribute.value.fvector() {
                        wheels_along.push((z * 100.0).round() as i32);
                    }
                    continue;
                }
                b"head.position" => {
                    head = attribute.value.fvector().unwrap_or_default();
                    continue;
                }
                b"cabin.position" => {
                    cabin = attribute.value.fvector().unwrap_or_default();
                    continue;
                }
                _ => {}
            }
            let Some(text) = attribute.value.string() else { continue };
            store_truck_text(&mut truck, key, &text);
        }
        truck.head = head;
        truck.axles = count_axles(&mut wheels_along);
        log!(
            "truck: {} {} ({}, {}), plate {:?} ({}), {} axles, head at {head:?}, cab turning at {cabin:?}",
            truck.brand.as_str(),
            truck.name.as_str(),
            truck.brand_id.as_str(),
            truck.id.as_str(),
            truck.plate.as_str(),
            truck.plate_country.as_str(),
            truck.axles
        );
        *HEAD_HOME.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = head;
        *CABIN_PIVOT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = cabin;
        if let Some(bridge) = bridge::get() {
            bridge.plugin.truck.write(&truck);
        }
        crate::screens::truck_changed(truck.id.as_str());
    }
}

/// 把一項文字屬性按其鍵名填入車輛資料；不認識的鍵名略過。
fn store_truck_text(truck: &mut TruckInfo, key: &[u8], text: &String) {
    match key {
        b"brand_id" => truck.brand_id = FixedStr::new(text),
        b"brand" => truck.brand = FixedStr::new(text),
        b"id" => truck.id = FixedStr::new(text),
        b"name" => truck.name = FixedStr::new(text),
        b"license.plate" => truck.plate = FixedStr::new(text),
        b"license.plate.country.id" => truck.plate_country = FixedStr::new(text),
        _ => {}
    }
}

/// 由車輪沿車身的位置數出車軸數目：同一車軸的車輪相距在 20 公分之內
/// （共用一處；相鄰車軸則相隔一米或以上），排序後合併相近者。
fn count_axles(wheels_along: &mut Vec<i32>) -> u32 {
    wheels_along.sort_unstable();
    wheels_along.dedup_by(|later, kept| *later - *kept < 20);
    wheels_along.len() as u32
}

/// # Safety
/// 與 [`handle_configuration`] 相同。
unsafe fn apply_job_configuration(configuration: &ConfigurationEvent) {
    // SAFETY: 屬性名稱是 SDK 的字串，以 nul 結尾並在呼叫期間存活。
    unsafe {
        let mut job = JobInfo::default();
        for attribute in configuration.attributes() {
            job.active = true;
            let value = &attribute.value;
            match CStr::from_ptr(attribute.name).to_bytes() {
                b"cargo" => job.cargo = text_of(value),
                b"cargo.mass" => job.cargo_mass = value.float(),
                b"cargo.loaded" => job.cargo_loaded = value.bool(),
                b"is.special.job" => job.special = value.bool(),
                b"source.city" => job.source_city = text_of(value),
                b"source.company" => job.source_company = text_of(value),
                b"destination.city" => job.destination_city = text_of(value),
                b"destination.company" => job.destination_company = text_of(value),
                b"delivery.time" => job.delivery_time = value.u32(),
                b"planned_distance.km" => job.planned_distance_km = value.u32(),
                b"income" => job.income = value.u64(),
                _ => {}
            }
        }
        log!(
            "job: {} ({} kg) from {}, {} to {}, {}",
            job.cargo.as_str(),
            job.cargo_mass,
            job.source_company.as_str(),
            job.source_city.as_str(),
            job.destination_company.as_str(),
            job.destination_city.as_str()
        );
        if let Some(bridge) = bridge::get() {
            bridge.plugin.job.write(&job);
        }
    }
}

/// 取一項屬性值的文字內容；不是字串或為空時以空字串代替。
fn text_of(value: &ScsValue) -> FixedStr<64> {
    FixedStr::new(&value.string().unwrap_or_default())
}

// ---------------------------------------------------------------------------
// 通道回呼：按註冊序號查回欄位，把新值寫入快照；無值時回復預設。
// ---------------------------------------------------------------------------

/// # Safety
/// 由遊戲按 SDK 約定呼叫：`value` 為通道的值（或空指標，表示無值），
/// 在呼叫期間存活；`context` 為註冊時交回的序號。
unsafe extern "system" fn channel_entry(
    _name: *const c_char,
    _index: u32,
    value: *const ScsValue,
    context: *mut c_void,
) {
    // SAFETY: 遊戲按 SDK 約定呼叫（見下），故可轉交 `handle_channel_value`；
    // 外層以 `contained` 攔住 panic，不讓它穿過 FFI 邊界。
    unsafe {
        crate::hooks::contained("a telemetry channel", (), || handle_channel_value(value, context));
    }
}

/// # Safety
/// 與 [`channel_entry`] 相同。
unsafe fn handle_channel_value(value: *const ScsValue, context: *mut c_void) {
    // SAFETY: `value` 為 SDK 所有，型別與註冊通道時所報一致（每個欄位
    // 讀自己的型別），或為空指標。
    unsafe {
        let Some(&(_, _, slot)) = CHANNEL_TABLE.get(context as usize) else { return };
        let mut snapshot = lock_snapshot();
        // 空指標表示通道目前無值（例如沒有車輛）；該欄位回復預設。
        apply_channel(&mut snapshot, slot, value.as_ref());
    }
}

/// 把通道的新值寫入快照對應欄位；`value` 為 `None` 時回復該欄位的預設值。
fn apply_channel(snapshot: &mut Telemetry, slot: ChannelSlot, value: Option<&ScsValue>) {
    let fallback = Telemetry::default();
    match slot {
        ChannelSlot::WorldPlacement => match value {
            Some(value) => {
                let placement = value.dplacement();
                (snapshot.x, snapshot.y, snapshot.z) = (placement.x, placement.y, placement.z);
                (snapshot.heading, snapshot.pitch, snapshot.roll) =
                    (placement.heading, placement.pitch, placement.roll);
            }
            None => {
                (snapshot.x, snapshot.y, snapshot.z) = (fallback.x, fallback.y, fallback.z);
                (snapshot.heading, snapshot.pitch, snapshot.roll) =
                    (fallback.heading, fallback.pitch, fallback.roll);
            }
        },
        ChannelSlot::Speed => snapshot.speed = value.map_or(fallback.speed, |v| v.float()),
        ChannelSlot::EngineRpm => snapshot.engine_rpm = value.map_or(fallback.engine_rpm, |v| v.float()),
        ChannelSlot::Gear => snapshot.gear = value.map_or(fallback.gear, |v| v.s32()),
        ChannelSlot::DisplayedGear => {
            snapshot.displayed_gear = value.map_or(fallback.displayed_gear, |v| v.s32())
        }
        ChannelSlot::CruiseControl => {
            snapshot.cruise_control_speed = value.map_or(fallback.cruise_control_speed, |v| v.float())
        }
        ChannelSlot::Fuel => snapshot.fuel = value.map_or(fallback.fuel, |v| v.float()),
        ChannelSlot::FuelRange => snapshot.fuel_range = value.map_or(fallback.fuel_range, |v| v.float()),
        ChannelSlot::NavigationDistance => {
            snapshot.navigation_distance = value.map_or(fallback.navigation_distance, |v| v.float())
        }
        ChannelSlot::NavigationTime => {
            snapshot.navigation_time = value.map_or(fallback.navigation_time, |v| v.float())
        }
        ChannelSlot::NavigationSpeedLimit => {
            snapshot.navigation_speed_limit = value.map_or(fallback.navigation_speed_limit, |v| v.float())
        }
        ChannelSlot::GameTime => snapshot.game_time = value.map_or(fallback.game_time, |v| v.u32()),
        ChannelSlot::LocalScale => snapshot.local_scale = value.map_or(fallback.local_scale, |v| v.float()),
        ChannelSlot::DashboardBacklight => {
            snapshot.dashboard_backlight = value.map_or(fallback.dashboard_backlight, |v| v.float())
        }
        ChannelSlot::ElectricEnabled => {
            snapshot.electric_enabled = value.map_or(fallback.electric_enabled, |v| v.bool())
        }
        ChannelSlot::EngineEnabled => {
            snapshot.engine_enabled = value.map_or(fallback.engine_enabled, |v| v.bool())
        }
        ChannelSlot::ParkingBrake => {
            snapshot.parking_brake = value.map_or(fallback.parking_brake, |v| v.bool())
        }
        ChannelSlot::LowBeam => snapshot.low_beam = value.map_or(fallback.low_beam, |v| v.bool()),
        ChannelSlot::HighBeam => snapshot.high_beam = value.map_or(fallback.high_beam, |v| v.bool()),
        ChannelSlot::LeftBlinker => {
            snapshot.left_blinker = value.map_or(fallback.left_blinker, |v| v.bool())
        }
        ChannelSlot::RightBlinker => {
            snapshot.right_blinker = value.map_or(fallback.right_blinker, |v| v.bool())
        }
        ChannelSlot::HeadOffset => match value {
            Some(value) => {
                let offset = value.fplacement();
                (snapshot.head_x, snapshot.head_y, snapshot.head_z) = (offset.x, offset.y, offset.z);
                (snapshot.head_heading, snapshot.head_pitch) = (offset.heading, offset.pitch);
            }
            None => {
                (snapshot.head_x, snapshot.head_y, snapshot.head_z) =
                    (fallback.head_x, fallback.head_y, fallback.head_z);
                (snapshot.head_heading, snapshot.head_pitch) =
                    (fallback.head_heading, fallback.head_pitch);
            }
        },
        ChannelSlot::Steering => snapshot.steering = value.map_or(fallback.steering, |v| v.float()),
        ChannelSlot::MultiplayerTimeOffset => {
            snapshot.multiplayer_time_offset = value.map_or(fallback.multiplayer_time_offset, |v| v.s32())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_table_covers_every_slot_once() {
        assert_eq!(CHANNEL_TABLE.len(), 24);
        let mut names: Vec<&str> = CHANNEL_TABLE.iter().map(|&(name, _, _)| name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), CHANNEL_TABLE.len());
        assert_eq!(CHANNEL_TABLE[0].0, "truck.world.placement");
        assert_eq!(CHANNEL_TABLE[0].1, SCS_VALUE_TYPE_DPLACEMENT);
        assert_eq!(CHANNEL_TABLE[23].0, "multiplayer.time.offset");
        assert_eq!(CHANNEL_TABLE[23].1, SCS_VALUE_TYPE_S32);
    }

    #[test]
    fn missing_value_restores_only_its_own_field() {
        let fallback = Telemetry::default();
        let mut snapshot = Telemetry::default();
        snapshot.speed = 88.0;
        snapshot.gear = 7;
        snapshot.parking_brake = true;

        apply_channel(&mut snapshot, ChannelSlot::Speed, None);
        assert_eq!(snapshot.speed, fallback.speed);
        assert_eq!(snapshot.gear, 7);
        assert!(snapshot.parking_brake);

        apply_channel(&mut snapshot, ChannelSlot::ParkingBrake, None);
        assert_eq!(snapshot.parking_brake, fallback.parking_brake);
        assert_eq!(snapshot.gear, 7);
    }

    #[test]
    fn missing_placement_restores_position_and_orientation() {
        let fallback = Telemetry::default();
        let mut snapshot = Telemetry::default();
        snapshot.x = 10.0;
        snapshot.y = 20.0;
        snapshot.z = 30.0;
        snapshot.heading = 0.25;
        snapshot.pitch = 0.5;
        snapshot.roll = 0.75;
        snapshot.speed = 42.0;

        apply_channel(&mut snapshot, ChannelSlot::WorldPlacement, None);
        assert_eq!((snapshot.x, snapshot.y, snapshot.z), (fallback.x, fallback.y, fallback.z));
        assert_eq!(
            (snapshot.heading, snapshot.pitch, snapshot.roll),
            (fallback.heading, fallback.pitch, fallback.roll)
        );
        assert_eq!(snapshot.speed, 42.0);
    }

    #[test]
    fn missing_head_offset_restores_head_fields() {
        let fallback = Telemetry::default();
        let mut snapshot = Telemetry::default();
        snapshot.head_x = 1.0;
        snapshot.head_y = 2.0;
        snapshot.head_z = 3.0;
        snapshot.head_heading = 0.5;
        snapshot.head_pitch = 0.25;

        apply_channel(&mut snapshot, ChannelSlot::HeadOffset, None);
        assert_eq!(
            (snapshot.head_x, snapshot.head_y, snapshot.head_z),
            (fallback.head_x, fallback.head_y, fallback.head_z)
        );
        assert_eq!(
            (snapshot.head_heading, snapshot.head_pitch),
            (fallback.head_heading, fallback.head_pitch)
        );
    }

    #[test]
    fn axles_merge_wheels_within_twenty_centimetres() {
        assert_eq!(count_axles(&mut Vec::new()), 0);
        assert_eq!(count_axles(&mut vec![0]), 1);
        // 相距 19 公分：同一車軸（雙胎）。
        assert_eq!(count_axles(&mut vec![0, 19]), 1);
        // 相距恰好 20 公分：不再合併。
        assert_eq!(count_axles(&mut vec![0, 20]), 2);
        // 未排序輸入先排序；相隔一米以上的各自成軸。
        assert_eq!(count_axles(&mut vec![300, 0, 19, 150]), 3);
        assert_eq!(count_axles(&mut vec![-200, -181, 200]), 2);
    }
}
