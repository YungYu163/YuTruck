//! 遊戲外掛程式（ETS2／ATS 內的 `yestplay.dll`）與 YestPlay 應用程式之間的共享協議。
//!
//! 兩條通道分工如下：
//! - 畫面幀經一張由應用程式建立、外掛程式按名稱開啟的共享 D3D11 紋理傳遞
//!   （名稱見 [`frame_texture_name`]）。紋理的 keyed mutex 只當普通鎖使用，
//!   兩邊都用 [`FRAME_KEY`]；應用程式每幀覆寫，外掛程式在 `frame_seq` 變化時
//!   複製。雙方都只在複製期間持鎖、且以零逾時取得，遊戲與應用程式永不互等，
//!   撞鎖時該幀留待下一次再取。
//! - 其餘全部資料放在一塊共享記憶體 [`Bridge`]，由兩個程序共同映射。
//!   欄位不是原子型別，就是由 [`SeqLock`] 守護的純資料，因此哪一邊先啟動都可以。

pub mod cityhash;
pub mod crash;
pub mod navigator;
pub mod probe;

use std::cell::UnsafeCell;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering, fence};

use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
};
use windows::core::HSTRING;

// ---------------------------------------------------------------------------
// 橋的識別與畫面尺寸
// ---------------------------------------------------------------------------

/// 橋的名稱，內含版本號：不同版本的應用程式與外掛程式永不共用同一座橋
/// （橋的佈局以先開啟它的一方為準；另一版本的橋只要仍被遊戲或應用程式
/// 持有，佈局便一直不變）。另有 [`BridgeMapping::matches`] 作第二重把關。
pub fn bridge_name() -> String {
    format!("Local\\YestPlay.Bridge.v{BRIDGE_VERSION}")
}
pub const BRIDGE_MAGIC: u32 = u32::from_le_bytes(*b"WPB7");
pub const BRIDGE_VERSION: u32 = 30;

/// 應用程式畫面幀的尺寸，亦是 mod 內螢幕紋理的基準尺寸
/// （`yestplay_setup::game_mod` 以此建置）。
pub const SCREEN_WIDTH: u32 = 1280;
pub const SCREEN_HEIGHT: u32 = 720;

/// 去掉 SDK 車輛 id 的 `vehicle.` 前綴（沒有前綴時原樣傳回）。
fn bare_model_id(truck_id: &str) -> &str {
    match truck_id.strip_prefix("vehicle.") {
        Some(rest) => rest,
        None => truck_id,
    }
}

// ---------------------------------------------------------------------------
// 螢幕佈局表與頁面幾何
// ---------------------------------------------------------------------------

/// 一種駕駛室螢幕：mod 為它修補的 GPS UI 腳本（YestPlay 平板沒有，
/// 其模型直接顯示紋理）。見 `screen_layouts.txt`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenLayout {
    /// UI 挑選螢幕設定檔所用的穩定識別碼，例如 `scania-2025`。
    pub id: &'static str,
    /// 遊戲腳本，例如 `ui/dashboard/scania_2025_gps.sii`：通常一份，
    /// 或同一螢幕的 km/h 與 mph 兩份（Iveco S-Way），共用該佈局的紋理。
    pub gps_scripts: &'static [&'static str],
}

impl ScreenLayout {
    /// 索引 `index` 處佈局的螢幕紋理高度：`SCREEN_HEIGHT` 加索引，
    /// 令每種佈局的紋理可憑尺寸辨認。多出的行重複畫面幀的底行。
    pub fn texture_height(index: usize) -> u32 {
        SCREEN_HEIGHT + index as u32
    }
}

/// 全部螢幕佈局，按 `screen_layouts.txt` 的次序（次序決定紋理尺寸）。
pub fn screen_layouts() -> &'static [ScreenLayout] {
    static CACHED_LAYOUTS: LazyLock<Vec<ScreenLayout>> =
        LazyLock::new(|| decode_layout_table(include_str!("../screen_layouts.txt")));
    &CACHED_LAYOUTS
}

/// 索引處佈局的 id（超出範圍時為 `None`）。
fn layout_id_at(index: usize) -> Option<&'static str> {
    screen_layouts().get(index).map(|layout| layout.id)
}

/// 解碼佈局表文字：每行「id 腳本…」，空行與 `#` 開頭的行略過。
fn decode_layout_table(text: &'static str) -> Vec<ScreenLayout> {
    let mut layouts = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let id = fields.next().unwrap_or_default();
        let scripts: Vec<&'static str> = fields.collect();
        // 只有平板不由任何腳本繪製：其他行沒有腳本即屬錯誤。
        assert!(
            !scripts.is_empty() || id == TABLET,
            "screen_layouts.txt: expected `id gps-script...`, got {line:?}"
        );
        // 只讀一次，存活至程序結束。
        layouts.push(ScreenLayout { id, gps_scripts: Box::leak(scripts.into_boxed_slice()) });
    }
    layouts
}

/// 各佈局頁面排版高度對照（寬度一律 [`SCREEN_WIDTH`]）：畫面幀本身的高度，
/// 但遊戲以另一種形狀顯示畫面幀之處除外。原廠螢幕（`generic`，YestPlay
/// 只在 Scania S 與 R 的 7 吋顯示屏上）以 1.615:1 顯示（其模型的螢幕件：
/// PLAN.md C 節），把 16:9 拉伸至該形狀：以 1280 x 793 排版、由應用程式
/// 擠入畫面幀，頁面便按排版原樣顯示（2026-10-21）。YestPlay 平板是
/// iPad Air 5（2026-10-27），玻璃 23.16 x 16.25 cm（1.425:1，其模型：
/// crates/setup tablet.rs），720 行完整顯示：以 1280 x 898 排版。
/// Oyuncuyusbis 客車的 Gps 件各有形狀，即巴士的玻璃（[`glass`]、
/// [`page_place`]）；此處是 Setra S 516 HD/2 與 Travego 平板的值，
/// 供未知巴士使用。貨車自家螢幕同理，各按其顯示部分形狀（其模型
/// `gps.tobj` 件的角點與紋理座標，2026-11-03；影像只落在該部分，
/// crates/setup game_mod.rs `SHOWN_PARTS`），UI 排版去遷就而非拉伸
/// （2026-11-03）：Scania Smart Dash 23.44 x 14.35 cm（1.633:1）、
/// Smart Dash Advanced 31.51 x 17.49 cm（1.801:1）、Iveco S-Way
/// 22.25 x 12.46 cm（1.786:1）、Volvo FH（2021 與 2024）19.87 x
/// 11.35 cm（1.750:1）；DAF 2021 的 22.37 x 12.58 cm 與 Renault T
/// 2024 的 19.93 x 11.21 cm 皆 16:9，即畫面幀本身。Coaches DLC
/// （2026-11-12，其內飾模型的 `gps.tobj` 件，各顯示其腳本整個螢幕）：
/// Scania Touring 19.43 x 11.08 cm（1.754:1，角落圓弧）、MAN Lion's
/// Coach 2024 15.69 x 9.61 cm（1.633:1）。
const PAGE_HEIGHT_BY_LAYOUT: &[(&str, u32)] = &[
    ("generic", 793),
    ("scania-2025", 784),
    ("scania-2025-advanced", 711),
    ("iveco-sway", 717),
    ("volvo-fh", 731),
    ("tablet", 898),
    // Oyuncuyusbis 平板的玻璃（`COACH_TABLET_GLASS`）；每輛巴士各自的值在 `page_place`。
    ("ob-gps", 744),
    ("scania-touring", 730),
    ("man-lions-24", 784),
];

/// 索引 `index` 處佈局上 YestPlay 頁面的排版高度（寬度為 [`SCREEN_WIDTH`]）。
pub fn page_height(index: usize) -> u32 {
    let Some(id) = layout_id_at(index) else {
        return SCREEN_HEIGHT;
    };
    for &(known_id, height) in PAGE_HEIGHT_BY_LAYOUT {
        if known_id == id {
            return height;
        }
    }
    SCREEN_HEIGHT
}

/// 頁面在畫面幀上的位置：它覆蓋畫面幀的哪一部分（畫面幀像素：左、上、
/// 寬度與行數），以及它的排版高度（寬度即該部分的寬度）：頁面擠入那些行，
/// 遊戲再把它們拉回。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PagePlace {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub rows: u32,
    pub height: u32,
}

/// 索引 `index` 處佈局在貨車 `truck_id`（SDK id，可帶或不帶 `vehicle.`
/// 前綴）上的頁面位置：整個畫面幀以 [`page_height`] 高排版，
/// 但在巴士的 Gps 件上（[`glass`]）只佔其玻璃。
pub fn page_place(index: usize, truck_id: &str) -> PagePlace {
    match glass(index, truck_id) {
        Some(pane) => pane.place(),
        None => PagePlace { left: 0, top: 0, width: SCREEN_WIDTH, rows: SCREEN_HEIGHT, height: page_height(index) },
    }
}

/// 一塊螢幕在一件「YestPlay 影像完整覆蓋其腳本」的零件上的玻璃：
/// 它顯示影像的哪一部分（影像的比例，由左、由上計）及其尺寸
/// （厘米，來自其模型的螢幕件：角點與紋理座標，`examples/cab_model`
/// CAB_VERTS；紋理行數由底部計）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
    pub width_cm: f64,
    pub height_cm: f64,
}

/// 把一對比例邊界換算成像素邊界，兩邊向外取整。
fn outward_edges(start_fraction: f64, end_fraction: f64, extent: f64) -> (f64, f64) {
    ((start_fraction * extent).floor(), (end_fraction * extent).ceil())
}

impl Glass {
    /// 頁面在這塊玻璃上的位置：它顯示的畫面幀像素，每邊向外取整
    /// （玻璃邊緣不露出頁面底下的東西：Setra 平板邊緣曾露出玩具 GPS
    /// 地圖一像素的線，2026-10-26），以玻璃的形狀排版。
    pub fn place(&self) -> PagePlace {
        let frame_width = f64::from(SCREEN_WIDTH);
        let frame_rows = f64::from(SCREEN_HEIGHT);
        let (left_edge, right_edge) = outward_edges(self.left, self.right, frame_width);
        let (top_edge, bottom_edge) = outward_edges(self.top, self.bottom, frame_rows);
        let covered_width = right_edge - left_edge;
        let laid_out_height = (covered_width * self.height_cm / self.width_cm).round();
        PagePlace {
            left: left_edge as u32,
            top: top_edge as u32,
            width: covered_width as u32,
            rows: (bottom_edge - top_edge) as u32,
            height: laid_out_height as u32,
        }
    }
}

/// Oyuncuyusbis 的平板件（「Gps」，`knsgps` 與 `knsgps2`），Setra S 516
/// HD/2 與 Travego 16 SHD 相同（2026-11-16：三個模型同一螢幕件）：
/// 20.12 x 12.21 cm。
const COACH_TABLET_GLASS: Glass =
    Glass { left: 0.0214, right: 0.9786, top: 0.0214, bottom: 0.9786, width_cm: 20.12, height_cm: 12.21 };

/// Gps 件繪製遊戲玩具 GPS（`ob-gps`）的巴士，及其零件的玻璃
/// （2026-11-16）：Setra S 531 DT 的「GPS」（`gpskons`；其無名的
/// `ustgps` 是擋風玻璃上一條 2.3 米長的帶，不是 YestPlay 的），以及
/// MAN Lion's Coach 儀表板套裝中遊戲的攜帶式導航器
/// （`toyglass/gps.dlc_toys.pmd`；角落圓弧）。
const COACH_GPS_GLASS_TABLE: &[(&str, Glass)] = &[
    ("setra516hd", COACH_TABLET_GLASS),
    ("t16shd", COACH_TABLET_GLASS),
    (
        "setradt531",
        Glass { left: 0.0123, right: 0.9877, top: 0.0123, bottom: 0.9877, width_cm: 17.55, height_cm: 10.80 },
    ),
    (
        "manlions",
        Glass { left: 0.0047, right: 0.9965, top: 0.0047, bottom: 0.9964, width_cm: 13.14, height_cm: 7.32 },
    ),
];

/// 索引 `index` 處佈局在貨車 `truck_id` 上的玻璃，前提是 YestPlay 影像
/// 完整覆蓋其零件的腳本、且每輛貨車的零件顯示各自的一部分：
/// Oyuncuyusbis 客車的 Gps 件（`ob-gps`）。
pub fn glass(index: usize, truck_id: &str) -> Option<Glass> {
    if layout_id_at(index)? != "ob-gps" {
        return None;
    }
    let model = bare_model_id(truck_id);
    for &(known_model, pane) in COACH_GPS_GLASS_TABLE {
        if known_model == model {
            return Some(pane);
        }
    }
    None
}

/// YestPlay 平板的佈局：任何貨車都可裝的儀表板玩具（YestPlay 在每輛
/// 貨車上都顯示於其上），其模型直接顯示該佈局的紋理。
pub const TABLET: &str = "tablet";

/// 平板佈局在 [`screen_layouts`] 中的索引（其後仍有新增佈局：不是最後一個）。
pub fn tablet_layout() -> usize {
    let mut position = None;
    for (index, layout) in screen_layouts().iter().enumerate() {
        if layout.id == TABLET {
            position = Some(index);
            break;
        }
    }
    position.expect("screen_layouts.txt has the tablet")
}

/// 憑紋理尺寸辨認佈局：索引（在 [`screen_layouts`] 中）。
pub fn screen_layout_for_texture(width: u32, height: u32) -> Option<usize> {
    let index = height.checked_sub(SCREEN_HEIGHT)? as usize;
    if width == SCREEN_WIDTH && index < screen_layouts().len() {
        Some(index)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// 遊戲檔案與車輛標記
// ---------------------------------------------------------------------------

/// YestPlay 為遊戲 `game_id`（SDK 的：`eut2`、`ats`）準備的螢幕 mod，
/// 放在 Documents 內 YestPlay 自家資料夾，由外掛程式掛載進該遊戲：
/// 每個遊戲一份，由其檔案建置（ETS2 的沿用 ATS 之前的名字）。
pub fn mod_file(game_id: &str) -> &'static str {
    if game_id == "ats" {
        "yestplay_ats.scs"
    } else {
        "yestplay.scs"
    }
}

/// YestPlay 自家資料夾中、與遊戲 `game_id` 的 mod（[`mod_file`]）並排的
/// 檔案，列出平板在該遊戲中不顯示任何東西的車輛（2026-10-26：平板是
/// 任何車輛儀表板套裝都接受的掛件，因此在不應顯示之處留白）：其 id 的
/// 雜湊（[`cityhash::city_hash64`]），每行一個十六進位數。由 setup 連同
/// mod 一起寫入，外掛程式在貨車更換時讀取。
pub fn tablet_apart_file(game_id: &str) -> &'static str {
    if game_id == "ats" {
        "tablet_apart_ats.txt"
    } else {
        "tablet_apart.txt"
    }
}

/// 車輛 `id`（SDK 的，可帶或不帶 `vehicle.`）是否在 `marks` 之中：
/// 其 id 的雜湊在，或其任一部分（點與點之間）的雜湊在。
pub fn vehicle_marked(id: &str, marks: &[u64]) -> bool {
    let stripped = bare_model_id(id);
    if marks.contains(&cityhash::city_hash64(stripped.as_bytes())) {
        return true;
    }
    for part in stripped.split('.') {
        if marks.contains(&cityhash::city_hash64(part.as_bytes())) {
            return true;
        }
    }
    false
}

/// `marks` 寫成 [`tablet_apart_file`] 的文字。
pub fn write_marks(marks: &[u64]) -> String {
    let mut text = String::new();
    for mark in marks {
        text.push_str(&format!(
            "{mark:016x}
"
        ));
    }
    text
}

/// [`tablet_apart_file`] 的 `text` 中的標記；不是標記的行略過。
pub fn read_marks(text: &str) -> Vec<u64> {
    let mut marks = Vec::new();
    for line in text.lines() {
        if let Ok(mark) = u64::from_str_radix(line.trim(), 16) {
            marks.push(mark);
        }
    }
    marks
}

// ---------------------------------------------------------------------------
// 駕駛室／停車鏡頭標記與支援判定
// ---------------------------------------------------------------------------

/// 駕駛室標記：一張完全透明的紋理，mod 把它加進每輛可裝平板的貨車的
/// 儀表板腳本。遊戲在鏡頭位於駕駛室的每一幀都繪製儀表板腳本，無論玩家
/// 望向何處；鏡頭在車外則永不繪製，如同 GPS 螢幕（YestPlay 螢幕藉此
/// 得知鏡頭在駕駛室）：平板隨駕駛室模型繪製，玩家望離它時便被略去
/// （2026-10-25：頭在內飾中轉動時音樂變悶）。其尺寸不屬任何螢幕佈局的紋理。
pub const CAB_MARK_WIDTH: u32 = SCREEN_WIDTH;
pub const CAB_MARK_HEIGHT: u32 = 1;

/// 停車鏡頭標記：一張完全透明的紋理，mod 把它加進有停車鏡頭的 GPS
/// 腳本（Coaches DLC 的客車）的停車鏡頭，只在遊戲顯示鏡頭時繪製，
/// 蓋在 YestPlay 螢幕之上（2026-11-13：其下螢幕此時不接受點擊）。
/// 其尺寸既不屬螢幕佈局，亦不屬駕駛室標記。
pub const PARKING_MARK_WIDTH: u32 = SCREEN_WIDTH;
pub const PARKING_MARK_HEIGHT: u32 = 2;
/// 停車鏡頭標記要在多少遊戲幀內繪製過，才算鏡頭正在顯示（與外掛程式中
/// YestPlay 螢幕算作「近期繪製」的口徑相同）：60 幀每秒下的半秒。
pub const PARKING_SHOWN_FRAMES: u64 = 30;

/// 遊戲幀 `heartbeat` 時停車鏡頭是否蓋住 YestPlay 螢幕：其標記在
/// `parking_frame` 幀繪製（0：從未），相距不超過 [`PARKING_SHOWN_FRAMES`]。
pub fn parking_camera_shown(parking_frame: u64, heartbeat: u64) -> bool {
    parking_frame != 0 && heartbeat.saturating_sub(parking_frame) <= PARKING_SHOWN_FRAMES
}

/// [`PluginBlock::game`]：Euro Truck Simulator 2（SDK 的 `eut2`）。
pub const GAME_ETS2: u32 = 1;
/// [`PluginBlock::game`]：American Truck Simulator（SDK 的 `ats`）。
pub const GAME_ATS: u32 = 2;

/// SDK 遊戲 id 對應的 [`PluginBlock::game`]（0：兩者皆非）。
pub fn game_number(game_id: &str) -> u32 {
    match game_id {
        "eut2" => GAME_ETS2,
        "ats" => GAME_ATS,
        _ => 0,
    }
}

/// [`PluginBlock::truck_supported`]：玩家貨車中繪製了 YestPlay 的螢幕。
pub const TRUCK_SUPPORTED: u32 = 1;
/// [`PluginBlock::truck_supported`]：貨車的螢幕不是 YestPlay 的（一塊
/// 其他貨車共用的螢幕，YestPlay 只在其中一些），或其駕駛室在電氣開啟時
/// 繪製、卻完全沒有 YestPlay 佈局的螢幕（mod 貨車自家的）。
pub const TRUCK_UNSUPPORTED: u32 = 2;

/// YestPlay 在「不受支援的貨車亦共用」的佈局上顯示的貨車（SDK 型號 id，
/// 不帶 `vehicle.` 前綴）：大多數貨車的內飾引用原廠 GPS 螢幕
/// （`generic`、`ui/gps.sii`），其中只有 Scania S、R 與 S BEV
/// （S 的 7 吋顯示屏）是 YestPlay 的。其他佈局是其貨車自家的腳本。
const SHARED_SCREEN_OWNERS: &[(&str, &[&str])] = &[
    ("generic", &["scania.s_2016", "scania.r_2016", "scania.s_2024e"]),
    // 遊戲的玩具 GPS（Cabin Accessories），YestPlay 只在 Oyuncuyusbis 客車的 Gps 件上（[`COACH_GPS_GLASS_TABLE`]）。
    ("ob-gps", &["setra516hd", "t16shd", "setradt531", "manlions"]),
];

/// YestPlay 所在的巴士螢幕（Coaches DLC 自家的、巴士 mod 的 Gps 件）：
/// 在巴士中，YestPlay 平板一旦繪製便取代它們顯示 YestPlay
/// （2026-11-13：玩家覺得巴士螢幕小；「所有巴士，mod 的也算」）。
const BUS_SCREEN_IDS: &[&str] = &["ob-gps", "scania-touring", "man-lions-24"];

/// 佈局 `id` 若是其他貨車共用的，其擁有者名單；否則 `None`。
fn owners_of_shared_screen(id: &str) -> Option<&'static [&'static str]> {
    for &(layout_id, trucks) in SHARED_SCREEN_OWNERS {
        if layout_id == id {
            return Some(trucks);
        }
    }
    None
}

/// 索引 `index` 處佈局（在 [`screen_layouts`] 中）是否巴士自家的螢幕
/// （[`BUS_SCREEN_IDS`]）。
pub fn bus_layout(index: usize) -> bool {
    match layout_id_at(index) {
        Some(id) => BUS_SCREEN_IDS.contains(&id),
        None => false,
    }
}

/// YestPlay 在佈局 `id` 上顯示的貨車，若該佈局是其他貨車共用的
/// （[`SHARED_SCREEN_OWNERS`]）；否則為空（其貨車自家腳本的佈局）。
pub fn layout_trucks(id: &str) -> &'static [&'static str] {
    owners_of_shared_screen(id).unwrap_or(&[])
}

/// YestPlay 是否在貨車 `truck_id`（SDK id，可帶或不帶 `vehicle.` 前綴）
/// 的索引 `index` 處佈局（在 [`screen_layouts`] 中）上顯示：
/// 其他貨車保留遊戲自家的螢幕。
pub fn screen_supported(index: usize, truck_id: &str) -> bool {
    let Some(id) = layout_id_at(index) else {
        return false;
    };
    match owners_of_shared_screen(id) {
        Some(trucks) => trucks.contains(&bare_model_id(truck_id)),
        None => true,
    }
}

// ---------------------------------------------------------------------------
// 共享畫面紋理
// ---------------------------------------------------------------------------

/// 共享畫面紋理的 keyed-mutex 鍵（兩邊相同：mutex 只當普通鎖）。
pub const FRAME_KEY: u64 = 0;

/// 共享畫面紋理的名稱。應用程式重建紋理時，世代隨之改變。
pub fn frame_texture_name(generation: u32) -> String {
    format!("Local\\YestPlay.Frame.v8.{generation}")
}

// ---------------------------------------------------------------------------
// 共享記憶體佈局：橋與其區塊
// ---------------------------------------------------------------------------

#[repr(C)]
pub struct Bridge {
    pub magic: AtomicU32,
    pub version: AtomicU32,
    pub plugin: PluginBlock,
    pub host: HostBlock,
    pub route: RouteBlock,
    pub typing: TypingBlock,
}

/// 由遊戲外掛程式寫入。
#[repr(C)]
pub struct PluginBlock {
    pub pid: AtomicU32,
    /// 外掛程式所在遊戲（[`GAME_ETS2`]、[`GAME_ATS`]；0：無或未知），在 `pid` 之前寫入。
    pub game: AtomicU32,
    /// 每呈現一幀遊戲畫面便遞增。
    pub heartbeat: AtomicU64,
    /// 遊戲渲染所用 GPU 的 LUID；應用程式必須在同一配接器上建立畫面紋理。
    pub adapter_luid_low: AtomicU32,
    pub adapter_luid_high: AtomicI32,
    /// 最近繪製的 YestPlay 螢幕的佈局：其在 [`screen_layouts`] 中的索引加一，
    /// 或 0 表示尚未繪製任何螢幕。
    pub screen_layout: AtomicU32,
    /// YestPlay 螢幕最後繪製的遊戲幀（`heartbeat` 值）。
    pub screen_frame: AtomicU64,
    /// 駕駛室標記（[`CAB_MARK_WIDTH`]）最後繪製的遊戲幀：當時鏡頭在駕駛室。
    pub cab_frame: AtomicU64,
    /// 停車鏡頭標記（[`PARKING_MARK_WIDTH`]）最後繪製的遊戲幀：當時遊戲的
    /// 停車鏡頭蓋在 YestPlay 螢幕之上（0：遊戲啟動以來未曾）。
    pub parking_frame: AtomicU64,
    /// 玩家所在貨車是否 YestPlay 顯示的貨車，以外掛程式最後所見為準
    /// （[`TRUCK_SUPPORTED`]、[`TRUCK_UNSUPPORTED`]；0：貨車更換後尚未得知）。
    pub truck_supported: AtomicU32,
    pub telemetry: SeqLock<Telemetry>,
    /// 玩家駕駛的貨車（沒有時為空字串）。
    pub truck: SeqLock<TruckInfo>,
    /// 玩家的工作（沒有時 `active` 為假）。
    pub job: SeqLock<JobInfo>,
    /// 玩家按住互動鍵時，給 YestPlay 螢幕的滑鼠輸入。
    pub pointer: PointerBlock,
    /// TruckersMP 之下：玩家周圍的玩家，來自 TruckersMP 的 SDK（外掛程式的 `truckersmp`）。
    pub nearby: SeqLock<Nearby>,
    /// 每個 [`Keybind`] 至今的按下次數：外掛程式計數，應用程式對每次新的作出反應。
    pub keybind_presses: [AtomicU32; KEYBIND_COUNT],
    /// 每個 [`Keybind`] 至今的長按次數（[`KEYBIND_HOLD_MS`]：長按音量鍵
    /// 換歌），計數方式與按下相同。長按的鍵不計作按下：它是一次長按。
    pub keybind_holds: [AtomicU32; KEYBIND_COUNT],
}

/// 音量鍵按住多久（毫秒）算長按而非按下（2026-11-13：一秒，原為兩秒）：
/// 音量加是下一首，音量減是上一首（或在歌曲開頭數秒後回到歌首）。
pub const KEYBIND_HOLD_MS: u64 = 1000;

/// 橋能攜帶的、玩家周圍 TruckersMP 玩家的上限（其串流範圍遠少於此）。
pub const NEARBY_MAX: usize = 128;

/// 玩家周圍的一名 TruckersMP 玩家，如 TruckersMP SDK 所給：其在伺服器上
/// 的編號（與其地圖 feed 的 `PlayerId` 相同）、其車輛所在（世界 x 與 z，
/// 米）及其朝向（遊戲的，以圈計，0..1）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NearbyPlayer {
    pub id: i32,
    pub heading: f32,
    pub x: f64,
    pub z: f64,
}

/// TruckersMP 之下玩家周圍的玩家，外掛程式每數幀寫入：遊戲伺服器 id
/// （TruckersMP 的；0：未連接）、玩家自己在伺服器上的編號（`-1`：未知），
/// 以及 `players` 的首 `count` 個。`frame` 是寫入時的遊戲幀（外掛程式的
/// heartbeat）：靜止不動的一份來自已消失的遊戲，或不在 TruckersMP 之下。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Nearby {
    pub frame: u64,
    pub server: u64,
    pub local: i32,
    pub count: u32,
    pub players: [NearbyPlayer; NEARBY_MAX],
}

impl Default for Nearby {
    fn default() -> Self {
        Self { frame: 0, server: 0, local: -1, count: 0, players: [NearbyPlayer::default(); NEARBY_MAX] }
    }
}

impl Nearby {
    /// 它所載的玩家。
    pub fn players(&self) -> &[NearbyPlayer] {
        let held = (self.count as usize).min(NEARBY_MAX);
        &self.players[..held]
    }
}

/// 共享記憶體中 `N` 個鍵碼的單生產者單消費者佇列（`N` 為二的冪，
/// 計數器因此乾淨地回繞）。滿時新的鍵被丟棄。
#[repr(C)]
pub struct KeyQueue<const N: usize = 16> {
    read_cursor: AtomicU32,
    write_cursor: AtomicU32,
    slots: [AtomicU32; N],
}

impl<const N: usize> KeyQueue<N> {
    const CAPACITY: u32 = {
        assert!(N.is_power_of_two() && N <= 1 << 16);
        N as u32
    };

    /// 游標對應的槽位索引。
    fn slot_of(cursor: u32) -> usize {
        (cursor % Self::CAPACITY) as usize
    }

    /// 同一時間只可由一個寫入者呼叫。佇列滿時傳回假。
    pub fn push(&self, key: u32) -> bool {
        let write_at = self.write_cursor.load(Ordering::Relaxed);
        let unread = write_at.wrapping_sub(self.read_cursor.load(Ordering::Acquire));
        if unread >= Self::CAPACITY {
            return false;
        }
        self.slots[Self::slot_of(write_at)].store(key, Ordering::Relaxed);
        self.write_cursor.store(write_at.wrapping_add(1), Ordering::Release);
        true
    }

    /// 同一時間只可由一個讀取者呼叫。
    pub fn pop(&self) -> Option<u32> {
        let read_at = self.read_cursor.load(Ordering::Relaxed);
        if read_at == self.write_cursor.load(Ordering::Acquire) {
            return None;
        }
        let key = self.slots[Self::slot_of(read_at)].load(Ordering::Relaxed);
        self.read_cursor.store(read_at.wrapping_add(1), Ordering::Release);
        Some(key)
    }
}

/// 玩家按住互動鍵時從遊戲奪走的滑鼠輸入（由外掛程式寫入）。
#[repr(C)]
pub struct PointerBlock {
    /// 互動鍵按住時為 1：遊戲看不到滑鼠或鍵盤輸入，YestPlay 得到滑鼠。
    pub active: AtomicU32,
    /// 自應用程式上次取走以來的移動（DirectInput 計數，x 向右、y 向下）
    /// 與滾輪：外掛程式累加，應用程式以 0 交換取走。
    pub dx: AtomicI32,
    pub dy: AtomicI32,
    pub wheel: AtomicI32,
    /// 按住的滑鼠按鈕：位 0 左、位 1 右、位 2 中。
    pub buttons: AtomicU32,
}

impl PointerBlock {
    pub const LEFT: u32 = 1;
    pub const RIGHT: u32 = 2;
    pub const MIDDLE: u32 = 4;
}

/// 由應用程式寫入。
#[repr(C)]
pub struct HostBlock {
    pub pid: AtomicU32,
    /// 應用程式運行期間定期遞增。
    pub heartbeat: AtomicU64,
    /// 共享畫面紋理的世代（[`frame_texture_name`]）；沒有時為 0。
    pub frame_generation: AtomicU32,
    pub frame_width: AtomicU32,
    pub frame_height: AtomicU32,
    /// 每寫入一幀至共享紋理後遞增。
    pub frame_seq: AtomicU64,
    /// 1 表示 YestPlay 應蓋住貨車螢幕；0 顯示遊戲的原螢幕。
    pub screen_enabled: AtomicU32,
    /// 玩家按住使用螢幕的鍵（Windows 虛擬鍵碼，來自應用程式設定）；
    /// 應用程式設定前為 0，意指 [`DEFAULT_INTERACTION_KEY`]。
    pub interaction_key: AtomicU32,
    /// 1：互動鍵按一次開始使用螢幕、再按一次停止（切換），而非按住。
    pub interaction_toggle: AtomicU32,
    /// 每個 [`Keybind`] 的鍵（[`keybind_value`]）：應用程式設定前為 0，意指未設定。
    pub keybinds: [AtomicU32; KEYBIND_COUNT],
    /// 玩家在 companion 選定的打字輸入法（[`InputMethodChoice`] 代碼）；
    /// 應用程式設定前為 0，意指跟隨 Windows 目前輸入法。
    pub ime_choice: AtomicU32,
}

/// 玩家在 companion 預先選定的打字輸入法：進遊戲選定文字欄位時，
/// 外掛程式把遊戲執行緒切換到該 Windows 輸入法（須已在 Windows
/// 安裝），玩家不用在遊戲內再按 Win+空白切換。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum InputMethodChoice {
    /// 跟隨 Windows 目前輸入法，不主動切換。
    #[default]
    System = 0,
    /// 微軟拼音。
    Pinyin = 1,
    /// 微軟倉頡。
    Cangjie = 2,
    /// 微軟速成。
    Quick = 3,
    /// 微軟注音。
    Zhuyin = 4,
    /// 微軟粵語拼音。
    Cantonese = 5,
    /// 英文鍵盤。
    English = 6,
}

impl InputMethodChoice {
    pub fn from_code(code: u32) -> Self {
        match code {
            1 => Self::Pinyin,
            2 => Self::Cangjie,
            3 => Self::Quick,
            4 => Self::Zhuyin,
            5 => Self::Cantonese,
            6 => Self::English,
            _ => Self::System,
        }
    }
}

// ---------------------------------------------------------------------------
// 按鍵綁定
// ---------------------------------------------------------------------------

/// YestPlay 在遊戲中以玩家自選的鍵執行的動作（應用程式設定）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Keybind {
    VolumeUp = 0,
    VolumeDown = 1,
    PlayPause = 2,
    /// 螢幕亮度減一級與加一級（2026-11-13：Alt+4 與 Alt+5，顯示方式如音量）。
    BrightnessDown = 3,
    BrightnessUp = 4,
}

impl Keybind {
    pub const ALL: [Keybind; KEYBIND_COUNT] =
        [Keybind::VolumeUp, Keybind::VolumeDown, Keybind::PlayPause, Keybind::BrightnessDown, Keybind::BrightnessUp];

    /// 是否可長按（[`KEYBIND_HOLD_MS`]）：音量鍵，其按下屆時在放開時計。
    pub fn holds(self) -> bool {
        match self {
            Keybind::VolumeUp | Keybind::VolumeDown => true,
            Keybind::PlayPause | Keybind::BrightnessDown | Keybind::BrightnessUp => false,
        }
    }
}

pub const KEYBIND_COUNT: usize = 5;

/// 按鍵綁定在橋上的攜帶方式：其鍵的虛擬鍵碼，以及它是按住互動鍵
/// （使用螢幕）時按下、還是單獨按下。
pub fn keybind_value(key: u32, with_interaction_key: bool) -> u32 {
    let flag = if with_interaction_key { 1u32 << 16 } else { 0 };
    (key & 0xffff) | flag
}

/// 由 [`keybind_value`] 還原按鍵綁定的鍵與是否連同互動鍵
/// （`None`：未設定）。
pub fn keybind_of(value: u32) -> Option<(u32, bool)> {
    let key = value & 0xffff;
    if key == 0 {
        None
    } else {
        Some((key, value & (1 << 16) != 0))
    }
}

/// 以玩家自己的鍵盤打字進所選的 YestPlay 文字欄位：應用程式說明所選
/// （頁面的），外掛程式說明是否打進去及打了甚麼。貨車靜止時、由當時作的
/// 選擇開始打字；貨車一動，鍵便歸遊戲所有，直至玩家重新選擇欄位
/// （W 是油門，絕不能在紅燈時打成「w」）。
#[repr(C)]
pub struct TypingBlock {
    /// 應用程式：欄位選擇，每次選擇都變的數字（0：沒有選擇欄位）。
    pub selection: AtomicU32,
    /// 應用程式：頁面鍵盤是否為英文（地球鍵切換）：1 英文，
    /// 字母逐鍵上欄位、不餵系統拼音；0 中文，拼音掛鈎照常。
    pub english: AtomicU32,
    /// 外掛程式：一個 [`TypingState`] 代碼。
    pub state: AtomicU32,
    /// 外掛程式：打了甚麼，最舊在先：字元（Unicode 純量值）與 [`TypedKey`] 代碼。
    pub keys: KeyQueue<64>,
}

/// 玩家鍵盤是否打進所選欄位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum TypingState {
    /// 沒有選擇欄位：鍵歸遊戲。
    Off = 0,
    /// 鍵打進欄位（除少數仍歸遊戲的外，無一到達遊戲：F 鍵、Print Screen、Windows）。
    Typing = 1,
    /// 已選擇欄位但鍵歸遊戲：貨車動了，或在行駛中選擇。
    Paused = 2,
}

impl TypingState {
    pub fn from_code(code: u32) -> Self {
        match code {
            1 => Self::Typing,
            2 => Self::Paused,
            _ => Self::Off,
        }
    }
}

/// 打出的非字元鍵，排隊方式（在任何 Unicode 純量值之上）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum TypedKey {
    Backspace = 0x8000_0001,
    /// Ctrl+Backspace：刪去前一個詞。
    WordBackspace = 0x8000_0002,
    Enter = 0x8000_0003,
    Escape = 0x8000_0004,
    /// Ctrl+V：應用程式貼上 PC 剪貼簿的內容。
    Paste = 0x8000_0005,
    /// 系統輸入法組字同步開始：其後為組字串字元、分隔碼、候選詞
    /// （詞與詞之間以分隔碼隔開）、結束碼，令頁面自家候選列顯示
    /// 系統組字（倉頡／注音等非拼音輸入法；拼音走自家組字不經此）。
    ImeSyncStart = 0x8000_0010,
    /// 組字同步分隔碼（組字串與候選、候選與候選之間）。
    ImeSyncSep = 0x8000_0011,
    /// 組字同步結束碼。
    ImeSyncEnd = 0x8000_0012,
}

impl TypedKey {
    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            0x8000_0001 => Some(Self::Backspace),
            0x8000_0002 => Some(Self::WordBackspace),
            0x8000_0003 => Some(Self::Enter),
            0x8000_0004 => Some(Self::Escape),
            0x8000_0005 => Some(Self::Paste),
            0x8000_0010 => Some(Self::ImeSyncStart),
            0x8000_0011 => Some(Self::ImeSyncSep),
            0x8000_0012 => Some(Self::ImeSyncEnd),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// 路線請求
// ---------------------------------------------------------------------------

/// 應用程式要求更改遊戲的 GPS 路線（地圖搜尋：前往、加一站、結束路線）：
/// 應用程式寫請求，外掛程式寫答覆。遊戲自家的路線：其途徑點、在其地圖上、
/// 由其 GPS 規劃、在那裏如常更改。
#[repr(C)]
pub struct RouteBlock {
    /// 做甚麼（一個 [`RouteAction`] 代碼）及在哪個地圖節點（其 uid，如地圖
    /// 檔案中），兩者都在 `request` 變化之前寫入。
    pub action: AtomicU32,
    pub node: AtomicU64,
    /// 應用程式每提出新請求便遞增。
    pub request: AtomicU32,
    /// 外掛程式：它最後答覆的 `request`，及如何答覆（一個 [`RouteAnswer`]
    /// 代碼），`answer` 先寫。
    pub answered: AtomicU32,
    pub answer: AtomicI32,
    /// [`RouteAction::Follow`] 的途徑點（地圖節點 uid），按路線次序：
    /// 首 `via_count` 個，在 `request` 變化之前寫入。
    pub vias: [AtomicU64; MAX_VIAS],
    pub via_count: AtomicU32,
}

/// 一次 [`RouteAction::Follow`] 持有路線的途徑點上限：遊戲接受十個，
/// 目的地是其中之一。
pub const MAX_VIAS: usize = 9;

/// 應用程式對遊戲路線的要求。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum RouteAction {
    /// 在節點加一個途徑點，在工作的目的地之前。
    AddStop = 1,
    /// 只往節點的路線（如遊戲地圖只有一個途徑點）；不在工作途中，
    /// 工作的目的地由遊戲保留。
    Go = 2,
    /// 不再有途徑點：仍往工作的目的地，或完全沒有路線。
    End = 3,
    /// 經途徑點 `vias`（按次序）往節點的路線，如 YestPlay 所規劃：
    /// 玩家挑選的路線，由它們持有。不在工作途中。
    Follow = 4,
    /// 移除節點那一個途經點，其餘途經點與任務目的地保留。
    RemoveStop = 5,
}

impl RouteAction {
    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            1 => Some(Self::AddStop),
            2 => Some(Self::Go),
            3 => Some(Self::End),
            4 => Some(Self::Follow),
            5 => Some(Self::RemoveStop),
            _ => None,
        }
    }
}

/// 外掛程式如何答覆路線請求。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum RouteAnswer {
    Done = 1,
    /// 已是路線的途徑點之一。
    AlreadyThere = 2,
    /// 在工作途中，其目的地由遊戲保留：只能加站。
    OnJob = -5,
    /// 路線的途徑點已達遊戲允許的上限。
    Full = -3,
    /// 遊戲沒有該 uid 的節點。
    NoSuchNode = -2,
    /// 遊戲的代碼不是 YestPlay 認識的版本：甚麼都沒有做。
    Unsupported = -1,
    /// 遊戲的路線不如預期，或請求不合理：甚麼都沒有做。
    Unexpected = -4,
}

impl RouteAnswer {
    pub fn from_code(code: i32) -> Option<Self> {
        match code {
            1 => Some(Self::Done),
            2 => Some(Self::AlreadyThere),
            -5 => Some(Self::OnJob),
            -3 => Some(Self::Full),
            -2 => Some(Self::NoSuchNode),
            -1 => Some(Self::Unsupported),
            -4 => Some(Self::Unexpected),
            _ => None,
        }
    }
}

/// 左 Alt（`VK_LMENU`）：應用程式另有指示前的互動鍵。遊戲預設不綁定 Alt。
pub const DEFAULT_INTERACTION_KEY: u32 = 0xa4;

// ---------------------------------------------------------------------------
// 遙測快照：車輛、工作與定長字串
// ---------------------------------------------------------------------------

/// UI 所需的遊戲狀態快照。純資料，每幀遊戲畫面發佈一次。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Telemetry {
    /// 世界位置（米）與姿態（heading/pitch/roll 以圈計，0..1）。
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub heading: f32,
    pub pitch: f32,
    pub roll: f32,
    /// 米每秒；倒車時為負。
    pub speed: f32,
    pub engine_rpm: f32,
    pub gear: i32,
    pub displayed_gear: i32,
    pub cruise_control_speed: f32,
    /// 公升。
    pub fuel: f32,
    /// 公里。
    pub fuel_range: f32,
    /// 導航：至路線目標的米與秒，限速以 m/s 計（0 = 無）。
    pub navigation_distance: f32,
    pub navigation_time: f32,
    pub navigation_speed_limit: f32,
    /// 自遊戲世界開始（第 0 天 00:00）以來的分鐘。
    pub game_time: u32,
    /// 當前區域的時間／距離比例（見 SDK readme）。
    pub local_scale: f32,
    /// 0..1，跟隨儀表板背光設定。
    pub dashboard_backlight: f32,
    pub electric_enabled: bool,
    pub engine_enabled: bool,
    pub parking_brake: bool,
    pub low_beam: bool,
    pub high_beam: bool,
    pub left_blinker: bool,
    pub right_blinker: bool,
    pub paused: bool,
    /// 駕駛員的頭在駕駛室中，以遊戲的駕駛室空間計（米：x 向右、y 向上、
    /// z 向後；內飾模型自家的空間）：其預設位置加玩家移動的量，及其朝向
    /// （以圈計，如上面的 `heading` 與 `pitch`：heading 向左、pitch 向上）。
    pub head_x: f32,
    pub head_y: f32,
    pub head_z: f32,
    pub head_heading: f32,
    pub head_pitch: f32,
    /// 遊戲的鏡頭在世界何處（米，如 `x`、`y`、`z`），當外掛程式得知時
    /// （它由遊戲讀取：plugin/src/camera.rs）。
    pub camera_known: bool,
    pub camera_x: f32,
    pub camera_y: f32,
    pub camera_z: f32,
    /// 駕駛室在貨車中轉動之處（米，貨車自家空間，由 `x`/`y`/`z` 起：
    /// x 向右、y 向上、z 向後）：駕駛室空間由此開始（SDK 的
    /// `cabin.position`），故頭在貨車中的位置是此加 `head_*`。
    pub cabin_x: f32,
    pub cabin_y: f32,
    pub cabin_z: f32,
    /// 貨車的轉向（-1 至 1，逆時針：左為正）：遊戲隨之轉動鏡頭
    /// （其「steering-follow camera rotation」）。
    pub steering: f32,
    /// 在 Convoy 會話中，會話時間減玩家自己的（`game_time`），以遊戲內
    /// 分鐘計（SDK 的 `multiplayer.time.offset`；不在會話中為 0）：
    /// 駕駛室時鐘顯示 `game_time` 加此。工作的時間是玩家自己的。
    pub multiplayer_time_offset: i32,
}

/// 當前貨車的身分，來自 SDK 的「truck」設定。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct TruckInfo {
    /// 設定用途的品牌，例如 `daf`（C 識別碼字元）。
    pub brand_id: FixedStr<32>,
    /// 顯示用的品牌，由遊戲本地化，例如 `DAF`。
    pub brand: FixedStr<64>,
    /// 貨車型號 id，例如 `vehicle.daf.2021`（C 識別碼字元與點）。
    pub id: FixedStr<64>,
    /// 顯示用的型號名，由遊戲本地化，例如 `XG+`。
    pub name: FixedStr<64>,
    /// 駕駛員的頭預設所在（SDK 的 `head.position`，駕駛室空間，米）：
    /// 內飾模型的原點，貨車零件的揚聲器由此放置（host 的 speakers.rs）。
    #[cfg_attr(feature = "serde", serde(skip))]
    pub head: [f32; 3],
    /// 它站立的車軸數：其車輪沿車身的位置（`wheel.position` 的 z），
    /// 逐一分辨。客車車身以此而定（Coaches DLC 每種底盤只合一種車身：
    /// 兩軸短身、三軸長身）。
    #[cfg_attr(feature = "serde", serde(skip))]
    pub axles: u32,
    /// 其車牌，如遊戲所顯示（`license.plate`），用以在存檔的車輛中找它。
    #[cfg_attr(feature = "serde", serde(skip))]
    pub plate: FixedStr<32>,
    /// 車牌的國家（`license.plate.country.id`，例如 `italy`）。
    #[cfg_attr(feature = "serde", serde(skip))]
    pub plate_country: FixedStr<32>,
}

/// 玩家當前的工作，來自 SDK 的「job」設定。名稱由遊戲本地化。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct JobInfo {
    /// 有工作（沒有時遊戲不送任何屬性）。
    pub active: bool,
    /// 貨物已上車：前往目的地途中（否則前往來源取貨）。
    pub cargo_loaded: bool,
    /// 特殊運輸（沒有公司，只有城市）。
    pub special: bool,
    /// 貨物，顯示用，例如「Tomatoes」。
    pub cargo: FixedStr<64>,
    /// kg。
    pub cargo_mass: f32,
    pub source_city: FixedStr<64>,
    pub source_company: FixedStr<64>,
    pub destination_city: FixedStr<64>,
    pub destination_company: FixedStr<64>,
    /// 交貨窗口結束之時：自第 0 天 00:00 以來的分鐘（如遙測的遊戲時間）。
    pub delivery_time: u32,
    /// 工作的計劃距離，模擬公里。
    pub planned_distance_km: u32,
    /// 預期收入，未扣罰款，以遊戲貨幣計。
    pub income: u64,
}

/// 在共享記憶體中內嵌儲存的 UTF-8 字串：以 NUL 填充，在字元邊界截斷。
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FixedStr<const N: usize>([u8; N]);

impl<const N: usize> FixedStr<N> {
    pub fn new(value: &str) -> Self {
        // 退到不超過容量、且落在字元邊界的長度。
        let mut kept = value.len().min(N);
        while !value.is_char_boundary(kept) {
            kept -= 1;
        }
        let mut bytes = [0u8; N];
        bytes[..kept].copy_from_slice(&value.as_bytes()[..kept]);
        Self(bytes)
    }

    pub fn as_str(&self) -> &str {
        let stored_len = match self.0.iter().position(|&byte| byte == 0) {
            Some(end) => end,
            None => N,
        };
        // 位元組本應來自在字元邊界截斷的 &str，但共享記憶體由另一程序
        // 寫入；不信任它，退而取最長的有效前綴。
        match std::str::from_utf8(&self.0[..stored_len]) {
            Ok(text) => text,
            Err(error) => std::str::from_utf8(&self.0[..error.valid_up_to()]).unwrap_or_default(),
        }
    }
}

impl<const N: usize> Default for FixedStr<N> {
    fn default() -> Self {
        Self([0; N])
    }
}

impl<const N: usize> std::fmt::Debug for FixedStr<N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), f)
    }
}

#[cfg(feature = "serde")]
impl<const N: usize> serde::Serialize for FixedStr<N> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

// ---------------------------------------------------------------------------
// 序列鎖與共享記憶體映射
// ---------------------------------------------------------------------------

/// 跨程序共享純資料的單寫入者序列鎖。寫入者的程序可能在寫入中途死去
/// （遊戲崩潰），令序號停在奇數：讀取者屆時放棄而非永遠等待
/// （[`SeqLock::read`]），下一位寫入者再由偶數序號開始。
#[repr(C)]
pub struct SeqLock<T: Plain> {
    counter: AtomicU32,
    cell: UnsafeCell<T>,
}

/// [`SeqLock`] 可載的純資料：一次與寫入重疊的讀取（其後丟棄）仍構成
/// 有效值，其每個位元組完整取自兩個有效值之一。整數、浮點、`bool`
/// （各一字節）與字節字串，在 `#[repr(C)]` 結構中，合資格；列舉、
/// 參照與指標不合資格。
///
/// # Safety
/// 兩個有效值的位元組逐字節任意混合，必須仍是有效值。
pub unsafe trait Plain: Copy {}

// SAFETY: 只有整數、浮點與 `bool`（見 `Plain`）。
unsafe impl Plain for Telemetry {}
// SAFETY: 只有字節字串（見 `Plain`）。
unsafe impl Plain for TruckInfo {}
// SAFETY: 只有字節字串、整數、浮點與 `bool`（見 `Plain`）。
unsafe impl Plain for JobInfo {}
// SAFETY: 只有整數與浮點（見 `Plain`）；撕裂讀到的 count 由 `Nearby::players` 限界。
unsafe impl Plain for Nearby {}

// SAFETY: 值同一時間只由一位寫入者寫入（`write` 的合約），並完整讀出，
// 與寫入重疊的讀取會被丟棄（`read`）。
unsafe impl<T: Plain> Sync for SeqLock<T> {}

/// [`SeqLock::read`] 試多少次後判定寫入永不完成。
pub const SEQLOCK_READ_TRIES: u32 = 100_000;

impl<T: Plain> SeqLock<T> {
    /// 同一時間只可由一位寫入者呼叫。
    pub fn write(&self, value: &T) {
        // 無論中途死去的寫入者留下甚麼（奇數），先取偶數，
        // 令奇數再次意指「正在寫入」。
        let even_base = self.counter.load(Ordering::Relaxed) & !1;
        self.counter.store(even_base.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        // SAFETY: 格子歸我們寫：同一時間一位寫入者，讀取者只複製出去。
        unsafe { std::ptr::write_volatile(self.cell.get(), *value) };
        fence(Ordering::Release);
        self.counter.store(even_base.wrapping_add(2), Ordering::Release);
    }

    /// 一份一致的快照，寫入進行中時重試；若寫入永不完成（寫入者在中途
    /// 死去），在 [`SEQLOCK_READ_TRIES`] 次嘗試後傳回 `None`
    /// （一次寫入遠少於一微秒）。
    pub fn read(&self) -> Option<T> {
        let mut remaining = SEQLOCK_READ_TRIES;
        while remaining > 0 {
            remaining -= 1;
            let seen = self.counter.load(Ordering::Acquire);
            if seen % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            // SAFETY: 純資料的複本（`Plain`）：即使寫入與之重疊仍有效，
            // 而那種情況會被丟棄。
            let snapshot = unsafe { std::ptr::read_volatile(self.cell.get()) };
            fence(Ordering::Acquire);
            if self.counter.load(Ordering::Relaxed) == seen {
                return Some(snapshot);
            }
        }
        None
    }
}

/// [`Bridge`] 共享記憶體的一份映射。哪個程序先映射它，便由它建立（清零）。
pub struct BridgeMapping {
    mapping_handle: HANDLE,
    mapped_view: MEMORY_MAPPED_VIEW_ADDRESS,
}

// SAFETY: 映射的 handle 與 view 可由任何執行緒使用；其中內容經原子與
// `SeqLock` 共享。
unsafe impl Send for BridgeMapping {}
// SAFETY: 如 `Send`：橋的欄位是原子與 `SeqLock`，本為共享而設。
unsafe impl Sync for BridgeMapping {}

impl BridgeMapping {
    pub fn open() -> windows::core::Result<Self> {
        let size = size_of::<Bridge>();
        // SAFETY: 映射為橋的尺寸，故 view 載一份 `Bridge`，新建時清零
        // （有效的 `Bridge`：原子與純資料）；無法檢視時關閉它。
        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size as u32,
                &HSTRING::from(bridge_name()),
            )?;
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size);
            if view.Value.is_null() {
                let error = windows::core::Error::from_thread();
                let _ = CloseHandle(handle);
                return Err(error);
            }
            let mapping = Self { mapping_handle: handle, mapped_view: view };
            let bridge = mapping.bridge();
            if bridge.magic.load(Ordering::Acquire) != BRIDGE_MAGIC {
                bridge.version.store(BRIDGE_VERSION, Ordering::Relaxed);
                bridge.magic.store(BRIDGE_MAGIC, Ordering::Release);
            }
            Ok(mapping)
        }
    }

    pub fn bridge(&self) -> &Bridge {
        // SAFETY: view 載一份 `Bridge`（見 `open`），映射存活至 `self`
        // 為止，借用不能比它長命；只經原子與 `SeqLock` 共享。
        unsafe { &*(self.mapped_view.Value as *const Bridge) }
    }

    /// 橋的佈局是否與此建置的相同（[`BRIDGE_VERSION`]）：哪一邊先開啟它，
    /// 便設定自己的版本，不同版本的外掛程式與應用程式會在錯誤位置讀對方
    /// 的區塊（開發版外掛程式配舊版應用程式，曾把駕駛鍵當打字）。
    /// 兩邊都不用不相符的橋。
    pub fn matches(&self) -> bool {
        self.bridge().version.load(Ordering::Acquire) == BRIDGE_VERSION
    }
}

impl Drop for BridgeMapping {
    fn drop(&mut self) {
        // SAFETY: view 與 handle 是此映射自家的，在它消失時解除映射並關閉一次。
        unsafe {
            let _ = UnmapViewOfFile(self.mapped_view);
            let _ = CloseHandle(self.mapping_handle);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_game_has_its_own_mod_and_tablet_list() {
        // ETS2 的沿用 ATS 之前的名字：之前作的 setup 保留其檔案。
        assert_eq!(super::mod_file("eut2"), "yestplay.scs");
        assert_eq!(super::tablet_apart_file("eut2"), "tablet_apart.txt");
        assert_eq!(super::mod_file("ats"), "yestplay_ats.scs");
        assert_eq!(super::tablet_apart_file("ats"), "tablet_apart_ats.txt");
    }

    #[test]
    fn marks_a_vehicle_by_its_ids_hash_or_a_parts() {
        let marks =
            read_marks(&write_marks(&[cityhash::city_hash64(b"truckx"), cityhash::city_hash64(b"brand.model")]));
        assert_eq!(marks.len(), 2);
        assert!(super::vehicle_marked("vehicle.truckx", &marks) && super::vehicle_marked("mod.truckx", &marks));
        assert!(super::vehicle_marked("brand.model", &marks) && !super::vehicle_marked("brand.other", &marks));
        assert!(
            read_marks(
                "not one

"
            )
            .is_empty()
        );
    }

    #[test]
    fn the_bridges_name_carries_its_version() {
        assert_eq!(super::bridge_name(), format!("Local\\YestPlay.Bridge.v{}", super::BRIDGE_VERSION));
    }

    use super::*;

    #[test]
    fn the_7_inch_screens_page_takes_its_displays_shape() {
        let index = |id: &str| screen_layouts().iter().position(|layout| layout.id == id).unwrap();
        // 1280 x 793：1.614，顯示屏的 1.615。
        assert_eq!(page_height(index("generic")), 793);
        // Oyuncuyusbis 客車的 Gps 件，未知巴士時：平板的（`page_place` 有每輛的值）。
        assert_eq!(page_height(index("ob-gps")), 744);
        assert_eq!(page_height(index("ob-gps")), COACH_TABLET_GLASS.place().height);
        // 貨車自家螢幕，各按顯示屏形狀：1280 x 784 是 1.633:1、711 是
        // 1.800（1.801）、717 是 1.785（1.786）、731 是 1.751（1.750）。
        for (layout, height) in
            [("scania-2025", 784), ("scania-2025-advanced", 711), ("iveco-sway", 717), ("volvo-fh", 731)]
        {
            assert_eq!(page_height(index(layout)), height, "{layout}");
        }
        // Coaches DLC 的：1280 x 730 是 1.753:1（Scania Touring 的 1.754）、
        // 784 是 1.633（MAN Lion's Coach 的）。
        assert_eq!(page_height(index("scania-touring")), 730);
        assert_eq!(page_height(index("man-lions-24")), 784);
        assert_eq!(page_height(index("daf-2021")), SCREEN_HEIGHT);
        assert_eq!(page_height(index("renault-t-2024")), SCREEN_HEIGHT);
        assert_eq!(page_height(screen_layouts().len()), SCREEN_HEIGHT);
    }

    #[test]
    fn a_keybind_carries_its_key_and_whether_its_with_the_interaction_key() {
        assert_eq!(keybind_of(keybind_value(0x31, true)), Some((0x31, true)));
        assert_eq!(keybind_of(keybind_value(0x05, false)), Some((0x05, false)));
        // 尚未設定：無。
        assert_eq!(keybind_of(0), None);
    }

    // SAFETY: 只有整數（見 `Plain`）。
    unsafe impl Plain for [u64; 8] {}
    // SAFETY: 一個整數（見 `Plain`）。
    unsafe impl Plain for u32 {}

    #[test]
    fn seqlock_round_trip() {
        let lock = SeqLock { counter: AtomicU32::new(0), cell: UnsafeCell::new(Telemetry::default()) };
        let value = Telemetry { speed: 22.5, game_time: 600, electric_enabled: true, ..Default::default() };
        lock.write(&value);
        assert_eq!(lock.read(), Some(value));
    }

    #[test]
    fn readers_never_see_a_write_half_done() {
        // 一個整份寫入時各半永遠相符的值。
        let lock = std::sync::Arc::new(SeqLock { counter: AtomicU32::new(0), cell: UnsafeCell::new([0u64; 8]) });
        let writer = {
            let lock = lock.clone();
            std::thread::spawn(move || {
                for i in 1..=200_000u64 {
                    lock.write(&[i; 8]);
                }
            })
        };
        let mut read = 0;
        while !writer.is_finished() {
            if let Some(value) = lock.read() {
                assert!(value.iter().all(|&part| part == value[0]), "torn: {value:?}");
                read += 1;
            }
        }
        writer.join().unwrap();
        assert!(read > 0);
        assert_eq!(lock.read(), Some([200_000; 8]));
    }

    #[test]
    fn a_writer_dying_mid_write_neither_hangs_readers_nor_breaks_the_next_writer() {
        let lock = SeqLock { counter: AtomicU32::new(0), cell: UnsafeCell::new(7u32) };
        lock.write(&1);
        // 遊戲在兩次序號儲存之間崩潰：奇數，且永不完成。
        lock.counter.fetch_add(1, Ordering::Relaxed);
        let started = std::time::Instant::now();
        assert_eq!(lock.read(), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        // 下一個會話寫入：讀取者得到其值，其後寫入亦保持正確。
        lock.write(&2);
        assert_eq!(lock.read(), Some(2));
        lock.write(&3);
        assert_eq!(lock.read(), Some(3));
        assert_eq!(lock.counter.load(Ordering::Relaxed) % 2, 0);
    }

    #[test]
    fn fixed_str_round_trip() {
        let text = FixedStr::<16>::new("XG+");
        assert_eq!(text.as_str(), "XG+");
        assert_eq!(FixedStr::<16>::default().as_str(), "");
    }

    #[test]
    fn fixed_str_truncates_at_char_boundary() {
        // 「ö」是兩字節；4 字節緩衝區載不下「Kröl」（5 字節），不得切開「ö」。
        assert_eq!(FixedStr::<4>::new("Kröl").as_str(), "Krö");
        assert_eq!(FixedStr::<3>::new("Kröl").as_str(), "Kr");
    }

    #[test]
    fn fixed_str_tolerates_invalid_bytes() {
        let mut bytes = [0u8; 8];
        bytes[..4].copy_from_slice(&[b'D', b'A', 0xC3, b'F']);
        assert_eq!(FixedStr::<8>(bytes).as_str(), "DA");
    }

    #[test]
    fn truck_info_through_seqlock() {
        let lock = SeqLock { counter: AtomicU32::new(0), cell: UnsafeCell::new(TruckInfo::default()) };
        let truck = TruckInfo {
            brand_id: FixedStr::new("daf"),
            brand: FixedStr::new("DAF"),
            id: FixedStr::new("vehicle.daf.2021"),
            name: FixedStr::new("XG+"),
            head: [-0.722, 1.696, 0.686],
            axles: 3,
            plate: FixedStr::new("CA 324KD"),
            plate_country: FixedStr::new("italy"),
        };
        lock.write(&truck);
        assert_eq!(lock.read(), Some(truck));
    }

    #[test]
    fn screen_layouts_are_well_formed() {
        let layouts = screen_layouts();
        assert_eq!(layouts[0].id, "generic", "the generic layout must keep the exact frame size");
        for (index, layout) in layouts.iter().enumerate() {
            assert!(layout.gps_scripts.iter().all(|script| script.ends_with(".sii")), "{layout:?}");
            assert!(layouts[..index].iter().all(|other| other.id != layout.id), "duplicate id {}", layout.id);
        }
    }

    #[test]
    fn the_buses_screens_are_known_and_only_theirs() {
        let index = |id: &str| screen_layouts().iter().position(|layout| layout.id == id).expect(id);
        // 每個巴士佈局都是佈局之一（沒有打錯）。
        for id in BUS_SCREEN_IDS {
            assert!(bus_layout(index(id)), "{id}");
        }
        for id in ["generic", "daf-2021", "scania-2025", "scania-2025-advanced", "volvo-fh", TABLET] {
            assert!(!bus_layout(index(id)), "{id}");
        }
        assert!(!bus_layout(screen_layouts().len()));
    }

    #[test]
    fn screen_layouts_are_recognised_by_texture_size() {
        for index in 0..screen_layouts().len() {
            assert_eq!(screen_layout_for_texture(SCREEN_WIDTH, ScreenLayout::texture_height(index)), Some(index));
        }
        let past_last = ScreenLayout::texture_height(screen_layouts().len());
        assert_eq!(screen_layout_for_texture(SCREEN_WIDTH, past_last), None);
        assert_eq!(screen_layout_for_texture(SCREEN_WIDTH, SCREEN_HEIGHT - 1), None);
        assert_eq!(screen_layout_for_texture(SCREEN_WIDTH + 1, SCREEN_HEIGHT), None);
    }

    #[test]
    fn the_stock_screen_is_yestplays_only_in_the_scania_s_and_r() {
        let layout = |id: &str| screen_layouts().iter().position(|layout| layout.id == id).unwrap();
        let generic = layout("generic");
        assert!(screen_supported(generic, "vehicle.scania.s_2016"));
        assert!(screen_supported(generic, "scania.r_2016"));
        assert!(screen_supported(generic, "vehicle.scania.s_2024e"));
        // Actros MP4（及遊戲其他貨車）引用同一原廠螢幕。
        assert!(!screen_supported(generic, "vehicle.mercedes.actros2014"));
        assert!(!screen_supported(generic, "vehicle.volvo.fh16_2012"));
        assert!(!screen_supported(generic, ""));
        // 貨車自家的佈局是它自己的。
        assert!(screen_supported(layout("daf-2021"), "vehicle.daf.2021"));
        assert!(screen_supported(layout("iveco-sway"), "vehicle.iveco.sway"));
        assert!(!screen_supported(screen_layouts().len(), "vehicle.scania.s_2016"));
    }

    #[test]
    fn the_tablet_is_yestplays_in_every_truck() {
        let tablet = tablet_layout();
        // 它最初放置之處（其紋理 1280 x 727，外掛程式憑此認識它）；其後新增的
        // 佈局排在它之後，故它與它之前的佈局保持其紋理尺寸。
        assert_eq!(tablet, 7);
        assert_eq!(screen_layouts()[tablet].id, TABLET);
        assert!(screen_layouts()[tablet].gps_scripts.is_empty());
        for truck in ["vehicle.mercedes.actros2014", "vehicle.volvo.fh16_2012", "scania.s_2016", "vehicle.daf.2021"] {
            assert!(screen_supported(tablet, truck), "{truck}");
        }
        // 以其玻璃的形狀排版（iPad 的）。
        assert_eq!(page_height(tablet), 898);
    }

    #[test]
    fn the_games_toy_gps_is_yestplays_only_on_the_oyuncuyusbis_coaches_gps_parts() {
        let gps = screen_layouts().iter().position(|layout| layout.id == "ob-gps").unwrap();
        assert_eq!(screen_layouts()[gps].gps_scripts, ["ui/dashboard/gps.dlc_toys.sii"]);
        for truck in ["vehicle.setra516hd", "t16shd", "vehicle.setradt531", "vehicle.manlions"] {
            assert!(screen_supported(gps, truck), "{truck}");
            assert!(glass(gps, truck).is_some(), "{truck}");
        }
        // 任何其他有玩具 GPS 的貨車保留遊戲自家的。
        for truck in ["vehicle.daf.2021", "vehicle.scania.s_2016", "vehicle.man.lions_24"] {
            assert!(!screen_supported(gps, truck), "{truck}");
            assert_eq!(glass(gps, truck), None, "{truck}");
        }
        assert_eq!(layout_trucks("ob-gps"), ["setra516hd", "t16shd", "setradt531", "manlions"]);
        assert!(layout_trucks("daf-2021").is_empty());
    }

    #[test]
    fn each_coachs_gps_part_has_the_page_on_its_glass_in_its_shape() {
        let index = |id: &str| screen_layouts().iter().position(|layout| layout.id == id).unwrap();
        let gps = index("ob-gps");
        let place = |left, top, width, rows, height| PagePlace { left, top, width, rows, height };
        // Oyuncuyusbis 平板（Setra S 516 HD/2 與 Travego 的）：兩向皆 2.14%-97.86%，20.12 x 12.21 cm。
        let tablet = place(27, 15, 1226, 690, 744);
        assert_eq!(page_place(gps, "vehicle.setra516hd"), tablet);
        assert_eq!(page_place(gps, "vehicle.t16shd"), tablet);
        // Setra S 531 DT 的 GPS：1.23%-98.77%，17.55 x 10.80 cm。
        assert_eq!(page_place(gps, "vehicle.setradt531"), place(15, 8, 1250, 704, 769));
        // MAN Lion's Coach 中的遊戲攜帶式導航器：橫 0.47%-99.65%、直 0.47%-99.64%，13.14 x 7.32。
        assert_eq!(page_place(gps, "vehicle.manlions"), place(6, 3, 1270, 715, 707));
        for (truck, glass) in COACH_GPS_GLASS_TABLE {
            let placed = page_place(gps, truck);
            // 頁面的形狀是玻璃的，誤差在千分之一內。
            let shape = f64::from(placed.width) / f64::from(placed.height);
            assert!((shape / (glass.width_cm / glass.height_cm) - 1.0).abs() < 0.001, "{truck}");
            // 蓋住整塊玻璃，每邊向外取整，且在畫面幀之內。
            assert!(f64::from(placed.left) <= glass.left * f64::from(SCREEN_WIDTH), "{truck}");
            assert!(f64::from(placed.left + placed.width) >= glass.right * f64::from(SCREEN_WIDTH), "{truck}");
            assert!(f64::from(placed.top) <= glass.top * f64::from(SCREEN_HEIGHT), "{truck}");
            assert!(f64::from(placed.top + placed.rows) >= glass.bottom * f64::from(SCREEN_HEIGHT), "{truck}");
            assert!(placed.left + placed.width <= SCREEN_WIDTH && placed.top + placed.rows <= SCREEN_HEIGHT);
        }
        // 每塊其他螢幕：整個畫面幀，以其頁面高度。
        let daf = index("daf-2021");
        assert_eq!(page_place(daf, "vehicle.daf.2021"), place(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, SCREEN_HEIGHT));
        let generic = index("generic");
        assert_eq!(page_place(generic, "vehicle.scania.s_2016"), place(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, 793));
    }

    #[test]
    fn key_queue_keeps_order_and_drops_when_full() {
        // SAFETY: 鍵佇列只有原子：全零是有效的空佇列。
        let queue: KeyQueue = unsafe { std::mem::zeroed() };
        assert_eq!(queue.pop(), None);
        for key in 0..16 {
            assert!(queue.push(key));
        }
        assert!(!queue.push(99), "full");
        assert_eq!(queue.pop(), Some(0));
        assert!(queue.push(100));
        let rest: Vec<u32> = std::iter::from_fn(|| queue.pop()).collect();
        assert_eq!(rest.first(), Some(&1));
        assert_eq!(rest.last(), Some(&100));
        assert_eq!(rest.len(), 16);
        // 較長的一條載得更多。
        // SAFETY: 鍵佇列只有原子：全零是有效的空佇列。
        let typed: KeyQueue<64> = unsafe { std::mem::zeroed() };
        assert_eq!((0..100).filter(|&key| typed.push(key)).count(), 64);
    }

    #[test]
    fn key_queue_survives_counter_wraparound() {
        // SAFETY: 鍵佇列只有原子：全零是有效的空佇列。
        let queue: KeyQueue = unsafe { std::mem::zeroed() };
        queue.read_cursor.store(u32::MAX - 1, Ordering::Relaxed);
        queue.write_cursor.store(u32::MAX - 1, Ordering::Relaxed);
        for key in 1..=4 {
            assert!(queue.push(key));
        }
        assert_eq!(std::iter::from_fn(|| queue.pop()).collect::<Vec<_>>(), [1, 2, 3, 4]);
    }

    #[test]
    fn two_mappings_share_memory() {
        let a = BridgeMapping::open().unwrap();
        let b = BridgeMapping::open().unwrap();
        a.bridge().host.frame_seq.store(42, Ordering::Release);
        assert_eq!(b.bridge().host.frame_seq.load(Ordering::Acquire), 42);
        assert_eq!(b.bridge().magic.load(Ordering::Acquire), BRIDGE_MAGIC);
    }

    // ---- 補充邊界測試（不引入新字串字面量）----

    #[test]
    fn parking_camera_window_edges() {
        assert!(!parking_camera_shown(0, 0));
        assert!(!parking_camera_shown(0, 10_000));
        assert!(parking_camera_shown(100, 100));
        assert!(parking_camera_shown(100, 100 + PARKING_SHOWN_FRAMES));
        assert!(!parking_camera_shown(100, 100 + PARKING_SHOWN_FRAMES + 1));
        // heartbeat 落後於標記幀（飽和減法）仍算顯示中，與原行為相同。
        assert!(parking_camera_shown(100, 50));
    }

    #[test]
    fn code_lookups_reject_unknown_codes() {
        assert_eq!(TypingState::from_code(0), TypingState::Off);
        assert_eq!(TypingState::from_code(1), TypingState::Typing);
        assert_eq!(TypingState::from_code(2), TypingState::Paused);
        assert_eq!(TypingState::from_code(3), TypingState::Off);
        assert_eq!(TypingState::from_code(u32::MAX), TypingState::Off);
        assert_eq!(TypedKey::from_code(0), None);
        assert_eq!(TypedKey::from_code(0x8000_0000), None);
        assert_eq!(TypedKey::from_code(0x8000_0006), None);
        assert_eq!(RouteAction::from_code(0), None);
        assert_eq!(RouteAction::from_code(5), Some(RouteAction::RemoveStop));
        assert_eq!(RouteAction::from_code(6), None);
        assert_eq!(RouteAnswer::from_code(0), None);
        assert_eq!(RouteAnswer::from_code(-6), None);
        assert_eq!(RouteAnswer::from_code(3), None);
    }

    #[test]
    fn keybind_value_masks_to_sixteen_bits() {
        assert_eq!(keybind_of(keybind_value(0x1_0005, false)), Some((0x0005, false)));
        assert_eq!(keybind_of(1 << 16), None);
        assert_eq!(keybind_of((1 << 16) | 0x31), Some((0x31, true)));
        assert!(Keybind::VolumeUp.holds() && Keybind::VolumeDown.holds());
        assert!(!Keybind::PlayPause.holds());
        assert!(!Keybind::BrightnessDown.holds() && !Keybind::BrightnessUp.holds());
        assert_eq!(Keybind::ALL.len(), KEYBIND_COUNT);
    }

    #[test]
    fn nearby_players_clamps_count() {
        let mut nearby = Nearby::default();
        assert_eq!(nearby.players().len(), 0);
        nearby.count = 3;
        assert_eq!(nearby.players().len(), 3);
        nearby.count = u32::MAX;
        assert_eq!(nearby.players().len(), NEARBY_MAX);
    }
}
