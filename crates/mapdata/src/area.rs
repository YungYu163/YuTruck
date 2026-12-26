//! 把遊戲地圖整理成地圖頁面所需的資料：道路與路口內部、區域、陸地、塗色水面及地名，
//! 並轉成向量磚要素。地面平面以米計（x 向東、z 向南）；轉經緯度時按赤道比例縮放，
//! 使一度在兩方向代表相同距離，Web Mercator 彎曲亦可忽略，介面放置車輛時採用同一比例。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::access::{Access, Through};
use crate::geometry::{self, Point, PrefabPlacement, distance};
use crate::locale::Strings;
use crate::prefab::{Prefab, SpawnKind};
use crate::routing::Graph;
use crate::sea::{self, Cell, SeaGrid, SeaOptions};
use crate::sector::{ItemData, Node, Relief, TerrainSide};
use crate::signs;
use crate::surface::{self, Surfaces};
use crate::terrain::{self, QuadGrid};
use crate::tiles::{Feature, Geometry, Mercator, Value};
use crate::token::{self, token_to_string};
use crate::world::{City, Definitions, Map, Prefabs, RoadClass, SemaphoreKind};

// ── 公開介面 ──

/// 赤道上一度的米數（WGS 84）；介面投影須用同一數值。
pub const METRES_PER_DEGREE: f64 = 111_319.490_793_273_57;

/// 地面座標（x 向東、z 向南，米）換成經緯度；緯度方向與 z 相反。
pub fn to_lng_lat(p: Point) -> [f64; 2] {
    [p[0] as f64 / METRES_PER_DEGREE, -p[1] as f64 / METRES_PER_DEGREE]
}

/// 地面座標換成 Web Mercator 世界座標（0 至 1），供向量磚切割。
pub fn to_mercator(p: Point) -> Mercator {
    let [lng, lat] = to_lng_lat(p);
    let lat = lat.to_radians();
    [(lng + 180.0) / 360.0, 0.5 - (std::f64::consts::FRAC_PI_4 + lat / 2.0).tan().ln() / (2.0 * std::f64::consts::PI)]
}

/// 地面矩形：最小 x、最小 z、最大 x、最大 z。
#[derive(Clone, Copy, Debug)]
pub struct Bounds(pub [f32; 4]);

impl Bounds {
    pub fn around(centre: Point, radius: f32) -> Self {
        Self([centre[0] - radius, centre[1] - radius, centre[0] + radius, centre[1] + radius])
    }

    pub(crate) fn overlaps(&self, item: &[f32; 4]) -> bool {
        let [x0, z0, x1, z1] = self.0;
        item[0] <= x1 && item[2] >= x0 && item[1] <= z1 && item[3] >= z0
    }
}

/// 一次匯出的數量摘要。
#[derive(Debug, Default)]
pub struct Counts {
    pub areas: usize,
    pub roads: usize,

    pub places: usize,

    pub destinations: usize,
    pub unrouted: usize,

    pub signs: usize,
    pub labels: usize,
    /// 聚合後的紅綠燈位置數目（地圖圖標與沿路線提醒共用）。
    pub traffic_lights: usize,
    pub speed_cameras: usize,
    /// 測速點按座標來源保留數（builder 75 診斷）：[模型實例, trigger, prefab]。
    pub speed_camera_sources: [usize; 3],
    /// Model 項目層告示牌收錄數（builder 73，診斷用）。
    pub model_sign_cameras: usize,
    /// 受號誌管的車道數目，及按種類排除的數目（診斷檔用）：
    /// 裝飾燈、閘口、未識別、設定檔未分類（缺失或國家變體不一致）。
    pub semaphore_curves: usize,
    pub semaphore_model_only: usize,
    pub semaphore_barrier: usize,
    pub semaphore_other: usize,
    pub semaphore_missing: usize,
    /// 未識別／缺失設定檔的逐 profile 計數（token 十六進位），
    /// 供診斷檔定位覆蓋缺口屬於哪些設定檔。
    pub semaphore_other_profiles: BTreeMap<String, usize>,
    pub semaphore_missing_profiles: BTreeMap<String, usize>,
    /// 相位交通燈（2ph／3ph 等）受管車道數，及位置被吸附到路邊、
    /// 異常紀錄退回停車線吸附的數目（診斷檔用）。
    pub semaphore_phase: usize,
    /// 逐 profile 名的相位受管車道數，及孤立相位候選被成組篩選
    /// 剔除的數目（診斷檔用）。
    pub semaphore_phase_profiles: BTreeMap<String, usize>,
    pub semaphore_phase_isolated: usize,
    /// 相位／typed 候選逐 prefab 路徑計數（診斷檔用）：重複資產分類
    /// 證據——帶燈 prefab 與讓行 prefab 路徑分佈不同，下輪據此定篩選。
    pub semaphore_phase_prefabs: BTreeMap<String, usize>,
    pub semaphore_typed_prefabs: BTreeMap<String, usize>,
    /// 無標誌紀錄且無帶燈模型材質的相位候選數（診斷檔用）：
    /// 56 的資產 gate 實機誤殺真燈路口，57 起只計數不剔除，
    /// 待分佈證據定版資產分類後才可再作篩選條件。
    pub semaphore_phase_unsigned: usize,
    /// 相位／typed 候選所在 prefab 的 sign_count 分佈與 signal_model
    /// 真假計數（診斷檔用）：查證據為何在真路口全假——材質命名
    /// 不含關鍵字，還是 sign 表欄位讀錯位置。
    pub semaphore_phase_sign_counts: BTreeMap<String, usize>,
    pub semaphore_typed_sign_counts: BTreeMap<String, usize>,
    pub semaphore_phase_signal_model: [usize; 2],
    pub semaphore_typed_signal_model: [usize; 2],
    /// 相位／typed 候選所在 prefab 實例的 variant token 名與附加部件
    /// token 名計數（診斷檔用）：同款 un_cross 模板既有真燈又有無燈
    /// 路口，區別必在實例層——variant／parts 是首要嫌疑，逐名計數
    /// 後與 typed 分佈對照即可定資產分類（Yu 2026-12-24 馬爾摩實機）。
    pub semaphore_phase_variants: BTreeMap<String, usize>,
    pub semaphore_typed_variants: BTreeMap<String, usize>,
    pub semaphore_phase_parts: BTreeMap<String, usize>,
    pub semaphore_typed_parts: BTreeMap<String, usize>,
    /// 資產分類（builder 61）保留／剔除相位候選數，及逐 prefab
    /// 路徑×parts 組合計數（診斷檔用）：分類後仍可核對哪類資產
    /// 被剔、馬爾摩真燈屬哪組，不靠總數猜。
    pub semaphore_phase_class_retained: usize,
    pub semaphore_phase_class_dropped: usize,
    /// typed／model-only 候選因讓行主導且無明確 semaphore 部件被
    /// 剔除數（builder 71）：typed 層此前不 gate，劍橋 GIVE WAY
    /// 無燈路口 20m 燈膠囊在 phase 收緊（builder 70，retained
    /// 1,842／1,883 與模擬吻合）後仍在，來源只剩 typed 層。
    pub semaphore_typed_giveway_dropped: usize,
    /// ProMods 獨有層組合診斷（builder 71）：typed 候選中路徑含
    /// uk、variant 為 sh_uk、或 parts 含讓行／_trf_lights 者，
    /// 逐 prefab×variant×parts 計數。原版無 cross_temp/uk 模板、
    /// 無 _giveway／_gw_triangle／_trf_lights／sh_uk（builder 70
    /// 兩圖對照），此表證實劍橋膠囊屬哪個組合，不靠邊際計數猜。
    pub semaphore_typed_uk_combos: BTreeMap<String, usize>,
    pub semaphore_phase_prefab_parts: BTreeMap<String, usize>,
    /// 帶號誌 prefab 模型的材質路徑樣本計數（每種模型計一次）：
    /// signal_model 關鍵字全假，枚舉實際命名供下輪改關鍵字。
    pub semaphore_materials: BTreeMap<String, usize>,
    /// 同一號誌紀錄掛在入口與出口兩段曲線、出口段候選被去重剔除數。
    pub semaphore_exit_duplicates: usize,
    pub traffic_light_snapped: usize,
    pub traffic_light_fallback: usize,
    /// 聚合後帶車道橫向偏移（`lane_offset`）的紅綠燈數目（診斷檔用）：
    /// 偏移只在受管曲線於 prefab 入口節點起始時量得到，覆蓋率據此
    /// 判斷顯示層偏移守衛實際能覆蓋多少顆燈，不憑估計。
    pub traffic_light_lane_offset: usize,
    /// 燈柱相對停車線的縱向／橫向（右正）中位偏移（米）：相位燈與
    /// 有 model 的真燈分開計，診斷檔據此證明相位燈首三浮點是否
    /// 同樣是燈柱位置（探針樣本不含相位燈）。
    pub phase_offset_median: [f32; 2],
    pub typed_offset_median: [f32; 2],
    pub missing_prefabs: usize,
    pub water: usize,

    pub water_cut: usize,

    pub water_late: bool,
    pub land: usize,
}

/// 供頁面繪製的地名。
#[derive(Clone, Debug)]
pub struct Label {

    pub name: String,

    pub localized: Option<String>,
    pub kind: &'static str,
    pub at: Point,

    pub population: u32,
}

/// 玩家可被導航前往的地點，連同遊戲 GPS 採用的地圖節點。
#[derive(Clone, Debug)]
pub struct Destination {

    pub kind: &'static str,

    pub name: Option<String>,

    pub localized: Option<String>,

    pub city: Option<u64>,
    pub at: Point,
    pub node: u64,

    pub also: Option<u64>,
}

/// 一處紅綠燈位置：燈柱真座標與行車方向。
///
/// 燈柱位置取號誌紀錄首三個浮點（本地 x/y/z）：2026-12-24 探針
/// 61,300 筆有 model 的真燈樣本證明——99.9% 量級合理、距停車線
/// 中位 4.2 米、97.8% 在 20 米內、橫向中位偏右 4 米（路口角落），
/// 其後四個浮點為單位四元數朝向，欄位佈局自洽。相位燈（2ph 等）
/// 不在探針樣本內：其位置形似角落才採用，不似者吸附到停車線
/// 路邊；異常紀錄同樣吸附，不把圖標放在車道中央。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrafficLight {
    /// 燈柱世界地面座標（x 向東、z 向南，米）：地圖圖標位置。
    pub at: Point,
    /// 行車方向（單位向量，地面座標）：沿路線提醒靠它分方向，
    /// 對向與橫向的燈不會誤報。
    pub direction: [f32; 2],
    /// 受管車道起點（停車線）世界座標：沿路線距離以此量度，
    /// 不用燈柱位置（燈柱可能在路口對面）。
    pub stop: Point,
    /// 位置可信度：2 typed 真燈／裝飾燈燈柱（探針已證明），
    /// 1 相位燈燈柱（實機證明含真燈，形似角落才採用），
    /// 0 吸附到路邊的推算位置。虛擬燈不生成候選。
    /// 聚合時高可信度者作錨優先取其位置。
    pub quality: u8,
    /// 受管車道本身的方向（單位向量，地面座標）：號誌所掛導航曲線
    /// 起點方向，逐車道精確值，聚合時不平均——`direction` 聚合後是
    /// 同一接近方向多條車道的平均，轉彎車道混入時可偏離真車道方向，
    /// 沿路線順逆判定以本欄為準，`direction` 只作舊數據相容。
    pub lane_dir: [f32; 2],
    /// 停車線相對入口節點線（道路中心近似）的橫向偏移（米，沿
    /// `lane_dir` 右方為正）：靠右行駛地區入口車道在中心右邊為正，
    /// 英國靠左為負，符號即行車側。只在受管曲線於 prefab 入口節點
    /// 起始、且起點離節點不遠時量得到；路口內部曲線無節點線可量，
    /// 為 `None`，顯示層不以偏移作判定。車道索引與車道數拿不到：
    /// 導航曲線紀錄沒有這兩個欄位，節點的曲線清單是行駛方向
    /// （movement）清單、同一車道可重複出現、次序亦非車道次序，
    /// 由它推算索引未經證明，不假造。
    pub lane_offset: Option<f32>,
}

/// 一處測速點。座標來源分級（builder 75，Yu 判斷模型位置最準確）：
/// rank 0＝模型實例節點世界座標（RoadSide／Model，模型在哪圖標在哪）；
/// rank 1＝offence trigger 區中心（執法區，非模型本體）；
/// rank 2＝prefab 零件（_camera 等只有名稱 token、無零件錨點，
/// 以放置後 prefab 節點重心近似，最不準）。
/// dir 為方向軸（模型朝向／trigger 最長邊），符號未證實。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeedCamera { pub at: Point, pub dir: [f32; 2], pub rank: u8 }

/// 匯出結果：磚要素、地名、目的地、紅綠燈位置、統計、水面面積與海面格網。
pub struct Export {
    pub features: Vec<Feature>,
    pub labels: Vec<Label>,
    pub destinations: Vec<Destination>,
    pub traffic_lights: Vec<TrafficLight>,
    pub speed_cameras: Vec<SpeedCamera>,
    pub counts: Counts,

    pub water_area: [f32; 2],

    pub sea: SeaGrid,
}

// ── 私人常數 ──

const COAST_SIMPLIFY_TOLERANCE_M: f32 = 3.0;

const FALLBACK_ROAD_WIDTH_M: f32 = 8.0;

const LAND_FIRST_ZOOM: u8 = 6;

const PAINTED_WATER_FIRST_ZOOM: u8 = 10;

const MAP_AREA_FIRST_ZOOM: u8 = 12;

const EXPORT_PROGRESS_MARKS: [f32; 9] = [0.04, 0.04, 0.115, 0.27, 0.83, 0.883, 0.942, 0.987, 0.993];

const WATER_INDEX_CELL_M: f32 = 64.0;

const LAND_CLEARANCE_OVER_WATER_M: f32 = 0.25;

const WATER_SAMPLE_STEP_M: f32 = 2.0;

const WATER_LOOKUP_CELL_M: f32 = 16.0;

const HIDDEN_WATER_CRUMB_SHARE: f32 = 0.05;

const WATER_RING_SIMPLIFY_M: f32 = 0.2;

const MAX_WATER_LATTICE_POINTS: u64 = 1 << 25;

const ITEM_WORK_BATCH: usize = 8192;

const JUNCTION_GROUND_MARGIN_M: f32 = 50.0;

const BUILDING_FIRST_ZOOM: u8 = 14;

const BRAND_STATION_REACH_M: f32 = 100.0;

const DEALER_FOLDER_NAMES: [(&str, &str); 7] = [
    ("daf", "DAF"),
    ("iveco", "Iveco"),
    ("man", "MAN Truck & Bus"),
    ("mb", "Mercedes-Benz Truck & Van"),
    ("renault", "Renault Trucks"),
    ("scania", "SCANIA"),
    ("volvo", "Volvo Trucks"),
];

const PLACE_FIRST_ZOOM: u8 = 11;

/// 同一接近方向的燈柱相距不超過此距離（米）視為同一處紅綠燈。
/// 2026-12-24 探針數據模擬：舊值 18 米會把 1,472 支相異燈柱吞進
/// 鄰近圖標（路口各角落的燈不見了）；6 米只吞 145 支，逐車道重複
/// 指向同一燈柱者仍合併，每個方向／角落的燈各自重現。
const SAME_TRAFFIC_LIGHT_M: f32 = 6.0;

/// 燈柱真位置距受管車道起點（停車線）的合理上限（米）：探針
/// 61,300 筆樣本中 97.8% 在 20 米內；超出此上限者視為異常紀錄，
/// 退回停車線座標，不把圖標放到荒野。
const TRAFFIC_LIGHT_POLE_MAX_M: f32 = 60.0;

const TRANSIT_FIRST_ZOOM: u8 = 9;

const CITY_ASSIGNMENT_REACH_M: f32 = 3000.0;

const PLACE_ROAD_SEARCH_M: f32 = 500.0;

const CITY_ROAD_SEARCH_M: f32 = 3000.0;

const DUPLICATE_DESTINATION_M: f32 = 150.0;

const ROAD_END_CELL_M: f32 = 500.0;

const SAME_MARKER_M: f32 = 200.0;

const REST_TRIGGER_ACTION: &str = "hud_parking";

const REST_BESIDE_PREFAB_M: f32 = 80.0;

const SAME_STANDALONE_REST_M: f32 = 50.0;

const ROAD_SIGN_FIRST_ZOOM: u8 = 9;

const NO_ENTRY_FIRST_ZOOM: u8 = 14;

// ── 小型幾何 helper ──

fn ground_point(position: HeightPoint) -> Point {
    [position[0], position[2]]
}

/// 逐點除以總數再累加的中心；累加次序與既有實作相同。
fn centroid_of(points: &[Point]) -> Point {
    let count = points.len() as f32;
    points.iter().fold([0.0, 0.0], |sum, at| [sum[0] + at[0] / count, sum[1] + at[1] / count])
}

/// 排序並去除重複；排序方式與既有實作相同。
fn sorted_unique<T: Ord>(values: &mut Vec<T>) {
    values.sort_unstable();
    values.dedup();
}

fn point_segment_distance(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length2 = dx * dx + dy * dy;
    let t = if length2 == 0.0 { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length2).clamp(0.0, 1.0) };
    (p[0] - (a[0] + dx * t)).hypot(p[1] - (a[1] + dy * t))
}

fn unit_direction(a: Point, b: Point) -> Option<Point> {
    let (x, z) = (b[0] - a[0], b[1] - a[1]);
    let long = x.hypot(z);
    (long > 0.0).then(|| [x / long, z / long])
}

fn widened_line_quads(line: &[Point], width: f32) -> Vec<Vec<Point>> {
    let half = width / 2.0;
    line.windows(2)
        .filter_map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let way = unit_direction(a, b)?;
            let across = [-way[1] * half, way[0] * half];
            Some(vec![
                [a[0] + across[0], a[1] + across[1]],
                [b[0] + across[0], b[1] + across[1]],
                [b[0] - across[0], b[1] - across[1]],
                [a[0] - across[0], a[1] - across[1]],
            ])
        })
        .collect()
}

/// 地面投影的凸包（保留各點高度），採 Andrew monotone chain 次序。
fn ground_convex_hull(points: &[HeightPoint]) -> Vec<HeightPoint> {
    let mut points = points.to_vec();
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[2].total_cmp(&b[2])));
    points.dedup_by(|a, b| a[0] == b[0] && a[2] == b[2]);
    if points.len() < 3 {
        return points;
    }
    let turn = |o: &HeightPoint, a: &HeightPoint, b: &HeightPoint| (a[0] - o[0]) * (b[2] - o[2]) - (a[2] - o[2]) * (b[0] - o[0]);
    let mut hull: Vec<HeightPoint> = Vec::with_capacity(points.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        for index in 0..points.len() {
            let p = &points[if pass == 0 { index } else { points.len() - 1 - index }];
            while hull.len() >= start + 2 && turn(&hull[hull.len() - 2], &hull[hull.len() - 1], p) <= 0.0 {
                hull.pop();
            }
            hull.push(*p);
        }
        hull.pop();
    }
    hull
}

/// 外框面積扣除孔洞面積，單位平方米。
fn outline_area_m2(shape: &[Vec<Point>]) -> f32 {
    let mut rings = shape.iter().map(|ring| sea::signed_area(ring).abs() / 2.0);
    let outline = rings.next().unwrap_or(0.0);
    (outline - rings.sum::<f64>()) as f32
}

fn quad_extents(quads: &[[HeightPoint; 4]]) -> ((f32, f32), (f32, f32)) {
    let x = quads.iter().flatten().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v[0]), hi.max(v[0])));
    let z = quads.iter().flatten().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v[2]), hi.max(v[2])));
    (x, z)
}

// ── 磚要素建立 ──

fn polygon_tile_feature(
    layer: &'static str,
    minzoom: u8,
    rings: &[Vec<Point>],
    props: Vec<(&'static str, Value)>,
) -> Feature {
    let rings = rings.iter().map(|ring| ring.iter().map(|&p| to_mercator(p)).collect()).collect();
    Feature { layer, minzoom, maxzoom: u8::MAX, props, geometry: Geometry::Polygon(rings) }
}

fn point_tile_feature(layer: &'static str, minzoom: u8, props: Vec<(&'static str, Value)>, at: Point) -> Feature {
    Feature { layer, minzoom, maxzoom: u8::MAX, props, geometry: Geometry::Point(to_mercator(at)) }
}

/// 把建築物一部分轉成可升起的磚要素，保留高度、基底、種類及遮篷識別碼。
pub fn building_feature(building: &crate::buildings::Building) -> Feature {
    use crate::world::BuildingKind;
    let kind = match building.kind {
        BuildingKind::Building => "building",
        BuildingKind::Landmark => "landmark",
        BuildingKind::Canopy => "canopy",
    };
    let round = |metres: f32| f64::from((metres * 10.0).round() / 10.0);
    let mut props = vec![
        ("height", Value::Num(round(building.height))),
        ("base", Value::Num(round(building.base))),
        ("kind", Value::Str(kind.to_owned())),
    ];
    if building.kind == BuildingKind::Canopy {

        props.push(("id", Value::Num((building.uid & ((1 << 53) - 1)) as f64)));
    }
    polygon_tile_feature("building", BUILDING_FIRST_ZOOM, &building.rings, props)
}

fn map_area_feature(ring: &[Point], color: u8, over: bool) -> Feature {
    let props = vec![("color", Value::Num(color as f64)), ("over", Value::Bool(over))];
    polygon_tile_feature("area", MAP_AREA_FIRST_ZOOM, std::slice::from_ref(&ring.to_vec()), props)
}

fn marker_tile_feature(at: Point, place: MarkerKind, name: Option<String>) -> Feature {
    let mut props = vec![("kind", Value::Str(place.kind_label().into()))];
    props.extend(name.map(|name| ("name", Value::Str(name))));
    point_tile_feature("place", place.first_zoom(), props, at)
}

fn road_sign_feature(at: Point, sign: String) -> Feature {
    point_tile_feature("sign", ROAD_SIGN_FIRST_ZOOM, vec![("sign", Value::Str(sign))], at)
}

/// 隱藏道路入口的禁止進入標誌要素。
pub fn no_entry_feature(at: Point) -> Feature {
    point_tile_feature("no_entry", NO_ENTRY_FIRST_ZOOM, Vec::new(), at)
}

// ── 標記地點 ──

/// 地圖以圖示標記的地點種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MarkerKind {
    FuelStation,
    ServiceBay,

    OwnedGarage,

    TruckDealer,

    CompanyDepot,

    RestParking,

    HotelStay,

    RecruitmentOffice,
    Weighbridge,
    FerryPort,

    RailTerminal,

    TollGate,

    BorderCrossing,
}

impl MarkerKind {
    fn from_spawn(kind: SpawnKind) -> Option<Self> {
        match kind {
            SpawnKind::Fuel => Some(Self::FuelStation),
            SpawnKind::Service => Some(Self::ServiceBay),
            SpawnKind::Garage | SpawnKind::GarageForSale => Some(Self::OwnedGarage),
            SpawnKind::TruckDealer => Some(Self::TruckDealer),
            SpawnKind::Recruitment => Some(Self::RecruitmentOffice),
            SpawnKind::WeighStation => Some(Self::Weighbridge),
            _ => None,
        }
    }

    fn routed_through_service_area(self) -> bool {
        matches!(self, Self::FuelStation | Self::ServiceBay | Self::RestParking)
    }

    fn kind_label(self) -> &'static str {
        match self {
            Self::FuelStation => "fuel",
            Self::ServiceBay => "service",
            Self::OwnedGarage => "garage",
            Self::TruckDealer => "dealer",
            Self::CompanyDepot => "company",
            Self::RestParking => "parking",
            Self::HotelStay => "hotel",
            Self::RecruitmentOffice => "recruitment",
            Self::Weighbridge => "weigh",
            Self::FerryPort => "ferry",
            Self::RailTerminal => "train",
            Self::TollGate => "toll",
            Self::BorderCrossing => "border",
        }
    }

    fn from_overlay(item: &ItemData) -> Option<Self> {
        let ItemData::MapOverlay { flags, kind: 0, icon, .. } = item else { return None };
        if flags.hidden || flags.secret {
            return None;
        }
        match token_to_string(*icon)?.as_str() {
            "toll_ico" => Some(Self::TollGate),
            "border_ico" => Some(Self::BorderCrossing),
            "weigh_ico" => Some(Self::Weighbridge),
            _ => None,
        }
    }

    fn fallback_name(self, strings: &Strings) -> Option<String> {
        let key = match self {

            Self::HotelStay => return Some("Hotel".into()),
            Self::FuelStation => "mapl_gas",
            Self::ServiceBay => "mapl_service",
            Self::OwnedGarage => "truckman_garage",
            Self::TruckDealer => "mapl_dealer",
            Self::CompanyDepot => return None,
            Self::RestParking => "mapl_parking",
            Self::RecruitmentOffice => "mapl_recruit",
            Self::Weighbridge => "mapl_weighst",
            Self::FerryPort => "mapl_port",
            Self::RailTerminal => "mapl_train",
            Self::TollGate => "mapl_toll",
            Self::BorderCrossing => "mapl_border",
        };
        strings.resolve(&format!("@@{key}@@")).map(str::to_owned)
    }

    fn first_zoom(self) -> u8 {
        match self {
            Self::FerryPort | Self::RailTerminal | Self::BorderCrossing => TRANSIT_FIRST_ZOOM,
            _ => PLACE_FIRST_ZOOM,
        }
    }
}

/// 把逐車道的紅綠燈候選聚合為逐處位置：相距不超過
/// [`SAME_TRAFFIC_LIGHT_M`] 且方向相近（點積大於 0.7，約 45 度內）者
/// 合併，方向取平均、位置取最接近群中心的一員（真燈柱座標）。同一路口每個接近方向各留一處，
/// 對向與橫向不合併。空間格網分桶，候選再多也不逐對比較。
fn aggregate_traffic_lights(mut candidates: Vec<TrafficLight>) -> Vec<TrafficLight> {
    // 高可信度位置先作錨：相位燈或吸附位置在真燈柱 18 米內、同方向
    // 者併入真燈柱，不另留一顆偏離角落的圖標；同級之間仍用 6 米，
    // 路口各角落的燈不互相吞掉。
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.quality));
    let cell = SAME_TRAFFIC_LIGHT_M;
    let key_of = |at: Point| ((at[0] / cell).floor() as i32, (at[1] / cell).floor() as i32);
    // 每處保留全部成員：位置最後取最高可信度成員中最接近群中心的一員
    // （medoid），不取平均——平均會把圖標拉離任何一支真燈柱，落在
    // 路口外看似偏移。成員亦須與首員相距不超過上限，防止群中心
    // 漂移把相鄰路口鏈式合併。
    let mut places: Vec<Vec<TrafficLight>> = Vec::new();
    let mut buckets: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for candidate in candidates {
        let (cx, cz) = key_of(candidate.at);
        let mut joined = None;
        // 搜尋範圍須蓋過 18 米合併半徑：格寬 6 米，查左右各三格。
        'search: for dx in -3..=3 {
            for dz in -3..=3 {
                for &index in buckets.get(&(cx + dx, cz + dz)).map_or(&[][..], Vec::as_slice) {
                    let members = &places[index];
                    let anchor = members[0];
                    let same_way = anchor.lane_dir[0] * candidate.lane_dir[0]
                        + anchor.lane_dir[1] * candidate.lane_dir[1]
                        > 0.7;
                    let reach = if anchor.quality > candidate.quality {
                        SAME_TRAFFIC_LIGHT_M * 3.0
                    } else {
                        SAME_TRAFFIC_LIGHT_M
                    };
                    if same_way && distance(anchor.at, candidate.at) <= reach {
                        joined = Some(index);
                        break 'search;
                    }
                }
            }
        }
        match joined {
            Some(index) => places[index].push(candidate),
            None => {
                buckets.entry((cx, cz)).or_default().push(places.len());
                places.push(vec![candidate]);
            }
        }
    }
    places
        .into_iter()
        .map(|members| {
            let count = members.len() as f32;
            let centre = [
                members.iter().map(|m| m.at[0]).sum::<f32>() / count,
                members.iter().map(|m| m.at[1]).sum::<f32>() / count,
            ];
            let facing = [
                members.iter().map(|m| m.direction[0]).sum::<f32>(),
                members.iter().map(|m| m.direction[1]).sum::<f32>(),
            ];
            let length = facing[0].hypot(facing[1]).max(f32::EPSILON);
            let direction = [facing[0] / length, facing[1] / length];
            let best = members.iter().map(|m| m.quality).max().unwrap_or(0);
            let medoid = members
                .iter()
                .filter(|m| m.quality == best)
                .min_by(|a, b| distance(a.at, centre).total_cmp(&distance(b.at, centre)))
                .copied()
                .unwrap_or(members[0]);
            // 停車線取最上游成員，不取 medoid 的：同一燈柱可由入口段
            // 與路口內／出口段曲線各生成一顆候選（號誌 id 不同時逐
            // 紀錄去重救不了），medoid 以燈柱位置挑選、停車線取捨隨
            // 曲線次序而異——一個接近方向取到入口停車線、對向取到
            // 路口對面段的停車線，實機即「換方向順逆同步出現」
            // （Yu 2026-12-25 馬爾摩南北向）。最上游（沿行車方向
            // 投影最小）恆為入口停車線，兩方向對稱。
            let representative = members
                .iter()
                .min_by(|a, b| {
                    let upstream = |m: &TrafficLight| {
                        m.stop[0] * direction[0] + m.stop[1] * direction[1]
                    };
                    upstream(a).total_cmp(&upstream(b))
                })
                .copied()
                .unwrap_or(medoid);
            // 車道綁定資訊取停車線代表成員的原值，不平均、不借用其他
            // 車道成員：lane_dir 與 lane_offset 必須與匯出的停車線同屬
            // 一條車道，顯示層才可拿它判順逆與對向側。代表成員量不到
            // 偏移時寧可留 None，不拿鄰車道的偏移充數（符號雖同側，
            // 量值差一條車道寬，守衛門檻會被誤導）。
            TrafficLight {
                at: medoid.at,
                direction,
                stop: representative.stop,
                quality: best,
                lane_dir: representative.lane_dir,
                lane_offset: representative.lane_offset,
            }
        })
        .collect()
}

/// 燈柱相對停車線的縱向（前方正）與橫向（右方正）偏移（米）。
fn pole_offset(pole: Point, stop: Point, direction: [f32; 2]) -> [f32; 2] {
    let delta = [pole[0] - stop[0], pole[1] - stop[1]];
    [
        delta[0] * direction[0] + delta[1] * direction[1],
        delta[0] * -direction[1] + delta[1] * direction[0],
    ]
}

/// 停車線相對入口節點線的橫向偏移（米，沿車道方向右方為正）。
///
/// 只在曲線起點離節點不遠時成立：入口車道起點在節點橫線上或其
/// 前後數米，路口內部曲線起點深入路口、離節點數十米，拿它量
/// 「離道路中心多遠」沒有意義。縱向距離逾 40 米或橫向逾 30 米
/// （分隔道路寬度量級以外）回 `None`，不把異常幾何當車道偏移。
fn lane_offset_at(node_at: Point, lane_start: Point, lane_dir: [f32; 2]) -> Option<f32> {
    let delta = [lane_start[0] - node_at[0], lane_start[1] - node_at[1]];
    let along = delta[0] * lane_dir[0] + delta[1] * lane_dir[1];
    let across = delta[0] * -lane_dir[1] + delta[1] * lane_dir[0];
    (along.abs() <= 40.0 && across.abs() <= 30.0).then_some(across)
}

/// 位置是否形似路口角落燈柱：橫向離車道中心 1.5 至 16 米（路邊至
/// 對面角落）、縱向不落後停車線超過 10 米。
fn corner_like(offset: [f32; 2]) -> bool {
    (1.5..=16.0).contains(&offset[1].abs()) && offset[0] >= -10.0
}

/// 同一號誌紀錄（同一 prefab 實例同一 semaphore id）可掛在入口與
/// 出口兩段導航曲線：出口段起點在路口對面，方向仍順向，停車線卻
/// 落在對向接近處——沿路線顯示即成「逆向位置」標記（Yu 2026-12-24
/// 馬爾摩直行實機，順向 5 米與對面 65 米同時出現）。逐紀錄只留
/// 停車線最上游（沿行車方向投影最小）的一顆，即入口段；同燈柱
/// 不同 id 者同理合併，對向接近不互相吞。回傳（保留清單，剔除數）。
/// 測速資產關鍵字：路徑／token 名小寫含任一者即探針命中。

/// 測速告示牌／相機標籤判定（builder 72）：正規化去分隔符後
/// 含 speedcamera（含 speed_camera／speed-cameras 告示牌）、
/// camerasign／signcamera 者收錄。英國 Speed cameras 告示牌後
/// 相機可能無 trigger／prefab 零件，告示牌本身即位置證據。
fn is_speed_camera_label(name: &str) -> bool {
    let normalized: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).flat_map(|c| c.to_lowercase()).collect();
    normalized.contains("speedcamera") || normalized.contains("radar")
        || (normalized.contains("camera") && normalized.contains("sign"))
        || (normalized.contains("speed") && normalized.contains("sign"))
}

/// sign 定義精確命中（builder 83）：只認模型路徑 /speedcamera/
/// 精確段，且模型檔名不可含 sign。警告牌路徑同樣含
/// /speedcamera/ 段（1132uk speedcamera_sign_uk2、467
/// speedcamera_sign_uk、dlc_it_322 speedcamera_sign_01_it），
/// 只看路徑段仍會收錄成第三顆三角牌（Yu 2026-12-26
/// 劍橋實機）；檔名含 sign 者是警告牌，排除。真相機檔名
/// 無 sign：1739 speedcamera_hw_small_01_fr（sign_name 雖
/// 寫 sign - fr）、pl091 speedcamera_hw_pl_2（在 /sign/
/// 資料夾下）皆保留；名稱不作證據，只看模型檔名。
fn is_camera_sign_label(path: &str) -> bool {
    // 診斷定案（builder 80）：1130 = Speedcamera hw uk 2，
    // 路徑 /model/speedcamera/speedcamera_hw_uk2.pmd，靠此入。
    let lower = path.to_ascii_lowercase();
    let filename = lower.rsplit('/').next().unwrap_or("");
    lower.contains("/speedcamera/") && !filename.contains("sign")
}

/// sign 警告牌否決（builder 83）：sign 定義模型檔名含 sign
/// 者為警告牌，RoadSide 其他關鍵字規則亦不可把它收回。
fn is_warning_sign_label(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let filename = lower.rsplit('/').next().unwrap_or("");
    lower.contains("/speedcamera/") && filename.contains("sign")
}

/// 資產標籤解析：token 先查 Definitions 全路徑表（model／curve／prefab
/// 模型／建築／地標／水體／結構組），查不到退回 token 短名解碼。
/// 回傳「短名|路徑」或其中之一，兩者皆無回 None（計 unresolved）。
fn resolve_label(definitions: &Definitions, token: u64) -> Option<String> {
    let path = definitions
        .model_paths
        .get(&token)
        .or_else(|| definitions.curve_paths.get(&token))
        .or_else(|| definitions.prefab_models.get(&token))
        .or_else(|| definitions.landmark_candidates.get(&token))
        .or_else(|| definitions.water_models.get(&token))
        .map(String::as_str)
        .or_else(|| definitions.buildings.get(&token).map(|b| b.path.as_str()))
        .or_else(|| definitions.structure_sets.get(&token).map(|s| s.path.as_str()));
    match (token_to_string(token), path) {
        (Some(name), Some(path)) => Some(format!("{name}|{path}")),
        (Some(name), None) => Some(name),
        (None, Some(path)) => Some(path.to_owned()),
        (None, None) => None,
    }
}

fn dedupe_semaphore_records(
    candidates: Vec<(TrafficLight, bool, (u64, u32))>,
) -> (Vec<(TrafficLight, bool)>, usize) {
    // 兩重去重，皆只留停車線最上游（沿行車方向投影最小）的一顆：
    // (a) 同一號誌紀錄（同一 prefab 實例同一 semaphore id）同方向；
    // (b) 同一 prefab 實例、同一燈柱位置（2 米內）、同方向——入口段
    // 與路口內段曲線的號誌 id 可以不同，(a) 救不了，(b) 以實體
    // 燈柱身份合併。方向必須同向（點積大於 0.7）才算重複：同一
    // 紀錄／燈柱若同時管對向接近，對向那顆是另一接近方向的真燈，
    // 不可被本方向吞掉——舊版不分方向，誰先出現誰勝出，是方向
    // 不對稱的來源之一（Yu 2026-12-25 馬爾摩換方向順逆同步）。
    let upstream = |candidate: &TrafficLight| {
        candidate.stop[0] * candidate.lane_dir[0]
            + candidate.stop[1] * candidate.lane_dir[1]
    };
    let mut kept: Vec<(TrafficLight, bool, (u64, u32))> = Vec::new();
    let mut dropped = 0;
    for (candidate, typed, key) in candidates {
        let duplicate = kept.iter().position(|(existing, _, existing_key)| {
            let same_way = existing.lane_dir[0] * candidate.lane_dir[0]
                + existing.lane_dir[1] * candidate.lane_dir[1]
                > 0.7;
            same_way
                && existing_key.0 == key.0
                && (existing_key.1 == key.1 || distance(existing.at, candidate.at) <= 2.0)
        });
        match duplicate {
            None => kept.push((candidate, typed, key)),
            Some(index) => {
                dropped += 1;
                if upstream(&candidate) < upstream(&kept[index].0) - 1.0 {
                    kept[index] = (candidate, typed, key);
                }
            }
        }
    }
    (
        kept.into_iter().map(|(candidate, typed, _)| (candidate, typed)).collect(),
        dropped,
    )
}

/// 相位候選資產分類：實例附加部件（parts）是否有實體號誌證據。
///
/// 數據依據（Yu 2026-12-25 兩份 builder 60 診斷，原版 42,496 燈／
/// ProMods 28,125 燈）：phase variant 只有 default/no_lines/sh_asp
/// 等路面變體，typed 亦大量 default，variant 不分真假；parts 才分：
/// typed 真燈帶 _semaphores 4,363／3,591，phase 帶 _smp
/// 1,405／1,463（un_cross 模板的 semaphore 部件縮寫）與
/// _semaphores 36／33；phase 大宗是 _crs/_cross（斑馬線）、
/// _prk/_parking（停車）、_gvr/_giveroad（讓行，1,798+1,563）、
/// _sng/_snga（標誌）、_stl（停車線）——讓行路口同樣有標誌與
/// 斑馬線，單憑 _sng 或 _cross 不算有燈證據。
/// 分類表：強證據＝semaphore 部件（_smp、_semaphore*、_smph*、
/// _trlights、_tr_light、_hang_light）；中證據＝標誌部件（_sng*）
/// 與停車線部件（_stl*／_stopline*）同時存在，但讓行部件
/// （_gvr*／_giveroad*）主導且無 semaphore 部件者屬讓行路口，
/// 中證據不成立（英國劍橋讓行路口誤報，2026-12-26 Yu 實機：
/// 無燈讓行路口顯示 25m／105m 燈膠囊；診斷中證據保留 493 顆
/// 中讓行主導佔 44 顆）。無證據相位候選
/// 剔除（寧缺勿假）；typed 真燈不經此分類，一律保留。
/// 馬爾摩真燈為 phase 且實機存在（2026-12-24），其 prefab 帶
/// semaphore 部件屬強證據保留；逐 prefab×parts 組合入診斷，
/// 若實機真燈被剔，組合計數可定位誤殺資產類再修正分類表。
/// 讓行部件標記（全圖一致，不分英國／大陸）：phase 層見
/// _gvr*／_giveroad*，typed 層另有 _giveway*／_gw_triangle／
/// _gvroad*／_giver* 等命名，統一收齊，免同一讓行路口換層
/// 換名便漏過分類（builder 71 劍橋誤報追蹤）。
fn give_way_parts(part_names: &[String]) -> bool {
    part_names.iter().any(|name| {
        name.starts_with("_gvr")
            || name.starts_with("_giveroad")
            || name.starts_with("_gvroad")
            || name.starts_with("_giver")
            || name.starts_with("_gw_")
            || name.contains("giveway")
    })
}

/// 明確 semaphore 部件（真燈強證據）：_semaphores／_smphrs／
/// _trf_lights／_hang_light 等。_smp 縮寫不在此列——它在讓行
/// 路口同樣出現（builder 70），只在無讓行部件時作強證據。
fn explicit_semaphore_parts(part_names: &[String]) -> bool {
    part_names.iter().any(|name| {
        name.contains("semaphor")
            || name.contains("smph")
            || name.contains("trlights")
            || name.contains("trf_lights")
            || name.contains("tr_light")
            || name.contains("hang_light")
    })
}

fn phase_signal_evidence(part_names: &[String]) -> bool {
    let give_way = give_way_parts(part_names);
    // 統一分類（全圖一致，不分英國／大陸；左行鏡像在顯示層
    // 處理）：明確 semaphore 部件（_semaphores 等）是真燈強
    // 證據，讓行部件共存亦保留；但 _smp 縮寫部件在讓行路口
    // 同樣出現（劍橋 GIVE WAY 無燈路口 builder 69 重建後仍
    // 顯示 15m 燈膠囊，2026-12-26 Yu 實機；診斷讓行＋_smp
    // 保留 48／49 顆），讓行主導時 _smp 不作強證據。此前
    // 大陸邏輯強證據優先於讓行檢查，正是誤報保留原因。
    // 馬爾摩真燈無讓行部件，_smp 強證據不受影響。
    let explicit_semaphore = explicit_semaphore_parts(part_names);
    if explicit_semaphore {
        return true;
    }
    if give_way {
        return false;
    }
    let smp = part_names
        .iter()
        .any(|name| name == "_smp" || name.starts_with("_smp_"));
    if smp {
        return true;
    }
    let sign = part_names.iter().any(|name| name.starts_with("_sng"));
    let stop_line = part_names
        .iter()
        .any(|name| name.starts_with("_stl") || name.contains("stopline") || name.contains("stop_line"));
    sign && stop_line
}

/// typed／model-only 候選的讓行 gate（builder 71）：typed 此前
/// 一律保留，理由是 type 已是 traffic_light；但同一 cross_temp
/// 模板既作真燈路口亦作讓行路口，區別在實例 parts——typed
/// 讓行部件（_giveroad 3,650、_giveway 1,504、_gw_triangle
/// 751，ProMods builder 70 診斷）數以千計，無明確 semaphore
/// 部件者即無實體燈的讓行路口，顯示膠囊即假陽性（劍橋
/// GIVE WAY 20m 膠囊，phase 收緊後仍在）。與 phase 同一
/// 統一邏輯：讓行主導且無明確 semaphore 部件（_smp 縮寫
/// 不算，理由同 phase）者剔除；無讓行部件者一律保留——
/// typed 真燈大宗 parts 為空／路面部件，靠模板本體帶燈，
/// 不可要求證據，否則馬爾摩等真燈誤殺。
fn typed_giveway_only(part_names: &[String]) -> bool {
    give_way_parts(part_names) && !explicit_semaphore_parts(part_names)
}

/// 相位候選的路口成組次級篩選：真路口紅綠燈多方向成組出現，
/// 孤立單方向相位多為讓行／優先控制（無實體燈）。保留條件：
/// 50 米內有橫向（點積絕對值不逾 0.7）候選，或 30 米內有
/// typed 真燈同向佐證。非相位候選（quality 2，或 typed 退路
/// quality 0 但經 `typed` 標記）一律保留——真燈不可漏。
/// 回傳（保留清單，孤立剔除數）。
fn filter_isolated_phase(candidates: Vec<(TrafficLight, bool)>) -> (Vec<TrafficLight>, usize) {
    let mut kept = Vec::new();
    let mut dropped = 0;
    for (index, (candidate, typed)) in candidates.iter().enumerate() {
        if *typed || candidate.quality == 2 {
            kept.push(*candidate);
            continue;
        }
        let supported = candidates.iter().enumerate().any(|(other_index, (other, other_typed))| {
            if other_index == index {
                return false;
            }
            let dot = candidate.lane_dir[0] * other.lane_dir[0]
                + candidate.lane_dir[1] * other.lane_dir[1];
            let gap = distance(candidate.stop, other.stop);
            (gap <= 50.0 && dot.abs() <= 0.7) || (gap <= 30.0 && *other_typed && dot > 0.7)
        });
        if supported {
            kept.push(*candidate);
        } else {
            dropped += 1;
        }
    }
    (kept, dropped)
}

/// 把不似燈柱的位置吸附到停車線路邊：縱向夾在停車線前後小範圍，
/// 橫向移到路邊 4.5 米（探針中位右偏量級），左右取原偏移的符號
/// （英國靠左的燈在左邊），無符號時取右邊。
fn snap_to_roadside(stop: Point, direction: [f32; 2], offset: [f32; 2]) -> Point {
    let side = if offset[1] < -0.5 { -1.0 } else { 1.0 };
    let along = offset[0].clamp(-2.0, 6.0);
    let across = side * 4.5;
    [
        stop[0] + direction[0] * along - direction[1] * across,
        stop[1] + direction[1] * along + direction[0] * across,
    ]
}

/// 一組偏移的中位縱向／橫向（診斷用）；空組回零。
fn median_offset(offsets: &[[f32; 2]]) -> [f32; 2] {
    let median = |axis: usize| {
        if offsets.is_empty() {
            return 0.0;
        }
        let mut values: Vec<f32> = offsets.iter().map(|offset| offset[axis]).collect();
        values.sort_by(|a, b| a.total_cmp(b));
        values[values.len() / 2]
    };
    [median(0), median(1)]
}

/// prefab 提供的標記地點：同類合併至其生成點或休息觸發點中心，次序按首次出現。
fn collect_prefab_markers(prefab: &Prefab, hotel: bool) -> Vec<(MarkerKind, Point)> {
    let rest = token::string_to_token(REST_TRIGGER_ACTION);
    let resting = if hotel { MarkerKind::HotelStay } else { MarkerKind::RestParking };
    let spawned = prefab.spawn_points.iter().filter_map(|point| Some((MarkerKind::from_spawn(point.kind)?, point.position)));
    let rests = prefab.triggers.iter().filter(|trigger| Some(trigger.action) == rest).map(|t| (resting, t.position));
    let mut places: Vec<(MarkerKind, Point, f32)> = Vec::new();
    for (place, at) in spawned.chain(rests) {
        if let Some((_, sum, count)) = places.iter_mut().find(|(seen, _, _)| *seen == place) {
            sum[0] += at[0];
            sum[1] += at[1];
            *count += 1.0;
        } else {
            places.push((place, at, 1.0));
        }
    }
    let own_icon = places.iter().any(|(place, _, _)| matches!(place, MarkerKind::OwnedGarage | MarkerKind::TruckDealer));
    places
        .into_iter()
        .filter(|(place, _, _)| !(own_icon && *place == MarkerKind::RestParking))
        .map(|(place, sum, count)| (place, [sum[0] / count, sum[1] / count]))
        .collect()
}

/// 此 prefab 是否有地圖標記地點。
pub fn has_places(prefab: &Prefab) -> bool {
    !collect_prefab_markers(prefab, false).is_empty()
}

fn path_indicates_hotel(path: &str) -> bool {
    path.split('/').any(|part| part == "hotel" || part.starts_with("hotel_"))
}

fn standalone_rest_points(triggers: &[Point], prefab_markers: &[(MarkerKind, Point)]) -> Vec<Point> {
    let resting = |place: MarkerKind| matches!(place, MarkerKind::RestParking | MarkerKind::HotelStay);
    let mut rests: Vec<Point> = Vec::new();
    for &at in triggers {
        let known = prefab_markers.iter().any(|&(place, there)| resting(place) && distance(at, there) < REST_BESIDE_PREFAB_M)
            || rests.iter().any(|&there| distance(at, there) < SAME_STANDALONE_REST_M);
        if !known {
            rests.push(at);
        }
    }
    rests
}

// ── 燃料品牌與經銷商 ──

struct FuelBrandIndex {
    brand_tokens: HashSet<u64>,
    station_names: HashMap<u64, String>,
}

#[derive(Clone, Copy)]
enum CompanySiteKind {

    OwnStation(u64),

    OpenSite(Point),

    DepotSite,
}

/// 把站點歸屬燃料公司；爭奪時取距離較近者，等距取公司編號較小者。
fn assign_brand_stations(sites: &[(u64, CompanySiteKind)], stations: &[(u64, Point)]) -> HashMap<u64, Vec<u64>> {

    let mut brands: HashMap<u64, Option<Vec<(u64, f32)>>> = HashMap::new();
    for &(company, site) in sites {
        let found: Vec<(u64, f32)> = match site {
            CompanySiteKind::OwnStation(prefab) => vec![(prefab, 0.0)],
            CompanySiteKind::OpenSite(at) => stations
                .iter()
                .map(|&(prefab, middle)| (prefab, (middle[0] - at[0]).hypot(middle[1] - at[1])))
                .filter(|&(_, away)| away <= BRAND_STATION_REACH_M)
                .collect(),
            CompanySiteKind::DepotSite => Vec::new(),
        };
        let owned = brands.entry(company).or_insert_with(|| Some(Vec::new()));
        match owned.as_mut() {
            Some(list) if !found.is_empty() => list.extend(found),
            _ => *owned = None,
        }
    }
    let brands: Vec<(u64, Vec<(u64, f32)>)> =
        brands.into_iter().filter_map(|(company, owned)| Some((company, owned?))).collect();

    let owner = station_owners(&brands);
    brands
        .into_iter()
        .map(|(company, owned)| {
            let mine = owned
                .into_iter()
                .filter(|(station, _)| owner.get(station).is_some_and(|&(_, best)| best == company))
                .map(|(station, _)| station)
                .collect();
            (company, mine)
        })
        .collect()
}

/// 每個站點的歸屬：距離優先，等距取公司編號較小者。
fn station_owners(brands: &[(u64, Vec<(u64, f32)>)]) -> HashMap<u64, (f32, u64)> {
    let mut owner: HashMap<u64, (f32, u64)> = HashMap::new();
    for (company, owned) in brands {
        for &(station, away) in owned {
            let best = owner.entry(station).or_insert((away, *company));
            if (away, *company) < *best {
                *best = (away, *company);
            }
        }
    }
    owner
}

/// 辨認全部據點皆為加油站的燃料公司，及其站點名稱。
fn collect_fuel_brands(map: &Map, definitions: &Definitions, strings: &Strings, prefabs: &mut Prefabs) -> FuelBrandIndex {
    let mut models = HashMap::new();
    let mut stations = Vec::new();
    for item in &map.items {
        let ItemData::Prefab { model, .. } = &item.data else { continue };
        models.insert(item.uid, *model);
        let Some(prefab) = prefabs.get(*model) else { continue };
        let points = &prefab.spawn_points;
        if !points.is_empty() && points.iter().all(|point| point.kind == SpawnKind::Fuel) {
            let [x0, z0, x1, z1] = item.bounds;
            stations.push((item.uid, [(x0 + x1) / 2.0, (z0 + z1) / 2.0]));
        }
    }
    let mut sites = Vec::new();
    for item in &map.items {
        let ItemData::Company { company, prefab, node, .. } = &item.data else { continue };
        let site = match models.get(prefab).and_then(|model| prefabs.get(*model)) {
            Some(own) if own.spawn_points.iter().any(|point| point.kind == SpawnKind::Fuel) => CompanySiteKind::OwnStation(*prefab),
            Some(own) if own.spawn_points.is_empty() => match map.nodes.get(node) {
                Some(node) => CompanySiteKind::OpenSite(ground_point(node.position)),
                None => CompanySiteKind::DepotSite,
            },
            _ => CompanySiteKind::DepotSite,
        };
        sites.push((*company, site));
    }
    let mut brands = FuelBrandIndex { brand_tokens: HashSet::new(), station_names: HashMap::new() };
    for (company, owned) in assign_brand_stations(&sites, &stations) {
        let Some(name) = definitions.companies.get(&company) else { continue };
        let name = strings.resolve(name).unwrap_or(name);
        brands.station_names.extend(owned.into_iter().map(|station| (station, name.to_owned())));
        brands.brand_tokens.insert(company);
    }
    brands
}

/// 由經銷商 prefab 路徑取得品牌顯示名稱；無品牌資料夾時為 `None`。
fn dealer_display_name(path: &str, strings: &Strings) -> Option<String> {
    let brand = path.strip_prefix("/prefab2/truck_dealer/")?.split_once('/')?.0;
    match DEALER_FOLDER_NAMES.iter().find(|(folder, _)| *folder == brand) {
        Some((_, name)) => Some((*name).to_owned()),
        None => strings.resolve(&format!("@@brand_{brand}@@")).map(str::to_owned),
    }
}

// ── 目的地與道路端點 ──

fn city_area_boxes(map: &Map) -> Vec<(u64, [f32; 4])> {
    map.items
        .iter()
        .filter_map(|item| match &item.data {
            ItemData::City { city, width, height, .. } => {
                let [x, z] = [item.bounds[0], item.bounds[1]];
                Some((*city, [x, z, x + width, z + height]))
            }
            _ => None,
        })
        .collect()
}

/// 地點所屬城市：先取所在城市範圍，否則取可達範圍內最近者。
fn owning_city(at: Point, areas: &[(u64, [f32; 4])]) -> Option<u64> {
    let outside =
        |[x0, z0, x1, z1]: [f32; 4]| (x0 - at[0]).max(at[0] - x1).max(0.0).hypot((z0 - at[1]).max(at[1] - z1).max(0.0));
    areas
        .iter()
        .map(|&(city, area)| (outside(area), city))
        .filter(|&(distance, _)| distance <= CITY_ASSIGNMENT_REACH_M)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, city)| city)
}

/// 同類同名且距離在門檻內的目地只保留先出現者。
fn dedupe_destinations(destinations: Vec<Destination>) -> Vec<Destination> {
    let cell = |at: Point| ((at[0] / DUPLICATE_DESTINATION_M).floor() as i32, (at[1] / DUPLICATE_DESTINATION_M).floor() as i32);
    let mut kept: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    let mut each = Vec::new();
    for destination in destinations {
        let (x, z) = cell(destination.at);
        let seen = (x - 1..=x + 1).flat_map(|x| (z - 1..=z + 1).map(move |z| (x, z))).any(|near| {
            kept.get(&near).is_some_and(|indices| {
                indices.iter().any(|&i: &usize| {
                    let other: &Destination = &each[i];
                    other.kind == destination.kind
                        && other.name == destination.name
                        && distance(other.at, destination.at) <= DUPLICATE_DESTINATION_M
                })
            })
        });
        if !seen {
            kept.entry((x, z)).or_default().push(each.len());
            each.push(destination);
        }
    }
    each
}

fn prefab_through_routes(prefab: &Prefab, nodes: &[u64], origin: usize, placement: &PrefabPlacement, ends: &[(u64, Point)]) -> Vec<Through> {
    let world = |own: usize| nodes.get(geometry::prefab_world_node(own, origin, nodes.len())).copied();
    let joined = |uid: &u64| ends.iter().any(|(end, _)| end == uid);
    let mut ways = Vec::new();
    for own_from in 0..prefab.nodes.len() {
        for own_to in 0..prefab.nodes.len() {
            let (Some(from), Some(to)) = (world(own_from), world(own_to)) else { continue };
            if own_from == own_to || !joined(&from) || !joined(&to) {
                continue;
            }
            if let Some(path) = prefab.path(own_from, own_to) {
                ways.push(Through { from, to, line: path.iter().map(|p| placement.place(*p)).collect() });
            }
        }
    }
    ways
}

fn joined_prefab_ends(map: &Map, nodes: &[u64]) -> Vec<(u64, Point)> {
    nodes
        .iter()
        .filter_map(|uid| {
            let node = map.nodes.get(uid)?;
            let joined = node.forward_item != 0 && node.backward_item != 0;
            joined.then_some((*uid, ground_point(node.position)))
        })
        .collect()
}

fn closest_joined_end(ends: &[(u64, Point)], at: Point) -> Option<u64> {
    ends.iter().min_by(|a, b| distance(a.1, at).total_cmp(&distance(b.1, at))).map(|&(node, _)| node)
}

/// 以格網索引可駕駛道路端點，供最近節點查詢。
#[derive(Default)]
struct RoadEndIndex {
    buckets: HashMap<(i32, i32), Vec<(u64, Point)>>,
}

impl RoadEndIndex {
    fn cell_key(at: Point) -> (i32, i32) {
        ((at[0] / ROAD_END_CELL_M).floor() as i32, (at[1] / ROAD_END_CELL_M).floor() as i32)
    }

    fn register_node(&mut self, node: u64, at: Point) {
        self.buckets.entry(Self::cell_key(at)).or_default().push((node, at));
    }

    fn nearest_matching(&self, at: Point, reach: f32, such: &dyn Fn(u64) -> bool) -> Option<u64> {
        let (x, z) = Self::cell_key(at);
        let cells = (reach / ROAD_END_CELL_M).ceil() as i32;
        (x - cells..=x + cells)
            .flat_map(|x| (z - cells..=z + cells).map(move |z| (x, z)))
            .filter_map(|cell| self.buckets.get(&cell))
            .flatten()
            .map(|&(node, there)| (node, distance(at, there)))
            .filter(|&(node, d)| d <= reach && such(node))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(node, _)| node)
    }
}

// ── 地形拆分 ──

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuadGroundKind {
    PaintedWater,
    DryLand,
}

struct GroundSplit {
    land_outlines: Vec<Vec<Point>>,
    land_quads: Vec<[HeightPoint; 4]>,
    water_piece: Option<PaintedPiece>,
}

fn side_has_dry_land(definitions: &Definitions, side: &TerrainSide) -> bool {
    let grid = &side.grid;
    for col in 0..grid.cols {
        for row in 0..grid.rows {
            let is_water = grid.material_at(row, col).is_some_and(|m| definitions.water_materials.contains(&m));
            if !is_water {
                return true;
            }
        }
    }
    false
}

fn water_region_outlines(
    grid: &QuadGrid,
    is_water: impl Fn(u16, u16) -> bool,
    corner: impl Fn(u16, u16) -> Point,
) -> Vec<Vec<Vec<Point>>> {
    terrain::region_outlines(grid.rows, grid.cols, is_water)
        .into_iter()
        .map(|shape| {
            shape.into_iter().map(|ring| ring.into_iter().map(|(col, row)| corner(col, row)).collect()).collect()
        })
        .collect()
}

/// 把地形帶一側拆成陸地外框、陸地四邊形與塗色水面。
fn split_terrain_strip(
    definitions: &Definitions,
    (start, end, length): (&Node, &Node, f32),
    inner: f32,
    side: &TerrainSide,
    relief: &Relief,
    sign: f32,
) -> GroundSplit {
    let grid = &side.grid;
    if grid.rows == 0 || grid.cols == 0 {
        return GroundSplit { land_outlines: Vec::new(), land_quads: Vec::new(), water_piece: None };
    }
    let frames: Vec<geometry::Frame> = (0..=usize::from(grid.cols))
        .map(|col| {
            let (p, right) = surface::frame(start, end, f64::from(length), col as f64 / f64::from(grid.cols), true);
            geometry::Frame {
                point: [p[0] as f32, p[2] as f32],
                right: [right[0] as f32, right[1] as f32],
                height: p[1] as f32,
            }
        })
        .collect();
    let profile = definitions.terrain_profiles.get(&relief.profile);
    let ground = terrain::side_ground(&frames, inner, sign, side, relief, profile, start.position);
    let kind = |row: u16, col: u16| {
        if grid.material_at(row, col).is_some_and(|m| definitions.water_materials.contains(&m)) {
            QuadGroundKind::PaintedWater
        } else {
            QuadGroundKind::DryLand
        }
    };

    let land_runs = grid
        .runs(|row, col| kind(row, col) == QuadGroundKind::DryLand)
        .into_iter()
        .map(|(col, first, last)| {
            let near = (first..=last + 1).map(|row| ground.vertex(col, row));
            let far = (first..=last + 1).rev().map(|row| ground.vertex(col + 1, row));
            near.chain(far).map(|v| [v[0], v[2]]).collect()
        })
        .collect();
    let quad = |row: u16, col: u16| {
        [
            ground.vertex(col, row),
            ground.vertex(col + 1, row),
            ground.vertex(col + 1, row + 1),
            ground.vertex(col, row + 1),
        ]
    };
    let of_kind = |wanted: QuadGroundKind| -> Vec<[HeightPoint; 4]> {
        (0..grid.cols)
            .flat_map(|col| (0..grid.rows).map(move |row| (row, col)))
            .filter(|&(row, col)| kind(row, col) == wanted)
            .map(|(row, col)| quad(row, col))
            .collect()
    };
    let water_quads = of_kind(QuadGroundKind::PaintedWater);
    let water = (!water_quads.is_empty()).then(|| PaintedPiece {
        quad_tiles: water_quads,
        outlines: water_region_outlines(
            grid,
            |row, col| kind(row, col) == QuadGroundKind::PaintedWater,
            |col, row| {
                let v = ground.vertex(col, row);
                [v[0], v[2]]
            },
        ),
        always_shown: false,
    });
    GroundSplit { land_outlines: land_runs, land_quads: of_kind(QuadGroundKind::DryLand), water_piece: water }
}

/// 把 Bezier 區塊拆成陸地與塗色水面；列沿 x、欄沿 z。
fn split_bezier_patch(
    definitions: &Definitions,
    node: &Node,
    control_points: &[[[f32; 3]; 4]; 4],
    grid: &QuadGrid,
) -> GroundSplit {

    let at = |row: u16, col: u16| -> HeightPoint {
        let (u, v) = (row as f32 / grid.rows as f32, col as f32 / grid.cols as f32);
        let p = geometry::bezier_patch_point(control_points, u, v);
        let [x, z] = geometry::from_node_frame(node, [p[0], p[2]]);
        [x, node.position[1] + p[1], z]
    };
    let is_water = |row, col| grid.material_at(row, col).is_some_and(|m| definitions.water_materials.contains(&m));
    let (mut land_runs, mut land, mut water_quads) = (Vec::new(), Vec::new(), Vec::new());
    for col in 0..grid.cols {
        for row in 0..grid.rows {
            let quad = [at(row, col), at(row + 1, col), at(row + 1, col + 1), at(row, col + 1)];
            if is_water(row, col) {
                water_quads.push(quad);
            } else {
                land_runs.push(quad.iter().map(|v| [v[0], v[2]]).collect());
                land.push(quad);
            }
        }
    }
    let water = (!water_quads.is_empty()).then(|| PaintedPiece {
        quad_tiles: water_quads,
        outlines: water_region_outlines(grid, is_water, |col, row| {
            let v = at(row, col);
            [v[0], v[2]]
        }),
        always_shown: false,
    });
    GroundSplit { land_outlines: land_runs, land_quads: land, water_piece: water }
}

fn road_surface_quads(line: &[Point], heights: &[f32], width: f32) -> Vec<[HeightPoint; 4]> {
    let half = width / 2.0;
    (0..line.len().saturating_sub(1).min(heights.len().saturating_sub(1)))
        .filter_map(|i| {
            let (a, b) = (line[i], line[i + 1]);
            let way = unit_direction(a, b)?;
            let across = [-way[1] * half, way[0] * half];
            let (ha, hb) = (heights[i], heights[i + 1]);
            Some([
                [a[0] + across[0], ha, a[1] + across[1]],
                [b[0] + across[0], hb, b[1] + across[1]],
                [b[0] - across[0], hb, b[1] - across[1]],
                [a[0] - across[0], ha, a[1] - across[1]],
            ])
        })
        .collect()
}

// ── 格網索引 ──

type CellSpan = [i32; 4];

fn quad_cell_span(quad: &[HeightPoint; 4], size: f32) -> Option<CellSpan> {
    if !quad.iter().flatten().all(|v| v.is_finite()) {
        return None;
    }
    let (x0, x1) = quad.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v[0]), hi.max(v[0])));
    let (z0, z1) = quad.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v[2]), hi.max(v[2])));
    let cell = |v: f32| (v / size).floor() as i32;
    Some([cell(x0), cell(z0), cell(x1), cell(z1)])
}

fn span_intersection(a: CellSpan, b: CellSpan) -> Option<CellSpan> {
    let met = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    (met[0] <= met[2] && met[1] <= met[3]).then_some(met)
}

fn span_cell_total(range: CellSpan) -> u64 {
    (i64::from(range[2]) - i64::from(range[0]) + 1) as u64 * (i64::from(range[3]) - i64::from(range[1]) + 1) as u64
}

fn span_cells(range: CellSpan) -> impl Iterator<Item = (i32, i32)> {
    (range[0]..=range[2]).flat_map(move |x| (range[1]..=range[3]).map(move |z| (x, z)))
}

fn quad_cells_within(quad: &[HeightPoint; 4], size: f32, within: CellSpan) -> impl Iterator<Item = (i32, i32)> {
    quad_cell_span(quad, size).and_then(|range| span_intersection(range, within)).into_iter().flat_map(span_cells)
}

/// 以格網索引四邊形所屬物件；過寬四邊形整體保留，查詢成本不隨跨度失控。
struct QuadCellIndex {
    cell_size: f32,
    buckets: HashMap<(i32, i32), Vec<u32>>,
    filed_range: Option<CellSpan>,
    oversized: Vec<(CellSpan, u32)>,
}

impl QuadCellIndex {

    const MAX_FILED_CELLS: u64 = 1 << 16;

    fn new(size: f32) -> Self {
        Self { cell_size: size, buckets: HashMap::new(), filed_range: None, oversized: Vec::new() }
    }

    fn register(&mut self, quads: &[[HeightPoint; 4]], thing: u32) {
        let mut reached: Vec<(i32, i32)> = Vec::new();
        for range in quads.iter().filter_map(|quad| quad_cell_span(quad, self.cell_size)) {
            crate::phases::most("cells a quad of water reaches", span_cell_total(range));
            if span_cell_total(range) > Self::MAX_FILED_CELLS {
                self.oversized.push((range, thing));
            } else {
                reached.extend(span_cells(range));
            }
        }
        sorted_unique(&mut reached);
        for cell in reached {
            self.filed_range = Some(match self.filed_range {
                None => [cell.0, cell.1, cell.0, cell.1],
                Some(r) => [r[0].min(cell.0), r[1].min(cell.1), r[2].max(cell.0), r[3].max(cell.1)],
            });
            self.buckets.entry(cell).or_default().push(thing);
        }
    }

    fn lookup(&self, quad: &[HeightPoint; 4]) -> Vec<u32> {
        let Some(range) = quad_cell_span(quad, self.cell_size) else { return Vec::new() };
        let mut found: Vec<u32> = Vec::new();
        if let Some(asked) = self.filed_range.and_then(|filed| span_intersection(range, filed)) {
            if span_cell_total(asked) <= self.buckets.len() as u64 {
                found.extend(span_cells(asked).filter_map(|cell| self.buckets.get(&cell)).flatten());
            } else {
                found.extend(
                    self.buckets
                        .iter()
                        .filter(|((x, z), _)| (asked[0]..=asked[2]).contains(x) && (asked[1]..=asked[3]).contains(z))
                        .flat_map(|(_, things)| things),
                );
            }
        }
        found.extend(self.oversized.iter().filter(|(wide, _)| span_intersection(*wide, range).is_some()).map(|&(_, thing)| thing));
        found
    }
}

// ── 塗色水面狀態 ──

/// 帶高度的點：x、高度（遊戲的 y）、z。
type HeightPoint = [f32; 3];

/// 一片塗色水面：四邊形連高度、外框連同孔洞，以及是否永遠原樣顯示。
struct PaintedPiece {
    quad_tiles: Vec<[HeightPoint; 4]>,
    outlines: Vec<Vec<Vec<Point>>>,
    always_shown: bool,
}

type PaintDispatch = (usize, PaintedPiece, Vec<[HeightPoint; 4]>);

type PaintResult = (usize, Vec<Vec<Vec<Point>>>);

/// 在背景執行緒繪製塗色水面片段的工作池。
struct PaintWorkerPool {
    job_sender: Option<std::sync::mpsc::Sender<PaintDispatch>>,
    result_receiver: std::sync::Mutex<std::sync::mpsc::Receiver<PaintResult>>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl PaintWorkerPool {

    fn new(stop: std::sync::Arc<std::sync::atomic::AtomicBool>, gate: std::sync::Arc<crate::threads::Gate>) -> Self {
        let (jobs, waiting) = std::sync::mpsc::channel::<PaintDispatch>();
        let (done, painted) = std::sync::mpsc::channel::<PaintResult>();
        let waiting = std::sync::Arc::new(std::sync::Mutex::new(waiting));
        let workers = (0..crate::threads::for_a_build())
            .map(|_| {
                let (waiting, done, stop, gate) = (waiting.clone(), done.clone(), stop.clone(), gate.clone());
                std::thread::spawn(move || {
                    loop {
                        let job = waiting.lock().unwrap_or_else(|e| e.into_inner()).recv();
                        let Ok((index, piece, covers)) = job else { break };
                        let shown = {
                            let _slot = gate.enter();
                            visible_water_shapes(&piece, &covers, &stop)
                        };
                        if done.send((index, shown)).is_err() {
                            break;
                        }
                    }
                })
            })
            .collect();
        Self { job_sender: Some(jobs), result_receiver: std::sync::Mutex::new(painted), threads: workers }
    }

    fn submit(&self, index: usize, piece: PaintedPiece, covers: Vec<[HeightPoint; 4]>) {
        if let Some(jobs) = &self.job_sender {
            let _ = jobs.send((index, piece, covers));
        }
    }

    fn collect_all(mut self, pieces: usize, progress: &mut dyn FnMut(f32)) -> Vec<Vec<Vec<Vec<Point>>>> {
        drop(self.job_sender.take());
        let mut done = vec![Vec::new(); pieces];
        let mut count = 0;
        let painted = self.result_receiver.into_inner().unwrap_or_else(|e| e.into_inner());
        for (index, shapes) in painted.iter() {
            done[index] = shapes;
            count += 1;
            if count % 64 == 0 {
                progress(count as f32 / pieces.max(1) as f32);
            }
            if count == pieces {
                break;
            }
        }

        for worker in self.threads.drain(..) {
            if let Err(panic) = worker.join() {
                std::panic::resume_unwind(panic);
            }
        }
        done
    }
}

/// 塗色水面與其上陸地的收集狀態；水面只在無更高陸地遮蓋處顯示。
struct PaintedWaterState {
    fragments: Vec<PaintedPiece>,
    lowest_heights: Vec<f32>,
    always_shown_flags: Vec<bool>,
    index: QuadCellIndex,
    land_covers: Vec<Vec<[HeightPoint; 4]>>,
    dispatched: Vec<bool>,
    worker_pool: Option<PaintWorkerPool>,
    has_cover: Vec<bool>,
    arrived_late: bool,
    painted_area: f32,
}

impl PaintedWaterState {

    fn new(
        pieces: Vec<PaintedPiece>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        gate: std::sync::Arc<crate::threads::Gate>,
    ) -> Self {
        let mut cells = QuadCellIndex::new(WATER_INDEX_CELL_M);
        for (index, piece) in pieces.iter().enumerate() {
            cells.register(&piece.quad_tiles, index as u32);
        }
        let lowest =
            pieces.iter().map(|piece| piece.quad_tiles.iter().flatten().map(|v| v[1]).fold(f32::MAX, f32::min)).collect();
        let covers = vec![Vec::new(); pieces.len()];
        let area = pieces.iter().flat_map(|piece| &piece.outlines).map(|shape| outline_area_m2(shape)).sum();
        let (sent, covered) = (vec![false; pieces.len()], vec![false; pieces.len()]);
        let open = pieces.iter().map(|piece| piece.always_shown).collect();
        let painter = Some(PaintWorkerPool::new(stop, gate));
        Self { fragments: pieces, lowest_heights: lowest, index: cells, land_covers: covers, dispatched: sent, worker_pool: painter, has_cover: covered, arrived_late: false, painted_area: area, always_shown_flags: open }
    }

    fn note_land_quad(&mut self, quad: &[HeightPoint; 4]) {
        for piece in self.pieces_under_land(quad) {
            self.retain_cover(piece, quad);
        }
    }

    fn retain_cover(&mut self, piece: u32, quad: &[HeightPoint; 4]) {
        let piece = piece as usize;
        if self.dispatched[piece] {
            self.arrived_late = true;
            return;
        }
        self.land_covers[piece].push(*quad);
        self.has_cover[piece] = true;
    }

    fn pieces_under_land(&self, quad: &[HeightPoint; 4]) -> Vec<u32> {
        let top = quad.iter().map(|v| v[1]).fold(f32::MIN, f32::max);
        let mut under: Vec<u32> = self.index.lookup(quad)
            .into_iter()
            .filter(|&piece| !self.always_shown_flags[piece as usize] && top > self.lowest_heights[piece as usize] + LAND_CLEARANCE_OVER_WATER_M)
            .collect();
        sorted_unique(&mut under);
        under
    }

    fn pieces_near(&self, quad: &[HeightPoint; 4]) -> Vec<u32> {
        let mut near: Vec<u32> = self.index.lookup(quad);
        sorted_unique(&mut near);
        near
    }

    fn retain_covers(&mut self, covered: &[(u32, [HeightPoint; 4])]) {
        for (piece, quad) in covered {
            self.retain_cover(*piece, quad);
        }
    }

    fn covers_for(&self, quads: &[[HeightPoint; 4]]) -> Vec<(u32, [HeightPoint; 4])> {
        quads.iter().flat_map(|quad| self.pieces_under_land(quad).into_iter().map(move |piece| (piece, *quad))).collect()
    }

    fn note_junction_ground(&mut self, points: &[HeightPoint]) {
        let hull = ground_convex_hull(points);
        for i in 1..hull.len().saturating_sub(1) {
            self.note_land_quad(&[hull[0], hull[i], hull[i + 1], hull[i + 1]]);
        }
    }

    fn collect_shown(&mut self, progress: &mut dyn FnMut(f32)) -> Vec<Vec<Vec<Point>>> {
        let left: Vec<usize> = (0..self.fragments.len()).filter(|&piece| !self.dispatched[piece]).collect();
        self.dispatch_pieces(&left);
        let mut done = self.worker_pool.take().map(|painter| painter.collect_all(self.fragments.len(), progress)).unwrap_or_default();
        done.iter_mut().flat_map(std::mem::take).collect()
    }

    fn dispatch_pieces(&mut self, pieces: &[usize]) {
        for &index in pieces {
            self.dispatched[index] = true;
            let empty = PaintedPiece { quad_tiles: Vec::new(), outlines: Vec::new(), always_shown: false };
            let piece = std::mem::replace(&mut self.fragments[index], empty);
            if let Some(painter) = &self.worker_pool {
                painter.submit(index, piece, std::mem::take(&mut self.land_covers[index]));
            }
        }
    }

    fn covered_count(&self) -> usize {
        self.has_cover.iter().filter(|&&covered| covered).count()
    }
}

// ── 水面可見形狀 ──

fn lattice_dimensions(width: f32, depth: f32, step: f32) -> (usize, usize) {
    let reach = 2.0 * step;
    let across = |length: f32| (((length + 2.0 * reach) / step).ceil() as usize).saturating_add(1);
    (across(width), across(depth))
}

fn water_sampling_step(width: f32, depth: f32) -> Option<f32> {
    if !width.is_finite() || !depth.is_finite() {
        return None;
    }
    let mut step = WATER_SAMPLE_STEP_M;
    loop {
        let (nx, nz) = lattice_dimensions(width, depth, step);
        if (nx as u64).saturating_mul(nz as u64) <= MAX_WATER_LATTICE_POINTS {
            return Some(step);
        }
        step *= 2.0;
    }
}

fn triangle_height_at(triangle: &[HeightPoint; 3], p: Point) -> Option<f32> {
    let [a, b, c] = *triangle;
    let det = (b[2] - c[2]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[2] - c[2]);
    if det.abs() < 1e-9 {
        return None;
    }
    let u = ((b[2] - c[2]) * (p[0] - c[0]) + (c[0] - b[0]) * (p[1] - c[2])) / det;
    let v = ((c[2] - a[2]) * (p[0] - c[0]) + (a[0] - c[0]) * (p[1] - c[2])) / det;
    let t = 1.0 - u - v;
    const EDGE: f32 = -1e-5;
    (u >= EDGE && v >= EDGE && t >= EDGE).then(|| u * a[1] + v * b[1] + t * c[1])
}

/// 移除被陸地完全圍住且佔比過小的水面碎片；貼近開放邊緣者保留。
fn remove_enclosed_crumbs(field: &mut [f32], at_edge: &[bool], w: usize, h: usize, crumb: usize, reach: f32) {
    let mut seen = vec![false; w * h];
    for start in 0..w * h {
        if field[start] <= 0.0 || seen[start] {
            continue;
        }
        let mut pocket = vec![start];
        seen[start] = true;
        let mut next = 0;
        while let Some(&at) = pocket.get(next) {
            next += 1;
            let (x, y) = (at % w, at / w);
            for neighbour in [
                (x > 0).then(|| at - 1),
                (x + 1 < w).then(|| at + 1),
                (y > 0).then(|| at - w),
                (y + 1 < h).then(|| at + w),
            ]
            .into_iter()
            .flatten()
            {
                if field[neighbour] > 0.0 && !seen[neighbour] {
                    seen[neighbour] = true;
                    pocket.push(neighbour);
                }
            }
        }
        if pocket.len() < crumb && !pocket.iter().any(|&at| at_edge[at]) {
            for at in pocket {
                field[at] = -reach;
            }
        }
    }
}

/// 計算一片塗色水面在覆蓋陸地之下實際露出的外框；停止時交回空結果。
fn visible_water_shapes(
    piece: &PaintedPiece,
    covers: &[[HeightPoint; 4]],
    stop: &std::sync::atomic::AtomicBool,
) -> Vec<Vec<Vec<Point>>> {
    let stopped = || stop.load(std::sync::atomic::Ordering::Relaxed);
    if covers.is_empty() {
        return piece.outlines.clone();
    }
    let cell = |x: f32, z: f32| ((x / WATER_LOOKUP_CELL_M).floor() as i32, (z / WATER_LOOKUP_CELL_M).floor() as i32);

    let ((x0, x1), (z0, z1)) = quad_extents(&piece.quad_tiles);
    let Some(step) = water_sampling_step(x1 - x0, z1 - z0) else { return piece.outlines.clone() };
    let reach = 2.0 * step;
    let origin = [x0 - reach, z0 - reach];
    let (nx, nz) = lattice_dimensions(x1 - x0, z1 - z0, step);
    crate::phases::most("painted water's lattice, points", nx as u64 * nz as u64);

    let looked = {
        let past = reach + step;
        let (a, b) = (
            cell(origin[0] - past, origin[1] - past),
            cell(origin[0] + nx as f32 * step + past, origin[1] + nz as f32 * step + past),
        );
        [a.0, a.1, b.0, b.1]
    };

    let triangles = |quads: &[[HeightPoint; 4]]| {
        let triangles: Vec<[HeightPoint; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
        let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (index, triangle) in triangles.iter().enumerate() {
            if index % 1024 == 0 && stopped() {
                break;
            }
            let quad = [triangle[0], triangle[1], triangle[2], triangle[2]];
            for key in quad_cells_within(&quad, WATER_LOOKUP_CELL_M, looked) {
                cells.entry(key).or_default().push(index as u32);
            }
        }
        (triangles, cells)
    };
    let (water_mesh, water_buckets) = triangles(&piece.quad_tiles);
    let (land, land_buckets) = triangles(covers);

    let outline_edges: Vec<(Point, Point)> = piece
        .outlines
        .iter()
        .flatten()
        .flat_map(|ring| (0..ring.len()).map(|i| (ring[i], ring[(i + 1) % ring.len()])))
        .collect();
    let mut edge_buckets: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
    for (index, &(a, b)) in outline_edges.iter().enumerate() {
        let (x0, x1) = (a[0].min(b[0]) - reach, a[0].max(b[0]) + reach);
        let (z0, z1) = (a[1].min(b[1]) - reach, a[1].max(b[1]) + reach);
        let ((cx0, cz0), (cx1, cz1)) = (cell(x0, z0), cell(x1, z1));
        for key in span_intersection([cx0, cz0, cx1, cz1], looked).into_iter().flat_map(span_cells) {
            edge_buckets.entry(key).or_default().push(index as u32);
        }
    }
    let heights_at = |triangles: &[[HeightPoint; 3]], cells: &HashMap<(i32, i32), Vec<u32>>, p: Point| {
        cells
            .get(&cell(p[0], p[1]))
            .into_iter()
            .flatten()
            .filter_map(|&index| triangle_height_at(&triangles[index as usize], p))
            .collect::<Vec<f32>>()
    };
    let (w, h) = (nx + 2, nz + 2);
    let mut visibility_field = vec![-reach; w * h];

    let mut touches_open_edge = vec![false; w * h];
    for j in 0..nz {
        if stopped() {
            return Vec::new();
        }
        for i in 0..nx {
            let p = [origin[0] + i as f32 * step, origin[1] + j as f32 * step];
            let water_height = heights_at(&water_mesh, &water_buckets, p).into_iter().reduce(f32::max);
            let (near, edge) = edge_buckets
                .get(&cell(p[0], p[1]))
                .into_iter()
                .flatten()
                .map(|&index| (point_segment_distance(p, outline_edges[index as usize].0, outline_edges[index as usize].1), index))
                .fold((reach, None), |best, (gap, index)| if gap < best.0 { (gap, Some(index)) } else { best });
            let inside = if water_height.is_some() { near } else { -near };
            let above_land = match water_height {
                None => reach,
                Some(water) => heights_at(&land, &land_buckets, p)
                    .into_iter()
                    .reduce(f32::max)
                    .map_or(reach, |land| (water + LAND_CLEARANCE_OVER_WATER_M - land).clamp(-reach, reach)),
            };
            visibility_field[(j + 1) * w + i + 1] = inside.min(above_land);

            let open_past = |edge: u32, water: f32| {
                let (a, b) = outline_edges[edge as usize];
                let Some(way) = unit_direction(a, b) else { return false };
                let t = (((p[0] - a[0]) * (b[0] - a[0]) + (p[1] - a[1]) * (b[1] - a[1]))
                    / ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)))
                .clamp(0.0, 1.0);
                let on = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];

                [1.0, -1.0].into_iter().any(|side: f32| {
                    let past = [on[0] - way[1] * side * step, on[1] + way[0] * side * step];
                    heights_at(&water_mesh, &water_buckets, past).is_empty()
                        && heights_at(&land, &land_buckets, past).into_iter().all(|land| land <= water + LAND_CLEARANCE_OVER_WATER_M)
                })
            };
            touches_open_edge[(j + 1) * w + i + 1] = match (water_height, edge) {
                (Some(water), Some(edge)) => near < reach && above_land > 0.0 && open_past(edge, water),
                _ => false,
            };
        }
    }

    let whole: f32 = piece.outlines.iter().map(|shape| outline_area_m2(shape)).sum();
    let crumb = (whole * HIDDEN_WATER_CRUMB_SHARE / (step * step)) as usize;
    remove_enclosed_crumbs(&mut visibility_field, &touches_open_edge, w, h, crumb, reach);
    let rings: Vec<Vec<Point>> = sea::trace(&visibility_field, w, h, 0.0)
        .into_iter()
        .map(|ring| {
            let ring: Vec<Point> = ring
                .iter()
                .map(|p| [origin[0] + (p[0] - 1.0) * step, origin[1] + (p[1] - 1.0) * step])
                .collect();
            sea::simplify_ring(&ring, WATER_RING_SIMPLIFY_M)
        })
        .filter(|ring| ring.len() >= 3)
        .collect();
    sea::group_holes(rings)
        .into_iter()
        .map(|shape| std::iter::once(shape.outline).chain(shape.holes).collect())
        .collect()
}

/// 先讀取範圍內全部塗色水面，之後讀到的陸地才可判定遮蓋關係。
fn collect_painted_pieces(map: &Map, definitions: &Definitions, surfaces: &Surfaces, bounds: &Bounds) -> Vec<PaintedPiece> {
    let has_water = |grid: &QuadGrid| {
        (0..grid.cols).any(|col| {
            (0..grid.rows)
                .any(|row| grid.material_at(row, col).is_some_and(|m| definitions.water_materials.contains(&m)))
        })
    };

    let mut pieces: Vec<PaintedPiece> = surfaces
        .edge_water
        .iter()
        .map(|quads| PaintedPiece {
            quad_tiles: quads.clone(),
            outlines: quads.iter().map(|quad| vec![quad.iter().map(|v| [v[0], v[2]]).collect()]).collect(),
            always_shown: false,
        })
        .collect();

    let drawn: Vec<usize> = (0..map.items.len()).filter(|&index| bounds.overlaps(&map.items[index].bounds)).collect();
    let per_item = crate::threads::in_order_telling(&drawn, 64, |&index| {
        let item = &map.items[index];
        let mut out: Vec<PaintedPiece> = Vec::new();
    match &item.data {
        ItemData::Terrain { start_node, end_node, right, left, relief, research } => {
            let (Some(start), Some(end)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else { return out };
            for (side, relief, sign) in [(right, &relief[0], 1.0), (left, &relief[1], -1.0)] {
                if has_water(&side.grid) {
                    out.extend(split_terrain_strip(definitions, (start, end, research.length), 0.0, side, relief, sign).water_piece);
                }
            }
        }
        ItemData::BezierPatch { node, control_points, grid } => {
            let Some(node) = map.nodes.get(node) else { return out };
            if has_water(grid) {
                out.extend(split_bezier_patch(definitions, node, control_points, grid).water_piece);
            }
        }

        ItemData::Curve { start_node, end_node, length, linear, subcurves, .. } => {
            let (Some(start), Some(end)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else { return out };
            for sub in subcurves {
                let Some(curve) = definitions.water_curves.get(&sub.model) else { return out };
                let reach = curve.variations.get(&sub.variation).copied().unwrap_or(curve.whole);
                let (quads, outline) = surface::river(start, end, *length, *linear, sub, reach);
                out.push(PaintedPiece { quad_tiles: quads, outlines: vec![vec![outline]], always_shown: true });
            }
        }
        ItemData::Road { look, start_node, end_node, relief, length, .. } => {
            let (Some(start), Some(end)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else { return out };
            let Some(terrain) = map.road_terrain.get(&item.uid) else { return out };
            let width =
                definitions.road_looks.get(look).map_or(FALLBACK_ROAD_WIDTH_M, |look| look.width() + look.offset);
            let from = surfaces.ground_from.get(&item.uid).copied().unwrap_or([width / 2.0; 2]);
            let sides = [(&terrain.right, &relief[0], 1.0, from[0]), (&terrain.left, &relief[1], -1.0, from[1])];
            for (side, relief, sign, inner) in sides {
                if has_water(&side.grid) {
                    out.extend(split_terrain_strip(definitions, (start, end, *length), inner, side, relief, sign).water_piece);
                }
            }
        }
        _ => {}
    }
        out
    }, &mut |_| {});
    pieces.extend(per_item.into_iter().flatten());

    pieces.retain(|piece| {
        piece.quad_tiles.iter().flatten().flatten().all(|v| v.is_finite())
            && piece.outlines.iter().flatten().flatten().flatten().all(|v| v.is_finite())
    });
    pieces
}

// ── 項目預備與並行 ──

enum ItemPreparation {
    Empty,
    TerrainSides([PreparedGround; 2]),
    BezierPatch(PreparedGround),
    Roadway(PreparedRoad),
}

struct PreparedRoad {
    grid_runs: Vec<Vec<std::ops::Range<usize>>>,
    water_covers: Vec<(u32, [HeightPoint; 4])>,
    side_grounds: Option<[PreparedGround; 2]>,
}

struct PreparationContext<'a> {
    world: &'a Map,
    defs: &'a Definitions,
    surface_data: &'a Surfaces,
    sea_grid: &'a SeaGrid,
    painted: &'a PaintedWaterState,
}

struct PreparedGround {
    grid_runs: Vec<Vec<std::ops::Range<usize>>>,
    water_covers: Vec<(u32, [HeightPoint; 4])>,
}

impl PreparedGround {
    fn prepare(terrain: GroundSplit, grid: &SeaGrid, water: &PaintedWaterState) -> Self {
        let runs = terrain.land_outlines.iter().map(|ring| grid.runs(&[ring])).collect();
        Self { grid_runs: runs, water_covers: water.covers_for(&terrain.land_quads) }
    }

    fn apply_to(&self, grid: &mut SeaGrid, water: &mut PaintedWaterState) {
        for runs in &self.grid_runs {
            grid.fill(runs, Cell::Land);
        }
        water.retain_covers(&self.water_covers);
    }
}

/// 在不改動地圖的前提下，預先算好單一項目繪製所需形狀。
fn prepare_item(item: &crate::sector::Item, drawing: &PreparationContext) -> ItemPreparation {
    let PreparationContext { world: map, defs: definitions, surface_data: surfaces, sea_grid: grid, painted: water } = *drawing;
    let placed = |terrain: GroundSplit| PreparedGround::prepare(terrain, grid, water);
    match &item.data {
        ItemData::Terrain { start_node, end_node, right, left, relief, research } => {
            let (Some(start), Some(end)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else {
                return ItemPreparation::Empty;
            };
            let ends = (start, end, research.length);
            ItemPreparation::TerrainSides(
                [(right, &relief[0], 1.0), (left, &relief[1], -1.0)]
                    .map(|(side, relief, sign)| placed(split_terrain_strip(definitions, ends, 0.0, side, relief, sign))),
            )
        }
        ItemData::BezierPatch { node, control_points, grid: quads } => match map.nodes.get(node) {
            Some(node) => ItemPreparation::BezierPatch(placed(split_bezier_patch(definitions, node, control_points, quads))),
            None => ItemPreparation::Empty,
        },
        ItemData::Road { look, start_node, end_node, relief, length, .. } => {
            let (Some(start), Some(end)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else {
                return ItemPreparation::Empty;
            };
            let width = definitions.road_looks.get(look).map_or(FALLBACK_ROAD_WIDTH_M, |look| look.width() + look.offset);
            let line = geometry::road_curve(start, end);
            let outline = widened_line_quads(&line, width).iter().map(|ring| grid.runs(&[ring])).collect();
            let heights = geometry::road_heights(start, end);
            let terrain = map.road_terrain.get(&item.uid);
            let surface = match terrain {
                Some(terrain) if side_has_dry_land(definitions, &terrain.right) || side_has_dry_land(definitions, &terrain.left) => {
                    water.covers_for(&road_surface_quads(&line, &heights, width))
                }
                _ => Vec::new(),
            };
            let from = surfaces.ground_from.get(&item.uid).copied().unwrap_or([width / 2.0; 2]);
            let ends = (start, end, *length);
            let grounds = terrain.map(|terrain| {
                [(&terrain.right, &relief[0], 1.0, from[0]), (&terrain.left, &relief[1], -1.0, from[1])]
                    .map(|(side, relief, sign, inner)| placed(split_terrain_strip(definitions, ends, inner, side, relief, sign)))
            });
            ItemPreparation::Roadway(PreparedRoad { grid_runs: outline, water_covers: surface, side_grounds: grounds })
        }
        _ => ItemPreparation::Empty,
    }
}

/// 以多執行緒分段預備項目，結果次序與輸入完全相同。
fn prepare_items_in_parallel<'a>(
    items: &[(usize, &'a crate::sector::Item)],
    workers: usize,
    gate: &crate::threads::Gate,
    work: impl Fn(&'a crate::sector::Item) -> ItemPreparation + Sync,
) -> Vec<ItemPreparation> {
    let run = items.len().div_ceil(workers.max(1)).max(1);

    let work = |item: &'a crate::sector::Item| {
        let _slot = gate.enter();
        work(item)
    };
    std::thread::scope(|scope| {
        let runs: Vec<_> = items
            .chunks(run)
            .map(|run| scope.spawn(|| run.iter().map(|&(_, item)| work(item)).collect::<Vec<ItemPreparation>>()))
            .collect();
        runs.into_iter().flat_map(|run| run.join().expect("an items worker")).collect()
    })
}

// ── 水面覆蓋時機 ──

fn pieces_under_item_land(item: &crate::sector::Item, map: &Map, definitions: &Definitions, surfaces: &Surfaces, water: &PaintedWaterState) -> Vec<u32> {
    let mut quads: Vec<[HeightPoint; 4]> = Vec::new();
    match &item.data {
        ItemData::Terrain { start_node, end_node, right, left, relief, research } => {
            let (Some(start), Some(end)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else {
                return Vec::new();
            };
            for (side, relief, sign) in [(right, &relief[0], 1.0), (left, &relief[1], -1.0)] {
                quads.extend(split_terrain_strip(definitions, (start, end, research.length), 0.0, side, relief, sign).land_quads);
            }
        }
        ItemData::BezierPatch { node, control_points, grid: patch } => {
            let Some(node) = map.nodes.get(node) else { return Vec::new() };
            quads.extend(split_bezier_patch(definitions, node, control_points, patch).land_quads);
        }
        ItemData::Road { look, start_node, end_node, relief, length, .. } => {
            let (Some(start), Some(end)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else {
                return Vec::new();
            };
            let road_look = definitions.road_looks.get(look);
            let width = road_look.map_or(FALLBACK_ROAD_WIDTH_M, |look| look.width() + look.offset);
            let terrain = map.road_terrain.get(&item.uid);
            if terrain
                .is_some_and(|terrain| side_has_dry_land(definitions, &terrain.right) || side_has_dry_land(definitions, &terrain.left))
            {
                let line = geometry::road_curve(start, end);
                quads.extend(road_surface_quads(&line, &geometry::road_heights(start, end), width));
            }
            if let Some(terrain) = terrain {
                let from = surfaces.ground_from.get(&item.uid).copied().unwrap_or([width / 2.0; 2]);
                let sides = [(&terrain.right, &relief[0], 1.0, from[0]), (&terrain.left, &relief[1], -1.0, from[1])];
                for (side, relief, sign, inner) in sides {
                    quads.extend(split_terrain_strip(definitions, (start, end, *length), inner, side, relief, sign).land_quads);
                }
            }
        }
        _ => return Vec::new(),
    }
    let mut pieces: Vec<u32> = quads.iter().flat_map(|quad| water.pieces_under_land(quad)).collect();
    sorted_unique(&mut pieces);
    pieces
}

/// 每片水面最後可能被哪個項目覆蓋；無陸地可覆蓋時為 `None`。
#[allow(clippy::too_many_arguments)]
fn last_land_item_per_piece(
    drawn: &[(usize, &crate::sector::Item)],
    map: &Map,
    definitions: &Definitions,
    surfaces: &Surfaces,
    water: &PaintedWaterState,
    prefabs: &mut Prefabs,
    workers: usize,
    stopped: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(f32),
) -> Vec<Option<usize>> {
    let mut last: Vec<Option<usize>> = vec![None; water.fragments.len()];
    let mut reached = |index: usize, pieces: &[u32]| {
        for &piece in pieces {
            let last = &mut last[piece as usize];
            *last = Some(last.map_or(index, |last| last.max(index)));
        }
    };
    let batches = drawn.len().div_ceil(ITEM_WORK_BATCH).max(1);
    for (at, batch) in drawn.chunks(ITEM_WORK_BATCH).enumerate() {

        progress(at as f32 / batches as f32);
        if stopped() {
            break;
        }
        let run = batch.len().div_ceil(workers.max(1)).max(1);
        let reach: Vec<Vec<u32>> = std::thread::scope(|scope| {
            let runs: Vec<_> = batch
                .chunks(run)
                .map(|run| {
                    scope.spawn(|| {
                        run.iter().map(|&(_, item)| pieces_under_item_land(item, map, definitions, surfaces, water)).collect::<Vec<_>>()
                    })
                })
                .collect();
            runs.into_iter().flat_map(|run| run.join().expect("a reach worker")).collect()
        });
        for (&(index, _), pieces) in batch.iter().zip(&reach) {
            reached(index, pieces);
        }
        for &(index, item) in batch {
            let ItemData::Prefab { model, nodes, origin, .. } = &item.data else { continue };
            let Some(prefab) = prefabs.get(*model) else { continue };
            let start = nodes.first().and_then(|uid| map.nodes.get(uid));
            let Some(own) = prefab.nodes.get(*origin as usize) else { continue };
            let Some(placement) = start.map(|at| PrefabPlacement::new(own, at)) else { continue };
            let own = prefab
                .nodes
                .iter()
                .map(|node| node.position)
                .chain(prefab.map_points.iter().map(|point| point.position))
                .chain(prefab.curves.iter().flat_map(|curve| [curve.start, curve.end]));
            let placed: Vec<Point> = own.map(|p| placement.place(p)).collect();
            if placed.is_empty() {
                continue;
            }
            let (x0, x1) = placed.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p[0]), hi.max(p[0])));
            let (z0, z1) = placed.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p[1]), hi.max(p[1])));
            let r = JUNCTION_GROUND_MARGIN_M;
            let footprint =
                [[x0 - r, 0.0, z0 - r], [x1 + r, 0.0, z0 - r], [x1 + r, 0.0, z1 + r], [x0 - r, 0.0, z1 + r]];
            reached(index, &water.pieces_near(&footprint));
        }
    }
    last
}

// ── 匯出主流程 ──

/// 把 `bounds` 內的遊戲地圖匯出成向量磚要素、地名與可導航目的地。
///
/// 圖層包括 `sea`、`land`、`water`、`area`、`road`、`place` 與 `sign`；隱藏及秘密項目不繪製，
/// 但其下地面仍計作陸地以判定海面。`progress` 依各階段實測比重回報 0 至 1。
/// `stream_water` 為真時，每片塗色水面在最後可能覆蓋它的項目畫完後即交出繪製；
/// 若陸地遲到，[`Counts::water_late`] 會標示，呼叫方應改以不串流方式重畫。
/// 項目地形在畫完後釋放；`stop` 設定後，於目前批次或階段結束時回傳 `None`。
#[allow(clippy::too_many_arguments)]
pub fn export(
    map: &mut Map,
    definitions: &Definitions,
    surfaces: &Surfaces,
    graph: &Graph,
    strings: &Strings,
    prefabs: &mut Prefabs,
    signs: &BTreeSet<String>,
    bounds: Bounds,
    options: SeaOptions,
    stream_water: bool,
    stop: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    progress: &mut dyn FnMut(f32),
) -> Option<Export> {
    let stopped = || stop.load(std::sync::atomic::Ordering::Relaxed);
    let [
        painted_done,
        classes_done,
        footprints_done,
        reach_done,
        items_done,
        water_done,
        sea_done,
        land_done,
        access_done,
    ] = EXPORT_PROGRESS_MARKS;
    let mut tile_features = Vec::new();
    let mut tally = Counts::default();
    progress(0.0);

    let mut city_best: HashMap<u64, (f32, Point)> = HashMap::new();

    let mut ferry_docks: BTreeMap<u64, (bool, Vec<Point>)> = BTreeMap::new();

    let mut overlay_markers: Vec<(MarkerKind, Point)> = Vec::new();
    let mut traffic_light_candidates: Vec<(TrafficLight, bool, (u64, u32))> = Vec::new();
    let mut semaphore_material_models: std::collections::HashSet<u64> = std::collections::HashSet::new();
    // 燈柱偏移樣本（診斷中位數用）：相位燈與 typed 真燈分開。
    let mut phase_offsets: Vec<[f32; 2]> = Vec::new();
    let mut typed_offsets: Vec<[f32; 2]> = Vec::new();
    let mut prefab_markers_at: Vec<(MarkerKind, Point)> = Vec::new();

    let mut rest_trigger_centres: Vec<Point> = Vec::new();
    let mut speed_camera_candidates: Vec<SpeedCamera> = Vec::new();

    let mut pending_destinations: Vec<(MarkerKind, Option<String>, Point, Option<u64>)> = Vec::new();
    let mut joined_ends_by_prefab: HashMap<u64, Vec<(u64, Point)>> = HashMap::new();

    let mut service_area_routes: HashMap<u64, Vec<Through>> = HashMap::new();
    let mut driven_road_ends = RoadEndIndex::default();

    // 先建立海面格網並讀塗色水面，陸地之後才可判定遮蓋。
    crate::phases::mark("area: sea grid, painted water");
    let mut sea_grid = SeaGrid::new(bounds.0, options.cell);

    let gate = std::sync::Arc::new(crate::threads::Gate::new(crate::threads::for_a_build()));
    let mut painted_state = PaintedWaterState::new(collect_painted_pieces(map, definitions, surfaces, &bounds), stop.clone(), gate.clone());
    progress(painted_done);

    // 辨認燃料品牌與城市範圍。
    crate::phases::mark("area: fuel brands, city areas");
    let fuel_brand_index = collect_fuel_brands(map, definitions, strings, prefabs);

    let city_areas = city_area_boxes(map);

    progress(classes_done);

    let every = (map.items.len() / 100).max(1);
    let all_items = map.items.len().max(1);
    let share = |index: usize| index as f32 / all_items as f32;

    // 篩選範圍內項目並鋪設路口地面。
    crate::phases::mark("area: items in reach, footprints");
    let in_bounds_items: Vec<usize> = (0..map.items.len()).filter(|&index| bounds.overlaps(&map.items[index].bounds)).collect();

    let mut roads_left: HashMap<u64, usize> = HashMap::new();
    for &index in &in_bounds_items {
        if let ItemData::Road { .. } = map.items[index].data {
            *roads_left.entry(map.items[index].uid).or_default() += 1;
        }
    }

    for hull in &surfaces.footprints {
        let ring: Vec<Point> = hull.iter().map(|v| ground_point(*v)).collect();
        if ring.len() >= 3 {
            sea_grid.paint(&ring, Cell::Land);
        }
        painted_state.note_junction_ground(hull);
    }
    tile_features.extend(surfaces.road_lines.iter().cloned());
    tile_features.extend(surfaces.lane_dashes.iter().cloned());
    progress(footprints_done);
    // 計算每片水面最後可能被覆蓋的時機。
    crate::phases::mark("area: water reach");
    let workers = crate::threads::for_a_build();

    let mut water_completion_order: Vec<(usize, usize)> = if stream_water {
        let items: Vec<(usize, &crate::sector::Item)> = in_bounds_items.iter().map(|&index| (index, &map.items[index])).collect();
        let reach = &mut |done: f32| progress(footprints_done + (reach_done - footprints_done) * done);
        let last = last_land_item_per_piece(&items, map, definitions, surfaces, &painted_state, prefabs, workers, &stopped, reach);
        let mut order: Vec<(usize, usize)> =
            last.iter().enumerate().filter_map(|(piece, last)| Some(((*last)?, piece))).collect();
        order.sort_unstable();
        order
    } else {
        Vec::new()
    };
    water_completion_order.reverse();
    if stopped() {
        return None;
    }
    progress(reach_done);
    // 逐批並行預備、按地圖次序繪製項目。
    crate::phases::mark("area: items");
    for indices in in_bounds_items.chunks(ITEM_WORK_BATCH) {

        {
            let map = &*map;
            let batch: Vec<(usize, &crate::sector::Item)> =
                indices.iter().map(|&index| (index, &map.items[index])).collect();
            let batch = batch.as_slice();
            let drawing = PreparationContext { world: map, defs: definitions, surface_data: surfaces, sea_grid: &sea_grid, painted: &painted_state };
            let mut worked = prepare_items_in_parallel(batch, workers, &gate, |item| prepare_item(item, &drawing)).into_iter();
            for &(index, item) in batch {
                let work = worked.next().unwrap_or(ItemPreparation::Empty);
                if index % every == 0 {
                    progress(reach_done + (items_done - reach_done) * share(index));
                }
                // 正式測速（builder 67）：offence trigger 中心＋
                // speedcamera 模型／camera decal 位置，證據見探針五。
                match &item.data {
                    ItemData::Trigger { nodes, actions, .. }
                        if actions.iter().any(|token| {
                            resolve_label(definitions, *token).is_some_and(|label| {
                                label == "offence" || label.ends_with("|offence")
                            })
                        }) =>
                    {
                        let corners: Vec<Point> = nodes.iter()
                            .filter_map(|node| map.nodes.get(node).map(|n| ground_point(n.position)))
                            .collect();
                        if !corners.is_empty() {
                            // 最長邊作方向軸（trigger 區沿路伸展）。
                            let mut dir = [0.0f32, 0.0f32];
                            let mut best = 0.0f32;
                            for index in 0..corners.len() {
                                let (a, b) = (corners[index], corners[(index + 1) % corners.len()]);
                                let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
                                let len = dx * dx + dz * dz;
                                if len > best { best = len; dir = [dx, dz]; }
                            }
                            let norm = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt();
                            if norm > 0.0 { dir = [dir[0] / norm, dir[1] / norm]; }
                            speed_camera_candidates.push(SpeedCamera { at: centroid_of(&corners), dir, rank: 1 });
                        }
                    }
                    ItemData::RoadSide { model, look, node, variant, .. } => {
                        // 假測速納入（builder 69，Yu 拍板）：所有
                        // speedcamera 模型（rus／uk_fake）、camera
                        // decal、look／variant 含 camera 者全收，
                        // 知道位置即可，不分真假執法。
                        // builder 80：sign 定義真名／路徑命中，或
                        // token 1130（劍橋 A14 黃盒子旁 7 米、成對
                        // 沿對向車道、全圖僅 72/84 顆，位置證據）。
                        let sign_hit = definitions.sign_paths.get(model)
                                .is_some_and(|path| is_camera_sign_label(path))
                            || token_to_string(*model).is_some_and(|name| name == "1130");
                        let warning_sign = definitions.sign_paths.get(model)
                            .is_some_and(|path| is_warning_sign_label(path));
                        let is_camera = !warning_sign && (sign_hit || [*model, *look, *variant].iter().any(|token| {
                            resolve_label(definitions, *token)
                                .is_some_and(|label| is_speed_camera_label(&label) || label.contains("/camera/"))
                                || token_to_string(*token)
                                    .is_some_and(|name| is_speed_camera_label(&name) || name.contains("camera"))
                        }));
                        if is_camera {
                            if let Some(node) = map.nodes.get(node) {
                                // 節點四元數 (w,x,y,z) 偏航：前向 -z 旋轉後地面分量。
                                let [w, x, y, z] = node.rotation;
                                let dir = [-2.0 * (x * z + w * y), -1.0 + 2.0 * (x * x + y * y)];
                                let norm = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt();
                                let dir = if norm > 0.5 { [dir[0] / norm, dir[1] / norm] } else { [0.0, 0.0] };
                                speed_camera_candidates.push(SpeedCamera { at: ground_point(node.position), dir, rank: 0 });
                            }
                        }
                    }
                    ItemData::Model { model, node, .. } => {
                        // Model 項目層告示牌（builder 73）：world 層
                        // 已保留標籤命中者，此處收錄位置。
                        let is_camera = resolve_label(definitions, *model)
                            .is_some_and(|label| is_speed_camera_label(&label))
                            || token_to_string(*model)
                                .is_some_and(|name| is_speed_camera_label(&name));
                        if is_camera {
                            if let Some(node) = map.nodes.get(node) {
                                let [w, x, y, z] = node.rotation;
                                let dir = [-2.0 * (x * z + w * y), -1.0 + 2.0 * (x * x + y * y)];
                                let norm = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt();
                                let dir = if norm > 0.5 { [dir[0] / norm, dir[1] / norm] } else { [0.0, 0.0] };
                                tally.model_sign_cameras += 1;
                                speed_camera_candidates.push(SpeedCamera { at: ground_point(node.position), dir, rank: 0 });
                            }
                        }
                    }
                    _ => {}
                }
                match &item.data {
                    ItemData::Terrain { .. } => {
                        let ItemPreparation::TerrainSides(sides) = work else { continue };
                        for side in sides {
                            side.apply_to(&mut sea_grid, &mut painted_state);
                        }
                    }
                    ItemData::BezierPatch { .. } => {
                        let ItemPreparation::BezierPatch(patch) = work else { continue };
                        patch.apply_to(&mut sea_grid, &mut painted_state);
                    }
                    ItemData::Road { flags, look, start_node, end_node, .. } => {
                        let (ItemPreparation::Roadway(road), Some(start), Some(end)) =
                            (work, map.nodes.get(start_node), map.nodes.get(end_node))
                        else {
                            continue;
                        };

                        let driven = definitions.road_looks.get(look).is_some_and(|look| {
                            matches!(look.class, RoadClass::Local | RoadClass::Trunk | RoadClass::Motorway)
                        });
                        if driven && !flags.hidden && !flags.secret {
                            driven_road_ends.register_node(*start_node, ground_point(start.position));
                            driven_road_ends.register_node(*end_node, ground_point(end.position));
                        }
                        for runs in &road.grid_runs {
                            sea_grid.fill(runs, Cell::Land);
                        }
                        painted_state.retain_covers(&road.water_covers);
                        for side in road.side_grounds.iter().flatten() {
                            side.apply_to(&mut sea_grid, &mut painted_state);
                        }
                        tally.roads += 1;
                    }
                    ItemData::Prefab { flags, model, variant, nodes, origin, parts, .. } => {
                        let Some(prefab) = prefabs.get(*model) else {
                            tally.missing_prefabs += 1;
                            continue;
                        };
                        let start = nodes.first().and_then(|uid| map.nodes.get(uid));
                        let Some(own) = prefab.nodes.get(*origin as usize) else { continue };
                        let Some(placement) = start.map(|at| PrefabPlacement::new(own, at)) else { continue };
                        let shown_water_shapes = !flags.hidden && !flags.secret;

                        let ends = joined_prefab_ends(map, nodes);
                        if shown_water_shapes {
                            let path = definitions.prefab_paths.get(model).map_or("", String::as_str);
                            // 假測速納入（builder 69）：prefab parts
                            // _camera／_cameras 是灰盒子／龍門架相機
                            // 資產（診斷一圖 39 處、另一圖 6 處）。
                            // 零件只有名稱 token、無錨點座標（builder 75
                            // 審視）：舊取起點節點可偏離模型數十至百米，
                            // 改取放置變換後全部 prefab 節點重心近似
                            // 模型所在範圍中心；附近有模型實例／trigger
                            // 點時匯總處抑制此近似點，圖標綁模型座標。
                            if parts.iter().any(|part| {
                                token_to_string(*part).is_some_and(|name| {
                                    name == "_camera" || name == "_cameras" || is_speed_camera_label(&name)
                                })
                            }) || is_speed_camera_label(path)
                                || token_to_string(*variant).is_some_and(|name| is_speed_camera_label(&name)) {
                                if let Some(at) = start {
                                    let [w, x, y, z] = at.rotation;
                                    let dir = [-2.0 * (x * z + w * y), -1.0 + 2.0 * (x * x + y * y)];
                                    let norm = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt();
                                    let dir = if norm > 0.5 { [dir[0] / norm, dir[1] / norm] } else { [0.0, 0.0] };
                                    let placed: Vec<Point> = prefab
                                        .nodes
                                        .iter()
                                        .map(|node| placement.place(node.position))
                                        .collect();
                                    let at = if placed.is_empty() {
                                        ground_point(at.position)
                                    } else {
                                        centroid_of(&placed)
                                    };
                                    speed_camera_candidates.push(SpeedCamera { at, dir, rank: 2 });
                                }
                            }
                            let places = collect_prefab_markers(prefab, path_indicates_hotel(path));
                            if ends.len() > 1 && places.iter().any(|(place, _)| place.routed_through_service_area()) {
                                service_area_routes.insert(item.uid, prefab_through_routes(prefab, nodes, *origin as usize, &placement, &ends));
                            }
                            for (place, at) in places {

                                let brand = match place {
                                    MarkerKind::TruckDealer => {
                                        definitions.prefab_paths.get(model).and_then(|path| dealer_display_name(path, strings))
                                    }
                                    MarkerKind::FuelStation => fuel_brand_index.station_names.get(&item.uid).cloned(),
                                    _ => None,
                                };
                                let at = placement.place(at);

                                pending_destinations.push((place, brand.clone(), at, Some(item.uid)));
                                let name = brand.or_else(|| place.fallback_name(strings));
                                prefab_markers_at.push((place, at));
                                let mut feature = marker_tile_feature(at, place, name);

                                if place == MarkerKind::OwnedGarage {
                                    let city = owning_city(at, &city_areas).and_then(token_to_string);
                                    feature.props.extend(city.map(|city| ("city", Value::Str(city))));
                                    let for_sale = strings.resolve("@@mapl_garage@@").map(str::to_owned);
                                    feature.props.extend(for_sale.map(|name| ("sale_name", Value::Str(name))));
                                }
                                tile_features.push(feature);
                                tally.places += 1;
                            }
                            // 紅綠燈位置：typed 真燈、model_only 視覺燈柱
                            // 與相位燈（實機證明含真燈，恢復顯示，假陽性
                            // 靠成組篩選壓制）；虛擬燈、閘口、未識別與
                            // 未分類者排除並逐類計數。
                            // 隱藏／秘密 prefab 的燈不匯出：遊戲地圖不顯示
                            // 的路口不可有幽靈燈（顯式閘門，不靠外層
                            // shown_water_shapes 的間接條件，免日後重構
                            // 拆掉外層時靜默漏出）。
                            if !flags.hidden && !flags.secret {
                                for (curve_index, curve) in prefab.curves.iter().enumerate() {
                                    let (Some(profile), Some(id)) = (curve.semaphore, curve.semaphore_id) else {
                                        continue;
                                    };
                                    tally.semaphore_curves += 1;
                                    if let Some(name) = token_to_string(profile).filter(|n| !n.is_empty()) {
                                    }
                                    let kind = definitions.semaphore_kind(profile, id);
                                    if kind == Some(SemaphoreKind::ModelOnly) {
                                        tally.semaphore_model_only += 1;
                                    }
                                    if kind == Some(SemaphoreKind::PhaseLight) {
                                        tally.semaphore_phase += 1;
                                        *tally.semaphore_phase_prefabs.entry(path.to_owned()).or_default() += 1;
                                        *tally.semaphore_phase_profiles.entry(token_to_string(profile).filter(|name| !name.is_empty()).unwrap_or_else(|| format!("(none:{profile:x})"))).or_default() += 1;
                                    }
                                    match kind {
                                        Some(
                                            SemaphoreKind::TrafficLight
                                            | SemaphoreKind::ModelOnly
                                            | SemaphoreKind::PhaseLight,
                                        ) => {
                                            let lane_start = placement.place(curve.start);
                                            let ahead = placement
                                                .place([curve.start[0] + curve.start_direction[0], curve.start[1] + curve.start_direction[1]]);
                                            let facing = [ahead[0] - lane_start[0], ahead[1] - lane_start[1]];
                                            let length = facing[0].hypot(facing[1]);
                                            if length <= 0.0 {
                                                continue;
                                            }
                                            let direction = [facing[0] / length, facing[1] / length];
                                            let phase = kind == Some(SemaphoreKind::PhaseLight);
                                            // 燈柱位置：號誌紀錄首三浮點為本地座標，
                                            // 經預製件擺放換算；異常者不採用。
                                            let pole = curve.semaphore_words.as_ref().and_then(|words| {
                                                let local = [
                                                    f32::from_bits(words[0]),
                                                    f32::from_bits(words[1]),
                                                    f32::from_bits(words[2]),
                                                ];
                                                if !local.iter().all(|v| v.is_finite())
                                                    || local[0].abs() > 500.0
                                                    || local[2].abs() > 500.0
                                                    || local[1].abs() > 50.0
                                                {
                                                    return None;
                                                }
                                                let pole = placement.place([local[0], local[2]]);
                                                (distance(pole, lane_start) <= TRAFFIC_LIGHT_POLE_MAX_M).then_some(pole)
                                            });
                                            let (at, quality) = match pole {
                                                Some(pole) => {
                                                    let offset = pole_offset(pole, lane_start, direction);
                                                    if phase {
                                                        phase_offsets.push(offset);
                                                    } else {
                                                        typed_offsets.push(offset);
                                                    }
                                                    if phase && !corner_like(offset) {
                                                        tally.traffic_light_snapped += 1;
                                                        (snap_to_roadside(lane_start, direction, offset), 0)
                                                    } else if phase {
                                                        (pole, 1)
                                                    } else {
                                                        (pole, 2)
                                                    }
                                                }
                                                None => {
                                                    tally.traffic_light_fallback += 1;
                                                    (snap_to_roadside(lane_start, direction, [0.0, 0.0]), 0)
                                                }
                                            };
                                            // 資產證據只計數不 gate：56 以 sign_count
                                            // 與 signal_model 材質布林剔除相位燈，
                                            // 實機真燈路口兩證據皆假被誤殺（圖標
                                            // 未與模型識別碼逐顆綁定，布林佐證
                                            // 不足以剔除）。57 起恢復顯示底線，
                                            // 分佈入診斷供資產分類定版。
                                            if phase {
                                                *tally.semaphore_phase_sign_counts.entry(prefab.sign_count.to_string()).or_default() += 1;
                                                tally.semaphore_phase_signal_model[usize::from(prefab.signal_model)] += 1;
                                                if prefab.sign_count == 0 && !prefab.signal_model {
                                                    tally.semaphore_phase_unsigned += 1;
                                                }
                                            } else {
                                                *tally.semaphore_typed_sign_counts.entry(prefab.sign_count.to_string()).or_default() += 1;
                                                tally.semaphore_typed_signal_model[usize::from(prefab.signal_model)] += 1;
                                            }
                                            if !phase {
                                                *tally.semaphore_typed_prefabs.entry(path.to_owned()).or_default() += 1;
                                            }
                                            // 實例層區別證據入診斷：variant 與附加部件
                                            // token 名逐名計數，材質樣本每種模型計一次。
                                            let variant_name = token_to_string(*variant)
                                                .filter(|name| !name.is_empty())
                                                .unwrap_or_else(|| format!("(none:{variant:x})"));
                                            let (variants, part_counts) = if phase {
                                                (&mut tally.semaphore_phase_variants, &mut tally.semaphore_phase_parts)
                                            } else {
                                                (&mut tally.semaphore_typed_variants, &mut tally.semaphore_typed_parts)
                                            };
                                            *variants.entry(variant_name.clone()).or_default() += 1;
                                            if parts.is_empty() {
                                                *part_counts.entry("(none)".to_owned()).or_default() += 1;
                                            }
                                            let mut part_names: Vec<String> = Vec::new();
                                            for part in parts {
                                                let part_name = token_to_string(*part)
                                                    .filter(|name| !name.is_empty())
                                                    .unwrap_or_else(|| format!("(none:{part:x})"));
                                                *part_counts.entry(part_name.clone()).or_default() += 1;
                                                part_names.push(part_name);
                                            }
                                            if phase {
                                                let mut signature = part_names.clone();
                                                signature.sort();
                                                *tally
                                                    .semaphore_phase_prefab_parts
                                                    .entry(format!("{path}|{}", signature.join(",")))
                                                    .or_default() += 1;
                                            }
                                            if !phase
                                                && (path.contains("uk")
                                                    || variant_name == "sh_uk"
                                                    || give_way_parts(&part_names)
                                                    || part_names
                                                        .iter()
                                                        .any(|name| name.contains("trf_lights")))
                                            {
                                                let mut signature = part_names.clone();
                                                signature.sort();
                                                *tally
                                                    .semaphore_typed_uk_combos
                                                    .entry(format!(
                                                        "{path}|{variant_name}|{}",
                                                        signature.join(",")
                                                    ))
                                                    .or_default() += 1;
                                            }
                                            if semaphore_material_models.insert(*model) {
                                                for material in &prefab.material_sample {
                                                    *tally.semaphore_materials.entry(material.clone()).or_default() += 1;
                                                }
                                            }
                                            // 車道綁定：lane_dir 是本曲線起點方向
                                            // （direction 候選階段同值，聚合平均後
                                            // 分家）；lane_offset 只在曲線於入口
                                            // 節點起始時量得到，節點線即道路中心
                                            // 近似，符號分靠右／靠左行駛。
                                            let lane_offset = prefab
                                                .nodes
                                                .iter()
                                                .find(|node| node.curves_in.contains(&curve_index))
                                                .and_then(|node| {
                                                    lane_offset_at(
                                                        placement.place(node.position),
                                                        lane_start,
                                                        direction,
                                                    )
                                                });
                                            // 資產分類 gate：相位候選無實體
                                            // 號誌部件證據者剔除（無燈路口
                                            // 假 logo 來源）；typed 不 gate。
                                            if phase && !phase_signal_evidence(&part_names) {
                                                tally.semaphore_phase_class_dropped += 1;
                                                continue;
                                            }
                                            if !phase && typed_giveway_only(&part_names) {
                                                tally.semaphore_typed_giveway_dropped += 1;
                                                continue;
                                            }
                                            if phase {
                                                tally.semaphore_phase_class_retained += 1;
                                            }
                                            traffic_light_candidates.push((
                                                TrafficLight {
                                                    at,
                                                    direction,
                                                    stop: lane_start,
                                                    quality,
                                                    lane_dir: direction,
                                                    lane_offset,
                                                },
                                                !phase,
                                                (item.uid, id),
                                            ));
                                        }
                                        Some(SemaphoreKind::Barrier) => tally.semaphore_barrier += 1,
                                        Some(SemaphoreKind::Other) => {
                                            tally.semaphore_other += 1;
                                            *tally.semaphore_other_profiles.entry(token_to_string(profile).filter(|name| !name.is_empty()).unwrap_or_else(|| format!("(none:{profile:x})"))).or_default() += 1;
                                        }
                                        None => {
                                            tally.semaphore_missing += 1;
                                            *tally.semaphore_missing_profiles.entry(token_to_string(profile).filter(|name| !name.is_empty()).unwrap_or_else(|| format!("(none:{profile:x})"))).or_default() += 1;
                                        }
                                    }
                                }
                            }
                        }
                        if !ends.is_empty() {
                            joined_ends_by_prefab.insert(item.uid, ends);
                        }
                    }
                    ItemData::MapArea { flags, draw_over, nodes, color } => {
                        let ring: Vec<Point> =
                            nodes.iter().filter_map(|uid| map.nodes.get(uid)).map(geometry::node_point).collect();
                        if ring.len() < 3 {
                            continue;
                        }
                        sea_grid.paint(&ring, Cell::Land);
                        if !flags.hidden && !flags.secret {
                            tile_features.push(map_area_feature(&ring, *color as u8, *draw_over));
                            tally.areas += 1;
                        }
                    }

                    ItemData::Company { company, prefab, node, .. } => {
                        let is_dealer = token_to_string(*company).is_some_and(|token| token.ends_with("_dlr"));
                        let (Some(name), Some(node)) = (definitions.companies.get(company), map.nodes.get(node)) else {
                            continue;
                        };
                        if is_dealer || fuel_brand_index.brand_tokens.contains(company) {
                            continue;
                        }
                        let at = ground_point(node.position);
                        let name = strings.resolve(name).unwrap_or(name).to_owned();
                        pending_destinations.push((MarkerKind::CompanyDepot, Some(name.clone()), at, Some(*prefab)));
                        tile_features.push(marker_tile_feature(at, MarkerKind::CompanyDepot, Some(name)));
                        tally.places += 1;
                    }
                    ItemData::MapOverlay { node, .. } => {
                        let Some(node) = map.nodes.get(node) else { continue };
                        let at = ground_point(node.position);
                        if let Some(place) = MarkerKind::from_overlay(&item.data) {
                            overlay_markers.push((place, at));
                        } else if let Some(sign) = signs::road_sign(&item.data).filter(|sign| signs.contains(sign)) {
                            tile_features.push(road_sign_feature(at, sign));
                            tally.signs += 1;
                        }
                    }
                    ItemData::Trigger { nodes, offers_rest: true, .. } => {
                        let corners: Vec<Point> = nodes
                            .iter()
                            .filter_map(|node| map.nodes.get(node).map(|node| ground_point(node.position)))
                            .collect();
                        if !corners.is_empty() {
                            rest_trigger_centres.push(centroid_of(&corners));
                        }
                    }
                    ItemData::Ferry { train, port, node } => {
                        if let Some(node) = map.nodes.get(node) {
                            let entry = ferry_docks.entry(*port).or_insert((*train, Vec::new()));
                            entry.1.push(ground_point(node.position));
                        }
                    }
                    ItemData::City { hidden: false, city, width, height, .. } => {

                        let area = width * height;

                        let centre = [item.bounds[0] + width / 2.0, item.bounds[1] + height / 2.0];
                        let best = city_best.entry(*city).or_insert((0.0, centre));
                        if area > best.0 {
                            *best = (area, centre);
                        }
                    }
                    _ => {}
                }
            }
            let through = batch.last().map_or(0, |&(index, _)| index);
            let mut ready = Vec::new();
            while water_completion_order.last().is_some_and(|&(last, _)| last <= through) {
                ready.extend(water_completion_order.pop().map(|(_, piece)| piece));
            }
            painted_state.dispatch_pieces(&ready);
        }
        if stopped() {
            return None;
        }
        for &index in indices {
            let item = &mut map.items[index];
            match item.data {
                ItemData::Terrain { .. } | ItemData::BezierPatch { .. } => item.data = ItemData::Other,
                ItemData::Road { .. } => {
                    let uid = item.uid;
                    if let Some(left) = roads_left.get_mut(&uid) {
                        *left -= 1;
                        if *left == 0 {
                            map.road_terrain.remove(&uid);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    progress(items_done);
    // 收集水面實際露出的形狀。
    crate::phases::mark("area: water shown");
    let shown_water_shapes = painted_state.collect_shown(&mut |done| progress(items_done + (water_done - items_done) * done));
    for shape in &shown_water_shapes {
        sea_grid.paint_rings(shape, Cell::Water);
    }
    let water_area = [painted_state.painted_area, shown_water_shapes.iter().map(|shape| outline_area_m2(shape)).sum()];
    tally.water_cut = painted_state.covered_count();
    tally.water_late = painted_state.arrived_late;

    drop(painted_state);
    progress(water_done);
    if stopped() {
        return None;
    }

    let carried_on = options.world.is_some();
    // 判定開放海面。
    crate::phases::mark("area: sea");
    sea_grid.find_sea_telling(options, &mut |done| progress(water_done + (sea_done - water_done) * done));
    if stopped() {
        return None;
    }
    let [x0, z0, x1, z1] = sea_grid.traced_bounds();
    let whole_area = vec![vec![[x0, z0], [x1, z0], [x1, z1], [x0, z1]]];
    tile_features.push(polygon_tile_feature("sea", LAND_FIRST_ZOOM, &whole_area, Vec::new()));
    progress(sea_done);
    // 描繪陸地海岸線。
    crate::phases::mark("area: land traced");
    let traced = if carried_on { sea::land_shapes_carried_on } else { sea::land_shapes_telling };
    let land = traced(&sea_grid, COAST_SIMPLIFY_TOLERANCE_M, &mut |done| {
        progress(sea_done + (land_done - sea_done) * done);
    });
    for shape in land {
        let mut rings = vec![shape.outline];
        rings.extend(shape.holes);
        tile_features.push(polygon_tile_feature("land", LAND_FIRST_ZOOM, &rings, Vec::new()));
        tally.land += 1;
    }
    tally.water = shown_water_shapes.len();
    tile_features.extend(shown_water_shapes.iter().map(|shape| polygon_tile_feature("water", PAINTED_WATER_FIRST_ZOOM, shape, Vec::new())));

    // 補上覆蓋層地點、休息區、港口與城市標籤。
    crate::phases::mark("area: places, labels");
    tally.phase_offset_median = median_offset(&phase_offsets);
    tally.typed_offset_median = median_offset(&typed_offsets);
    let (traffic_light_candidates, exit_duplicates) = dedupe_semaphore_records(traffic_light_candidates);
    tally.semaphore_exit_duplicates = exit_duplicates;
    let (traffic_light_candidates, isolated) = filter_isolated_phase(traffic_light_candidates);
    tally.semaphore_phase_isolated = isolated;
    let traffic_lights = aggregate_traffic_lights(traffic_light_candidates);
    tally.traffic_lights = traffic_lights.len();
    // 測速去重按座標來源分級（builder 75）：模型實例座標最準確
    // 優先保留；同級 30 米內只留一顆（有方向軸者優先）；prefab
    // 近似點 200 米內已有模型／trigger 點者抑制，圖標綁模型座標
    // 不被近似點拉偏；trigger 30 米內有模型點者同理讓位。
    speed_camera_candidates
        .sort_by_key(|camera| (camera.rank, camera.dir == [0.0, 0.0]));
    let mut speed_cameras: Vec<SpeedCamera> = Vec::new();
    for camera in speed_camera_candidates {
        let suppressed = speed_cameras.iter().any(|kept| {
            let reach = if camera.rank == 2 && kept.rank < 2 { 200.0 } else { 30.0 };
            distance(kept.at, camera.at) < reach
        });
        if !suppressed {
            speed_cameras.push(camera);
        }
    }
    tally.speed_cameras = speed_cameras.len();
    for camera in &speed_cameras {
        tally.speed_camera_sources[usize::from(camera.rank.min(2))] += 1;
    }
    tally.traffic_light_lane_offset =
        traffic_lights.iter().filter(|light| light.lane_offset.is_some()).count();
    // 圖標只經 traffic-lights.json GeoJSON 直供，不再入瓦片，
    // 免舊磚與直供兩份位置互相打架。
    for (place, at) in overlay_markers {
        let known = prefab_markers_at.iter().any(|&(other, there)| other == place && distance(at, there) < SAME_MARKER_M);
        if !known {
            tile_features.push(marker_tile_feature(at, place, place.fallback_name(strings)));
            tally.places += 1;
        }
    }

    for at in standalone_rest_points(&rest_trigger_centres, &prefab_markers_at) {
        pending_destinations.push((MarkerKind::RestParking, None, at, None));
        tile_features.push(marker_tile_feature(at, MarkerKind::RestParking, MarkerKind::RestParking.fallback_name(strings)));
        tally.places += 1;
    }

    for (port, (train, docks)) in ferry_docks {
        let at = centroid_of(&docks);
        let place = if train { MarkerKind::RailTerminal } else { MarkerKind::FerryPort };
        let name = definitions.ferries.get(&port).map(|name| strings.resolve(name).unwrap_or(name).to_owned());
        pending_destinations.push((place, name.clone(), at, None));
        tile_features.push(marker_tile_feature(at, place, name.or_else(|| place.fallback_name(strings))));
        tally.places += 1;
    }

    let mut city_best: Vec<_> = city_best.into_iter().collect();
    city_best.sort_by_key(|(city, _)| *city);

    let routed_cities: Vec<(u64, Label)> = city_best
        .into_iter()
        .filter_map(|(city, (_, at))| {
            let City { name, population, localized } = definitions.cities.get(&city)?;
            let localized = localized.as_deref().and_then(|text| strings.resolve(text)).filter(|text| text != name);
            let label = Label {
                name: name.clone(),
                localized: localized.map(str::to_owned),
                kind: "city",
                at,
                population: *population,
            };
            Some((city, label))
        })
        .collect();
    let place_labels: Vec<Label> = routed_cities.iter().map(|(_, label)| label.clone()).collect();
    tally.labels = place_labels.len();
    progress(land_done);
    if stopped() {
        return None;
    }

    // 建立可達性資料。
    crate::phases::mark("area: access");
    let access = Access::new(map, definitions, graph, &surfaces.service);
    progress(access_done);
    // 把地點與城市連到可導航節點。
    crate::phases::mark("area: destinations");
    let mut routed_destinations = Vec::new();
    let reached = |node: u64| access.reaches(node);
    for (place, name, at, junction) in pending_destinations {
        let ends = junction.and_then(|uid| joined_ends_by_prefab.get(&uid)).map_or(&[][..], Vec::as_slice);
        let reached_ends: Vec<(u64, Point)> = ends.iter().copied().filter(|&(node, _)| reached(node)).collect();
        let through = junction.and_then(|uid| service_area_routes.get(&uid)).map_or(&[][..], Vec::as_slice);
        let way_in = if place.routed_through_service_area() { access.way_in(at, &reached_ends, through) } else { None };
        let also = way_in.and_then(|way| way.also);
        let node = way_in
            .map(|way| way.node)
            .or_else(|| closest_joined_end(&reached_ends, at))
            .or_else(|| driven_road_ends.nearest_matching(at, PLACE_ROAD_SEARCH_M, &reached))
            .or_else(|| closest_joined_end(ends, at))
            .or_else(|| driven_road_ends.nearest_matching(at, PLACE_ROAD_SEARCH_M, &|_| true));
        match node {
            Some(node) => routed_destinations.push(Destination {
                kind: place.kind_label(),
                name,
                localized: None,
                city: owning_city(at, &city_areas),
                at,
                node,
                also,
            }),
            None => tally.unrouted += 1,
        }
    }
    for (city, label) in &routed_cities {
        let node = driven_road_ends
            .nearest_matching(label.at, CITY_ROAD_SEARCH_M, &reached)
            .or_else(|| driven_road_ends.nearest_matching(label.at, CITY_ROAD_SEARCH_M, &|_| true));
        match node {
            Some(node) => routed_destinations.push(Destination {
                kind: "city",
                name: Some(label.name.clone()),
                localized: label.localized.clone(),
                city: Some(*city),
                at: label.at,
                node,
                also: None,
            }),
            None => tally.unrouted += 1,
        }
    }
    let routed_destinations = dedupe_destinations(routed_destinations);
    progress(1.0);
    tally.destinations = routed_destinations.len();
    Some(Export {
        features: tile_features,
        labels: place_labels,
        destinations: routed_destinations,
        traffic_lights,
        speed_cameras,
        counts: tally,
        water_area,
        sea: sea_grid,
    })
}

// ── 測試 ──

#[cfg(test)]
mod tests {
    use super::*;

    fn visible_now(piece: &PaintedPiece, covers: &[[HeightPoint; 4]]) -> Vec<Vec<Vec<Point>>> {
        visible_water_shapes(piece, covers, &std::sync::atomic::AtomicBool::new(false))
    }
    use crate::prefab::{SpawnPoint, Trigger};

    fn sloped_quad(x0: f32, z0: f32, x1: f32, z1: f32, h0: f32, h1: f32) -> [HeightPoint; 4] {
        [[x0, h0, z0], [x1, h1, z0], [x1, h1, z1], [x0, h0, z1]]
    }

    fn sample_sea_piece() -> PaintedPiece {
        let quads = [(0.0, 0.0), (50.0, 0.0), (0.0, 50.0), (50.0, 50.0)]
            .map(|(x, z)| sloped_quad(x, z, x + 50.0, z + 50.0, 0.0, 0.0))
            .to_vec();
        PaintedPiece { quad_tiles: quads, outlines: vec![vec![vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]]]], always_shown: false }
    }

    fn x_span(shapes: &[Vec<Vec<Point>>]) -> (f32, f32) {
        shapes.iter().flatten().flatten().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p[0]), hi.max(p[0])))
    }

    fn walked_cells(quad: &[HeightPoint; 4], size: f32) -> Vec<(i32, i32)> {
        let range = quad_cell_span(quad, size).unwrap();
        (range[0]..=range[2]).flat_map(|x| (range[1]..=range[3]).map(move |z| (x, z))).collect()
    }

    fn axis_square(x: f32, z: f32, side: f32) -> [HeightPoint; 4] {
        [[x, 0.0, z], [x + side, 0.0, z], [x + side, 0.0, z + side], [x, 0.0, z + side]]
    }

    #[test]
    fn the_water_index_finds_exactly_what_the_cells_hold() {
        let size = WATER_INDEX_CELL_M;
        let things: Vec<Vec<[HeightPoint; 4]>> = vec![
            vec![axis_square(0.0, 0.0, 100.0)],
            vec![axis_square(500.0, 500.0, 10.0), axis_square(-300.0, 40.0, 150.0)],
            vec![axis_square(130.0, -60.0, 1.0)],

            vec![axis_square(-20_000.0, -20_000.0, 40_000.0)],
            vec![[[f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]]],
        ];
        let mut index = QuadCellIndex::new(size);
        for (thing, quads) in things.iter().enumerate() {
            index.register(quads, thing as u32);
        }
        assert_eq!(index.oversized.len(), 1);
        let truth = |quad: &[HeightPoint; 4]| {
            let cells: HashSet<(i32, i32)> = walked_cells(quad, size).into_iter().collect();
            let mut found: Vec<u32> = (0..things.len() as u32)
                .filter(|&thing| {
                    things[thing as usize]
                        .iter()
                        .filter(|q| quad_cell_span(q, size).is_some())
                        .any(|q| walked_cells(q, size).iter().any(|cell| cells.contains(cell)))
                })
                .collect();
            found.sort_unstable();
            found
        };
        let sorted = |mut found: Vec<u32>| {
            found.sort_unstable();
            found.dedup();
            found
        };

        for quad in [
            axis_square(50.0, 50.0, 1.0),
            axis_square(-250.0, 60.0, 30.0),
            axis_square(-1000.0, -1000.0, 2000.0),
            axis_square(140.0, -70.0, 5.0),
            axis_square(30_000.0, 30_000.0, 10.0),
            axis_square(-5000.0, -5000.0, 10_000.0),
        ] {
            assert_eq!(sorted(index.lookup(&quad)), truth(&quad), "{quad:?}");
        }

        let started = std::time::Instant::now();
        assert_eq!(sorted(index.lookup(&axis_square(-1e30, -1e30, 3e30))), vec![0, 1, 2, 3]);
        assert!(started.elapsed() < std::time::Duration::from_secs(1), "{:?}", started.elapsed());
        assert_eq!(index.lookup(&[[f32::INFINITY, 0.0, 0.0]; 4]), Vec::<u32>::new());
    }

    #[test]
    fn a_quads_cells_within_a_range_are_its_cells_inside_it() {
        let within = [-2, -2, 3, 3];
        let cells: Vec<(i32, i32)> = quad_cells_within(&axis_square(-1e30, -1e30, 3e30), WATER_LOOKUP_CELL_M, within).collect();
        assert_eq!(cells.len(), 36);
        let cells: Vec<(i32, i32)> = quad_cells_within(&axis_square(0.0, 0.0, 20.0), WATER_LOOKUP_CELL_M, within).collect();
        assert_eq!(cells, vec![(0, 0), (0, 1), (1, 0), (1, 1)]);
        assert_eq!(quad_cells_within(&axis_square(1000.0, 0.0, 20.0), WATER_LOOKUP_CELL_M, within).count(), 0);
        assert_eq!(quad_cells_within(&[[f32::NAN, 0.0, 0.0]; 4], WATER_LOOKUP_CELL_M, within).count(), 0);
    }

    #[test]
    fn painted_water_shows_where_no_land_lies_over_it() {

        assert_eq!(visible_now(&sample_sea_piece(), &[]), sample_sea_piece().outlines);

        let shown = visible_now(&sample_sea_piece(), &[sloped_quad(60.0, -20.0, 140.0, 120.0, 5.0, 5.0)]);
        assert_eq!(shown.len(), 1);
        let (left, right) = x_span(&shown);
        assert!(left.abs() < 0.05 && (right - 60.0).abs() <= WATER_SAMPLE_STEP_M / 2.0 + 0.01, "{left} {right}");
        let area = outline_area_m2(&shown[0]);

        assert!(
            (area - 6000.0).abs() <= 100.0 * WATER_SAMPLE_STEP_M / 2.0 + 4.0 * WATER_SAMPLE_STEP_M * WATER_SAMPLE_STEP_M / 2.0,
            "{area}"
        );
        for p in shown.iter().flatten().flatten() {
            assert!(p[1] > -0.05 && p[1] < 100.05, "{p:?}");
        }

        let beach = visible_now(&sample_sea_piece(), &[sloped_quad(0.0, 0.0, 100.0, 100.0, -5.0, 5.0)]);
        let (_, right) = x_span(&beach);
        assert!((right - 52.5).abs() < 0.5, "{right}");

        let bed = visible_now(&sample_sea_piece(), &[sloped_quad(-20.0, -20.0, 120.0, 120.0, -10.0, -10.0)]);
        assert!((outline_area_m2(&bed[0]) - 10_000.0).abs() < 10.0);

        let field = [sloped_quad(-50.0, -50.0, 150.0, 150.0, -0.5, -0.5)];
        assert!((outline_area_m2(&visible_now(&sample_sea_piece(), &field)[0]) - 10_000.0).abs() < 10.0);
    }

    #[test]
    fn a_piece_of_water_past_all_measure_is_looked_at_more_coarsely() {

        assert_eq!(water_sampling_step(5600.0, 5600.0), Some(WATER_SAMPLE_STEP_M));

        let fits = |step: f32, width: f32| {
            let (nx, nz) = lattice_dimensions(width, width, step);
            nx as u64 * nz as u64 <= MAX_WATER_LATTICE_POINTS
        };
        for width in [11_000.0, 12_000.0, 40_000.0, 1.0e6, 1.0e30] {
            let step = water_sampling_step(width, width).unwrap();
            assert!(fits(step, width) && (step == WATER_SAMPLE_STEP_M || !fits(step / 2.0, width)), "{width}: {step}");
        }
        assert!(water_sampling_step(12_000.0, 12_000.0).unwrap() > WATER_SAMPLE_STEP_M);

        assert_eq!(water_sampling_step(f32::INFINITY, 10.0), None);
        assert_eq!(water_sampling_step(f32::NAN, 10.0), None);
    }

    #[test]
    fn crumbs_of_hidden_water_are_left_out_but_lakes_and_harbours_kept() {

        let banks = [
            sloped_quad(-10.0, -10.0, 10.0, 110.0, 5.0, 5.0),
            sloped_quad(90.0, -10.0, 110.0, 110.0, 5.0, 5.0),
            sloped_quad(-10.0, -10.0, 110.0, 10.0, 5.0, 5.0),
            sloped_quad(-10.0, 90.0, 110.0, 110.0, 5.0, 5.0),
        ];
        let lake = visible_now(&sample_sea_piece(), &banks);
        assert_eq!(lake.len(), 1);
        assert!((outline_area_m2(&lake[0]) - 6400.0).abs() < 400.0, "{}", outline_area_m2(&lake[0]));

        let sea = PaintedPiece {
            quad_tiles: vec![sloped_quad(0.0, 0.0, 1000.0, 1000.0, 0.0, 0.0)],
            outlines: vec![vec![vec![[0.0, 0.0], [1000.0, 0.0], [1000.0, 1000.0], [0.0, 1000.0]]]],
            always_shown: false,
        };
        let town = [
            sloped_quad(-10.0, -10.0, 490.0, 1010.0, 20.0, 20.0),
            sloped_quad(510.0, -10.0, 1010.0, 1010.0, 20.0, 20.0),
            sloped_quad(490.0, -10.0, 510.0, 490.0, 20.0, 20.0),
            sloped_quad(490.0, 510.0, 510.0, 1010.0, 20.0, 20.0),
        ];
        assert!(visible_now(&sea, &town).is_empty());

        let harbour = [
            sloped_quad(-10.0, -10.0, 490.0, 1010.0, 20.0, 20.0),
            sloped_quad(510.0, -10.0, 1010.0, 1010.0, 20.0, 20.0),
            sloped_quad(490.0, -10.0, 510.0, 490.0, 20.0, 20.0),
        ];
        let shown = visible_now(&sea, &harbour);
        assert_eq!(shown.len(), 1);

        let area = outline_area_m2(&shown[0]);
        assert!(area > (20.0 - WATER_SAMPLE_STEP_M - 0.1) * 505.0 && area < 20.0 * 515.0, "{area}");
    }

    #[test]
    fn only_land_rising_over_the_water_is_kept_for_it() {
        let gate = std::sync::Arc::new(crate::threads::Gate::new(2));
        let mut water = PaintedWaterState::new(vec![sample_sea_piece()], std::sync::Arc::default(), gate);
        water.note_land_quad(&sloped_quad(-20.0, -20.0, 120.0, 120.0, -10.0, -10.0));
        water.note_land_quad(&sloped_quad(500.0, 500.0, 600.0, 600.0, 50.0, 50.0));
        assert_eq!(water.covered_count(), 0);
        water.note_land_quad(&sloped_quad(60.0, -20.0, 140.0, 120.0, 5.0, 5.0));
        assert_eq!(water.covered_count(), 1);
        let shown = water.collect_shown(&mut |_| {});
        assert!(
            (outline_area_m2(&shown[0]) - 6000.0).abs()
                <= 100.0 * WATER_SAMPLE_STEP_M / 2.0 + 4.0 * WATER_SAMPLE_STEP_M * WATER_SAMPLE_STEP_M / 2.0
        );
        assert!((water.painted_area - 10_000.0).abs() < 1.0);
    }

    #[test]
    fn names_dealers_as_their_brands_do() {
        let strings: Strings = [("brand_volvo", "Volvo"), ("brand_kenworth", "Kenworth")]
            .map(|(k, v)| (k.into(), v.into()))
            .into_iter()
            .collect();
        let brand = |path| dealer_display_name(path, &strings);
        assert_eq!(brand("/prefab2/truck_dealer/volvo/volvo_truck_dealer_big_02.ppd").as_deref(), Some("Volvo Trucks"));
        assert_eq!(
            brand("/prefab2/truck_dealer/mb/mb_truck_dealer_big_02.ppd").as_deref(),
            Some("Mercedes-Benz Truck & Van")
        );

        assert_eq!(brand("/prefab2/truck_dealer/kenworth/kw_dealer.ppd").as_deref(), Some("Kenworth"));

        assert_eq!(brand("/prefab2/truck_dealer/truck_dealer_fr.ppd"), None);
        assert_eq!(brand("/prefab2/truck_dealer/unknown/dealer.ppd"), None);
    }

    #[test]
    fn a_prefab_offers_each_place_once_at_the_middle_of_its_points() {
        let spawn = |x: f32, kind| SpawnPoint { position: [x, 0.0], kind };
        let filling_station = Prefab {
            nodes: Vec::new(),
            map_points: Vec::new(),
            spawn_points: vec![
                spawn(0.0, SpawnKind::Other(1)),
                spawn(10.0, SpawnKind::Fuel),
                spawn(20.0, SpawnKind::Fuel),
                spawn(50.0, SpawnKind::GarageForSale),
                spawn(54.0, SpawnKind::Garage),
                spawn(30.0, SpawnKind::Fuel),
            ],
            triggers: Vec::new(),
            curves: Vec::new(),
            sign_count: 0,
            signal_model: false,
            material_sample: Vec::new(),
        };
        assert_eq!(collect_prefab_markers(&filling_station, false), [(MarkerKind::FuelStation, [20.0, 0.0]), (MarkerKind::OwnedGarage, [52.0, 0.0])]);
    }

    #[test]
    fn a_fuel_company_is_one_whose_every_site_is_a_filling_station() {

        let stations = [(10, [30.0, 0.0]), (11, [0.0, 80.0]), (12, [-120.0, 0.0]), (13, [5000.0, 0.0])];
        let (tqg, ini, farm, mixed) = (1, 2, 3, 4);
        let sites = [
            (tqg, CompanySiteKind::OpenSite([0.0, 0.0])),
            (ini, CompanySiteKind::OwnStation(20)),
            (ini, CompanySiteKind::OwnStation(21)),

            (farm, CompanySiteKind::OpenSite([2000.0, 0.0])),

            (mixed, CompanySiteKind::OpenSite([5000.0, 50.0])),
            (mixed, CompanySiteKind::DepotSite),
        ];
        let mut brands: Vec<(u64, Vec<u64>)> = assign_brand_stations(&sites, &stations).into_iter().collect();
        brands.sort();
        assert_eq!(brands, [(tqg, vec![10, 11]), (ini, vec![20, 21])]);
    }

    #[test]
    fn a_station_two_companies_reach_is_the_nearer_sites_whatever_the_order() {

        let stations = [(10, [30.0, 0.0]), (11, [0.0, 50.0])];
        let (tqg, felleskjopet) = (7, 9);
        let mut sites = vec![(tqg, CompanySiteKind::OpenSite([90.0, 0.0])), (felleskjopet, CompanySiteKind::OpenSite([0.0, 0.0]))];
        let owners = |sites: &[(u64, CompanySiteKind)]| {
            let mut brands: Vec<(u64, Vec<u64>)> = assign_brand_stations(sites, &stations).into_iter().collect();
            brands.sort();
            brands
        };

        let expected = vec![(tqg, vec![]), (felleskjopet, vec![10, 11])];
        assert_eq!(owners(&sites), expected);
        sites.reverse();
        assert_eq!(owners(&sites), expected);

        let sites = [(tqg, CompanySiteKind::OpenSite([0.0, 0.0])), (felleskjopet, CompanySiteKind::OpenSite([0.0, 0.0]))];
        assert_eq!(owners(&sites), [(tqg, vec![10, 11]), (felleskjopet, vec![])]);
    }

    #[test]
    fn names_a_place_without_a_name_by_what_it_is_in_the_players_language() {
        let strings: Strings = [("mapl_recruit", "İş kurumu ofisi"), ("truckman_garage", "Garaj")]
            .map(|(k, v)| (k.into(), v.into()))
            .into_iter()
            .collect();
        assert_eq!(MarkerKind::RecruitmentOffice.fallback_name(&strings).as_deref(), Some("İş kurumu ofisi"));
        assert_eq!(MarkerKind::OwnedGarage.fallback_name(&strings).as_deref(), Some("Garaj"));

        assert_eq!(MarkerKind::RestParking.fallback_name(&strings), None);
        assert_eq!(MarkerKind::HotelStay.fallback_name(&strings).as_deref(), Some("Hotel"));
        assert_eq!(MarkerKind::CompanyDepot.fallback_name(&strings), None);
    }

    #[test]
    fn a_place_made_of_several_junctions_is_one_destination() {
        let place = |kind, name: Option<&str>, x: f32, node| Destination {
            kind,
            name: name.map(str::to_owned),
            localized: None,
            city: None,
            at: [x, 0.0],
            node,
            also: None,
        };
        let each = dedupe_destinations(vec![

            place("fuel", None, 0.0, 1),
            place("fuel", None, 40.0, 2),

            place("fuel", None, 900.0, 3),
            place("service", None, 20.0, 4),
            place("company", Some("Tradeaux"), 10.0, 5),
            place("company", Some("Polaris Lines"), 10.0, 6),
        ]);
        assert_eq!(each.iter().map(|d| d.node).collect::<Vec<_>>(), [1, 3, 4, 5, 6]);
    }

    #[test]
    fn routes_a_place_to_the_nearest_node_within_reach() {
        let mut grid = RoadEndIndex::default();
        grid.register_node(1, [10.0, 0.0]);
        grid.register_node(2, [-700.0, 0.0]);
        grid.register_node(3, [1200.0, 5.0]);
        assert_eq!(grid.nearest_matching([0.0, 0.0], 500.0, &|_| true), Some(1));

        assert_eq!(grid.nearest_matching([-600.0, 0.0], 500.0, &|_| true), Some(2));
        assert_eq!(grid.nearest_matching([3000.0, 0.0], 500.0, &|_| true), None);

        assert_eq!(closest_joined_end(&[(7, [0.0, 40.0]), (8, [0.0, 5.0])], [0.0, 0.0]), Some(8));
        assert_eq!(closest_joined_end(&[], [0.0, 0.0]), None);
    }

    #[test]
    fn finds_the_city_a_garage_belongs_to() {
        let areas = [(1, [0.0, 0.0, 100.0, 100.0]), (2, [1000.0, 0.0, 1100.0, 100.0])];
        assert_eq!(owning_city([50.0, 50.0], &areas), Some(1));

        assert_eq!(owning_city([700.0, 50.0], &areas), Some(2));
        assert_eq!(owning_city([50.0, 9000.0], &areas), None);
    }

    #[test]
    fn reads_toll_gates_border_crossings_and_weigh_stations_from_overlays() {
        use crate::sector::MapFlags;
        let overlay = |icon: &str, hidden: bool| ItemData::MapOverlay {
            flags: MapFlags { hidden, secret: false, dlc_guard: 0 },
            kind: 0,
            icon: token::string_to_token(icon).unwrap(),
            node: 0,
        };
        assert_eq!(MarkerKind::from_overlay(&overlay("toll_ico", false)), Some(MarkerKind::TollGate));
        assert_eq!(MarkerKind::from_overlay(&overlay("border_ico", false)), Some(MarkerKind::BorderCrossing));
        assert_eq!(MarkerKind::from_overlay(&overlay("weigh_ico", false)), Some(MarkerKind::Weighbridge));

        assert_eq!(MarkerKind::from_overlay(&overlay("d_a1", false)), None);
        assert_eq!(MarkerKind::from_overlay(&overlay("toll_ico", true)), None);
    }

    #[test]
    fn rest_areas_marked_only_by_their_triggers_are_places_too() {

        assert_eq!(standalone_rest_points(&[[0.0, 0.0], [100.0, 0.0]], &[]), [[0.0, 0.0], [100.0, 0.0]]);

        assert_eq!(standalone_rest_points(&[[0.0, 0.0], [20.0, 0.0]], &[]), [[0.0, 0.0]]);

        let prefab = [(MarkerKind::RestParking, [0.0, 0.0])];
        assert_eq!(standalone_rest_points(&[[30.0, 0.0]], &prefab), Vec::<Point>::new());
        assert_eq!(standalone_rest_points(&[[120.0, 0.0]], &prefab), [[120.0, 0.0]]);

        assert_eq!(standalone_rest_points(&[[30.0, 0.0]], &[(MarkerKind::FuelStation, [0.0, 0.0])]), [[30.0, 0.0]]);
    }

    #[test]
    fn rests_where_the_game_offers_rest_not_at_every_parking_space() {
        let rest = |x: f32| Trigger { position: [x, 0.0], action: token::string_to_token(REST_TRIGGER_ACTION).unwrap(), links: [-1, -1] };
        let spawn = |x: f32, kind| SpawnPoint { position: [x, 0.0], kind };
        let prefab = |spawn_points, triggers| Prefab {
            nodes: Vec::new(),
            map_points: Vec::new(),
            spawn_points,
            triggers,
            curves: Vec::new(),
            sign_count: 0,
            signal_model: false,
            material_sample: Vec::new(),
        };

        let station = prefab(vec![spawn(30.0, SpawnKind::Fuel)], vec![rest(0.0), rest(10.0)]);
        assert_eq!(collect_prefab_markers(&station, false), [(MarkerKind::FuelStation, [30.0, 0.0]), (MarkerKind::RestParking, [5.0, 0.0])]);

        assert_eq!(collect_prefab_markers(&prefab(Vec::new(), vec![rest(4.0)]), true), [(MarkerKind::HotelStay, [4.0, 0.0])]);

        let garage = prefab(vec![spawn(0.0, SpawnKind::GarageForSale)], vec![rest(8.0)]);
        assert_eq!(collect_prefab_markers(&garage, false), [(MarkerKind::OwnedGarage, [0.0, 0.0])]);

        assert_eq!(collect_prefab_markers(&prefab(vec![spawn(0.0, SpawnKind::Parking)], Vec::new()), false), []);
        assert!(path_indicates_hotel("/prefab/hotel/hotel_a.ppd") && path_indicates_hotel("/prefab2/hotel_c_sc.ppd"));
        assert!(!path_indicates_hotel("/prefab2/gas_station/gas_hotel_like.ppd"));
    }

    #[test]
    fn projection_and_bounds_boundaries() {
        assert_eq!(to_lng_lat([0.0, 0.0]), [0.0, 0.0]);
        let [lng, lat] = to_lng_lat([111_319.5, -111_319.5]);
        assert!((lng - 1.0).abs() < 0.001 && (lat - 1.0).abs() < 0.001);
        let mercator = to_mercator([0.0, 0.0]);
        assert!((mercator[0] - 0.5).abs() < 1e-12 && (mercator[1] - 0.5).abs() < 1e-12);
        let bounds = Bounds::around([10.0, 20.0], 5.0);
        assert_eq!(bounds.0, [5.0, 15.0, 15.0, 25.0]);
        // 貼邊仍算重疊；完全在外才不算。
        assert!(bounds.overlaps(&[15.0, 25.0, 30.0, 40.0]));
        assert!(bounds.overlaps(&[-10.0, -10.0, 5.0, 15.0]));
        assert!(!bounds.overlaps(&[15.1, 0.0, 30.0, 10.0]));
        assert!(!bounds.overlaps(&[0.0, 25.1, 10.0, 40.0]));
    }

    #[test]
    fn small_geometry_helpers_at_boundaries() {
        assert_eq!(ground_point([3.0, 99.0, -4.0]), [3.0, -4.0]);
        assert_eq!(centroid_of(&[]), [0.0, 0.0]);
        assert_eq!(centroid_of(&[[0.0, 0.0], [10.0, 20.0]]), [5.0, 10.0]);
        let mut values = vec![3, 1, 3, 2, 1];
        sorted_unique(&mut values);
        assert_eq!(values, [1, 2, 3]);
        assert_eq!(unit_direction([1.0, 1.0], [1.0, 1.0]), None);
        assert_eq!(unit_direction([0.0, 0.0], [3.0, 4.0]), Some([0.6, 0.8]));
        assert!((point_segment_distance([5.0, 5.0], [2.0, 2.0], [2.0, 2.0]) - 4.242_641).abs() < 0.000_01);
        assert_eq!(point_segment_distance([-3.0, 4.0], [0.0, 0.0], [10.0, 0.0]), 5.0);
        assert!(widened_line_quads(&[], 8.0).is_empty());
        assert!(widened_line_quads(&[[0.0, 0.0], [0.0, 0.0]], 8.0).is_empty());
        assert_eq!(outline_area_m2(&[]), 0.0);
        let with_hole = vec![
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            vec![[4.0, 4.0], [6.0, 4.0], [6.0, 6.0], [4.0, 6.0]],
        ];
        assert_eq!(outline_area_m2(&with_hole), 96.0);
        assert_eq!(quad_extents(&[axis_square(2.0, -3.0, 5.0)]), ((2.0, 7.0), (-3.0, 2.0)));
    }

    #[test]
    fn convex_hull_and_triangle_height_boundaries() {
        assert_eq!(ground_convex_hull(&[]), Vec::<HeightPoint>::new());
        assert_eq!(ground_convex_hull(&[[1.0, 7.0, 2.0], [1.0, 9.0, 2.0]]).len(), 1);
        let hull = ground_convex_hull(&[
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 0.0, 10.0],
            [0.0, 0.0, 10.0],
            [5.0, 0.0, 5.0],
            [5.0, 0.0, 0.0],
        ]);
        assert_eq!(hull.len(), 4);
        let triangle = [[0.0, 0.0, 0.0], [10.0, 10.0, 0.0], [0.0, 20.0, 10.0]];
        assert_eq!(triangle_height_at(&triangle, [0.0, 0.0]), Some(0.0));
        assert!(triangle_height_at(&triangle, [20.0, 20.0]).is_none());
        assert!(triangle_height_at(&[[0.0, 0.0, 0.0], [1.0, 0.0, 1.0], [2.0, 0.0, 2.0]], [1.0, 1.0]).is_none());
    }

    #[test]
    fn cell_span_boundaries() {
        assert_eq!(quad_cell_span(&axis_square(0.0, 0.0, 64.0), 64.0), Some([0, 0, 1, 1]));
        assert_eq!(quad_cell_span(&[[f32::NAN, 0.0, 0.0]; 4], 64.0), None);
        assert_eq!(span_intersection([0, 0, 2, 2], [2, 2, 5, 5]), Some([2, 2, 2, 2]));
        assert_eq!(span_intersection([0, 0, 1, 1], [2, 0, 3, 1]), None);
        assert_eq!(span_cell_total([0, 0, 0, 0]), 1);
        assert_eq!(span_cells([1, 2, 1, 3]).collect::<Vec<_>>(), [(1, 2), (1, 3)]);
        let mut index = QuadCellIndex::new(WATER_INDEX_CELL_M);
        assert!(index.lookup(&axis_square(0.0, 0.0, 1.0)).is_empty());
        index.register(&[[[f32::INFINITY, 0.0, 0.0]; 4]], 9);
        assert!(index.lookup(&axis_square(0.0, 0.0, 1.0)).is_empty());
    }

    #[test]
    fn marker_feature_and_name_boundaries() {
        assert_eq!(MarkerKind::FuelStation.kind_label(), "fuel");
        assert_eq!(MarkerKind::Weighbridge.kind_label(), "weigh");
        assert_eq!(MarkerKind::FerryPort.first_zoom(), TRANSIT_FIRST_ZOOM);
        assert_eq!(MarkerKind::OwnedGarage.first_zoom(), PLACE_FIRST_ZOOM);
        let strings: Strings = std::iter::empty().collect();
        assert_eq!(MarkerKind::CompanyDepot.fallback_name(&strings), None);
        assert_eq!(MarkerKind::HotelStay.fallback_name(&strings).as_deref(), Some("Hotel"));
        assert_eq!(dealer_display_name("/prefab2/truck_dealer/volvo", &strings), None);
        assert_eq!(dealer_display_name("/prefab2/truck_dealer//dealer.ppd", &strings), None);
        assert_eq!(dealer_display_name("volvo/dealer.ppd", &strings), None);
        let feature = marker_tile_feature([0.0, 0.0], MarkerKind::FuelStation, None);
        assert_eq!((feature.layer, feature.minzoom, feature.props.len()), ("place", PLACE_FIRST_ZOOM, 1));
        assert!(matches!(feature.geometry, Geometry::Point(_)));
        let sign = road_sign_feature([0.0, 0.0], "A1".into());
        assert_eq!((sign.layer, sign.minzoom), ("sign", ROAD_SIGN_FIRST_ZOOM));
        let no_entry = no_entry_feature([0.0, 0.0]);
        assert_eq!((no_entry.layer, no_entry.minzoom, no_entry.props.len()), ("no_entry", NO_ENTRY_FIRST_ZOOM, 0));
        let area = map_area_feature(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]], 3, true);
        assert_eq!((area.layer, area.minzoom, area.props.len()), ("area", MAP_AREA_FIRST_ZOOM, 2));
        assert!(matches!(&area.props[1].1, Value::Bool(true)));
    }

    #[test]
    fn destination_helper_boundaries_and_ties() {
        // 等距時 min_by 取最後一項，屬既有 tie-breaking，須保留。
        let areas = [(1, [0.0, 0.0, 100.0, 100.0]), (2, [0.0, 0.0, 100.0, 100.0])];
        assert_eq!(owning_city([50.0, 50.0], &areas), Some(2));
        assert_eq!(closest_joined_end(&[(7, [10.0, 0.0]), (8, [-10.0, 0.0])], [0.0, 0.0]), Some(8));
        let make = |x: f32, node: u64| Destination {
            kind: "fuel",
            name: None,
            localized: None,
            city: None,
            at: [x, 0.0],
            node,
            also: None,
        };
        // 恰好 DUPLICATE_DESTINATION_M 仍視為同一地點；多一點便分開。
        let kept = dedupe_destinations(vec![make(0.0, 1), make(DUPLICATE_DESTINATION_M, 2), make(DUPLICATE_DESTINATION_M + 1.0, 3)]);
        assert_eq!(kept.iter().map(|d| d.node).collect::<Vec<_>>(), [1, 3]);
        let mut ends = RoadEndIndex::default();
        ends.register_node(1, [500.0, 0.0]);
        ends.register_node(2, [501.0, 0.0]);
        assert_eq!(ends.nearest_matching([0.0, 0.0], 500.0, &|_| true), Some(1));
        assert_eq!(ends.nearest_matching([0.0, 0.0], 500.0, &|node| node == 2), None);
        // 休息觸發點恰在門檻上不算重疊（嚴格小於）。
        assert_eq!(standalone_rest_points(&[[REST_BESIDE_PREFAB_M, 0.0]], &[(MarkerKind::RestParking, [0.0, 0.0])]).len(), 1);
        assert_eq!(standalone_rest_points(&[[0.0, 0.0], [SAME_STANDALONE_REST_M, 0.0]], &[]).len(), 2);
        assert!(path_indicates_hotel("/prefab2/hotel_x.ppd"));
        assert!(!path_indicates_hotel("/prefab2/myhotel/hotelx.ppd"));
    }

    #[test]
    fn brand_assignment_boundaries() {
        // 恰在 BRAND_STATION_REACH_M 內仍歸屬；無站點或有一般倉庫便不是油品牌。
        let stations = [(10, [BRAND_STATION_REACH_M, 0.0])];
        let brands = assign_brand_stations(&[(1, CompanySiteKind::OpenSite([0.0, 0.0]))], &stations);
        assert_eq!(brands.get(&1), Some(&vec![10]));
        assert!(assign_brand_stations(&[(1, CompanySiteKind::DepotSite)], &stations).is_empty());
        assert!(assign_brand_stations(&[], &stations).is_empty());
        let owners = station_owners(&[(9, vec![(10, 5.0)]), (7, vec![(10, 5.0)]), (8, vec![(10, 6.0)])]);
        assert_eq!(owners.get(&10), Some(&(5.0, 7)));
    }

    #[test]
    fn water_sampling_and_crumb_boundaries() {
        assert_eq!(water_sampling_step(0.0, 0.0), Some(WATER_SAMPLE_STEP_M));
        assert_eq!(water_sampling_step(-10.0, 10.0), Some(WATER_SAMPLE_STEP_M));
        assert_eq!(water_sampling_step(10.0, f32::INFINITY), None);
        let (nx, nz) = lattice_dimensions(0.0, 0.0, WATER_SAMPLE_STEP_M);
        assert!(nx > 0 && nz > 0);
        let stopped = std::sync::atomic::AtomicBool::new(true);
        assert!(visible_water_shapes(&sample_sea_piece(), &[sloped_quad(0.0, 0.0, 100.0, 100.0, 5.0, 5.0)], &stopped).is_empty());
        // 無覆蓋陸地時即使已停止亦原樣交回外框（既有次序）。
        assert_eq!(visible_water_shapes(&sample_sea_piece(), &[], &stopped), sample_sea_piece().outlines);
        let mut field = vec![-1.0, 1.0, 1.0, -1.0];
        remove_enclosed_crumbs(&mut field, &[false; 4], 4, 1, 3, 2.0);
        assert_eq!(field, [-1.0, -2.0, -2.0, -1.0]);
        let mut kept = vec![-1.0, 1.0, 1.0, -1.0];
        remove_enclosed_crumbs(&mut kept, &[false, true, false, false], 4, 1, 3, 2.0);
        assert_eq!(kept, [-1.0, 1.0, 1.0, -1.0]);
    }

    #[test]
    fn prefab_marker_presence_boundaries() {
        let empty = Prefab { nodes: Vec::new(), map_points: Vec::new(), spawn_points: Vec::new(), triggers: Vec::new(), curves: Vec::new(), sign_count: 0, signal_model: false, material_sample: Vec::new() };
        assert!(!has_places(&empty));
        assert!(collect_prefab_markers(&empty, true).is_empty());
    }

    #[test]
    fn traffic_lights_merge_by_approach_not_by_junction() {
        let light = |at: Point, direction: [f32; 2]| TrafficLight {
            at,
            direction,
            stop: at,
            quality: 2,
            lane_dir: direction,
            lane_offset: None,
        };
        let merged = aggregate_traffic_lights(vec![
            // 同一接近方向逐車道指向同一燈柱（重複座標）與 4 米內的
            // 鄰近燈：合併為一處，位置取最接近群中心的一員（重複的
            // 真燈柱座標勝出，不被鄰近燈拉走）。
            light([0.0, 0.0], [0.0, -1.0]),
            light([0.0, 0.0], [0.0, -1.0]),
            light([4.0, 0.0], [0.0, -1.0]),
            // 同方向但相隔 12 米的另一角落燈柱：各自重現，不被吞。
            light([12.0, 1.0], [0.0, -1.0]),
            // 對向與橫向：各自一處，不與上面誤合。
            light([4.0, -40.0], [0.0, 1.0]),
            light([-40.0, -20.0], [1.0, 0.0]),
            // 同方向但相距太遠（另一路口）：分開。
            light([4.0, -200.0], [0.0, -1.0]),
        ]);
        assert_eq!(merged.len(), 5);
        assert_eq!(merged[0].at, [0.0, 0.0]);
        assert_eq!(merged[0].direction, [0.0, -1.0]);
    }

    #[test]
    fn traffic_light_quality_and_roadside_snap() {
        // 相位燈吸附位置在真燈柱 18 米內、同方向：併入真燈柱，
        // 不另留一顆偏離角落的圖標；同級相隔 10 米則分開。
        let typed = TrafficLight { at: [0.0, 0.0], direction: [0.0, -1.0], stop: [0.0, 4.0], quality: 2, lane_dir: [0.0, -1.0], lane_offset: None };
        let snapped = TrafficLight { at: [10.0, 0.0], direction: [0.0, -1.0], stop: [10.0, 4.0], quality: 0, lane_dir: [0.0, -1.0], lane_offset: None };
        let merged = aggregate_traffic_lights(vec![snapped, typed]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].at, [0.0, 0.0]);
        assert_eq!(merged[0].stop, [0.0, 4.0]);
        let apart = aggregate_traffic_lights(vec![
            snapped,
            TrafficLight { at: [20.0, 0.0], ..snapped },
        ]);
        assert_eq!(apart.len(), 2);

        assert!(corner_like([0.0, 4.0]));
        assert!(corner_like([30.0, -4.0]));
        assert!(!corner_like([0.0, 0.0]));
        assert!(!corner_like([-20.0, 4.0]));
        // 路邊吸附（向東行駛，右邊是南）。
        assert_eq!(snap_to_roadside([100.0, 100.0], [1.0, 0.0], [0.0, 0.0]), [100.0, 104.5]);
        assert_eq!(snap_to_roadside([100.0, 100.0], [1.0, 0.0], [-20.0, -3.0]), [98.0, 95.5]);
        assert_eq!(pole_offset([104.0, 96.0], [100.0, 100.0], [1.0, 0.0]), [4.0, -4.0]);
    }

    #[test]
    fn phase_asset_classification_by_parts() {
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        // 馬爾摩真燈場景：un_cross 帶 semaphore 部件，保留。
        assert!(phase_signal_evidence(&names(&["_smp", "_sng", "_cross", "_prk"])));
        assert!(phase_signal_evidence(&names(&["_semaphores", "_giveroad"])));
        // 無燈讓行路口：讓行＋標誌＋斑馬線，無號誌部件，剔除。
        assert!(!phase_signal_evidence(&names(&["_giveroad", "_gvr", "_snga", "_crs"])));
        assert!(!phase_signal_evidence(&names(&["_cross", "_prk", "_city"])));
        assert!(!phase_signal_evidence(&names(&[])));
        // 中證據：標誌＋停車線部件同時存在才保留，單一不算。
        assert!(phase_signal_evidence(&names(&["_sngb", "_stl"])));
        // 劍橋讓行路口：讓行＋標誌＋停車線、無 semaphore 部件，
        // 中證據不成立，剔除（2026-12-26 Yu 實機誤報場景）。
        assert!(!phase_signal_evidence(&names(&["_giveroad", "_sng", "_stopline", "_cross"])));
        assert!(!phase_signal_evidence(&names(&["_gvr", "_snga", "_stl", "_crs"])));
        // 讓行＋_smp：劍橋 GIVE WAY 無燈路口誤報場景（統一分類），
        // _smp 不作強證據，剔除（builder 70）。
        assert!(!phase_signal_evidence(&names(&["_giveroad", "_smp", "_sng", "_stl"])));
        assert!(!phase_signal_evidence(&names(&["_gvra", "_smp"])));
        assert!(!phase_signal_evidence(&names(&["_crsa", "_gvra", "_prk", "_smp", "_snga"])));
        // 讓行＋明確 _semaphores：真燈保留。
        assert!(phase_signal_evidence(&names(&["_giveroad", "_semaphores", "_sng"])));
        assert!(!phase_signal_evidence(&names(&["_sngb"])));
        assert!(!phase_signal_evidence(&names(&["_stl"])));
        // typed 讓行 gate（builder 71）：劍橋場景 typed 命名
        // _giveway＋_gw_triangle 無 semaphore 部件，剔除；
        // 讓行＋明確 _semaphores／_trf_lights 保留；無讓行
        // 部件（馬爾摩真燈大宗）一律保留。
        assert!(typed_giveway_only(&names(&["_giveway", "_gw_triangle", "_stopline"])));
        assert!(typed_giveway_only(&names(&["_giveroad", "_midlines"])));
        assert!(typed_giveway_only(&names(&["_gvroad_b", "_parking"])));
        assert!(!typed_giveway_only(&names(&["_giveway", "_semaphores"])));
        assert!(!typed_giveway_only(&names(&["_giveroad", "_trf_lights"])));
        assert!(!typed_giveway_only(&names(&["_semaphores", "_midlines"])));
        assert!(!typed_giveway_only(&names(&[])));
        assert!(!typed_giveway_only(&names(&["_midlines", "_parking"])));
    }

    #[test]
    fn isolated_phase_dropped_grouped_phase_kept() {
        let phase = |stop: Point, direction: [f32; 2]| {
            (TrafficLight { at: stop, direction, stop, quality: 1, lane_dir: direction, lane_offset: None }, false)
        };
        // 孤立單方向相位（讓行控制）：剔除。
        let (kept, dropped) = filter_isolated_phase(vec![phase([0.0, 0.0], [0.0, -1.0])]);
        assert_eq!((kept.len(), dropped), (0, 1));
        // 路口成組：橫向相位互相佐證，全部保留（瑞典真燈場景）。
        let (kept, dropped) = filter_isolated_phase(vec![
            phase([0.0, 0.0], [0.0, -1.0]),
            phase([20.0, -20.0], [1.0, 0.0]),
            phase([0.0, -40.0], [0.0, 1.0]),
        ]);
        assert_eq!((kept.len(), dropped), (3, 0));
        // typed 真燈同向佐證相位；typed 本身孤立亦保留（真燈不可漏）。
        let typed = (TrafficLight { at: [5.0, 0.0], direction: [0.0, -1.0], stop: [5.0, 0.0], quality: 2, lane_dir: [0.0, -1.0], lane_offset: None }, true);
        let (kept, dropped) = filter_isolated_phase(vec![phase([0.0, 0.0], [0.0, -1.0]), typed]);
        assert_eq!((kept.len(), dropped), (2, 0));
        let (kept, dropped) = filter_isolated_phase(vec![typed]);
        assert_eq!((kept.len(), dropped), (1, 0));
        // 對向相位不算成組佐證（次要道路兩端讓行）：兩顆都剔除。
        let (kept, dropped) = filter_isolated_phase(vec![
            phase([0.0, 0.0], [0.0, -1.0]),
            phase([0.0, -30.0], [0.0, 1.0]),
        ]);
        assert_eq!((kept.len(), dropped), (0, 2));
    }

    #[test]
    fn exit_segment_duplicate_of_same_semaphore_record_dropped() {
        // 馬爾摩直行場景：北行（dir [0,-1]）入口停車線 z=0、同一號誌
        // 紀錄出口段停車線在路口對面 z=-60，兩者方向皆北行。只留入口
        // 一顆，對面「逆向位置」標記不再出現；不同紀錄不受影響。
        let entry = TrafficLight { at: [4.0, -2.0], direction: [0.0, -1.0], stop: [0.0, 0.0], quality: 1, lane_dir: [0.0, -1.0], lane_offset: None };
        let exit = TrafficLight { at: [4.0, -2.0], direction: [0.0, -1.0], stop: [0.0, -60.0], quality: 1, lane_dir: [0.0, -1.0], lane_offset: None };
        let other = TrafficLight { at: [-4.0, -62.0], direction: [0.0, 1.0], stop: [0.0, -60.0], quality: 1, lane_dir: [0.0, 1.0], lane_offset: None };
        let (kept, dropped) = dedupe_semaphore_records(vec![
            (exit, false, (7, 3)),
            (entry, false, (7, 3)),
            (other, false, (7, 4)),
        ]);
        assert_eq!(dropped, 1);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].0.stop, [0.0, 0.0]);

        // 南北向雙向對稱（Yu 2026-12-25 馬爾摩換方向順逆同步）：
        // 北行與南行各有入口段與路口對面段，號誌 id 各段不同、
        // 燈柱相同者以燈柱身份合併；同一 id 同時掛對向接近者
        // 不互相吞。結果每方向只留入口停車線一顆。
        let north_entry = TrafficLight { at: [4.0, -2.0], direction: [0.0, -1.0], stop: [4.0, 0.0], quality: 1, lane_dir: [0.0, -1.0], lane_offset: None };
        let north_exit = TrafficLight { at: [4.0, -2.0], direction: [0.0, -1.0], stop: [4.0, -60.0], quality: 1, lane_dir: [0.0, -1.0], lane_offset: None };
        let south_entry = TrafficLight { at: [-4.0, -58.0], direction: [0.0, 1.0], stop: [-4.0, -60.0], quality: 1, lane_dir: [0.0, 1.0], lane_offset: None };
        let south_exit = TrafficLight { at: [-4.0, -58.0], direction: [0.0, 1.0], stop: [-4.0, 0.0], quality: 1, lane_dir: [0.0, 1.0], lane_offset: None };
        let (kept, dropped) = dedupe_semaphore_records(vec![
            (north_exit, false, (7, 10)),
            (south_exit, false, (7, 20)),
            (north_entry, false, (7, 11)),
            (south_entry, false, (7, 21)),
            // 同一 id 掛對向接近（相位共用）：兩顆都保留。
            (TrafficLight { at: [8.0, 0.0], direction: [0.0, -1.0], stop: [8.0, 0.0], quality: 1, lane_dir: [0.0, -1.0], lane_offset: None }, false, (7, 30)),
            (TrafficLight { at: [-8.0, -60.0], direction: [0.0, 1.0], stop: [-8.0, -60.0], quality: 1, lane_dir: [0.0, 1.0], lane_offset: None }, false, (7, 30)),
        ]);
        assert_eq!(dropped, 2);
        assert_eq!(kept.len(), 4);
        assert!(kept.iter().any(|(light, _)| light.direction == [0.0, -1.0] && light.stop == [4.0, 0.0]));
        assert!(kept.iter().any(|(light, _)| light.direction == [0.0, 1.0] && light.stop == [-4.0, -60.0]));
        // 聚合停車線取最上游：入口與對面段同燈柱聚合後，兩方向
        // 停車線都在各自入口，不隨成員次序漂移。
        for members in [
            vec![north_entry, north_exit],
            vec![north_exit, north_entry],
            vec![south_entry, south_exit],
            vec![south_exit, south_entry],
        ] {
            let merged = aggregate_traffic_lights(members);
            assert_eq!(merged.len(), 1);
            let expected = if merged[0].direction[1] < 0.0 { [4.0, 0.0] } else { [-4.0, -60.0] };
            assert_eq!(merged[0].stop, expected);
        }
    }

    #[test]
    fn lane_binding_preserved_through_aggregation() {
        // 同一接近方向兩條車道：直行車道停車線最上游、轉彎車道方向
        // 偏 30 度。聚合 direction 是平均（偏離直行），lane_dir 與
        // lane_offset 必須保留代表（最上游）成員的原值，不被平均
        // 或鄰車道借用污染——顯示層順逆判定靠它。
        let straight = TrafficLight {
            at: [4.0, -2.0],
            direction: [0.0, -1.0],
            stop: [4.0, 0.0],
            quality: 1,
            lane_dir: [0.0, -1.0],
            lane_offset: Some(2.25),
        };
        let turning = TrafficLight {
            at: [4.0, -2.0],
            direction: [0.5, -0.866],
            stop: [4.0, -6.0],
            quality: 1,
            lane_dir: [0.5, -0.866],
            lane_offset: Some(6.75),
        };
        for members in [vec![straight, turning], vec![turning, straight]] {
            let merged = aggregate_traffic_lights(members);
            assert_eq!(merged.len(), 1);
            assert_eq!(merged[0].stop, [4.0, 0.0]);
            assert_eq!(merged[0].lane_dir, [0.0, -1.0]);
            assert_eq!(merged[0].lane_offset, Some(2.25));
            // direction 仍是平均值（舊欄位相容），與 lane_dir 分家。
            assert!(merged[0].direction[0] > 0.1);
        }
        // 代表成員量不到偏移時留 None，不借鄰車道的。
        let unknown = TrafficLight { lane_offset: None, ..straight };
        let merged = aggregate_traffic_lights(vec![unknown, turning]);
        assert_eq!(merged[0].lane_offset, None);
    }

    #[test]
    fn lane_offset_sign_is_driving_side() {
        // 靠右行駛（馬爾摩南北向）：北行入口車道在中心東邊、南行在
        // 西邊，兩者偏移皆正（各自車道方向右方）。
        assert_eq!(lane_offset_at([0.0, 0.0], [2.25, 0.0], [0.0, -1.0]), Some(2.25));
        assert_eq!(lane_offset_at([0.0, -60.0], [-2.25, -60.0], [0.0, 1.0]), Some(2.25));
        // 英國靠左：北行車道在中心西邊，偏移為負。
        assert_eq!(lane_offset_at([0.0, 0.0], [-2.25, 0.0], [0.0, -1.0]), Some(-2.25));
        // 路口內部曲線起點深入路口（縱向逾 40 米）：量不到，回 None。
        assert_eq!(lane_offset_at([0.0, 0.0], [2.25, -60.0], [0.0, -1.0]), None);
        // 橫向異常（逾分隔道路量級）：回 None，不當車道偏移。
        assert_eq!(lane_offset_at([0.0, 0.0], [40.0, 0.0], [0.0, -1.0]), None);
    }
}
