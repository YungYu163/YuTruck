//! 地圖分區檔的讀取：`map/<地圖>/sec±XXXX±ZZZZ.base` 與同名的 `.aux`。
//!
//! 世界被切成一格一格的分區，每格一對檔案，排布相同：`.base` 放道路、預製件、
//! 地圖區域、城市等項目，`.aux` 放地形、模型與其他景物，兩者都附帶項目所掛的
//! 節點。本模組解讀地圖畫面需要的項目，其餘項目只量度長度、整段跳過。
//!
//! 版本政策：現行格式（[`SUPPORTED_VERSION`]）固然要讀，地圖模組仍在散布的
//! 較舊格式也要讀（下限 [`OLDEST_VERSION`]；例如 ProMods 2.84 的地圖是 901）。
//! 每個項目的長度都隨版本而變，範圍以外的版本一律拒絕，不冒險誤讀；範圍之內
//! 則按各次格式變更的生效版本逐項判斷（變更清單見下方各版本常數的說明）。
//! 若用錯排布讀取，讀完的位置不會落在檔尾，整份檔案會以
//! [`SectorError::TrailingBytes`] 拒絕。實地見過的版本有 895、898、901、903、
//! 907（另有 880 的空分區）；896、897、899、900、902、904 至 906 未在手邊的
//! 地圖出現，只能按變更紀錄推斷排布。比下限更舊的分區只接受空的——那是地圖
//! 模組用來遮蔽原版地圖某一格的佔位檔（自 880 起出現）；空分區的排布歷來相同，
//! 唯獨可見區域子項目的計數自 891 起才有。

use std::fmt;

use crate::reader::{OutOfBounds, Reader};
use crate::terrain::{GridError, QuadGrid, read_quad_grid};

/// 目前支援的分區格式版本，即 ETS2／ATS 1.5x 於 2026 年的版本；
/// 寫在每份分區檔的頭四個位元組。
pub const SUPPORTED_VERSION: u32 = 907;
/// 願意讀取的最舊分區格式：以舊編輯器製作、遊戲仍能載入的地圖模組。
/// 895 的排布與 898 相同（曾以某地圖模組的四個分區、共 7,600 個項目逐一
/// 讀到檔尾驗證，道路外觀與城市皆有定義）。
pub const OLDEST_VERSION: u32 = 895;

/// 自此版本起，公司的停車位是單一份清單（每筆為節點加旗標）；
/// 之前是六份各自帶計數的節點清單。
const VER_COMPANY_SINGLE_SPOT_LIST: u32 = 900;
/// 舊格式中公司停車位清單的份數。
const LEGACY_COMPANY_SPOT_LISTS: usize = 6;
/// 自此版本起，公司項目的欄位改用今日的次序，地形項目的固定欄位亦變長。
const VER_FIELD_REORDER: u32 = 903;
/// [`VER_FIELD_REORDER`] 之前，地形項目在植被球體之前的固定欄位長度
/// （自可視距離起算；今日為 0xEE）。
const LEGACY_TERRAIN_FIXED_BYTES: usize = 0xEA;
/// 自此版本起，路邊項目帶有告示牌覆寫資料。
const VER_BOARD_OVERRIDES: u32 = 906;
/// 自此版本起，曲線項目帶有子曲線清單；之前是固定 0x6C 位元組加高度偏移。
const VER_SUB_CURVES: u32 = 907;
/// 自此版本起，分區檔尾列出可見區域的子項目。
const VER_VISIBILITY_CHILDREN: u32 = 891;
/// 自此版本起，環境區域在節點之前多出十六位元組（兩個 token，原版地圖皆為零）；
/// 之前全長二十位元組。此長度是量度實檔得出的：900 的 `.aux` 只在二十位元組
/// 時讀得通，901 至 907 的只在三十六位元組時讀得通。
const VER_ENVIRONMENT_TOKENS: u32 = 901;

/// 項目自身欄位的起點：類型、uid 與包圍盒之後。
const ITEM_HEAD_BYTES: usize = 0x34;
/// 一筆節點記錄的長度。
const NODE_BYTES: usize = 0x38;
/// 地形、貝茲曲面、道路與預製件共用的植被球體記錄長度。
pub(crate) const VEGETATION_SPHERE_SIZE: usize = 0x14;
/// 地形或道路一側的植被設定長度：名稱、密度、距離、比例、起、訖。
pub(crate) const ROAD_VEGETATION_SIZE: usize = 8 + 2 + 1 + 1 + 2 + 2;

/// 讀取分區時可能遇到的錯誤。帶 `offset` 的變體指出出問題的項目在檔案中的位置。
#[derive(Debug, PartialEq)]
pub enum SectorError {
    UnsupportedVersion(u32),
    /// 不認識的項目類型：不知道它的長度，後面的內容無從定位。
    UnknownItemType {
        item_type: u32,
        offset: usize,
    },
    OutOfBounds(OutOfBounds),
    /// `.data` 中有一筆條目屬於 `.base` 裡不存在的項目，長度無從得知。
    UnknownDataOwner {
        uid: u64,
        offset: usize,
    },
    /// 全部讀完但檔案還有剩餘：某個項目的長度判斷有誤。
    TrailingBytes {
        read: usize,
        len: usize,
    },
    /// 地形網格不成立（四邊形數目不等於行列乘積），出自 `offset` 處的項目。
    Grid {
        error: GridError,
        offset: usize,
    },
    /// 複合項目巢狀超過 [`MAX_COMPOUND_DEPTH`] 層，出自 `offset` 處的項目。
    Nested {
        offset: usize,
    },
    /// 道路、地形或曲線儲存的長度不可能是長度，出自 `offset` 處的項目。
    Length {
        length: f32,
        offset: usize,
    },
    /// 項目的包圍盒不可能是包圍盒，出自 `offset` 處的項目。
    Box {
        bounds: [f32; 4],
        offset: usize,
    },
    /// 讀取途中發生故障（見 [`crate::reader::guarded`]），附上故障訊息。
    Panicked(String),
}

impl SectorError {
    /// 把地形網格的錯誤換算成分區錯誤，記下網格的起點 `offset`；
    /// 越界讀取維持原樣，不包裝。
    pub(crate) fn of_grid(error: GridError, offset: usize) -> Self {
        match error {
            GridError::OutOfBounds(inner) => Self::OutOfBounds(inner),
            other => Self::Grid { error: other, offset },
        }
    }
}

impl From<OutOfBounds> for SectorError {
    fn from(error: OutOfBounds) -> Self {
        Self::OutOfBounds(error)
    }
}

impl fmt::Display for SectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => {
                write!(f, "sector version {version} (only {OLDEST_VERSION} to {SUPPORTED_VERSION} are supported)")
            }
            Self::UnknownItemType { item_type, offset } => write!(f, "unknown item type {item_type} at 0x{offset:x}"),
            Self::OutOfBounds(error) => error.fmt(f),
            Self::UnknownDataOwner { uid, offset } => write!(f, "data for unknown item {uid:x} at 0x{offset:x}"),
            Self::TrailingBytes { read, len } => write!(f, "read 0x{read:x} of 0x{len:x} bytes"),
            Self::Grid { error, offset } => write!(f, "{error} at 0x{offset:x}"),
            Self::Nested { offset } => write!(f, "compounds nested over {MAX_COMPOUND_DEPTH} deep at 0x{offset:x}"),
            Self::Length { length, offset } => write!(f, "an item {length} m long at 0x{offset:x}"),
            Self::Box { bounds, offset } => write!(f, "an item's box {bounds:?} at 0x{offset:x}"),
            Self::Panicked(message) => write!(f, "couldn't be read ({message})"),
        }
    }
}

impl std::error::Error for SectorError {}

/// 一個分區的全部內容：項目與節點。
#[derive(Debug)]
pub struct Sector {
    pub items: Vec<Item>,
    pub nodes: Vec<Node>,
}

/// 分區中的一個項目。
#[derive(Debug)]
pub struct Item {
    pub uid: u64,
    /// 遊戲的項目類型編號，見 [`item_type`]。
    pub item_type: u32,
    /// 地面平面上的包圍盒，單位米：（最小 x、最小 z、最大 x、最大 z）。
    pub bounds: [f32; 4],
    pub data: ItemData,
}

/// 遊戲的項目類型編號。
pub mod item_type {
    pub const TERRAIN: u32 = 1;
    pub const BUILDING: u32 = 2;
    pub const ROAD: u32 = 3;
    pub const PREFAB: u32 = 4;
    pub const MODEL: u32 = 5;
    pub const COMPANY: u32 = 6;
    pub const SERVICE: u32 = 7;
    pub const CUT_PLANE: u32 = 8;
    pub const CITY: u32 = 12;
    pub const MAP_OVERLAY: u32 = 18;
    pub const FERRY: u32 = 19;
    pub const GARAGE: u32 = 22;
    pub const TRIGGER: u32 = 34;
    pub const FUEL_PUMP: u32 = 35;
    pub const ROAD_SIDE: u32 = 36;
    pub const BUS_STOP: u32 = 37;
    pub const TRAFFIC_RULE: u32 = 38;
    pub const BEZIER_PATCH: u32 = 39;
    pub const TRAJECTORY: u32 = 41;
    pub const MAP_AREA: u32 = 42;
    pub const CURVE: u32 = 44;
    pub const CUTSCENE: u32 = 46;
    pub const VISIBILITY_AREA: u32 = 48;
    pub const MOVER: u32 = 9;
    pub const ENVIRONMENT_AREA: u32 = 11;
    pub const HINGE: u32 = 13;
    pub const ANIMATED_MODEL: u32 = 15;
    pub const SOUND: u32 = 21;
    pub const CAMERA_POINT: u32 = 23;
    pub const WALKER: u32 = 28;
    pub const COMPOUND: u32 = 40;
    pub const FAR_MODEL: u32 = 43;
    pub const CAMERA_PATH: u32 = 45;
    pub const HOOKUP: u32 = 47;
    pub const GATE: u32 = 49;
}

/// 地圖上顯示的項目共用的可見性標記。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MapFlags {
    /// 完全不上地圖（地圖區域則是只出現在遊戲導航中）。
    pub hidden: bool,
    /// 玩家駛經之後才在地圖上出現（秘密道路及其地點）。
    pub secret: bool,
    /// 項目屬於哪個地圖 DLC（0 為原版地圖），用來只顯示玩家擁有的內容。
    pub dlc_guard: u8,
}

/// 已解讀的項目內容；地圖不畫的項目一律歸入 [`ItemData::Other`]，只跳過不解讀。
#[derive(Debug)]
pub enum ItemData {
    Road {
        flags: MapFlags,
        /// 道路外觀（`def/world/road_look*.sii` 中的 `road_look.*`），token。
        look: u64,
        start_node: u64,
        end_node: u64,
        /// 道路兩旁地面的形狀，先右後左（四邊形網格在分區的 `.data` 中）。
        relief: [Relief; 2],
        /// 護欄（`def/world/railing*.sii` 中的 `railing.*`），token，0 為沒有；
        /// 每側三個。
        railings: [u64; 6],
        /// 外觀之後的八個 token，依檔案次序（交通規則、變體、邊緣等）。
        sides: [u64; 8],
        /// 地形剖面之後的三個 token，依檔案次序（兩側外觀與材質）。
        looks: [u64; 3],
        /// 遊戲儲存的道路長度，單位米。
        length: f32,
        /// 舊式城市道路：兩側行人道的寬度，先左後右，依遊戲儲存方式（各佔兩位元）。
        city_sidewalks: Option<u8>,
    },
    Prefab {
        flags: MapFlags,
        /// 預製件模型（`def/world/prefab*.sii` 中的 `prefab.*`），token。
        model: u64,
        variant: u64,
        nodes: Vec<u64>,
        /// `nodes[0]` 是預製件自身第幾個節點（它決定模型的位置與朝向）。
        origin: u8,
        /// 由每個節點擠出的地面形狀，次序與 `nodes` 相同。
        relief: Vec<Relief>,
        /// 附加部件（token）。
        parts: Vec<u64>,
    },
    MapArea {
        flags: MapFlags,
        /// 畫在道路之上而非之下。
        draw_over: bool,
        /// 多邊形，依序的節點 uid。
        nodes: Vec<u64>,
        /// 遊戲的地圖顏色編號：0 道路、1 淺色、2 深色、3 綠色……由介面色盤決定。
        color: u32,
    },
    City {
        hidden: bool,
        /// 城市（`def/city*.sii` 中的 `city.*`），token。
        city: u64,
        width: f32,
        height: f32,
        node: u64,
    },
    Company {
        dlc_guard: u8,
        /// 公司（`company.permanent.*`），token。
        company: u64,
        prefab: u64,
        node: u64,
    },
    Ferry {
        /// 是火車站而非港口。
        train: bool,
        /// 港口（`def/ferry*.sii` 中的 `ferry.*`），token。
        port: u64,
        node: u64,
    },
    MapOverlay {
        flags: MapFlags,
        /// 1 停車場、4 地標，其餘為具名圖示。
        kind: u8,
        /// 具名種類時的圖示，token。
        icon: u64,
        node: u64,
    },
    /// 沿兩節點間曲線伸展的地面，分右、左兩側。
    Terrain {
        start_node: u64,
        end_node: u64,
        right: TerrainSide,
        left: TerrainSide,
        /// 先右後左。
        relief: [Relief; 2],
        research: TerrainResearch,
    },
    /// 由節點周圍 4×4 貝茲控制點塑造的地面。
    BezierPatch {
        node: u64,
        /// 相對於節點的控制點，單位米，索引為 `[x][z]`。
        control_points: [[[f32; 3]; 4]; 4],
        grid: QuadGrid,
    },
    /// 遊戲在此提供休息的觸發器（`hud_parking`），獨立放置而非附在預製件內：
    /// 一處由道路與模型組成的休息區。`nodes` 是它的角落（只有一個節點時，
    /// 代表以該節點為圓心的圓）。
    Trigger {
        nodes: Vec<u64>,
        tags: Vec<u64>,
        actions: Vec<u64>,
        params: Vec<String>,
        offers_rest: bool,
    },
    /// 交通規則項目（測速探針 builder 66 解析）：標籤、節點、規則 token 與範圍。
    TrafficRule { tags: Vec<u64>, nodes: Vec<u64>, rule: u64, range: u32 },
    /// 未解析項目樣本（測速探針 builder 66）：欄位首八個 u64 原樣，
    /// 只在含測速關鍵字 token 時保留，其餘照舊丟棄。
    OtherProbe { words: Vec<u64> },
    /// 路邊告示牌（測速探針 builder 63 只讀首四 token 枚舉）：
    /// 告示牌模型、節點、外觀、變體，皆 token（節點為 uid）。
    RoadSide { model: u64, node: u64, look: u64, variant: u64 },
    /// 放在節點上的一個模型（建築、樹木、長椅……）：模型
    /// （`def/world/model*.sii` 中的 `model.*`，token）、所在節點
    /// （位置與朝向）、縮放（負值表示鏡像）。
    Model { model: u64, node: u64, scale: [f32; 3] },
    /// 沿兩節點間曲線重複排列的模型（牆、圍欄、護欄；結構組的牆體即屬此類）：
    /// 曲線模型（`def/world/curve_model*.sii` 中的 `curve.*`）與所用的變化形式
    /// （重複模型的哪些部分），皆為 token。
    Curve {
        model: u64,
        variation: u64,
        start_node: u64,
        end_node: u64,
        /// 遊戲儲存的長度，單位米；繪製時在兩節點間取直線。
        length: f32,
        linear: bool,
        /// 實際用到的每條子曲線。
        subcurves: Vec<SubCurve>,
    },
    /// 其餘一切：只跳過。
    Other,
}

/// 地形項目保留作研究用途的欄位：兩個節點偏移（各 x、y、z，用途不明）、
/// 儲存的長度、項目旗標（第 0 位元組的第 4–5 位元是步距），以及原樣儲存的
/// 包圍盒（最小 x、y、z，最大 x、y、z）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TerrainResearch {
    pub node_offsets: [f32; 6],
    pub length: f32,
    pub flags: [u8; 4],
    pub bounds: [f32; 6],
}

/// 曲線項目的一條子曲線：模型、旗標（位元 0 反轉幾何、1 階梯式、2 Perlin 噪聲、
/// 3 忽略高度偏移、31 不作路徑插值）、伸展與縮放、中央部分的變化形式與外觀，
/// 以及它在起訖兩端偏離項目曲線的距離（橫向 x、向上 y、橫向 x、向上 y，單位米）。
#[derive(Clone, Debug, PartialEq)]
pub struct SubCurve {
    pub model: u64,
    pub flags: u32,
    pub stretch: f32,
    pub scale: f32,
    pub variation: u64,
    pub look: u64,
    pub offsets: [f32; 4],
}

/// 地形帶（或道路）的一側：伸展多遠，以及它的四邊形網格。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerrainSide {
    /// 距中心線的米數（道路則自路緣起算）。
    pub size: f32,
    pub grid: QuadGrid,
}

/// 地形一側橫切面的形狀：地形剖面（各列的寬度與高度）乘以係數，再加上偏移。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Relief {
    /// `def/world/terrain_profile*.sii` 中的 `terrain.*`，token。
    pub profile: u64,
    pub coefficient: f32,
    /// 高度偏移，單位米（只有道路有）。
    pub height_offset: f32,
}

/// 一個節點：項目掛靠的位置與朝向。
#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub uid: u64,
    /// 位置，單位米：x 向東、y 向上、z 向南。
    pub position: [f32; 3],
    /// 原樣儲存的朝向四元數：（w、x、y、z）。
    pub rotation: [f32; 4],
    /// 沿道路在節點之前與之後的項目（0 為沒有）。
    pub backward_item: u64,
    pub forward_item: u64,
    pub flags: u32,
}

/// 複合項目允許的巢狀深度上限：十六層。實地分區中複合項目內再套複合項目的
/// 情況從未出現；每層都以遞迴呼叫讀取，若不設限，惡意或損壞的檔案可以把
/// 堆疊耗盡而令整個程序中止，連錯誤都無從回報，故超過上限即拒絕。
const MAX_COMPOUND_DEPTH: u32 = 16;

/// 讀取一整份 `.base` 或 `.aux` 分區檔。
pub fn parse(data: &[u8]) -> Result<Sector, SectorError> {
    crate::reader::guarded(|| read_sector(data), SectorError::Panicked)
}

/// 量度分區中複合項目的最深巢狀層數（0 表示沒有複合項目套在另一個之內），
/// 供統計用途。版本不在支援範圍內時不讀內容，直接回傳 0。
pub fn compound_nesting(data: &[u8]) -> Result<u32, SectorError> {
    let mut cursor = Reader::new(data);
    let version = cursor.u32()?;
    if !(OLDEST_VERSION..=SUPPORTED_VERSION).contains(&version) {
        return Ok(0);
    }
    cursor.skip(0x10 - 4)?;
    let mut deepest = 0;
    // 只為量度深度而讀，讀出的項目與節點隨即棄置；檔尾的節點表與子項目
    // 清單不在量度範圍之內。
    read_item_list(&mut cursor, &mut Vec::new(), &mut Vec::new(), version, &mut deepest)?;
    Ok(deepest)
}

fn read_sector(data: &[u8]) -> Result<Sector, SectorError> {
    let mut cursor = Reader::new(data);
    let version = cursor.u32()?;
    // 比支援版本新的先拒絕，連標頭餘下部分也不讀。
    if version > SUPPORTED_VERSION {
        return Err(SectorError::UnsupportedVersion(version));
    }
    cursor.skip(0x10 - 4)?;
    if version < OLDEST_VERSION {
        return read_legacy_empty_sector(&mut cursor, version);
    }
    let mut items = Vec::new();
    let mut nodes = Vec::new();
    let mut deepest = 0;
    read_item_list(&mut cursor, &mut items, &mut nodes, version, &mut deepest)?;
    read_node_list(&mut cursor, &mut nodes)?;

    // 檔尾再次列出的可見區域子項目，內容不需要，只跳過。
    let children = cursor.count()?;
    cursor.skip_records(children, 8)?;

    if !cursor.is_at_end() {
        return Err(SectorError::TrailingBytes { read: cursor.pos(), len: data.len() });
    }
    Ok(Sector { items, nodes })
}

/// 比 [`OLDEST_VERSION`] 更舊的分區，只接受空的（地圖模組遮蔽原版地圖一格的
/// 佔位檔）：項目、節點皆無，自 [`VER_VISIBILITY_CHILDREN`] 起子項目亦無，
/// 並且恰好讀到檔尾。任何一項不符都當作不支援的版本拒絕。
fn read_legacy_empty_sector(cursor: &mut Reader, version: u32) -> Result<Sector, SectorError> {
    let item_count = cursor.count()?;
    let node_count = cursor.count()?;
    let child_count = if version >= VER_VISIBILITY_CHILDREN { cursor.count()? } else { 0 };
    if item_count != 0 || node_count != 0 || child_count != 0 || !cursor.is_at_end() {
        return Err(SectorError::UnsupportedVersion(version));
    }
    Ok(Sector { items: Vec::new(), nodes: Vec::new() })
}

/// 讀取「計數加項目串列」：先讀項目數目，再逐個讀入。
/// 預留容量時以剩餘位元組能容納的項目數為上限，避免損壞的計數令程式
/// 試圖分配天文數字般的記憶體。
fn read_item_list(
    cursor: &mut Reader,
    items: &mut Vec<Item>,
    nodes: &mut Vec<Node>,
    version: u32,
    deepest: &mut u32,
) -> Result<(), SectorError> {
    let count = cursor.count()?;
    items.reserve((count as usize).min(cursor.remaining() / ITEM_HEAD_BYTES));
    for _ in 0..count {
        let item_offset = cursor.pos();
        read_one_item(cursor, items, nodes, version, 0, deepest).map_err(|fault| match fault {
            ItemFault::UnknownType(kind) => SectorError::UnknownItemType { item_type: kind, offset: item_offset },
            ItemFault::Bounds(error) => SectorError::OutOfBounds(error),
            ItemFault::Grid(error) => SectorError::Grid { error, offset: item_offset },
            ItemFault::TooDeep => SectorError::Nested { offset: item_offset },
            ItemFault::BadLength(length) => SectorError::Length { length, offset: item_offset },
            ItemFault::BadBox(bounds) => SectorError::Box { bounds, offset: item_offset },
        })?;
    }
    Ok(())
}

/// 讀取「計數加節點串列」，預留容量的上限算法與項目串列相同。
fn read_node_list(cursor: &mut Reader, nodes: &mut Vec<Node>) -> Result<(), OutOfBounds> {
    let count = cursor.count()?;
    nodes.reserve((count as usize).min(cursor.remaining() / NODE_BYTES));
    for _ in 0..count {
        nodes.push(read_node(cursor)?);
    }
    Ok(())
}

/// 讀取單一項目時可能發生的故障；尚未附上項目位置，附上後即成為 [`SectorError`]。
enum ItemFault {
    UnknownType(u32),
    Bounds(OutOfBounds),
    Grid(GridError),
    /// 複合項目巢狀超過 [`MAX_COMPOUND_DEPTH`] 層。
    TooDeep,
    /// 儲存的長度不可能是長度，見 [`check_length`]。
    BadLength(f32),
    /// 包圍盒不可能是包圍盒，見 [`check_bounds`]。
    BadBox([f32; 4]),
}

impl From<GridError> for ItemFault {
    fn from(error: GridError) -> Self {
        match error {
            GridError::OutOfBounds(inner) => Self::Bounds(inner),
            other => Self::Grid(other),
        }
    }
}

impl From<OutOfBounds> for ItemFault {
    fn from(error: OutOfBounds) -> Self {
        Self::Bounds(error)
    }
}

/// 包圍盒任何一邊離地圖中心的最遠距離，單位米：遊戲位置以三十二位元、
/// 每單位 1/256 米儲存，最遠約 2^23 米，這裡取其兩倍作上限。
/// 實地量度過的包圍盒全在此範圍內。
const MAX_BOX_REACH: f32 = (1 << 24) as f32;

/// 檢查包圍盒（最小 x、最小 z、最大 x、最大 z）是否成立：四個值皆為有限數、
/// 最小不大于最大、且不超出 [`MAX_BOX_REACH`]。地圖的整體範圍由各道路的
/// 包圍盒推算，一個損壞項目的盒子足以令整幅地圖的範圍失真，故不成立者拒絕。
fn check_bounds(bounds: [f32; 4]) -> Result<[f32; 4], ItemFault> {
    let within = bounds.iter().all(|value| value.is_finite() && value.abs() <= MAX_BOX_REACH);
    if within && bounds[0] <= bounds[2] && bounds[1] <= bounds[3] {
        Ok(bounds)
    } else {
        Err(ItemFault::BadBox(bounds))
    }
}

/// 檢查道路、地形或曲線儲存的長度是否成立：有限且不小於零。實地量度過的
/// 長度全數成立；不成立的是損壞項目，而長度會決定繪製時生成的點數，
/// 任由它通過可能生成數以十億計的點或令迴圈永不結束。
fn check_length(length: f32) -> Result<f32, ItemFault> {
    if length.is_finite() && length >= 0.0 { Ok(length) } else { Err(ItemFault::BadLength(length)) }
}

/// 取旗標位元組中的某一位。
fn flag_bit(raw_flags: [u8; 4], byte: usize, bit: u32) -> bool {
    raw_flags[byte] & (1 << bit) != 0
}

/// 讀取 `version` 版分區中的一個項目，放入 `items`；複合項目會連同它內含的
/// 項目與節點一併放入。`depth` 是這個項目被多少層複合項目包住，
/// `deepest` 記錄至今見過的最大深度。
fn read_one_item(
    cursor: &mut Reader,
    items: &mut Vec<Item>,
    nodes: &mut Vec<Node>,
    version: u32,
    depth: u32,
    deepest: &mut u32,
) -> Result<(), ItemFault> {
    *deepest = (*deepest).max(depth);
    let kind = cursor.u32()?;
    let uid = cursor.u64()?;
    // 包圍盒的兩個角，各五個值，頭三個是 x、y、z，其餘兩個用途不明。
    // 先驗證包圍盒，才讀後面的旗標：錯誤的優先次序與檔案排布一致。
    let (min_x, min_y, min_z) = (cursor.f32()?, cursor.f32()?, cursor.f32()?);
    cursor.skip(8)?;
    let (max_x, max_y, max_z) = (cursor.f32()?, cursor.f32()?, cursor.f32()?);
    cursor.skip(8)?;
    let bounds = check_bounds([min_x, min_z, max_x, max_z])?;
    let flag_bytes = cursor.bytes(4)?;
    let raw_flags = [flag_bytes[0], flag_bytes[1], flag_bytes[2], flag_bytes[3]];
    cursor.skip(1)?; // 可視距離

    use item_type::*;
    let corners = [min_x, min_y, min_z, max_x, max_y, max_z];
    let data = match kind {
        ROAD => read_road_item(cursor, raw_flags)?,
        PREFAB => read_prefab_item(cursor, raw_flags)?,
        MAP_AREA => read_map_area_item(cursor, raw_flags)?,
        CITY => read_city_item(cursor, raw_flags)?,
        COMPANY => read_company_item(cursor, raw_flags, version)?,
        FERRY => read_ferry_item(cursor, raw_flags)?,
        MAP_OVERLAY => read_map_overlay_item(cursor, raw_flags)?,
        TERRAIN => read_terrain_item(cursor, raw_flags, version, corners)?,
        BEZIER_PATCH => read_bezier_item(cursor)?,
        COMPOUND => read_compound_item(cursor, items, nodes, version, depth, deepest)?,
        TRIGGER => read_trigger_item(cursor)?,
        TRAFFIC_RULE => read_traffic_rule_item(cursor)?,
        CURVE if version >= VER_SUB_CURVES => read_curve_item(cursor, raw_flags)?,
        MODEL => read_model_item(cursor)?,
        ROAD_SIDE => read_road_side_item(cursor, version)?,
        // 其餘類型（包括舊版曲線）只按長度跳過；不認識的類型在此報錯。
        _ => {
            let words = cursor
                .clone()
                .bytes(64)
                .map(|raw| {
                    raw.chunks_exact(8)
                        .map(|chunk| u64::from_le_bytes(chunk.try_into().unwrap_or_default()))
                        .collect()
                })
                .unwrap_or_default();
            step_over_item(cursor, kind, version)?;
            ItemData::OtherProbe { words }
        }
    };
    items.push(Item { uid, item_type: kind, bounds, data });
    Ok(())
}

fn read_road_item(cursor: &mut Reader, raw_flags: [u8; 4]) -> Result<ItemData, ItemFault> {
    let city_sidewalks = flag_bit(raw_flags, 2, 3).then_some(raw_flags[1]);
    // DLC 標記藏在隨後四個位元組的第二個：先窺看，再整段跳過。
    let map_flags = MapFlags {
        hidden: flag_bit(raw_flags, 3, 1),
        secret: flag_bit(raw_flags, 2, 0),
        dlc_guard: cursor.clone().bytes(2)?[1],
    };
    cursor.skip(4)?;
    let look = cursor.u64()?;
    let mut side_tokens = [0; 8];
    for token in &mut side_tokens {
        *token = cursor.u64()?;
    }
    let mut side_relief = [Relief::default(); 2];
    for side in &mut side_relief {
        side.profile = cursor.u64()?;
        side.coefficient = cursor.f32()?;
    }
    let look_tokens = [cursor.u64()?, cursor.u64()?, cursor.u64()?];
    let mut railing_tokens = [0; 6];
    for railing in &mut railing_tokens {
        *railing = cursor.u64()?;
        cursor.skip(2)?; // 護欄的偏移
    }
    // 高度偏移以百分之一米儲存，換算回米；先右後左，與剖面的次序相同。
    for side in &mut side_relief {
        side.height_offset = cursor.i32()? as f32 / 100.0;
    }
    let (start_node, end_node) = (cursor.u64()?, cursor.u64()?);
    let length = check_length(cursor.f32()?)?;
    Ok(ItemData::Road {
        flags: map_flags,
        look,
        start_node,
        end_node,
        relief: side_relief,
        railings: railing_tokens,
        sides: side_tokens,
        looks: look_tokens,
        length,
        city_sidewalks,
    })
}

fn read_prefab_item(cursor: &mut Reader, raw_flags: [u8; 4]) -> Result<ItemData, ItemFault> {
    let map_flags = MapFlags {
        hidden: flag_bit(raw_flags, 2, 1),
        secret: flag_bit(raw_flags, 0, 5),
        dlc_guard: raw_flags[1],
    };
    let model = cursor.u64()?;
    let variant = cursor.u64()?;
    let part_count = cursor.count()?;
    let parts = cursor.u64s(part_count)?;
    let node_count = cursor.count()?;
    let prefab_nodes = cursor.u64s(node_count)?;
    let linked_count = cursor.count()?;
    cursor.skip_records(linked_count, 8)?;
    cursor.skip(8)?;
    let origin = cursor.u8()?;
    cursor.skip(1)?;
    let mut node_relief = vec![Relief::default(); prefab_nodes.len()];
    for side in &mut node_relief {
        side.profile = cursor.u64()?;
        side.coefficient = cursor.f32()?;
    }
    cursor.skip(8)?;
    Ok(ItemData::Prefab {
        flags: map_flags,
        model,
        variant,
        nodes: prefab_nodes,
        origin,
        relief: node_relief,
        parts,
    })
}

fn read_map_area_item(cursor: &mut Reader, raw_flags: [u8; 4]) -> Result<ItemData, ItemFault> {
    let map_flags = MapFlags {
        hidden: flag_bit(raw_flags, 0, 3),
        secret: flag_bit(raw_flags, 0, 4),
        dlc_guard: raw_flags[1],
    };
    let node_count = cursor.count()?;
    let polygon_nodes = cursor.u64s(node_count)?;
    let color = cursor.u32()?;
    Ok(ItemData::MapArea { flags: map_flags, draw_over: flag_bit(raw_flags, 0, 0), nodes: polygon_nodes, color })
}

fn read_city_item(cursor: &mut Reader, raw_flags: [u8; 4]) -> Result<ItemData, ItemFault> {
    let city = cursor.u64()?;
    let (width, height) = (cursor.f32()?, cursor.f32()?);
    let node = cursor.u64()?;
    Ok(ItemData::City { hidden: flag_bit(raw_flags, 0, 0), city, width, height, node })
}

/// 公司項目的排布隨版本而變：[`VER_FIELD_REORDER`] 之前欄位次序是公司、
/// 所屬城市、預製件；之後是城市、預製件、公司。停車位在
/// [`VER_COMPANY_SINGLE_SPOT_LIST`] 之前是六份節點清單，之後是單一份
/// 每筆十二位元組的清單。
fn read_company_item(cursor: &mut Reader, raw_flags: [u8; 4], version: u32) -> Result<ItemData, ItemFault> {
    if version < VER_COMPANY_SINGLE_SPOT_LIST {
        let company = cursor.u64()?;
        cursor.skip(8)?; // 所屬城市
        let prefab = cursor.u64()?;
        let node = cursor.u64()?;
        for _ in 0..LEGACY_COMPANY_SPOT_LISTS {
            let spots = cursor.count()?;
            cursor.skip_records(spots, 8)?;
        }
        Ok(ItemData::Company { dlc_guard: raw_flags[1], company, prefab, node })
    } else if version < VER_FIELD_REORDER {
        let company = cursor.u64()?;
        cursor.skip(8)?; // 所屬城市
        let prefab = cursor.u64()?;
        let node = cursor.u64()?;
        let spots = cursor.count()?;
        cursor.skip_records(spots, 0x0c)?;
        Ok(ItemData::Company { dlc_guard: raw_flags[1], company, prefab, node })
    } else {
        cursor.skip(8)?; // 所屬城市
        let prefab = cursor.u64()?;
        let company = cursor.u64()?;
        let node = cursor.u64()?;
        let spots = cursor.count()?;
        cursor.skip_records(spots, 0x0c)?;
        Ok(ItemData::Company { dlc_guard: raw_flags[1], company, prefab, node })
    }
}

fn read_ferry_item(cursor: &mut Reader, raw_flags: [u8; 4]) -> Result<ItemData, ItemFault> {
    let port = cursor.u64()?;
    cursor.skip(8)?; // 相連的預製件
    let node = cursor.u64()?;
    cursor.skip(0x0c)?; // 卸載偏移
    Ok(ItemData::Ferry { train: raw_flags[0] != 0, port, node })
}

fn read_map_overlay_item(cursor: &mut Reader, raw_flags: [u8; 4]) -> Result<ItemData, ItemFault> {
    // 旗標第 0 位元組全為 1 時表示隱藏；低四位元是圖示種類。
    let map_flags = MapFlags {
        hidden: raw_flags[0] == 0xff,
        secret: flag_bit(raw_flags, 2, 1),
        dlc_guard: raw_flags[1],
    };
    let icon = cursor.u64()?;
    let node = cursor.u64()?;
    Ok(ItemData::MapOverlay { flags: map_flags, kind: raw_flags[0] & 0x0f, icon, node })
}

/// 地形項目。[`VER_FIELD_REORDER`] 之前的排布少了一個固定欄位，缺的是哪一個
/// 無從得知，只能整段按長度跳過——它上面的水體因此不會畫出，但它兩旁的道路
/// 是別的項目，不受影響。
fn read_terrain_item(
    cursor: &mut Reader,
    raw_flags: [u8; 4],
    version: u32,
    corners: [f32; 6],
) -> Result<ItemData, ItemFault> {
    if version < VER_FIELD_REORDER {
        cursor.skip(LEGACY_TERRAIN_FIXED_BYTES)?;
        let spheres = cursor.count()?;
        cursor.skip_records(spheres, VEGETATION_SPHERE_SIZE)?;
        read_quad_grid(cursor)?;
        read_quad_grid(cursor)?;
        cursor.skip(4 * 8)?; // 邊緣與其外觀
        return Ok(ItemData::Other);
    }
    let (start_node, end_node) = (cursor.u64()?, cursor.u64()?);
    let node_offsets = [cursor.f32()?, cursor.f32()?, cursor.f32()?, cursor.f32()?, cursor.f32()?, cursor.f32()?];
    let length = check_length(cursor.f32()?)?;
    cursor.skip(4 + 4)?; // 上一段地形的長度、隨機種子
    cursor.skip(3 * 10)?; // 護欄：模型與偏移
    // 兩側的寬度與剖面交錯存放；寬度以十分之一米儲存。
    let mut widths = [0.0; 2];
    let mut side_relief = [Relief::default(); 2];
    for (width, side) in widths.iter_mut().zip(&mut side_relief) {
        *width = cursor.u16()? as f32 / 10.0;
        side.profile = cursor.u64()?;
        side.coefficient = cursor.f32()?;
        cursor.skip(8 + 4)?; // 上一段地形的剖面與係數
        cursor.skip(3 * ROAD_VEGETATION_SIZE)?;
        cursor.skip(4)?; // 「無細節植被」的起訖
    }
    let spheres = cursor.count()?;
    cursor.skip_records(spheres, VEGETATION_SPHERE_SIZE)?;
    // 網格在固定欄位之後，先右後左，與寬度的次序對應。
    let right = TerrainSide { size: widths[0], grid: read_quad_grid(cursor)? };
    let left = TerrainSide { size: widths[1], grid: read_quad_grid(cursor)? };
    cursor.skip(4 * 8)?; // 邊緣與其外觀
    let research = TerrainResearch { node_offsets, length, flags: raw_flags, bounds: corners };
    Ok(ItemData::Terrain { start_node, end_node, right, left, relief: side_relief, research })
}

fn read_bezier_item(cursor: &mut Reader) -> Result<ItemData, ItemFault> {
    let mut control_points = [[[0.0; 3]; 4]; 4];
    for row in &mut control_points {
        for point in row.iter_mut() {
            *point = [cursor.f32()?, cursor.f32()?, cursor.f32()?];
        }
    }
    // 檔案中沿 x 軸鏡像存放，讀入後翻回來。
    control_points.reverse();
    cursor.skip(4)?; // 細分程度（網格中亦有）
    let node = cursor.u64()?;
    cursor.skip(4)?; // 隨機種子
    cursor.skip(3 * (8 + 2 + 1))?; // 植被
    let spheres = cursor.count()?;
    cursor.skip_records(spheres, VEGETATION_SPHERE_SIZE)?;
    Ok(ItemData::BezierPatch { node, control_points, grid: read_quad_grid(cursor)? })
}

/// 複合項目：內含自己的項目串列與節點串列。內含項目先收集到暫存清單，
/// 全部讀完才併入外層，排在複合項目本身之前。
fn read_compound_item(
    cursor: &mut Reader,
    items: &mut Vec<Item>,
    nodes: &mut Vec<Node>,
    version: u32,
    depth: u32,
    deepest: &mut u32,
) -> Result<ItemData, ItemFault> {
    if depth >= MAX_COMPOUND_DEPTH {
        return Err(ItemFault::TooDeep);
    }
    cursor.skip(8)?; // 節點
    let mut inner_items = Vec::new();
    let inner_count = cursor.count()?;
    for _ in 0..inner_count {
        read_one_item(cursor, &mut inner_items, nodes, version, depth + 1, deepest)?;
    }
    read_node_list(cursor, nodes)?;
    items.extend(inner_items);
    Ok(ItemData::Other)
}

/// 曲線項目（[`VER_SUB_CURVES`] 起的排布）：四個節點與長度之後，是一個
/// 位元遮罩，標示哪些子曲線被用到；每條用到的子曲線有一筆 0x4c 位元組的
/// 記錄（模型、旗標、伸展、縮放、變化形式與外觀各在其固定偏移處），
/// 其後是高度偏移清單與兩端的偏離量。項目本身的模型與變化形式取自
/// 第一條用到的子曲線；一條都沒用到時，整個項目當作不繪製。
fn read_curve_item(cursor: &mut Reader, raw_flags: [u8; 4]) -> Result<ItemData, ItemFault> {
    let (start_node, end_node) = (cursor.u64()?, cursor.u64()?);
    cursor.skip(2 * 8)?;
    let length = check_length(cursor.f32()?)?;
    let used_mask = cursor.u32()?;
    let mut first_used = None;
    let mut subcurves = Vec::new();
    for _ in 0..used_mask.count_ones() {
        let blob = cursor.bytes(0x4c)?.to_vec();
        let token_at = |at: usize| u64::from_le_bytes(blob[at..at + 8].try_into().unwrap_or_default());
        let float_at = |at: usize| f32::from_le_bytes(blob[at..at + 4].try_into().unwrap_or_default());
        first_used.get_or_insert((token_at(0), token_at(0x3c)));
        let height_count = cursor.count()?;
        cursor.skip_records(height_count, 4)?;
        cursor.skip(4)?; // 初始高度偏移
        let end_offsets = [cursor.f32()?, cursor.f32()?, cursor.f32()?, cursor.f32()?];
        subcurves.push(SubCurve {
            model: token_at(0),
            flags: u32::from_le_bytes(blob[8..12].try_into().unwrap_or_default()),
            stretch: float_at(0x10),
            scale: float_at(0x14),
            variation: token_at(0x3c),
            look: token_at(0x44),
            offsets: end_offsets,
        });
    }
    // 項目旗標的第 21 位元：兩節點間取直線，而非沿曲線。
    let straight = raw_flags[2] & 0x20 != 0;
    Ok(match first_used {
        Some((model, variation)) => ItemData::Curve {
            model,
            variation,
            start_node,
            end_node,
            length,
            linear: straight,
            subcurves,
        },
        None => ItemData::Other,
    })
}

/// 模型項目：模型、變體與外觀，附加部件清單，所在節點與縮放，
/// 其後還有十六位元組。
fn read_model_item(cursor: &mut Reader) -> Result<ItemData, ItemFault> {
    let model = cursor.u64()?;
    cursor.skip(0x10)?;
    let part_count = cursor.count()?;
    cursor.skip_records(part_count, 8)?;
    let node = cursor.u64()?;
    let scale = [cursor.f32()?, cursor.f32()?, cursor.f32()?];
    cursor.skip(0x10)?;
    Ok(ItemData::Model { model, node, scale })
}

/// 休息動作的 token（`hud_parking`）：遊戲在此提供休息。
fn parking_action_token() -> u64 {
    static PARKING_TOKEN: std::sync::LazyLock<u64> =
        std::sync::LazyLock::new(|| crate::token::string_to_token("hud_parking").unwrap_or(u64::MAX));
    *PARKING_TOKEN
}

/// 觸發器項目：動作清單中若有 `hud_parking`，便是休息區
/// （[`ItemData::Trigger`]），否則整段跳過。呼叫時游標已越過項目旗標。
fn read_trigger_item(cursor: &mut Reader) -> Result<ItemData, ItemFault> {
    let tag_count = cursor.count()?;
    let tags = cursor.u64s(tag_count)?;
    let node_count = cursor.count()?;
    let trigger_nodes = cursor.u64s(node_count)?;
    let action_count = cursor.count()?;
    let mut offers_rest = false;
    let mut actions = Vec::new();
    let mut params = Vec::new();
    for _ in 0..action_count {
        // 每個動作都要讀，不可因已找到休息動作而短路跳過其餘欄位。
        let action = cursor.u64()?;
        offers_rest |= action == parking_action_token();
        actions.push(action);
        let override_count = cursor.i32()?;
        if override_count < 0 {
            continue;
        }
        cursor.skip_records(override_count as u32, 4)?;
        let param_count = cursor.count()?;
        for _ in 0..param_count {
            params.push(read_string(cursor)?);
        }
        let target_tag_count = cursor.count()?;
        cursor.skip_records(target_tag_count, 8)?;
        cursor.skip(8)?; // 範圍與類型
    }
    if node_count == 1 {
        cursor.skip(4)?; // 半徑
    }
    Ok(ItemData::Trigger { nodes: trigger_nodes, tags, actions, params, offers_rest })
}

/// 讀一條字串：六十四位元長度，其後是字串位元組（探針保留參數原文）。
fn read_string(cursor: &mut Reader) -> Result<String, OutOfBounds> {
    let byte_len = cursor.u64()?;
    let len = usize::try_from(byte_len).unwrap_or(usize::MAX);
    Ok(String::from_utf8_lossy(cursor.bytes(len)?).into_owned())
}

/// 交通規則項目：標籤清單、節點清單、規則 token 與範圍（共十二位元組）。
fn read_traffic_rule_item(cursor: &mut Reader) -> Result<ItemData, ItemFault> {
    let tag_count = cursor.count()?;
    let tags = cursor.u64s(tag_count)?;
    let node_count = cursor.count()?;
    let nodes = cursor.u64s(node_count)?;
    let rule = cursor.u64()?;
    let range = cursor.u32()?;
    Ok(ItemData::TrafficRule { tags, nodes, rule, range })
}

/// 跳過地圖不繪製的項目欄位。呼叫時游標已越過項目旗標；
/// 不認識的類型回傳 [`ItemFault::UnknownType`]。
fn step_over_item(cursor: &mut Reader, kind: u32, version: u32) -> Result<(), ItemFault> {
    use item_type::*;
    match kind {
        BUILDING => skip_counted(cursor, 0x2c, 4, 0)?,
        SERVICE | FUEL_PUMP | VISIBILITY_AREA => skip_counted(cursor, 0x10, 8, 0)?,
        GARAGE => skip_counted(cursor, 0x1c, 8, 0)?,
        CUT_PLANE => skip_counted(cursor, 0, 8, 0)?,
        BUS_STOP => cursor.skip(0x18)?, // 城市、預製件、節點
        TRAJECTORY => {
            let node_count = cursor.count()?;
            cursor.skip_records(node_count, 8)?;
            cursor.skip(8)?;
            let route_rule_count = cursor.count()?;
            cursor.skip_records(route_rule_count, 0x1c)?;
            let checkpoint_count = cursor.count()?;
            cursor.skip_records(checkpoint_count, 0x10)?;
            let tag_count = cursor.count()?;
            cursor.skip_records(tag_count, 8)?;
        }
        CUTSCENE => {
            let tag_count = cursor.count()?;
            cursor.skip_records(tag_count, 8)?;
            cursor.skip(8)?; // 節點
            let action_count = cursor.count()?;
            for _ in 0..action_count {
                let number_count = cursor.count()?;
                cursor.skip_records(number_count, 4)?;
                let string_count = cursor.count()?;
                for _ in 0..string_count {
                    skip_string(cursor)?;
                }
                let target_tag_count = cursor.count()?;
                cursor.skip_records(target_tag_count, 8)?;
                cursor.skip(8)?; // 範圍與旗標
            }
        }
        // 舊版曲線：固定長度加高度偏移清單。
        CURVE if version < VER_SUB_CURVES => {
            cursor.skip(0x6c)?;
            let height_count = cursor.count()?;
            cursor.skip_records(height_count, 4)?;
        }
        MOVER => {
            // 標籤；模型、外觀、變體；速度、延遲、寬度；計數；長度清單；節點清單。
            skip_counted(cursor, 0, 8, 3 * 8 + 3 * 4 + 4)?;
            skip_counted(cursor, 0, 4, 0)?;
            skip_counted(cursor, 0, 8, 0)?;
        }
        // 大小、霧、氣候；自 901 起多兩個 token；最後是節點。
        ENVIRONMENT_AREA if version < VER_ENVIRONMENT_TOKENS => cursor.skip(4 + 4 + 4 + 8)?,
        ENVIRONMENT_AREA => cursor.skip(4 + 4 + 4 + 8 + 8 + 8)?,
        HINGE => cursor.skip(8 + 8 + 8 + 4 + 4)?, // 模型、外觀、節點、旋轉上下限
        ANIMATED_MODEL => skip_counted(cursor, 0, 8, 8 + 8)?, // 標籤；模型、節點
        SOUND => cursor.skip(8 + 8 + 4 + 4 + 8)?, // 名稱、混響、大小、節點
        CAMERA_POINT => skip_counted(cursor, 0, 8, 8)?, // 標籤；節點
        WALKER => {
            // 名稱前綴；速度、延遲、計數、寬度、角度；長度清單；節點清單。
            cursor.skip(8 + 5 * 4)?;
            skip_counted(cursor, 0, 4, 0)?;
            skip_counted(cursor, 0, 8, 0)?;
        }
        FAR_MODEL => {
            // 大小；模型與其縮放；子項目；節點。
            cursor.skip(4 + 4)?;
            skip_counted(cursor, 0, 8 + 12, 0)?;
            skip_counted(cursor, 0, 8, 0)?;
            skip_counted(cursor, 0, 8, 0)?;
        }
        CAMERA_PATH => {
            // 標籤、節點、軌跡點、控制節點四份清單；關鍵影格；速度。
            for _ in 0..4 {
                skip_counted(cursor, 0, 8, 0)?;
            }
            skip_counted(cursor, 0, 4 + 4 + 4 + 4 + 12 + 12, 4)?;
        }
        HOOKUP => {
            skip_string(cursor)?;
            cursor.skip(8)?; // 節點
        }
        GATE => {
            cursor.skip(8)?; // 模型
            skip_counted(cursor, 0, 8, 0)?; // 節點
            for _ in 0..2 {
                skip_string(cursor)?; // 啟動觸發器
                cursor.skip(4)?; // 其節點
            }
        }
        _ => return Err(ItemFault::UnknownType(kind)),
    }
    Ok(())
}

/// 跳過 `before` 位元組，再跳過一份計數清單（每筆 `size` 位元組），
/// 最後跳過 `after` 位元組。
pub(crate) fn skip_counted(cursor: &mut Reader, before: usize, size: usize, after: usize) -> Result<(), OutOfBounds> {
    cursor.skip(before)?;
    let count = cursor.count()?;
    cursor.skip_records(count, size)?;
    cursor.skip(after)
}

/// 跳過一條字串：六十四位元長度，其後是字串位元組。
/// 長度大到放不進 `usize` 時以最大值代替，跳過時自然越界報錯。
pub(crate) fn skip_string(cursor: &mut Reader) -> Result<(), OutOfBounds> {
    let byte_len = cursor.u64()?;
    cursor.skip(usize::try_from(byte_len).unwrap_or(usize::MAX))
}

/// 路邊告示牌：牌面清單，其後是可選的逐牌覆寫。範本長度為零時，
/// 後面的覆寫資料不存在，立即結束。
fn read_road_side_item(cursor: &mut Reader, version: u32) -> Result<ItemData, ItemFault> {
    let model = cursor.u64()?;
    let node = cursor.u64()?;
    let look = cursor.u64()?;
    let variant = cursor.u64()?;
    let board_count = cursor.u8()?;
    cursor.skip_records(board_count.into(), 0x18)?;
    let template_bytes = cursor.u64()?;
    if template_bytes == 0 {
        return Ok(ItemData::RoadSide { model, node, look, variant });
    }
    cursor.skip(usize::try_from(template_bytes).unwrap_or(usize::MAX))?;
    let board_override_count = if version >= VER_BOARD_OVERRIDES { cursor.count()? } else { 0 };
    for _ in 0..board_override_count {
        cursor.skip(8)?; // 區域名稱
        let override_flags = cursor.u8()?;
        if override_flags & 0x01 != 0 {
            cursor.skip(2)?;
        }
        if override_flags & 0x02 != 0 {
            cursor.skip(8)?;
        }
    }
    let sign_override_count = cursor.count()?;
    for _ in 0..sign_override_count {
        cursor.skip(0x0c)?;
        let attribute_count = cursor.count()?;
        for _ in 0..attribute_count {
            let attribute_kind = cursor.u16()?;
            cursor.skip(4)?; // 索引
            match attribute_kind {
                0x05 => skip_string(cursor)?,
                0x06 => cursor.skip(8)?,
                0x01 => cursor.skip(1)?,
                _ => cursor.skip(4)?,
            }
        }
    }
    Ok(ItemData::RoadSide { model, node, look, variant })
}

/// 讀取一筆節點記錄。位置以每單位 1/256 米的定點數儲存，換算回米。
fn read_node(cursor: &mut Reader) -> Result<Node, OutOfBounds> {
    let uid = cursor.u64()?;
    let from_fixed = |value: i32| value as f32 / 256.0;
    let position = [from_fixed(cursor.i32()?), from_fixed(cursor.i32()?), from_fixed(cursor.i32()?)];
    let rotation = [cursor.f32()?, cursor.f32()?, cursor.f32()?, cursor.f32()?];
    let backward_item = cursor.u64()?;
    let forward_item = cursor.u64()?;
    let flags = cursor.u32()?;
    Ok(Node { uid, position, rotation, backward_item, forward_item, flags })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 組裝一份分區檔：版本、標頭、項目串列、空節點表、空子項目清單，
    /// 最後可附加額外位元組。
    fn build_sector(version: u32, items: &[Vec<u8>], extra: &[u8]) -> Vec<u8> {
        let mut data = version.to_le_bytes().to_vec();
        data.extend([0; 12]);
        data.extend((items.len() as u32).to_le_bytes());
        for item in items {
            data.extend(item);
        }
        data.extend(0u32.to_le_bytes()); // 節點
        data.extend(0u32.to_le_bytes()); // 可見區域子項目
        data.extend(extra);
        data
    }

    /// 組裝一個項目：類型、uid、包圍盒兩角（最小 10,0,20、最大 30,5,40）、
    /// 旗標、可視距離，其後是項目自身欄位。
    fn build_item(item_type: u32, uid: u64, flags: [u8; 4], fields: &[u8]) -> Vec<u8> {
        let mut data = item_type.to_le_bytes().to_vec();
        data.extend(uid.to_le_bytes());
        for v in [10.0f32, 0.0, 20.0, 0.0, 0.0, 30.0, 5.0, 40.0, 0.0, 0.0] {
            data.extend(v.to_le_bytes());
        }
        data.extend(flags);
        data.push(0);
        data.extend(fields);
        data
    }

    fn map_area_item(nodes: &[u64], color: u32, flags: u8) -> Vec<u8> {
        let mut fields = (nodes.len() as u32).to_le_bytes().to_vec();
        for node in nodes {
            fields.extend(node.to_le_bytes());
        }
        fields.extend(color.to_le_bytes());
        build_item(item_type::MAP_AREA, 7, [flags, 0, 0, 0], &fields)
    }

    #[test]
    fn 讀入項目並確認整份檔案都被理解() {
        let data = build_sector(SUPPORTED_VERSION, &[map_area_item(&[1, 2, 3], 3, 0b1_0001)], &[]);
        let parsed = parse(&data).unwrap();
        let item = &parsed.items[0];
        assert_eq!((item.uid, item.bounds), (7, [10.0, 20.0, 30.0, 40.0]));
        let ItemData::MapArea { flags, draw_over, nodes, color } = &item.data else { panic!() };
        assert_eq!((flags.secret, flags.hidden, *draw_over), (true, false, true));
        assert_eq!((nodes.as_slice(), *color), (&[1, 2, 3][..], 3));

        let longer = build_sector(SUPPORTED_VERSION, &[map_area_item(&[1], 0, 0)], &[0]);
        assert!(matches!(parse(&longer), Err(SectorError::TrailingBytes { .. })));
    }

    /// 把 `inner` 包進 `depth` 層複合項目（每層都沒有自己的節點）：
    /// 先寫每層的開頭，再寫 `inner`，最後寫每層的結尾，一次完成，
    /// 不在每層複製全部內含內容。
    fn wrap_in_compounds(depth: usize, inner: Vec<u8>) -> Vec<u8> {
        let mut start = build_item(item_type::COMPOUND, 9, [0; 4], &[]);
        start.extend(0u64.to_le_bytes()); // 其節點
        start.extend(1u32.to_le_bytes()); // 內含一個項目
        let end = 0u32.to_le_bytes(); // 其節點表
        let mut data = Vec::with_capacity(depth * (start.len() + end.len()) + inner.len());
        (0..depth).for_each(|_| data.extend(&start));
        data.extend(inner);
        (0..depth).for_each(|_| data.extend(end));
        data
    }

    #[test]
    fn 巢狀深過實地所見的複合項目被拒絕而非堆疊溢出() {
        // 恰好到上限：照常讀入，內含項目也在。
        let deepest = build_sector(
            SUPPORTED_VERSION,
            &[wrap_in_compounds(MAX_COMPOUND_DEPTH as usize, map_area_item(&[1], 0, 0))],
            &[],
        );
        let items = parse(&deepest).unwrap().items;
        assert_eq!(items.len(), MAX_COMPOUND_DEPTH as usize + 1, "每層複合項目各算一個項目，再加地圖區域");
        assert!(items.iter().any(|item| matches!(item.data, ItemData::MapArea { .. })));
        assert_eq!(compound_nesting(&deepest).unwrap(), MAX_COMPOUND_DEPTH);
        // 深一層，以及深十萬層（以往會耗盡堆疊、整幅地圖消失）：一律拒絕。
        for depth in [MAX_COMPOUND_DEPTH as usize + 1, 100_000] {
            let data = build_sector(SUPPORTED_VERSION, &[wrap_in_compounds(depth, map_area_item(&[1], 0, 0))], &[]);
            assert!(matches!(parse(&data), Err(SectorError::Nested { .. })), "{depth}");
        }
    }

    /// 地形項目的欄位，植被球體之前有 `fixed` 位元組（今日 0xEE，903 之前
    /// 0xEA）：沒有球體、兩個空網格、邊緣資料。
    fn terrain_item_fields(fixed: usize) -> Vec<u8> {
        let mut fields = vec![0u8; fixed];
        fields.extend(0u32.to_le_bytes()); // 植被球體
        for _ in 0..2 {
            fields.extend([0u8; 2 + 2 + 2 + 2]); // 材質、顏色、行數、列數
            fields.extend([0u8; 3 * 4]); // 四邊形、偏移、法線
        }
        fields.extend([0u8; 4 * 8]);
        fields
    }

    #[test]
    fn 讀入已放置模型的模型節點與縮放() {
        // 模型、變體與外觀；兩個附加部件；所在節點、縮放（沿 z 鏡像）、其後 0x10 位元組。
        let mut model = Vec::new();
        for value in [0xA1u64, 0xA2, 0xA3] {
            model.extend(value.to_le_bytes());
        }
        model.extend(2u32.to_le_bytes());
        model.extend([0u8; 16]);
        model.extend(0xB1u64.to_le_bytes());
        for scale in [1.0f32, 2.0, -1.0] {
            model.extend(scale.to_le_bytes());
        }
        model.extend([0u8; 0x10]);
        let items = [build_item(item_type::MODEL, 1, [0; 4], &model), map_area_item(&[1], 0, 0)];
        let parsed = parse(&build_sector(SUPPORTED_VERSION, &items, &[])).unwrap();
        let ItemData::Model { model, node, scale } = parsed.items[0].data else { panic!() };
        assert_eq!((model, node, scale), (0xA1, 0xB1, [1.0, 2.0, -1.0]));
        // 緊隨其後的項目位置找得準。
        assert!(matches!(parsed.items[1].data, ItemData::MapArea { .. }));
    }

    #[test]
    fn 讀入曲線的模型變化形式與兩端() {
        // 四個節點與長度；用到兩條子曲線（位元 0 與 2）；每條 0x4c 位元組記錄
        // （模型在偏移 0、變化形式在 0x3c）、高度清單（第一條兩筆、第二條無）、
        // 其後 0x14 位元組。
        let mut curve = Vec::new();
        for value in [0xD1u64, 0xD2, 0xD3, 0] {
            curve.extend(value.to_le_bytes());
        }
        curve.extend(40.0f32.to_le_bytes());
        curve.extend(0b101u32.to_le_bytes());
        for (model, variation, heights) in [(0xE1u64, 0xE2u64, 2u32), (0xF1, 0xF2, 0)] {
            let mut record = [0u8; 0x4c];
            record[0..8].copy_from_slice(&model.to_le_bytes());
            record[0x3c..0x44].copy_from_slice(&variation.to_le_bytes());
            curve.extend(record);
            curve.extend(heights.to_le_bytes());
            curve.extend(vec![0u8; 4 * heights as usize]);
            curve.extend([0u8; 0x14]);
        }
        let items = [build_item(item_type::CURVE, 1, [0; 4], &curve), map_area_item(&[1], 0, 0)];
        let parsed = parse(&build_sector(SUPPORTED_VERSION, &items, &[])).unwrap();
        // 第一條子曲線的模型與變化形式，以及曲線兩端。
        let ItemData::Curve { model, variation, start_node, end_node, .. } = parsed.items[0].data else { panic!() };
        assert_eq!((model, variation, start_node, end_node), (0xE1, 0xE2, 0xD1, 0xD2));
        assert!(matches!(parsed.items[1].data, ItemData::MapArea { .. }));
    }

    #[test]
    fn 讀入舊地圖模組的分區() {
        // 公司項目，欄位次序為 903 之前的：公司、所屬城市、預製件、節點。
        let mut company = Vec::new();
        for value in [0xC0u64, 0xC1, 0xC2, 0xC3] {
            company.extend(value.to_le_bytes());
        }
        company.extend(1u32.to_le_bytes());
        company.extend([0u8; 0x0c]);
        let items = [
            build_item(item_type::COMPANY, 1, [0, 4, 0, 0], &company),
            build_item(item_type::TERRAIN, 2, [0; 4], &terrain_item_fields(LEGACY_TERRAIN_FIXED_BYTES)),
        ];
        let parsed = parse(&build_sector(901, &items, &[])).unwrap();
        let ItemData::Company { dlc_guard, company, prefab, node } = parsed.items[0].data else { panic!() };
        assert_eq!((dlc_guard, company, prefab, node), (4, 0xC0, 0xC2, 0xC3));
        // 其地形按長度跳過，檔案讀到檔尾。
        assert!(matches!(parsed.items[1].data, ItemData::Other));
        // 今日的公司次序與地形長度，自 903 起。
        let today = [build_item(item_type::TERRAIN, 2, [0; 4], &terrain_item_fields(0xEE))];
        assert!(parse(&build_sector(903, &today, &[])).is_ok());
        assert!(parse(&build_sector(901, &today, &[])).is_err());
    }

    /// 不可能是包圍盒的盒子（非有限數、最小大於最大、超出遊戲可達範圍）
    /// 是損壞項目，一律拒絕：地圖的整體範圍由各道路的盒子推算。
    /// 真實的盒子照常讀入。
    #[test]
    fn 不成立的包圍盒被拒絕() {
        let with_box = |corners: [f32; 4]| {
            let mut data = map_area_item(&[1], 0, 0);
            // 類型與 uid 之後：最小 x、y、z，再兩個值，最大 x、y、z。
            data[12..16].copy_from_slice(&corners[0].to_le_bytes());
            data[20..24].copy_from_slice(&corners[1].to_le_bytes());
            data[32..36].copy_from_slice(&corners[2].to_le_bytes());
            data[40..44].copy_from_slice(&corners[3].to_le_bytes());
            parse(&build_sector(SUPPORTED_VERSION, &[data], &[]))
        };
        for corners in [[10.0, 20.0, 30.0, 40.0], [-168_612.0, 0.0, 1_500_000.0, 1.0], [5.0, 5.0, 5.0, 5.0]] {
            assert_eq!(with_box(corners).unwrap().items[0].bounds, corners);
        }
        for corners in [
            [f32::NAN, 0.0, 1.0, 1.0],
            [0.0, 0.0, f32::INFINITY, 1.0],
            [10.0, 0.0, 5.0, 1.0],
            [0.0, 0.0, 1.0, 1e30],
            [-1e8, 0.0, 1.0, 1.0],
        ] {
            let error = with_box(corners).unwrap_err();
            assert!(matches!(error, SectorError::Box { offset: 0x14, .. }), "{corners:?}: {error:?}");
        }
    }

    /// 不可能是長度的儲存長度（小於零、非有限數）是損壞項目，一律拒絕：
    /// 它決定繪製時生成的點數。零與任何真實長度照常讀入。
    #[test]
    fn 不成立的長度被拒絕() {
        let with_length = |length: f32| {
            let mut fields = terrain_item_fields(0xEE);
            fields[16 + 24..16 + 28].copy_from_slice(&length.to_le_bytes()); // 節點與其偏移之後
            parse(&build_sector(SUPPORTED_VERSION, &[build_item(item_type::TERRAIN, 2, [0; 4], &fields)], &[]))
        };
        for length in [0.0, 120.5, 5453.7] {
            let parsed = with_length(length).unwrap();
            let ItemData::Terrain { research, .. } = &parsed.items[0].data else { panic!() };
            assert_eq!(research.length, length);
        }
        for length in [-1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let error = with_length(length).unwrap_err();
            assert!(matches!(error, SectorError::Length { offset: 0x14, .. }), "{length}: {error:?}");
        }
    }

    #[test]
    fn 讀入九百版之前的公司及其六份停車位清單() {
        // 如 TruckersMP 總部分區的版本（898）：公司、所屬城市、預製件、節點，
        // 其後六份節點清單，各自帶計數。
        let mut company = Vec::new();
        for value in [0xC0u64, 0xC1, 0xC2, 0xC3] {
            company.extend(value.to_le_bytes());
        }
        for spots in [2u32, 0, 1, 0, 0, 3] {
            company.extend(spots.to_le_bytes());
            company.extend(vec![0u8; spots as usize * 8]);
        }
        let items = [build_item(item_type::COMPANY, 1, [0, 4, 0, 0], &company), map_area_item(&[1], 0, 0)];
        let parsed = parse(&build_sector(898, &items, &[])).unwrap();
        let ItemData::Company { dlc_guard, company, prefab, node } = parsed.items[0].data else { panic!() };
        assert_eq!((dlc_guard, company, prefab, node), (4, 0xC0, 0xC2, 0xC3));
        // 緊隨其後的項目位置找得準。
        assert!(matches!(parsed.items[1].data, ItemData::MapArea { .. }));
        // 若按 900 的排布讀（單一份、每筆十二位元組），長度對不上。
        assert!(parse(&build_sector(900, &items, &[])).is_err());
    }

    #[test]
    fn 按版本跳過環境區域() {
        // 901 之前二十位元組，自 901 起三十六位元組；其後的地圖區域兩種情況都讀得到。
        for (version, size) in [(900, 20), (901, 36), (SUPPORTED_VERSION, 36)] {
            let items = [build_item(item_type::ENVIRONMENT_AREA, 1, [0; 4], &vec![0; size]), map_area_item(&[1], 3, 0)];
            let parsed = parse(&build_sector(version, &items, &[])).unwrap();
            assert!(matches!(parsed.items[1].data, ItemData::MapArea { color: 3, .. }), "{version}");
        }
        // 用另一種長度讀，長度對不上。
        let at_900 = [build_item(item_type::ENVIRONMENT_AREA, 1, [0; 4], &[0; 20]), map_area_item(&[1], 3, 0)];
        assert!(parse(&build_sector(901, &at_900, &[])).is_err());
    }

    #[test]
    fn 讀入舊地圖模組的空佔位分區() {
        // 自 891 起：項目、節點、子項目皆無（二十八位元組）。
        let since_891 = build_sector(898, &[], &[]);
        assert_eq!(since_891.len(), 28);
        assert!(parse(&since_891).unwrap().items.is_empty());
        // 891 之前沒有子項目計數（二十四位元組）。
        let mut before = since_891[..24].to_vec();
        before[..4].copy_from_slice(&888u32.to_le_bytes());
        assert!(parse(&before).unwrap().items.is_empty());
        // 計數之後還有東西：便不是空分區。
        let mut longer = before.clone();
        longer.extend([0; 4]);
        assert_eq!(parse(&longer).unwrap_err(), SectorError::UnsupportedVersion(888));
    }

    #[test]
    fn 拒絕其他版本與不認識的項目() {
        // 895 之前只接受空分區：有內容的一律不讀。
        let with_an_item = build_sector(894, &[map_area_item(&[1], 0, 0)], &[]);
        assert_eq!(parse(&with_an_item).unwrap_err(), SectorError::UnsupportedVersion(894));
        assert_eq!(parse(&build_sector(908, &[], &[])).unwrap_err(), SectorError::UnsupportedVersion(908));
        let unknown = build_sector(SUPPORTED_VERSION, &[build_item(99, 1, [0; 4], &[])], &[]);
        assert_eq!(parse(&unknown).unwrap_err(), SectorError::UnknownItemType { item_type: 99, offset: 0x14 });
    }

    #[test]
    fn 回報截斷的檔案() {
        let mut data = build_sector(SUPPORTED_VERSION, &[map_area_item(&[1, 2], 0, 0)], &[]);
        data.truncate(data.len() - 12);
        assert!(matches!(parse(&data), Err(SectorError::OutOfBounds(_))));
    }

    #[test]
    fn 版本邊界與巢狀量度的範圍外回傳() {
        // 下限版本本身照常讀取；上限加一拒絕。
        assert!(parse(&build_sector(OLDEST_VERSION, &[], &[])).unwrap().items.is_empty());
        assert_eq!(
            parse(&build_sector(SUPPORTED_VERSION + 1, &[], &[])).unwrap_err(),
            SectorError::UnsupportedVersion(SUPPORTED_VERSION + 1)
        );
        // 巢狀量度遇範圍外版本不讀內容，直接回傳零，即使檔案中有項目。
        let below = build_sector(OLDEST_VERSION - 1, &[map_area_item(&[1], 0, 0)], &[]);
        assert_eq!(compound_nesting(&below).unwrap(), 0);
        let above = build_sector(SUPPORTED_VERSION + 1, &[map_area_item(&[1], 0, 0)], &[]);
        assert_eq!(compound_nesting(&above).unwrap(), 0);
        // 範圍內但沒有複合項目：深度為零。
        let flat = build_sector(SUPPORTED_VERSION, &[map_area_item(&[1], 0, 0)], &[]);
        assert_eq!(compound_nesting(&flat).unwrap(), 0);
    }

    #[test]
    fn 空檔與未完標頭被回報為越界() {
        assert!(matches!(parse(&[]), Err(SectorError::OutOfBounds(_))));
        assert!(matches!(parse(&[0x8b, 0x03]), Err(SectorError::OutOfBounds(_))));
        // 版本正確但標頭未完。
        assert!(matches!(parse(&SUPPORTED_VERSION.to_le_bytes()), Err(SectorError::OutOfBounds(_))));
    }

    #[test]
    fn 包圍盒恰在可達上限時成立_超出即拒絕() {
        let with_box = |corners: [f32; 4]| {
            let mut data = map_area_item(&[1], 0, 0);
            data[12..16].copy_from_slice(&corners[0].to_le_bytes());
            data[20..24].copy_from_slice(&corners[1].to_le_bytes());
            data[32..36].copy_from_slice(&corners[2].to_le_bytes());
            data[40..44].copy_from_slice(&corners[3].to_le_bytes());
            parse(&build_sector(SUPPORTED_VERSION, &[data], &[]))
        };
        // 上限本身（2^24 米）成立。
        let at_limit = [-16_777_216.0, -16_777_216.0, 16_777_216.0, 16_777_216.0];
        assert_eq!(with_box(at_limit).unwrap().items[0].bounds, at_limit);
        // 超出上限的下一個可表示值被拒絕。
        let error = with_box([0.0, 0.0, 16_777_218.0, 1.0]).unwrap_err();
        assert!(matches!(error, SectorError::Box { offset: 0x14, .. }), "{error:?}");
    }

    #[test]
    fn 負零長度視為零而成立() {
        let mut fields = terrain_item_fields(0xEE);
        fields[16 + 24..16 + 28].copy_from_slice(&(-0.0f32).to_le_bytes());
        let parsed = parse(&build_sector(
            SUPPORTED_VERSION,
            &[build_item(item_type::TERRAIN, 2, [0; 4], &fields)],
            &[],
        ))
        .unwrap();
        let ItemData::Terrain { research, .. } = &parsed.items[0].data else { panic!() };
        assert_eq!(research.length, 0.0);
    }
}
