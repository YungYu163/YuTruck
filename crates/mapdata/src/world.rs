//! 世界語意層：把遊戲檔案裏分散的定義與地圖扇區，整理成繪圖與路線規劃可直接查用的結構。
//!
//! 本模組分兩半：前半是「定義表」（道路外觀、預製件、城市、公司、水體、建築等，
//! 全部以 token 為鍵）；後半是「地圖本體」（逐扇區讀入的物件與節點）。
//! 兩半之間只靠 token 互相引用，不保存原始檔案內容。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::data::{self, DataOwner, PrefabData, RoadTerrain};
use crate::files::{FileError, GameFiles};
use crate::pmd::Pmd;
use crate::prefab::{self, Prefab};
use crate::sector::{self, Item, ItemData, Node, SectorError};
use crate::sii;
use crate::token::{string_to_token, token_to_string};

// ---------------------------------------------------------------------------
// 道路分級與外觀
// ---------------------------------------------------------------------------

/// 地圖上道路的繪製等級；變體順序即等級高低，`Ord` 比較靠它挑「最忙」的車道。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RoadClass {
    /// 小徑、服務道、泥路：沒有常規車流。
    Minor,
    Local,
    /// 快速道路：快，但未到高速公路級別。
    Trunk,
    Motorway,
    Rail,
}

impl RoadClass {
    /// 對外（頁面／匯出）用的等級名稱。
    pub fn name(self) -> &'static str {
        match self {
            Self::Minor => "minor",
            Self::Local => "local",
            Self::Trunk => "trunk",
            Self::Motorway => "motorway",
            Self::Rail => "rail",
        }
    }

    /// 該等級典型道路的闊度（米）。遠景看不清車道時，道路就按這個闊度畫；
    /// 頁面亦以此為各等級在螢幕上的尺寸基準。
    pub fn typical_width(self) -> f32 {
        match self {
            Self::Minor => 6.0,
            Self::Local => 8.0,
            Self::Trunk => 12.0,
            Self::Motorway => 16.0,
            Self::Rail => 4.0,
        }
    }
}

/// 一種道路外觀（`road.*` 定義）整理後的樣子。
#[derive(Clone, Copy, Debug)]
pub struct RoadLook {
    pub class: RoadClass,
    /// 雙向合計的車道數。
    pub lanes: u32,
    /// 節點線左邊的車道數（定義 `lanes_left`，只計本等級；舊式外觀為 0）。
    pub left_lanes: u32,
    /// 節點線右邊的車道數（定義 `lanes_right`，只計本等級；舊式外觀為 0）。
    pub right_lanes: u32,
    /// 逐條車道中心離節點線的右偏（米，左負右正，含 `road_offset`
    /// 與逐條橫移；最多八條，`lane_centre_count` 為有效條數）。
    /// 行車線探針用：證明左右語意後，虛線位置由此推。
    pub lane_centres: [f32; 8],
    pub lane_centre_count: u8,
    /// 雙向之間的間隔（中央分隔帶）闊度，米。
    pub offset: f32,
    /// 遊戲本身不顯示的道路（定義裏 `invisible: true`，例如 `road.blke_40`）：
    /// 車流與導航可以用，但玩家在地圖上不應看見它是一段路。
    pub invisible: bool,
    /// 私人路段：每條車道都是 `traffic_lane.no_vehicles`（如 `road.template48`），
    /// 即遊戲 `traffic_rule.private_area` 的範圍——車廠、酒店、服務區的出入口道。
    /// 這類路照畫，但路線只應為了抵達或離開其上的地點而走它，不應穿過去抄捷徑。
    pub no_vehicles: bool,
}

/// 地圖上一條車道的闊度（米）。
pub const LANE_WIDTH: f32 = 4.0;

impl RoadLook {
    /// 繪製時的路面闊度（米）：雙向車道合計，不含中央間隔；至少按一條車道計。
    pub fn width(&self) -> f32 {
        self.lanes.max(1) as f32 * LANE_WIDTH
    }
}

// ---------------------------------------------------------------------------
// 定義表
// ---------------------------------------------------------------------------

/// 城市定義（`city_data`）。
#[derive(Clone, Debug)]
pub struct City {
    /// 城市以自身語言與文字寫的名字（遊戲的 `city_name`）。
    pub name: String,
    /// 人口；遊戲沒有給的少數地點（港口、邊境口岸）為 0。
    pub population: u32,
    /// 玩家語言的城市名，是指向遊戲文本的參照（形如 `@@varna@@`，見 [`crate::locale`]）。
    pub localized: Option<String>,
}

/// 號誌設定檔（`tr_sem_prof.*`）一個編號的種類，取自其 `type` 陣列
/// （SCS 官方文件列出的值）：真交通燈、只作視覺模型的裝飾燈、相位
/// 交通燈、閘口欄杆，以及其餘未識別者。紅綠燈位置收真燈、裝飾燈與
/// 相位燈，閘口與未識別者排除並計數。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemaphoreKind {
    /// `traffic_light`、`traffic_light_blockable`（道路工程單線）、
    /// `traffic_light_major`、`traffic_light_minor`。
    TrafficLight,
    /// `model_only`：只是真號誌的視覺模型，本身不管車道。
    ModelOnly,
    /// 相位號誌（`2ph`／`3ph` 等）：定義只有時序、無 `type`、無
    /// model，靠名稱相位模式辨認。2026-12-24 晚實機兩面證據：
    /// 納入顯示會在無燈路口出假標記，但整批剔除後瑞典真燈路口
    /// 亦消失——phase 在至少瑞典是真車輛紅綠燈，實體燈柱模型
    /// 由 prefab 放置、profile 只管時序，「無 model 即無實體」
    /// 結論已被實機推翻。故恢復顯示為底線，假陽性靠 area.rs
    /// 的路口成組次級篩選壓制。
    PhaseLight,
    /// `barrier_distance`、`barrier_manual`：收費亭、邊境閘等欄杆。
    Barrier,
    /// 未識別的 `type` 值，或設定檔沒有給 `type`。
    Other,
}

impl SemaphoreKind {
    fn of_type(value: &str) -> Self {
        let value = value.trim();
        // traffic_light_virtual 是虛擬號誌：只管 AI、無實體燈柱，
        // 顯示出來即假陽性，歸 Other 排除（不可被 starts_with 吞入）。
        if value == "traffic_light_virtual" {
            Self::Other
        } else if value.starts_with("traffic_light") {
            Self::TrafficLight
        } else if value == "model_only" {
            Self::ModelOnly
        } else if value.starts_with("barrier") {
            Self::Barrier
        } else {
            Self::Other
        }
    }
}

/// 號誌設定檔分類的診斷計數：地圖匯出時寫進診斷檔，實機對照覆蓋率用。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SemaphoreDiagnostics {
    /// 見到的設定檔名稱（不含國家後綴）數目。
    pub profiles: usize,
    /// 有不帶國家後綴的基礎定義者。
    pub base_profiles: usize,
    /// 只有國家變體（`tr_sem_prof.<名>.<國家>`）、靠變體分類者。
    pub variant_only_profiles: usize,
    /// 國家變體之間 `type` 不一致、無法確定種類而整份排除者。
    pub ambiguous_profiles: usize,
    /// `type` 靠 `inherited` 父設定檔取得者。
    pub inherited_type_profiles: usize,
    /// 已分類設定檔的 `type` 值分佈（每個編號計一次）。
    pub type_counts: BTreeMap<String, usize>,
    /// `type` 為空（歸 Other）的設定檔詳情：名稱、inherited 原文、屬性鍵，
    /// 供診斷檔定位是繼承斷鏈、部分覆寫還是本來無 type。
    pub other_profile_details: Vec<String>,
    /// 相位設定檔詳情：名稱、cycle／interval／stop_distance 原文，
    /// 供診斷檔分列 phase 數量與時序值分佈，定位真燈與假陽性
    /// 是否可由時序值區別。
    pub phase_profile_details: Vec<String>,
}

/// 全部定義表。鍵一律是 token；查不到即代表該定義不存在，呼叫方自行決定如何降級。
#[derive(Default)]
pub struct Definitions {
    pub road_looks: HashMap<u64, RoadLook>,
    /// 預製件模型 token → 其描述檔路徑。
    pub prefab_paths: HashMap<u64, String>,
    /// 預製件模型 token → 其模型描述檔路徑（`.pmd`，旁邊有 `.pmg`）：
    /// 地點的建築是其預製件模型的一部分，建築處理那邊要用到。
    pub prefab_models: HashMap<u64, String>,
    /// 城市 token → 城市定義。
    pub cities: HashMap<u64, City>,
    /// 公司 token（`company.permanent.*`）→ 遊戲顯示的名稱
    /// （`@@key@@` 參照要再去遊戲文本查，見 [`crate::locale`]）。
    pub companies: HashMap<u64, String>,
    /// 渡輪港／火車站 token（`ferry.*`）→ 遊戲顯示的名稱，處理方式同公司。
    pub ferries: HashMap<u64, String>,
    /// 屬於水體的地形材質（海、湖、河）：塗上這種材質的地形就是水面。
    pub water_materials: HashSet<u64>,
    /// 地形剖面 token → 地形側面的形狀。
    pub terrain_profiles: HashMap<u64, TerrainProfile>,
    /// 模型 token（`model.*`）→ 它是哪種建築，只收判定為建築的模型（[`building_kind`]）。
    pub buildings: HashMap<u64, BuildingModel>,
    /// 模型 token → 檔案路徑，只收「按存放位置可能是地標」的模型
    /// （ATS 的地標要等放置位置確定後才挑，見 landmarks 模組）。
    pub landmark_candidates: HashMap<u64, String>,
    /// 曲線模型 token（`curve.*`）→ 結構組：沿曲線圍繞建築重複鋪設的牆身
    /// （如 `/model2/building/shop/structure_set_*`）。
    pub structure_sets: HashMap<u64, StructureSet>,
    /// 定義為隧道的欄杆 token（`railing.*` 且 `tunnel: true`：沿路的牆與頂）：
    /// 帶這種欄杆的道路就是隧道。
    pub tunnel_railings: HashSet<u64>,
    /// 屬於閘口的信號燈剖面（`tr_sem_prof.*`，鍵是前綴之後部分的 token）：
    /// 類型為 `barrier_*` 者（收費站、邊境閘、距離／加油站閘，含繼承而來者）。
    /// 路線穿過它即代表要駛過該收費亭或閘口（[`crate::prefab::Prefab::passes_barrier`]）。
    pub barriers: HashSet<u64>,
    /// 號誌設定檔 token → 各編號的種類（`type` 陣列，編號作索引；
    /// 編號超出陣列時用最後一個值，SCS 官方文件的規則）。
    /// 國家變體的處理見 [`load_semaphores`]。
    pub semaphore_kinds: HashMap<u64, Vec<SemaphoreKind>>,
    /// 上述分類的診斷計數（見 [`SemaphoreDiagnostics`]）。
    pub semaphore_diagnostics: SemaphoreDiagnostics,
    /// 屬於隧道的曲線模型 token（`curve.*`，見 [`tunnel_curve`]）：
    /// 新版地圖（伊比利亞、巴爾幹、希臘、北歐）用這種管狀模型沿路鋪成隧道。
    pub tunnel_curves: HashSet<u64>,
    /// 帶水體的曲線模型：河流（[`crate::surface::find_water`]）。
    pub water_curves: HashMap<u64, WaterCurve>,
    /// 帶水體的模型（`model.*`）：泳池、噴泉，以及其檔案路徑。
    pub water_models: HashMap<u64, String>,
    /// 全部模型 token（`model.*`）→ model_desc 路徑（測速探針三 builder 64：
    /// buildings 只收建築子集，探針要全名解析故全收；只計數枚舉用）。
    pub model_paths: HashMap<u64, String>,
    /// 全部曲線模型 token（`curve.*`）→ model_desc 路徑（同上）。
    pub curve_paths: HashMap<u64, String>,
    /// 全部路牌 token（`sign.*`，/def/world/sign*.sii 的 sign_model）
    /// → model_desc 路徑（builder 80）。RoadSide 實例的 model 欄是
    /// sign 命名空間，此前未載入，探針以 model_paths 解析造成命名
    /// 空間碰撞（sign 1130 誤解析成貨船模型）。
    pub sign_paths: HashMap<u64, String>,
    /// 路牌 token → sign_name（編輯器顯示名，如測速牌真名）。
    pub sign_names: HashMap<u64, String>,
}

/// 曲線模型裏水體橫向伸展的範圍（x 的最小與最大值）：逐變體一份，另加全部變體的總範圍。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterCurve {
    pub variations: HashMap<u64, (f32, f32)>,
    pub whole: (f32, f32),
}

/// 結構組（路徑點名為結構組的曲線模型）：模型檔案，以及每個變體的部件
/// （變體 token → 部件名 token 清單，如 `win | center9 : 1.0` 取 `center9`）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StructureSet {
    pub path: String,
    pub variations: HashMap<u64, Vec<u64>>,
}

/// 是建築的模型：檔案路徑（如 `/model2/building/flats/….pmd`）與種類。
#[derive(Clone, Debug, PartialEq)]
pub struct BuildingModel {
    pub path: String,
    pub kind: BuildingKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildingKind {
    Building,
    /// 城市自己的地標（`/model2/landmark/<city>/…`）。
    Landmark,
    /// 邊境口岸或加油站罩着車道的頂棚：要畫，但貨車駛到其下時不畫。
    Canopy,
}

/// 地形側面的形狀：由內緣向外一排排的闊度，以及每排內緣處的地面高度
/// （兩者最後一個值都向外重複延伸）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerrainProfile {
    pub steps: Vec<f32>,
    pub heights: Vec<f32>,
}

// ---------------------------------------------------------------------------
// 按路徑判定模型性質
// ---------------------------------------------------------------------------

/// 建築模型所在的資料夾名（出現在路徑任何一層都算）：遊戲的
/// （`model2/building/flats`、`model2/mid_city_buildings`、`model2/warehouse`）
/// 與地圖 MOD 的（ProMods：`model/flint/building/belgium`、`model/general/house` 等）。
const BUILDING_DIR_NAMES: &[&str] = &[
    "building",
    "buildings",
    "mid_city_buildings",
    "house",
    "houses",
    "big_house",
    "apartement",
    "apartment",
    "flats",
    "warehouse",
];

/// 無論在哪一層出現都代表「不是建築」的資料夾名（即使上層有建築資料夾也一樣）。
const EXCLUDED_DIR_NAMES: &[&str] =
    &["props", "vehicle", "sign", "road", "bridge", "rock", "panorama", "billboard", "bus_stops", "tunnels", "gates"];

/// 把路徑拆成（資料夾清單， 檔名）：先去掉開頭的斜線，最後一段是檔名。
/// 路徑為空時檔名是空字串、資料夾清單為空，呼叫方的判定自然不成立。
fn split_path(path: &str) -> (Vec<&str>, &str) {
    let mut segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let file = segments.pop().unwrap_or("");
    (segments, file)
}

/// 資料夾清單裏是否出現 `names` 中任何一個。
fn dirs_contain(dirs: &[&str], names: &[&str]) -> bool {
    dirs.iter().any(|dir| names.contains(dir))
}

/// 曲線模型是否為結構組的牆身（檔案名 `structure_set_*`：倉庫、商場、車廠的牆），
/// 圍合起來便成一座建築。不算它的屋頂與屋頂細節（`structure_set_roofs_01`、
/// `…_roof_details_…`）、地下部分（`structure_set_underground_*`），
/// 也不算道具（`props/street/structure_set_arch_01_gr`）。
pub fn wall_set(path: &str) -> bool {
    let (dirs, file) = split_path(path);
    file.starts_with("structure_set")
        && !file.contains("roof")
        && !file.contains("underground")
        && !dirs_contain(&dirs, EXCLUDED_DIR_NAMES)
}

/// 曲線模型是否為隧道的一部分，按檔案判定：在 `tunnel` 資料夾裏或名字帶 tunnel
/// （`/model2/tunnel/ibe_hw2_one_way_round_tunnel.pmd`、
/// `/model2/landmark/veliko_tunnel_bg_blke.pmd` 等）；
/// 沿隧道內側鋪的燈與道具亦包括在內（`tunnel/tunnel_light_01_poc`）。
pub fn tunnel_curve(path: &str) -> bool {
    path.contains("tunnel")
}

/// 按模型檔案的資料夾判定它是哪種建築（模型的 `category` 只是所屬 DLC，幫不上忙）：
/// 住宅、公寓、商店、辦公、工業、倉庫、遠近村莊、地標，以及邊境口岸與加油站的頂棚。
/// 不算道具、背景板（`panorama`）、岩石、閘門、巴士站、車輛。
/// 路徑每一層資料夾都算，不只第一層：地圖 MOD 會把自己的模型放在作者資料夾之下多一層
/// （ProMods 的 `model/flint/building/…`）。只點名作者或地點的資料夾
/// （`model2/ted/az`、`model/germany/frankfurt`）不說明甚麼，一律不收。
/// 結構組的部件若被當成獨立模型放置（如屋頂上的 `structure_set_roof_details_01_at`），
/// 它隨所屬結構組的建築一起畫（[`wall_set`]），不單獨處理。
pub fn building_kind(path: &str) -> Option<BuildingKind> {
    let (dirs, file) = split_path(path);
    if !matches!(dirs.first(), Some(&"model") | Some(&"model2")) || file.starts_with("structure_set") {
        return None;
    }
    if dirs_contain(&dirs, EXCLUDED_DIR_NAMES) {
        None
    } else if dirs_contain(&dirs, &["landmark"]) {
        Some(BuildingKind::Landmark)
    } else if dirs_contain(&dirs, &["border_crossing", "gas_station"]) {
        Some(BuildingKind::Canopy)
    } else if dirs_contain(&dirs, BUILDING_DIR_NAMES) || dirs.iter().any(|dir| dir.starts_with("village")) {
        Some(BuildingKind::Building)
    } else {
        None
    }
}

/// 解析曲線模型定義裏的變體清單：每行形如 `name | part : weight | part : weight…`，
/// 取變體名與各部件名（權重丟棄）。只有數目、沒有部件的第一行不算變體。
fn parse_curve_variations(unit: &sii::Unit) -> HashMap<u64, Vec<u64>> {
    unit.all("variation")
        .filter_map(|line| {
            let mut fields = line.trim_matches('"').split('|').map(str::trim);
            let name = string_to_token(fields.next()?)?;
            let parts: Vec<u64> =
                fields.filter_map(|part| string_to_token(part.split(':').next()?.trim())).collect();
            (!parts.is_empty()).then_some((name, parts))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 載入定義表
// ---------------------------------------------------------------------------

/// 讀入地圖需要的全部定義。每種定義有一個基礎檔（如 `/def/world/road_look.sii`）
/// 加上 DLC 與 MOD 的擴充檔（`/def/world/road_look.<id>.sii`），由 `read_family` 一併讀。
/// 各子載入器的呼叫次序即檔案讀取次序，不要隨意調換。
pub fn load_definitions(files: &GameFiles) -> Result<Definitions, FileError> {
    let mut defs = Definitions::default();
    load_road_looks(files, &mut defs)?;
    load_semaphores(files, &mut defs)?;
    load_prefab_paths(files, &mut defs)?;
    load_water_materials(files, &mut defs)?;
    load_terrain_profiles(files, &mut defs)?;
    load_building_models(files, &mut defs)?;
    load_curve_models(files, &mut defs)?;
    load_sign_models(files, &mut defs)?;
    load_tunnel_railings(files, &mut defs)?;
    load_companies(files, &mut defs)?;
    load_ferries(files, &mut defs)?;
    load_cities(files, &mut defs)?;
    Ok(defs)
}

/// 去掉定義值兩端的引號（路徑類的值在 sii 裏常被引號包住）。
fn unquote(value: &str) -> &str {
    value.trim_matches('"')
}

/// 名稱去掉指定前綴後轉成 token；前綴對不上或轉不成 token 都是 `None`。
fn token_suffix(name: &str, prefix: &str) -> Option<u64> {
    string_to_token(name.strip_prefix(prefix)?)
}

fn load_road_looks(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    for unit in sii::read_family(files, "/def/world", "road_look")? {
        if let Some(token) = token_suffix(&unit.name, "road.") {
            defs.road_looks.insert(token, parse_road_look(&unit));
        }
    }
    Ok(())
}

/// 號誌設定檔分類：閘口集合與各設定檔各編號的種類，一併由
/// `semaphore_profile` 家族讀出。
///
/// 遊戲找設定檔時先找國家變體 `tr_sem_prof.<名>.<國家>`，找不到才用
/// 不帶後綴的基礎定義（SCS 官方文件）。預製件只記設定檔名、不記國家，
/// 而地圖節點的國家 id 與後綴代碼之間沒有自家可核實的對照表，因此：
/// 有基礎定義便用基礎定義（與遊戲 fallback 一致）；只有國家變體時，
/// 全部變體 `type` 一致才採用其分類，不一致便整份排除並計入診斷，
/// 不猜哪個國家。`type` 缺席時沿 `inherited` 父設定檔追溯。
fn load_semaphores(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    let profiles = sii::read_family(files, "/def/world", "semaphore_profile")?;
    let (kinds, barriers, diagnostics) = classify_semaphores(&profiles);
    defs.semaphore_kinds = kinds;
    defs.barriers = barriers;
    defs.semaphore_diagnostics = diagnostics;
    Ok(())
}

/// [`load_semaphores`] 的純分類部分：輸入設定檔 unit 清單，輸出
/// （設定檔 token → 各編號種類、閘口設定檔集合、診斷計數）。
/// 同名 unit 後讀的覆蓋先讀的（DLC／MOD 擴充檔的次序由 `read_family` 保證）。
/// 相位交通燈設定檔名：數字＋`ph` 開頭（2ph、3ph、2phm、2ph5o…）。
fn is_phase_profile_name(profile: &str) -> bool {
    let digits = profile.chars().take_while(|c| c.is_ascii_digit()).count();
    digits > 0 && profile[digits..].starts_with("ph")
}

fn classify_semaphores(
    profiles: &[sii::Unit],
) -> (HashMap<u64, Vec<SemaphoreKind>>, HashSet<u64>, SemaphoreDiagnostics) {
    // 全名 → unit（後者覆蓋前者）。
    let mut by_full_name: HashMap<&str, &sii::Unit> = HashMap::new();
    for unit in profiles {
        by_full_name.insert(unit.name.as_str(), unit);
    }
    // 設定檔名 → (基礎 unit, 國家變體 unit 清單)。
    let mut grouped: BTreeMap<&str, (Option<&sii::Unit>, Vec<&sii::Unit>)> = BTreeMap::new();
    for unit in by_full_name.values() {
        let Some(rest) = unit.name.strip_prefix("tr_sem_prof.") else { continue };
        // 車道引用的設定檔是單一 token（token 不能含點），故名稱第一段
        // 才是設定檔名，其後整段是變體後綴（國家代碼或 MOD 長後綴皆然）。
        // builder 50 曾改以最後一段兩字母判國家、其餘當含點完整名，
        // 結果長後綴變體（rb_2x2.*、belfast_3.* 等）整份對不上 token，
        // excludedMissingProfile 反升 101 條；現回復第一段分組。
        match rest.split_once('.') {
            None => grouped.entry(rest).or_default().0 = Some(unit),
            Some((profile, _suffix)) => grouped.entry(profile).or_default().1.push(unit),
        }
    }

    // 一個 unit 的 `type` 值清單：自己沒有便沿 inherited 追溯（防循環，上限八層）。
    let type_values = |unit: &sii::Unit| -> (Vec<String>, bool) {
        let mut current = unit;
        for depth in 0..8 {
            let values: Vec<String> = current.all("type").map(|value| value.trim().to_owned()).collect();
            if !values.is_empty() {
                return (values, depth > 0);
            }
            // inherited 原文可能是全名、短名或帶引號，逐一嘗試對照。
            let parent = current.get("inherited").and_then(|name| {
                let name = name.trim().trim_matches('"');
                by_full_name
                    .get(name)
                    .or_else(|| by_full_name.get(format!("tr_sem_prof.{name}").as_str()))
                    .or_else(|| {
                        name.rsplit_once('.')
                            .and_then(|(_, last)| by_full_name.get(format!("tr_sem_prof.{last}").as_str()))
                    })
            });
            let Some(parent) = parent else {
                return (Vec::new(), depth > 0);
            };
            current = parent;
        }
        (Vec::new(), true)
    };

    let mut kinds: HashMap<u64, Vec<SemaphoreKind>> = HashMap::new();
    let mut barriers: HashSet<u64> = HashSet::new();
    let mut diagnostics = SemaphoreDiagnostics::default();
    for (profile, (base, variants)) in &grouped {
        diagnostics.profiles += 1;
        let chosen: Option<(Vec<String>, bool)> = if let Some(unit) = base {
            diagnostics.base_profiles += 1;
            Some(type_values(unit))
        } else if variants.is_empty() {
            None
        } else {
            let mut resolved = variants.iter().map(|unit| type_values(unit));
            let first = resolved.next().unwrap_or_default();
            if resolved.all(|values| values.0 == first.0) {
                diagnostics.variant_only_profiles += 1;
                Some(first)
            } else {
                diagnostics.ambiguous_profiles += 1;
                None
            }
        };
        let Some(token) = string_to_token(profile) else { continue };
        let Some((values, inherited)) = chosen else {
            // 國家變體整體不一致時逐編號取共識：全部變體在該編號
            // 一致才採用，否則該編號歸 Other，不猜國家、亦不整份
            // 吞掉各國都認同的真燈。
            let variant_values: Vec<Vec<String>> =
                variants.iter().map(|unit| type_values(unit).0).collect();
            let width = variant_values.iter().map(Vec::len).max().unwrap_or(0);
            let consensus: Vec<SemaphoreKind> = (0..width)
                .map(|id| {
                    let mut agreed: Option<SemaphoreKind> = None;
                    for values in &variant_values {
                        let kind = values
                            .get(id)
                            .or_else(|| values.last())
                            .map(|value| SemaphoreKind::of_type(value))
                            .unwrap_or(SemaphoreKind::Other);
                        match agreed {
                            None => agreed = Some(kind),
                            Some(seen) if seen == kind => {}
                            Some(_) => return SemaphoreKind::Other,
                        }
                    }
                    agreed.unwrap_or(SemaphoreKind::Other)
                })
                .collect();
            if !consensus.is_empty() {
                if consensus.contains(&SemaphoreKind::Barrier) {
                    barriers.insert(token);
                }
                kinds.insert(token, consensus);
            }
            continue;
        };
        if inherited {
            diagnostics.inherited_type_profiles += 1;
        }
        for value in &values {
            *diagnostics.type_counts.entry(value.clone()).or_default() += 1;
        }
        if values.is_empty() {
            // 歸 Other 的設定檔（實機 2ph/3ph/2phm 佔九成以上）：記錄
            // 來源 unit 的 inherited 原文與屬性鍵，下一輪診斷即可判
            // 是繼承斷鏈、MOD 部分覆寫失去 type，還是本來只有時序。
            let source = base.or_else(|| variants.first().copied());
            if let Some(unit) = source {
                let mut keys: Vec<&str> = unit.attributes.iter().map(|(key, _)| key.as_str()).collect();
                keys.sort_unstable();
                keys.dedup();
                diagnostics.other_profile_details.push(format!(
                    "{} unit={} inherited={:?} keys={:?} model={:?}",
                    profile,
                    unit.name,
                    unit.get("inherited"),
                    keys,
                    unit.all("model").collect::<Vec<_>>(),
                ));
            }
        }
        // 相位號誌（2ph/3ph/2phm/2ph5o 等）：定義只有 cycle/interval
        // 時序、無 type、無 model，被逾萬條受管車道引用（2026-12-24
        // 診斷 12,660 條）。實機證明 phase 含真車輛紅綠燈（瑞典），
        // 恢復匯出顯示；var_event 帶 model，不合此式，維持 Other。
        let phase_light = values.is_empty()
            && is_phase_profile_name(profile)
            && base.or_else(|| variants.first().copied()).is_some_and(|unit| {
                unit.get("cycle").is_some()
                    && unit.get("interval").is_some()
                    && unit.all("model").next().is_none()
            });
        if phase_light {
            if let Some(unit) = base.or_else(|| variants.first().copied()) {
                diagnostics.phase_profile_details.push(format!(
                    "{} unit={} cycle={:?} interval={:?} stop_distance={:?} variants={}",
                    profile,
                    unit.name,
                    unit.all("cycle").collect::<Vec<_>>(),
                    unit.all("interval").collect::<Vec<_>>(),
                    unit.all("stop_distance").collect::<Vec<_>>(),
                    variants.len(),
                ));
            }
        }
        let profile_kinds: Vec<SemaphoreKind> = if phase_light {
            vec![SemaphoreKind::PhaseLight]
        } else if values.is_empty() {
            vec![SemaphoreKind::Other]
        } else {
            values.iter().map(|value| SemaphoreKind::of_type(value)).collect()
        };
        if profile_kinds.contains(&SemaphoreKind::Barrier) {
            barriers.insert(token);
        }
        kinds.insert(token, profile_kinds);
    }
    (kinds, barriers, diagnostics)
}

impl Definitions {
    /// 設定檔 `profile` 第 `id` 號號誌的種類：編號作 `type` 陣列索引，
    /// 超出陣列用最後一個值（SCS 官方文件）；設定檔未分類回 `None`。
    pub fn semaphore_kind(&self, profile: u64, id: u32) -> Option<SemaphoreKind> {
        let kinds = self.semaphore_kinds.get(&profile)?;
        kinds.get(id as usize).or_else(|| kinds.last()).copied()
    }
}

fn load_prefab_paths(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    for unit in sii::read_family(files, "/def/world", "prefab")? {
        if let (Some(token), Some(path)) = (token_suffix(&unit.name, "prefab."), unit.get("prefab_desc")) {
            defs.prefab_paths.insert(token, path.to_owned());
        }
        if let (Some(token), Some(path)) = (token_suffix(&unit.name, "prefab."), unit.get("model_desc")) {
            defs.prefab_models.insert(token, unquote(path).to_owned());
        }
    }
    Ok(())
}

fn load_water_materials(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    for unit in sii::read_family(files, "/def/world", "terrain_material")? {
        if let (Some(token), Some(path)) = (token_suffix(&unit.name, "terrain_mat."), unit.get("path"))
            && material_is_water(path)
        {
            defs.water_materials.insert(token);
        }
    }
    Ok(())
}

/// 地形材質（其 `.mat` 檔）是否為水：遊戲的水體材質檔名一律以 `water` 開頭
/// （`/umatlib/legacy/terrain/water/water_ocean.mat` 等）。
fn material_is_water(path: &str) -> bool {
    path.rsplit('/').next().is_some_and(|file| file.starts_with("water"))
}

fn load_terrain_profiles(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    for unit in sii::read_family(files, "/def/world", "terrain_profile")? {
        if let Some(token) = token_suffix(&unit.name, "terrain.") {
            let numbers = |key| unit.all(key).filter_map(|value| value.parse().ok()).collect();
            defs.terrain_profiles
                .insert(token, TerrainProfile { steps: numbers("step"), heights: numbers("height") });
        }
    }
    Ok(())
}

fn load_building_models(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    for unit in sii::read_family(files, "/def/world", "model")? {
        if let (Some(token), Some(path)) = (token_suffix(&unit.name, "model."), unit.get("model_desc")) {
            let path = unquote(path);
            defs.model_paths.insert(token, path.to_owned());
            if let Some(kind) = building_kind(path) {
                defs.buildings.insert(token, BuildingModel { path: path.to_owned(), kind });
            } else if crate::landmarks::candidate(path) {
                defs.landmark_candidates.insert(token, path.to_owned());
            }
        }
    }
    Ok(())
}

fn load_curve_models(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    for unit in sii::read_family(files, "/def/world", "curve_model")? {
        if let (Some(token), Some(path)) = (token_suffix(&unit.name, "curve."), unit.get("model_desc")) {
            let path = unquote(path);
            defs.curve_paths.insert(token, path.to_owned());
            if wall_set(path) {
                let set = StructureSet { path: path.to_owned(), variations: parse_curve_variations(&unit) };
                defs.structure_sets.insert(token, set);
            }
            if tunnel_curve(path) {
                defs.tunnel_curves.insert(token);
            }
        }
    }
    Ok(())
}

fn load_sign_models(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    for unit in sii::read_family(files, "/def/world", "sign")? {
        if let Some(token) = token_suffix(&unit.name, "sign.") {
            if let Some(path) = unit.get("model_desc") {
                defs.sign_paths.insert(token, unquote(path).to_owned());
            }
            if let Some(name) = unit.get("sign_name") {
                defs.sign_names.insert(token, unquote(name).to_owned());
            }
        }
    }
    Ok(())
}

fn load_tunnel_railings(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    for unit in sii::read_family(files, "/def/world", "railing")? {
        if let Some(token) = token_suffix(&unit.name, "railing.")
            && unit.get("tunnel") == Some("true")
        {
            defs.tunnel_railings.insert(token);
        }
    }
    Ok(())
}

fn load_companies(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    for unit in sii::read_family(files, "/def", "company")? {
        if let (Some(token), Some(name)) = (token_suffix(&unit.name, "company.permanent."), unit.get("name")) {
            defs.companies.insert(token, name.to_owned());
        }
    }
    Ok(())
}

fn load_ferries(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    for unit in sii::read_family(files, "/def", "ferry")? {
        let name = unit.get("ferry_name_localized").or(unit.get("ferry_name"));
        if let (Some(token), Some(name)) = (token_suffix(&unit.name, "ferry."), name) {
            defs.ferries.insert(token, name.to_owned());
        }
    }
    Ok(())
}

fn load_cities(files: &GameFiles, defs: &mut Definitions) -> Result<(), FileError> {
    for unit in sii::read_family(files, "/def", "city")? {
        if let (Some(token), Some(name)) = (token_suffix(&unit.name, "city."), unit.get("city_name")) {
            let population = unit.get("population").and_then(|value| value.parse().ok()).unwrap_or(0);
            let localized = unit.get("city_name_localized").map(str::to_owned);
            defs.cities.insert(token, City { name: name.to_owned(), population, localized });
        }
    }
    Ok(())
}

/// 把一條道路外觀定義整理成 [`RoadLook`]：等級取其車道裏最高的一級，
/// 車道數只計屬於該等級的車道（其餘如禁行車道不計入闊度）。
fn parse_road_look(unit: &sii::Unit) -> RoadLook {
    let lanes: Vec<&str> = unit.all("lanes_left").chain(unit.all("lanes_right")).collect();
    let class = lanes.iter().map(|lane| classify_lane(lane)).max();
    let invisible = unit.get("invisible") == Some("true");
    let no_vehicles = !lanes.is_empty() && lanes.iter().all(|lane| lane.starts_with("traffic_lane.no_vehicles"));
    let centres = crate::lanes::look_lanes(unit);
    let mut lane_centres = [0.0f32; 8];
    for (slot, centre) in lane_centres.iter_mut().zip(&centres) {
        *slot = *centre;
    }
    match class {
        Some(class) => RoadLook {
            class,
            lanes: lanes.iter().filter(|lane| classify_lane(lane) == class).count() as u32,
            left_lanes: unit.all("lanes_left").filter(|lane| classify_lane(lane) == class).count() as u32,
            right_lanes: unit.all("lanes_right").filter(|lane| classify_lane(lane) == class).count() as u32,
            lane_centres,
            lane_centre_count: centres.len().min(8) as u8,
            offset: unit.number("road_offset").unwrap_or(0.0),
            invisible,
            no_vehicles,
        },
        // 舊式外觀不列車道、只給尺寸：每邊每 4.5 米算一條車道。
        None => {
            let size = unit.number("road_size_left").unwrap_or(4.5) + unit.number("road_size_right").unwrap_or(4.5);
            RoadLook {
                class: RoadClass::Local,
                lanes: (size / 4.5).round().max(1.0) as u32,
                left_lanes: 0,
                right_lanes: 0,
                lane_centres,
                lane_centre_count: centres.len().min(8) as u8,
                offset: unit.number("road_offset").unwrap_or(0.0),
                invisible,
                no_vehicles,
            }
        }
    }
}

/// 一條車道（`traffic_lane.road.motorway.full_in`）反映其道路的等級：
/// ETS2 的高速公路與快速道路、ATS 的 freeway 與 divided highway（ATS 用自己的命名）。
fn classify_lane(lane: &str) -> RoadClass {
    let kind = lane.strip_prefix("traffic_lane.").unwrap_or(lane);
    if kind.starts_with("road.motorway") || kind.starts_with("road.freeway") {
        RoadClass::Motorway
    } else if kind.starts_with("road.expressway") || kind.starts_with("road.divided") {
        RoadClass::Trunk
    } else if kind.starts_with("road.local.dust") || kind.starts_with("road.local.narrow") {
        RoadClass::Minor
    } else if kind.starts_with("road.") {
        RoadClass::Local
    } else if kind.starts_with("rail.train") {
        RoadClass::Rail
    } else {
        // 電車道、行人徑、慢速道路等。
        RoadClass::Minor
    }
}

// ---------------------------------------------------------------------------
// 地圖本體
// ---------------------------------------------------------------------------

/// 一張地圖的全部扇區（如 `europe`）：`.base` 與 `.aux` 檔裏的物件與節點，
/// 以及 `.data` 檔裏的道路地形。
pub struct Map {
    pub items: Vec<Item>,
    pub nodes: HashMap<u64, Node>,
    pub road_terrain: HashMap<u64, RoadTerrain>,
    /// 每個預製件自己的資料（其外觀、其節點處的地形），以 uid 為鍵。
    pub prefab_data: HashMap<u64, PrefabData>,
    /// 繪圖用地圖裏的建築（[`load_drawn_map_telling`]）：與 `items` 分開存放、
    /// 每座只佔少數字節（一個物件的大小等於其最大種類的大小，
    /// 而 ProMods 地圖有約三十萬座建築，混在一起太浪費）。
    pub models: Vec<PlacedModel>,
    /// 繪圖用地圖裏結構組的牆身（建築處理那邊把它們拼成建築），同樣分開存放。
    pub walls: Vec<PlacedWall>,
}

/// 結構組的一段牆，照曲線物件所說：物件 uid、曲線模型與變體、兩端節點。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedWall {
    pub uid: u64,
    pub model: u64,
    pub variation: u64,
    pub start: u64,
    pub end: u64,
}

/// 放置在地圖上的一座建築，照模型物件所說：物件 uid、模型、所在節點、縮放。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedModel {
    pub uid: u64,
    pub model: u64,
    pub node: u64,
    pub scale: [f32; 3],
}

/// 讀地圖時對一個物件的處置：照收、收作建築（[`PlacedModel`]）、
/// 收作結構組牆身（[`PlacedWall`]），或丟棄。
enum Disposition {
    KeepItem,
    KeepBuilding,
    KeepWall,
    Discard,
}

/// 地圖讀不到的原因。
#[derive(Debug)]
pub enum MapError {
    File(FileError),
    /// 一個看不懂的扇區檔，以及它讀自哪個檔案庫（或資料夾）。
    Sector {
        path: String,
        from: Option<PathBuf>,
        error: SectorError,
    },
}

impl MapError {
    fn from_sector(files: &GameFiles, path: &str, error: SectorError) -> Self {
        Self::Sector { path: path.to_owned(), from: files.source(path).map(Path::to_path_buf), error }
    }
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(error) => write!(f, "{error}"),
            Self::Sector { path, from: Some(from), error } => write!(f, "{path} in {}: {error}", from.display()),
            Self::Sector { path, from: None, error } => write!(f, "{path}: {error}"),
        }
    }
}

impl std::error::Error for MapError {}

impl From<FileError> for MapError {
    fn from(error: FileError) -> Self {
        Self::File(error)
    }
}

/// 讀入一張地圖的全部扇區，按掛載結果為準（DLC 的同名扇區取代基礎遊戲的，
/// 兩者的物件都收）。
pub fn load_map(files: &GameFiles, name: &str) -> Result<Map, MapError> {
    assemble_map(files, name, None, &mut |_| {})
}

/// 匯出繪圖用的地圖：同 [`load_map`]，但只留地圖會畫的物件種類
/// （道路、預製件、地形、地圖區域、城市等）、它們用到的節點與道路地形。
/// 其餘物件（模型、標誌、植被：佔大多數，基礎遊戲 550 萬個裏有 470 萬個）
/// 在逐扇區讀入時即丟棄，只被它們用到的節點則等全部扇區讀完才丟
/// （道路的節點可能在相鄰扇區裏）。匯出會讀的東西一樣不少：
/// 它本來就跳過其餘物件，節點亦只從自己的物件去查。
pub fn load_drawn_map(files: &GameFiles, name: &str) -> Result<Map, MapError> {
    load_drawn_map_telling(files, name, &Definitions::default(), &mut |_| {})
}

/// 同 [`load_drawn_map`]，但連建築一起收（模型被 `definitions` 點名為建築的模型物件：
/// 全圖 120 萬個模型裏約四分之一；以及結構組的牆身），
/// 並在讀取途中報告進度（0 至 1，按扇區檔數計）。
pub fn load_drawn_map_telling(
    files: &GameFiles,
    name: &str,
    definitions: &Definitions,
    progress: &mut dyn FnMut(f32),
) -> Result<Map, MapError> {
    let mut map = assemble_map(files, name, Some(definitions), progress)?;
    map.items.shrink_to_fit();
    Ok(map)
}

/// 物件點名的全部節點：兩端、各個點、所在節點。
fn collect_referenced_nodes(items: &[Item]) -> HashSet<u64> {
    let mut referenced = HashSet::new();
    for item in items {
        match &item.data {
            ItemData::Road { start_node, end_node, .. }
            | ItemData::Terrain { start_node, end_node, .. }
            | ItemData::Curve { start_node, end_node, .. } => {
                referenced.insert(*start_node);
                referenced.insert(*end_node);
            }
            ItemData::Prefab { nodes, .. }
            | ItemData::MapArea { nodes, .. }
            | ItemData::Trigger { nodes, .. }
            | ItemData::TrafficRule { nodes, .. } => {
                referenced.extend(nodes.iter().copied())
            }
            ItemData::City { node, .. }
            | ItemData::Company { node, .. }
            | ItemData::Ferry { node, .. }
            | ItemData::MapOverlay { node, .. }
            | ItemData::BezierPatch { node, .. }
            | ItemData::Model { node, .. }
            | ItemData::RoadSide { node, .. } => {
                referenced.insert(*node);
            }
            ItemData::Other | ItemData::OtherProbe { .. } => {}
        }
    }
    referenced
}

/// 繪圖模式下一個物件的處置（`drawn` 為定義表）：判定次序即優先次序，
/// 水體模型先於建築判定，結構組牆身先於隧道／水體曲線判定。
fn classify_drawn_item(drawn: Option<&Definitions>, item: &Item) -> Disposition {
    match (drawn, &item.data) {
        (None, _) => Disposition::KeepItem,
        (Some(_), ItemData::Other) => Disposition::Discard,
        (Some(_), ItemData::OtherProbe { .. }) => Disposition::Discard,
        (Some(drawn), ItemData::Model { model, .. }) if drawn.water_models.contains_key(model) => {
            Disposition::KeepItem
        }
        (Some(drawn), ItemData::Model { model, .. })
            if drawn.buildings.contains_key(model) || drawn.landmark_candidates.contains_key(model) =>
        {
            Disposition::KeepBuilding
        }
        // 測速告示牌 Model 項目（builder 73）：此前一律 Discard，
        // Speed cameras 告示牌進不了數據層，builder 72 三層來源
        // 全收仍 100/119。標籤命中測速者保留供 area 收錄。
        (Some(drawn), ItemData::Model { model, .. })
            if drawn.model_paths.get(model).is_some_and(|path| {
                let n: String = path.chars().filter(|c| c.is_ascii_alphanumeric()).flat_map(|c| c.to_lowercase()).collect();
                n.contains("speedcamera") || n.contains("radar")
                    || (n.contains("camera") && n.contains("sign"))
                    || (n.contains("speed") && n.contains("sign"))
                    || (n.contains("sign") && (n.contains("uk") || n.contains("gb")))
            }) || token_to_string(*model).is_some_and(|name| {
                let n: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).flat_map(|c| c.to_lowercase()).collect();
                n.contains("speedcamera") || (n.contains("camera") && n.contains("sign"))
                    || (n.contains("speed") && n.contains("sign"))
            }) =>
        {
            Disposition::KeepItem
        }
        (Some(_), ItemData::Model { .. }) => Disposition::Discard,
        (Some(drawn), ItemData::Curve { model, .. }) if drawn.structure_sets.contains_key(model) => {
            Disposition::KeepWall
        }
        (Some(drawn), ItemData::Curve { model, .. })
            if drawn.tunnel_curves.contains(model) || drawn.water_curves.contains_key(model) =>
        {
            Disposition::KeepItem
        }
        (Some(_), ItemData::Curve { .. }) => Disposition::Discard,
        (Some(_), _) => Disposition::KeepItem,
    }
}


/// 逐扇區讀入並拼成一張地圖；給了 `drawn` 時只留地圖會畫的物件
/// （模型裏留它點名的建築、曲線裏留結構組牆身）與它們用到的節點（[`load_drawn_map`]）。
fn assemble_map(
    files: &GameFiles,
    name: &str,
    drawn: Option<&Definitions>,
    progress: &mut dyn FnMut(f32),
) -> Result<Map, MapError> {
    let dir = format!("/map/{name}");
    let (mut items, mut nodes, mut road_terrain) = (Vec::new(), NodeStore::default(), HashMap::new());
    let mut prefab_data = HashMap::new();
    let (mut models, mut walls) = (Vec::new(), Vec::new());
    // 每個道路／預製件 uid 出自哪個扇區：同一個 uid 出現在兩個扇區（兩張地圖的物件撞 uid）時，
    // 以 uid 為鍵的地形與資料只留後讀的那份。遊戲地圖與 ProMods 連同其附加包都沒有這種情況
    // （700 萬個物件查過）；真遇上時要點名記錄，不要靜默覆蓋。
    let mut data_from: HashMap<u64, String> = HashMap::new();
    let sectors: Vec<String> = files.list(&dir)?.into_iter().filter(|file| file.ends_with(".base")).collect();
    let sector_count = sectors.len();
    let mut told = 0;
    for (index, file) in sectors.into_iter().enumerate() {
        // 每讀完百分之一的扇區，報告一次。
        let hundredths = index * 100 / sector_count.max(1);
        if hundredths > told {
            told = hundredths;
            progress(index as f32 / sector_count as f32);
        }
        let base_path = format!("{dir}/{file}");
        let Some(base) = fetch_sector(files, &base_path)? else { continue };
        let owners = data_owners(&base);
        let data_path = base_path.replace(".base", ".data");
        if let Some(bytes) = files.read(&data_path)? {
            // 每條記錄屬於哪個物件，要靠 `.base` 才知道：MOD 只帶了其中一個檔就把配對弄壞了，
            // 丟棄的是這份 `.data`，並歸咎於它的掛載來源（曾歸咎於遊戲本身，
            // 結果沒有 MOD 被點名、整張地圖反而讀不到）。
            let read = data::parse(&bytes, &owners).map_err(|error| MapError::Sector {
                path: data_path.clone(),
                from: files.topmost_source(&[&base_path, &data_path]).map(Path::to_path_buf),
                error,
            })?;
            for uid in read.roads.keys().chain(read.prefabs.keys()) {
                if let Some(earlier) = data_from.insert(*uid, file.clone())
                    && earlier != file
                {
                    let why = format_args!("item {uid:x} is in {earlier} too: that one's terrain or data replaced");
                    files.note_unread(&data_path, &why);
                }
            }
            road_terrain.extend(read.roads);
            prefab_data.extend(read.prefabs);
        }
        let aux = fetch_sector(files, &base_path.replace(".base", ".aux"))?;
        let parts: Vec<sector::Sector> = [Some(base), aux].into_iter().flatten().collect();
        let mut sink = SinkBuckets { item_sink: &mut items, model_sink: &mut models, wall_sink: &mut walls };
        merge_sector_parts(&mut sink, &mut nodes, &file, parts, |item| classify_drawn_item(drawn, item));
    }
    let nodes = if drawn.is_some() {
        let mut used = collect_referenced_nodes(&items);
        used.extend(models.iter().map(|model| model.node));
        used.extend(walls.iter().flat_map(|wall| [wall.start, wall.end]));
        nodes.collect_map(|uid| used.contains(&uid))
    } else {
        nodes.collect_map(|_| true)
    };
    models.shrink_to_fit();
    walls.shrink_to_fit();
    Ok(Map {
        items,
        nodes,
        road_terrain,
        prefab_data,
        models,
        walls,
    })
}

/// `.data` 記錄的歸屬：由 `.base` 的物件判定哪些是道路的、哪些是預製件的
/// （兩者版面不同）。
fn data_owners(base: &sector::Sector) -> HashMap<u64, DataOwner> {
    base.items
        .iter()
        .filter_map(|item| match item.data {
            ItemData::Road { .. } => Some((item.uid, DataOwner::Road)),
            ItemData::Prefab { .. } => Some((item.uid, DataOwner::Prefab)),
            _ => None,
        })
        .collect()
}

/// 讀地圖時收下的東西分三桶：物件本身，以及分開存放的建築與結構組牆身。
struct SinkBuckets<'a> {
    item_sink: &'a mut Vec<Item>,
    model_sink: &'a mut Vec<PlacedModel>,
    wall_sink: &'a mut Vec<PlacedWall>,
}

/// 逐扇區讀入期間的節點存放處：每個扇區的節點原樣按批收下
/// （不為全部節點建一張大表：基礎遊戲有 750 萬個節點，雜湊表要佔一 GB，
/// 而繪圖只用其中五分之一），另記每個 uid 最新一批的位置
/// （同 uid 讀到兩次時，留最新那個，與建表時的效果相同）。
#[derive(Default)]
struct NodeStore {
    batches: Vec<Vec<Node>>,
    newest: HashMap<u64, (u32, u32)>,
}

impl NodeStore {
    fn latest_node(&self, uid: u64) -> Option<&Node> {
        self.newest.get(&uid).map(|&(batch, at)| &self.batches[batch as usize][at as usize])
    }

    /// 收下一個扇區的節點，排在先前各批之後。
    fn absorb_batch(&mut self, nodes: Vec<Node>) {
        let batch = self.batches.len() as u32;
        for (at, node) in nodes.iter().enumerate() {
            self.newest.insert(node.uid, (batch, at as u32));
        }
        self.batches.push(nodes);
    }

    /// 每個 uid 的最新節點，只收 `keep` 說要的。
    fn collect_map(self, keep: impl Fn(u64) -> bool) -> HashMap<u64, Node> {
        self.newest
            .into_iter()
            .filter(|&(uid, _)| keep(uid))
            .map(|(uid, (batch, at))| (uid, self.batches[batch as usize][at as usize]))
            .collect()
    }
}

/// 把一個扇區的檔案（先 `.base` 後 `.aux`：先物件後節點）併入地圖，
/// 物件按 `keep` 的處置分桶。若某節點早前已被別的扇區放在相距超過一個扇區的地方，
/// 它在這裏另獲一個專屬 uid，本扇區的物件改指新 uid：地圖 MOD 可能重用別張地圖的 uid
/// （ProMods 中東包重用了基礎遊戲的一個，相距 116 公里），而在遊戲裏每個扇區的道路
/// 各自連到自己的節點，不會橫跨全圖（曾把兩者當同一個，畫出兩條 116 公里長的路，
/// 連地形一起，繪圖記憶體耗盡）。
fn merge_sector_parts(
    sink: &mut SinkBuckets,
    nodes: &mut NodeStore,
    file: &str,
    parts: Vec<sector::Sector>,
    keep: impl Fn(&Item) -> Disposition,
) {
    let renamed = plan_node_renames(nodes, file, &parts);
    for part in parts {
        for mut item in part.items {
            let disposition = keep(&item);
            if matches!(disposition, Disposition::Discard) {
                continue;
            }
            if !renamed.is_empty() {
                retarget_item_nodes(&mut item.data, &renamed);
            }
            match (disposition, item.data) {
                (Disposition::KeepBuilding, ItemData::Model { model, node, scale }) => {
                    sink.model_sink.push(PlacedModel { uid: item.uid, model, node, scale })
                }
                (Disposition::KeepWall, ItemData::Curve { model, variation, start_node, end_node, .. }) => sink
                    .wall_sink
                    .push(PlacedWall { uid: item.uid, model, variation, start: start_node, end: end_node }),
                (_, data) => sink.item_sink.push(Item { data, ..item }),
            }
        }
        let mut own = part.nodes;
        for node in &mut own {
            if let Some(&renamed) = renamed.get(&node.uid) {
                node.uid = renamed;
            }
        }
        nodes.absorb_batch(own);
    }
}

/// 找出本扇區裏「與早前扇區同 uid、但位置相距太遠」的節點，
/// 為每個這樣的 uid 定一個專屬新 uid（舊 uid → 新 uid）。
fn plan_node_renames(nodes: &NodeStore, file: &str, parts: &[sector::Sector]) -> HashMap<u64, u64> {
    let mut renamed: HashMap<u64, u64> = HashMap::new();
    for node in parts.iter().flat_map(|part| &part.nodes) {
        let elsewhere = nodes.latest_node(node.uid).is_some_and(|earlier| {
            (earlier.position[0] - node.position[0]).hypot(earlier.position[2] - node.position[2]) > SECTOR_SIZE
        });
        if elsewhere && !renamed.contains_key(&node.uid) {
            let own = mint_sector_uid(node.uid, file, |uid| {
                nodes.latest_node(uid).is_some() || renamed.values().any(|&u| u == uid)
            });
            renamed.insert(node.uid, own);
        }
    }
    renamed
}

/// 為與別扇區相距太遠而撞 uid 的節點鑄一個專屬 uid：
/// 同一扇區同一舊 uid 每次鑄出的都一樣，且不與已佔用的（`taken`）相撞。
fn mint_sector_uid(uid: u64, file: &str, taken: impl Fn(u64) -> bool) -> u64 {
    // 先以扇區檔名做 FNV-1a 雜湊混入舊 uid，再逐次走 splitmix64 步進，直到找到空位。
    let mut candidate = file
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
        ^ uid;
    loop {
        candidate = candidate.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = candidate;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        if z != 0 && !taken(z) {
            return z;
        }
    }
}

/// 把物件點名的節點按對照表改指新 uid（`renamed`：舊 uid → 新 uid）。
fn retarget_item_nodes(data: &mut ItemData, renamed: &HashMap<u64, u64>) {
    let retarget = |uid: &mut u64| {
        if let Some(&own) = renamed.get(uid) {
            *uid = own;
        }
    };
    match data {
        ItemData::Road { start_node, end_node, .. }
        | ItemData::Terrain { start_node, end_node, .. }
        | ItemData::Curve { start_node, end_node, .. } => {
            retarget(start_node);
            retarget(end_node);
        }
        ItemData::Prefab { nodes, .. }
        | ItemData::MapArea { nodes, .. }
        | ItemData::Trigger { nodes, .. }
        | ItemData::TrafficRule { nodes, .. } => {
            nodes.iter_mut().for_each(retarget)
        }
        ItemData::City { node, .. }
        | ItemData::Company { node, .. }
        | ItemData::Ferry { node, .. }
        | ItemData::MapOverlay { node, .. }
        | ItemData::BezierPatch { node, .. }
        | ItemData::Model { node, .. }
        | ItemData::RoadSide { node, .. } => retarget(node),
        ItemData::Other | ItemData::OtherProbe { .. } => {}
    }
}

/// 地圖扇區的大小（地面上的一個正方形，各自成檔），米。
pub const SECTOR_SIZE: f32 = 4000.0;

/// 地面上一點 (x, z) 所屬的扇區座標。
pub fn sector_of(point: [f32; 2]) -> (i32, i32) {
    ((point[0] / SECTOR_SIZE).floor() as i32, (point[1] / SECTOR_SIZE).floor() as i32)
}

/// 地圖 `name`（如 `europe`）的指定幾個扇區，只讀物件與節點（不讀地形）：
/// 只需要地圖一部分時用，讀取是瞬間的事，不必等全圖的數秒。
pub fn load_sectors(files: &GameFiles, name: &str, sectors: &BTreeSet<(i32, i32)>) -> Result<Map, MapError> {
    let (mut items, mut nodes) = (Vec::new(), NodeStore::default());
    for &(x, z) in sectors {
        let file = format!("sec{x:+05}{z:+05}.base");
        let base = format!("/map/{name}/{file}");
        let mut parts = Vec::new();
        for path in [base.clone(), base.replace(".base", ".aux")] {
            parts.extend(fetch_sector(files, &path)?);
        }
        let mut sink = SinkBuckets { item_sink: &mut items, model_sink: &mut Vec::new(), wall_sink: &mut Vec::new() };
        merge_sector_parts(&mut sink, &mut nodes, &file, parts, |_| Disposition::KeepItem);
    }
    let nodes = nodes.collect_map(|_| true);
    Ok(Map {
        items,
        nodes,
        road_terrain: HashMap::new(),
        prefab_data: HashMap::new(),
        models: Vec::new(),
        walls: Vec::new(),
    })
}

/// 讀一個扇區檔；扇區沒有這個檔時是 `None`。
fn fetch_sector(files: &GameFiles, path: &str) -> Result<Option<sector::Sector>, MapError> {
    let Some(data) = files.read(path)? else { return Ok(None) };
    sector::parse(&data).map(Some).map_err(|error| MapError::from_sector(files, path, error))
}

// ---------------------------------------------------------------------------
// 預製件描述檔快取
// ---------------------------------------------------------------------------

/// 預製件描述檔，每個只讀一次。
pub struct Prefabs<'a> {
    source: &'a GameFiles,
    defs: &'a Definitions,
    memo: HashMap<u64, Option<Prefab>>,
}

impl<'a> Prefabs<'a> {
    pub fn new(files: &'a GameFiles, definitions: &'a Definitions) -> Self {
        Self { source: files, defs: definitions, memo: HashMap::new() }
    }

    /// 讀預製件時所依據的定義表。
    pub fn definitions(&self) -> &'a Definitions {
        self.defs
    }

    /// 模型 token 對應的預製件；不認識或讀不到時是 `None`
    /// （其描述檔會被記錄下來，見 [`GameFiles::note_unread`]；該處不畫路口）。
    pub fn get(&mut self, model: u64) -> Option<&Prefab> {
        let (files, definitions) = (self.source, self.defs);
        self.memo.entry(model).or_insert_with(|| read_prefab_descriptor(files, definitions, model)).as_ref()
    }
}

/// 實際讀一個預製件描述檔：路徑未知、檔案不存在都靜默回 `None`；
/// 讀取或解析出錯則記錄下來再回 `None`，免得同一壞檔反覆出錯。
fn read_prefab_descriptor(files: &GameFiles, definitions: &Definitions, model: u64) -> Option<Prefab> {
    let path = definitions.prefab_paths.get(&model)?;
    let read = match files.read(path) {
        Ok(read) => read?,
        Err(error) => {
            files.note_unread(path, &error);
            return None;
        }
    };
    let mut prefab = prefab::parse(&read).inspect_err(|error| files.note_unread(path, error)).ok()?;
    // 帶燈資產佐證（Yu 2026-12-24）：掃 model_desc 的 .pmd 材質路徑，
    // 含 traffic_light／semaphore 者標記。只留布林，材質清單即棄；
    // Prefabs 快取令每種 prefab 模型只掃一次，記憶與耗時有界。
    if let Some(model_path) = definitions.prefab_models.get(&model)
        && let Ok(Some(bytes)) = files.read(model_path)
        && let Some(pmd) = Pmd::read(&bytes)
    {
        let mut sample: Vec<String> = Vec::new();
        let mut signal = false;
        for look in 0..pmd.looks() {
            for material in pmd.look_materials(look) {
                let lower = material.to_ascii_lowercase();
                signal |= lower.contains("traffic_light") || lower.contains("semaphore");
                if sample.len() < 12 && !sample.contains(&material) {
                    sample.push(material.clone());
                }
            }
        }
        prefab.signal_model = signal;
        prefab.material_sample = sample;
    }
    Some(prefab)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 描述檔讀不到的預製件回 None（不畫路口），且只記錄一次。
    #[test]
    fn a_prefab_whose_descriptor_cant_be_read_is_noted() {
        let dir = crate::test_dir::TempDir::new();
        std::fs::create_dir_all(dir.path.join("prefab")).unwrap();
        std::fs::write(dir.path.join("prefab/bad.ppd"), 20u32.to_le_bytes()).unwrap();
        let files = GameFiles::new(vec![crate::files::Mount::Folder(dir.path.clone())]);
        let mut definitions = Definitions::default();
        definitions.prefab_paths.insert(1, "/prefab/bad.ppd".into());
        let mut prefabs = Prefabs::new(&files, &definitions);
        assert!(prefabs.get(1).is_none());
        assert!(prefabs.get(1).is_none());
        let unread = files.unread();
        assert_eq!(unread.count, 1);
        assert!(unread.first[0].contains("prefab version 20"), "{}", unread.first[0]);
    }

    #[test]
    fn tells_each_games_road_classes_by_their_lanes() {
        // ETS2 的命名。
        assert_eq!(classify_lane("traffic_lane.road.motorway.full_in"), RoadClass::Motorway);
        assert_eq!(classify_lane("traffic_lane.road.expressway"), RoadClass::Trunk);
        assert_eq!(classify_lane("traffic_lane.road.local.overtake"), RoadClass::Local);
        assert_eq!(classify_lane("traffic_lane.road.local.dust"), RoadClass::Minor);
        // ATS 自己的命名。
        assert_eq!(classify_lane("traffic_lane.road.freeway.on_ramp"), RoadClass::Motorway);
        assert_eq!(classify_lane("traffic_lane.road.divided.low_density"), RoadClass::Trunk);
        assert_eq!(classify_lane("traffic_lane.rail.train.cargo_low"), RoadClass::Rail);
        assert_eq!(classify_lane("traffic_lane.no_vehicles.dirt"), RoadClass::Minor);
    }

    /// 把扇區併入 `items` 與 `models`（牆身丟棄不用）。
    fn merge_into(
        items: &mut Vec<Item>,
        models: &mut Vec<PlacedModel>,
        nodes: &mut NodeStore,
        file: &str,
        parts: Vec<sector::Sector>,
        keep: impl Fn(&Item) -> Disposition,
    ) {
        merge_sector_parts(
            &mut SinkBuckets { item_sink: items, model_sink: models, wall_sink: &mut Vec::new() }, nodes, file, parts, keep
        );
    }

    #[test]
    fn a_node_two_sectors_place_far_apart_is_each_sectors_own() {
        let node = |uid: u64, x: f32| Node {
            uid,
            position: [x, 0.0, 0.0],
            rotation: [1.0, 0.0, 0.0, 0.0],
            backward_item: 0,
            forward_item: 0,
            flags: 0,
        };
        let port = |uid: u64, node: u64| Item {
            uid,
            item_type: 0,
            bounds: [0.0; 4],
            data: ItemData::Ferry { train: false, port: 1, node },
        };
        let sector = |items, nodes| sector::Sector { items, nodes };
        let (mut items, mut nodes) = (Vec::new(), NodeStore::default());
        // 基礎遊戲的扇區：節點 7 在 x 0、節點 8 在 x 10。
        let near = vec![sector(vec![port(1, 7)], vec![node(7, 0.0), node(8, 10.0)])];
        merge_into(&mut items, &mut Vec::new(), &mut nodes, "sec+0000+0000.base", near, |_| Disposition::KeepItem);
        // MOD 的扇區，相距 116 公里，其節點 7 是它自己的；節點 8 只差幾米。
        let far = vec![sector(vec![port(2, 7), port(3, 8)], vec![node(7, 116_000.0), node(8, 13.0)])];
        merge_into(&mut items, &mut Vec::new(), &mut nodes, "sec+0029+0000.base", far, |_| Disposition::KeepItem);
        let map = Map {
            items,
            nodes: nodes.collect_map(|_| true),
            road_terrain: HashMap::new(),
            prefab_data: HashMap::new(),
            models: Vec::new(),
            walls: Vec::new(),
            };
        let node_of = |item: &Item| match item.data {
            ItemData::Ferry { node, .. } => node,
            _ => unreachable!(),
        };
        let at = |uid: u64| map.nodes[&uid].position[0];
        // 基礎遊戲的港口在自己的節點，MOD 的在它自己的節點，相距 116 公里。
        assert_eq!((node_of(&map.items[0]), at(7)), (7, 0.0));
        let own = node_of(&map.items[1]);
        assert_ne!(own, 7);
        assert_eq!(at(own), 116_000.0);
        // 只差幾米：照舊（取後讀的那個）。
        assert_eq!((node_of(&map.items[2]), at(8)), (8, 13.0));
        // 每次鑄出的 uid 都一樣。
        assert_eq!(mint_sector_uid(7, "sec+0029+0000.base", |_| false), own);

        // MOD 扇區裏的一座建築，分開收作建築（樹則丟棄）：同樣在它自己的節點。
        let model = |uid: u64, model: u64, node: u64| Item {
            uid,
            item_type: sector::item_type::MODEL,
            bounds: [0.0; 4],
            data: ItemData::Model { model, node, scale: [1.0, 1.0, -1.0] },
        };
        let (mut items, mut models, mut nodes) = (Vec::new(), Vec::new(), NodeStore::default());
        let near = vec![sector(vec![], vec![node(7, 0.0)])];
        merge_into(&mut items, &mut models, &mut nodes, "sec+0000+0000.base", near, |_| Disposition::KeepItem);
        let far = vec![sector(vec![model(4, 0xB0, 7), model(5, 0x77, 7)], vec![node(7, 116_000.0)])];
        let keep = |item: &Item| match item.data {
            ItemData::Model { model: 0xB0, .. } => Disposition::KeepBuilding,
            _ => Disposition::Discard,
        };
        merge_into(&mut items, &mut models, &mut nodes, "sec+0029+0000.base", far, keep);
        assert!(items.is_empty());
        assert_eq!(models, [PlacedModel { uid: 4, model: 0xB0, node: own, scale: [1.0, 1.0, -1.0] }]);
    }

    fn unit(attributes: &[(&str, &str)]) -> sii::Unit {
        sii::Unit {
            class: "road_look".into(),
            name: "road.x".into(),
            attributes: attributes.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    #[test]
    fn knows_buildings_by_their_models_folder() {
        use BuildingKind::*;
        let kind = building_kind;
        assert_eq!(kind("/model2/building/flats/flats_lux/flats_close_01_be_lux.pmd"), Some(Building));
        assert_eq!(kind("/model/building/mid_city_buildings/x.pmd"), Some(Building));
        assert_eq!(kind("/model2/village_far/house_14_far_it.pmd"), Some(Building));
        assert_eq!(kind("/model2/landmark/taranto/castle.pmd"), Some(Landmark));
        assert_eq!(kind("/model2/border_crossing/border_ipsala_gate_04_gr.pmd"), Some(Canopy));
        assert_eq!(kind("/model2/gas_station/car_charger_01_poc.pmd"), Some(Canopy));
        // 地圖 MOD 的，放在作者資料夾之下多一層（ProMods）。
        assert_eq!(kind("/model/flint/building/belgium/block_of_flats_be_01.pmd"), Some(Building));
        assert_eq!(kind("/model/flint/landmark/oostende/oostende_water_tower_01.pmd"), Some(Landmark));
        assert_eq!(kind("/model/general/house/h.pmd"), Some(Building));
        assert_eq!(kind("/model/east/big_house/h.pmd"), Some(Building));
        // 結構組部件單獨放置：隨所屬結構組一起畫。
        assert_eq!(kind("/model2/building/shop/structure_set_roof_details_01_at.pmd"), None);
        assert!(wall_set("/asset/building/logistics/warehouse/structure_set_logistic_01.pmd"));
        assert!(wall_set("/model2/building/shop/structure_set_mall_01_at.pmd"));
        assert!(wall_set("/prefab2/depot/paper_mill/structure_set_paper_mill_01_poc.pmd"));
        for not_walls in [
            "/model2/building/structure_set_roofs_01.pmd",
            "/asset/building/shop/structure_set_roof_details_02_at.pmd",
            "/model2/building/logistic/structure_set_underground_01_gr.pmd",
            "/model2/props/street/structure_set_arch_01_gr.pmd",
            "/model2/props/road/curb_blke.pmd",
        ] {
            assert!(!wall_set(not_walls), "{not_walls}");
        }
        assert_eq!(kind("/model/village/village_cz/h.pmd"), Some(Building));
        assert_eq!(kind("/model/flint/props/mragowo_board_flint.pmd"), None);
        // 只有作者或地點資料夾：看不出是甚麼，不收。
        assert_eq!(kind("/model2/ted/az/x.pmd"), None);
        assert_eq!(kind("/model/germany/frankfurt/x.pmd"), None);
        // 不是建築：巴士站、道具、背景板、岩石、閘門。
        for path in [
            "/model2/building/bus_stops/stop_01.pmd",
            "/model2/props/street/bench_02_gr.pmd",
            "/model/panorama/uk_village/a.pmd",
            "/model2/rock/r.pmd",
            "/model2/gates/gate_village_06_ro_blke.pmd",
            "/prefab2/x.pmd",
        ] {
            assert_eq!(kind(path), None, "{path}");
        }
    }

    #[test]
    fn classes_roads_by_their_busiest_lanes() {
        let motorway = parse_road_look(&unit(&[
            ("lanes_left", "traffic_lane.road.motorway"),
            ("lanes_left", "traffic_lane.road.motorway.full_out"),
            ("lanes_right", "traffic_lane.road.motorway"),
            ("lanes_right", "traffic_lane.no_vehicles"),
            ("road_offset", "10.5"),
        ]));
        assert_eq!((motorway.class, motorway.lanes, motorway.offset), (RoadClass::Motorway, 3, 10.5));
        assert_eq!(motorway.width(), 3.0 * LANE_WIDTH);

        let local = parse_road_look(&unit(&[("lanes_left", "traffic_lane.road.local.high_density")]));
        assert_eq!(local.class, RoadClass::Local);
        let rail = parse_road_look(&unit(&[("lanes_left", "traffic_lane.rail.train.cargo.wire")]));
        assert_eq!(rail.class, RoadClass::Rail);
        assert!(!local.invisible);
        // 遊戲的隱形道路（`road.blke_40`）。
        let invisible = parse_road_look(&unit(&[("lanes_right", "traffic_lane.slow_road"), ("invisible", "true")]));
        assert!(invisible.invisible && !invisible.no_vehicles);
        // 禁行車輛的道路（`road.template48`），以及有一條可駛車道的道路。
        let minim = parse_road_look(&unit(&[
            ("lanes_left", "traffic_lane.no_vehicles"),
            ("lanes_right", "traffic_lane.no_vehicles"),
        ]));
        assert!(minim.no_vehicles);
        assert!(!motorway.no_vehicles && !local.no_vehicles);
    }

    #[test]
    fn knows_water_materials_by_their_file() {
        assert!(material_is_water("/umatlib/legacy/terrain/water/water_ocean.mat"));
        assert!(material_is_water("/umatlib/ground/water/water_calm_r_x_c.mat"));
        assert!(!material_is_water("/umatlib/legacy/terrain/balkan/mud_water_grass_mid_blke_height.mat"));
        assert!(!material_is_water("/umatlib/ground/grass/grass_01.mat"));
    }

    #[test]
    fn sizes_older_looks_by_their_width() {
        let look = parse_road_look(&unit(&[("road_size_left", "9.0"), ("road_size_right", "9.0")]));
        assert_eq!((look.class, look.lanes), (RoadClass::Local, 4));
    }

    #[test]
    fn sector_coordinates_floor_towards_negative() {
        assert_eq!(sector_of([0.0, 0.0]), (0, 0));
        assert_eq!(sector_of([3999.9, 4000.0]), (0, 1));
        assert_eq!(sector_of([-1.0, -4000.0]), (-1, -1));
        assert_eq!(sector_of([-4000.1, 8000.0]), (-2, 2));
    }

    #[test]
    fn road_class_names_and_widths_cover_every_variant() {
        let classes = [
            (RoadClass::Minor, "minor", 6.0),
            (RoadClass::Local, "local", 8.0),
            (RoadClass::Trunk, "trunk", 12.0),
            (RoadClass::Motorway, "motorway", 16.0),
            (RoadClass::Rail, "rail", 4.0),
        ];
        for (class, name, width) in classes {
            assert_eq!(class.name(), name);
            assert_eq!(class.typical_width(), width);
        }
        assert!(RoadClass::Minor < RoadClass::Local && RoadClass::Trunk < RoadClass::Motorway);
    }

    #[test]
    fn path_judgements_reject_empty_and_unrelated_paths() {
        assert!(!wall_set(""));
        assert!(!wall_set("/model2/building/shop/wall_01.pmd"));
        assert!(!tunnel_curve("/model2/bridge/span_01.pmd"));
        assert!(tunnel_curve("/model2/tunnel/tube_01.pmd"));
        assert_eq!(building_kind(""), None);
        assert_eq!(building_kind("/model2/building"), None);
    }

    #[test]
    fn token_suffix_needs_the_exact_prefix() {
        assert_eq!(token_suffix("road.x", "road."), string_to_token("x"));
        assert_eq!(token_suffix("prefab.x", "road."), None);
        assert_eq!(token_suffix("road.", "road."), string_to_token(""));
    }

    #[test]
    fn curve_variations_skip_count_only_lines() {
        let parsed = parse_curve_variations(&unit(&[
            ("variation", "2"),
            ("variation", "\"win | center9 : 1.0 | side : 0.5\""),
        ]));
        let win = string_to_token("win").unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(
            parsed[&win],
            [string_to_token("center9").unwrap(), string_to_token("side").unwrap()]
        );
    }

    #[test]
    fn older_looks_never_drop_below_one_lane() {
        let look = parse_road_look(&unit(&[("road_size_left", "0.0"), ("road_size_right", "0.0")]));
        assert_eq!(look.lanes, 1);
        assert_eq!(look.width(), LANE_WIDTH);
        assert_eq!(classify_lane("traffic_lane.slow_road"), RoadClass::Minor);
        assert_eq!(classify_lane("something_else"), RoadClass::Minor);
    }

    #[test]
    fn semaphore_profiles_classify_by_type_id_country_and_inheritance() {
        let profile = |name: &str, types: &[&str]| sii::Unit {
            class: "traffic_semaphore_profile".into(),
            name: name.into(),
            attributes: types.iter().map(|kind| ("type".to_owned(), kind.to_string())).collect(),
        };
        let mut inheriting = profile("tr_sem_prof.child", &[]);
        inheriting.attributes.push(("inherited".into(), "tr_sem_prof.parent".into()));
        let profiles = vec![
            // 基礎定義：0 號真燈、1 號裝飾燈，編號分開判定。
            profile("tr_sem_prof.cross", &["traffic_light", "model_only"]),
            // 只有國家變體且一致：靠變體分類。
            profile("tr_sem_prof.works.de", &["traffic_light_blockable"]),
            profile("tr_sem_prof.works.fr", &["traffic_light_blockable"]),
            // 國家變體不一致：逐編號共識，不一致的編號歸 Other。
            profile("tr_sem_prof.mixed.de", &["traffic_light"]),
            profile("tr_sem_prof.mixed.fr", &["barrier_manual"]),
            // 變體只在尾段不一致：共識的真燈編號保留。
            profile("tr_sem_prof.partly.de", &["traffic_light", "model_only"]),
            profile("tr_sem_prof.partly.fr", &["traffic_light", "barrier_manual"]),
            // 長後綴變體：第一段是設定檔名，後綴不論長短都是變體。
            profile("tr_sem_prof.rb_2x2.promods", &["traffic_light"]),
            // 閘口與繼承。
            profile("tr_sem_prof.parent", &["barrier_distance"]),
            inheriting,
            // 虛擬號誌：只管 AI、無實體燈柱，歸 Other 不顯示。
            profile("tr_sem_prof.virtual", &["traffic_light_virtual"]),
            // 相位號誌：只有時序、無 type、無 model，分類計數但不顯示。
            sii::Unit {
                class: "traffic_semaphore_profile".into(),
                name: "tr_sem_prof.2ph".into(),
                attributes: vec![
                    ("cycle".into(), "60".into()),
                    ("interval".into(), "30".into()),
                ],
            },
            // 帶 model 的事件號誌不合相位式，維持 Other。
            sii::Unit {
                class: "traffic_semaphore_profile".into(),
                name: "tr_sem_prof.var_event".into(),
                attributes: vec![
                    ("cycle".into(), "60".into()),
                    ("interval".into(), "30".into()),
                    ("model".into(), "var_re".into()),
                ],
            },
        ];
        let (kinds, barriers, diagnostics) = classify_semaphores(&profiles);
        let token = |name: &str| string_to_token(name).unwrap();
        assert_eq!(kinds[&token("cross")], [SemaphoreKind::TrafficLight, SemaphoreKind::ModelOnly]);
        assert_eq!(kinds[&token("works")], [SemaphoreKind::TrafficLight]);
        assert_eq!(kinds[&token("mixed")], [SemaphoreKind::Other]);
        assert_eq!(
            kinds[&token("partly")],
            [SemaphoreKind::TrafficLight, SemaphoreKind::Other]
        );
        assert_eq!(kinds[&token("rb_2x2")], [SemaphoreKind::TrafficLight]);
        assert_eq!(kinds[&token("virtual")], [SemaphoreKind::Other]);
        assert_eq!(kinds[&token("2ph")], [SemaphoreKind::PhaseLight]);
        assert_eq!(kinds[&token("var_event")], [SemaphoreKind::Other]);
        assert!(barriers.contains(&token("parent")) && barriers.contains(&token("child")));
        assert_eq!(diagnostics.profiles, 10);
        assert_eq!(diagnostics.base_profiles, 6);
        assert_eq!(diagnostics.variant_only_profiles, 2);
        assert_eq!(diagnostics.ambiguous_profiles, 2);
        assert_eq!(diagnostics.inherited_type_profiles, 1);
        assert_eq!(diagnostics.type_counts["traffic_light"], 1);
        assert_eq!(diagnostics.type_counts["model_only"], 1);

        // 編號超出 type 陣列時用最後一個值。
        let mut defs = Definitions::default();
        defs.semaphore_kinds = kinds;
        assert_eq!(defs.semaphore_kind(token("cross"), 9), Some(SemaphoreKind::ModelOnly));
        assert_eq!(defs.semaphore_kind(token("mixed"), 0), Some(SemaphoreKind::Other));
    }
}
