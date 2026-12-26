//! 地圖表面層：道路、路口、鋪裝地面與其上物件，依遊戲自身幾何描出準確輪廓，
//! 寫入專屬的向量圖磚，與地圖其餘圖層並列。
//!
//! 來源一律以遊戲實際建置者為準：道路邊緣取其外觀範本與沿曲線的邊緣模型；
//! 路口（prefab）表面取其模型，並按車道走向分類（[`sort`]）；邊緣地形、
//! 轉角模型與模組自建路口的地形修正則來自 [`ground`]。凡駕駛看得見的都畫，
//! 包括遊戲自身地圖略去的道路；再往外改由路網線接手（[`lines`]）。
//! 秘密道路永不顯示，那是留給玩家探索的。
//!
//! 幾何已對照遊戲儲存的物件包圍盒驗證（地形、曲線與模型物件的盒，恰為其
//! 生成幾何每邊外擴 0.125 米）：曲線是三維 Hermite 樣條，切線沿節點前方、
//! 長度取儲存值；道路橫線由兩端節點的右向量按樣條權重混合；路口則以其
//! 原點節點的完整三維旋轉放置。

mod faces;
mod ground;
mod levels;
mod lines;
mod prefabs;
pub mod raised;
pub mod roads;
pub mod service;
mod shapes;
mod sort;
pub(crate) mod tile;
mod water;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub use water::{find_water, river};

use crate::files::GameFiles;
use crate::geometry;
use crate::prefab::{self, Prefab};
use crate::sector::{Item, ItemData, Node};
use crate::tiles::Feature;
use crate::token::string_to_token;
use crate::world::{Definitions, Map, RoadClass};

use faces::Materials;
use ground::{Paints, Painted, Quad};
use levels::Face;
use lines::{LaneDash, RoadLine, Tubes, dash_offsets, lane_dash_features, road_features, road_zoom};
/// 車道實際中心（虛線與行車線高亮共用，見 lines::actual_lane_centres）。
pub use lines::actual_lane_centres;
use prefabs::{CornerModels, Drawing, ModelKey, Sorted, SortedFrom};
use roads::{Looks, Network};
use sort::{FaceKind, Rules};
use tile::{Block, Claim, Shape};

/// 路口自身座標系中的一圈點：x、y、z。
pub type Own3 = Vec<[f32; 3]>;
/// 地面座標中的一圈點：x、y、z。
type GroundRing = Vec<[f64; 3]>;

/// 一塊表面在地圖上屬於哪一類。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// 鋪裝地面、行人道、路肩：地圖上唯一的安靜色。
    Quiet,
    /// 平屋頂，或高於車道許多的樓板。
    Building,
    /// 模型中的水體：泳池、噴泉、港池。
    Water,
    /// 鐵路軌道。
    Rail,
    /// 一般道路，附其等級。
    Road(RoadClass),
    /// 隧道內的道路，附其等級。
    Tunnel(RoadClass),
}

impl Kind {
    fn from_class(class: RoadClass) -> Self {
        if class == RoadClass::Rail { Self::Rail } else { Self::Road(class) }
    }
}

/// 遊戲提供休息的動作代號：其區域是停車場，永不算道路。
const PARKING_ACTION: &str = "hud_parking";
/// 計算圖磚的縮放級別，也是道路以表面呈現的最外級別：此級輪廓保留全部細節。
/// 再往外道路寬度近乎一條線，改用路網線較易讀。
pub const SURFACE_ZOOM: u8 = 15;
/// 模型水體出現的最外縮放級別，由前一級推導。
pub const SURFACE_FAR_ZOOM: u8 = 13;
/// 把物件分給各執行緒的區塊縮放級別：一塊約數公里見方。
const BLOCK_ZOOM: u8 = 12;
/// 短於此長度且一端不接任何東西的路段，從遠處看是車道出入口，單位米。
const STUB_MAX_LEN: f32 = 100.0;
/// 逐輪剔除「短路的短路」共做幾輪。
const STUB_PASSES: usize = 3;
/// 從遠處看，與較大路網不相連、總長短於此的碎片不算路網一部分，單位米：
/// 它們多半掛在遊戲地圖略去的道路上。
const FRAGMENT_MAX_LEN: f32 = 400.0;
/// 道路在隧道頂下連續短於此長度，視為穿過橋面而非隧道，單位米：地圖照常
/// 顯示其本來等級（例如入巴黎的 A1 穿過一段段 50 米橋面，照隧道畫會像被切斷）。
const TUNNEL_MIN_RUN: f32 = 100.0;
/// 道路等級跨路口傳遞的輪數。
const CLASS_PASSES: usize = 8;
/// 車道高於或低於塗裝地面在此距離內，視為行駛其上，單位米。
const ON_GROUND_TOL: f64 = 1.0;
/// 無自身表面的車道，其塗裝地面算作其道路的最遠距離，單位米。
pub(crate) const CLAIM_REACH: f64 = 2.75;
/// 車道半寬，單位米：兩條已顯示道路之間的車道無底圖時，其帶寬以此計。
pub(crate) const LANE_HALF: f64 = 2.25;
/// 場所內通道超出其車道的最遠距離，單位米。
const PLACE_MAX_REACH: f64 = 4.0;
/// 鐵軌半寬，單位米（依遊戲的鐵路範本）。
pub(crate) const TRACK_HALF: f64 = 1.49;
/// 遠景路網線約每隔此距離取一點，單位米。
const LINE_STEP_M: f64 = 8.0;
/// 一條道路最多畫多長，單位米：取最長真實道路的四倍（ProMods 最長 996 米、
/// 遊戲本體 956 米），免得損壞的長度生成天文數字的取樣點。
const MAX_ROAD_LEN: f64 = 4000.0;
/// 尋找可能互相疊壓的物件時，格網每格邊長，單位米。
const STACK_CELL_M: f64 = 128.0;

// ── 幾何基礎 ──────────────────────────────────────────────

/// 以四元數 `q`（w、x、y、z）旋轉向量 `v`。
pub fn rotate(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let (w, x, y, z) = (q[0], q[1], q[2], q[3]);
    let cross = [2.0 * (y * v[2] - z * v[1]), 2.0 * (z * v[0] - x * v[2]), 2.0 * (x * v[1] - y * v[0])];
    [
        v[0] + w * cross[0] + (y * cross[2] - z * cross[1]),
        v[1] + w * cross[1] + (z * cross[0] - x * cross[2]),
        v[2] + w * cross[2] + (x * cross[1] - y * cross[0]),
    ]
}

/// 四元數乘法：先套用 `b` 再套用 `a` 的合成旋轉。
fn quat_mul(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[0] * b[0] - a[1] * b[1] - a[2] * b[2] - a[3] * b[3],
        a[0] * b[1] + a[1] * b[0] + a[2] * b[3] - a[3] * b[2],
        a[0] * b[2] - a[1] * b[3] + a[2] * b[0] + a[3] * b[1],
        a[0] * b[3] + a[1] * b[2] - a[2] * b[1] + a[3] * b[0],
    ]
}

/// 把 -z 轉向 `d` 的旋轉：先繞 x 俯仰，再繞 y 轉向。
fn quat_facing(d: [f64; 3]) -> [f64; 4] {
    let flat = d[0].hypot(d[2]);
    let yaw = (-d[0]).atan2(-d[2]);
    let pitch = d[1].atan2(flat);
    let (sy, cy) = (yaw / 2.0).sin_cos();
    let (sp, cp) = (pitch / 2.0).sin_cos();
    quat_mul([cy, 0.0, sy, 0.0], [cp, sp, 0.0, 0.0])
}

/// Hermite 樣條在參數 `s` 的四個基底權重（起點、起切線、終點、終切線）。
fn hermite_basis(s: f64) -> (f64, f64, f64, f64) {
    let (s2, s3) = (s * s, s * s * s);
    (2.0 * s3 - 3.0 * s2 + 1.0, s3 - 2.0 * s2 + s, -2.0 * s3 + 3.0 * s2, s3 - s2)
}

/// Hermite 樣條導數的四個基底權重，次序同 [`hermite_basis`]。
fn hermite_slope_basis(s: f64) -> (f64, f64, f64, f64) {
    let s2 = s * s;
    (6.0 * s2 - 6.0 * s, 3.0 * s2 - 4.0 * s + 1.0, -6.0 * s2 + 6.0 * s, 3.0 * s2 - 2.0 * s)
}

/// 二維向量單位化；長度下限避免除以零，零向量保持零。
fn unit2(v: [f64; 2]) -> [f64; 2] {
    let long = v[0].hypot(v[1]).max(1e-12);
    [v[0] / long, v[1] / long]
}

/// 遊戲在兩節點間參數 `s` 處的條帶：三維曲線點與橫線方向。道路與地形用
/// 兩端橫向混合（`blended`），曲線物件用曲線自身的法線。
pub fn frame(a: &Node, b: &Node, length: f64, s: f64, blended: bool) -> ([f64; 3], [f64; 2]) {
    let (rot_a, rot_b) = (a.rotation.map(f64::from), b.rotation.map(f64::from));
    let (pos_a, pos_b) = (a.position.map(f64::from), b.position.map(f64::from));
    let (tan_a, tan_b) = (rotate(rot_a, [0.0, 0.0, -length]), rotate(rot_b, [0.0, 0.0, -length]));
    let (h00, h10, h01, h11) = hermite_basis(s);
    let point = [0, 1, 2].map(|k| h00 * pos_a[k] + h10 * tan_a[k] + h01 * pos_b[k] + h11 * tan_b[k]);
    if blended {
        let (right_a, right_b) = (rotate(rot_a, [1.0, 0.0, 0.0]), rotate(rot_b, [1.0, 0.0, 0.0]));
        (point, unit2([h00 * right_a[0] + h01 * right_b[0], h00 * right_a[2] + h01 * right_b[2]]))
    } else {
        let (d00, d10, d01, d11) = hermite_slope_basis(s);
        let slope = [0, 2].map(|k| d00 * pos_a[k] + d10 * tan_a[k] + d01 * pos_b[k] + d11 * tan_b[k]);
        (point, unit2([-slope[1], slope[0]]))
    }
}

/// 路口在地圖上的位置：自身座標經原點節點旋轉並平移至世界座標。
#[derive(Clone, Copy, Debug)]
struct PrefabPlacement {
    rotation: [f64; 4],
    position: [f64; 3],
    origin_own: [f64; 3],
}

impl PrefabPlacement {
    fn locate(prefab: &Prefab, origin: usize, at: &Node) -> Option<Self> {
        let node = prefab.nodes.get(origin)?;
        let origin_own = [f64::from(node.position[0]), f64::from(node.height), f64::from(node.position[1])];
        let facing = [f64::from(node.direction[0]), f64::from(node.rise), f64::from(node.direction[1])];
        let own = quat_facing(facing);
        let rotation = quat_mul(at.rotation.map(f64::from), [own[0], -own[1], -own[2], -own[3]]);
        Some(Self { rotation, position: at.position.map(f64::from), origin_own })
    }

    fn to_world(&self, v: [f64; 3]) -> [f64; 3] {
        let turned = rotate(self.rotation, [v[0] - self.origin_own[0], v[1] - self.origin_own[1], v[2] - self.origin_own[2]]);
        [self.position[0] + turned[0], self.position[1] + turned[1], self.position[2] + turned[2]]
    }
}

// ── 共用資料表與等級索引 ──────────────────────────────────

/// 每塊表面讀取時共用的資料表。
struct LookupTables<'a> {
    files: &'a GameFiles,
    definitions: &'a Definitions,
    materials: Materials,
    rules: Rules,
    paints: Paints,
    looks: Looks,
    corners: CornerModels,
}

/// 各節點的道路等級，跨路口傳遞至無道路的節點；另含遠景用的剔除結果。
struct ClassIndex {
    at_node: HashMap<u64, RoadClass>,
    past_prefab: HashMap<(u64, usize), RoadClass>,
    stub_items: HashSet<usize>,
    far_node: HashMap<u64, RoadClass>,
}

/// 若物件是路口，取出其節點表、原點序號與模型代號。
fn prefab_item_parts(item: &Item) -> Option<(&[u64], usize, u64)> {
    match &item.data {
        ItemData::Prefab { nodes, origin, model, .. } => Some((nodes, *origin as usize, *model)),
        _ => None,
    }
}

// ── 服務區收集 ────────────────────────────────────────────

/// 正在彙整的服務區：其鋪面可能所在的範圍、加油或休息標記、尚待回報的
/// 區塊數，以及已收集的鋪面。
struct ServiceGathering {
    bounds: [f64; 4],
    points: Vec<[f64; 2]>,
    remaining: usize,
    collected: Vec<service::Paving>,
}

/// 一個區塊的安靜地面與道路表面（供周邊服務區取用），各附其範圍框。
struct PavingSnapshot {
    pieces: Vec<(service::Piece, [f64; 4])>,
    roads: Vec<(u32, Vec<service::Piece>, [f64; 4])>,
    block_box: [f64; 4],
}

/// 一組圈的總範圍框；空集合給出反轉的空框，與逐一合併的起點一致。
fn rings_box<'a>(rings: impl Iterator<Item = &'a GroundRing>) -> [f64; 4] {
    rings.map(|ring| ring_box(ring)).fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |acc, r| {
        [acc[0].min(r[0]), acc[1].min(r[1]), acc[2].max(r[2]), acc[3].max(r[3])]
    })
}

/// 兩範圍框（最小 x、最小 z、最大 x、最大 z）是否相交，邊界相觸也算。
fn boxes_meet(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}

impl PavingSnapshot {
    fn new(pieces: Vec<service::Piece>, roads: Vec<(u32, Vec<service::Piece>)>, block_box: [f64; 4]) -> Self {
        let pieces = pieces.into_iter().map(|piece| { let found = rings_box(piece.iter()); (piece, found) }).collect();
        let roads = roads
            .into_iter()
            .map(|(road, pieces)| { let found = rings_box(pieces.iter().flatten()); (road, pieces, found) })
            .collect();
        Self { pieces, roads, block_box }
    }

    fn within_bounds(&self, bounds: [f64; 4]) -> service::Paving {
        service::Paving {
            within: self.block_box,
            pieces: self.pieces.iter().filter(|(_, found)| boxes_meet(found, &bounds)).map(|(piece, _)| piece.clone()).collect(),
            roads: self.roads.iter().filter(|(.., found)| boxes_meet(found, &bounds)).map(|(road, pieces, _)| (*road, pieces.clone())).collect(),
        }
    }
}

/// 地圖提供加油或休息之處：路口的生成點與觸發區所言，加上獨立放置的
/// 休息觸發區（地圖圖示的來源）。
fn collect_service_points(map: &Map, near: &[usize], keys: &HashMap<usize, ModelKey>, prefabs: &HashMap<u64, Arc<Prefab>>, parking: u64) -> Vec<[f64; 2]> {
    let mut points = Vec::new();
    for &index in near {
        let Some((nodes, origin, model)) = prefab_item_parts(&map.items[index]) else { continue };
        let (true, Some(prefab), Some(at)) = (keys.contains_key(&index), prefabs.get(&model), nodes.first().and_then(|uid| map.nodes.get(uid))) else { continue };
        let Some(placement) = PrefabPlacement::locate(prefab, origin, at) else { continue };
        let mut add_point = |own: [f32; 2]| {
            let world = placement.to_world([f64::from(own[0]), placement.origin_own[1], f64::from(own[1])]);
            points.push([world[0], world[2]]);
        };
        for spawn in &prefab.spawn_points {
            if matches!(spawn.kind, prefab::SpawnKind::Fuel | prefab::SpawnKind::Parking) {
                add_point(spawn.position);
            }
        }
        for ring in sort::trigger_rings(prefab, parking) {
            let count = ring.len().max(1) as f32;
            add_point([ring.iter().map(|p| p[0]).sum::<f32>() / count, ring.iter().map(|p| p[1]).sum::<f32>() / count]);
        }
    }
    for item in &map.items {
        if let ItemData::Trigger { nodes, offers_rest: true, .. } = &item.data {
            let corners: Vec<&Node> = nodes.iter().filter_map(|uid| map.nodes.get(uid)).collect();
            let count = corners.len() as f64;
            if count > 0.0 {
                points.push([
                    corners.iter().map(|n| f64::from(n.position[0])).sum::<f64>() / count,
                    corners.iter().map(|n| f64::from(n.position[2])).sum::<f64>() / count,
                ]);
            }
        }
    }
    points
}

// ── 隧道判定 ──────────────────────────────────────────────

/// 節點在連通森林中的根（路徑減半壓縮）。
pub(crate) fn root(parent: &mut HashMap<u64, u64>, mut at: u64) -> u64 {
    loop {
        let above = *parent.entry(at).or_insert(at);
        if above == at {
            return at;
        }
        let further = *parent.entry(above).or_insert(above);
        parent.insert(at, further);
        at = further;
    }
}

/// 把兩節點併入同一連通組：後者之根掛到前者之根下。
fn union_nodes(parent: &mut HashMap<u64, u64>, a: u64, b: u64) {
    let (ra, rb) = (root(parent, a), root(parent, b));
    parent.insert(ra, rb);
}

/// 隧道內的道路（以物件編號計）：帶隧道欄杆者，且連續總長達
/// [`TUNNEL_MIN_RUN`] 以上。
fn find_tunnel_roads(map: &Map, definitions: &Definitions) -> HashSet<usize> {
    let roofed: Vec<(usize, u64, u64, f32)> = map
        .items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| match &item.data {
            ItemData::Road { railings, start_node, end_node, length, .. }
                if railings.iter().any(|railing| definitions.tunnel_railings.contains(railing)) =>
            {
                Some((index, *start_node, *end_node, *length))
            }
            _ => None,
        })
        .collect();
    let mut parent: HashMap<u64, u64> = HashMap::new();
    for &(_, start, end, _) in &roofed {
        union_nodes(&mut parent, start, end);
    }
    let mut runs: HashMap<u64, f32> = HashMap::new();
    for &(_, start, _, length) in &roofed {
        *runs.entry(root(&mut parent, start)).or_default() += length;
    }
    roofed.iter().filter(|(_, start, ..)| runs[&root(&mut parent, *start)] >= TUNNEL_MIN_RUN).map(|road| road.0).collect()
}

/// 隧道內的路口（以物件編號計）：車道多數在管內者，以及只與 `roads`
/// 相接者。
fn find_tunnel_prefabs(
    map: &Map,
    prefabs: &HashMap<u64, Arc<Prefab>>,
    sorted: &HashMap<ModelKey, Arc<Sorted>>,
    keys: &HashMap<usize, ModelKey>,
    tubes: &Tubes,
    roads: &HashSet<usize>,
    road_ends: &HashMap<u64, Vec<(usize, bool)>>,
) -> HashSet<usize> {
    let width = RoadClass::Local.typical_width();
    let in_tubes = |index: usize, key: &ModelKey| -> Option<bool> {
        let (nodes, origin, model) = prefab_item_parts(&map.items[index])?;
        let (sorted, prefab) = (sorted.get(key)?, prefabs.get(&model)?);
        let placed = PrefabPlacement::locate(prefab, origin, map.nodes.get(nodes.first()?)?)?;
        let (mut inside, mut steps) = (0, 0);
        for lane in sorted.lanes.iter().filter(|_| !sorted.is_place) {
            let line: Vec<[f64; 3]> = lane.iter().map(|p| placed.to_world(p.map(f64::from))).collect();
            let along = tubes.steps_inside(&line, width);
            inside += along.iter().filter(|&&step| step).count();
            steps += along.len();
        }
        Some(inside * 2 > steps)
    };
    let between_roads = |index: usize| {
        let Some((nodes, ..)) = prefab_item_parts(&map.items[index]) else { return false };
        let joined: Vec<usize> = nodes.iter().filter_map(|node| road_ends.get(node)).flatten().map(|end| end.0).collect();
        joined.len() > 1 && joined.iter().all(|road| roads.contains(road))
    };
    // 逐路口的管內測試並行執行，結果次序不變。
    let jobs: Vec<(usize, ModelKey)> = keys.iter().map(|(&i, k)| (i, k.clone())).collect();
    crate::threads::in_order_telling(&jobs, 1, |(index, key)| {
        (in_tubes(*index, key) == Some(true) || between_roads(*index)).then_some(*index)
    }, &mut |_| {}).into_iter().flatten().collect()
}

/// 物件是否出現在遊戲自身的地圖上（未隱藏、非秘密）。
fn on_the_map(item: &Item) -> bool {
    match &item.data {
        ItemData::Road { flags, .. } | ItemData::Prefab { flags, .. } => !flags.hidden && !flags.secret,
        _ => true,
    }
}

/// 每節點的道路等級：取相接道路最高者；鐵路只在無道路時才算。
fn node_classes(map: &Map, definitions: &Definitions) -> HashMap<u64, RoadClass> {
    let mut node: HashMap<u64, RoadClass> = HashMap::new();
    let mut rail: HashSet<u64> = HashSet::new();
    for item in &map.items {
        if let ItemData::Road { look, start_node, end_node, .. } = &item.data
            && let Some(look) = definitions.road_looks.get(look)
        {
            for n in [start_node, end_node] {
                if look.class == RoadClass::Rail {
                    rail.insert(*n);
                } else {
                    let entry = node.entry(*n).or_insert(look.class);
                    *entry = (*entry).max(look.class);
                }
            }
        }
    }
    for n in rail {
        node.entry(n).or_insert(RoadClass::Rail);
    }
    node
}

/// 等級跨路口傳遞的結果：以（節點、路口物件）為鍵，記錄該路口另一側
/// 可達的最高等級，逐輪傳播 [`CLASS_PASSES`] 輪。
fn carried_classes(
    map: &Map,
    prefabs: &HashMap<u64, Arc<Prefab>>,
    reaches: &HashMap<u64, sort::LaneReach>,
    near: &[usize],
    node: &HashMap<u64, RoadClass>,
) -> HashMap<(u64, usize), RoadClass> {
    let mut on_node: HashMap<u64, Vec<usize>> = HashMap::new();
    for &index in near {
        if let Some((nodes, ..)) = prefab_item_parts(&map.items[index]) {
            for n in nodes {
                on_node.entry(*n).or_default().push(index);
            }
        }
    }
    let mut beyond: HashMap<(u64, usize), RoadClass> = HashMap::new();
    for _ in 0..CLASS_PASSES {
        for &index in near {
            let Some((nodes, origin, model)) = prefab_item_parts(&map.items[index]) else { continue };
            let (Some(prefab), Some(reach)) = (prefabs.get(&model), reaches.get(&model)) else { continue };
            let count = prefab.nodes.len();
            let uid = |k: usize| nodes.get(geometry::prefab_world_node(k, origin, count)).copied();
            for a in 0..count {
                let Some(at) = uid(a) else { continue };
                let mut best: Option<RoadClass> = None;
                for b in 0..count {
                    if a == b || !reach.linked(prefab, a, b) {
                        continue;
                    }
                    let Some(there) = uid(b) else { continue };
                    let seen = node.get(&there).copied().or_else(|| {
                        on_node
                            .get(&there)?
                            .iter()
                            .filter(|&&i| i != index)
                            .filter_map(|&i| beyond.get(&(there, i)).copied())
                            .max()
                    });
                    best = best.max(seen);
                }
                if let Some(best) = best {
                    beyond.insert((at, index), best);
                }
            }
        }
    }
    beyond
}

/// 從遠景剔除的路段：先逐輪剔短而無去路者，再剔與大路網不相連的碎片。
/// 穿過場所的通道（由一條路通往另一條）不算無去路，例如高速公路服務區。
fn stub_items(
    map: &Map,
    definitions: &Definitions,
    prefabs: &HashMap<u64, Arc<Prefab>>,
    reaches: &HashMap<u64, sort::LaneReach>,
    near: &[usize],
) -> HashSet<usize> {
    let shown = |look: &u64| definitions.road_looks.get(look).is_some_and(|l| l.class != RoadClass::Rail);
    let mut used: HashMap<u64, usize> = HashMap::new();
    for item in &map.items {
        if let ItemData::Road { look, start_node, end_node, .. } = &item.data
            && shown(look)
            && on_the_map(item)
        {
            *used.entry(*start_node).or_default() += 1;
            *used.entry(*end_node).or_default() += 1;
        }
    }
    for n in near.iter().filter_map(|&index| prefab_item_parts(&map.items[index])).flat_map(|(nodes, ..)| nodes) {
        *used.entry(*n).or_default() += 1;
    }
    let mut road_pieces: HashMap<u64, usize> = HashMap::new();
    for &index in near {
        let Some((nodes, origin, model)) = prefab_item_parts(&map.items[index]) else { continue };
        let (Some(prefab), Some(reach)) = (prefabs.get(&model), reaches.get(&model)) else { continue };
        let count = prefab.nodes.len();
        let open = |own: usize| nodes.get(geometry::prefab_world_node(own, origin, count)).is_some_and(|uid| used.get(uid).is_some_and(|&on| on > 1));
        let leads_on = prefab.spawn_points.is_empty()
            || (0..count).any(|a| open(a) && (0..count).any(|b| a != b && open(b) && reach.linked(prefab, a, b)));
        if on_the_map(&map.items[index]) && leads_on {
            for n in nodes {
                *road_pieces.entry(*n).or_default() += 1;
            }
        }
    }
    let mut stubs: HashSet<usize> = HashSet::new();
    for _ in 0..STUB_PASSES {
        let mut joins = road_pieces.clone();
        for (index, item) in map.items.iter().enumerate() {
            if let ItemData::Road { look, start_node, end_node, .. } = &item.data
                && shown(look)
                && on_the_map(item)
                && !stubs.contains(&index)
            {
                *joins.entry(*start_node).or_default() += 1;
                *joins.entry(*end_node).or_default() += 1;
            }
        }
        let mut found = Vec::new();
        for (index, item) in map.items.iter().enumerate() {
            if let ItemData::Road { look, start_node, end_node, length, .. } = &item.data
                && shown(look)
                && on_the_map(item)
                && !stubs.contains(&index)
                && *length < STUB_MAX_LEN
                && (joins.get(start_node) == Some(&1) || joins.get(end_node) == Some(&1))
            {
                found.push(index);
            }
        }
        if found.is_empty() {
            break;
        }
        stubs.extend(found);
    }
    let mut parent: HashMap<u64, u64> = HashMap::new();
    let is_shown = |index: usize, item: &Item| match &item.data {
        ItemData::Road { look, .. } => shown(look) && on_the_map(item) && !stubs.contains(&index),
        _ => false,
    };
    for (index, item) in map.items.iter().enumerate() {
        if let ItemData::Road { start_node, end_node, .. } = &item.data
            && is_shown(index, item)
        {
            union_nodes(&mut parent, *start_node, *end_node);
        }
    }
    for &index in near {
        let Some((nodes, ..)) = prefab_item_parts(&map.items[index]) else { continue };
        if on_the_map(&map.items[index])
            && let Some(first) = nodes.first()
        {
            for other in &nodes[1..] {
                union_nodes(&mut parent, *first, *other);
            }
        }
    }
    let mut lengths: HashMap<u64, f32> = HashMap::new();
    for (index, item) in map.items.iter().enumerate() {
        if let ItemData::Road { start_node, length, .. } = &item.data
            && is_shown(index, item)
        {
            let group = root(&mut parent, *start_node);
            *lengths.entry(group).or_default() += *length;
        }
    }
    let fragments: Vec<usize> = map
        .items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| match &item.data {
            ItemData::Road { start_node, .. } if is_shown(index, item) => {
                let group = root(&mut parent, *start_node);
                (lengths.get(&group).copied().unwrap_or(0.0) < FRAGMENT_MAX_LEN).then_some(index)
            }
            _ => None,
        })
        .collect();
    stubs.extend(fragments);
    stubs
}

/// 剔除短路與碎片後，每節點在遠景的道路等級。
fn far_classes(map: &Map, definitions: &Definitions, stubs: &HashSet<usize>) -> HashMap<u64, RoadClass> {
    let mut far: HashMap<u64, RoadClass> = HashMap::new();
    for (index, item) in map.items.iter().enumerate() {
        if let ItemData::Road { look, start_node, end_node, .. } = &item.data
            && !stubs.contains(&index)
            && on_the_map(item)
            && let Some(look) = definitions.road_looks.get(look)
            && look.class != RoadClass::Rail
        {
            for n in [start_node, end_node] {
                let entry = far.entry(*n).or_insert(look.class);
                *entry = (*entry).max(look.class);
            }
        }
    }
    far
}

impl ClassIndex {
    fn new(map: &Map, definitions: &Definitions, prefabs: &HashMap<u64, Arc<Prefab>>, reaches: &HashMap<u64, sort::LaneReach>, near: &[usize]) -> Self {
        let at_node = node_classes(map, definitions);
        let past_prefab = carried_classes(map, prefabs, reaches, near, &at_node);
        let stub_items = stub_items(map, definitions, prefabs, reaches, near);
        let far_node = far_classes(map, definitions, &stub_items);
        Self { at_node, past_prefab, stub_items, far_node }
    }

    fn for_prefab(&self, index: usize, nodes: &[u64], origin: usize, count: usize, on_node: &HashMap<u64, Vec<usize>>) -> (Vec<Option<RoadClass>>, Vec<bool>) {
        let others = |uid: u64| {
            on_node.get(&uid).into_iter().flatten().filter(move |&&i| i != index).filter_map(move |&i| self.past_prefab.get(&(uid, i)).copied())
        };
        let mut classes = Vec::with_capacity(count);
        let mut far = Vec::with_capacity(count);
        for own in 0..count {
            let Some(&uid) = nodes.get(geometry::prefab_world_node(own, origin, count)) else {
                classes.push(None);
                far.push(false);
                continue;
            };
            classes.push(self.at_node.get(&uid).copied().or_else(|| others(uid).max()));
            far.push(self.far_node.contains_key(&uid) || others(uid).next().is_some());
        }
        (classes, far)
    }
}

/// 每條車道的等級：取其連通兩端道路的最高者（車道在路口段結束前
/// 保持較高等級）。
fn classes_for_lanes(prefab: &Prefab, reach: &sort::LaneReach, at_nodes: &[Option<RoadClass>]) -> Vec<Option<RoadClass>> {
    let count = prefab.nodes.len();
    (0..prefab.curves.len())
        .map(|lane| {
            let mut best: Option<RoadClass> = None;
            for entry in (0..count).filter(|&entry| reach.from[lane][entry].is_some()) {
                for exit in (0..count).filter(|&exit| reach.to[lane][exit].is_some()) {
                    let (start, end) = (at_nodes[entry].or(at_nodes[exit]), at_nodes[exit].or(at_nodes[entry]));
                    best = best.max(start.max(end));
                }
            }
            best
        })
        .collect()
}

/// 走訪路口每條邊時回報的內容：該邊地形、起伏、邊點、路口本身與其放置。
type EdgeVisitor<'a> = dyn FnMut(&crate::sector::TerrainSide, &crate::sector::Relief, &[[f32; 3]], &Prefab, &PrefabPlacement) + 'a;

/// 決定路口輪廓的鍵：分類結果、節點等級、遠景顯示與否，以及場所通道
/// 超出車道的距離（以 [`REACH_STEP_M`] 為步進）。
type DrawingKey = (ModelKey, Vec<Option<RoadClass>>, Vec<bool>, u16);

/// 場所通道超出車道的距離以此為步進量化，單位米。
const REACH_STEP_M: f64 = 0.05;

// ── 並行排程 ──────────────────────────────────────────────

/// 物件依其所及格網打包存放：所有格的物件排在同一清單，每格記其片段。
/// 格內次序與加入次序相同（穩定排序）。
pub(super) struct Cells {
    ranges: HashMap<(i32, i32), (u32, u32)>,
    flat: Vec<u32>,
}

impl Cells {
    pub(super) fn new(mut added: Vec<((i32, i32), u32)>) -> Self {
        added.sort_by_key(|(cell, _)| *cell);
        let mut ranges = HashMap::new();
        let mut flat = Vec::with_capacity(added.len());
        let mut at = 0;
        while at < added.len() {
            let cell = added[at].0;
            let start = flat.len() as u32;
            while at < added.len() && added[at].0 == cell {
                flat.push(added[at].1);
                at += 1;
            }
            ranges.insert(cell, (start, flat.len() as u32 - start));
        }
        ranges.shrink_to_fit();
        Self { ranges, flat }
    }

    pub(super) fn at(&self, cell: (i32, i32)) -> &[u32] {
        self.ranges.get(&cell).map_or(&[][..], |&(start, count)| &self.flat[start as usize..(start + count) as usize])
    }
}

/// 同時處理多少地圖，以區塊的物件數計：新區塊只在「正在處理的物件總數
/// 加上它不超過最大區塊」時才開始（或無區塊在處理時），免得密集區塊
/// （城市，每塊繪製時約半 GB）同時全跑；有空位便立即上執行緒。
/// 每塊的繪製結果與單獨處理時相同，改變的只是時機。
///
/// 區塊按其次序取位：等空位者不被其後的小區塊插隊，否則小區塊不斷
/// 搶先、密集區塊被擠到最後獨自處理，進度條停滯。
pub(super) struct Budget {
    item_limit: usize,
    relaxed: bool,
    state: Mutex<(usize, usize)>,
    wake: std::sync::Condvar,
}

/// 取鎖；若前持有者 panic 令鎖中毒，仍取回其內容繼續（資料本身可用）。
fn grab<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

impl Budget {
    pub(super) fn of(blocks: &[((u32, u32), Vec<u32>)]) -> Self {
        let largest = blocks.iter().map(|(_, items)| items.len()).max().unwrap_or(0).max(1);
        // 高效能模式放寬額度並取消次序限制，免得階段邊界令執行緒閒置；
        // 上限為八個最大區塊的物件量，記憶體取捨由 room() 再把關。
        let relaxed = crate::threads::full();
        let item_limit = if relaxed { largest.saturating_mul(8) } else { largest };
        Self { item_limit, relaxed, state: Mutex::new((0, 0)), wake: std::sync::Condvar::new() }
    }

    pub(super) fn take<'a>(&'a self, turn: usize, items: usize, stop: &AtomicBool) -> Taken<'a> {
        const ASK_EVERY: std::time::Duration = std::time::Duration::from_millis(100);
        let (mut room, mut asked): (bool, Option<std::time::Instant>) = (false, None);
        loop {
            let mut state = grab(&self.state);
            let (held, next) = *state;
            let my_turn = next == turn || self.relaxed;
            let fits = held == 0 || held + items <= self.item_limit || room || stop.load(Ordering::Relaxed);
            if my_turn && fits {
                *state = (held + items, next.max(turn + 1));
                drop(state);
                self.wake.notify_all();
                return Taken { budget: self, held_items: items };
            }
            if my_turn && asked.is_none_or(|at| at.elapsed() >= ASK_EVERY) {
                drop(state);
                room = crate::threads::room();
                asked = Some(std::time::Instant::now());
                continue;
            }
            drop(self.wake.wait_timeout(state, ASK_EVERY).unwrap_or_else(|e| e.into_inner()).0);
        }
    }
}

/// 離開作用域時把完成計數加一，不論工作如何結束（無可分類者、panic 皆然）。
struct DoneOnDrop<'a>(&'a AtomicUsize);

impl Drop for DoneOnDrop<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// 區塊在 [`Budget`] 中佔的額度，完成時自動歸還。
pub(super) struct Taken<'a> {
    budget: &'a Budget,
    held_items: usize,
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        grab(&self.budget.state).0 -= self.held_items;
        self.budget.wake.notify_all();
    }
}

/// 可能與他物疊壓的物件：編號、範圍框、最低與最高處。
type ItemSpan = (usize, [f64; 4], f64, f64);

// ── 場景與區塊繪製 ────────────────────────────────────────

/// 各區塊唯讀共用的全部資料。
struct Scene<'a> {
    map: &'a Map,
    tables: &'a LookupTables<'a>,
    prefabs: &'a HashMap<u64, Arc<Prefab>>,
    sorted: &'a HashMap<ModelKey, Arc<Sorted>>,
    keys: &'a HashMap<usize, ModelKey>,
    classes: &'a ClassIndex,
    network: &'a Network,
    on_node: &'a HashMap<u64, Vec<usize>>,
    tubes: &'a Tubes,
    tunnels: &'a HashSet<usize>,
    road_ends: &'a HashMap<u64, Vec<(usize, bool)>>,
    drawing_cache: Mutex<HashMap<DrawingKey, Arc<std::sync::OnceLock<Arc<Drawing>>>>>,
    model_pools: &'a HashMap<u64, Vec<Own3>>,
}

/// 一個路口物件繪製所需的全部參照：鍵、分類結果、模型、節點與放置。
struct PrefabContext<'a> {
    key: &'a ModelKey,
    sorted: &'a Sorted,
    prefab: &'a Prefab,
    nodes: &'a [u64],
    origin: usize,
    placement: PrefabPlacement,
}

/// 一條道路物件繪製所需的參照：兩端節點、橫切面與其在鏈上的位置。
struct RoadContext<'a> {
    start: &'a Node,
    end: &'a Node,
    section: &'a roads::Section,
    place: &'a roads::OnChain,
}

/// 三角面所屬等級：取離其重心最近的車道等級（高度差加重計）。
fn nearest_lane_class(sorted: &Sorted, lanes: &[Option<RoadClass>], t: &sort::Triangle) -> RoadClass {
    let middle: [f32; 3] = std::array::from_fn(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0);
    let mut best = (f32::INFINITY, None);
    for (lane, points) in sorted.lanes.iter().enumerate() {
        let Some(class) = lanes[lane] else { continue };
        for p in points {
            let d = (p[0] - middle[0]).powi(2) + (p[2] - middle[2]).powi(2) + (3.0 * (p[1] - middle[1])).powi(2);
            if d < best.0 {
                best = (d, Some(class));
            }
        }
    }
    best.1.unwrap_or(RoadClass::Local)
}

impl<'a> Scene<'a> {
    fn prefab_context(&self, index: usize) -> Option<PrefabContext<'a>> {
        let item = &self.map.items[index];
        let ItemData::Prefab { nodes, origin, .. } = &item.data else { return None };
        let key = self.keys.get(&index)?;
        let sorted = self.sorted.get(key)?;
        let prefab = self.prefabs.get(&key.model)?;
        let at = nodes.first().and_then(|uid| self.map.nodes.get(uid))?;
        let placement = PrefabPlacement::locate(prefab, *origin as usize, at)?;
        Some(PrefabContext { key, sorted, prefab, nodes, origin: *origin as usize, placement })
    }

    fn road_context(&self, index: usize) -> Option<RoadContext<'a>> {
        let ItemData::Road { start_node, end_node, .. } = &self.map.items[index].data else { return None };
        let start = self.map.nodes.get(start_node)?;
        let end = self.map.nodes.get(end_node)?;
        let (section, place) = self.network.roads.get(&index)?;
        Some(RoadContext { start, end, section, place })
    }

    fn drawing_for(&self, key: DrawingKey, sorted: &Sorted, prefab: &Prefab) -> Arc<Drawing> {
        // Single-flight：首個執行緒負責繪製，其餘等候同一格共享結果。
        let cell = grab(&self.drawing_cache)
            .entry(key.clone())
            .or_insert_with(|| Arc::new(std::sync::OnceLock::new()))
            .clone();
        cell.get_or_init(|| {
            let classes = classes_for_lanes(prefab, &sorted.reach, &key.1);
            Arc::new(sorted.draw(&classes, &key.1, &key.2, f64::from(key.3) * REACH_STEP_M, prefab))
        })
        .clone()
    }

    fn place_reach_steps(&self, nodes: &[u64], origin: usize, prefab: &Prefab, sorted: &Sorted) -> u16 {
        let mut reach = LANE_HALF;
        for own in 0..prefab.nodes.len() {
            let Some(uid) = nodes.get(geometry::prefab_world_node(own, origin, prefab.nodes.len())) else { continue };
            for &(road, arrives) in self.road_ends.get(uid).map_or(&[][..], Vec::as_slice) {
                let Some((section, _)) = self.network.roads.get(&road) else { continue };
                let [right, left] = if arrives { section.outer } else { [section.outer[1], section.outer[0]] };
                for (sign, edge) in [(1.0, right), (-1.0, left)] {
                    if let Some(past) = sorted.past_lanes(prefab, own, sign, edge) {
                        reach = reach.max(past);
                    }
                }
            }
        }
        (reach.min(PLACE_MAX_REACH) / REACH_STEP_M).round() as u16
    }

    fn item_span(&self, index: usize) -> Option<([f64; 4], f64, f64)> {
        let item = &self.map.items[index];
        let bounds = item.bounds.map(f64::from);
        match &item.data {
            ItemData::Road { start_node, end_node, length, .. } => {
                self.network.roads.get(&index)?;
                let (a, b) = (self.map.nodes.get(start_node)?, self.map.nodes.get(end_node)?);
                let heights = (0..=4).map(|i| frame(a, b, f64::from(*length), f64::from(i) / 4.0, true).0[1]);
                let (low, high) = heights.fold((f64::MAX, f64::MIN), |(low, high), y| (low.min(y), high.max(y)));
                Some((bounds, low, high))
            }
            ItemData::Prefab { .. } => {
                let ctx = self.prefab_context(index)?;
                let rise = ctx.placement.position[1] - ctx.placement.origin_own[1];
                const TILT: f64 = 2.0;
                Some((bounds, f64::from(ctx.sorted.heights.0) + rise - TILT, f64::from(ctx.sorted.heights.1) + rise + TILT))
            }
            _ => None,
        }
    }

    fn item_spans(&self, items: &[u32]) -> Vec<ItemSpan> {
        let open = items.iter().filter(|&&index| !self.in_tunnel(index as usize));
        open.filter_map(|&index| self.item_span(index as usize).map(|(b, low, high)| (index as usize, b, low, high))).collect()
    }

    fn stack_candidates(extents: &[ItemSpan]) -> Vec<bool> {
        let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (at, (_, b, ..)) in extents.iter().enumerate() {
            for x in (b[0] / STACK_CELL_M).floor() as i32..=(b[2] / STACK_CELL_M).floor() as i32 {
                for z in (b[1] / STACK_CELL_M).floor() as i32..=(b[3] / STACK_CELL_M).floor() as i32 {
                    cells.entry((x, z)).or_default().push(at as u32);
                }
            }
        }
        let mut involved = vec![false; extents.len()];
        for list in cells.values() {
            for (i, &a) in list.iter().enumerate() {
                let (_, ba, la, ha) = extents[a as usize];
                for &b in &list[i + 1..] {
                    let (_, bb, lb, hb) = extents[b as usize];
                    if boxes_meet(&ba, &bb) && (ha - lb >= levels::CLEAR || hb - la >= levels::CLEAR) {
                        involved[a as usize] = true;
                        involved[b as usize] = true;
                    }
                }
            }
        }
        involved
    }

    fn attach_levels(&self, items: &[u32], raised: &HashSet<u32>, block: &mut Block) {
        let extents = self.item_spans(items);
        let involved = Self::stack_candidates(&extents);
        let mut joined: HashMap<u64, Vec<u32>> = HashMap::new();
        for (at, (index, ..)) in extents.iter().enumerate() {
            for node in self.ends(*index) {
                joined.entry(node).or_default().push(at as u32);
            }
        }
        let mut with_neighbours = involved.clone();
        for (at, (index, ..)) in extents.iter().enumerate() {
            if involved[at] {
                for node in self.ends(*index) {
                    for &other in joined.get(&node).map_or(&[][..], Vec::as_slice) {
                        with_neighbours[other as usize] = true;
                    }
                }
            }
        }
        let mut faces: Vec<Face> = Vec::new();
        let mut rising = HashSet::new();
        for (at, (index, ..)) in extents.iter().enumerate() {
            if with_neighbours[at] {
                let from = faces.len();
                self.add_faces(*index, roads::FACE_STEP, &mut faces);
                if raised.contains(&(*index as u32)) {
                    rising.extend(from as u32..faces.len() as u32);
                }
            }
        }
        if faces.is_empty() {
            return;
        }
        let levels = levels::levels(&faces);
        if levels.iter().all(|&level| level == 0) {
            return;
        }
        block.levels = levels;
        block.faces = faces;
        block.raised_faces = rising;
    }

    fn ends(&self, index: usize) -> Vec<u64> {
        match &self.map.items[index].data {
            ItemData::Road { start_node, end_node, .. } => vec![*start_node, *end_node],
            ItemData::Prefab { nodes, .. } => nodes.clone(),
            _ => Vec::new(),
        }
    }

    fn in_tunnel(&self, index: usize) -> bool {
        if self.tunnels.contains(&index) {
            return true;
        }
        let ItemData::Road { length, .. } = &self.map.items[index].data else { return false };
        let Some(ctx) = self.road_context(index) else { return false };
        let length = f64::from(*length);
        let steps = ((length / LINE_STEP_M).ceil() as usize).clamp(2, 200);
        let stations: Vec<([f64; 3], [f64; 2])> = (0..=steps).map(|i| frame(ctx.start, ctx.end, length, i as f64 / steps as f64, true)).collect();
        carriageway_bands(ctx.section).into_iter().any(|(across, width)| {
            let line: Vec<[f64; 3]> = stations.iter().map(|(p, n)| [p[0] + n[0] * across, p[1], p[2] + n[1] * across]).collect();
            self.tubes.steps_inside(&line, width as f32).contains(&true)
        })
    }

    fn stations(&self, index: usize, step: f64, past: f64) -> Vec<([f64; 3], [[f64; 2]; 2])> {
        let ItemData::Road { length, .. } = &self.map.items[index].data else { return Vec::new() };
        let Some(ctx) = self.road_context(index) else { return Vec::new() };
        let length = f64::from(*length);
        let steps = ((length / step).ceil() as usize).clamp(1, (MAX_ROAD_LEN / step).ceil() as usize);
        let [right, left] = ctx.section.ground_from.map(|from| from + past);
        (0..steps)
            .map(|i| {
                let (p, n) = frame(ctx.start, ctx.end, length, (i as f64 + 0.5) / steps as f64, true);
                (p, [[p[0] + n[0] * right, p[2] + n[1] * right], [p[0] - n[0] * left, p[2] - n[1] * left]])
            })
            .collect()
    }

    fn add_prefab_ground(&self, index: usize, faces: &mut Vec<Face>) {
        let Some(ctx) = self.prefab_context(index) else { return };
        faces.extend(ctx.sorted.ground().map(|t| Face { t: t.map(|v| ctx.placement.to_world(v.map(f64::from))), kind: Kind::Quiet, near: false }));
    }

    fn add_faces(&self, index: usize, step: f64, faces: &mut Vec<Face>) {
        let item = &self.map.items[index];
        match &item.data {
            ItemData::Road { length, look, .. } => {
                let Some(ctx) = self.road_context(index) else { return };
                let Some(table) = self.tables.looks.get(*look) else { return };
                let class = self.tables.definitions.road_looks.get(look).map_or(RoadClass::Local, |look| look.class);
                let kind = roads::road_kind(table, class);
                let near = self.classes.stub_items.contains(&index) || !on_the_map(item);
                roads::faces(ctx.start, ctx.end, f64::from(*length), ctx.section, kind, step, &mut |kind, t| {
                    faces.push(Face { t, kind, near: near && kind != Kind::Quiet });
                });
            }
            ItemData::Prefab { .. } => {
                let Some(ctx) = self.prefab_context(index) else { return };
                let (classes, _) = self.classes.for_prefab(index, ctx.nodes, ctx.origin, ctx.prefab.nodes.len(), self.on_node);
                let lanes = classes_for_lanes(ctx.prefab, &ctx.sorted.reach, &classes);
                let road = !ctx.sorted.is_place && classes.iter().any(Option::is_some);
                for (t, kind) in ctx.sorted.shown() {
                    let kind = match kind {
                        FaceKind::Road if road => Kind::from_class(nearest_lane_class(ctx.sorted, &lanes, t)),
                        FaceKind::Road | FaceKind::Quiet => Kind::Quiet,
                        _ => continue,
                    };
                    let near = !on_the_map(item) && kind != Kind::Quiet;
                    faces.push(Face { t: t.map(|v| ctx.placement.to_world(v.map(f64::from))), kind, near });
                }
            }
            _ => {}
        }
    }

    fn lane_probes(&self, items: &[u32]) -> Vec<(u32, [f64; 2])> {
        let mut out = Vec::new();
        for &index in items {
            let Some(ctx) = self.prefab_context(index as usize) else { continue };
            let count = ctx.prefab.nodes.len();
            let (classes, _) = self.classes.for_prefab(index as usize, ctx.nodes, ctx.origin, count, self.on_node);
            let open = |i: usize| classes[i].is_some();
            for (lane, points) in ctx.sorted.lanes.iter().enumerate() {
                let driven = (0..count).any(|i| {
                    open(i)
                        && ctx.sorted.reach.from[lane][i].is_some()
                        && (0..count).any(|j| i != j && open(j) && ctx.sorted.reach.to[lane][j].is_some())
                });
                if driven {
                    for p in points {
                        let w = ctx.placement.to_world(p.map(f64::from));
                        out.push((index, [w[0], w[2]]));
                    }
                }
            }
        }
        out
    }

    fn painted(&self, index: usize, wanted: ground::Wanted, out: &mut Vec<Quad>) {
        let map = self.map;
        let tables = self.tables;
        let (definitions, paints) = (tables.definitions, &tables.paints);
        let item = &map.items[index];
        match &item.data {
            ItemData::Road { start_node, end_node, length, relief, .. } => {
                let (Some(a), Some(b)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else { return };
                let (Some((section, _)), Some(terrain)) = (self.network.roads.get(&index), map.road_terrain.get(&item.uid)) else { return };
                let length = f64::from(*length);
                for (side, relief, inner, sign) in [
                    (&terrain.right, &relief[0], section.ground_from[0], 1.0),
                    (&terrain.left, &relief[1], section.ground_from[1], -1.0),
                ] {
                    ground::side_quads(definitions, paints, a, b, length, side, relief, inner, sign, wanted, out);
                }
            }
            ItemData::Prefab { .. } => {
                self.visit_edges(index, &mut |side, relief, points, prefab, placed| {
                    ground::edge_quads(definitions, paints, side, relief, points, &prefab.nodes, &|v| placed.to_world(v), wanted, out);
                });
            }
            ItemData::Terrain { start_node, end_node, right, left, relief, research } => {
                let (Some(a), Some(b)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else { return };
                let length = f64::from(research.length);
                ground::side_quads(definitions, paints, a, b, length, right, &relief[0], 0.0, 1.0, wanted, out);
                ground::side_quads(definitions, paints, a, b, length, left, &relief[1], 0.0, -1.0, wanted, out);
            }
            ItemData::BezierPatch { node, control_points, grid } => {
                if let Some(node) = map.nodes.get(node) {
                    ground::patch_quads(paints, node, control_points, grid, wanted, out);
                }
            }
            _ => {}
        }
    }

    fn report_stack_at(&self, items: &[u32], [x, z]: [f64; 2]) {
        let inside = |ring: &[[f64; 3]]| {
            let mut odd = false;
            for i in 0..ring.len() {
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                if (a[2] > z) != (b[2] > z) && x < a[0] + (z - a[2]) / (b[2] - a[2]) * (b[0] - a[0]) {
                    odd = !odd;
                }
            }
            odd
        };
        let span = |ring: &[[f64; 3]]| ring.iter().map(|p| p[1]).fold((f64::MAX, f64::MIN), |(low, high), y| (low.min(y), high.max(y)));
        for &index in items {
            let index = index as usize;
            let item = &self.map.items[index];
            let mut quads = Vec::new();
            self.painted(index, |_| true, &mut quads);
            for quad in quads.iter().filter(|quad| inside(&quad.corners)) {
                let (low, top) = span(&quad.corners);
                eprintln!("AT paint {:?} {low:.2}..{top:.2} of item {:016x}", quad.paint, item.uid);
            }
            if let Some(ctx) = self.prefab_context(index) {
                let path = self.tables.definitions.prefab_models.get(&ctx.key.model).map_or("", String::as_str);
                let ground = ctx.sorted.ground().map(|t| (t, FaceKind::Ground));
                for (t, kind) in ground.chain(ctx.sorted.shown().map(|(t, kind)| (t, *kind))) {
                    let world = t.map(|v| ctx.placement.to_world(v.map(f64::from)));
                    if inside(&world) {
                        let (low, top) = span(&world);
                        eprintln!("AT face {kind:?} {low:.2}..{top:.2} of {path}");
                    }
                }
            }
        }
    }

    fn attach_cover(&self, items: &[u32], block: &mut Block) {
        let paving = block.paving();
        if paving.is_empty() {
            return;
        }
        let mut found = Vec::new();
        for &index in items {
            let index = index as usize;
            let item = &self.map.items[index];
            if !paving.reaches(item.bounds.map(f64::from)) {
                continue;
            }
            self.painted(index, ground::laid_over, &mut found);
            if let Some(ctx) = self.prefab_context(index) {
                for t in ctx.sorted.ground() {
                    let [a, b, c] = t.map(|v| ctx.placement.to_world(v.map(f64::from)));
                    found.push(Quad { corners: [a, b, c, c], paint: Painted::Grass });
                }
            }
            block.over.extend(found.drain(..).filter(|quad| paving.reaches(ring_box(&quad.corners))));
        }
    }

    fn attach_lane_claims(
        &self,
        ctx: &PrefabContext,
        lanes: &[Option<RoadClass>],
        linked: &[bool],
        joined: bool,
        off_the_map: bool,
        tunnel: bool,
        block: &mut Block,
    ) {
        let sorted = ctx.sorted;
        let count = ctx.prefab.nodes.len();
        for (lane, points) in sorted.lanes.iter().enumerate() {
            // 軌道永遠以軌道呈現：鋼軌與枕木不是表面，車道亦離開道床。
            if lanes[lane] == Some(RoadClass::Rail) {
                let line = points.iter().map(|p| ctx.placement.to_world(p.map(f64::from))).collect();
                block.claims.push(Claim { line, class: RoadClass::Rail, near: off_the_map, band: true, tunnel: false });
                continue;
            }
            if !joined {
                continue;
            }
            // 穿過加油站油泵的走向不是道路，不論底下是甚麼。
            if sorted.station_road.is_some() && !linked[lane] {
                continue;
            }
            // 兩條已顯示道路之間，車道底下需要的是道路而不只是表面。
            let under = if linked[lane] && !sorted.is_place { &sorted.on_road[lane] } else { &sorted.surfaced[lane] };
            if under.iter().all(|&on| on) {
                continue;
            }
            let nodes_reached = |list: &[Option<f32>]| list.iter().filter(|d| d.is_some()).count();
            let through = (0..count).any(|i| {
                sorted.reach.from[lane][i].is_some()
                    && (0..count).any(|j| i != j && sorted.reach.to[lane][j].is_some())
            });
            if !through && nodes_reached(&sorted.reach.from[lane]) + nodes_reached(&sorted.reach.to[lane]) > 0 {
                continue;
            }
            let class = lanes[lane].unwrap_or(RoadClass::Local);
            let (near, band) = (off_the_map, linked[lane]);
            let mut stretch: Vec<[f64; 3]> = Vec::new();
            for (i, (p, on)) in points.iter().zip(under).enumerate() {
                if !*on {
                    if stretch.is_empty() && i > 0 {
                        stretch.push(ctx.placement.to_world(points[i - 1].map(f64::from)));
                    }
                    stretch.push(ctx.placement.to_world(p.map(f64::from)));
                } else if !stretch.is_empty() {
                    stretch.push(ctx.placement.to_world(p.map(f64::from)));
                    block.claims.push(Claim { line: std::mem::take(&mut stretch), class, near, band, tunnel });
                }
            }
            if stretch.len() >= 2 {
                block.claims.push(Claim { line: stretch, class, near, band, tunnel });
            }
        }
    }

    fn attach_item(&self, index: usize, block: &mut Block) {
        let item = &self.map.items[index];
        self.painted(index, ground::drawn, &mut block.quads);
        match &item.data {
            ItemData::Road { length, look, .. } => {
                let Some(ctx) = self.road_context(index) else { return };
                let length = f64::from(*length);
                let class = self.tables.definitions.road_looks.get(look).map_or(RoadClass::Local, |look| look.class);
                let Some(table) = self.tables.looks.get(*look) else { return };
                let kind = roads::road_kind(table, class);
                let shape = roads::shape(ctx.start, ctx.end, length, ctx.section, kind, self.tubes, self.tunnels.contains(&index), &|s| {
                    self.network.moved(ctx.place, length, s)
                });
                let stub = self.classes.stub_items.contains(&index) || !on_the_map(item);
                for (kind, ring) in shape.rings {
                    let near = stub && kind != Kind::Quiet;
                    block.add(Shape { kind, near, raw: true, ring });
                }
            }
            ItemData::Prefab { .. } => {
                let Some(ctx) = self.prefab_context(index) else { return };
                let count = ctx.prefab.nodes.len();
                let (classes, far) = self.classes.for_prefab(index, ctx.nodes, ctx.origin, count, self.on_node);
                let lanes = classes_for_lanes(ctx.prefab, &ctx.sorted.reach, &classes);
                let joined = classes.iter().any(Option::is_some);
                let shown_far = |node: usize| far.get(node).copied().unwrap_or(false) || classes[node] == Some(RoadClass::Rail);
                let linked: Vec<bool> = (0..ctx.sorted.lanes.len()).map(|lane| ctx.sorted.is_through(lane, &shown_far)).collect();
                let joins_far = far.iter().any(|&shown| shown);
                let reach = if ctx.sorted.is_place { self.place_reach_steps(ctx.nodes, ctx.origin, ctx.prefab, ctx.sorted) } else { 0 };
                let drawing = self.drawing_for((ctx.key.clone(), classes, far, reach), ctx.sorted, ctx.prefab);
                let off_the_map = !on_the_map(item) || !joins_far;
                let tunnel = self.tunnels.contains(&index);
                for (kind, near, rings) in &drawing.rings {
                    let kind = match *kind {
                        Kind::Road(class) if tunnel => Kind::Tunnel(class),
                        _ if tunnel => continue,
                        other => other,
                    };
                    for ring in rings {
                        let ring: Vec<[f64; 3]> = ring.iter().map(|v| ctx.placement.to_world(v.map(f64::from))).collect();
                        let near = *near || (off_the_map && matches!(kind, Kind::Road(_) | Kind::Tunnel(_) | Kind::Rail));
                        block.add(Shape { kind, near, raw: false, ring });
                    }
                }
                self.attach_lane_claims(&ctx, &lanes, &linked, joined, off_the_map, tunnel, block);
            }
            ItemData::Model { model, node, scale } => {
                let (Some(rings), Some(at)) = (self.model_pools.get(model), self.map.nodes.get(node)) else { return };
                let (q, p, s) = (at.rotation.map(f64::from), at.position.map(f64::from), scale.map(f64::from));
                let mirrored = s[0] * s[1] * s[2] < 0.0;
                for ring in rings {
                    let mut ring: Vec<[f64; 3]> = ring
                        .iter()
                        .map(|v| {
                            let turned = rotate(q, [f64::from(v[0]) * s[0], f64::from(v[1]) * s[1], f64::from(v[2]) * s[2]]);
                            [p[0] + turned[0], p[1] + turned[1], p[2] + turned[2]]
                        })
                        .collect();
                    if mirrored {
                        ring.reverse();
                    }
                    block.add(Shape { kind: Kind::Water, near: false, raw: false, ring });
                }
            }
            _ => {}
        }
    }

    fn visit_edges(&self, index: usize, each: &mut EdgeVisitor) {
        let item = &self.map.items[index];
        let ItemData::Prefab { relief, .. } = &item.data else { return };
        let Some(ctx) = self.prefab_context(index) else { return };
        let Some(data) = self.map.prefab_data.get(&item.uid) else { return };
        let count = ctx.prefab.nodes.len();
        for (own, corner) in data.corners.iter().enumerate().take(count) {
            let world = geometry::prefab_world_node(own, ctx.origin, count);
            let Some(relief) = relief.get(world) else { continue };
            let list = &ctx.prefab.nodes[own].terrain_points;
            let mut points: Vec<[f32; 3]> =
                list.get(ctx.sorted.variant.unwrap_or(0)).or(list.first()).map_or(Vec::new(), |list| list.iter().map(|p| p.0).collect());
            if let Some(fit) = ctx.sorted.fitted[own]
                && points.len() != corner.terrain.grid.cols as usize + 1
                && let Some(ppd) = self.tables.corners.descriptor(self.tables.files, corner.model[0])
                && let Some(own_points) = ppd.nodes.first().and_then(|node| node.terrain_points.first())
            {
                points = own_points.iter().map(|p| fit.place(p.0)).collect();
            }
            each(&corner.terrain, relief, &points, ctx.prefab, &ctx.placement);
        }
    }
}

// ── 對外結果 ──────────────────────────────────────────────

/// 路口車道底下畫了甚麼，逐個放置位置逐點統計（審計圖磚自身輪廓用）。
#[derive(Debug, Default)]
pub struct Audit {
    /// 車道點按「是否場所」與底下所畫種類（`None` 為甚麼都沒有）計數。
    pub counts: BTreeMap<(bool, Option<Kind>), u64>,
    /// 按路口模型計：不在路上的點數與其中一處位置。
    pub off_road: BTreeMap<String, (u64, [f64; 2])>,
    /// 按路口物件計：不在路上的車道點（無底圖、安靜地面）、模型與一處位置。
    pub placements: BTreeMap<usize, (u64, u64, String, [f64; 2])>,
    /// 每個不在路上的車道點：底下是甚麼、在哪裡。
    pub points: Vec<(Option<Kind>, [f64; 2])>,
    /// 指定地圖上一點（x、z），把該處疊壓的一切印到標準錯誤。
    pub looking_at: Option<[f64; 2]>,
}

/// 已寫出的表面統計。
#[derive(Debug, Default)]
pub struct Summary {
    pub tiles: usize,
    pub bytes: u64,
    pub service_areas: usize,
    /// 含服務區地面的圖磚數。
    pub service_tiles: usize,
    /// 以真實高度繪製道路的區塊數及其位元組數。
    pub raised_blocks: usize,
    pub raised_bytes: u64,
    pub prefab_models: usize,
    pub prefab_drawings: usize,
    pub chains: usize,
    pub ease: roads::EaseReport,
}

/// 地圖其餘部分取自表面層的成果。
#[derive(Default)]
pub struct Surfaces {
    pub summary: Summary,
    /// 遠景路網線（地圖其他圖磚的 `road` 圖層）。
    pub road_lines: Vec<Feature>,
    /// 近看的車道虛線（地圖其他圖磚的 `lane_dash` 圖層）。
    pub lane_dashes: Vec<Feature>,
    /// 每個路口的地面：其面 hull 連同高度。
    pub footprints: Vec<Vec<[f32; 3]>>,
    /// 每條已顯示道路的地形起點（中心右、左），以 uid 為鍵。
    pub ground_from: HashMap<u64, [f32; 2]>,
    /// 路口邊緣塗裝的水面，每條邊一組四邊形（x、高度、z）。
    pub edge_water: Vec<Vec<[[f32; 3]; 4]>>,
    /// 服務區的地面。
    pub service: Vec<service::Area>,
    /// 空中的道路，如繪製所得。
    pub decks: raised::Decks,
}

// ── 遠景路網線 ────────────────────────────────────────────

/// 道路的車行道：各道中心離道路中心的橫向距離與其寬度。
fn carriageway_bands(section: &roads::Section) -> Vec<(f64, f64)> {
    let [right, left] = section.outer;
    match section.inner {
        Some([inner_right, inner_left]) => {
            vec![((inner_right + right) / 2.0, right - inner_right), (-(inner_left + left) / 2.0, left - inner_left)]
        }
        None => vec![((right - left) / 2.0, right + left)],
    }
}

/// 一條沿路的線按隧道內外切成的段：每段（起點序號、終點序號、是否在
/// 隧道內），點序號對應 `line` 的點。`width` 是這條線代表的闊度（米），
/// 判管子是否罩著它時用。
fn tunnel_spans(scene: &Scene, line: &[[f64; 3]], width: f32, tunnel_all: bool) -> Vec<(usize, usize, bool)> {
    let steps = line.len().saturating_sub(1);
    let inside = if tunnel_all { vec![true; steps] } else { scene.tubes.steps_inside(line, width) };
    let mut spans = Vec::new();
    let mut start = 0;
    for step in 1..=inside.len() {
        if step == inside.len() || inside[step] != inside[start] {
            spans.push((start, step, inside[start]));
            start = step;
        }
    }
    spans
}

/// 遠景的道路線與近看的車道虛線：每條道路的車行道，隧道內外分段；
/// 虛線在同向車道之間（見 [`dash_offsets`]），與道路線共用同一批
/// 取樣點。軌道只以表面呈現：遊戲地圖略去多數軌道，畫成線只會是碎片。
fn far_road_lines(scene: &Scene, road_indexes: &[usize]) -> (Vec<RoadLine>, Vec<LaneDash>) {
    let map = scene.map;
    let definitions = scene.tables.definitions;
    let per_road = crate::threads::in_order_telling(road_indexes, 64, |&index| {
        let mut lines = Vec::new();
        let mut dashes = Vec::new();
        let (section, _) = &scene.network.roads[&index];
        let ItemData::Road { look, start_node, end_node, length, .. } = &map.items[index].data else { return (lines, dashes) };
        let (Some(a), Some(b), Some(road)) = (map.nodes.get(start_node), map.nodes.get(end_node), definitions.road_looks.get(look)) else {
            return (lines, dashes);
        };
        if road.class == RoadClass::Rail {
            return (lines, dashes);
        }
        let length = f64::from(*length);
        let steps = ((length / LINE_STEP_M).ceil() as usize).clamp(2, 200);
        let stations: Vec<([f64; 3], [f64; 2])> = (0..=steps).map(|i| frame(a, b, length, i as f64 / steps as f64, true)).collect();
        let tunnel_all = scene.tunnels.contains(&index);
        let offset_line = |across: f64| -> Vec<[f64; 3]> {
            stations.iter().map(|(p, n)| [p[0] + n[0] * across, p[1], p[2] + n[1] * across]).collect()
        };
        for (across, width) in carriageway_bands(section) {
            let line = offset_line(across);
            for (start, end, tunnel) in tunnel_spans(scene, &line, width as f32, tunnel_all) {
                let points = line[start..=end].iter().map(|p| [p[0] as f32, p[2] as f32]).collect();
                lines.push(RoadLine { points, class: road.class, width: width as f32, minzoom: road_zoom(road.class), tunnel });
            }
        }
        for across in dash_offsets(road, section.outer) {
            let line = offset_line(f64::from(across));
            // 虛線代表一條車道的闊度，判隧道時以此計。
            for (start, end, tunnel) in tunnel_spans(scene, &line, 4.5, tunnel_all) {
                let points = line[start..=end].iter().map(|p| [p[0] as f32, p[2] as f32]).collect();
                dashes.push(LaneDash { points, class: road.class, tunnel });
            }
        }
        (lines, dashes)
    }, &mut |_| {});
    let mut lines = Vec::new();
    let mut dashes = Vec::new();
    for (part_lines, part_dashes) in per_road {
        lines.extend(part_lines);
        dashes.extend(part_dashes);
    }
    (lines, dashes)
}

/// 遠景的路口線：穿過路口、連接有道路節點的走向。雙向同一線只畫一次：
/// 回程走向與去程接近時略去。
fn far_junction_lines(scene: &Scene, indexes: &[usize]) -> Vec<RoadLine> {
    let map = scene.map;
    let per_junction = crate::threads::in_order_telling(indexes, 1, |&index| {
        let mut lines = Vec::new();
        let Some((nodes, origin, model)) = prefab_item_parts(&map.items[index]) else { return lines };
        let Some(prefab) = scene.prefabs.get(&model) else { return lines };
        let Some(placement) = nodes.first().and_then(|uid| map.nodes.get(uid)).and_then(|at| PrefabPlacement::locate(prefab, origin, at)) else {
            return lines;
        };
        let count = prefab.nodes.len();
        let (classes, _) = scene.classes.for_prefab(index, nodes, origin, count, scene.on_node);
        let road_at = |node: usize| classes[node].is_some_and(|class| class != RoadClass::Rail);
        for from in 0..count {
            for to in 0..count {
                if from == to || !road_at(from) || !road_at(to) {
                    continue;
                }
                let Some(way) = prefab.path(from, to) else { continue };
                if from > to && prefab.path(to, from).is_some_and(|back| ways_close(&back, &way)) {
                    continue;
                }
                let Some(class) = classes[from].max(classes[to]) else { continue };
                let height = |own: usize| f64::from(prefab.nodes[own].height);
                let points = way
                    .iter()
                    .map(|p| {
                        let world = placement.to_world([f64::from(p[0]), (height(from) + height(to)) / 2.0, f64::from(p[1])]);
                        [world[0] as f32, world[2] as f32]
                    })
                    .collect();
                lines.push(RoadLine { tunnel: scene.tunnels.contains(&index), ..RoadLine::junction(points, class) });
            }
        }
        lines
    }, &mut |_| {});
    let mut lines = Vec::new();
    for part in per_junction { lines.extend(part); }
    lines
}

/// 遠景路網線全集與車道虛線：道路線按地圖次序（起點排序保證可重現），
/// 其後路口線；虛線按地圖次序，不入路口（路口內不畫假車道）。
fn build_road_lines(scene: &Scene) -> (Vec<RoadLine>, Vec<LaneDash>) {
    let mut road_indexes: Vec<usize> = scene.network.roads.keys().copied().collect();
    road_indexes.sort_unstable();
    // 道路線按起點排序：同起點者保持地圖次序，輸出可重現。
    let (mut lines, dashes) = far_road_lines(scene, &road_indexes);
    lines.sort_by(|a, b| {
        let key = |line: &RoadLine| line.points.first().map_or((0.0, 0.0), |p| (p[0], p[1]));
        let (ka, kb) = (key(a), key(b));
        ka.0.total_cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
    });
    let mut indexes: Vec<usize> = scene.keys.keys().copied().collect();
    indexes.sort_unstable();
    lines.extend(far_junction_lines(scene, &indexes));
    (lines, dashes)
}

/// 路口兩走向的中點近於此距離視為同一條路，單位米：約一條路寬。
const CLOSE_LINE_DIST: f32 = 12.0;

/// 兩走向是否在一條路寬之內（比中點，見 [`CLOSE_LINE_DIST`]）。
fn ways_close(a: &[[f32; 2]], b: &[[f32; 2]]) -> bool {
    let (Some(x), Some(y)) = (a.get(a.len() / 2), b.get(b.len() / 2)) else { return false };
    (x[0] - y[0]).hypot(x[1] - y[1]) < CLOSE_LINE_DIST
}

/// 道路外觀的表面資料，供需要行駛其上者取用。
pub fn road_looks(files: &GameFiles) -> Looks {
    let materials = Materials::default();
    let rules = Rules::load(files, &materials);
    Looks::load(files, &materials, &rules)
}

/// [`write`] 各階段起點佔整體的比例（依各階段實測耗時訂定）：路口分類、
/// 車道可達與等級、道路切面與路網、隧道、路網線、路口 footprint 與邊緣
/// 水面、區塊與服務區位置；高度；區塊處理；服務區圖磚；架高道路。
mod progress_share {
    pub const SORTED: f32 = 0.003;
    pub const LANES: f32 = 0.193;
    pub const SECTIONS: f32 = 0.195;
    pub const TUNNELS: f32 = 0.204;
    pub const ROAD_LINES: f32 = 0.208;
    pub const FOOTPRINTS: f32 = 0.217;
    pub const HEIGHTS: f32 = 0.222;
    pub const BLOCKS: f32 = 0.343;
    pub const SERVICE: f32 = 0.971;
    pub const RAISED: f32 = 0.977;
}

// ── 寫出表面圖磚 ──────────────────────────────────────────

/// 物件範圍框加邊距後是否與目標範圍相交。
fn overlaps_bounds(bounds: &[f32; 4], item_bounds: &[f32; 4], margin: f32) -> bool {
    item_bounds[0] <= bounds[2] + margin && item_bounds[2] >= bounds[0] - margin && item_bounds[1] <= bounds[3] + margin && item_bounds[3] >= bounds[1] - margin
}

/// 每種（模型、外觀）的分類簽名：並行讀檔與分類，組裝次序不變。
fn junction_signatures(
    map: &Map,
    bounds: [f32; 4],
    definitions: &Definitions,
    files: &GameFiles,
    tables: &LookupTables,
) -> HashMap<(u64, u64), Option<u64>> {
    let mut wanted: Vec<(u64, u64)> = Vec::new();
    for item in &map.items {
        let ItemData::Prefab { model, flags, .. } = &item.data else { continue };
        if !overlaps_bounds(&bounds, &item.bounds, 4000.0) || flags.secret { continue; }
        let look = map.prefab_data.get(&item.uid).map_or(0, |data| data.look);
        wanted.push((*model, look));
    }
    wanted.sort_unstable(); wanted.dedup();
    crate::threads::in_order_telling(&wanted, 1, |&(model, look)| {
        let sorts_as = definitions.prefab_models.get(&model)
            .and_then(|path| files.read(path).ok().flatten())
            .map(|pmd| faces::look_signature(files, &tables.materials, &tables.rules, &pmd, look));
        ((model, look), sorts_as)
    }, &mut |_| {}).into_iter().collect()
}

/// 範圍內路口的鍵與清單：分類相同者視為同一外觀（多數只換貼圖顏色）。
/// 秘密路口只入清單、不給鍵。
fn junction_keys(
    map: &Map,
    bounds: [f32; 4],
    signatures: &HashMap<(u64, u64), Option<u64>>,
) -> (HashMap<usize, ModelKey>, Vec<usize>) {
    let mut keys: HashMap<usize, ModelKey> = HashMap::new();
    let mut near: Vec<usize> = Vec::new();
    let mut looks_alike: HashMap<(u64, u64), u64> = HashMap::new();
    let mut alike: HashMap<(u64, u64), u64> = HashMap::new();
    for (index, item) in map.items.iter().enumerate() {
        let ItemData::Prefab { model, variant, flags, parts, .. } = &item.data else { continue };
        if !overlaps_bounds(&bounds, &item.bounds, 4000.0) {
            continue;
        }
        near.push(index);
        if flags.secret {
            continue;
        }
        let data = map.prefab_data.get(&item.uid);
        let mut corner_models = [[0; 3]; 6];
        if let Some(data) = data {
            for (slot, corner) in corner_models.iter_mut().zip(&data.corners) {
                *slot = corner.model;
            }
        }
        let look = data.map_or(0, |data| data.look);
        let look = *looks_alike.entry((*model, look)).or_insert_with(|| {
            let Some(sorts_as) = signatures.get(&(*model, look)).copied().flatten() else { return look };
            *alike.entry((*model, sorts_as)).or_insert(look)
        });
        keys.insert(index, ModelKey { model: *model, variant: *variant, look, corners: corner_models, parts: parts.clone() });
    }
    (keys, near)
}

/// 載入清單中路口的模型，並行解析、按模型代號彙整。
fn load_prefab_models(
    map: &Map,
    definitions: &Definitions,
    files: &GameFiles,
    near: &[usize],
) -> HashMap<u64, Arc<Prefab>> {
    let mut models: Vec<u64> = near.iter().filter_map(|&i| prefab_item_parts(&map.items[i]).map(|(_, _, m)| m)).collect();
    models.sort_unstable(); models.dedup();
    crate::threads::in_order_telling(&models, 1, |model| {
        definitions.prefab_paths.get(model)
            .and_then(|path| files.read(path).ok().flatten())
            .and_then(|bytes| prefab::parse(&bytes).ok())
            .map(|parsed| (*model, Arc::new(parsed)))
    }, &mut |_| {}).into_iter().flatten().collect()
}

/// 分類全部不重複的鍵：組成相同者只分類一次（single-flight，其餘執行緒
/// 等候共享），進度按完成數回報；被叫停則回傳 `None`。
#[allow(clippy::too_many_arguments)]
fn sort_junctions(
    unique: Vec<ModelKey>,
    prefabs: &HashMap<u64, Arc<Prefab>>,
    definitions: &Definitions,
    files: &GameFiles,
    tables: &LookupTables,
    parking: u64,
    stop: &AtomicBool,
    threads: usize,
    progress: &mut dyn FnMut(f32),
) -> Option<HashMap<ModelKey, Arc<Sorted>>> {
    let total = unique.len().max(1);
    let next = AtomicUsize::new(0);
    let sorted_list: Mutex<Vec<(ModelKey, Arc<Sorted>)>> = Mutex::new(Vec::new());
    let by_pieces: Mutex<HashMap<u128, Arc<std::sync::OnceLock<Arc<Sorted>>>>> = Mutex::new(HashMap::new());
    let working = AtomicUsize::new(threads);
    let sorted_count = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let _leaving = crate::threads::Leaving(&working);
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(key) = unique.get(at) else { break };
                    let _counted = DoneOnDrop(&sorted_count);
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let (Some(prefab), Some(path)) = (prefabs.get(&key.model), definitions.prefab_models.get(&key.model)) else {
                        continue;
                    };
                    let from = SortedFrom::read(prefab, files, &tables.materials, &tables.corners, key, path);
                    let fingerprint = from.fingerprint();
                    let cell = grab(&by_pieces)
                        .entry(fingerprint)
                        .or_insert_with(|| Arc::new(std::sync::OnceLock::new()))
                        .clone();
                    let sorted = cell
                        .get_or_init(|| Arc::new(Sorted::of(prefab, &tables.rules, from, parking)))
                        .clone();
                    grab(&sorted_list).push((key.clone(), sorted));
                }
            });
        }
        while crate::threads::any_working(&working) && next.load(Ordering::Relaxed) < total && !stop.load(Ordering::Relaxed) {
            let sorted = sorted_count.load(Ordering::Relaxed) as f32 / total as f32;
            progress(progress_share::SORTED + (progress_share::LANES - progress_share::SORTED) * sorted);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    Some(sorted_list.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().collect())
}

/// 每節點上有哪些路口：並行收集、按清單次序合併。
fn node_prefab_index(map: &Map, near: &[usize]) -> HashMap<u64, Vec<usize>> {
    let node_lists = crate::threads::in_order_telling(near, 64, |&index| {
        prefab_item_parts(&map.items[index]).map(|(nodes, ..)| nodes.to_vec()).unwrap_or_default()
    }, &mut |_| {});
    let mut on_node: HashMap<u64, Vec<usize>> = HashMap::new();
    for (&index, nodes) in near.iter().zip(&node_lists) {
        for n in nodes {
            on_node.entry(*n).or_default().push(index);
        }
    }
    on_node
}

/// 每節點有哪些道路終點及是否抵達該節點：並行收集、按切面次序合併。
fn road_end_index(map: &Map, sections: &[(usize, roads::Section)]) -> HashMap<u64, Vec<(usize, bool)>> {
    let ends = crate::threads::in_order_telling(sections, 64, |(index, _)| {
        match &map.items[*index].data {
            ItemData::Road { start_node, end_node, .. } => Some((*end_node, *start_node)),
            _ => None,
        }
    }, &mut |_| {});
    let mut road_ends: HashMap<u64, Vec<(usize, bool)>> = HashMap::new();
    for ((index, _), ends) in sections.iter().zip(&ends) {
        if let Some((end_node, start_node)) = ends {
            road_ends.entry(*end_node).or_default().push((*index, true));
            road_ends.entry(*start_node).or_default().push((*index, false));
        }
    }
    road_ends
}

/// 道路在接點處四條邊線與對面（路口面或另一道路切面）的差異，供路網
/// 緩和銜接。
#[allow(clippy::too_many_arguments)]
fn joint_differences(
    map: &Map,
    on_node: &HashMap<u64, Vec<usize>>,
    keys: &HashMap<usize, ModelKey>,
    prefabs: &HashMap<u64, Arc<Prefab>>,
    sorted: &HashMap<ModelKey, Arc<Sorted>>,
    by_index: &HashMap<usize, roads::Section>,
    road_ends: &HashMap<u64, Vec<(usize, bool)>>,
    index: usize,
    section: &roads::Section,
    arrives: bool,
) -> [f64; 4] {
    let ItemData::Road { start_node, end_node, .. } = &map.items[index].data else { return [0.0; 4] };
    let node_uid = if arrives { *end_node } else { *start_node };
    if let Some(list) = on_node.get(&node_uid) {
        for &prefab_index in list {
            let Some((nodes, origin, model)) = prefab_item_parts(&map.items[prefab_index]) else { continue };
            let (Some(key), Some(prefab)) = (keys.get(&prefab_index), prefabs.get(&model)) else { continue };
            let Some(sorted) = sorted.get(key) else { continue };
            let Some(world_at) = nodes.iter().position(|n| *n == node_uid) else { continue };
            let own = geometry::prefab_own_node(world_at, origin, prefab.nodes.len());
            let Some(node) = prefab.nodes.get(own) else { continue };
            let road = &sorted.road_faces;
            let (position, height, direction) = (node.position, node.height, node.direction);
            let [outer_right, outer_left] = section.outer;
            let side = |sign: f32, outer: f64| -> f64 {
                road.edge(position, height, direction, sign, 0.0, outer as f32).map_or(0.0, |edge| f64::from(edge) - outer)
            };
            let median = |sign: f32, own: Option<f64>, outer: f64| -> f64 {
                let Some(own) = own else { return 0.0 };
                road.inner_edge(position, height, direction, sign, ((own + outer) / 2.0) as f32).map_or(0.0, |edge| f64::from(edge) - own)
            };
            let (right_sign, left_sign) = if arrives { (1.0, -1.0) } else { (-1.0, 1.0) };
            return [
                side(right_sign, outer_right),
                side(left_sign, outer_left),
                median(right_sign, section.inner.map(|i| i[0]), outer_right),
                median(left_sign, section.inner.map(|i| i[1]), outer_left),
            ];
        }
        return [0.0; 4];
    }
    match road_ends.get(&node_uid).map(Vec::as_slice) {
        Some([one, other]) => {
            let (own, there) = if one.0 == index && one.1 == arrives { (*one, *other) } else { (*other, *one) };
            by_index.get(&there.0).map_or([0.0; 4], |section_there| roads::halfway(section, own.1, section_there, there.1))
        }
        _ => [0.0; 4],
    }
}

/// 隧道管體幾何：逐曲線並行計算、按地圖次序加入，集合與串行版相同。
fn tunnel_tubes(map: &Map, definitions: &Definitions) -> Tubes {
    let curve_jobs: Vec<usize> = (0..map.items.len()).collect();
    let tube_work = crate::threads::in_order_telling(&curve_jobs, 64, |&index| {
        let item = &map.items[index];
        if let ItemData::Curve { model, start_node, end_node, length, .. } = &item.data
            && definitions.tunnel_curves.contains(model)
            && let (Some(a), Some(b)) = (map.nodes.get(start_node), map.nodes.get(end_node))
        {
            let steps = ((f64::from(*length) / LINE_STEP_M).ceil() as usize).clamp(2, 200);
            let points: Vec<([f64; 3], [f64; 2])> = (0..=steps).map(|i| frame(a, b, f64::from(*length), i as f64 / steps as f64, false)).collect();
            let line: Vec<[f32; 2]> = points.iter().map(|(p, _)| [p[0] as f32, p[2] as f32]).collect();
            let heights: Vec<f32> = points.iter().map(|(p, _)| p[1] as f32).collect();
            Some((line, heights))
        } else { None }
    }, &mut |_| {});
    let mut tubes = Tubes::default();
    for tube in tube_work.into_iter().flatten() {
        tubes.add(&tube.0, &tube.1);
    }
    tubes
}

/// 路口的 footprint 與邊緣水面：按地圖次序逐路口並行、依序合併，
/// 輸出可重現。
fn junction_footprints(scene: &Scene) -> (Vec<Vec<[f32; 3]>>, Vec<Vec<[[f32; 3]; 4]>>) {
    let map = scene.map;
    let definitions = scene.tables.definitions;
    let mut junctions: Vec<(usize, &ModelKey)> = scene.keys.iter().map(|(&index, key)| (index, key)).collect();
    junctions.sort_unstable_by_key(|&(index, _)| index);
    let junction_work = crate::threads::in_order_telling(&junctions, 1, |&(index, key)| {
        let mut prints: Vec<Vec<[f32; 3]>> = Vec::new();
        let mut waters: Vec<Vec<[[f32; 3]; 4]>> = Vec::new();
        if let (Some(sorted), Some(prefab)) = (scene.sorted.get(key), scene.prefabs.get(&key.model)) {
            if let Some((nodes, origin, _)) = prefab_item_parts(&map.items[index]) {
                if let Some(placement) = nodes.first().and_then(|uid| map.nodes.get(uid)).and_then(|at| PrefabPlacement::locate(prefab, origin, at)) {
                    prints.push(sorted.hull.iter().map(|v| placement.to_world(v.map(f64::from)).map(|c| c as f32)).collect());
                }
            }
        }
        scene.visit_edges(index, &mut |side, relief, points, prefab, placement| {
            let mut water = Vec::new();
            ground::edge_ground(definitions, &scene.tables.paints, side, relief, points, &prefab.nodes, &|v| placement.to_world(v), &mut |quad, is_water| {
                let corners = quad.map(|c| c.map(|v| v as f32));
                if is_water { water.push(corners); } else { prints.push(corners.to_vec()); }
            });
            if !water.is_empty() { waters.push(water); }
        });
        (prints, waters)
    }, &mut |_| {});
    let mut footprints = Vec::with_capacity(scene.keys.len());
    let mut edge_water = Vec::new();
    for (prints, waters) in junction_work { footprints.extend(prints); edge_water.extend(waters); }
    (footprints, edge_water)
}

/// 物件屬於哪些區塊：並行判定、按物件次序合併，每塊清單與串行版相同。
fn block_membership(map: &Map, bounds: [f32; 4], pools: &HashMap<u64, Vec<Own3>>) -> BTreeMap<(u32, u32), Vec<u32>> {
    let item_jobs: Vec<usize> = (0..map.items.len()).collect();
    let membership = crate::threads::in_order_telling(&item_jobs, 64, |&index| {
        let item = &map.items[index];
        let drawn = match &item.data {
            ItemData::Road { .. } | ItemData::Prefab { .. } | ItemData::Terrain { .. } | ItemData::BezierPatch { .. } => true,
            ItemData::Model { model, .. } => pools.contains_key(model),
            _ => false,
        };
        if !drawn || !overlaps_bounds(&bounds, &item.bounds, 0.0) {
            return Vec::new();
        }
        if matches!(&item.data, ItemData::Road { flags, .. } | ItemData::Prefab { flags, .. } if flags.secret) {
            return Vec::new();
        }
        let [x0, y0] = tile::tile_of(item.bounds[0] as f64 - tile::REACH, item.bounds[1] as f64 - tile::REACH, BLOCK_ZOOM);
        let [x1, y1] = tile::tile_of(item.bounds[2] as f64 + tile::REACH, item.bounds[3] as f64 + tile::REACH, BLOCK_ZOOM);
        let mut tiles = Vec::new();
        for x in x0..=x1 {
            for y in y0..=y1 {
                tiles.push((x, y));
            }
        }
        tiles
    }, &mut |_| {});
    let mut blocks: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
    for (index, tiles) in membership.iter().enumerate() {
        for tile in tiles {
            blocks.entry(*tile).or_default().push(index as u32);
        }
    }
    blocks
}

/// 服務區位置彙整：每處等候哪些區塊的鋪面（與高度階段並行運行）。
fn gather_service_places(
    map: &Map,
    near: &[usize],
    keys: &HashMap<usize, ModelKey>,
    prefabs: &HashMap<u64, Arc<Prefab>>,
    parking: u64,
    tiles: &HashSet<(u32, u32)>,
) -> (HashMap<(u32, u32), Vec<u32>>, Vec<Mutex<ServiceGathering>>) {
    let mut places_in: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
    let mut gathering = Vec::new();
    for points in service::places(&collect_service_points(map, near, keys, prefabs, parking)) {
        let reach = service::reach_of(&points);
        let [tx0, ty0] = tile::tile_of(reach[0], reach[1], BLOCK_ZOOM);
        let [tx1, ty1] = tile::tile_of(reach[2], reach[3], BLOCK_ZOOM);
        let mut left = 0;
        for tile in (tx0..=tx1).flat_map(|x| (ty0..=ty1).map(move |y| (x, y))) {
            if tiles.contains(&tile) {
                places_in.entry(tile).or_default().push(gathering.len() as u32);
                left += 1;
            }
        }
        gathering.push(Mutex::new(ServiceGathering { bounds: reach, points, remaining: left, collected: Vec::new() }));
    }
    (places_in, gathering)
}

/// 把一個區塊的審計探測結果記入總表。
fn record_audit(audit: &Mutex<Audit>, scene: &Scene, definitions: &Definitions, found: Vec<(u32, [f64; 2], Option<Kind>)>) {
    let mut audit = grab(audit);
    for (what, at, kind) in found {
        let index = what as usize;
        let place = scene.sorted.get(&scene.keys[&index]).is_some_and(|sorted| sorted.is_place);
        *audit.counts.entry((place, kind)).or_default() += 1;
        if !matches!(kind, Some(Kind::Road(_) | Kind::Tunnel(_) | Kind::Rail)) {
            audit.points.push((kind, at));
            let path = definitions.prefab_models.get(&scene.keys[&index].model).cloned().unwrap_or_default();
            let entry = audit.off_road.entry(path.clone()).or_insert((0, at));
            entry.0 += 1;
            let placement = audit.placements.entry(index).or_insert((0, 0, path, at));
            if kind.is_none() {
                placement.0 += 1;
            } else {
                placement.1 += 1;
            }
        }
    }
}

/// 把 `map` 在 `bounds` 內的表面寫成 `dir` 下的圖磚：`{z}/{x}/{y}.pbf`。
/// `progress` 回報進度 0 至 1（見 [`progress_share`]）。`stop` 置位後
/// 停止並回傳空結果。
#[allow(clippy::too_many_arguments)]
pub fn write(
    files: &GameFiles,
    definitions: &Definitions,
    map: &Map,
    bounds: [f32; 4],
    dir: &Path,
    stop: &AtomicBool,
    audit: Option<&Mutex<Audit>>,
    progress: &mut dyn FnMut(f32),
) -> std::io::Result<Surfaces> {
    crate::phases::mark("surfaces: tables");
    let materials = Materials::default();
    let rules = Rules::load(files, &materials);
    let paints = Paints::load(files, &materials);
    let looks = Looks::load(files, &materials, &rules);
    let corners = CornerModels::load(files);
    let pool_jobs: Vec<(u64, _)> = definitions.water_models.iter().map(|(m, path)| (*m, path.clone())).collect();
    let pools: HashMap<u64, Vec<Own3>> = crate::threads::in_order_telling(&pool_jobs, 1, |(model, path)| {
        (*model, water::model_water(files, &materials, path))
    }, &mut |_| {}).into_iter().collect();
    let tables = LookupTables { files, definitions, materials, rules, paints, looks, corners };
    let threads = crate::threads::for_a_build();
    crate::phases::mark("surfaces: junction keys");
    // 簽名並行計算（讀檔加分類），組裝仍按地圖次序，結果與串行版相同。
    let signatures = junction_signatures(map, bounds, definitions, files, &tables);
    let (keys, near) = junction_keys(map, bounds, &signatures);
    crate::phases::mark("surfaces: junction prefabs");
    let prefabs = load_prefab_models(map, definitions, files, &near);
    crate::phases::mark("surfaces: junctions sorted");
    progress(progress_share::SORTED);
    let parking = string_to_token(PARKING_ACTION).unwrap_or(0);
    let mut unique: Vec<ModelKey> = keys.values().cloned().collect();
    unique.sort_unstable();
    unique.dedup();
    let Some(sorted) = sort_junctions(unique, &prefabs, definitions, files, &tables, parking, stop, threads, progress) else {
        return Ok(Surfaces::default());
    };
    progress(progress_share::LANES);
    crate::phases::mark("surfaces: lane reach, classes");
    let prefab_list: Vec<(u64, Arc<Prefab>)> = prefabs.iter().map(|(m, p)| (*m, p.clone())).collect();
    let reaches: HashMap<u64, sort::LaneReach> = crate::threads::in_order_telling(&prefab_list, 1, |(model, prefab)| (*model, sort::lane_reach(prefab)), &mut |_| {}).into_iter().collect();
    let classes = ClassIndex::new(map, definitions, &prefabs, &reaches, &near);
    let on_node = node_prefab_index(map, &near);
    let on_prefab: HashSet<u64> = on_node.keys().copied().collect();
    crate::phases::mark("surfaces: road sections, network");
    progress(progress_share::SECTIONS);
    let sections = roads::road_sections(map, definitions, &tables.looks);
    let by_index: HashMap<usize, roads::Section> = sections.iter().cloned().collect();
    let road_ends = road_end_index(map, &sections);
    let joint = |index: usize, section: &roads::Section, arrives: bool| -> [f64; 4] {
        joint_differences(map, &on_node, &keys, &prefabs, &sorted, &by_index, &road_ends, index, section, arrives)
    };
    let ground_from: HashMap<u64, [f32; 2]> = sections
        .iter()
        .map(|(index, section)| (map.items[*index].uid, section.ground_from.map(|from| from as f32)))
        .collect();
    let network = Network::new(&map.items, sections, &on_prefab, &joint);
    crate::phases::mark("surfaces: tunnels");
    progress(progress_share::TUNNELS);
    let tubes = tunnel_tubes(map, definitions);
    let mut tunnels = find_tunnel_roads(map, definitions);
    tunnels.extend(find_tunnel_prefabs(map, &prefabs, &sorted, &keys, &tubes, &tunnels, &road_ends));
    let scene = Scene {
        map,
        tables: &tables,
        prefabs: &prefabs,
        sorted: &sorted,
        keys: &keys,
        classes: &classes,
        network: &network,
        on_node: &on_node,
        tubes: &tubes,
        tunnels: &tunnels,
        road_ends: &road_ends,
        drawing_cache: Mutex::new(HashMap::new()),
        model_pools: &pools,
    };
    crate::phases::mark("surfaces: road lines");
    progress(progress_share::ROAD_LINES);
    let (road_line_set, lane_dash_set) = build_road_lines(&scene);
    let road_lines = road_features(road_line_set);
    let lane_dashes = lane_dash_features(lane_dash_set);
    crate::phases::mark("surfaces: footprints, edge water");
    progress(progress_share::FOOTPRINTS);
    let (footprints, edge_water) = junction_footprints(&scene);
    crate::phases::mark("surfaces: blocks");
    let blocks = block_membership(map, bounds, &pools);
    let service_areas: Mutex<Vec<(u32, service::Area)>> = Mutex::new(Vec::new());
    let mut blocks: Vec<((u32, u32), Vec<u32>)> = blocks.into_iter().collect();
    blocks.sort_unstable_by_key(|(_, items)| std::cmp::Reverse(items.len()));
    crate::phases::mark("surfaces: heights + service places");
    progress(progress_share::HEIGHTS);
    let tiles: std::collections::HashSet<(u32, u32)> = blocks.iter().map(|(tile, _)| *tile).collect();
    // 服務區彙整（單執行緒）與並行的高度階段重疊運行，階段邊界不閒置。
    let (heights, places_in, gathering) = std::thread::scope(|scope| {
        let service = scope.spawn(|| gather_service_places(map, &near, &keys, &prefabs, parking, &tiles));
        let heights = raised::heights(&scene, &blocks, threads, stop, &mut |done| {
            progress(progress_share::HEIGHTS + (progress_share::BLOCKS - progress_share::HEIGHTS) * done)
        });
        let (places_in, gathering) = service.join().expect("service places");
        (heights, places_in, gathering)
    });
    crate::phases::mark("surfaces: block pass");
    let looking_at = audit.and_then(|audit| grab(audit).looking_at);
    let total = blocks.len().max(1);
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let all_items = blocks.iter().map(|(_, items)| items.len()).sum::<usize>().max(1);
    let items_done = AtomicUsize::new(0);
    let budget = Budget::of(&blocks);
    let summary = Mutex::new(Summary::default());
    let failure: Mutex<Option<std::io::Error>> = Mutex::new(None);
    let working = AtomicUsize::new(threads);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let _leaving = crate::threads::Leaving(&working);
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some((tile, items)) = blocks.get(at) else { break };
                    // 先按次序取額度（其後區塊等它），再檢查停止或先前錯誤。
                    let _room = budget.take(at, items.len(), stop);
                    if stop.load(Ordering::Relaxed) || grab(&failure).is_some() {
                        break;
                    }
                    if let Some(at) = looking_at {
                        scene.report_stack_at(items, at);
                    }
                    let mut block = Block::new(*tile, BLOCK_ZOOM);
                    let mut spans = Vec::with_capacity(items.len());
                    for &index in items {
                        let from = block.shape_count();
                        scene.attach_item(index as usize, &mut block);
                        if heights.raised.contains(&index) {
                            block.raised_shapes.extend(from as u32..block.shape_count() as u32);
                        }
                        spans.push(from..block.shape_count());
                    }
                    scene.attach_cover(items, &mut block);
                    scene.attach_levels(items, &heights.raised, &mut block);
                    let paving_left = block.uncover();
                    if let Some(places) = places_in.get(tile) {
                        let bounds = |index: usize| match &map.items[index].data {
                            ItemData::Road { .. } => true,
                            ItemData::Prefab { .. } => keys.get(&index).and_then(|key| sorted.get(key)).is_some_and(|sorted| !sorted.is_place),
                            _ => false,
                        };
                        let roads: Vec<(u32, Vec<service::Piece>)> = items
                            .iter()
                            .zip(&spans)
                            .filter(|(index, _)| bounds(**index as usize))
                            .map(|(index, span)| (*index, block.road_surface(span.clone())))
                            .filter(|(_, pieces)| !pieces.is_empty())
                            .collect();
                        spans.extend(paving_left);
                        let paving = PavingSnapshot::new(block.quiet_pieces(&spans), roads, tile::tile_box(tile.0, tile.1, BLOCK_ZOOM));
                        for &which in places {
                            let mut place = grab(&gathering[which as usize]);
                            let ServiceGathering { bounds: reach, points, remaining: left, collected: found } = &mut *place;
                            found.push(paving.within_bounds(*reach));
                            *left -= 1;
                            if *left == 0 {
                                let (points, found) = (std::mem::take(points), std::mem::take(found));
                                drop(place);
                                let (rings, roads) = service::ground(&points, &found);
                                drop(found);
                                if !rings.is_empty() {
                                    grab(&service_areas).push((which, service::Area { points, rings, roads }));
                                }
                            }
                        }
                    }
                    let mut found: Vec<(u32, [f64; 2], Option<Kind>)> = Vec::new();
                    if audit.is_some() {
                        block.probes = Some(scene.lane_probes(items));
                    }
                    let written = block.write(dir, &mut |what, at, kind| found.push((what, at, kind)));
                    if let Some(audit) = audit {
                        record_audit(audit, &scene, definitions, found);
                    }
                    match written {
                        Ok((tiles, bytes)) => {
                            let mut summary = grab(&summary);
                            summary.tiles += tiles;
                            summary.bytes += bytes;
                        }
                        Err(error) => {
                            grab(&failure).get_or_insert(error);
                        }
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                    items_done.fetch_add(items.len(), Ordering::Relaxed);
                }
            });
        }
        while crate::threads::any_working(&working) && done.load(Ordering::Relaxed) < total && !stop.load(Ordering::Relaxed) {
            let drawn = items_done.load(Ordering::Relaxed) as f32 / all_items as f32;
            progress(progress_share::BLOCKS + (progress_share::SERVICE - progress_share::BLOCKS) * drawn);
            std::thread::sleep(std::time::Duration::from_millis(200));
            if grab(&failure).is_some() {
                break;
            }
        }
    });
    if let Some(error) = failure.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(error);
    }
    let mut summary = summary.into_inner().unwrap_or_else(|e| e.into_inner());
    summary.prefab_models = sorted.len();
    summary.prefab_drawings = grab(&scene.drawing_cache).len();
    summary.chains = network.chains.len();
    summary.ease = network.report();
    let mut service = service_areas.into_inner().unwrap_or_else(|e| e.into_inner());
    service.sort_unstable_by_key(|&(place, _)| place);
    let service: Vec<service::Area> = service.into_iter().map(|(_, area)| area).collect();
    let mut decks = raised::Decks::default();
    if !stop.load(Ordering::Relaxed) {
        let rings: Vec<&GroundRing> = service.iter().flat_map(|area| &area.rings).collect();
        crate::phases::mark("surfaces: service tiles");
        progress(progress_share::SERVICE);
        let (tiles, bytes) = tile::add_service(dir, &rings)?;
        summary.service_areas = service.len();
        summary.service_tiles = tiles;
        summary.bytes += bytes;
        crate::phases::mark("surfaces: raised roads");
        let (blocks, bytes, in_the_air) = raised::write(&scene, &heights, &blocks, dir, threads, stop, &mut |done| {
            progress(progress_share::RAISED + (1.0 - progress_share::RAISED) * done)
        })?;
        decks = in_the_air;
        summary.raised_blocks = blocks;
        summary.raised_bytes = bytes;
        summary.bytes += bytes;
    }
    progress(1.0);
    Ok(Surfaces { summary, road_lines, lane_dashes, footprints, ground_from, edge_water, service, decks })
}

/// 塗裝地面四邊形是否在 `p` 的 `reach` 距離內，且高度相近。
pub(crate) fn quad_near(quad: &Quad, p: &[f64; 3], reach: f64) -> bool {
    let [x0, z0, x1, z1] = ring_box(&quad.corners);
    let (y0, y1) = quad.corners.iter().fold((f64::MAX, f64::MIN), |b, c| (b.0.min(c[1]), b.1.max(c[1])));
    p[0] >= x0 - reach && p[0] <= x1 + reach && p[2] >= z0 - reach && p[2] <= z1 + reach && p[1] >= y0 - ON_GROUND_TOL && p[1] <= y1 + ON_GROUND_TOL
}

/// 一圈點的範圍框（最小 x、最小 z、最大 x、最大 z）。
pub(crate) fn ring_box(ring: &[[f64; 3]]) -> [f64; 4] {
    ring.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |acc, p| {
        [acc[0].min(p[0]), acc[1].min(p[2]), acc[2].max(p[0]), acc[3].max(p[2])]
    })
}

// ── 測試 ──────────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cells_things_come_in_the_order_added() {
        let cells = Cells::new(vec![((1, 0), 7), ((0, 0), 3), ((1, 0), 2), ((0, 0), 9), ((1, 0), 5)]);
        assert_eq!(cells.at((1, 0)), &[7, 2, 5]);
        assert_eq!(cells.at((0, 0)), &[3, 9]);
        assert!(cells.at((4, 4)).is_empty());
    }

    #[test]
    fn the_budget_holds_back_blocks_past_the_largest() {
        let _turn = crate::threads::tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let (most, ran) = blocks_at_once();
        assert!(most <= 10, "at most the largest block's items at once");
        assert!(ran, "every block ran");
    }

    #[test]
    fn with_room_the_budget_lets_every_block_run_at_once() {
        let _turn = crate::threads::tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let _effort = crate::threads::Effort::full(std::sync::Arc::new(|| true));
        let (most, ran) = blocks_at_once();
        assert_eq!(most, 30, "every block's items at once");
        assert!(ran, "every block ran");
    }

    fn blocks_at_once() -> (usize, bool) {
        let blocks: Vec<((u32, u32), Vec<u32>)> = [10, 4, 4, 3, 9].iter().map(|&n| ((0, 0), vec![0; n])).collect();
        let budget = Budget::of(&blocks);
        let stop = AtomicBool::new(false);
        let (most, now, started) = (AtomicUsize::new(0), AtomicUsize::new(0), std::sync::Barrier::new(blocks.len()));
        std::thread::scope(|scope| {
            for (turn, (_, items)) in blocks.iter().enumerate() {
                let (budget, stop, most, now, started) = (&budget, &stop, &most, &now, &started);
                scope.spawn(move || {
                    started.wait();
                    let _room = budget.take(turn, items.len(), stop);
                    let held = now.fetch_add(items.len(), Ordering::SeqCst) + items.len();
                    most.fetch_max(held, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    now.fetch_sub(items.len(), Ordering::SeqCst);
                });
            }
        });
        (most.load(Ordering::SeqCst), now.load(Ordering::SeqCst) == 0 && budget.state.lock().unwrap().0 == 0)
    }

    #[test]
    fn blocks_take_their_room_in_their_turn() {
        let _turn = crate::threads::tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let sizes = [6, 10, 2, 2, 2];
        let blocks: Vec<((u32, u32), Vec<u32>)> = sizes.iter().map(|&n| ((0, 0), vec![0; n])).collect();
        let budget = Budget::of(&blocks);
        let stop = AtomicBool::new(false);
        let started: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for turn in (0..blocks.len()).rev() {
                let (budget, stop, started, items) = (&budget, &stop, &started, blocks[turn].1.len());
                scope.spawn(move || {
                    let _room = budget.take(turn, items, stop);
                    started.lock().unwrap().push(turn);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                });
            }
        });
        let started = started.into_inner().unwrap();
        assert_eq!(started[..2], [0, 1], "{started:?}");
        let mut rest = started[2..].to_vec();
        rest.sort_unstable();
        assert_eq!(rest, [2, 3, 4]);
    }

    #[test]
    fn stopped_every_turn_is_taken_at_once() {
        let blocks: Vec<((u32, u32), Vec<u32>)> = [10, 10, 10].iter().map(|&n| ((0, 0), vec![0; n])).collect();
        let budget = Budget::of(&blocks);
        let stop = AtomicBool::new(true);
        let held: Vec<Taken> = (0..3).map(|turn| budget.take(turn, 10, &stop)).collect();
        assert_eq!(*budget.state.lock().unwrap(), (30, 3));
        drop(held);
        assert_eq!(budget.state.lock().unwrap().0, 0);
    }

    #[test]
    fn rotate_identity_and_quarter_turn() {
        assert_eq!(rotate([1.0, 0.0, 0.0, 0.0], [3.0, -2.0, 5.0]), [3.0, -2.0, 5.0]);
        let yaw = std::f64::consts::FRAC_PI_4;
        let turned = rotate([yaw.cos(), 0.0, yaw.sin(), 0.0], [0.0, 0.0, -1.0]);
        assert!((turned[0] + 1.0).abs() < 1e-12 && turned[1].abs() < 1e-12 && turned[2].abs() < 1e-12);
        let facing = quat_facing([0.0, 0.0, -1.0]);
        assert!((facing[0] - 1.0).abs() < 1e-12 && facing[1].abs() < 1e-12 && facing[2].abs() < 1e-12 && facing[3].abs() < 1e-12);
    }

    #[test]
    fn hermite_basis_endpoints() {
        assert_eq!(hermite_basis(0.0), (1.0, 0.0, 0.0, 0.0));
        assert_eq!(hermite_basis(1.0), (0.0, 0.0, 1.0, 0.0));
        assert_eq!(unit2([3.0, 4.0]), [0.6, 0.8]);
        assert_eq!(unit2([0.0, 0.0]), [0.0, 0.0]);
    }

    #[test]
    fn boxes_and_rings() {
        let ring: GroundRing = vec![[1.0, 9.0, 2.0], [-3.0, 0.0, 5.0], [4.0, 1.0, -1.0]];
        assert_eq!(ring_box(&ring), [-3.0, -1.0, 4.0, 5.0]);
        assert_eq!(rings_box([ring].iter()), [-3.0, -1.0, 4.0, 5.0]);
        assert!(boxes_meet(&[0.0, 0.0, 1.0, 1.0], &[1.0, 1.0, 2.0, 2.0]));
        assert!(!boxes_meet(&[0.0, 0.0, 1.0, 1.0], &[1.5, 0.0, 2.0, 2.0]));
        assert!(Cells::new(Vec::new()).at((0, 0)).is_empty());
    }

    #[test]
    fn quad_near_boundaries() {
        let quad = Quad { corners: [[0.0, 10.0, 0.0], [2.0, 10.0, 0.0], [2.0, 12.0, 2.0], [0.0, 12.0, 2.0]], paint: Painted::Grass };
        assert!(quad_near(&quad, &[1.0, 11.0, 1.0], 0.0));
        assert!(quad_near(&quad, &[2.5, 13.0, 1.0], 0.5));
        assert!(!quad_near(&quad, &[2.6, 11.0, 1.0], 0.5));
        assert!(!quad_near(&quad, &[1.0, 13.5, 1.0], 0.5));
    }

    #[test]
    fn ways_close_and_bands() {
        assert!(!ways_close(&[], &[[0.0, 0.0]]));
        assert!(ways_close(&[[0.0, 0.0], [5.0, 0.0], [9.0, 0.0]], &[[0.0, 3.0], [5.0, 3.0], [9.0, 3.0]]));
        assert!(!ways_close(&[[5.0, 0.0]], &[[5.0, 20.0]]));
        let divided = roads::Section { outer: [10.0, 8.0], inner: Some([2.0, 4.0]), strips: Vec::new(), ground_from: [0.0, 0.0] };
        assert_eq!(carriageway_bands(&divided), vec![(6.0, 8.0), (-6.0, 4.0)]);
        let plain = roads::Section { outer: [7.0, 5.0], inner: None, strips: Vec::new(), ground_from: [0.0, 0.0] };
        assert_eq!(carriageway_bands(&plain), vec![(1.0, 12.0)]);
    }

    #[test]
    fn union_find_and_kind_and_shares() {
        let mut parent: HashMap<u64, u64> = HashMap::new();
        union_nodes(&mut parent, 1, 2);
        union_nodes(&mut parent, 2, 3);
        assert_eq!(root(&mut parent, 1), root(&mut parent, 3));
        assert_ne!(root(&mut parent, 9), root(&mut parent, 1));
        assert_eq!(Kind::from_class(RoadClass::Rail), Kind::Rail);
        assert_eq!(Kind::from_class(RoadClass::Local), Kind::Road(RoadClass::Local));
        let shares = [
            progress_share::SORTED, progress_share::LANES, progress_share::SECTIONS, progress_share::TUNNELS,
            progress_share::ROAD_LINES, progress_share::FOOTPRINTS, progress_share::HEIGHTS, progress_share::BLOCKS,
            progress_share::SERVICE, progress_share::RAISED,
        ];
        assert!(shares.windows(2).all(|pair| pair[0] < pair[1]));
        let counter = AtomicUsize::new(0);
        drop(DoneOnDrop(&counter));
        assert_eq!(counter.load(Ordering::Relaxed), 1);
    }
}
