//! 地點的到達方式。
//!
//! 導航最終要落到一個路線真正走得到的地圖節點。服務區提供的加油、休息等設施，
//! 必須讓路線實際經過該服務區，而不是只把終點放在附近某個節點：做法是找最貼近
//! 地點的那條車道，沿它走到路線較後才抵達的一端。
//!
//! 候選車道有三種來源：地點所屬 prefab 自身由入口通往出口的通道；服務區地面上
//! 遊戲自帶的隱形或私人道路（例如加油站的油泵可能只是鋪面上的孤島，彼此相連
//! 卻不接外邊，靠這些車道從旁經過）；以及路面與服務區地面相接的普通道路——
//! 這類道路可能緊貼地點而過，但它最近的節點卻離地點很遠。
//!
//! 哪一端才是「較後抵達」的一端，地圖本身未必說得清：雙向道路旁要看貨車實際
//! 從哪個方向來。因此地點同時保留兩端（見 [`WayIn`]），由實際規劃的路線決定。

use std::collections::{HashMap, HashSet};

use crate::geometry::{self, Point, distance};
use crate::routing::Graph;
use crate::sector::ItemData;
use crate::surface::service::Area;
use crate::world::{Definitions, Map, RoadClass};

/// 一個路網至少要有多少節點，才算貨車真的能在上面行駛，而非與世隔絕的一小截路。
const MIN_NETWORK_NODES: usize = 200;
/// 車道與服務區的空間索引格邊長，單位米。
const GRID_STEP: f32 = 64.0;
/// 地點離服務區設施位置多遠以內，仍視為屬於該服務區，單位米。
/// 加油站的圖示通常落在油泵群的中央，故需要這段容許距離。
const AREA_REACH: f32 = 64.0;

/// 遊戲自帶、但不在地圖上畫成道路的車道：隱形道路或私人道路。
pub struct Lane {
    pub ends: [u64; 2],
    pub line: Vec<Point>,
}

/// 路線前往某地點時採用的節點，以及經過該地點的車道的另一端（如有）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WayIn {
    pub node: u64,
    pub also: Option<u64>,
}

/// 一個 prefab 由其中一端通往另一端的通道，即遊戲 GPS 採用的走法。
pub struct Through {
    pub from: u64,
    pub to: u64,
    pub line: Vec<Point>,
}

/// 已整理好、可供查詢的服務區地面。
struct ServiceGround {
    /// 設施位置（加油、休息等），平面座標。
    anchors: Vec<Point>,
    /// 地面輪廓的各個環，平面座標。
    outlines: Vec<Vec<Point>>,
    /// 輪廓的外接範圍 [最小 x, 最小 z, 最大 x, 最大 z]。
    extent: [f32; 4],
    /// 路面與這片地面相接的道路。
    meeting_roads: Vec<Lane>,
}

impl ServiceGround {
    fn prepare(area: &Area, lookup_road: &impl Fn(u32) -> Option<Lane>) -> Self {
        let outlines: Vec<Vec<Point>> = area
            .rings
            .iter()
            .map(|ring| ring.iter().map(|p| [p[0] as f32, p[2] as f32]).collect())
            .collect();
        let mut extent = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in outlines.iter().flatten() {
            extent = [
                extent[0].min(p[0]),
                extent[1].min(p[1]),
                extent[2].max(p[0]),
                extent[3].max(p[1]),
            ];
        }
        Self {
            anchors: area.points.iter().map(|p| [p[0] as f32, p[1] as f32]).collect(),
            outlines,
            extent,
            meeting_roads: area.roads.iter().filter_map(|&item| lookup_road(item)).collect(),
        }
    }

    /// 某點是否落在這片地面之內（射線奇偶判定，逐環累計）。
    fn covers(&self, at: Point) -> bool {
        let [x0, z0, x1, z1] = self.extent;
        if at[0] < x0 || at[0] > x1 || at[1] < z0 || at[1] > z1 {
            return false;
        }
        let mut inside = false;
        for ring in &self.outlines {
            for i in 0..ring.len() {
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                if (a[1] > at[1]) != (b[1] > at[1])
                    && at[0] < a[0] + (at[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
                {
                    inside = !inside;
                }
            }
        }
        inside
    }

    /// 某點離最近一個設施位置有多遠。
    fn anchor_gap(&self, at: Point) -> f32 {
        self.anchors.iter().map(|p| distance(*p, at)).fold(f32::MAX, f32::min)
    }
}

/// 一條折線離某點最近能到多近（逐點量度）。
fn closest_gap(line: &[Point], at: Point) -> f32 {
    line.iter().map(|p| distance(*p, at)).fold(f32::MAX, f32::min)
}

/// 某點所屬的空間索引格。
fn grid_key(at: Point) -> (i32, i32) {
    ((at[0] / GRID_STEP).floor() as i32, (at[1] / GRID_STEP).floor() as i32)
}

/// 某個外接範圍覆蓋到的全部索引格，逐列產生。
fn keys_covering(extent: [f32; 4]) -> impl Iterator<Item = (i32, i32)> {
    let (x0, z0) = grid_key([extent[0], extent[1]]);
    let (x1, z1) = grid_key([extent[2], extent[3]]);
    (x0..=x1).flat_map(move |x| (z0..=z1).map(move |z| (x, z)))
}

/// 由一組索引格收集編號，排序去重後回傳，保證查詢次序穩定。
fn gather_sorted(index: &HashMap<(i32, i32), Vec<u32>>, keys: impl Iterator<Item = (i32, i32)>) -> Vec<u32> {
    let mut found: Vec<u32> = keys
        .flat_map(|key| index.get(&key).into_iter().flatten().copied())
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// 路線走得到的範圍，以及穿過各服務區的車道。
pub struct Access<'a> {
    routing: &'a Graph,
    /// 由所在路網出發，到每個可達節點所需時間，單位秒。
    arrival: HashMap<u32, f32>,
    hidden_lanes: Vec<Lane>,
    lanes_by_cell: HashMap<(i32, i32), Vec<u32>>,
    areas: Vec<ServiceGround>,
    areas_by_cell: HashMap<(i32, i32), Vec<u32>>,
}

impl<'a> Access<'a> {
    pub fn new(map: &Map, definitions: &Definitions, graph: &'a Graph, areas: &[Area]) -> Self {
        // 先挑出地圖上隱形或禁行車輛、但非鐵路、非秘密的道路，作為服務區車道。
        let mut lanes = Vec::new();
        for item in &map.items {
            let ItemData::Road { flags, look, start_node, end_node, .. } = &item.data else { continue };
            let Some(look) = definitions.road_looks.get(look) else { continue };
            if flags.secret || look.class == RoadClass::Rail || !(look.invisible || look.no_vehicles) {
                continue;
            }
            let (Some(start), Some(end)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else { continue };
            lanes.push(Lane { ends: [*start_node, *end_node], line: geometry::road_curve(start, end) });
        }
        // 按物件編號取回一條道路的車道，供服務區相接道路使用。
        let lookup_road = |item: u32| {
            let ItemData::Road { start_node, end_node, .. } = &map.items.get(item as usize)?.data else { return None };
            let (start, end) = (map.nodes.get(start_node)?, map.nodes.get(end_node)?);
            Some(Lane { ends: [*start_node, *end_node], line: geometry::road_curve(start, end) })
        };
        Self::assemble(graph, MIN_NETWORK_NODES, lanes, areas, &lookup_road)
    }

    fn assemble(
        graph: &'a Graph,
        network_floor: usize,
        lanes: Vec<Lane>,
        areas: &[Area],
        lookup_road: &impl Fn(u32) -> Option<Lane>,
    ) -> Self {
        // 每個夠大的路網各跑一次計時，節點保留最先算到的時間。
        let mut arrival: HashMap<u32, f32> = HashMap::new();
        for hub in graph.networks(network_floor) {
            for (node, time) in graph.times(hub, f32::MAX, false) {
                arrival.entry(node).or_insert(time);
            }
        }
        // 車道按其折線經過的索引格登記。
        let mut lanes_by_cell: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (index, lane) in lanes.iter().enumerate() {
            let cells: HashSet<(i32, i32)> = lane.line.iter().map(|p| grid_key(*p)).collect();
            for key in cells {
                lanes_by_cell.entry(key).or_default().push(index as u32);
            }
        }
        // 服務區按其外接範圍覆蓋的索引格登記。
        let grounds: Vec<ServiceGround> = areas.iter().map(|area| ServiceGround::prepare(area, lookup_road)).collect();
        let mut areas_by_cell: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (index, ground) in grounds.iter().enumerate() {
            for key in keys_covering(ground.extent) {
                areas_by_cell.entry(key).or_default().push(index as u32);
            }
        }
        Self { routing: graph, arrival, hidden_lanes: lanes, lanes_by_cell, areas: grounds, areas_by_cell }
    }

    /// 由路網到地圖節點 `uid` 所需時間（秒）；路線走不到則為 `None`。
    fn arrival_of(&self, uid: u64) -> Option<f32> {
        self.arrival.get(&self.routing.node(uid)?).copied()
    }

    /// 路線是否由某個路網走得到地圖節點 `uid`。
    pub fn reaches(&self, uid: u64) -> bool {
        self.arrival_of(uid).is_some()
    }

    /// 某點所屬的服務區：在容許距離內或地面之內、設施位置最近的一個。
    fn area_for(&self, at: Point) -> Option<&ServiceGround> {
        let (x, z) = grid_key(at);
        let reach = (AREA_REACH / GRID_STEP).ceil() as i32;
        let keys = (x - reach..=x + reach).flat_map(|x| (z - reach..=z + reach).map(move |z| (x, z)));
        gather_sorted(&self.areas_by_cell, keys)
            .iter()
            .map(|&ground| &self.areas[ground as usize])
            .map(|ground| (ground, ground.anchor_gap(at)))
            .filter(|&(ground, gap)| gap <= AREA_REACH || ground.covers(at))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(ground, _)| ground)
    }

    /// 路線前往服務區地點 `at` 的走法：沿最貼近它的車道——可以是它所屬 prefab
    /// 的通道（`through`）、服務區地面上的車道；若 prefab 與道路的接點
    /// （`ends`，只含路線走得到的）更近，則直接去接點。三者取最近者。
    pub fn way_in(&self, at: Point, ends: &[(u64, Point)], through: &[Through]) -> Option<WayIn> {
        let via_prefab = through
            .iter()
            .filter(|lane| self.reaches(lane.from) && self.reaches(lane.to))
            .map(|lane| (closest_gap(&lane.line, at), WayIn { node: lane.to, also: Some(lane.from) }));
        let via_joint = ends.iter().map(|&(node, there)| (distance(at, there), WayIn { node, also: None }));
        via_prefab
            .chain(via_joint)
            .chain(self.lane_past(at))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, way)| way)
    }

    /// 經過 `at` 所屬服務區地面、最貼近 `at` 的車道（或與地面相接的道路中
    /// 最貼近的一條）：回傳它離 `at` 的距離與其兩端，路線較後抵達的一端排先。
    /// `at` 不在任何服務區、或沒有車道經過時為 `None`。
    pub fn lane_past(&self, at: Point) -> Option<(f32, WayIn)> {
        let ground = self.area_for(at)?;
        // 只看地面上的車道：折線至少一點落在地面之內，距離以地面內的點量度。
        let mut candidates: Vec<(f32, &Lane)> = gather_sorted(&self.lanes_by_cell, keys_covering(ground.extent))
            .iter()
            .map(|&lane| &self.hidden_lanes[lane as usize])
            .filter_map(|lane| {
                let nearest = lane
                    .line
                    .iter()
                    .filter(|p| ground.covers(**p))
                    .map(|p| distance(*p, at))
                    .min_by(f32::total_cmp)?;
                Some((nearest, lane))
            })
            .collect();
        // 與地面相接的道路一併考慮，距離以整條折線量度。
        candidates.extend(ground.meeting_roads.iter().map(|road| (closest_gap(&road.line, at), road)));
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        candidates.iter().find_map(|&(nearest, lane)| {
            let [start, end] = lane.ends;
            let way = match (self.arrival_of(start), self.arrival_of(end)) {
                (Some(a), Some(b)) if b >= a => WayIn { node: end, also: Some(start) },
                (Some(_), Some(_)) => WayIn { node: start, also: Some(end) },
                (Some(_), None) => WayIn { node: start, also: None },
                (None, Some(_)) => WayIn { node: end, also: None },
                (None, None) => return None,
            };
            Some((nearest, way))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::{Kind, Node, Way};

    fn make_road(from: u32, to: u32, item: u32, class: RoadClass, invisible: bool) -> [Way; 2] {
        let length = 100.0;
        let way = |from, to| Way { from, to, item, length, class, kind: Kind::Road, minutes: 0.0, invisible, private: false };
        [way(from, to), way(to, from)]
    }

    fn make_link(from: u32, to: u32, item: u32) -> Way {
        Way { from, to, item, length: 100.0, class: RoadClass::Local, kind: Kind::Junction, minutes: 0.0, invisible: false, private: false }
    }

    /// 一條高速公路向東 0 → 1 → 2 再繞回，出口 1 → 3，鋪面上 z 100..200 有車道
    /// 3 — 4 — 5，回程 5 → 2；另有一條與世隔絕的道路 6 — 7。
    fn station_graph() -> Graph {
        let at = |uid: u64, x: f32, z: f32| Node { uid, x, z };
        let nodes = vec![
            at(10, 0.0, 0.0),
            at(11, 400.0, 0.0),
            at(12, 1000.0, 0.0),
            at(13, 500.0, 150.0),
            at(14, 700.0, 150.0),
            at(15, 900.0, 150.0),
            at(16, 700.0, 180.0),
            at(17, 700.0, 190.0),
        ];
        let mut ways = vec![make_link(0, 1, 0), make_link(1, 2, 1), make_link(2, 0, 2), make_link(1, 3, 3), make_link(5, 2, 4)];
        ways.extend(make_road(3, 4, 5, RoadClass::Minor, true));
        ways.extend(make_road(4, 5, 6, RoadClass::Minor, true));
        ways.extend(make_road(6, 7, 7, RoadClass::Local, false));
        Graph::new(nodes, ways)
    }

    fn paving_area() -> Area {
        Area {
            points: vec![[650.0, 170.0]],
            rings: vec![vec![[450.0, 0.0, 100.0], [950.0, 0.0, 100.0], [950.0, 0.0, 200.0], [450.0, 0.0, 200.0]]],
            roads: Vec::new(),
        }
    }

    /// 不查任何道路物件的 `Access`。
    fn plain_access<'a>(graph: &'a Graph, lanes: Vec<Lane>, areas: &[Area]) -> Access<'a> {
        Access::assemble(graph, 3, lanes, areas, &|_| None)
    }

    fn station_lanes() -> Vec<Lane> {
        vec![
            Lane { ends: [13, 14], line: vec![[500.0, 150.0], [600.0, 150.0], [700.0, 150.0]] },
            Lane { ends: [14, 15], line: vec![[700.0, 150.0], [800.0, 150.0], [900.0, 150.0]] },
        ]
    }

    #[test]
    fn a_station_of_islands_is_reached_along_the_lane_past_it_to_the_lanes_far_end() {
        let graph = station_graph();
        let access = plain_access(&graph, station_lanes(), &[paving_area()]);
        // 最貼近車道的第一段：去它路線較後抵達的一端，經過油泵。
        let way = |at| access.lane_past(at).map(|(_, way)| way);
        assert_eq!(way([650.0, 170.0]), Some(WayIn { node: 14, also: Some(13) }));
        assert_eq!(way([850.0, 170.0]), Some(WayIn { node: 15, also: Some(14) }));
    }

    #[test]
    fn what_a_service_area_offers_is_reached_along_the_nearest_lane_of_its_prefab_or_its_ground() {
        let graph = station_graph();
        let bare = plain_access(&graph, Vec::new(), &[paving_area()]);
        let access = plain_access(&graph, station_lanes(), &[paving_area()]);
        // prefab 的通道 3 到 5 正好經過地點：去出口，越過地面上的車道。
        let through = [Through { from: 13, to: 15, line: vec![[500.0, 170.0], [700.0, 170.0], [900.0, 170.0]] }];
        let ends = [(13, [500.0, 150.0]), (15, [900.0, 150.0])];
        assert_eq!(access.way_in([700.0, 170.0], &ends, &through), Some(WayIn { node: 15, also: Some(13) }));
        // 通道起點是路線走不到的地方時，不採用該通道。
        let cut_off = [Through { from: 16, to: 15, line: through[0].line.clone() }];
        assert_eq!(access.way_in([700.0, 175.0], &ends, &cut_off), Some(WayIn { node: 14, also: Some(13) }));
        // 地面沒有車道、prefab 沒有通道：去它與道路的接點。
        assert_eq!(bare.way_in([520.0, 170.0], &ends, &[]), Some(WayIn { node: 13, also: None }));
    }

    #[test]
    fn a_road_that_meets_the_ground_is_gone_along_past_the_place_whose_nearest_node_is_far() {
        let graph = station_graph();
        let road = |item: u32| (item == 7).then(|| Lane { ends: [14, 15], line: vec![[700.0, 90.0], [800.0, 90.0], [900.0, 90.0]] });
        let area = Area { roads: vec![7], ..paving_area() };
        let access = Access::assemble(&graph, 3, Vec::new(), &[area], &road);
        assert_eq!(access.lane_past([800.0, 120.0]).map(|(_, way)| way), Some(WayIn { node: 15, also: Some(14) }));
    }

    #[test]
    fn it_only_goes_by_the_lanes_on_the_places_own_ground() {
        let graph = station_graph();
        // 一條不在鋪面上、但更近的車道。
        let mut with_other = station_lanes();
        with_other.insert(0, Lane { ends: [16, 17], line: vec![[640.0, 95.0], [660.0, 95.0]] });
        let access = plain_access(&graph, with_other, &[paving_area()]);
        assert_eq!(access.lane_past([650.0, 110.0]).map(|(_, way)| way.node), Some(14));
        // 那裡沒有服務區：無從判斷。
        assert_eq!(access.lane_past([5000.0, 5000.0]), None);
    }

    #[test]
    fn what_a_route_gets_to_is_a_road_networks() {
        let graph = station_graph();
        let reach = plain_access(&graph, Vec::new(), &[]);
        assert!(reach.reaches(10) && reach.reaches(14) && !reach.reaches(16));
        assert!(!reach.reaches(99));
        // 與世隔絕的車道不採用。
        let cut_off = vec![Lane { ends: [16, 17], line: vec![[640.0, 170.0], [660.0, 170.0]] }];
        assert_eq!(plain_access(&graph, cut_off, &[paving_area()]).lane_past([650.0, 170.0]), None);
    }

    #[test]
    fn no_candidates_at_all_means_no_way_in() {
        let graph = station_graph();
        let access = plain_access(&graph, Vec::new(), &[]);
        assert_eq!(access.way_in([650.0, 170.0], &[], &[]), None);
        assert_eq!(access.lane_past([650.0, 170.0]), None);
    }
}
