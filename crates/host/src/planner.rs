//! 頁面用的自家路線規劃（按下出發前提供的候選路線，形式如地圖應用的路線指示）。
//! 規劃在獨立執行緒進行，依據所示地圖的路網圖（`route-graph.bin`，位於圖磚旁，
//! 每幅地圖只讀一次）；頁面的請求編號會隨路線一併送回。每條路線的地圖節點都會保留，
//! 以便把玩家選定的一條交給遊戲導航。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use yestplay_mapdata::routing::{self, Graph, Kind, Plan};

use crate::handover::Hold;

/// 最多提供的路線數。
const MAX_OFFERED: usize = 3;
/// 路線起點離貨車的最遠距離（米）：取此範圍內前方最近的節點。
const START_RADIUS: f32 = 150.0;
/// 貨車離道路心線多遠仍算在該路上（米）：涵蓋高速公路雙向行車道及其間距。
const ON_ROAD_TOLERANCE: f32 = 30.0;
/// 道路方向與貨車朝向的最大夾角餘弦（60 度；彎道的弦，非橫過的路）。
const MIN_HEADING_COS: f32 = 0.5;
/// 找不到路線前，最多嘗試的起點數（最可能者先）。
const START_ATTEMPTS: usize = 4;

/// 一份請求：貨車位置與朝向、目的地地圖節點；帶 `stop_uids` 時改為查詢逐站停靠的增時。
struct RequestJob {
    request_id: u32,
    graph_path: PathBuf,
    /// 地圖城鎮間比例（見 `Graph::with_scale`）。
    map_scale: f32,
    truck_x: f32,
    truck_z: f32,
    /// 貨車朝向（地面向量：x 向東、z 向南）。
    heading_vec: [f32; 2],
    dest_uid: u64,
    /// 目的地旁路段的另一端：路線以較後抵達的一端為終點。
    alt_uid: Option<u64>,
    stop_uids: Option<Vec<u64>>,
}

/// 一份請求規劃出的路線：每條的地圖節點（依序）、可固定路線的位置與座標，及給頁面的訊息。
pub struct Planned {
    pub id: u32,
    pub routes: Vec<Vec<u64>>,
    /// 每條路線各節點可否以途經點固定（見 handover.rs）。
    pub roads: Vec<Vec<Hold>>,
    /// 每條路線各節點的位置（米：x 向東、z 向南；供記錄）。
    pub positions: Vec<Vec<[f32; 2]>>,
    pub message: String,
}

/// 路線規劃器：送出請求，在背景執行緒規劃，取回最新結果。
pub struct Planner {
    requests: Sender<RequestJob>,
    answers: Receiver<Planned>,
    detour_answers: Receiver<String>,
    /// 上一份請求的路線（依其清單次序）：玩家選定的一條交給遊戲。
    pub last: Option<Planned>,
}

impl Planner {
    pub fn start() -> Self {
        let (requests, incoming) = mpsc::channel::<RequestJob>();
        let (answer_tx, answers) = mpsc::channel();
        let (detour_tx, detour_answers) = mpsc::channel();
        std::thread::spawn(move || planner_worker(incoming, answer_tx, detour_tx));
        Self { requests, answers, detour_answers, last: None }
    }

    /// 查詢由貨車位置（`x`、`z`、遊戲圈數表示的 `heading`）前往地圖節點 `to` 的路線；
    /// 若路線較後才抵達 `also`，則以該端為終點。地圖位於 `maps`/`folder`。
    pub fn ask(&self, id: u32, maps: &Path, folder: &str, (x, z, heading): (f32, f32, f32), to: u64, also: Option<u64>) {
        let Some((graph, scale)) = locate_graph(&maps.join(folder)) else {
            crate::log!("routes: the map {folder} has no road graph (built before YestPlay had one)");
            return;
        };
        self.enqueue(id, graph, scale, x, z, heading, to, also, None);
    }

    /// 查詢前往 `to` 途中逐一停靠 `stops`（地圖節點）各自增加的時間。
    pub fn ask_detours(
        &self,
        id: u32,
        maps: &Path,
        folder: &str,
        (x, z, heading): (f32, f32, f32),
        to: u64,
        stops: Vec<u64>,
    ) {
        let Some((graph, scale)) = locate_graph(&maps.join(folder)) else { return };
        self.enqueue(id, graph, scale, x, z, heading, to, None, Some(stops));
    }

    fn enqueue(
        &self,
        id: u32,
        graph: PathBuf,
        scale: f32,
        x: f32,
        z: f32,
        heading: f32,
        to: u64,
        also: Option<u64>,
        stops: Option<Vec<u64>>,
    ) {
        let turn = heading * std::f32::consts::TAU;
        let heading_vec = [-turn.sin(), -turn.cos()];
        let job = RequestJob {
            request_id: id,
            graph_path: graph,
            map_scale: scale,
            truck_x: x,
            truck_z: z,
            heading_vec,
            dest_uid: to,
            alt_uid: also,
            stop_uids: stops,
        };
        let _ = self.requests.send(job);
    }

    /// 自上次查詢後已算好的繞道結果，交給頁面。
    pub fn detours(&self) -> Option<String> {
        self.detour_answers.try_iter().last()
    }

    /// 自上次查詢後已規劃的路線，交給頁面。
    pub fn answer(&mut self) -> Option<String> {
        let planned = self.answers.try_iter().last()?;
        let message = planned.message.clone();
        self.last = Some(planned);
        Some(message)
    }
}

/// 背景執行緒：同一類請求只處理最新一份（玩家改選地點時頁面會重問），
/// 路線請求先於停靠查詢；路網圖按地圖只讀一次，換圖才重讀。
fn planner_worker(
    incoming: Receiver<RequestJob>,
    answer_tx: Sender<Planned>,
    detour_tx: Sender<String>,
) {
    let mut loaded: Option<(PathBuf, Arc<Graph>)> = None;
    while let Ok(first) = incoming.recv() {
        let mut newest_routes: Option<RequestJob> = None;
        let mut newest_stops: Option<RequestJob> = None;
        for job in std::iter::once(first).chain(incoming.try_iter()) {
            if job.stop_uids.is_some() {
                newest_stops = Some(job);
            } else {
                newest_routes = Some(job);
            }
        }
        for job in newest_routes.into_iter().chain(newest_stops) {
            if loaded.as_ref().is_none_or(|(path, _)| *path != job.graph_path) {
                loaded = load_graph(&job.graph_path, job.map_scale)
                    .map(|graph| (job.graph_path.clone(), Arc::new(graph)));
            }
            let delivered = match &job.stop_uids {
                Some(stops) => {
                    let seconds = loaded
                        .as_ref()
                        .map(|(_, graph)| detour_seconds(graph, &job, stops))
                        .unwrap_or_default();
                    let message =
                        serde_json::json!({ "type": "detours", "id": job.request_id, "seconds": seconds });
                    detour_tx.send(message.to_string()).is_ok()
                }
                None => {
                    let planned = match &loaded {
                        Some((_, graph)) => build_plan(graph, &job),
                        None => empty_plan(job.request_id),
                    };
                    answer_tx.send(planned).is_ok()
                }
            };
            if !delivered {
                return;
            }
        }
    }
}

/// 無路線時的空結果（訊息仍帶請求編號，頁面據此對應）。
fn empty_plan(id: u32) -> Planned {
    Planned {
        id,
        routes: Vec::new(),
        roads: Vec::new(),
        positions: Vec::new(),
        message: routes_payload(id, None),
    }
}

/// 地圖資料夾內的路網圖位置（由 `map.json` 的 `tiles` 指向）與城鎮間比例
/// （`scale` 為 `null` 或缺失時用 ETS2 預設，與駕駛室一致）。
fn locate_graph(folder: &Path) -> Option<(PathBuf, f32)> {
    let raw = std::fs::read(folder.join("map.json")).ok()?;
    let manifest: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let tiles = manifest.get("tiles")?.as_str()?;
    let path = folder.join(tiles).join(routing::FILE);
    let scale = match manifest.get("scale").and_then(serde_json::Value::as_f64) {
        Some(value) => value as f32,
        None => routing::DEFAULT_SCALE,
    };
    if path.is_file() { Some((path, scale)) } else { None }
}

fn load_graph(path: &Path, scale: f32) -> Option<Graph> {
    let started = std::time::Instant::now();
    let file = std::fs::File::open(path).ok()?;
    match Graph::read(&mut std::io::BufReader::new(file)) {
        Ok(graph) => {
            crate::log!("routes: road graph read in {:.1?}: {} nodes", started.elapsed(), graph.nodes.len());
            Some(graph.with_scale(scale))
        }
        Err(e) => {
            crate::log!("routes: road graph unreadable: {e}");
            None
        }
    }
}

fn build_plan(graph: &Graph, job: &RequestJob) -> Planned {
    let Some(dest) = graph.node(job.dest_uid) else { return empty_plan(job.request_id) };
    let started = std::time::Instant::now();
    // 由最可能的起點逐一試：被道路隔開的起點（例如高速公路上方的隱藏路）到不了任何地方，
    // 便改試下一個，最多試 START_ATTEMPTS 個。
    let alt = job.alt_uid.and_then(|uid| graph.node(uid));
    let mut offered = Vec::new();
    for from in start_candidates(graph, job).into_iter().take(START_ATTEMPTS) {
        let target = match alt {
            Some(other) => graph.further_end(from, dest, other),
            None => dest,
        };
        offered = graph.routes(from, target, MAX_OFFERED);
        if !offered.is_empty() {
            break;
        }
    }
    crate::log!("routes: {} planned in {:.1?}", offered.len(), started.elapsed());
    let routes: Vec<Vec<u64>> = offered.iter().map(|(_, route)| route_uids(graph, route)).collect();
    let hold_of = |uid: u64| match graph.node(uid) {
        Some(n) if graph.road_piece(n) => Hold::Road,
        _ => Hold::No,
    };
    let mut roads = Vec::with_capacity(routes.len());
    let mut positions = Vec::with_capacity(routes.len());
    for nodes in &routes {
        roads.push(nodes.iter().map(|&uid| hold_of(uid)).collect());
        positions.push(
            nodes
                .iter()
                .map(|&uid| match graph.node(uid) {
                    Some(n) => [graph.nodes[n as usize].x, graph.nodes[n as usize].z],
                    None => [0.0; 2],
                })
                .collect(),
        );
    }
    let message = routes_payload(job.request_id, Some((graph, &offered)));
    Planned { id: job.request_id, routes, roads, positions, message }
}

/// 逐一停靠 `stops` 為行程增加的秒數（地圖地面時間；`None` 表示未知）。
/// 未知節點不消耗已知節點的結果次序。
fn detour_seconds(graph: &Graph, job: &RequestJob, stops: &[u64]) -> Vec<Option<f32>> {
    let first_start = start_candidates(graph, job).first().copied();
    let (Some(from), Some(dest)) = (first_start, graph.node(job.dest_uid)) else {
        return vec![None; stops.len()];
    };
    let resolved: Vec<Option<u32>> = stops.iter().map(|&uid| graph.node(uid)).collect();
    let known: Vec<u32> = resolved.iter().flatten().copied().collect();
    let mut found = graph.detours(from, dest, &known).into_iter();
    resolved.iter().map(|node| node.and_then(|_| found.next().flatten())).collect()
}

/// 路線可由何處開始，最可能者排先：先是貨車正行駛的道路（順其方向）之終點，
/// 離路心線最近者先；其次是 START_RADIUS 內有道路離開的節點，前方者先、近者先；
/// 最後是最近節點。重複者只留首次出現。
fn start_candidates(graph: &Graph, job: &RequestJob) -> Vec<u32> {
    let mut ordered: Vec<u32> = Vec::new();
    let on_road = on_road_ends(graph, job).into_iter().map(|(node, _)| node);
    let nearby = nearby_starts(graph, job).into_iter().map(|(node, _)| node);
    for candidate in on_road.chain(nearby).chain(graph.nearest(job.truck_x, job.truck_z)) {
        if !ordered.contains(&candidate) {
            ordered.push(candidate);
        }
    }
    ordered
}

fn is_ahead(job: &RequestJob, x: f32, z: f32) -> bool {
    (x - job.truck_x) * job.heading_vec[0] + (z - job.truck_z) * job.heading_vec[1] > 0.0
}

/// 貨車正行駛的各條道路之終點（渡輪除外），附離路心線距離，近者先。
/// 道路須大致順貨車方向（夾角餘弦不低於 MIN_HEADING_COS，橫過的路不算），
/// 且終點仍在前方、貨車離心線不超過 ON_ROAD_TOLERANCE。
fn on_road_ends(graph: &Graph, job: &RequestJob) -> Vec<(u32, f32)> {
    let mut ends: Vec<(u32, f32)> = Vec::new();
    for way in graph.ways.iter().filter(|way| way.kind != Kind::Ferry) {
        let a = graph.nodes[way.from as usize];
        let b = graph.nodes[way.to as usize];
        let (dx, dz) = (b.x - a.x, b.z - a.z);
        let length = dx.hypot(dz);
        if dx * job.heading_vec[0] + dz * job.heading_vec[1] < MIN_HEADING_COS * length {
            continue;
        }
        if !is_ahead(job, b.x, b.z) {
            continue;
        }
        let along =
            (((job.truck_x - a.x) * dx + (job.truck_z - a.z) * dz) / (dx * dx + dz * dz).max(f32::EPSILON))
                .clamp(0.0, 1.0);
        let off = (a.x + along * dx - job.truck_x).hypot(a.z + along * dz - job.truck_z);
        if off <= ON_ROAD_TOLERANCE {
            ends.push((way.to, off));
        }
    }
    ends.sort_by(|a, b| a.1.total_cmp(&b.1));
    ends
}

/// 不在任何道路上時（停車場、場地）：START_RADIUS 內有道路離開的節點，
/// 前方者先，其次近者先；附距離。
fn nearby_starts(graph: &Graph, job: &RequestJob) -> Vec<(u32, f32)> {
    let leaves: std::collections::HashSet<u32> = graph.ways.iter().map(|way| way.from).collect();
    let mut near: Vec<(u32, bool, f32)> = Vec::new();
    for n in 0..graph.nodes.len() as u32 {
        if !leaves.contains(&n) {
            continue;
        }
        let node = graph.nodes[n as usize];
        let distance = (node.x - job.truck_x).hypot(node.z - job.truck_z);
        if distance <= START_RADIUS {
            near.push((n, !is_ahead(job, node.x, node.z), distance));
        }
    }
    near.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.total_cmp(&b.2)));
    near.into_iter().map(|(n, _, distance)| (n, distance)).collect()
}

/// 一條路線的地圖節點編號，依序排列。
fn route_uids(graph: &Graph, route: &routing::Route) -> Vec<u64> {
    let mut uids = Vec::with_capacity(route.ways.len() + 1);
    let mut ways = route.ways.iter();
    if let Some(&first) = ways.next() {
        uids.push(graph.nodes[graph.ways[first as usize].from as usize].uid);
        uids.push(graph.nodes[graph.ways[first as usize].to as usize].uid);
        for &way in ways {
            uids.push(graph.nodes[graph.ways[way as usize].to as usize].uid);
        }
    }
    uids
}

/// 路線的節點座標線（米），供頁面繪製。
fn route_line(graph: &Graph, route: &routing::Route) -> Vec<[f32; 2]> {
    let mut line: Vec<[f32; 2]> = Vec::new();
    if let Some(&first) = route.ways.first() {
        let node = graph.nodes[graph.ways[first as usize].from as usize];
        line.push([node.x, node.z]);
    }
    for &way in &route.ways {
        let node = graph.nodes[graph.ways[way as usize].to as usize];
        line.push([node.x, node.z]);
    }
    line
}

/// 交給頁面的路線訊息：長度（米）與時間（秒）皆為地圖地面值，頁面再換算遊戲比例。
fn routes_payload(id: u32, planned: Option<(&Graph, &Vec<(Plan, routing::Route)>)>) -> String {
    let mut routes: Vec<serde_json::Value> = Vec::new();
    if let Some((graph, offered)) = planned {
        for (plan, route) in offered {
            routes.push(serde_json::json!({
                "plan": plan_label(*plan),
                "length": route.length,
                "seconds": route.seconds,
                "line": route_line(graph, route),
            }));
        }
    }
    serde_json::json!({ "type": "routes", "id": id, "routes": routes }).to_string()
}

fn plan_label(plan: Plan) -> &'static str {
    match plan {
        Plan::Fastest => "fastest",
        Plan::Shortest => "shortest",
        Plan::SmallRoads => "smallRoads",
        Plan::Other => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yestplay_mapdata::routing::{Kind, Node, Way};
    use yestplay_mapdata::world::RoadClass;

    #[test]
    fn a_route_starts_ahead_of_the_truck_and_comes_as_its_nodes() {
        let nodes = (0..3).map(|n| Node { uid: 100 + n, x: n as f32 * 100.0, z: 0.0 }).collect();
        let road = |from, to, item| Way {
            from,
            to,
            item,
            length: 100.0,
            class: RoadClass::Local,
            kind: Kind::Road,
            minutes: 0.0,
            invisible: false,
            private: false,
        };
        let graph = Graph::new(nodes, vec![road(0, 1, 0), road(1, 0, 0), road(1, 2, 1), road(2, 1, 1)]);
        let turn = 0.75 * std::f32::consts::TAU;
        let job = RequestJob {
            request_id: 1,
            graph_path: PathBuf::new(),
            map_scale: routing::DEFAULT_SCALE,
            truck_x: 90.0,
            truck_z: 0.0,
            heading_vec: [-turn.sin(), -turn.cos()],
            dest_uid: 102,
            alt_uid: None,
            stop_uids: None,
        };
        assert_eq!(start_candidates(&graph, &job).first(), Some(&1));
        let result = build_plan(&graph, &job);
        assert_eq!(result.routes, vec![vec![101, 102]]);
        let message: serde_json::Value = serde_json::from_str(&result.message).unwrap();
        assert_eq!(message["routes"][0]["plan"], "fastest");
        assert_eq!(message["routes"][0]["line"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_route_starts_on_the_road_the_truck_is_on_not_one_over_it() {
        let nodes = vec![
            Node { uid: 100, x: 0.0, z: 0.0 },
            Node { uid: 101, x: 400.0, z: 0.0 },
            Node { uid: 102, x: 50.0, z: -200.0 },
            Node { uid: 103, x: 50.0, z: 50.0 },
            Node { uid: 104, x: 800.0, z: 0.0 },
        ];
        let road = |from, to, item, length| Way {
            from,
            to,
            item,
            length,
            class: RoadClass::Local,
            kind: Kind::Road,
            minutes: 0.0,
            invisible: false,
            private: false,
        };
        let ways = vec![
            road(0, 1, 0, 400.0),
            road(1, 0, 0, 400.0),
            road(1, 4, 1, 400.0),
            road(4, 1, 1, 400.0),
            road(2, 3, 2, 250.0),
            road(3, 2, 2, 250.0),
        ];
        let graph = Graph::new(nodes, ways);
        let turn = 0.75 * std::f32::consts::TAU;
        let job = RequestJob {
            request_id: 1,
            graph_path: PathBuf::new(),
            map_scale: routing::DEFAULT_SCALE,
            truck_x: 10.0,
            truck_z: 0.0,
            heading_vec: [-turn.sin(), -turn.cos()],
            dest_uid: 104,
            alt_uid: None,
            stop_uids: None,
        };
        assert_eq!(start_candidates(&graph, &job).first(), Some(&1));
        assert_eq!(build_plan(&graph, &job).routes, vec![vec![101, 104]]);
        let job = RequestJob { truck_x: 50.0, truck_z: 40.0, ..job };
        assert_eq!(start_candidates(&graph, &job)[..2], [3, 0]);
        assert_eq!(build_plan(&graph, &job).routes, vec![vec![100, 101, 104]]);
    }

    fn recorded_route(file: &str, number: u32) -> Vec<(u64, f32, f32)> {
        let text = std::fs::read_to_string(file).expect("the recorded routes");
        let mut lines = text.lines().skip_while(|line| !line.starts_with(&format!("route {number} "))).skip(2);
        let mut nodes = Vec::new();
        for line in lines.by_ref() {
            if line.starts_with("route ") {
                break;
            }
            let mut words = line.split_whitespace();
            let (Some(uid), Some(x), Some(z)) = (words.next(), words.next(), words.next()) else { continue };
            nodes.push((u64::from_str_radix(uid, 16).unwrap(), x.parse().unwrap(), z.parse().unwrap()));
        }
        nodes
    }

    #[test]
    #[ignore = "reads a player's map and recorded routes"]
    fn replays_a_go_on_a_players_map() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name}"));
        let path = PathBuf::from(var("YESTPLAY_GRAPH"));
        let manifest = path.parent().and_then(Path::parent).and_then(locate_graph);
        let scale = manifest.map_or(routing::DEFAULT_SCALE, |(_, scale)| scale);
        let graph = load_graph(&path, scale).expect("the graph");
        let case = var("YESTPLAY_CASE");
        let words: Vec<&str> = case.split_whitespace().collect();
        let number: u32 = words[0].parse().unwrap();
        let (x, z): (f32, f32) = (words[1].parse().unwrap(), words[2].parse().unwrap());
        let to = u64::from_str_radix(words[3], 16).unwrap();
        let game = recorded_route(&var("YESTPLAY_ROUTES"), number);
        let first = game[0];
        let on = game.iter().find(|node| (node.1 - first.1).hypot(node.2 - first.2) > 50.0).unwrap();
        let length = (on.1 - first.1).hypot(on.2 - first.2);
        let facing = [(on.1 - first.1) / length, (on.2 - first.2) / length];
        let (nowhere, scale) = (PathBuf::new(), routing::DEFAULT_SCALE);
        let job = RequestJob {
            request_id: 1,
            graph_path: nowhere,
            map_scale: scale,
            truck_x: x,
            truck_z: z,
            heading_vec: facing,
            dest_uid: to,
            alt_uid: None,
            stop_uids: None,
        };
        for &n in start_candidates(&graph, &job).iter().take(3) {
            let node = graph.nodes[n as usize];
            println!("start candidate {:x} ({:.0}, {:.0})", node.uid, node.x, node.z);
        }
        let result = build_plan(&graph, &job);
        println!("{} routes", result.routes.len());
        assert!(!result.routes.is_empty(), "no routes");
        let mut handover =
            crate::handover::Handover::new(result.routes[0].clone(), result.roads[0].clone(), &result.positions[0]);
        let game: Vec<u64> = game.iter().map(|node| node.0).collect();
        let step = handover.read(&game);
        println!("first step: {step:?}");
        if let crate::handover::Step::Hold { parts, .. } = step {
            for at in parts.saturating_sub(4)..result.routes[0].len() {
                let uid = result.routes[0][at];
                let n = graph.node(uid).unwrap();
                let node = graph.nodes[n as usize];
                let taken = if game.contains(&uid) { "game's too" } else { "" };
                println!("  picked {at}: {uid:x} ({:.0}, {:.0}) {:?} {taken}", node.x, node.z, result.roads[0][at]);
            }
        }
        for &via in handover.handed() {
            let n = graph.node(via).unwrap();
            let node = graph.nodes[n as usize];
            println!("waypoint {via:x} ({:.0}, {:.0}): road piece {}", node.x, node.z, graph.road_piece(n));
            assert!(graph.road_piece(n), "a waypoint off a road piece");
        }
    }
    #[test]
    fn plan_labels_and_empty_payload_are_stable() {
        assert_eq!(plan_label(Plan::Fastest), "fastest");
        assert_eq!(plan_label(Plan::Shortest), "shortest");
        assert_eq!(plan_label(Plan::SmallRoads), "smallRoads");
        assert_eq!(plan_label(Plan::Other), "other");
        let message: serde_json::Value = serde_json::from_str(&routes_payload(7, None)).unwrap();
        assert_eq!(message["type"], "routes");
        assert_eq!(message["id"], 7);
        assert_eq!(message["routes"].as_array().unwrap().len(), 0);
        let empty = empty_plan(9);
        assert_eq!(empty.id, 9);
        assert!(empty.routes.is_empty() && empty.roads.is_empty() && empty.positions.is_empty());
    }

}
