//! 升起道路：平面地圖之上，另行輸出真正懸空的路段。
//!
//! 地圖磚本身是平的，但立交與橋樑在遊戲裏離地。本模組負責挑出這類路段，
//! 算出每個節點應「站」在哪個高度，再按檔案磚寫出三角形，供駕駛室介面
//! 在平面地圖之上疊畫；其餘道路（包括依山勢起伏的）一律留在平面層。
//!
//! 判定原則分兩類：
//! - 跨越：道路在另一條道路上方通過，淨空不超過 [`MAX_CROSSING_CLEAR_M`]
//!   時，升起高度就是該淨空。
//! - 橋樑：兩側都沒有貼近的地面、下方有足夠淨空且確有東西在下面。
//!   平面地圖容不下山谷的真實深度，故橋面高度以兩端連線（弦）為基準：
//!   水平橋保持水平，拱橋按拱高，斜橋按其高出弦線的程度。水面在地圖上
//!   是畫得出來的，所以跨水橋改以水面為基準，匝道再把高度帶回陸地。
//!
//! 由懸空處向外，繪製高度隨道路本身下降；道路降得太慢時，至少以
//! [`MIN_FALL_GRADE`] 的坡度落回地面。隧道口同樣在地面，進洞的路以
//! 同一規則被壓低。除此之外沒有東西升起。
//!
//! 橋樑模型隨其道路一同下降；任何物件都不高於其上方道路的繪製高度
//! （見 [`Decks`]），橋柱因此必在橋面之下。
//!
//! 輸出以 [`FILE_ZOOM`] 的磚為單位，一磚一檔，gzip 壓縮、小端序：
//! 頂點總數（u32）、高度基準（f32）、各繪製高度帶的累積終點
//! （[`DRAW_BANDS`] 個 u32），其後是逐個三角形（每三角形三頂點），
//! 由低至高排列。跨檔按高度帶逐帶繪製，較高的面自然蓋住較低的，
//! 且不寫深度，之後畫的平面地圖不會被切掉。每頂點 10 字節：磚內位置
//! （容許越界 [`TILE_OVERHANG`]，u16×2）、繪製高度（厘米，u16）、
//! 遊戲高度（相對基準的分米，i16；側面頂點改存外向方向，i8×2）、
//! 類別碼（u8）與旗標（u8）。
//!
//! 平面地圖仍保留這些道路的地面副本；駕駛室載入本模組檔案後，
//! 按檔案歸屬把平面副本移除，避免重複繪製。壓在升起道路之下的東西
//! 不屬於它，照舊保留。跨水路段另以旗標標記（地面算好後才知道水面
//! 位置，見 [`mark_water`]），讓駕駛室把水面補畫回道路邊緣之外。

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::ground::Painted;
use super::levels::{self, Face, FaceIndex};
use super::{BLOCK_ZOOM, Kind, Scene, on_the_map, rotate, tile};
use crate::buildings::Building;
use crate::geometry::Point;
use crate::sea::contains;
use crate::sector::ItemData;
use crate::world::RoadClass;

/// 升起道路檔案所在的資料夾名（位於地表輸出目錄之下）。
pub const FOLDER: &str = "raised";
/// 輸出檔案的磚 zoom：每磚約兩公里見方。
pub(super) const FILE_ZOOM: u8 = 14;
/// 升起路段切面的步距（米）：頂面精度為主，最陡匝道誤差約 0.2 米。
/// （判斷誰壓誰時用更短的步距，見 `super::roads::FACE_STEP`。）
const FACE_PITCH_M: f64 = 8.0;
/// 繪製高度離開懸空處時的最陡……不，是最緩下降坡度：遊戲自身匝道
/// 最陡一級（8% 起；歐洲地圖離開懸空處的路段中約 6/485 公里屬此級）。
const MIN_FALL_GRADE: f32 = 0.08;
/// 探測路旁地面時越出路基邊緣的距離（米）：要越過遊戲在部分橋邊
/// 留下的地形碎條（0.2–1.6 米），又不可遠到探進岸坡。
const BANK_PROBE_M: f64 = 3.0;
/// 探測路旁水面時越出的距離（米）：要越過遊戲在橋邊以獨立地形
/// 鋪設的行人道（金門大橋一例達路心外 17 米）。
const WATER_PROBE_M: f64 = 20.0;
/// 跨越淨空的上限（米）：遊戲最高的立交（鳳凰城 Stack）約 23 米；
/// 再高便是高架跨谷或跨越深埋的路，屬橋樑判定而非立交。
const MAX_CROSSING_CLEAR_M: f32 = 30.0;
/// 節點影響沿橫向延伸的距離（米）：要蓋過最寬道路的邊緣。路端與
/// 路口臂的角不在節點上，而在這條線上，相接處必須在此相遇。
const NODE_REACH_M: f64 = 16.0;
/// 升起高度達此值（米）才畫側面：側深隨高度收至零，不會戛然而止。
const SIDE_MIN_RISE_M: f64 = 0.1;
/// 升起道路側面的深度（米）。
const SIDE_DEPTH_M: f64 = 1.5;
/// 繪製高度帶的高度（米）：小於判定上下關係的 2.5 米。
const DRAW_BAND_M: f64 = 2.0;
/// 繪製高度帶的數目。
const DRAW_BANDS: usize = 32;
/// 頂點可越出所屬磚的比例（以磚邊長計）：面歸屬以其重心所在的磚計。
const TILE_OVERHANG: f64 = 0.0625;
/// 頂點旗標：位於道路側面。
const FLAG_SIDE: u8 = 1;
/// 頂點旗標：側面的下緣。
const FLAG_BOTTOM: u8 = 2;
/// 頂點旗標：位於水面之上。
const FLAG_OVER_WATER: u8 = 8;
/// 橋面格網的格邊長（米）：查「某點上方有甚麼」時用。
const DECK_CELL_M: f64 = 16.0;
/// 試探建築地面上方有否道路的取樣間距（米）：窄於最窄橋柱。
const UNDER_SAMPLE_STEP_M: f32 = 2.0;
/// 橋下物件與橋面繪製高度之間保留的間隙（米）：貼齊會爭奪像素。
const UNDER_DECK_GAP_M: f32 = 0.2;
/// 一格橋面格網內、按取樣間距排滿的取樣點數。
const SAMPLES_PER_CELL: f64 = (DECK_CELL_M / UNDER_SAMPLE_STEP_M as f64) * (DECK_CELL_M / UNDER_SAMPLE_STEP_M as f64);

/// 橋面格網的格子座標。
type DeckCell = (i32, i32);

/// 沿道路行走所需的最小介面：項目的節點、節點上的項目、節點高度、
/// 兩節點間的路段長度、以及項目是否橋樑。抽成回呼組，令行走邏輯
/// 可獨立測試，不必依賴完整場景。
struct RoadGraph<'a> {
    item_nodes: &'a dyn Fn(u32) -> Vec<u64>,
    node_items: &'a dyn Fn(u64) -> Vec<u32>,
    node_height: &'a dyn Fn(u64) -> f32,
    span_length: &'a dyn Fn(u32, u64, u64) -> f32,
    is_bridge: &'a dyn Fn(u32) -> bool,
}

/// 由 `node` 經項目 `first` 沿橋樑走下去：最深下降多少、以及在
/// 多遠處達到。只沿橋樑項目走，每項目只走一次。
fn descent_from(graph: &RoadGraph, node: u64, first: u32) -> (f32, f32) {
    let start = (graph.node_height)(node);
    let (mut most, mut far) = (0.0f32, 0.0f32);
    let mut seen = HashSet::new();
    let mut stack = vec![(first, node, 0.0)];
    while let Some((item, from, along)) = stack.pop() {
        if !(graph.is_bridge)(item) || !seen.insert(item) {
            continue;
        }
        for next in (graph.item_nodes)(item).into_iter().filter(|&next| next != from) {
            let along = along + (graph.span_length)(item, from, next);
            let down = start - (graph.node_height)(next);
            if down > most {
                (most, far) = (down, along);
            }
            stack.extend((graph.node_items)(next).into_iter().filter(|&other| other != item).map(|other| (other, next, along)));
        }
    }
    (most, far)
}

/// 橋上節點的升起高度：各方向的（下降、距離）取最深兩者，
/// 按距離反比加權——即高出兩端連線（弦）的程度。不足兩方向或
/// 距離和為零時不升起。排序只按下降量，次序不變。
fn chord_rise(mut descents: Vec<(f32, f32)>) -> f32 {
    descents.sort_by(|a, b| b.0.total_cmp(&a.0));
    match descents[..] {
        [(most, far), (next, near), ..] if far + near > 0.0 => (most * near + next * far) / (far + near),
        _ => 0.0,
    }
}

/// 把已有升起高度沿路向外傳播：每步至少按道路本身的落差、
/// 或 [`MIN_FALL_GRADE`] 坡度（取大者）下降，取各路徑的最大剩餘。
fn propagate_fall(rises: &mut HashMap<u64, f32>, height: &dyn Fn(u64) -> f32, ways: &dyn Fn(u64) -> Vec<(u64, f32)>) {
    let mut stack: Vec<u64> = rises.keys().copied().collect();
    while let Some(node) = stack.pop() {
        let rise = rises[&node];
        for (next, length) in ways(node) {
            let left = rise - (height(node) - height(next)).max(MIN_FALL_GRADE * length);
            if left > rises.get(&next).copied().unwrap_or(0.0) {
                rises.insert(next, left);
                stack.push(next);
            }
        }
    }
}

/// 反向約束：令升起高度能落回 `ends`（地面處，如隧道口），
/// 下降規則與 [`propagate_fall`] 相同，超出者壓低。
fn cap_toward_ground(rises: &mut HashMap<u64, f32>, ends: Vec<u64>, height: &dyn Fn(u64) -> f32, ways: &dyn Fn(u64) -> Vec<(u64, f32)>) {
    let mut stack = ends;
    while let Some(node) = stack.pop() {
        let rise = rises.get(&node).copied().unwrap_or(0.0);
        for (next, length) in ways(node) {
            let most = rise + (height(next) - height(node)).max(MIN_FALL_GRADE * length);
            if most < rises.get(&next).copied().unwrap_or(0.0) {
                rises.insert(next, most);
                stack.push(next);
            }
        }
    }
}

/// 節點與項目的對應索引，供沿路行走查詢。
struct NodeIndex<'a> {
    ctx: &'a Scene<'a>,
    node_pairs: Vec<(u64, u32)>,
}

impl<'a> NodeIndex<'a> {
    /// 由項目清單建立索引：逐項目展開其節點，排序後供二分查找。
    fn new(scene: &'a Scene<'a>, items: &[u32]) -> Self {
        let mut pairs: Vec<(u64, u32)> = items.iter().flat_map(|&item| scene.ends(item as usize).into_iter().map(move |node| (node, item))).collect();
        pairs.sort_unstable();
        Self { ctx: scene, node_pairs: pairs }
    }

    /// 經過某節點的全部項目（保持排序後的原有次序）。
    fn items_touching(&self, node: u64) -> Vec<u32> {
        let from = self.node_pairs.partition_point(|&(at, _)| at < node);
        self.node_pairs[from..].iter().take_while(|&&(at, _)| at == node).map(|&(_, item)| item).collect()
    }

    /// 節點的遊戲高度；節點不存在時為 0。
    fn node_y(&self, node: u64) -> f32 {
        self.ctx.map.nodes.get(&node).map_or(0.0, |node| node.position[1])
    }

    /// 項目在兩節點之間的長度：道路用其記錄長度，其餘用平面距離。
    fn span_len(&self, item: u32, from: u64, to: u64) -> f32 {
        let map = self.ctx.map;
        match &map.items[item as usize].data {
            ItemData::Road { length, .. } => *length,
            _ => match (map.nodes.get(&from), map.nodes.get(&to)) {
                (Some(a), Some(b)) => (a.position[0] - b.position[0]).hypot(a.position[2] - b.position[2]),
                _ => 0.0,
            },
        }
    }

    /// 項目是否遊戲不顯示的道路。
    fn is_hidden(&self, item: u32) -> bool {
        let ItemData::Road { look, .. } = &self.ctx.map.items[item as usize].data else { return false };
        self.ctx.tables.definitions.road_looks.get(look).is_some_and(|look| look.invisible)
    }

    /// 項目是否路口（三端或以上的 prefab）。
    fn is_junction(&self, item: u32) -> bool {
        matches!(&self.ctx.map.items[item as usize].data, ItemData::Prefab { nodes, .. } if nodes.len() > 2)
    }

    /// 橋上節點的升起高度；節點連著隧道時為 0（進洞必在地面）。
    /// 且不高於其下方淨空——升起不得穿過下面承托它的東西。
    fn bridge_rise_at(&self, node: u64, bridges: &HashMap<u32, f32>, tunnels: &HashSet<u32>) -> f32 {
        let here = self.items_touching(node);
        if here.iter().any(|item| tunnels.contains(item)) {
            return 0.0;
        }
        let ends = |item: u32| self.ctx.ends(item as usize);
        let items_at = |node: u64| self.items_touching(node);
        let height = |node: u64| self.node_y(node);
        let length = |item: u32, from: u64, to: u64| self.span_len(item, from, to);
        let bridge = |item: u32| bridges.contains_key(&item);
        let graph = RoadGraph { item_nodes: &ends, node_items: &items_at, node_height: &height, span_length: &length, is_bridge: &bridge };
        let clear = here.iter().filter_map(|item| bridges.get(item)).fold(0.0, |most: f32, &clear| most.max(clear));
        chord_rise(here.into_iter().map(|item| descent_from(&graph, node, item)).collect()).min(clear)
    }

    /// 夾在兩段橋之間的 prefab 本身也算橋的一段：至少兩臂連著
    /// 已知懸空項目時，取各臂淨空的最大者加入。
    fn absorb_prefab_links(&self, air: &mut HashMap<u32, f32>, items: &[u32]) {
        let mut found = Vec::new();
        for &item in items.iter().filter(|item| !air.contains_key(item) && matches!(self.ctx.map.items[**item as usize].data, ItemData::Prefab { .. })) {
            let arm = |node: u64| self.items_touching(node).into_iter().filter(|other| *other != item).filter_map(|other| air.get(&other).copied()).reduce(f32::max);
            let arms: Vec<f32> = self.ctx.ends(item as usize).into_iter().filter_map(arm).collect();
            if arms.len() > 1 {
                found.push((item, arms.into_iter().fold(0.0, f32::max)));
            }
        }
        air.extend(found);
    }

    /// 計算每個節點站立的高度與升起項目集合：立交按淨空、橋樑按
    /// 弦高、跨水橋按水面，再沿匝道傳播並在隧道口壓回地面。
    /// 橋節點的弦高計算按區塊分工並行；任一執行緒 panic 即整體
    /// 以該 panic 結束，不靜默丟棄該批結果。
    fn compute_stands(&self, crossings: &HashMap<u32, f32>, bridges: &HashMap<u32, f32>, waters: &HashMap<u32, f32>, tunnels: &HashSet<u32>, threads: usize) -> (HashMap<u64, f32>, HashSet<u32>) {
        let mut nodes: Vec<u64> = bridges.keys().flat_map(|&item| self.ctx.ends(item as usize)).collect();
        nodes.sort_unstable();
        nodes.dedup();
        let found: Vec<(u64, f32)> = std::thread::scope(|scope| {
            let working: Vec<_> = nodes
                .chunks(nodes.len().div_ceil(threads).max(1))
                .map(|nodes| scope.spawn(move || nodes.iter().map(|&node| (node, self.bridge_rise_at(node, bridges, tunnels))).collect::<Vec<_>>()))
                .collect();
            // 分塊執行緒 panic 時以原 panic 結束建置，不靜默丟棄該批升起高度。
            let joined = |thread: std::thread::ScopedJoinHandle<'_, Vec<(u64, f32)>>| {
                thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            };
            working.into_iter().flat_map(joined).collect()
        });
        let mut rises: HashMap<u64, f32> = found.into_iter().filter(|&(_, rise)| rise > 0.0).collect();
        // 連著隧道的節點視為地面，立交高度不加到它身上。
        let in_tunnel = |node: u64| self.items_touching(node).iter().any(|item| tunnels.contains(item));
        for (&item, &clear) in crossings {
            for node in self.ctx.ends(item as usize).into_iter().filter(|&node| !in_tunnel(node)) {
                let rise = rises.entry(node).or_insert(clear);
                *rise = rise.max(clear);
            }
        }
        let ways = |node: u64| {
            let mut ways = Vec::new();
            for item in self.items_touching(node) {
                ways.extend(self.ctx.ends(item as usize).into_iter().filter(|&next| next != node && !in_tunnel(next)).map(|next| (next, self.span_len(item, node, next))));
            }
            ways
        };
        propagate_fall(&mut rises, &|node| self.node_y(node), &ways);
        let mouths: Vec<u64> = self.node_pairs.iter().filter(|(_, item)| tunnels.contains(item)).map(|&(node, _)| node).collect();
        cap_toward_ground(&mut rises, mouths.clone(), &|node| self.node_y(node), &ways);
        let mut over_water: HashMap<u64, f32> = HashMap::new();
        let ends = |item: u32| self.ctx.ends(item as usize);
        let items_at = |node: u64| self.items_touching(node);
        let height = |node: u64| self.node_y(node);
        let length = |item: u32, from: u64, to: u64| self.span_len(item, from, to);
        let bridge = |item: u32| bridges.contains_key(&item);
        let graph = RoadGraph { item_nodes: &ends, node_items: &items_at, node_height: &height, span_length: &length, is_bridge: &bridge };
        let comes_down = |item: u32| {
            let at = |node: u64| self.items_touching(node).into_iter().map(move |other| (node, other));
            self.ctx.ends(item as usize).into_iter().flat_map(at).map(|(node, other)| descent_from(&graph, node, other).0).fold(0.0f32, f32::max)
        };
        for (&item, &water) in waters.iter().filter(|&(&item, _)| f64::from(comes_down(item)) >= levels::CLEAR) {
            for node in self.ctx.ends(item as usize).into_iter().filter(|&node| !in_tunnel(node)) {
                let rise = over_water.entry(node).or_insert(0.0);
                *rise = rise.max(self.node_y(node) - water);
            }
        }
        // 跨水高度只沿玩家看得見、非路口的路傳播，至首個路口／隧道／路端落回。
        let shown_ways = |node: u64| {
            let mut ways = Vec::new();
            for item in self.items_touching(node).into_iter().filter(|&item| !self.is_hidden(item) && !self.is_junction(item)) {
                ways.extend(self.ctx.ends(item as usize).into_iter().filter(|&next| next != node && !in_tunnel(next)).map(|next| (next, self.span_len(item, node, next))));
            }
            ways
        };
        propagate_fall(&mut over_water, &|node| self.node_y(node), &shown_ways);
        let ends: Vec<u64> = mouths.into_iter().chain(self.node_pairs.iter().filter(|(_, item)| self.is_hidden(*item) || self.is_junction(*item)).map(|&(node, _)| node)).collect();
        for node in &ends {
            over_water.remove(node);
        }
        cap_toward_ground(&mut over_water, ends, &|node| self.node_y(node), &shown_ways);
        for (node, rise) in over_water {
            let most = rises.entry(node).or_insert(rise);
            *most = most.max(rise);
        }
        let raised = rises.keys().flat_map(|&node| self.items_touching(node)).filter(|item| !tunnels.contains(item)).collect();
        let lows = rises.iter().map(|(&node, rise)| (node, self.node_y(node) - rise)).collect();
        (lows, raised)
    }
}

/// 一點的高度基準：各節點值按距離倒數加權混合。距離先扣除沿
/// 橫向（跨路方向）[`NODE_REACH_M`] 內的偏移，故沿路均勻過渡、
/// 在路端則完全取該節點的值（角落亦然）。無節點時回傳 `f32::MAX`，
/// 表示不升起。
fn blend_node_values(nodes: &[([f64; 2], [f64; 2], f32)], v: [f64; 3]) -> f32 {
    let (mut sum, mut weight) = (0.0, 0.0);
    for &([x, z], [across_x, across_z], value) in nodes {
        let (out_x, out_z) = (v[0] - x, v[2] - z);
        let along = (out_x * across_x + out_z * across_z).clamp(-NODE_REACH_M, NODE_REACH_M);
        let distance = (out_x - along * across_x).hypot(out_z - along * across_z).max(0.01);
        sum += f64::from(value) / distance;
        weight += 1.0 / distance;
    }
    if weight > 0.0 { (sum / weight) as f32 } else { f32::MAX }
}

/// 一塊已繪製的橋面三角形：每角為 x、z、遊戲高度、繪製高度。
type DeckTri = [[f32; 4]; 3];

/// 點 (x, z) 落在橋面三角形內時，插值出該處的遊戲高度與繪製高度；
/// 在外或三角形退化時為 `None`。
fn sample_deck(deck: &DeckTri, x: f32, z: f32) -> Option<[f32; 2]> {
    let [a, b, c] = deck;
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
    if area.abs() < 1e-6 {
        return None;
    }
    let u = ((x - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (z - a[1])) / area;
    let v = ((b[0] - a[0]) * (z - a[1]) - (x - a[0]) * (b[1] - a[1])) / area;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0).then(|| [2, 3].map(|k| a[k] + u * (b[k] - a[k]) + v * (c[k] - a[k])))
}


/// 輪廓的外接框：`[x0, x1, z0, z1]`，逐點取最小／最大值，次序與原先逐處手寫時相同。
fn ring_bounds(ring: &[Point]) -> [f32; 4] {
    let (mut x0, mut x1) = (f32::MAX, f32::MIN);
    let (mut z0, mut z1) = (f32::MAX, f32::MIN);
    for &[x, z] in ring {
        (x0, x1, z0, z1) = (x0.min(x), x1.max(x), z0.min(z), z1.max(z));
    }
    [x0, x1, z0, z1]
}

/// 一點落入的橋面格網格子。
fn deck_cell_of(x: f32, z: f32) -> DeckCell {
    ((f64::from(x) / DECK_CELL_M).floor() as i32, (f64::from(z) / DECK_CELL_M).floor() as i32)
}

/// 取鎖；先前持有者 panic 令鎖中毒時，照樣取回裏面的值繼續（值本身仍可用）。
fn lock_or_recover<'a, T>(mutex: &'a Mutex<T>) -> std::sync::MutexGuard<'a, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 三角形重心的平面座標。
fn triangle_mid_xz(t: &[[f64; 3]; 3]) -> (f64, f64) {
    ((t[0][0] + t[1][0] + t[2][0]) / 3.0, (t[0][2] + t[1][2] + t[2][2]) / 3.0)
}

/// 三角形重心是否落在指定區塊內：面歸屬以重心計，不以頂點計。
fn mid_in_block(t: &[[f64; 3]; 3], block_tile: (u32, u32)) -> bool {
    let (x, z) = triangle_mid_xz(t);
    tile::tile_of(x, z, BLOCK_ZOOM) == [block_tile.0, block_tile.1]
}

/// 邊 a→b 的外向單位法向：背向第三個角 `third` 的一邊。
fn outward_normal(a: [f64; 3], b: [f64; 3], third: [f64; 3]) -> [f64; 2] {
    let (strip_along_x, along_z) = (b[0] - a[0], b[2] - a[2]);
    let length = strip_along_x.hypot(along_z).max(1e-6);
    let across = [along_z / length, -strip_along_x / length];
    let side = across[0] * (third[0] - a[0]) + across[1] * (third[2] - a[2]);
    if side > 0.0 { [-across[0], -across[1]] } else { across }
}

#[derive(Default)]
/// 全部已繪製的升起橋面，按格網索引，供橋下物件調整高度。
pub struct Decks {
    tris: Vec<DeckTri>,
    by_cell: HashMap<DeckCell, Vec<u32>>,
}

impl Decks {
    /// 調整一幢建築的繪製高度：橋樑模型隨最近道路下降；
    /// 壓在道路之下的部分不高於該道路的繪製高度。
    pub fn fit(&self, building: &mut Building) {
        let Some(ring) = building.rings.first() else { return };
        if building.bridge
            && let Some(low) = self.nearest_stand(ring)
        {
            let down = (low - building.ground).max(0.0);
            building.height -= down;
            building.base = (building.base - down).max(0.0);
        }
        if let Some(top) = self.over(ring, building.ground)
            && building.base < top
        {
            building.height = building.height.min(top);
        }
    }

    /// 某點附近（約一格內）最近道路站立的高度。
    pub fn low_at(&self, x: f32, z: f32) -> Option<f32> {
        self.nearest_stand(&[[x, z]])
    }

    /// 橋樑模型上一點的繪製高度：高出最近道路站立高度的程度
    /// 與遊戲中相同，且不穿過其上方在遊戲中壓著它的道路；
    /// 不低於地面。附近無道路時用 `low`（模型節點處的站立高度）。
    pub fn bridge_point(&self, x: f32, z: f32, y: f32, low: Option<f32>) -> f32 {
        let Some(low) = self.nearest_stand(&[[x, z]]).or(low) else { return 0.0 };
        let mut top = y - low;
        let cell = deck_cell_of(x, z);
        for [deck_y, drawn] in self.by_cell.get(&cell).into_iter().flatten().filter_map(|&deck| sample_deck(&self.tris[deck as usize], x, z)) {
            if y <= deck_y + 0.5 {
                top = top.min(drawn - UNDER_DECK_GAP_M);
            }
        }
        top.max(0.0)
    }

    /// 輪廓中心附近（九宮格內）最近橋面角的站立高度
    /// （遊戲高度減繪製高度）；同距時先到者勝，次序不變。
    fn nearest_stand(&self, ring: &[Point]) -> Option<f32> {
        let [x0, x1, z0, z1] = ring_bounds(ring);
        let (x, z) = ((x0 + x1) / 2.0, (z0 + z1) / 2.0);
        let (col, row) = deck_cell_of(x, z);
        let mut nearest = (f32::MAX, None);
        let cells = (col - 1..=col + 1).flat_map(|c| (row - 1..=row + 1).map(move |r| (c, r)));
        for list in cells.filter_map(|cell| self.by_cell.get(&cell)) {
            for corner in list.iter().flat_map(|&deck| self.tris[deck as usize]) {
                let distance = (corner[0] - x).hypot(corner[1] - z);
                if distance < nearest.0 {
                    nearest = (distance, Some(corner[2] - corner[3]));
                }
            }
        }
        nearest.1
    }

    /// 把橋面三角形按其外接框登記入格網。
    fn new(decks: Vec<DeckTri>) -> Self {
        let mut cells: HashMap<DeckCell, Vec<u32>> = HashMap::new();
        for (index, deck) in decks.iter().enumerate() {
            let (x0, x1) = (deck[0][0].min(deck[1][0]).min(deck[2][0]), deck[0][0].max(deck[1][0]).max(deck[2][0]));
            let (z0, z1) = (deck[0][1].min(deck[1][1]).min(deck[2][1]), deck[0][1].max(deck[1][1]).max(deck[2][1]));
            let (cx0, cz0) = deck_cell_of(x0, z0);
            let (cx1, cz1) = deck_cell_of(x1, z1);
            for x in cx0..=cx1 {
                for z in cz0..=cz1 {
                    cells.entry((x, z)).or_default().push(index as u32);
                }
            }
        }
        Self { tris: decks, by_cell: cells }
    }

    /// 輪廓上方道路的最低繪製高度（已扣間隙）；上方無道路時
    /// 為 `None`。`ground` 是物件在遊戲中的放置高度：只有淨空
    /// 不足一級的道路才算壓著它（橋樑模型以自身道路為地面）。
    /// 輪廓大得離譜時只在有橋面的格子取樣——地圖曾把模型拉長
    /// 十三萬倍，逐點走遍會令建置永遠卡在 99%。
    pub fn over(&self, ring: &[Point], ground: f32) -> Option<f32> {
        let [x0, x1, z0, z1] = ring_bounds(ring);
        let steps = |from: f32, to: f32| ((f64::from(to) - f64::from(from)) / f64::from(UNDER_SAMPLE_STEP_M)).max(0.0);
        let points = steps(x0, x1) * steps(z0, z1);
        if points <= self.by_cell.len() as f64 * SAMPLES_PER_CELL {
            self.over_by_walk(ring, ground, [x0, x1, z0, z1])
        } else {
            self.over_by_cells(ring, ground, [x0, x1, z0, z1])
        }
    }

    /// [`Decks::over`] 的逐點版：走遍輪廓外接框的全部取樣點。
    fn over_by_walk(&self, ring: &[Point], ground: f32, [x0, x1, z0, z1]: [f32; 4]) -> Option<f32> {
        let mut lowest = None;
        let mut x = x0 + UNDER_SAMPLE_STEP_M / 2.0;
        while x < x1 {
            let mut z = z0 + UNDER_SAMPLE_STEP_M / 2.0;
            while z < z1 {
                self.probe_under(ring, ground, x, z, &mut lowest);
                z += UNDER_SAMPLE_STEP_M;
            }
            x += UNDER_SAMPLE_STEP_M;
        }
        lowest
    }

    /// [`Decks::over`] 的格網版：只取落在有橋面格子內的取樣點，
    /// 取樣位置與逐點版完全一致。
    fn over_by_cells(&self, ring: &[Point], ground: f32, [x0, x1, z0, z1]: [f32; 4]) -> Option<f32> {
        let step = f64::from(UNDER_SAMPLE_STEP_M);
        let points = |from: f32, to: f32, edge: f64| {
            let start = f64::from(from) + step / 2.0;
            let first = ((edge - start) / step).ceil().max(0.0);
            let last = ((edge + DECK_CELL_M - start) / step).ceil() - 1.0;
            (first as u64..=last.max(-1.0) as u64)
                .map(move |i| (start + i as f64 * step) as f32)
                .filter(move |&at| at < to && f64::from(at) >= edge && f64::from(at) < edge + DECK_CELL_M)
        };
        let mut lowest = None;
        for &(col, row) in self.by_cell.keys() {
            let (left, near) = (f64::from(col) * DECK_CELL_M, f64::from(row) * DECK_CELL_M);
            if left + DECK_CELL_M <= f64::from(x0) || left >= f64::from(x1) {
                continue;
            }
            if near + DECK_CELL_M <= f64::from(z0) || near >= f64::from(z1) {
                continue;
            }
            for x in points(x0, x1, left) {
                for z in points(z0, z1, near) {
                    self.probe_under(ring, ground, x, z, &mut lowest);
                }
            }
        }
        lowest
    }

    /// 在取樣點 (x, z) 試探：點在輪廓內且上方有道路壓著時，
    /// 把 `lowest` 壓低至該道路繪製高度減間隙。
    fn probe_under(&self, ring: &[Point], ground: f32, x: f32, z: f32, lowest: &mut Option<f32>) {
        let cell = deck_cell_of(x, z);
        if let Some(list) = self.by_cell.get(&cell)
            && contains(ring, [x, z])
        {
            for [y, drawn] in list.iter().filter_map(|&deck| sample_deck(&self.tris[deck as usize], x, z)) {
                if f64::from(ground - y) < levels::CLEAR {
                    *lowest = Some(lowest.map_or(drawn - UNDER_DECK_GAP_M, |low: f32| low.min(drawn - UNDER_DECK_GAP_M)));
                }
            }
        }
    }
}

/// 一點高出其下方最近表面（淨空達一級以上者）的程度。
fn clearance_above(at: [f64; 3], surfaces: &FaceIndex) -> Option<f32> {
    let [x, y, z] = at;
    surfaces.heights(x, z).filter(|height| y - height >= levels::CLEAR).reduce(f64::max).map(|height| (y - height) as f32)
}

/// 一點高出其下方最低道路（淨空達一級以上者）的程度：
/// 多層立交的頂層站立於地面，而非緊貼其下的一層。
fn clearance_above_roads(at: [f64; 3], road_faces: &FaceIndex) -> Option<f32> {
    let [x, y, z] = at;
    road_faces.heights(x, z).filter(|height| y - height >= levels::CLEAR).reduce(f64::min).map(|height| (y - height) as f32)
}

/// 一點是否懸空：兩側都沒有貼近的地面，且下方確有表面。
/// 路基在路邊截止、水面在地底延續，單看下方不可靠，兩側才是判準。
fn airborne_at(at: [f64; 3], sides: [[f64; 2]; 2], ground: &FaceIndex, surfaces: &FaceIndex) -> Option<f32> {
    let beside = |[x, z]: [f64; 2]| ground.heights(x, z).any(|height| at[1] - height < levels::CLEAR);
    if beside(sides[0]) || beside(sides[1]) { None } else { clearance_above(at, surfaces) }
}

/// 路旁某點的水面高度：該點最高地面與水面齊平、且低於路面
/// 達一級淨空時才算。
fn adjacent_water_y(at: [f64; 3], [x, z]: [f64; 2], ground: &FaceIndex, water: &FaceIndex) -> Option<f64> {
    let top = ground.heights(x, z).reduce(f64::max)?;
    (at[1] - top >= levels::CLEAR && water.heights(x, z).any(|height| (height - top).abs() < 0.01)).then_some(top)
}

#[derive(Default)]
/// 一個區塊的懸空掃描結果。
struct AirScan {
    crossing_hits: Vec<(u32, f32)>,
    bridge_hits: Vec<(u32, f32)>,
    water_hits: Vec<(u32, f32)>,
    tunnel_items: Vec<u32>,
}

/// 掃描一個區塊：哪些項目跨越道路、哪些是橋、哪些橋下是水、
/// 哪些在隧道。地圖範圍外的項目不算表面（佈景道路在地底穿行）。
fn scan_block_air(scene: &Scene, tile: (u32, u32), items: &[u32]) -> AirScan {
    let (mut found, mut shown, mut quads) = (AirScan::default(), Vec::new(), Vec::new());
    let (mut ground, mut road_faces, mut water) = (Vec::new(), Vec::new(), Vec::new());
    for &item in items {
        if scene.in_tunnel(item as usize) {
            found.tunnel_items.push(item);
            continue;
        }
        if !on_the_map(&scene.map.items[item as usize]) {
            continue;
        }
        quads.clear();
        scene.painted(item as usize, |_| true, &mut quads);
        for quad in &quads {
            let [a, b, c, d] = quad.corners;
            let faces = [[a, b, c], [a, c, d]].map(|t| Face { t, kind: Kind::Quiet, near: false });
            ground.extend(faces);
            if matches!(quad.paint, Painted::Water) {
                water.extend(faces);
            }
        }
        scene.add_prefab_ground(item as usize, &mut ground);
        let mut part = Vec::new();
        scene.add_faces(item as usize, FACE_PITCH_M, &mut part);
        road_faces.extend(part.iter().copied().filter(|face| TileWriter::kind_code(face.kind).is_some()));
        ground.extend(part.into_iter().filter(|face| face.kind == Kind::Quiet));
        shown.push(item);
    }
    let (on_ground, on_roads, on_surfaces, on_water) = (FaceIndex::new(&ground), FaceIndex::new(&road_faces), FaceIndex::both(&ground, &road_faces), FaceIndex::new(&water));
    let inside = |x: f64, z: f64| tile::tile_of(x, z, BLOCK_ZOOM) == [tile.0, tile.1];
    for item in shown {
        let index = item as usize;
        let (mut crossing, mut bridge, mut waters): (Vec<f32>, Vec<f32>, Vec<f32>) = (Vec::new(), Vec::new(), Vec::new());
        let mut over_roads = |at: [f64; 3], bridge: &mut Vec<f32>| {
            if let Some(clear) = clearance_above_roads(at, &on_roads) {
                if clear <= MAX_CROSSING_CLEAR_M { crossing.push(clear) } else { bridge.push(clear) }
            }
        };
        if matches!(scene.map.items[index].data, ItemData::Road { .. }) {
            let wide = scene.stations(index, FACE_PITCH_M, WATER_PROBE_M);
            let stations = scene.stations(index, FACE_PITCH_M, BANK_PROBE_M).into_iter().zip(wide);
            for ((at, sides), (_, wide)) in stations.filter(|((at, _), _)| inside(at[0], at[2])) {
                over_roads(at, &mut bridge);
                bridge.extend(airborne_at(at, sides, &on_ground, &on_surfaces));
                if let [Some(a), Some(b)] = wide.map(|side| adjacent_water_y(at, side, &on_ground, &on_water)) {
                    bridge.push((at[1] - a.min(b)) as f32);
                    waters.push(a.min(b) as f32);
                }
            }
        } else {
            let mut part = Vec::new();
            scene.add_faces(index, FACE_PITCH_M, &mut part);
            for [a, b, c] in part.iter().filter(|face| TileWriter::kind_code(face.kind).is_some()).map(|face| face.t) {
                let middle = [0, 1, 2].map(|k| (a[k] + b[k] + c[k]) / 3.0);
                if inside(middle[0], middle[2]) {
                    over_roads(middle, &mut bridge);
                }
            }
        }
        found.crossing_hits.extend(crossing.into_iter().reduce(f32::max).map(|clear| (item, clear)));
        found.bridge_hits.extend(bridge.into_iter().reduce(f32::max).map(|clear| (item, clear)));
        found.water_hits.extend(waters.into_iter().reduce(f32::min).map(|height| (item, height)));
    }
    found
}

/// 一個輸出檔案（磚）累積中的三角形。
struct TileWriter {
    tile_xy: (u32, u32),
    datum_y: f64,
    tris: Vec<(f64, [[u8; TileWriter::VERTEX_BYTES]; 3])>,
}

impl TileWriter {
    const VERTEX_BYTES: usize = 10;

    /// 取得座標所屬磚的寫入器，未有則新建（高度基準取首個面）。
    fn slot(files: &mut HashMap<(u32, u32), TileWriter>, x: f64, z: f64, base: f64) -> &mut TileWriter {
        let [x, y] = tile::tile_of(x, z, FILE_ZOOM);
        files.entry((x, y)).or_insert_with(|| TileWriter { tile_xy: (x, y), datum_y: base, tris: Vec::new() })
    }

    /// 駕駛室辨認表面類別的代碼；不升起的類別為 `None`。
    fn kind_code(kind: Kind) -> Option<u8> {
        match kind {
            Kind::Road(RoadClass::Minor) => Some(0),
            Kind::Road(RoadClass::Local) => Some(1),
            Kind::Road(RoadClass::Trunk) => Some(2),
            Kind::Road(RoadClass::Motorway) => Some(3),
            Kind::Rail | Kind::Road(RoadClass::Rail) => Some(4),
            _ => None,
        }
    }

    /// 頂面頂點：遊戲高度以相對基準的分米記錄。
    fn top_vertex(&self, p: [f64; 3], height: f64, kind: u8, flags: u8) -> [u8; Self::VERTEX_BYTES] {
        self.pack_vertex(p, height, ((p[1] - self.datum_y) * 10.0).round().clamp(-32768.0, 32767.0) as i16, kind, flags)
    }

    /// 側面頂點：改以 i8×2 記錄外向單位方向。
    fn edge_vertex(&self, p: [f64; 3], height: f64, out: [f64; 2], kind: u8, flags: u8) -> [u8; Self::VERTEX_BYTES] {
        let [x, z] = out.map(|part| (part * 127.0).round() as i8 as u8);
        self.pack_vertex(p, height, i16::from_le_bytes([x, z]), kind, flags)
    }

    /// 把頂點打包成 10 字節（格式見模組文件）。
    fn pack_vertex(&self, p: [f64; 3], height: f64, game: i16, kind: u8, flags: u8) -> [u8; Self::VERTEX_BYTES] {
        let [x, y] = tile::mercator(p[0], p[2]);
        let side = f64::from(1u32 << FILE_ZOOM);
        let part = |at: f64, tile: u32| ((at * side - f64::from(tile) + TILE_OVERHANG) / (1.0 + 2.0 * TILE_OVERHANG) * 65535.0).round().clamp(0.0, 65535.0) as u16;
        let drawn = (height * 100.0).round().clamp(0.0, 65535.0) as u16;
        let mut out = [0; Self::VERTEX_BYTES];
        out[0..2].copy_from_slice(&part(x, self.tile_xy.0).to_le_bytes());
        out[2..4].copy_from_slice(&part(y, self.tile_xy.1).to_le_bytes());
        out[4..6].copy_from_slice(&drawn.to_le_bytes());
        out[6..8].copy_from_slice(&game.to_le_bytes());
        out[8] = kind;
        out[9] = flags;
        out
    }

    /// 排序並寫出檔案內容：三角形由低至高，高度帶終點在前。
    fn into_bytes(mut self) -> Vec<u8> {
        self.tris.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (ends, total) = band_ends(&self.tris);
        let mut out = Vec::with_capacity(8 + 4 * DRAW_BANDS + self.tris.len() * 3 * Self::VERTEX_BYTES);
        out.extend_from_slice(&total.to_le_bytes());
        out.extend_from_slice(&(self.datum_y as f32).to_le_bytes());
        for end in ends {
            out.extend_from_slice(&end.to_le_bytes());
        }
        for (_, corners) in self.tris {
            out.extend(corners.into_iter().flatten());
        }
        out
    }
}


/// 已按高度排序的三角形，各繪製高度帶的累積終點（頂點數計），連同總頂點數。
fn band_ends(tris: &[(f64, [[u8; TileWriter::VERTEX_BYTES]; 3])]) -> ([u32; DRAW_BANDS], u32) {
    let mut ends = [0u32; DRAW_BANDS];
    for (height, _) in tris {
        ends[((height / DRAW_BAND_M) as usize).min(DRAW_BANDS - 1)] += 3;
    }
    let mut total = 0;
    for end in &mut ends {
        total += *end;
        *end = total;
    }
    (ends, total)
}

/// 把一個區塊內升起的面（含側面）寫成各檔案磚的內容。
/// `lows` 是每面三角的站立高度；含 `f32::MAX` 的面不升起。
/// 側面只沿獨一無二的邊生成（區塊邊界不算邊），且按面的原有
/// 次序輸出，令檔案逐次建置一致。
fn build_tile_files(tile: (u32, u32), faces: &[Face], lows: &[[f32; 3]]) -> Vec<((u32, u32), Vec<u8>)> {
    let inside = |x: f64, z: f64| tile::tile_of(x, z, BLOCK_ZOOM) == [tile.0, tile.1];
    let mut shown: Vec<(&Face, [f64; 3], u8)> = Vec::new();
    for (face, low) in faces.iter().zip(lows).filter(|(_, low)| !low.contains(&f32::MAX)) {
        let heights = [0, 1, 2].map(|i| (face.t[i][1] - f64::from(low[i])).max(0.0));
        let Some(kind) = TileWriter::kind_code(face.kind) else { continue };
        shown.push((face, heights, kind));
    }
    let key = |v: [f64; 3]| ((v[0] * 10.0).round() as i64, (v[1] * 10.0).round() as i64, (v[2] * 10.0).round() as i64);
    let mut edges: HashMap<_, (u32, usize, usize)> = HashMap::new();
    for (index, (face, ..)) in shown.iter().enumerate() {
        for from in 0..3 {
            let (a, b) = (key(face.t[from]), key(face.t[(from + 1) % 3]));
            edges.entry(if a < b { (a, b) } else { (b, a) }).or_insert((0, index, from)).0 += 1;
        }
    }
    let ours: Vec<_> = shown.iter().filter(|(face, ..)| mid_in_block(&face.t, tile)).collect();
    if ours.is_empty() {
        return Vec::new();
    }
    let base = ours.iter().map(|(face, ..)| face.t[0][1]).sum::<f64>() / ours.len() as f64;
    let mut files: HashMap<(u32, u32), TileWriter> = HashMap::new();
    for (face, heights, kind) in ours {
        let (x, z) = triangle_mid_xz(&face.t);
        let mesh = TileWriter::slot(&mut files, x, z, base);
        let corners = [0, 1, 2].map(|i| mesh.top_vertex(face.t[i], heights[i], *kind, 0));
        mesh.tris.push(((heights[0] + heights[1] + heights[2]) / 3.0, corners));
    }
    // 側面按面的原有次序生成，不按邊表（雜湊）次序，保證輸出可重現。
    let mut sides: Vec<(u32, usize, usize)> = edges.into_values().collect();
    sides.sort_unstable_by_key(|&(_, index, from)| (index, from));
    for (count, index, from) in sides {
        let (face, heights, kind) = &shown[index];
        let to = (from + 1) % 3;
        let (a, b) = (face.t[from], face.t[to]);
        let (high_a, high_b) = (heights[from], heights[to]);
        if count != 1 || high_a.min(high_b) < SIDE_MIN_RISE_M || !inside((a[0] + b[0]) / 2.0, (a[2] + b[2]) / 2.0) {
            continue;
        }
        let (low_a, low_b) = ((high_a - SIDE_DEPTH_M).max(0.0), (high_b - SIDE_DEPTH_M).max(0.0));
        let out = outward_normal(a, b, face.t[(to + 1) % 3]);
        let mesh = TileWriter::slot(&mut files, (a[0] + b[0]) / 2.0, (a[2] + b[2]) / 2.0, base);
        let top = |p, height| mesh.edge_vertex(p, height, out, *kind, FLAG_SIDE);
        let bottom = |p, height| mesh.edge_vertex(p, height, out, *kind, FLAG_SIDE | FLAG_BOTTOM);
        let quad = [
            ((high_a + high_b + low_b) / 3.0, [top(a, high_a), top(b, high_b), bottom(b, low_b)]),
            ((high_a + low_b + low_a) / 3.0, [top(a, high_a), bottom(b, low_b), bottom(a, low_a)]),
        ];
        mesh.tris.extend(quad);
    }
    files.into_iter().map(|(tile, mesh)| (tile, mesh.into_bytes())).collect()
}

/// 升起計算的結果，供寫檔與平面地圖標記共用。
pub(super) struct Heights {
    stand_y: HashMap<u64, f32>,
    pub(super) raised: HashSet<u32>,
    air_clear: HashMap<u32, f32>,
    tunnel_items: HashSet<u32>,
}

/// 各區塊產生的橋面三角形，按區塊收集（之後按磚排序）。
type SharedBlockDecks = Mutex<Vec<((u32, u32), Vec<DeckTri>)>>;


/// 一個升起項目的節點資料：平面位置、橫跨道路的單位方向、以及該節點站立的高度
/// （未有記錄時用節點本身的高度）。供逐角混合高度之用。
fn stand_nodes(scene: &Scene, item: u32, stands: &HashMap<u64, f32>) -> Vec<([f64; 2], [f64; 2], f32)> {
    let map = scene.map;
    let at = |uid: u64| {
        let node = map.nodes.get(&uid)?;
        let at = node.position;
        let right = rotate(node.rotation.map(f64::from), [1.0, 0.0, 0.0]);
        let long = right[0].hypot(right[2]).max(1e-9);
        Some(([f64::from(at[0]), f64::from(at[2])], [right[0] / long, right[2] / long], stands.get(&uid).copied().unwrap_or(at[1])))
    };
    scene.ends(item as usize).into_iter().filter_map(at).collect()
}

/// 處理一個區塊：收集升起面的橋面三角形，並寫出其檔案內容。
fn process_block(scene: &Scene, heights: &Heights, tile: (u32, u32), items: &[u32], decks: &SharedBlockDecks) -> Vec<((u32, u32), Vec<u8>)> {
    let Heights { stand_y: stands, raised, air_clear: air, tunnel_items: tunnels } = heights;
    let over = |item: &u32| raised.contains(item) || air.contains_key(item);
    if !items.iter().any(over) {
        return Vec::new();
    }
    let (mut faces, mut lows, mut found) = (Vec::new(), Vec::new(), Vec::new());
    for &item in items.iter().filter(|item| !tunnels.contains(item)) {
        let mut part = Vec::new();
        scene.add_faces(item as usize, FACE_PITCH_M, &mut part);
        part.retain(|face| TileWriter::kind_code(face.kind).is_some());
        let nodes: Vec<([f64; 2], [f64; 2], f32)> = if raised.contains(&item) {
            stand_nodes(scene, item, stands)
        } else {
            Vec::new()
        };
        let from = lows.len();
        lows.extend(part.iter().map(|face| face.t.map(|v| blend_node_values(&nodes, v))));
        if over(&item) {
            let corner = |v: [f64; 3], low: f32| [v[0] as f32, v[2] as f32, v[1] as f32, (v[1] - f64::from(low)).max(0.0) as f32];
            found.extend(part.iter().zip(&lows[from..]).filter(|(face, _)| mid_in_block(&face.t, tile)).map(|(face, low)| [0, 1, 2].map(|i| corner(face.t[i], low[i]))));
        }
        faces.append(&mut part);
    }
    lock_or_recover(&decks).push((tile, found));
    build_tile_files(tile, &faces, &lows)
}

/// 每區塊的工作：以其磚座標與項目清單呼叫。
type BlockJob<'a> = dyn Fn((u32, u32), &[u32]) + Sync + 'a;

/// 以多執行緒分派區塊工作，按項目數回報進度（城市區塊的項目
/// 遠多於鄉郊）。區塊按序取用，預算機制令後者等候前者。
fn run_blocks(
    blocks: &[((u32, u32), Vec<u32>)],
    threads: usize,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(f32),
    work: &BlockJob<'_>,
) {
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let all_items = blocks.iter().map(|(_, items)| items.len()).sum::<usize>().max(1);
    let items_done = AtomicUsize::new(0);
    let budget = super::Budget::of(blocks);
    let working = AtomicUsize::new(threads);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let _leaving = crate::threads::Leaving(&working);
                loop {
                    let turn = next.fetch_add(1, Ordering::Relaxed);
                    let Some((tile, items)) = blocks.get(turn) else { break };
                    let _room = budget.take(turn, items.len(), stop);
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    work(*tile, items);
                    done.fetch_add(1, Ordering::Relaxed);
                    items_done.fetch_add(items.len(), Ordering::Relaxed);
                }
            });
        }
        while crate::threads::any_working(&working) && done.load(Ordering::Relaxed) < blocks.len() && !stop.load(Ordering::Relaxed) {
            progress(items_done.load(Ordering::Relaxed) as f32 / all_items as f32);
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    });
}


/// 各區塊掃描結果合併：同一項目多處命中時，淨空取最大者。
fn merge_max_hits(hits: Vec<(u32, f32)>) -> HashMap<u32, f32> {
    let mut all: HashMap<u32, f32> = HashMap::new();
    for (item, clear) in hits {
        let height = all.entry(item).or_insert(clear);
        *height = height.max(clear);
    }
    all
}

/// 各區塊掃描結果合併：同一項目多處命中時，水面高度取最低者。
fn merge_min_hits(hits: Vec<(u32, f32)>) -> HashMap<u32, f32> {
    let mut all: HashMap<u32, f32> = HashMap::new();
    for (item, height) in hits {
        let lowest = all.entry(item).or_insert(height);
        *lowest = lowest.min(height);
    }
    all
}

/// 計算全圖升起高度：逐區塊掃描、合併、補 prefab 連接，
/// 再算各節點站立高度。
pub(super) fn heights(scene: &Scene, blocks: &[((u32, u32), Vec<u32>)], threads: usize, stop: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Heights {
    let mut items: Vec<u32> = blocks.iter().flat_map(|(_, items)| items.iter().copied()).collect();
    items.sort_unstable();
    items.dedup();
    let index = NodeIndex::new(scene, &items);
    let gathered: Mutex<AirScan> = Mutex::new(AirScan::default());
    run_blocks(blocks, threads, stop, progress, &|tile, items| {
        let found = scan_block_air(scene, tile, items);
        let mut gathered = lock_or_recover(&gathered);
        gathered.crossing_hits.extend(found.crossing_hits);
        gathered.bridge_hits.extend(found.bridge_hits);
        gathered.water_hits.extend(found.water_hits);
        gathered.tunnel_items.extend(found.tunnel_items);
    });
    let gathered = gathered.into_inner().unwrap_or_else(|e| e.into_inner());
    let (crossings, mut bridges) = (merge_max_hits(gathered.crossing_hits), merge_max_hits(gathered.bridge_hits));
    let waters = merge_min_hits(gathered.water_hits);
    let tunnels: HashSet<u32> = gathered.tunnel_items.into_iter().collect();
    index.absorb_prefab_links(&mut bridges, &items);
    let (stands, raised) = index.compute_stands(&crossings, &bridges, &waters, &tunnels, threads);
    let air: HashMap<u32, f32> = crossings.iter().chain(&bridges).map(|(&item, &clear)| (item, clear)).collect();
    Heights { stand_y: stands, raised, air_clear: air, tunnel_items: tunnels }
}

/// 把升起道路檔案寫到 `dir` 之下並附清單；回傳檔案數、總字節
/// 與橋面索引。任一區塊寫入失敗即停下其餘，以首個錯誤回報。
pub(super) fn write(scene: &Scene, heights: &Heights, blocks: &[((u32, u32), Vec<u32>)], dir: &Path, threads: usize, stop: &AtomicBool, progress: &mut dyn FnMut(f32)) -> std::io::Result<(usize, u64, Decks)> {
    let written: Mutex<(Vec<(u32, u32)>, u64)> = Mutex::new((Vec::new(), 0));
    let failure: Mutex<Option<std::io::Error>> = Mutex::new(None);
    let dir = dir.join(FOLDER);
    let decks: SharedBlockDecks = Mutex::new(Vec::new());
    run_blocks(blocks, threads, stop, progress, &|tile, items| {
        // 已有區塊寫入失敗時，其餘區塊不再製作。
        if lock_or_recover(&failure).is_some() {
            return;
        }
        for (tile, bytes) in process_block(scene, heights, tile, items, &decks) {
            let folder = dir.join(tile.0.to_string());
            let put = gzip_bytes(&bytes).and_then(|bytes| {
                std::fs::create_dir_all(&folder)?;
                std::fs::write(folder.join(format!("{}.bin", tile.1)), &bytes)?;
                Ok(bytes.len())
            });
            match put {
                Ok(size) => {
                    let mut written = lock_or_recover(&written);
                    written.0.push(tile);
                    written.1 += size as u64;
                }
                Err(error) => {
                    lock_or_recover(&failure).get_or_insert(error);
                }
            }
        }
    });
    if let Some(error) = failure.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(error);
    }
    let (mut list, bytes) = written.into_inner().unwrap_or_else(|e| e.into_inner());
    list.sort_unstable();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("index.json"), serde_json::to_vec(&list).map_err(std::io::Error::other)?)?;
    let mut decks = decks.into_inner().unwrap_or_else(|e| e.into_inner());
    // 橋面按磚排序而非完成次序：同高時先到者決定橋下高度，須可重現。
    decks.sort_unstable_by_key(|&(tile, _)| tile);
    Ok((list.len(), bytes, Decks::new(decks.into_iter().flat_map(|(_, decks)| decks).collect())))
}

/// gzip 壓縮（預留約一半容量的緩衝）。
fn gzip_bytes(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::with_capacity(bytes.len() / 2), flate2::Compression::default());
    encoder.write_all(bytes)?;
    encoder.finish()
}

/// gzip 解壓。
fn gunzip_bytes(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes).read_to_end(&mut out)?;
    Ok(out)
}

/// 在已寫出的檔案中標記跨水三角形。`water` 按地面座標判斷
/// 是否水面。逐磚並行處理並回報進度；`stop` 先置位時回傳
/// `false` 且不改動未處理的檔案。
pub fn mark_water(
    dir: &Path,
    water: &(dyn Fn(f32, f32) -> bool + Sync),
    stop: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> std::io::Result<bool> {
    let dir = dir.join(FOLDER);
    let list: Vec<(u32, u32)> = serde_json::from_slice(&std::fs::read(dir.join("index.json"))?).map_err(std::io::Error::other)?;
    let units = |vertex: &[u8], at: usize| f64::from(u16::from_le_bytes([vertex[at], vertex[at + 1]])) / 65535.0 * (1.0 + 2.0 * TILE_OVERHANG) - TILE_OVERHANG;
    let tiles = f64::from(1u32 << FILE_ZOOM);
    let mark = |&(x, y): &(u32, u32)| -> std::io::Result<()> {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let path = dir.join(x.to_string()).join(format!("{y}.bin"));
        let mut bytes = gunzip_bytes(&std::fs::read(&path)?)?;
        let mut marked = false;
        for triangle in bytes[8 + 4 * DRAW_BANDS..].chunks_exact_mut(3 * TileWriter::VERTEX_BYTES) {
            let middle = |at: usize| (0..3).map(|i| units(&triangle[i * TileWriter::VERTEX_BYTES..], at)).sum::<f64>() / 3.0;
            let [gx, gz] = tile::ground_of((f64::from(x) + middle(0)) / tiles, (f64::from(y) + middle(2)) / tiles);
            if water(gx as f32, gz as f32) {
                for corner in triangle.chunks_exact_mut(TileWriter::VERTEX_BYTES) {
                    corner[9] |= FLAG_OVER_WATER;
                }
                marked = true;
            }
        }
        if marked {
            std::fs::write(&path, gzip_bytes(&bytes)?)?;
        }
        Ok(())
    };
    crate::threads::in_order_telling(&list, 8, mark, progress).into_iter().collect::<std::io::Result<()>>()?;
    Ok(!stop.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panicking_block_stops_the_pool_instead_of_hanging() {
        let (sent, got) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let blocks: Vec<((u32, u32), Vec<u32>)> = (0..20).map(|i| ((i, 0), vec![i])).collect();
            let stop = AtomicBool::new(false);
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_blocks(&blocks, 4, &stop, &mut |_| {}, &|tile, _| assert_ne!(tile.0, 7, "block 7 can't be drawn"));
            }));
            let _ = sent.send(ended.is_err());
        });
        assert_eq!(got.recv_timeout(std::time::Duration::from_secs(30)), Ok(true), "the work ended with the block's panic");
    }

    fn strip_along_x(from: f64, to: f64, z: f64, y: impl Fn(f64) -> f64) -> Vec<Face> {
        let mut faces = Vec::new();
        let mut x = from;
        while x < to {
            let (a, b) = (x, x + 10.0);
            let (near, far) = ([a, y(a), z - 4.0], [b, y(b), z - 4.0]);
            let (near2, far2) = ([a, y(a), z + 4.0], [b, y(b), z + 4.0]);
            faces.push(Face { t: [near, far, far2], kind: Kind::Road(RoadClass::Trunk), near: false });
            faces.push(Face { t: [near, far2, near2], kind: Kind::Road(RoadClass::Trunk), near: false });
            x = b;
        }
        faces
    }

    #[test]
    fn risen_road_fully_written_flat_road_absent() {
        let (at, faces) = ((1020.0, 1000.0), strip_along_x(1000.0, 1040.0, 1000.0, |_| 5.0));
        let [x, y] = tile::tile_of(at.0, at.1, BLOCK_ZOOM);
        let count = |low: f32| {
            let lows = vec![[low; 3]; faces.len()];
            let files = build_tile_files((x, y), &faces, &lows);
            files.iter().map(|(_, bytes)| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize).sum::<usize>()
        };
        assert_eq!(count(5.0), faces.len() * 3);
        assert_eq!(count(f32::MAX), 0);
    }

    fn single_tile_bytes(faces: &[Face], at: (f64, f64)) -> Vec<u8> {
        let [x, y] = tile::tile_of(at.0, at.1, BLOCK_ZOOM);
        let [fx, fy] = tile::tile_of(at.0, at.1, FILE_ZOOM);
        let lows: Vec<[f32; 3]> = faces.iter().map(|face| if face.t[0][1] > 1.0 { [0.0; 3] } else { [f32::MAX; 3] }).collect();
        build_tile_files((x, y), faces, &lows).into_iter().find(|(tile, _)| *tile == (fx, fy)).expect("something rises").1
    }

    fn bridge_rise_on_line(heights: &[f32], bridge: &[u32], node: usize) -> f32 {
        let (last, count) = (heights.len() - 1, heights.len() as u32 - 1);
        let ends = |item: u32| vec![u64::from(item), u64::from(item) + 1];
        let items_at = |node: u64| (0..count).filter(|&item| node == u64::from(item) || node == u64::from(item) + 1).collect::<Vec<_>>();
        let height = |node: u64| heights[node as usize];
        let length = |_: u32, _: u64, _: u64| 100.0;
        let is_bridge = |item: u32| bridge.contains(&item);
        let graph = RoadGraph { item_nodes: &ends, node_items: &items_at, node_height: &height, span_length: &length, is_bridge: &is_bridge };
        let ways = [(node > 0).then(|| node as u32 - 1), (node < last).then_some(node as u32)];
        chord_rise(ways.iter().flatten().map(|&item| descent_from(&graph, node as u64, item)).collect())
    }

    #[test]
    fn bridge_rise_measured_from_end_chord() {
        assert_eq!(bridge_rise_on_line(&[0.0, 40.0, 40.0, 20.0], &[0, 1, 2], 1), 33.0 + 1.0 / 3.0);
        assert_eq!(bridge_rise_on_line(&[54.0; 7], &[0, 1, 2, 3, 4, 5], 3), 0.0);
        assert_eq!(bridge_rise_on_line(&[0.0, 10.0, 20.0, 30.0, 40.0], &[0, 1, 2, 3], 2), 0.0);
        assert_eq!(bridge_rise_on_line(&[0.0, 10.0, 20.0, 30.0, 20.0, 10.0, 0.0], &[2, 3], 3), 10.0);
    }

    #[test]
    fn arched_bridge_rise_matches_arch() {
        assert!((bridge_rise_on_line(&[5.0, 5.7, 8.8, 5.4, 4.9], &[0, 1, 2, 3], 2) - 3.85).abs() < 0.01);
    }

    #[test]
    fn long_bridge_still_lands_at_both_ends() {
        let mut heights: Vec<f32> = (0..=10).map(|i| i as f32 * 3.0).collect();
        heights.extend((0..10).rev().map(|i| i as f32 * 3.0));
        let bridge: Vec<u32> = (0..20).collect();
        assert_eq!(bridge_rise_on_line(&heights, &bridge, 10), 30.0);
        assert_eq!(bridge_rise_on_line(&[0.0, 20.0, 15.0, 20.0, 0.0], &[0, 1, 2, 3], 1), 20.0);
    }

    fn fall_along_line(heights: &[f32], rises: &[(u64, f32)]) -> Vec<f32> {
        let mut rises: HashMap<u64, f32> = rises.iter().copied().collect();
        let last = heights.len() as u64 - 1;
        let ways = |node: u64| [node.checked_sub(1), (node < last).then_some(node + 1)].into_iter().flatten().map(|next| (next, 100.0)).collect();
        propagate_fall(&mut rises, &|node| heights[node as usize], &ways);
        (0..=last).map(|node| rises.get(&node).copied().unwrap_or(0.0)).collect()
    }

    #[test]
    fn drawn_height_follows_ramp_descent() {
        assert_eq!(fall_along_line(&[100.0, 110.0, 120.0, 110.0, 100.0, 90.0, 80.0], &[(2, 15.0)]), [0.0, 5.0, 15.0, 5.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn height_eases_to_ground_away_from_airborne_part() {
        assert_eq!(fall_along_line(&[50.0; 5], &[(0, 20.0)]), [20.0, 12.0, 4.0, 0.0, 0.0]);
        assert_eq!(fall_along_line(&[50.0, 60.0, 70.0, 80.0], &[(0, 10.0)]), [10.0, 2.0, 0.0, 0.0]);
    }

    #[test]
    fn tunnel_approach_caps_height_symmetrically() {
        let mut rises: HashMap<u64, f32> = [(1, 20.0), (2, 20.0), (3, 12.0), (4, 4.0)].into_iter().collect();
        let ways = |node: u64| [node.checked_sub(1), (node < 4).then_some(node + 1)].into_iter().flatten().map(|next| (next, 100.0)).collect();
        cap_toward_ground(&mut rises, vec![0], &|_| 50.0, &ways);
        assert_eq!((1..=4).map(|node| rises[&node]).collect::<Vec<_>>(), [8.0, 16.0, 12.0, 4.0]);
    }

    #[test]
    fn node_values_blend_evenly_and_hold_at_ends() {
        let nodes = [([0.0, 0.0], [0.0, 1.0], 10.0), ([100.0, 0.0], [0.0, 1.0], 20.0)];
        assert_eq!(blend_node_values(&nodes, [50.0, 5.0, 0.0]), 15.0);
        assert!((blend_node_values(&nodes, [25.0, 5.0, 0.0]) - 12.5).abs() < 0.01);
        assert!((blend_node_values(&nodes, [75.0, 5.0, 0.0]) - 17.5).abs() < 0.01);
        assert!((blend_node_values(&nodes, [0.0, 5.0, 12.0]) - 10.0).abs() < 0.01);
        assert!((blend_node_values(&nodes, [100.0, 5.0, -12.0]) - 20.0).abs() < 0.01);
    }

    #[test]
    fn airborne_needs_clear_sides_and_something_below() {
        let at = [5.0, 8.0, 0.0];
        let sides = [[5.0, 7.0], [5.0, -7.0]];
        let air = |ground: &[Face], under: &[Face]| airborne_at(at, sides, &FaceIndex::new(ground), &FaceIndex::new(under));
        let water = strip_along_x(-20.0, 30.0, 0.0, |_| 0.0);
        let bank = |y: f64| strip_along_x(-20.0, 30.0, 7.0, move |_| y);
        assert_eq!(air(&[], &water), Some(8.0));
        assert_eq!(air(&bank(8.0), &water), None);
        assert_eq!(air(&bank(6.0), &water), None);
        assert_eq!(air(&bank(2.0), &water), Some(8.0));
        assert_eq!(air(&bank(20.0), &water), None);
        assert_eq!(air(&[], &[]), None);
    }

    #[test]
    fn clearance_uses_nearest_surface_below() {
        let road = strip_along_x(-20.0, 30.0, 0.0, |_| 7.0);
        let water = strip_along_x(-20.0, 30.0, 0.0, |_| 0.0);
        let deck = strip_along_x(-20.0, 30.0, 0.0, |_| 8.0);
        let faces: Vec<Face> = road.iter().chain(&water).chain(&deck).copied().collect();
        assert_eq!(clearance_above([5.0, 12.0, 0.0], &FaceIndex::new(&faces)), Some(4.0));
        assert_eq!(clearance_above([5.0, 9.0, 0.0], &FaceIndex::new(&faces)), Some(9.0));
        assert_eq!(clearance_above_roads([5.0, 12.0, 0.0], &FaceIndex::new(&faces)), Some(12.0));
    }

    #[test]
    fn under_deck_top_capped_by_drawn_height() {
        let corner = |x: f32, z: f32| [x, z, 30.0, 10.0 + (x / 5.0).max(0.0)];
        let decks = Decks::new(vec![[corner(0.0, -5.0), corner(20.0, -5.0), corner(20.0, 5.0)], [corner(0.0, -5.0), corner(20.0, 5.0), corner(0.0, 5.0)]]);
        let square = |x: f32, z: f32| vec![[x - 3.0, z - 3.0], [x + 3.0, z - 3.0], [x + 3.0, z + 3.0], [x - 3.0, z + 3.0]];
        let top = decks.over(&square(10.0, 0.0), 0.0).unwrap();
        assert!((top - 11.4).abs() < 0.3, "{top}");
        assert_eq!(decks.over(&square(10.0, 20.0), 0.0), None);
        assert!(decks.over(&square(10.0, 0.0), 30.0).is_some());
        assert_eq!(decks.over(&square(10.0, 0.0), 40.0), None);
    }

    #[test]
    fn huge_outline_only_probed_where_decks_exist() {
        let corner = |x: f32, z: f32| [x, z, 30.0, 10.0 + (x / 5.0).max(0.0)];
        let decks = Decks::new(vec![
            [corner(0.0, -5.0), corner(20.0, -5.0), corner(20.0, 5.0)],
            [corner(0.0, -5.0), corner(20.0, 5.0), corner(0.0, 5.0)],
        ]);
        let rect = |x0: f32, x1: f32, z0: f32, z1: f32| vec![[x0, z0], [x1, z0], [x1, z1], [x0, z1]];
        let huge = rect(-872_000.0, 872_000.0, -98_000.0, 98_000.0);
        let started = std::time::Instant::now();
        let top = decks.over(&huge, 0.0).unwrap();
        assert!(started.elapsed().as_secs_f32() < 1.0, "{:?}", started.elapsed());
        assert!((top - 9.8).abs() < 0.3, "{top}");
        let started = std::time::Instant::now();
        let _ = decks.over(&rect(f32::MIN, f32::MAX, -10.0, 10.0), 0.0);
        assert_eq!(decks.over(&rect(-f32::INFINITY, f32::INFINITY, 100.0, 120.0), 0.0), None);
        assert!(started.elapsed().as_secs_f32() < 1.0, "{:?}", started.elapsed());
        let rings = [
            rect(7.0, 13.0, -3.0, 3.0),
            rect(-30.0, 50.0, -40.0, 40.0),
            rect(18.5, 25.0, 4.0, 9.0),
            rect(-5.0, 1.0, 4.9, 30.0),
        ];
        for ring in rings {
            let [mut x0, mut x1, mut z0, mut z1] = [f32::MAX, f32::MIN, f32::MAX, f32::MIN];
            for &[x, z] in &ring {
                (x0, x1, z0, z1) = (x0.min(x), x1.max(x), z0.min(z), z1.max(z));
            }
            let bridge_rise_on_line = decks.over_by_walk(&ring, 0.0, [x0, x1, z0, z1]);
            assert_eq!(decks.over_by_cells(&ring, 0.0, [x0, x1, z0, z1]), bridge_rise_on_line, "{ring:?}");
            assert_eq!(decks.over(&ring, 0.0), bridge_rise_on_line, "{ring:?}");
        }
    }

    #[test]
    fn bridge_model_lowered_with_its_deck() {
        let corner = |x: f32, z: f32| [x, z, 54.0, 0.0];
        let decks = Decks::new(vec![[corner(0.0, -5.0), corner(20.0, -5.0), corner(20.0, 5.0)]]);
        let ring = vec![[8.0, 7.0], [12.0, 7.0], [12.0, 11.0], [8.0, 11.0]];
        let pier = |bridge: bool| Building { rings: vec![ring.clone()], height: 59.0, base: 0.0, kind: crate::world::BuildingKind::Landmark, uid: 1, ground: -5.0, bridge };
        let mut part = pier(true);
        decks.fit(&mut part);
        assert_eq!(part.height, 0.0);
        let mut part = pier(false);
        decks.fit(&mut part);
        assert_eq!(part.height, 59.0);
        let corner = |x: f32, z: f32| [x, z, 9.0, 3.0];
        let decks = Decks::new(vec![[corner(0.0, -5.0), corner(20.0, -5.0), corner(20.0, 5.0)]]);
        let mut tower = Building { ground: 6.0, height: 19.0, ..pier(true) };
        decks.fit(&mut tower);
        assert_eq!(tower.height, 19.0);
    }

    #[test]
    fn tile_bytes_sorted_low_first_with_band_ends() {
        let mut faces = strip_along_x(-600.0, 600.0, 0.0, |_| 0.0);
        faces.extend(strip_along_x(-600.0, 600.0, 10.0, |_| 7.0));
        let bytes = single_tile_bytes(&faces, (0.0, 10.0));
        let vertices = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
        assert_eq!(bytes.len(), 8 + 4 * DRAW_BANDS + vertices * TileWriter::VERTEX_BYTES);
        assert_eq!(vertices % 3, 0);
        let last_end = u32::from_le_bytes(bytes[8 + 4 * (DRAW_BANDS - 1)..8 + 4 * DRAW_BANDS].try_into().unwrap()) as usize;
        assert_eq!(last_end, vertices);
        let heights: Vec<u16> = bytes[8 + 4 * DRAW_BANDS..]
            .chunks(TileWriter::VERTEX_BYTES * 3)
            .map(|t| [0, 1, 2].map(|i| u16::from_le_bytes([t[i * TileWriter::VERTEX_BYTES + 4], t[i * TileWriter::VERTEX_BYTES + 5]])).iter().copied().max().unwrap())
            .collect();
        assert!(heights.contains(&700));
        let flags: HashSet<u8> = bytes[8 + 4 * DRAW_BANDS..].chunks(TileWriter::VERTEX_BYTES).map(|v| v[9]).collect();
        assert_eq!(flags, HashSet::from([0, FLAG_SIDE, FLAG_SIDE | FLAG_BOTTOM]));
    }

    #[test]
    fn over_water_flag_marked_and_stop_respected() {
        let temp = crate::test_dir::TempDir::new();
        let dir = temp.path.clone();
        let mut faces = strip_along_x(-600.0, 600.0, 0.0, |_| 0.0);
        faces.extend(strip_along_x(-600.0, 600.0, 40.0, |_| 7.0));
        let tile = tile::tile_of(0.0, 40.0, FILE_ZOOM);
        let folder = dir.join(FOLDER).join(tile[0].to_string());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("{}.bin", tile[1])), gzip_bytes(&single_tile_bytes(&faces, (0.0, 40.0))).unwrap()).unwrap();
        std::fs::write(dir.join(FOLDER).join("index.json"), serde_json::to_vec(&[(tile[0], tile[1])]).unwrap()).unwrap();
        let read = || gunzip_bytes(&std::fs::read(folder.join(format!("{}.bin", tile[1]))).unwrap()).unwrap();
        let before = read();
        assert!(!mark_water(&dir, &|x, _| x > 50.0, &AtomicBool::new(true), &mut |_| {}).unwrap());
        assert_eq!(read(), before, "stopped: nothing marked");
        assert!(mark_water(&dir, &|x, _| x > 50.0, &AtomicBool::new(false), &mut |_| {}).unwrap());
        let bytes = read();
        let triangles: Vec<&[u8]> = bytes[8 + 4 * DRAW_BANDS..].chunks(3 * TileWriter::VERTEX_BYTES).collect();
        assert!(triangles.iter().any(|t| t[9] & FLAG_OVER_WATER != 0));
        assert!(triangles.iter().any(|t| t[9] & FLAG_OVER_WATER == 0));
    }

    #[test]
    fn chord_rise_needs_two_descents() {
        assert_eq!(chord_rise(Vec::new()), 0.0);
        assert_eq!(chord_rise(vec![(10.0, 100.0)]), 0.0);
        assert_eq!(chord_rise(vec![(10.0, 0.0), (10.0, 0.0)]), 0.0);
    }

    #[test]
    fn blend_without_nodes_means_not_raised() {
        assert_eq!(blend_node_values(&[], [0.0, 0.0, 0.0]), f32::MAX);
    }

    #[test]
    fn sample_deck_outside_and_degenerate() {
        let tri: DeckTri = [[0.0, 0.0, 10.0, 2.0], [10.0, 0.0, 10.0, 2.0], [0.0, 10.0, 10.0, 2.0]];
        assert_eq!(sample_deck(&tri, 20.0, 20.0), None);
        assert_eq!(sample_deck(&tri, 0.0, 0.0), Some([10.0, 2.0]));
        let flat: DeckTri = [[0.0, 0.0, 1.0, 1.0]; 3];
        assert_eq!(sample_deck(&flat, 0.0, 0.0), None);
    }

    #[test]
    fn band_ends_of_nothing_and_outward_direction() {
        let (ends, total) = band_ends(&[]);
        assert_eq!(total, 0);
        assert!(ends.iter().all(|&end| end == 0));
        // 邊沿 +x、第三角在 +z 一側，外向應指向 -z。
        assert_eq!(outward_normal([0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [5.0, 0.0, 4.0]), [0.0, -1.0]);
        assert_eq!(ring_bounds(&[]), [f32::MAX, f32::MIN, f32::MAX, f32::MIN]);
    }
}
