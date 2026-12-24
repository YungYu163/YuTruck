//! 預製件描述檔（`.ppd`）的讀取與查詢。
//!
//! 路口、圓環、公司場地等預製件在地圖上以節點接駁道路；描述檔同時載有它自己的
//! 地圖點圖、標示設施位置的生成點、觸發區角點，以及車輛實際行駛的導航曲線。
//! 本模組把這些表格讀成結構，並提供沿導航曲線找通路（[`Prefab::lanes`]、
//! [`Prefab::path`]）等查詢。座標一律是預製件自身空間內的米，平面取 (x, z)，
//! 高度另以 y 表示。

use std::collections::HashMap;
use std::fmt;

use crate::geometry::hermite;
use crate::reader::{OutOfBounds, Reader};

// ---------------------------------------------------------------------------
// 版本與二進位版面
// ---------------------------------------------------------------------------

/// 目前遊戲版本（1.5x 世代）寫出的描述檔版本。
pub const SUPPORTED_VERSION: u32 = 25;
/// 仍接受的最舊版本：部分地圖模組以舊編輯器製作其公司場地（版本 22）。
/// 較舊的檔案只在其各表格的紀錄大小與本模組讀取的大小吻合時才讀（以檔案
/// 自身的偏移量核對）；已知會隨版本變的只有生成點大小（見下方門檻）。
pub const OLDEST_VERSION: u32 = 22;

/// 生成點自此版本起多一個欄位，紀錄亦隨之變大。
const SPAWN_FIELD_SINCE: u32 = 24;

/// 各表格單筆紀錄的位元組數與欄位偏移，集中一處方便對照版面。
mod layout {
    pub(super) const NODE_REC: usize = 0x68;
    pub(super) const CURVE_REC: usize = 0x84;
    pub(super) const SEMAPHORE_REC: usize = 0x54;
    pub(super) const MAP_POINT_REC: usize = 0x30;
    pub(super) const SPAWN_REC: usize = 0x24;
    pub(super) const SPAWN_REC_OLD: usize = 0x20;
    pub(super) const TRIGGER_REC: usize = 0x30;

    /// 導航曲線內：旗標、起訖位置、起訖旋轉、長度、後繼槽位與其數目、
    /// 號誌編號的偏移。曲線紀錄其餘欄位（名稱、匯入槽位、交通規則等）不讀。
    pub(super) const CURVE_FLAGS: usize = 0x08;
    pub(super) const CURVE_GEOMETRY: usize = 0x10;
    pub(super) const CURVE_NEXT_COUNT: usize = 0x6C;
    pub(super) const CURVE_SEMAPHORE_ID: usize = 0x74;

    /// 號誌紀錄內：編號（導航曲線以此指名它）與設定檔代號的偏移。
    pub(super) const SEMAPHORE_ID: usize = 0x20;
    pub(super) const SEMAPHORE_PROFILE: usize = 0x38;

    /// 節點紀錄內位置與方向的起點（其前是地形點與變體的索引範圍）。
    pub(super) const NODE_BODY: usize = 0x10;
    /// 觸發點紀錄內：動作代號與位置的偏移。
    pub(super) const TRIGGER_ACTION: usize = 4;
    pub(super) const TRIGGER_POSITION: usize = 0x1C;
}

use layout::*;

/// 導航曲線旗標：小型車輛可走、大型車輛可走（多數車道兩者皆可）。
/// 收費站的通道即以此分流：左邊通道只供小型車、靠右只供貨車、最右兩者皆可，
/// 遊戲的導航亦把貨車引向右邊。
const FLAG_SMALL_VEHICLES: u32 = 0x20;
const FLAG_LARGE_VEHICLES: u32 = 0x40;

/// 固定槽位數：節點的進／出車道、曲線的後繼、地圖點的鄰居（空槽填 -1）。
const NODE_CURVE_SLOTS: usize = 8;
const CURVE_NEXT_SLOTS: usize = 4;
const MAP_POINT_NEIGHBOUR_SLOTS: usize = 6;

/// 起點相距不超過此距離（米）的曲線視為同一條車道在該處分岔：
/// 相鄰車道本身相隔一條車道寬，不會這麼近。
const SAME_LANE_GAP: f32 = 1.0;

/// 沿導航曲線取樣時約每隔多少米一個點。
const SAMPLE_STEP: f32 = 4.0;
/// 沿一條曲線取樣的點數上限：取真實最長車道（約 599 米）的四倍，
/// 令損壞的長度值不致產生天文數字的點。
const SAMPLE_CAP: f32 = 4.0 * 600.0 / SAMPLE_STEP;

// ---------------------------------------------------------------------------
// 讀出的資料
// ---------------------------------------------------------------------------

/// 一個預製件的全部內容。
#[derive(Debug)]
pub struct Prefab {
    pub nodes: Vec<PrefabNode>,
    pub map_points: Vec<MapPoint>,
    pub spawn_points: Vec<SpawnPoint>,
    pub triggers: Vec<Trigger>,
    pub curves: Vec<NavCurve>,
    /// 描述檔標誌表紀錄數（路牌／號誌模型放置數）：路口資產分類佐證，
    /// 帶燈路口與讓行路口的標誌組成不同（Yu 2026-12-24 洞見）。
    pub sign_count: u32,
    /// 模型材質含號誌相關路徑（traffic_light／semaphore）：帶燈資產佐證，
    /// 由讀取方掃 model_desc 的 .pmd 材質表填入，只留布林不留清單。
    pub signal_model: bool,
    /// 模型材質路徑樣本（去重後首 12 條）：signal_model 關鍵字
    /// 全假時枚舉實際命名入診斷，由讀取方填入。
    pub material_sample: Vec<String>,
}

/// 穿過預製件的一條單向車道，由 `start` 行至 `end`，出入方向分別沿
/// `start_direction` 與 `end_direction`（皆為預製件自身空間，米）。
#[derive(Clone, Debug, PartialEq)]
pub struct NavCurve {
    pub start: [f32; 2],
    pub end: [f32; 2],
    /// 起訖兩端在預製件自身空間的高度（y，米）：立體路口內有上下兩層車道，
    /// 匝道在兩層之間爬升。
    pub heights: [f32; 2],
    pub start_direction: [f32; 2],
    pub end_direction: [f32; 2],
    /// 起訖兩端的旋轉（四元數 w x y z）：決定曲線切線與路面傾斜。
    pub rotations: [[f32; 4]; 2],
    pub length: f32,
    /// 駛出本車道後可接續的曲線。
    pub next: Vec<usize>,
    /// 貨車可否行駛：收費站通道分小型車與貨車，導航會把貨車留在自己的通道
    /// （見 [`Prefab::lanes`]）。
    pub trucks: bool,
    /// 本車道上號誌的設定檔代號（`tr_sem_prof.*` 去掉前綴後的代號），如有：
    /// 收費亭或邊境閘口的欄杆、平交道的燈號（見 [`Prefab::passes_barrier`]）。
    pub semaphore: Option<u64>,
    /// 本車道號誌紀錄的編號（號誌表內的 id），如有：查其種類
    /// （真燈／相位燈／閘口）時以編號對照設定檔的種類表。
    pub semaphore_id: Option<u32>,
    /// 號誌紀錄首三個字（燈柱本地座標 x、y、z 的浮點位元），如有。
    pub semaphore_words: Option<[u32; 3]>,
}

/// 預製件與外界道路接駁的節點。
#[derive(Clone, Debug)]
pub struct PrefabNode {
    /// 預製件自身空間的位置（x, z，米）。
    pub position: [f32; 2],
    /// 預製件自身空間的高度（y，米）。
    pub height: f32,
    /// 節點處道路的方向（預製件自身空間）：指向預製件內。
    pub direction: [f32; 2],
    /// 該方向的上升分量（其 y）。
    pub rise: f32,
    /// 節點處進出的車道數。
    pub lanes: u32,
    /// 在節點起始（駛入預製件）與在節點結束（駛出預製件）的導航曲線。
    pub curves_in: Vec<usize>,
    pub curves_out: Vec<usize>,
    /// 地形由此擠出的點，按模型變體分組（組內保持模型內的次序；
    /// 預製件不分變體時只有一組）：每點含位置與法線，皆在自身空間。
    pub terrain_points: Vec<Vec<([f32; 3], [f32; 3])>>,
}

/// 預製件自身地圖圖上的一點。
#[derive(Clone, Debug)]
pub struct MapPoint {
    pub position: [f32; 2],
    pub kind: MapPointKind,
    /// 兩方向之間額外的間隔寬度（米），即中央分隔帶。
    pub lane_offset: f32,
    /// 區域點的顏色（0 道路、1 淺、2 深、3 綠，與地圖區域同一編號），
    /// 以及遊戲是否把它畫在道路之上（本地圖不跟從，否則會遮住穿過
    /// 加油站的道路）。
    pub area_color: u8,
    pub area_over_roads: bool,
    /// 屬於預製件的導航圖：預製件另有繪製圖時不畫（內容重複），
    /// 沒有繪製圖時才畫（遊戲的地圖在該情況下亦畫它）。
    pub navigation_only: bool,
    /// 本點所在的預製件節點，如有（其車道數適用於車道數為 `None` 的
    /// [`MapPointKind::Road`]）。
    pub control_node: Option<usize>,
    pub neighbours: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MapPointKind {
    /// 道路點，附其總車道數；`None` 表示取其節點的車道數。
    Road(Option<u32>),
    /// 區域多邊形的角點（停車場、場地、草地）。
    Area,
    /// 標示預製件內某處的點（遊戲的地圖在此放圖示），不連接任何點。
    Marker,
}

/// 標示設施位置的生成點。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpawnPoint {
    /// 預製件自身空間的位置（x, z，米）。
    pub position: [f32; 2],
    pub kind: SpawnKind,
}

/// 生成點標示甚麼，沿用遊戲自身的編號（地圖會顯示的種類逐一命名；
/// 拖車位、公司碼頭之類歸入 `Other`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpawnKind {
    /// 油泵。
    Fuel,
    /// 維修店（維修、升級）。
    Service,
    WeighStation,
    TruckDealer,
    Hotel,
    Parking,
    /// 玩家自己的車庫。
    Garage,
    /// 待售車庫。
    GarageForSale,
    Recruitment,
    Other(u32),
}

/// 觸發區的一個角點：玩家駛入區內時遊戲會作出反應
/// （例如 `hud_parking` 提供休息）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trigger {
    /// 預製件自身空間的位置（x, z，米）。
    pub position: [f32; 2],
    /// 在該處發生的事，代號形式。
    pub action: u64,
    /// 沿區域相鄰的角點（-1 表示無）。
    pub links: [i32; 2],
}

// ---------------------------------------------------------------------------
// 錯誤
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
pub enum PrefabError {
    UnsupportedVersion(u32),
    /// 較舊版本，但其表格的紀錄大小與本模組讀取的不同。
    OtherLayout(u32),
    OutOfBounds(OutOfBounds),
    /// 地圖點指向一個不存在的鄰居。
    BadNeighbour {
        point: usize,
        neighbour: i32,
    },
    /// 車道儲存的長度不可能成立：小於 0 或非有限值。實測遊戲與各模組的
    /// 車道長度皆為大於 0 的有限值（最長約 599 米）；不合者屬損壞，
    /// 曾令車道可達範圍的搜尋無限迴圈。
    BadLength {
        curve: usize,
        length: f32,
    },
    /// 讀取途中遇上故障（見 [`crate::reader::guarded`]）：附其訊息。
    Panicked(String),
}

impl fmt::Display for PrefabError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion(v) => {
                write!(f, "prefab version {v} (only {OLDEST_VERSION} to {SUPPORTED_VERSION} are supported)")
            }
            Self::OtherLayout(v) => write!(f, "prefab version {v} laid out in a way YestPlay doesn't read"),
            Self::OutOfBounds(error) => error.fmt(f),
            Self::BadNeighbour { point, neighbour } => write!(f, "map point {point} has neighbour {neighbour}"),
            Self::BadLength { curve, length } => write!(f, "lane {curve} is {length} m long"),
            Self::Panicked(message) => write!(f, "couldn't be read ({message})"),
        }
    }
}

impl std::error::Error for PrefabError {}

impl From<OutOfBounds> for PrefabError {
    fn from(error: OutOfBounds) -> Self {
        Self::OutOfBounds(error)
    }
}

// ---------------------------------------------------------------------------
// 解析
// ---------------------------------------------------------------------------

/// 讀取一份描述檔；任何故障都以錯誤形式交回，不會令呼叫者崩潰。
pub fn parse(data: &[u8]) -> Result<Prefab, PrefabError> {
    crate::reader::guarded(|| parse_inner(data), PrefabError::Panicked)
}

/// 檔頭：版本、各表格的紀錄數與起始偏移。讀取次序即檔案內的次序，
/// 不讀的計數（標誌、交叉口等）以跳過處理，偏移仍照讀以供版面核對。
struct Header {
    version: u32,
    node_count: u32,
    curve_count: u32,
    semaphore_count: u32,
    spawn_count: u32,
    terrain_point_count: u32,
    terrain_variant_count: u32,
    map_point_count: u32,
    trigger_count: u32,
    node_at: usize,
    curve_at: usize,
    sign_count: u32,
    sign_at: usize,
    semaphore_at: usize,
    spawn_at: usize,
    terrain_point_at: usize,
    terrain_normal_at: usize,
    terrain_variant_at: usize,
    map_point_at: usize,
    trigger_at: usize,
    intersection_at: usize,
}

impl Header {
    /// 本版本生成點紀錄的大小。
    fn spawn_rec(&self) -> usize {
        if self.version < SPAWN_FIELD_SINCE { SPAWN_REC_OLD } else { SPAWN_REC }
    }
}

fn read_header(data: &[u8]) -> Result<Header, PrefabError> {
    let mut r = Reader::new(data);
    let version = r.u32()?;
    if !(OLDEST_VERSION..=SUPPORTED_VERSION).contains(&version) {
        return Err(PrefabError::UnsupportedVersion(version));
    }
    let node_count = r.u32()?;
    let curve_count = r.u32()?;
    let sign_count = r.u32()?; // 標誌計數：路口資產分類佐證
    let semaphore_count = r.u32()?;
    let spawn_count = r.u32()?;
    let terrain_point_count = r.u32()?;
    let terrain_variant_count = r.u32()?;
    let map_point_count = r.u32()?;
    let trigger_count = r.u32()?;
    r.skip(4 * 2)?; // 交叉口計數與另一計數，不讀
    let node_at = r.u32()? as usize;
    let curve_at = r.u32()? as usize;
    let sign_at = r.u32()? as usize;
    let semaphore_at = r.u32()? as usize;
    let spawn_at = r.u32()? as usize;
    let terrain_point_at = r.u32()? as usize;
    let terrain_normal_at = r.u32()? as usize;
    let terrain_variant_at = r.u32()? as usize;
    let map_point_at = r.u32()? as usize;
    let trigger_at = r.u32()? as usize;
    let intersection_at = r.u32()? as usize;
    Ok(Header {
        version,
        node_count,
        curve_count,
        semaphore_count,
        spawn_count,
        terrain_point_count,
        terrain_variant_count,
        map_point_count,
        trigger_count,
        node_at,
        curve_at,
        sign_count,
        sign_at,
        semaphore_at,
        spawn_at,
        terrain_point_at,
        terrain_normal_at,
        terrain_variant_at,
        map_point_at,
        trigger_at,
        intersection_at,
    })
}

/// 較舊版本只在其每個會讀的表格都恰好容納「紀錄數 × 紀錄大小」時才接受：
/// 每張表格延伸至下一張表格的起點，據此核對，大小不符者拒讀而非誤讀。
fn check_older_layout(head: &Header) -> Result<(), PrefabError> {
    if head.version >= SUPPORTED_VERSION {
        return Ok(());
    }
    let tables = [
        (head.node_count, head.node_at, head.curve_at, NODE_REC),
        (head.curve_count, head.curve_at, head.sign_at, CURVE_REC),
        (head.spawn_count, head.spawn_at, head.terrain_point_at, head.spawn_rec()),
        (head.map_point_count, head.map_point_at, head.trigger_at, MAP_POINT_REC),
        (head.trigger_count, head.trigger_at, head.intersection_at, TRIGGER_REC),
    ];
    let mismatched = tables
        .iter()
        .any(|&(count, start, end, size)| end.checked_sub(start) != Some(count as usize * size));
    if mismatched {
        return Err(PrefabError::OtherLayout(head.version));
    }
    Ok(())
}

/// 檔頭聲稱有 `count` 筆、每筆 `size` 位元組時，預留多少容量：
/// 不超過檔案實際容得下的筆數。損壞的計數若照單預留會索取以 GB 計的
/// 記憶體而直接中止程序；封頂後，超出檔案末端的紀錄會在讀取時報錯。
fn reserve_cap(count: u32, data: &[u8], size: usize) -> usize {
    (count as usize).min(data.len() / size)
}

/// 由固定槽位挑出有效的曲線編號（空槽 -1 與越界者丟棄），保持槽位次序。
fn valid_curve_ids(slots: &[i32], curve_count: u32) -> Vec<usize> {
    slots
        .iter()
        .filter(|&&curve| curve >= 0 && (curve as u32) < curve_count)
        .map(|&curve| curve as usize)
        .collect()
}

fn parse_inner(data: &[u8]) -> Result<Prefab, PrefabError> {
    let head = read_header(data)?;
    check_older_layout(&head)?;
    // 各表格的讀取次序固定：錯誤的先後以此為準，不可隨意調動。
    let nodes = read_nodes(data, &head)?;
    let map_points = read_map_points(data, &head)?;
    let spawn_points = read_spawn_points(data, &head)?;
    let triggers = read_triggers(data, &head)?;
    let semaphores = read_semaphores(data, &head)?;
    let curves = read_curves(data, &head, &semaphores)?;
    Ok(Prefab { nodes, map_points, spawn_points, triggers, curves, sign_count: head.sign_count, signal_model: false, material_sample: Vec::new() })
}

/// 地形點表或法線表中的一個三維向量。
fn read_vec3(data: &[u8], table_at: usize, index: usize) -> Result<[f32; 3], OutOfBounds> {
    let mut r = Reader::at(data, table_at + index * 12);
    Ok([r.f32()?, r.f32()?, r.f32()?])
}

/// 一段地形點連同各自的法線。範圍截到地形點表之內：損壞的計數曾令
/// 迴圈對著不存在的點跑上十億次，截斷後在表尾即止。
fn read_terrain_run(
    data: &[u8],
    head: &Header,
    first: usize,
    count: usize,
) -> Result<Vec<([f32; 3], [f32; 3])>, OutOfBounds> {
    let stop = first.saturating_add(count).min(head.terrain_point_count as usize);
    (first..stop)
        .map(|at| Ok((read_vec3(data, head.terrain_point_at, at)?, read_vec3(data, head.terrain_normal_at, at)?)))
        .collect()
}

fn read_nodes(data: &[u8], head: &Header) -> Result<Vec<PrefabNode>, PrefabError> {
    let mut nodes = Vec::with_capacity(reserve_cap(head.node_count, data, NODE_REC));
    for i in 0..head.node_count as usize {
        let rec_at = head.node_at + i * NODE_REC;
        let mut index = Reader::at(data, rec_at);
        let (point_at, point_count) = (index.u32()? as usize, index.u32()? as usize);
        let (variant_at, variant_count) = (index.u32()? as usize, index.u32()? as usize);

        // 有變體時按變體表逐組取點（組的起訖相對本節點的點範圍）；
        // 沒有變體時整段點自成一組。變體數同樣截到變體表之內。
        let mut terrain_points = Vec::new();
        if variant_count > 0 {
            for v in 0..variant_count.min(head.terrain_variant_count as usize) {
                let mut r = Reader::at(data, head.terrain_variant_at + (variant_at + v) * 8);
                let (start, length) = (r.u32()? as usize, r.u32()? as usize);
                terrain_points.push(read_terrain_run(data, head, point_at + start, length)?);
            }
        } else {
            terrain_points.push(read_terrain_run(data, head, point_at, point_count)?);
        }

        let mut r = Reader::at(data, rec_at + NODE_BODY);
        let x = r.f32()?;
        let y = r.f32()?;
        let z = r.f32()?;
        let dx = r.f32()?;
        let rise = r.f32()?;
        let dz = r.f32()?;
        // 進、出兩組車道槽位，逐組逐槽讀。
        let mut slots = [[0i32; NODE_CURVE_SLOTS]; 2];
        for group in slots.iter_mut() {
            for slot in group.iter_mut() {
                *slot = r.i32()?;
            }
        }
        let lanes = slots.iter().flatten().filter(|&&slot| slot != -1).count() as u32;
        nodes.push(PrefabNode {
            position: [x, z],
            height: y,
            direction: [dx, dz],
            rise,
            lanes,
            curves_in: valid_curve_ids(&slots[0], head.curve_count),
            curves_out: valid_curve_ids(&slots[1], head.curve_count),
            terrain_points,
        });
    }
    Ok(nodes)
}

/// 地圖點外觀低四位的車道數編碼（兩方向合計）還原為實際車道數。
fn road_lane_total(code: u8) -> u32 {
    match code {
        0 => 1,
        1 => 2,
        2 => 4,
        3 => 6,
        4 => 8,
        5 => 5,
        6 => 7,
        8 => 3,
        _ => 1,
    }
}

/// 區域點的顏色旗標換算成地圖區域的顏色編號（1 淺、2 深、3 綠）；
/// 無旗標時作淺色。
fn shade_index(flags: u8) -> u8 {
    if flags & 0x02 != 0 {
        1
    } else if flags & 0x04 != 0 {
        2
    } else if flags & 0x08 != 0 {
        3
    } else {
        1
    }
}

/// 外觀高四位編碼的兩方向間隔（米）：編號 1 至 7 對應下表，其餘為零。
fn median_gap(code: u8) -> f32 {
    const GAPS: [f32; 8] = [0.0, 1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 25.0];
    GAPS.get(code as usize).copied().unwrap_or(0.0)
}

fn read_map_points(data: &[u8], head: &Header) -> Result<Vec<MapPoint>, PrefabError> {
    let mut points = Vec::with_capacity(reserve_cap(head.map_point_count, data, MAP_POINT_REC));
    for i in 0..head.map_point_count as usize {
        let mut r = Reader::at(data, head.map_point_at + i * MAP_POINT_REC);
        let flags: [u8; 8] = r.bytes(8)?.try_into().unwrap();
        let (appearance, colour, control, nav) = (flags[1], flags[2], flags[4], flags[5]);
        let x = r.f32()?;
        r.skip(4)?; // 高度不讀
        let z = r.f32()?;
        let mut slots = [0i32; MAP_POINT_NEIGHBOUR_SLOTS];
        for slot in &mut slots {
            *slot = r.i32()?;
        }
        let count = (r.u32()? as usize).min(MAP_POINT_NEIGHBOUR_SLOTS);
        let mut neighbours = Vec::with_capacity(count);
        for &neighbour in &slots[..count] {
            if neighbour < 0 || neighbour as u32 >= head.map_point_count {
                return Err(PrefabError::BadNeighbour { point: i, neighbour });
            }
            neighbours.push(neighbour as usize);
        }
        // 不連接任何點者是標示點，不論其外觀編碼；其餘按低四位分區域與道路，
        // 道路編碼 14 表示車道數取自其節點。
        let kind = if neighbours.is_empty() {
            MapPointKind::Marker
        } else {
            match appearance & 0x0f {
                13 => MapPointKind::Area,
                14 => MapPointKind::Road(None),
                code => MapPointKind::Road(Some(road_lane_total(code))),
            }
        };
        // 所屬節點以單一位元標示：位元位置即節點編號。
        let control_node = (control != 0 && control.is_power_of_two()).then(|| control.trailing_zeros() as usize);
        points.push(MapPoint {
            position: [x, z],
            kind,
            lane_offset: median_gap(appearance >> 4),
            area_color: shade_index(colour),
            area_over_roads: colour & 0x01 != 0,
            navigation_only: nav & 0x02 != 0,
            control_node,
            neighbours,
        });
    }
    Ok(points)
}

/// 生成點的原始編號對應到種類；未命名的編號原樣保留。
fn decode_spawn_kind(raw: u32) -> SpawnKind {
    match raw {
        3 => SpawnKind::Fuel,
        4 => SpawnKind::Service,
        6 => SpawnKind::WeighStation,
        7 => SpawnKind::TruckDealer,
        8 => SpawnKind::Hotel,
        10 => SpawnKind::Parking,
        14 => SpawnKind::Garage,
        15 => SpawnKind::GarageForSale,
        16 => SpawnKind::Recruitment,
        other => SpawnKind::Other(other),
    }
}

fn read_spawn_points(data: &[u8], head: &Header) -> Result<Vec<SpawnPoint>, PrefabError> {
    let rec = head.spawn_rec();
    let mut points = Vec::with_capacity(reserve_cap(head.spawn_count, data, rec));
    for i in 0..head.spawn_count as usize {
        let mut r = Reader::at(data, head.spawn_at + i * rec);
        let x = r.f32()?;
        r.skip(4)?; // 高度不讀
        let z = r.f32()?;
        r.skip(4 * 4)?; // 旋轉不讀
        points.push(SpawnPoint { position: [x, z], kind: decode_spawn_kind(r.u32()?) });
    }
    Ok(points)
}

fn read_triggers(data: &[u8], head: &Header) -> Result<Vec<Trigger>, PrefabError> {
    let mut triggers = Vec::with_capacity(reserve_cap(head.trigger_count, data, TRIGGER_REC));
    for i in 0..head.trigger_count as usize {
        let rec_at = head.trigger_at + i * TRIGGER_REC;
        // 只讀動作、位置與相鄰角點；範圍等其餘欄位不讀。
        let action = Reader::at(data, rec_at + TRIGGER_ACTION).u64()?;
        let mut r = Reader::at(data, rec_at + TRIGGER_POSITION);
        let x = r.f32()?;
        r.skip(4)?; // 高度不讀
        let z = r.f32()?;
        let links = [r.i32()?, r.i32()?];
        triggers.push(Trigger { position: [x, z], action, links });
    }
    Ok(triggers)
}

/// 號誌表：以編號查其設定檔代號。只在表格大小恰與紀錄大小吻合時才讀
/// （表格延伸至生成點表起點）；不吻合時視作沒有號誌。
fn read_semaphores(data: &[u8], head: &Header) -> Result<HashMap<u32, (u64, [u32; 3])>, PrefabError> {
    let mut by_id = HashMap::new();
    let table_fits = head.spawn_at.checked_sub(head.semaphore_at)
        == Some(head.semaphore_count as usize * SEMAPHORE_REC);
    if table_fits {
        for i in 0..head.semaphore_count as usize {
            let rec_at = head.semaphore_at + i * SEMAPHORE_REC;
            let id = Reader::at(data, rec_at + SEMAPHORE_ID).u32()?;
            let profile = Reader::at(data, rec_at + SEMAPHORE_PROFILE).u64()?;
            let mut words = [0u32; 3];
            for (i, word) in words.iter_mut().enumerate() {
                *word = Reader::at(data, rec_at + i * 4).u32()?;
            }
            by_id.insert(id, (profile, words));
        }
    }
    Ok(by_id)
}

/// 旋轉（四元數 w x y z）所指的地面方向：把遊戲的前方 (0, 0, -1) 以它
/// 旋轉，再取地面分量 (x, z) 並正規化；地面分量為零時作正前方。
fn facing_on_ground([w, x, y, z]: [f32; 4]) -> [f32; 2] {
    let (fx, fz) = (-2.0 * (x * z + w * y), -(1.0 - 2.0 * (x * x + y * y)));
    let length = fx.hypot(fz);
    if length > 0.0 { [fx / length, fz / length] } else { [0.0, -1.0] }
}

fn read_curves(
    data: &[u8],
    head: &Header,
    semaphores: &HashMap<u32, (u64, [u32; 3])>,
) -> Result<Vec<NavCurve>, PrefabError> {
    let mut curves = Vec::with_capacity(reserve_cap(head.curve_count, data, CURVE_REC));
    for i in 0..head.curve_count as usize {
        let rec_at = head.curve_at + i * CURVE_REC;
        let flags = Reader::at(data, rec_at + CURVE_FLAGS).u32()?;
        // 大型車輛旗標立起、或兩種旗標皆無（不分車種）時，貨車可走。
        let trucks = flags & FLAG_LARGE_VEHICLES != 0
            || flags & (FLAG_SMALL_VEHICLES | FLAG_LARGE_VEHICLES) == 0;

        let mut r = Reader::at(data, rec_at + CURVE_GEOMETRY);
        // 一個端點：平面位置連同其高度，依 x、y、z 次序讀。
        let mut endpoint = || -> Result<([f32; 2], f32), OutOfBounds> {
            let (x, y) = (r.f32()?, r.f32()?);
            Ok(([x, r.f32()?], y))
        };
        let ((start, start_height), (end, end_height)) = (endpoint()?, endpoint()?);
        let mut rotation = || -> Result<[f32; 4], OutOfBounds> { Ok([r.f32()?, r.f32()?, r.f32()?, r.f32()?]) };
        let rotations = [rotation()?, rotation()?];
        let (start_direction, end_direction) = (facing_on_ground(rotations[0]), facing_on_ground(rotations[1]));

        let length = r.f32()?;
        if !(length.is_finite() && length >= 0.0) {
            return Err(PrefabError::BadLength { curve: i, length });
        }
        let mut slots = [0i32; CURVE_NEXT_SLOTS];
        for slot in &mut slots {
            *slot = r.i32()?;
        }
        let count = (Reader::at(data, rec_at + CURVE_NEXT_COUNT).u32()? as usize).min(CURVE_NEXT_SLOTS);
        let next = valid_curve_ids(&slots[..count], head.curve_count);

        let named = Reader::at(data, rec_at + CURVE_SEMAPHORE_ID).i32()?;
        let semaphore_id = u32::try_from(named).ok().filter(|id| semaphores.contains_key(id));
        let (semaphore, semaphore_words) = match semaphore_id.and_then(|id| semaphores.get(&id)) {
            Some(&(profile, words)) => (Some(profile), Some(words)),
            None => (None, None),
        };

        curves.push(NavCurve {
            start,
            end,
            heights: [start_height, end_height],
            start_direction,
            end_direction,
            rotations,
            length,
            next,
            trucks,
            semaphore,
            semaphore_id,
            semaphore_words,
        });
    }
    Ok(curves)
}

// ---------------------------------------------------------------------------
// 沿車道找路
// ---------------------------------------------------------------------------

impl Prefab {
    /// 貨車由節點 `from` 穿過預製件到節點 `to` 所走的車道鏈與其長度（米）：
    /// 沿單向導航曲線的最短鏈，先只用貨車可走的車道（收費站用貨車通道，
    /// 不走小型車直行的通道），無路時才放寬至任何車道。無路可達時為 `None`。
    ///
    /// 另有替代路線時不經地磅（見 [`Prefab::scales`]）：地磅只偶爾召入貨車，
    /// 玩家屆時自行駛離路線進入；把地磅車道當必經之路會令路線繞錯。
    pub fn lanes(&self, from: usize, to: usize) -> Option<(Vec<usize>, f32)> {
        let starts = &self.nodes.get(from)?.curves_in;
        let scales = self.scales();
        // 先避開地磅找路：貨車車道優先，其次任何車道。
        let avoiding_scales =
            || self.shortest_chain(starts, to, true, &scales).or_else(|| self.shortest_chain(starts, to, false, &scales));
        if scales.is_empty() {
            return avoiding_scales();
        }
        // 避不開時（例如地磅站自身的通路）才容許經過地磅，同樣貨車優先。
        avoiding_scales()
            .or_else(|| self.shortest_chain(starts, to, true, &[]))
            .or_else(|| self.shortest_chain(starts, to, false, &[]))
    }

    /// 貨車由節點 `from` 到 `to` 的走法（[`Prefab::lanes`]）是否並非最短：
    /// 只供小型車的車道更短時為真（收費站小型車直行、貨車靠右）。
    pub fn trucks_kept_apart(&self, from: usize, to: usize) -> bool {
        let Some(starts) = self.nodes.get(from).map(|node| &node.curves_in) else { return false };
        match (self.lanes(from, to), self.shortest_chain(starts, to, false, &[])) {
            (Some((trucks, _)), Some((any, _))) => trucks != any,
            _ => false,
        }
    }

    /// 地磅所在的車道：每個地磅生成點都落在某條車道上（相距僅厘米計），
    /// 取離它最近的一條。
    pub fn scales(&self) -> Vec<usize> {
        self.spawn_points
            .iter()
            .filter(|point| point.kind == SpawnKind::WeighStation)
            .filter_map(|point| {
                // 生成點到一條車道的距離：沿曲線取樣，量到每段折線的最短距離。
                let gap_to = |curve: &NavCurve| {
                    let steps = (curve.length / SAMPLE_STEP).ceil().clamp(1.0, SAMPLE_CAP) as usize;
                    let sampled: Vec<[f32; 2]> = curve.points(steps).into_iter().map(|(at, _)| at).collect();
                    sampled
                        .windows(2)
                        .map(|pair| point_segment_gap(point.position, pair[0], pair[1]))
                        .fold(f32::MAX, f32::min)
                };
                (0..self.curves.len()).min_by(|&a, &b| gap_to(&self.curves[a]).total_cmp(&gap_to(&self.curves[b])))
            })
            .collect()
    }

    /// 車道鏈 `chain` 是否經過欄杆：鏈上任一車道的號誌設定檔屬於
    /// `barriers`（收費亭、邊境閘口的欄杆，見
    /// [`crate::world::Definitions::barriers`]）。
    pub fn passes_barrier(&self, chain: &[usize], barriers: &std::collections::HashSet<u64>) -> bool {
        chain.iter().filter_map(|&curve| self.curves.get(curve)?.semaphore).any(|profile| barriers.contains(&profile))
    }

    /// 由節點 `from` 到 `to` 的道路所含車道：自 `from` 每條駛入車道出發，
    /// 取其往 `to` 的最短鏈並合併。在同一處分岔的曲線只算一條車道，
    /// 以免分岔後的支路被當成另一條道路重複計入。
    pub fn road(&self, from: usize, to: usize) -> Vec<usize> {
        // 先把駛入曲線按起點歸組：起點夠近者同組，組序與組內次序
        // 皆跟隨節點的曲線清單。
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for &curve in self.nodes.get(from).map_or(&[][..], |node| &node.curves_in) {
            let joins = |group: &&mut Vec<usize>| {
                let (a, b) = (self.curves[group[0]].start, self.curves[curve].start);
                (a[0] - b[0]).hypot(a[1] - b[1]) < SAME_LANE_GAP
            };
            match groups.iter_mut().find(joins) {
                Some(group) => group.push(curve),
                None => groups.push(vec![curve]),
            }
        }
        groups.iter().filter_map(|group| self.shortest_chain(group, to, false, &[])).flat_map(|(chain, _)| chain).collect()
    }
}

impl Prefab {
    /// 由節點 `from` 到 `to` 的通路（[`Prefab::lanes`]）化為預製件自身空間
    /// 的點列：每條曲線以其兩端與方向的道路曲線描繪。
    pub fn path(&self, from: usize, to: usize) -> Option<Vec<[f32; 2]>> {
        let (chain, _) = self.lanes(from, to)?;
        let mut points = vec![self.curves[chain[0]].start];
        for &curve in &chain {
            let curve = &self.curves[curve];
            let chord = (curve.end[0] - curve.start[0]).hypot(curve.end[1] - curve.start[1]);
            let segments = ((curve.length.max(chord) / SAMPLE_STEP).ceil() as usize).clamp(1, 64);
            points.extend((1..=segments).map(|i| {
                let s = i as f32 / segments as f32;
                hermite(curve.start, curve.start_direction, curve.end, curve.end_direction, chord, s)
            }));
        }
        Some(points)
    }

    /// 車道是否繞成一圈：圓環的車道會，普通路口的只由一端通往另一端。
    pub fn has_ring(&self) -> bool {
        // 深度優先走訪：沿一條曲線走下去時再遇上尚在途中的曲線，即成環。
        #[derive(Clone, Copy, PartialEq)]
        enum Visit {
            Fresh,
            OnStack,
            Finished,
        }
        let mut state = vec![Visit::Fresh; self.curves.len()];
        for first in 0..self.curves.len() {
            if state[first] != Visit::Fresh {
                continue;
            }
            // 棧上每項是曲線編號與下一個待看的後繼位置。
            let mut stack = vec![(first, 0)];
            state[first] = Visit::OnStack;
            while let Some(&mut (curve, ref mut next_at)) = stack.last_mut() {
                match self.curves[curve].next.get(*next_at).copied() {
                    Some(onward) => {
                        *next_at += 1;
                        match state.get(onward).copied() {
                            Some(Visit::OnStack) => return true,
                            Some(Visit::Fresh) => {
                                state[onward] = Visit::OnStack;
                                stack.push((onward, 0));
                            }
                            _ => {}
                        }
                    }
                    None => {
                        state[curve] = Visit::Finished;
                        stack.pop();
                    }
                }
            }
        }
        false
    }

    /// 由 `starts` 其中一條曲線出發、抵達節點 `to` 的最短曲線鏈
    /// （見 [`Prefab::lanes`]）：`trucks` 為真時只用貨車可走的車道，
    /// 且永不踏上 `avoid` 內的車道。回傳鏈與其總長。
    fn shortest_chain(&self, starts: &[usize], to: usize, trucks: bool, avoid: &[usize]) -> Option<(Vec<usize>, f32)> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        let destination = self.nodes.get(to)?;
        let usable = |curve: usize| (!trucks || self.curves[curve].trucks) && !avoid.contains(&curve);
        // 以曲線為節點跑 Dijkstra：每條曲線記錄抵達其末端的最短總長
        // 與前一條曲線；優先佇列按總長由小至大取出。
        let mut best: Vec<Option<(f32, Option<usize>)>> = vec![None; self.curves.len()];
        let mut queue = BinaryHeap::new();
        for &curve in starts.iter().filter(|&&curve| usable(curve)) {
            let length = self.curves[curve].length;
            if best[curve].is_none_or(|(known, _)| length < known) {
                best[curve] = Some((length, None));
                queue.push(Reverse((length.to_bits(), curve)));
            }
        }
        let mut arrived = None;
        while let Some(Reverse((bits, curve))) = queue.pop() {
            // 長度永不為負，其位元次序與數值次序一致，故可直接以位元排序。
            let length = f32::from_bits(bits);
            if best[curve].is_some_and(|(known, _)| length > known) {
                continue; // 佇列中較舊、較長的紀錄，略過。
            }
            if destination.curves_out.contains(&curve) {
                arrived = Some((curve, length));
                break;
            }
            for &next in self.curves[curve].next.iter().filter(|&&next| usable(next)) {
                let total = length + self.curves[next].length;
                if best[next].is_none_or(|(known, _)| total < known) {
                    best[next] = Some((total, Some(curve)));
                    queue.push(Reverse((total.to_bits(), next)));
                }
            }
        }
        // 由抵達的曲線沿前驅逐條倒推回起點，再反轉成行駛次序。
        let (last, length) = arrived?;
        let mut chain = vec![last];
        while let Some((_, Some(before))) = best[*chain.last()?] {
            chain.push(before);
        }
        chain.reverse();
        Some((chain, length))
    }
}

impl NavCurve {
    /// 沿曲線均勻取 `steps` + 1 個點，由起點至終點，每點附其高度
    /// （高度由起點至終點均勻爬升）。
    pub fn points(&self, steps: usize) -> Vec<([f32; 2], f32)> {
        let steps = steps.max(1);
        (0..=steps)
            .map(|step| {
                let s = step as f32 / steps as f32;
                let at = hermite(self.start, self.start_direction, self.end, self.end_direction, self.length, s);
                (at, self.heights[0] + (self.heights[1] - self.heights[0]) * s)
            })
            .collect()
    }
}

/// 點到線段 `a`–`b` 的最短距離。
fn point_segment_gap(point: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dz * dz;
    // 把點投影到線段所在直線，參數截在線段範圍內；退化線段取其端點。
    let t =
        if length > 0.0 { (((point[0] - a[0]) * dx + (point[1] - a[1]) * dz) / length).clamp(0.0, 1.0) } else { 0.0 };
    (a[0] + dx * t - point[0]).hypot(a[1] + dz * t - point[1])
}

// ---------------------------------------------------------------------------
// 測試
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huge_counts_error_instead_of_reserving_gigabytes() {
        // 檔頭聲稱各表格有四十億筆、檔案卻只有數個位元組：不得預留
        // 以 GB 計的記憶體，讀到檔案末端之外即報錯。
        let mut data = SUPPORTED_VERSION.to_le_bytes().to_vec();
        data.extend([u32::MAX.to_le_bytes(); 20].concat());
        assert!(parse(&data).is_err());
        assert_eq!(reserve_cap(u32::MAX, &data, NODE_REC), data.len() / NODE_REC);
        assert_eq!(reserve_cap(2, &[0; 1000], NODE_REC), 2);
    }

    /// 一份只有一個加油站生成點的描述檔：版本 `version`、生成點紀錄
    /// 大小 `size`，其餘表格皆空。
    fn one_spawn_point(version: u32, size: usize) -> Vec<u8> {
        const HEADER: u32 = 0x60;
        let mut data = version.to_le_bytes().to_vec();
        for count in [0u32, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0] {
            data.extend(count.to_le_bytes());
        }
        let after = HEADER + size as u32;
        // 節點、曲線、標誌、號誌與生成點表皆由檔頭末端開始，其餘在其後。
        for offset in [HEADER, HEADER, HEADER, HEADER, HEADER, after, after, after, after, after, after, after] {
            data.extend(offset.to_le_bytes());
        }
        let mut point = vec![0u8; size];
        point[0x1C..0x20].copy_from_slice(&3u32.to_le_bytes()); // 位置與旋轉之後是種類
        data.extend(point);
        data
    }

    /// 一份只有一條長度為 `length` 的車道的描述檔，其餘表格皆空。
    fn one_lane(length: f32) -> Vec<u8> {
        const HEADER: u32 = 0x60;
        let mut data = SUPPORTED_VERSION.to_le_bytes().to_vec();
        for count in [0u32, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0] {
            data.extend(count.to_le_bytes());
        }
        let after = HEADER + CURVE_REC as u32;
        for offset in [HEADER, HEADER, after, after, after, after, after, after, after, after, after, after] {
            data.extend(offset.to_le_bytes());
        }
        let mut lane = vec![0u8; CURVE_REC];
        lane[0x48..0x4C].copy_from_slice(&length.to_le_bytes());
        data.extend(lane);
        data
    }

    /// 長度不可能成立的車道（小於 0、非有限）屬損壞描述檔，拒讀：
    /// 它曾令車道可達範圍的搜尋無限迴圈。0 與真實長度照常讀。
    #[test]
    fn impossible_lane_lengths_are_refused() {
        for length in [0.0, 12.5, 599.0] {
            assert_eq!(parse(&one_lane(length)).unwrap().curves[0].length, length);
        }
        for length in [-0.5, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let error = parse(&one_lane(length)).unwrap_err();
            assert!(matches!(error, PrefabError::BadLength { curve: 0, .. }), "{length}: {error:?}");
        }
    }

    #[test]
    fn older_descriptors_read_only_when_layout_matches() {
        // 版本 24 前生成點紀錄為 0x20 位元組，24 起為 0x24。
        for (version, size) in [(22, 0x20), (23, 0x20), (24, 0x24), (SUPPORTED_VERSION, 0x24)] {
            let prefab = parse(&one_spawn_point(version, size)).unwrap();
            assert_eq!(prefab.spawn_points[0].kind, SpawnKind::Fuel, "{version}");
        }
        // 較舊版本而表格紀錄大小不符者：拒讀，不誤讀。
        assert_eq!(parse(&one_spawn_point(22, 0x24)).unwrap_err(), PrefabError::OtherLayout(22));
        assert_eq!(parse(&one_spawn_point(21, 0x20)).unwrap_err(), PrefabError::UnsupportedVersion(21));
    }

    fn node(curves_in: Vec<usize>, curves_out: Vec<usize>) -> PrefabNode {
        PrefabNode {
            height: 0.0,
            position: [0.0, 0.0],
            direction: [0.0, -1.0],
            rise: 0.0,
            lanes: 2,
            curves_in,
            curves_out,
            terrain_points: Vec::new(),
        }
    }

    fn curve(start: [f32; 2], end: [f32; 2], next: Vec<usize>) -> NavCurve {
        let length = (end[0] - start[0]).hypot(end[1] - start[1]);
        let direction = [(end[0] - start[0]) / length, (end[1] - start[1]) / length];
        NavCurve {
            heights: [0.0, 0.0],
            start,
            end,
            start_direction: direction,
            end_direction: direction,
            rotations: [[1.0, 0.0, 0.0, 0.0]; 2],
            length,
            next,
            trucks: true,
            semaphore: None,
            semaphore_id: None,
            semaphore_words: None,
        }
    }

    #[test]
    fn truck_uses_its_own_booth_not_the_cars_lane() {
        // 收費站由節點 0（z 50）至節點 1（z -50）：直行是小型車通道（x 0），
        // 靠右較長的路經貨車通道（x 10）。
        let cars = || NavCurve { trucks: false, ..curve([0.0, 50.0], [0.0, -50.0], vec![]) };
        let prefab = |curves: Vec<NavCurve>, nodes| Prefab {
            nodes,
            map_points: Vec::new(),
            spawn_points: Vec::new(),
            triggers: Vec::new(),
            curves, sign_count: 0, signal_model: false, material_sample: Vec::new() };
        let plaza = prefab(
            vec![
                cars(),                                      // 0：小型車通道
                curve([0.0, 50.0], [10.0, 20.0], vec![2]),   // 1：靠右
                curve([10.0, 20.0], [10.0, -20.0], vec![3]), // 2：貨車通道
                curve([10.0, -20.0], [0.0, -50.0], vec![]),  // 3：回正
            ],
            vec![node(vec![0, 1], vec![]), node(vec![], vec![0, 3])],
        );
        assert_eq!(plaza.lanes(0, 1).map(|(chain, _)| chain), Some(vec![1, 2, 3]));
        assert!(plaza.trucks_kept_apart(0, 1));
        // 只有小型車可走的路仍是路，當它是唯一一條時。
        let only_cars = prefab(vec![cars()], vec![node(vec![0], vec![]), node(vec![], vec![0])]);
        assert_eq!(only_cars.lanes(0, 1).map(|(chain, _)| chain), Some(vec![0]));
        assert!(!only_cars.trucks_kept_apart(0, 1));
    }

    #[test]
    fn truck_bypasses_the_scale_when_another_way_exists() {
        // 收費站的貨車車道（x 20）上有地磅；直行通道只供小型車。
        let cars = || NavCurve { trucks: false, ..curve([0.0, 50.0], [0.0, -50.0], vec![]) };
        let scale = SpawnPoint { position: [20.0, 0.0], kind: SpawnKind::WeighStation };
        let plaza = |spawn_points: Vec<SpawnPoint>| Prefab {
            nodes: vec![node(vec![0, 1], vec![]), node(vec![], vec![0, 3])],
            map_points: Vec::new(),
            spawn_points,
            triggers: Vec::new(),
            curves: vec![
                cars(),                                      // 0：通道
                curve([0.0, 50.0], [20.0, 20.0], vec![2]),   // 1：出到貨車車道
                curve([20.0, 20.0], [20.0, -20.0], vec![3]), // 2：過地磅
                curve([20.0, -20.0], [0.0, -50.0], vec![]),  // 3：回正
            ], sign_count: 0, signal_model: false, material_sample: Vec::new() };
        let weighed = plaza(vec![scale]);
        assert_eq!(weighed.scales(), [2]);
        assert_eq!(weighed.lanes(0, 1).map(|(chain, _)| chain), Some(vec![0]));
        assert!(!weighed.trucks_kept_apart(0, 1));
        // 沒有地磅時走貨車車道，與原來一樣。
        assert_eq!(plaza(Vec::new()).lanes(0, 1).map(|(chain, _)| chain), Some(vec![1, 2, 3]));
        // 無其他路時照過地磅（地磅站自身的通路）。
        let mut only = plaza(vec![scale]);
        only.nodes = vec![node(vec![1], vec![]), node(vec![], vec![3])];
        assert_eq!(only.lanes(0, 1).map(|(chain, _)| chain), Some(vec![1, 2, 3]));
    }

    #[test]
    fn road_collects_its_lanes_without_the_detour() {
        // 節點 0 至 1 有兩條車道，第二條有支路繞油泵再接回。
        let prefab = Prefab {
            nodes: vec![node(vec![0, 1], vec![]), node(vec![], vec![0, 2, 4])],
            map_points: Vec::new(),
            spawn_points: Vec::new(),
            triggers: Vec::new(),
            curves: vec![
                curve([0.0, 0.0], [0.0, 100.0], vec![]),
                curve([4.0, 0.0], [4.0, 40.0], vec![2, 3]),
                curve([4.0, 40.0], [4.0, 100.0], vec![]),
                curve([4.0, 40.0], [30.0, 60.0], vec![4]),
                curve([30.0, 60.0], [4.0, 100.0], vec![]),
            ], sign_count: 0, signal_model: false, material_sample: Vec::new() };
        assert_eq!(prefab.road(0, 1), [0, 1, 2]);
        assert_eq!(prefab.road(1, 0), [0usize; 0]);
        // 在節點處即分岔的車道只算一條駛入：其後繞油泵的路不是第二條道路。
        let parting = Prefab {
            nodes: vec![node(vec![0, 1], vec![]), node(vec![], vec![0, 2])],
            map_points: Vec::new(),
            spawn_points: Vec::new(),
            triggers: Vec::new(),
            curves: vec![
                curve([0.0, 0.0], [0.0, 100.0], vec![]),
                curve([0.0, 0.0], [30.0, 50.0], vec![2]),
                curve([30.0, 50.0], [0.0, 100.0], vec![]),
            ], sign_count: 0, signal_model: false, material_sample: Vec::new() };
        assert_eq!(parting.road(0, 1), [0]);
    }

    #[test]
    fn path_follows_the_ring_one_way_round() {
        // 圓環車道單向繞行（0 → 1 → 2 → 3 → 0），由節點 0 進入、在「入口之後」
        // 的節點 1 離開：要繞環四分之三圈，不能逆行抄近。
        let ring = [[0.0, 10.0], [10.0, 0.0], [0.0, -10.0], [-10.0, 0.0]];
        let curves = vec![
            curve([0.0, 30.0], ring[0], vec![1]), // 0：由節點 0 駛入
            curve(ring[0], ring[1], vec![2]),
            curve(ring[1], ring[2], vec![3]),
            curve(ring[2], ring[3], vec![4, 6]),
            curve(ring[3], ring[0], vec![1, 5]),
            curve(ring[0], [0.0, 30.0], vec![]),  // 5：在節點 0 駛出
            curve(ring[3], [-30.0, 0.0], vec![]), // 6：在節點 1 駛出
        ];
        let prefab = Prefab {
            nodes: vec![node(vec![0], vec![5]), node(vec![], vec![6])],
            map_points: Vec::new(),
            spawn_points: Vec::new(),
            triggers: Vec::new(),
            curves, sign_count: 0, signal_model: false, material_sample: Vec::new() };
        let path = prefab.path(0, 1).expect("應有通路");
        assert_eq!(path.first(), Some(&[0.0, 30.0]));
        assert_eq!(path.last(), Some(&[-30.0, 0.0]));
        // 繞經環上其餘三個角。
        for corner in [ring[1], ring[2], ring[3]] {
            assert!(path.iter().any(|p| (p[0] - corner[0]).hypot(p[1] - corner[1]) < 0.01), "{corner:?}");
        }
        // 終點處沒有車道駛回預製件。
        assert_eq!(prefab.path(1, 0), None);
    }

    #[test]
    fn rotation_becomes_the_direction_it_faces() {
        let half = std::f32::consts::FRAC_1_SQRT_2;
        // 繞垂直軸左轉四分之一圈：面向 -x。
        let [x, z] = facing_on_ground([half, 0.0, half, 0.0]);
        assert!((x + 1.0).abs() < 1e-6 && z.abs() < 1e-6);
        // 未旋轉：遊戲的前方 -z。
        assert_eq!(facing_on_ground([1.0, 0.0, 0.0, 0.0]), [0.0, -1.0]);
    }

    // ---- 以下為重寫時補的邊界測試 ----

    #[test]
    fn error_messages_stay_word_for_word() {
        assert_eq!(
            PrefabError::UnsupportedVersion(21).to_string(),
            "prefab version 21 (only 22 to 25 are supported)"
        );
        assert_eq!(
            PrefabError::OtherLayout(22).to_string(),
            "prefab version 22 laid out in a way YestPlay doesn't read"
        );
        assert_eq!(
            PrefabError::BadNeighbour { point: 3, neighbour: -2 }.to_string(),
            "map point 3 has neighbour -2"
        );
        assert_eq!(PrefabError::BadLength { curve: 1, length: -0.5 }.to_string(), "lane 1 is -0.5 m long");
        assert_eq!(PrefabError::Panicked("boom".to_owned()).to_string(), "couldn't be read (boom)");
    }

    #[test]
    fn degenerate_rotation_faces_forward() {
        // 全零四元數的地面分量為零：作正前方，不產生 NaN。
        assert_eq!(facing_on_ground([0.0, 0.0, 0.0, 0.0]), [0.0, -1.0]);
    }

    #[test]
    fn map_point_code_tables_cover_their_edges() {
        assert_eq!(road_lane_total(7), 1);
        assert_eq!(road_lane_total(15), 1);
        assert_eq!(median_gap(0), 0.0);
        assert_eq!(median_gap(7), 25.0);
        assert_eq!(median_gap(15), 0.0);
        assert_eq!(shade_index(0), 1);
        assert_eq!(shade_index(0x02 | 0x04), 1);
        assert_eq!(shade_index(0x04 | 0x08), 2);
        assert_eq!(shade_index(0x08), 3);
    }

    #[test]
    fn ring_detection_and_barrier_lookup() {
        let empty = Prefab {
            nodes: Vec::new(),
            map_points: Vec::new(),
            spawn_points: Vec::new(),
            triggers: Vec::new(),
            curves: Vec::new(), sign_count: 0, signal_model: false, material_sample: Vec::new() };
        assert!(!empty.has_ring());
        let mut gated = curve([0.0, 0.0], [10.0, 0.0], vec![0]);
        gated.semaphore = Some(7);
        let prefab = Prefab { curves: vec![gated], ..empty };
        assert!(prefab.has_ring());
        let barriers: std::collections::HashSet<u64> = [7].into_iter().collect();
        assert!(prefab.passes_barrier(&[0], &barriers));
        assert!(!prefab.passes_barrier(&[9], &barriers));
        assert!(!prefab.passes_barrier(&[], &barriers));
    }

    #[test]
    fn curve_points_clamp_zero_steps_and_climb_evenly() {
        let mut climbing = curve([0.0, 0.0], [10.0, 0.0], vec![]);
        climbing.heights = [2.0, 6.0];
        let sampled = climbing.points(0);
        assert_eq!(sampled.len(), 2);
        assert_eq!(sampled[0].1, 2.0);
        assert_eq!(sampled[1].1, 6.0);
        let quartered = climbing.points(4);
        assert_eq!(quartered.len(), 5);
        assert_eq!(quartered[2].1, 4.0);
    }
}
