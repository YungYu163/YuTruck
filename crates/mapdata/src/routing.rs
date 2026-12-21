//! 路網圖與路線規劃：供駕駛員挑選的候選路線，以及選定後交給遊戲 GPS 的那一條。
//!
//! 建圖原則（與地圖繪製所用的資料同源，圖檔寫在地圖磚塊旁邊）：
//! - 道路是兩節點之間雙向通行的路段；行車方向不必另外記錄，因為道路兩端接的
//!   都是路口，而路口車道只容許順著車流進出，逆向根本接不上。
//! - 路口（prefab）以其自身車道逐段入圖、單向通行；沒有車道的轉向不在圖內。
//! - 渡輪／火車接駁把兩個港口連起來，成本用遊戲給的時間。
//!
//! 搜尋以「路段」為單位推進，永不沿來路原路折返：路上不掉頭、離開路口不折回
//! 路口；掉頭只發生在有相應車道的路口（例如圓環）。未行駛過便不顯示的秘密
//! 道路不入圖，與地圖一致。
//!
//! 私人道路（貨場、酒店、服務區的出入路）只通往其上的目的地：路線可以由它
//! 出發、可以以它作結，但不可穿過它去別處（見私人階段狀態機）。

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::io::{self, Read, Write};

use crate::files::{FileError, GameFiles};
use crate::geometry;
use crate::sector::ItemData;
use crate::sii;
use crate::token::string_to_token;
use crate::world::{Definitions, Map, Prefabs, RoadClass};

/// 路網圖檔名，與地圖磚塊放在同一處。
pub const FILE: &str = "route-graph.bin";
const FILE_MAGIC: &[u8; 4] = b"WPRG";
const FILE_VERSION: u32 = 1;

/// 城鎮之間地圖比例的預設值（ETS2 的 19）；地圖自身比例已知時改用該值。
pub const DEFAULT_SCALE: f32 = 19.0;

#[derive(Clone, Copy, Debug, PartialEq)]
/// 路段相接之處，即地圖節點；座標以米計，x 向東、z 向南。
pub struct Node {
    pub uid: u64,
    pub x: f32,
    pub z: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// 路段種類：一般道路、路口車道、渡輪／火車接駁。
pub enum Kind {
    Road,
    Junction,
    Ferry,
}

#[derive(Clone, Copy, Debug, PartialEq)]
/// 一段單向路段：由 `from` 到 `to`，屬於地圖項目 `item`。
/// 道路的兩個方向共用同一 `item`，路口各車道亦然——原路折返判定靠它。
pub struct Way {
    pub from: u32,
    pub to: u32,
    pub item: u32,
    pub length: f32,
    pub class: RoadClass,
    pub kind: Kind,
    pub minutes: f32,
    pub invisible: bool,
    pub private: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// 規劃目標：最快、最短、避開高速公路、或另覓他路。
pub enum Plan {
    Fastest,
    Shortest,
    SmallRoads,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
/// 一條規劃好的路線：路段次序、總長（米，不計接駁段）與總秒數。
pub struct Route {
    pub ways: Vec<u32>,
    pub length: f32,
    pub seconds: f32,
}

/// 各級道路的慣常速度（米／秒）；路口車道一律慢行。
fn cruise_ms(way: &Way) -> f32 {
    let kmh = match (way.kind, way.class) {
        (Kind::Junction, _) => 30.0,
        (_, RoadClass::Motorway) => 85.0,
        (_, RoadClass::Trunk) => 75.0,
        (_, RoadClass::Local) => 55.0,
        (_, RoadClass::Minor) => 35.0,
        (_, RoadClass::Rail) => 1.0,
    };
    kmh / 3.6
}

/// 任何路段的最高速度：直線距離下時間成本的下限基準。
const FASTEST_MS: f32 = 85.0 / 3.6;

/// 接駁段在地圖地面上的秒數：遊戲分鐘除以城鎮間比例。
fn ferry_seconds(way: &Way, scale: f32) -> f32 {
    way.minutes * 60.0 / scale
}

fn travel_seconds(way: &Way, scale: f32) -> f32 {
    if way.kind == Kind::Ferry { ferry_seconds(way, scale) } else { way.length / cruise_ms(way) }
}

type SearchKey = (u32, Stage);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
/// 私人道路階段：只進不退，確保路線不穿過私人道路；路口車道不改變階段。
enum Stage {
    Departing,
    Public,
    Entering,
}

impl Stage {
    fn advance(self, way: &Way) -> Option<Self> {
        if way.kind == Kind::Junction {
            return Some(self);
        }
        match (self, way.private) {
            (Self::Departing, true) => Some(Self::Departing),
            (Self::Departing | Self::Public, false) => Some(Self::Public),
            (Self::Public | Self::Entering, true) => Some(Self::Entering),
            (Self::Entering, false) => None,
        }
    }
}

impl Plan {
    const EVERY: [Plan; 4] = [Plan::Fastest, Plan::Shortest, Plan::SmallRoads, Plan::Other];

    fn slot(self) -> usize {
        match self {
            Plan::Fastest => 0,
            Plan::Shortest => 1,
            Plan::SmallRoads => 2,
            Plan::Other => 3,
        }
    }

    fn way_cost(self, way: &Way, scale: f32) -> f32 {
        match self {
            Plan::Fastest | Plan::Other => travel_seconds(way, scale),
            Plan::Shortest if way.kind == Kind::Ferry => ferry_seconds(way, scale) * FASTEST_MS,
            Plan::Shortest => way.length,
            Plan::SmallRoads => {
                let keep_off = match way.class {
                    RoadClass::Motorway if way.kind == Kind::Road => 1.8,
                    RoadClass::Trunk if way.kind == Kind::Road => 1.4,
                    _ => 1.0,
                };
                travel_seconds(way, scale) * keep_off
            }
        }
    }

    fn road_cost_floor(self) -> f32 {
        match self {
            Plan::Shortest => 1.0,
            Plan::Fastest | Plan::SmallRoads | Plan::Other => 1.0 / FASTEST_MS,
        }
    }
}

/// 候選路線之間重疊長度比例上限：超過視為同一條，不重複提供。
const SAME_ROUTE_SHARE: f32 = 0.7;
/// 另覓他路時，已提供路線的路段每次加價的倍率。
const PENALTY_STEP: f32 = 1.4;
/// 另覓他路可接受的時間上限（相對最快路線的倍率）。
const OTHER_TIME_CAP: f32 = 1.4;
/// 離開高速公路又折返的路段跨度上限（米，直線）：在此內重新規劃該段。
const HOP_SPAN_LIMIT: f32 = 3000.0;

#[derive(Clone, Copy, PartialEq)]
/// 讓 f32 可進優先佇列的包裝；成本永不為 NaN，排序用 total_cmp。
struct QueueKey(f32);

impl Eq for QueueKey {}

impl PartialOrd for QueueKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for QueueKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// 路網圖本體：公開節點與路段，鄰接表等索引為私人實作。
pub struct Graph {
    pub nodes: Vec<Node>,
    pub ways: Vec<Way>,
    out_offsets: Vec<u32>,
    out_ways: Vec<u32>,
    uid_index: HashMap<u64, u32>,
    in_index: std::sync::OnceLock<(Vec<u32>, Vec<u32>)>,
    town_scale: f32,
    floor_cache: std::sync::OnceLock<[f32; 4]>,
}

impl Graph {
    pub fn new(nodes: Vec<Node>, ways: Vec<Way>) -> Self {
        let (out_offsets, out_ways) = adjacency(nodes.len(), &ways, |way| way.from);
        let uid_index = nodes.iter().enumerate().map(|(index, node)| (node.uid, index as u32)).collect();
        Self {
            nodes,
            ways,
            out_offsets,
            out_ways,
            uid_index,
            in_index: std::sync::OnceLock::new(),
            town_scale: DEFAULT_SCALE,
            floor_cache: std::sync::OnceLock::new(),
        }
    }

    pub fn with_scale(mut self, scale: f32) -> Self {
        self.town_scale = scale;
        self.floor_cache = std::sync::OnceLock::new();
        self
    }

    pub fn node(&self, uid: u64) -> Option<u32> {
        self.uid_index.get(&uid).copied()
    }

    pub fn nearest(&self, x: f32, z: f32) -> Option<u32> {
        (0..self.nodes.len())
            .filter(|&n| self.out_offsets[n + 1] > self.out_offsets[n])
            .min_by(|&a, &b| {
                let distance = |n: usize| (self.nodes[n].x - x).powi(2) + (self.nodes[n].z - z).powi(2);
                distance(a).total_cmp(&distance(b))
            })
            .map(|n| n as u32)
    }

    pub fn road_piece(&self, node: u32) -> bool {
        let piece = |&way: &u32| {
            let way = &self.ways[way as usize];
            way.kind == Kind::Road && !way.invisible && !way.private
        };
        let (leaving, arriving) = (self.outgoing(node), self.incoming(node));
        !leaving.is_empty() && !arriving.is_empty() && leaving.iter().all(piece) && arriving.iter().all(piece)
    }

    fn outgoing(&self, node: u32) -> &[u32] {
        &self.out_ways[self.out_offsets[node as usize] as usize..self.out_offsets[node as usize + 1] as usize]
    }
}

/// 計數排序式鄰接表：回傳每節點的起訖偏移與分組後的路段編號。
/// 同一節點的路段保持原有編號次序，搜尋的 tie-breaking 因此不變。
fn adjacency(node_count: usize, ways: &[Way], key: impl Fn(&Way) -> u32) -> (Vec<u32>, Vec<u32>) {
    let mut offsets = vec![0u32; node_count + 1];
    for way in ways {
        offsets[key(way) as usize + 1] += 1;
    }
    for n in 0..node_count {
        offsets[n + 1] += offsets[n];
    }
    let mut cursor = offsets.clone();
    let mut grouped = vec![0u32; ways.len()];
    for (index, way) in ways.iter().enumerate() {
        grouped[cursor[key(way) as usize] as usize] = index as u32;
        cursor[key(way) as usize] += 1;
    }
    (offsets, grouped)
}

pub fn build(
    map: &Map,
    definitions: &Definitions,
    prefabs: &mut Prefabs,
    files: &GameFiles,
) -> Result<Graph, FileError> {
    build_telling(map, definitions, prefabs, files, &mut |_| {})
}

pub fn build_telling(
    map: &Map,
    definitions: &Definitions,
    prefabs: &mut Prefabs,
    files: &GameFiles,
    progress: &mut dyn FnMut(f32),
) -> Result<Graph, FileError> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut index: HashMap<u64, u32> = HashMap::new();
    let mut node = |uid: u64| -> Option<u32> {
        if let Some(&found) = index.get(&uid) {
            return Some(found);
        }
        let at = map.nodes.get(&uid)?;
        nodes.push(Node { uid, x: at.position[0], z: at.position[2] });
        index.insert(uid, nodes.len() as u32 - 1);
        Some(nodes.len() as u32 - 1)
    };
    let mut ways: Vec<Way> = Vec::new();
    let mut lane_cache: HashMap<u64, Vec<(usize, usize, f32)>> = HashMap::new();
    let mut ports: BTreeMap<u64, u32> = BTreeMap::new();
    let item_count = map.items.len();
    let mut reported_pct = 0;
    for (item_index, item) in map.items.iter().enumerate() {
        let pct_done = item_index * 100 / item_count.max(1);
        if pct_done > reported_pct {
            reported_pct = pct_done;
            progress(item_index as f32 / item_count as f32);
        }
        let item_index = item_index as u32;
        match &item.data {
            ItemData::Road { flags, look, start_node, end_node, .. } => {
                if flags.secret {
                    continue;
                }
                let (Some(start), Some(end)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else { continue };
                let length = polyline_metres(&geometry::road_curve(start, end));
                let look = definitions.road_looks.get(look);
                let class = look.map_or(RoadClass::Local, |look| look.class);
                if class == RoadClass::Rail {
                    continue;
                }
                let invisible = look.is_some_and(|look| look.invisible);
                let private = look.is_some_and(|look| look.no_vehicles);
                let (Some(a), Some(b)) = (node(*start_node), node(*end_node)) else { continue };
                for (from, to) in [(a, b), (b, a)] {
                    ways.push(Way {
                        from,
                        to,
                        item: item_index,
                        length,
                        class,
                        kind: Kind::Road,
                        minutes: 0.0,
                        invisible,
                        private,
                    });
                }
            }
            ItemData::Prefab { flags, model, nodes: ends, origin, .. } => {
                if flags.secret {
                    continue;
                }
                let lanes = match lane_cache.get(model) {
                    Some(lanes) => lanes,
                    None => {
                        let found = prefabs.get(*model).map(prefab_movements).unwrap_or_default();
                        lane_cache.entry(*model).or_insert(found)
                    }
                };
                let count = ends.len();
                if count == 0 {
                    continue;
                }
                let world = |own: usize| geometry::prefab_world_node(own, *origin as usize, count);
                for &(from, to, length) in lanes.iter() {
                    let (Some(&a), Some(&b)) = (ends.get(world(from)), ends.get(world(to))) else { continue };
                    let (Some(a), Some(b)) = (node(a), node(b)) else { continue };
                    ways.push(Way {
                        from: a,
                        to: b,
                        item: item_index,
                        length,
                        class: RoadClass::Local,
                        kind: Kind::Junction,
                        minutes: 0.0,
                        invisible: false,
                        private: false,
                    });
                }
            }
            ItemData::Ferry { port, node: at, .. } => {
                if let Some(at) = node(*at) {
                    ports.entry(*port).or_insert(at);
                }
            }
            _ => {}
        }
    }
    let mut touches_road = vec![false; nodes.len()];
    for way in &ways {
        touches_road[way.from as usize] = true;
        touches_road[way.to as usize] = true;
    }
    let mut item = map.items.len() as u32;
    for &port in ports.values() {
        if touches_road[port as usize] {
            continue;
        }
        let at = nodes[port as usize];
        let nearest = (0..nodes.len())
            .filter(|&n| touches_road[n])
            .map(|n| (n, (nodes[n].x - at.x).hypot(nodes[n].z - at.z)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((road, length)) = nearest.filter(|&(_, length)| length <= PORT_JOIN_LIMIT) {
            for (from, to) in [(port, road as u32), (road as u32, port)] {
                ways.push(Way {
                    from,
                    to,
                    item,
                    length,
                    class: RoadClass::Local,
                    kind: Kind::Road,
                    minutes: 0.0,
                    invisible: true,
                    private: false,
                });
            }
            item += 1;
        }
    }
    let crossings = load_crossings(files)?;
    let first_crossing = item;
    for (index, (from, to, minutes)) in crossings.into_iter().enumerate() {
        if let (Some(&a), Some(&b)) = (ports.get(&from), ports.get(&to)) {
            ways.push(Way {
                from: a,
                to: b,
                item: first_crossing + index as u32,
                length: 0.0,
                class: RoadClass::Local,
                kind: Kind::Ferry,
                minutes,
                invisible: false,
                private: false,
            });
        }
    }
    Ok(Graph::new(nodes, ways))
}

/// 港口登船點與最近道路相連的最大距離（米）。
const PORT_JOIN_LIMIT: f32 = 1000.0;

/// 一個路口模型由各入口到各出口的車道長度（其自身節點編號）。
fn prefab_movements(prefab: &crate::prefab::Prefab) -> Vec<(usize, usize, f32)> {
    let count = prefab.nodes.len();
    let mut lanes = Vec::new();
    for from in 0..count {
        for to in 0..count {
            if let Some((_, length)) = prefab.lanes(from, to) {
                lanes.push((from, to, length));
            }
        }
    }
    lanes
}

/// 讀取遊戲檔案定義的全部接駁（`conn.<from>.<to>`）：同名後定義覆蓋先定義，
/// 但保留首次出現的位置；讀不到的檔案是錯誤，錯誤會指明出處。
fn load_crossings(files: &GameFiles) -> Result<Vec<(u64, u64, f32)>, FileError> {
    let mut crossings: Vec<(u64, u64, f32)> = Vec::new();
    let mut at: HashMap<(u64, u64), usize> = HashMap::new();
    for name in files.list("/def/ferry/connection")? {
        if !name.ends_with(".sii") {
            continue;
        }
        for unit in sii::read_units(files, &format!("/def/ferry/connection/{name}"))? {
            let Some(rest) = unit.name.strip_prefix("conn.") else { continue };
            let Some((from, to)) = rest.split_once('.') else { continue };
            if let (Some(from), Some(to)) = (string_to_token(from), string_to_token(to)) {
                let crossing = (from, to, unit.number("time").unwrap_or(60.0));
                match at.get(&(from, to)) {
                    Some(&known) => crossings[known] = crossing,
                    None => {
                        at.insert((from, to), crossings.len());
                        crossings.push(crossing);
                    }
                }
            }
        }
    }
    Ok(crossings)
}

/// 折線總長（米），逐段累加。
fn polyline_metres(points: &[[f32; 2]]) -> f32 {
    points.windows(2).map(|pair| (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1])).sum()
}

impl Graph {
    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        out.write_all(FILE_MAGIC)?;
        out.write_all(&FILE_VERSION.to_le_bytes())?;
        out.write_all(&(self.nodes.len() as u32).to_le_bytes())?;
        for node in &self.nodes {
            out.write_all(&node.uid.to_le_bytes())?;
            out.write_all(&node.x.to_le_bytes())?;
            out.write_all(&node.z.to_le_bytes())?;
        }
        out.write_all(&(self.ways.len() as u32).to_le_bytes())?;
        for way in &self.ways {
            for value in [way.from, way.to, way.item] {
                out.write_all(&value.to_le_bytes())?;
            }
            out.write_all(&way.length.to_le_bytes())?;
            out.write_all(&way.minutes.to_le_bytes())?;
            out.write_all(&[encode_class(way.class), encode_kind(way.kind) | (u8::from(way.private) << 6) | (u8::from(way.invisible) << 7)])?;
        }
        Ok(())
    }

    pub fn read(input: &mut impl Read) -> io::Result<Self> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("route graph: {what}"));
        let mut magic = [0u8; 4];
        input.read_exact(&mut magic)?;
        if &magic != FILE_MAGIC || read_word(input)? != FILE_VERSION {
            return Err(bad("not one this WestPlay reads"));
        }
        let count = read_word(input)? as usize;
        let mut nodes = Vec::with_capacity(count.min(1 << 24));
        for _ in 0..count {
            let mut uid = [0u8; 8];
            input.read_exact(&mut uid)?;
            nodes.push(Node { uid: u64::from_le_bytes(uid), x: read_float(input)?, z: read_float(input)? });
        }
        let count = read_word(input)? as usize;
        let mut ways = Vec::with_capacity(count.min(1 << 26));
        for _ in 0..count {
            let (from, to, item) = (read_word(input)?, read_word(input)?, read_word(input)?);
            let (length, minutes) = (read_float(input)?, read_float(input)?);
            let mut bytes = [0u8; 2];
            input.read_exact(&mut bytes)?;
            if from as usize >= nodes.len() || to as usize >= nodes.len() {
                return Err(bad("a way to a node it doesn't have"));
            }
            ways.push(Way {
                from,
                to,
                item,
                length,
                minutes,
                class: decode_class(bytes[0]),
                kind: decode_kind(bytes[1] & 0x7f),
                invisible: bytes[1] & 0x80 != 0,
                private: bytes[1] & 0x40 != 0,
            });
        }
        Ok(Self::new(nodes, ways))
    }
}

/// 小端序讀一個 u32。
fn read_word(input: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0u8; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_float(input: &mut impl Read) -> io::Result<f32> {
    Ok(f32::from_bits(read_word(input)?))
}

/// 道路等級的圖檔編碼；解碼時未知值一律當一般道路。
fn encode_class(class: RoadClass) -> u8 {
    match class {
        RoadClass::Minor => 0,
        RoadClass::Local => 1,
        RoadClass::Trunk => 2,
        RoadClass::Motorway => 3,
        RoadClass::Rail => 4,
    }
}

fn decode_class(byte: u8) -> RoadClass {
    match byte {
        0 => RoadClass::Minor,
        2 => RoadClass::Trunk,
        3 => RoadClass::Motorway,
        4 => RoadClass::Rail,
        _ => RoadClass::Local,
    }
}

/// 路段種類的圖檔編碼；私人與不可見標記佔用高位元。
fn encode_kind(kind: Kind) -> u8 {
    match kind {
        Kind::Road => 0,
        Kind::Junction => 1,
        Kind::Ferry => 2,
    }
}

fn decode_kind(byte: u8) -> Kind {
    match byte {
        1 => Kind::Junction,
        2 => Kind::Ferry,
        _ => Kind::Road,
    }
}

impl Graph {
    /// 一串路段的總長與總秒數，逐段按序累加。
    fn totals(&self, ways: &[u32]) -> (f32, f32) {
        let length = ways.iter().map(|&way| self.ways[way as usize].length).sum();
        let seconds = ways.iter().map(|&way| travel_seconds(&self.ways[way as usize], self.town_scale)).sum();
        (length, seconds)
    }

    pub fn route(&self, from: u32, to: u32, plan: Plan, penalty: &HashMap<u32, f32>) -> Option<Route> {
        let goal = self.nodes.get(to as usize)?;
        let floor_per_metre = self.cost_floor_per_metre(plan);
        let heuristic = |node: u32| {
            let at = &self.nodes[node as usize];
            floor_per_metre * (at.x - goal.x).hypot(at.z - goal.z)
        };
        let cost = |way: u32| {
            plan.way_cost(&self.ways[way as usize], self.town_scale) * penalty.get(&way).copied().unwrap_or(1.0)
        };
        let first = self.initial_stage(from);
        let mut best: HashMap<SearchKey, (f32, Option<SearchKey>)> = HashMap::new();
        let mut queue = BinaryHeap::new();
        for &way in self.outgoing(from) {
            let Some(stage) = first.advance(&self.ways[way as usize]) else { continue };
            let spent = cost(way);
            best.insert((way, stage), (spent, None));
            queue.push(Reverse((QueueKey(spent + heuristic(self.ways[way as usize].to)), way, stage)));
        }
        let mut last = None;
        while let Some(Reverse((_, way, stage))) = queue.pop() {
            let (spent, _) = best[&(way, stage)];
            let here = self.ways[way as usize];
            if here.to == to {
                last = Some((way, stage));
                break;
            }
            for &next in self.outgoing(here.to) {
                let then = self.ways[next as usize];
                if then.item == here.item {
                    continue;
                }
                let Some(after) = stage.advance(&then) else { continue };
                let total = spent + cost(next);
                if best.get(&(next, after)).is_none_or(|&(known, _)| total < known) {
                    best.insert((next, after), (total, Some((way, stage))));
                    queue.push(Reverse((QueueKey(total + heuristic(then.to)), next, after)));
                }
            }
        }
        let mut at = last?;
        let mut ways = vec![at.0];
        while let Some(&(_, Some(before))) = best.get(&at) {
            ways.push(before.0);
            at = before;
        }
        ways.reverse();
        let (length, seconds) = self.totals(&ways);
        Some(Route { ways, length, seconds })
    }

    fn cost_floor_per_metre(&self, plan: Plan) -> f32 {
        let floors = self.floor_cache.get_or_init(|| {
            Plan::EVERY.map(|plan| {
                self.ways
                    .iter()
                    .filter(|way| way.kind == Kind::Ferry)
                    .filter_map(|way| {
                        let (a, b) = (&self.nodes[way.from as usize], &self.nodes[way.to as usize]);
                        let straight = (a.x - b.x).hypot(a.z - b.z);
                        (straight > 0.0).then(|| plan.way_cost(way, self.town_scale) / straight)
                    })
                    .fold(plan.road_cost_floor(), f32::min)
            })
        });
        floors[plan.slot()]
    }

    pub fn routes(&self, from: u32, to: u32, most: usize) -> Vec<(Plan, Route)> {
        let none = HashMap::new();
        let mut offered: Vec<(Plan, Route)> = Vec::new();
        let Some(fastest) = self.route(from, to, Plan::Fastest, &none) else { return offered };
        offered.push((Plan::Fastest, fastest));
        for plan in [Plan::Shortest, Plan::SmallRoads] {
            if offered.len() >= most {
                break;
            }
            if let Some(route) = self.route(from, to, plan, &none)
                && offered.iter().all(|(_, known)| self.overlap_share(&route, known) < SAME_ROUTE_SHARE)
            {
                offered.push((plan, route));
            }
        }
        let mut penalty: HashMap<u32, f32> = HashMap::new();
        for _ in 0..3 {
            if offered.len() >= most {
                break;
            }
            for (_, route) in &offered {
                for &way in &route.ways {
                    *penalty.entry(way).or_insert(1.0) *= PENALTY_STEP;
                }
            }
            let Some(route) = self.route(from, to, Plan::Fastest, &penalty).map(|route| self.de_hopped(route))
            else {
                break;
            };
            let quickest = offered[0].1.seconds;
            if route.seconds <= quickest * OTHER_TIME_CAP && offered.iter().all(|(_, known)| self.overlap_share(&route, known) < SAME_ROUTE_SHARE)
            {
                offered.push((Plan::Other, route));
            }
        }
        offered
    }

    fn de_hopped(&self, route: Route) -> Route {
        let none = HashMap::new();
        let motorway = |way: u32| {
            let way = &self.ways[way as usize];
            way.kind == Kind::Road && way.class == RoadClass::Motorway
        };
        let took = &route.ways;
        let mut ways = Vec::with_capacity(took.len());
        let mut at = 0;
        while at < took.len() {
            ways.push(took[at]);
            let hop = (motorway(took[at]) && took.get(at + 1).is_some_and(|&next| !motorway(next)))
                .then(|| (at + 1..took.len()).find(|&back| motorway(took[back])))
                .flatten();
            let Some(back) = hop else {
                at += 1;
                continue;
            };
            let (left, back_on) = (self.ways[took[at] as usize], self.ways[took[back] as usize]);
            let (start, end) = (&self.nodes[left.to as usize], &self.nodes[back_on.from as usize]);
            let off = &took[at + 1..back];
            let off_seconds: f32 = off.iter().map(|&way| travel_seconds(&self.ways[way as usize], self.town_scale)).sum();
            let again = ((start.x - end.x).hypot(start.z - end.z) <= HOP_SPAN_LIMIT)
                .then(|| self.route(left.to, back_on.from, Plan::Fastest, &none))
                .flatten()
                .filter(|again| {
                    again.seconds < off_seconds
                        && self.ways[again.ways[0] as usize].item != left.item
                        && self.ways[again.ways[again.ways.len() - 1] as usize].item != back_on.item
                });
            ways.extend_from_slice(again.as_ref().map_or(off, |again| &again.ways));
            at = back;
        }
        let (length, seconds) = self.totals(&ways);
        Route { ways, length, seconds }
    }

    fn overlap_share(&self, a: &Route, b: &Route) -> f32 {
        let theirs: std::collections::HashSet<u32> = b.ways.iter().map(|&way| self.ways[way as usize].item).collect();
        let total: f32 = a.ways.iter().map(|&way| self.ways[way as usize].length).sum();
        if total <= 0.0 {
            return 1.0;
        }
        let common: f32 = a
            .ways
            .iter()
            .filter(|&&way| theirs.contains(&self.ways[way as usize].item))
            .map(|&way| self.ways[way as usize].length)
            .sum();
        common / total
    }
}

impl Graph {
    fn initial_stage(&self, node: u32) -> Stage {
        let open = |&way: &u32| {
            let way = &self.ways[way as usize];
            way.kind != Kind::Junction && !way.private
        };
        if self.outgoing(node).iter().chain(self.incoming(node)).any(open) { Stage::Public } else { Stage::Departing }
    }

    pub fn times(&self, from: u32, limit: f32, backwards: bool) -> HashMap<u32, f32> {
        let first = self.initial_stage(from);
        let mut best: HashMap<(u32, Stage), f32> = HashMap::from([((from, first), 0.0)]);
        let mut queue = BinaryHeap::from([Reverse((QueueKey(0.0), from, first))]);
        while let Some(Reverse((QueueKey(spent), node, stage))) = queue.pop() {
            if best.get(&(node, stage)).is_some_and(|&known| spent > known) {
                continue;
            }
            let ways = if backwards { self.incoming(node) } else { self.outgoing(node) };
            for &way in ways {
                let way = self.ways[way as usize];
                let Some(after) = stage.advance(&way) else { continue };
                let next = if backwards { way.from } else { way.to };
                let total = spent + travel_seconds(&way, self.town_scale);
                if total <= limit && best.get(&(next, after)).is_none_or(|&known| total < known) {
                    best.insert((next, after), total);
                    queue.push(Reverse((QueueKey(total), next, after)));
                }
            }
        }
        let mut nearest: HashMap<u32, f32> = HashMap::with_capacity(best.len());
        for ((node, _), time) in best {
            let known = nearest.entry(node).or_insert(time);
            *known = known.min(time);
        }
        nearest
    }

    pub fn further_end(&self, from: u32, a: u32, b: u32) -> u32 {
        let none = HashMap::new();
        let goes_through = |to: u32, other: u32| {
            self.route(from, to, Plan::Fastest, &none).is_some_and(|route| route.ways.iter().any(|&way| self.ways[way as usize].to == other))
        };
        if !goes_through(a, b) && goes_through(b, a) { b } else { a }
    }

    pub fn networks(&self, smallest: usize) -> Vec<u32> {
        let count = self.nodes.len();
        let mut seen = vec![false; count];
        let mut finished = Vec::with_capacity(count);
        for first in 0..count as u32 {
            if std::mem::replace(&mut seen[first as usize], true) {
                continue;
            }
            let mut stack = vec![(first, 0)];
            while let Some((node, next)) = stack.last_mut() {
                let node = *node;
                let Some(&way) = self.outgoing(node).get(*next) else {
                    finished.push(node);
                    stack.pop();
                    continue;
                };
                *next += 1;
                let way = &self.ways[way as usize];
                if !way.private && !std::mem::replace(&mut seen[way.to as usize], true) {
                    stack.push((way.to, 0));
                }
            }
        }
        let mut placed = vec![false; count];
        let mut found: Vec<(usize, u32)> = Vec::new();
        for &first in finished.iter().rev() {
            if std::mem::replace(&mut placed[first as usize], true) {
                continue;
            }
            let (mut stack, mut size) = (vec![first], 0);
            while let Some(node) = stack.pop() {
                size += 1;
                for &way in self.incoming(node) {
                    let way = &self.ways[way as usize];
                    if !way.private && !std::mem::replace(&mut placed[way.from as usize], true) {
                        stack.push(way.from);
                    }
                }
            }
            if size >= smallest {
                found.push((size, first));
            }
        }
        found.sort_by_key(|&(size, first)| (std::cmp::Reverse(size), first));
        found.into_iter().map(|(_, node)| node).collect()
    }

    fn incoming(&self, node: u32) -> &[u32] {
        let (offsets, grouped) =
            self.in_index.get_or_init(|| adjacency(self.nodes.len(), &self.ways, |way| way.to));
        &grouped[offsets[node as usize] as usize..offsets[node as usize + 1] as usize]
    }

    pub fn detours(&self, from: u32, to: u32, stops: &[u32]) -> Vec<Option<f32>> {
        let Some(straight) = self.route(from, to, Plan::Fastest, &HashMap::new()).map(|route| route.seconds) else {
            return vec![None; stops.len()];
        };
        let limit = straight * 1.5;
        let (out, back) = (self.times(from, limit, false), self.times(to, limit, true));
        stops.iter().map(|stop| Some((out.get(stop)? + back.get(stop)? - straight).max(0.0))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_redefined_keeps_latest_once() {
        let dir = crate::test_dir::TempDir::new();
        let folder = dir.path.join("def/ferry/connection");
        std::fs::create_dir_all(&folder).unwrap();
        let conn = |time: u32| format!("SiiNunit
{{
ferry_connection : conn.calais.dover
{{
 time: {time}
}}
}}
");
        std::fs::write(folder.join("calais_dover.sii"), conn(90)).unwrap();
        std::fs::write(folder.join("calais_dover_mod.sii"), conn(75)).unwrap();
        std::fs::write(folder.join("dover_calais.sii"), "SiiNunit
{
ferry_connection : conn.dover.calais
{
}
}
").unwrap();
        let files = GameFiles::new(vec![crate::files::Mount::Folder(dir.path.clone())]);
        let (calais, dover) = (string_to_token("calais").unwrap(), string_to_token("dover").unwrap());
        assert_eq!(load_crossings(&files).unwrap(), [(calais, dover, 75.0), (dover, calais, 60.0)]);
    }

    fn node(uid: u64, x: f32, z: f32) -> Node {
        Node { uid, x, z }
    }

    fn road(from: u32, to: u32, item: u32, length: f32, class: RoadClass) -> [Way; 2] {
        let way = |from, to| Way { from, to, item, length, class, kind: Kind::Road, minutes: 0.0, invisible: false, private: false };
        [way(from, to), way(to, from)]
    }

    fn lane(from: u32, to: u32, item: u32) -> Way {
        Way {
            from,
            to,
            item,
            length: 20.0,
            class: RoadClass::Local,
            kind: Kind::Junction,
            minutes: 0.0,
            invisible: false,
            private: false,
        }
    }

    fn private(from: u32, to: u32, item: u32, length: f32) -> [Way; 2] {
        road(from, to, item, length, RoadClass::Minor).map(|way| Way { private: true, ..way })
    }

    fn two_ways() -> Graph {
        let nodes = vec![node(10, 0.0, 0.0), node(11, 5000.0, 4000.0), node(12, 10_000.0, 0.0)];
        let mut ways = Vec::new();
        ways.extend(road(0, 1, 0, 6400.0, RoadClass::Motorway));
        ways.extend(road(1, 2, 1, 6400.0, RoadClass::Motorway));
        ways.extend(road(0, 2, 2, 10_000.0, RoadClass::Local));
        Graph::new(nodes, ways)
    }

    #[test]
    fn plan_kinds_pick_expected_roads() {
        let graph = two_ways();
        let none = HashMap::new();
        let item = |route: &Route| route.ways.iter().map(|&w| graph.ways[w as usize].item).collect::<Vec<_>>();
        assert_eq!(item(&graph.route(0, 2, Plan::Fastest, &none).unwrap()), [0, 1]);
        assert_eq!(item(&graph.route(0, 2, Plan::Shortest, &none).unwrap()), [2]);
        assert_eq!(item(&graph.route(0, 2, Plan::SmallRoads, &none).unwrap()), [2]);
        let offered = graph.routes(0, 2, 3);
        assert_eq!(offered.iter().map(|(plan, _)| *plan).collect::<Vec<_>>(), [Plan::Fastest, Plan::Shortest]);
    }

    #[test]
    fn other_route_hop_off_motorway_is_straightened() {
        let nodes = vec![
            node(10, 0.0, 0.0),
            node(11, 500.0, 0.0),
            node(12, 1000.0, 0.0),
            node(13, 100.0, 300.0),
            node(14, 900.0, 300.0),
            node(15, -500.0, 0.0),
            node(16, 1500.0, 0.0),
        ];
        let mut ways = Vec::new();
        ways.extend(road(5, 0, 5, 500.0, RoadClass::Motorway));
        ways.extend(road(0, 1, 0, 500.0, RoadClass::Motorway));
        ways.extend(road(1, 2, 1, 500.0, RoadClass::Motorway));
        ways.extend(road(2, 6, 6, 500.0, RoadClass::Motorway));
        ways.push(lane(0, 3, 2));
        ways.extend(road(3, 4, 3, 700.0, RoadClass::Local));
        ways.push(lane(4, 2, 4));
        let graph = Graph::new(nodes, ways);
        let item = |route: &Route| route.ways.iter().map(|&w| graph.ways[w as usize].item).collect::<Vec<_>>();
        let fastest = graph.route(5, 6, Plan::Fastest, &HashMap::new()).unwrap();
        assert_eq!(item(&fastest), [5, 0, 1, 6]);
        let dearer = fastest.ways.iter().map(|&way| (way, PENALTY_STEP)).collect();
        let dodging = graph.route(5, 6, Plan::Fastest, &dearer).unwrap();
        assert_eq!(item(&dodging), [5, 2, 3, 4, 6]);
        assert_eq!(graph.de_hopped(dodging), fastest);
        assert!(graph.routes(5, 6, 3).iter().all(|(plan, _)| *plan != Plan::Other));
    }

    #[test]
    fn junction_lanes_gate_turns_and_no_road_uturn() {
        let nodes = (0..5).map(|n| node(n, n as f32 * 100.0, 0.0)).collect();
        let mut ways = Vec::new();
        ways.extend(road(0, 1, 0, 100.0, RoadClass::Local));
        ways.push(lane(1, 2, 1));
        ways.extend(road(2, 3, 2, 100.0, RoadClass::Local));
        ways.extend(road(1, 4, 3, 50.0, RoadClass::Local));
        let graph = Graph::new(nodes, ways);
        let none = HashMap::new();
        assert!(graph.route(0, 3, Plan::Shortest, &none).is_some());
        assert!(graph.route(3, 0, Plan::Shortest, &none).is_none());
        assert!(graph.route(0, 4, Plan::Shortest, &none).is_some());
        let there_and_back = graph.route(1, 0, Plan::Shortest, &none).unwrap();
        assert_eq!(there_and_back.ways.len(), 1);
    }

    #[test]
    fn ferry_costed_by_minutes_over_scale() {
        let nodes = vec![node(1, 0.0, 0.0), node(2, 1000.0, 0.0), node(3, 0.0, 30_000.0), node(4, 1000.0, 30_000.0)];
        let mut ways = Vec::new();
        ways.extend(road(0, 1, 0, 1000.0, RoadClass::Local));
        ways.push(Way {
            from: 1,
            to: 3,
            item: 9,
            length: 0.0,
            class: RoadClass::Local,
            kind: Kind::Ferry,
            minutes: 90.0,
            invisible: false,
            private: false,
        });
        ways.extend(road(3, 2, 1, 1000.0, RoadClass::Local));
        let graph = Graph::new(nodes, ways);
        let route = graph.route(0, 2, Plan::Fastest, &HashMap::new()).unwrap();
        assert_eq!(route.ways.len(), 3);
        assert!((route.seconds - (1000.0 / (55.0 / 3.6) * 2.0 + 90.0 * 60.0 / DEFAULT_SCALE)).abs() < 0.1);
        let ats = Graph::new(graph.nodes.clone(), graph.ways.clone()).with_scale(20.0);
        let route = ats.route(0, 2, Plan::Fastest, &HashMap::new()).unwrap();
        assert!((route.seconds - (1000.0 / (55.0 / 3.6) * 2.0 + 90.0 * 60.0 / 20.0)).abs() < 0.1);
    }

    #[test]
    fn fast_ferry_beats_long_road_detour() {
        let nodes = vec![node(1, 0.0, 0.0), node(2, 20_000.0, 0.0), node(3, -5_000.0, 0.0), node(4, 19_000.0, 0.0)];
        let mut ways = Vec::new();
        ways.extend(road(0, 1, 0, 20_000.0, RoadClass::Motorway));
        ways.extend(road(0, 2, 1, 5_000.0, RoadClass::Local));
        ways.push(Way {
            from: 2,
            to: 3,
            item: 9,
            length: 0.0,
            class: RoadClass::Local,
            kind: Kind::Ferry,
            minutes: 10.0,
            invisible: false,
            private: false,
        });
        ways.extend(road(3, 1, 2, 1_000.0, RoadClass::Local));
        let graph = Graph::new(nodes, ways);
        let route = graph.route(0, 1, Plan::Fastest, &HashMap::new()).unwrap();
        let through: Vec<u32> = route.ways.iter().map(|&way| graph.ways[way as usize].item).collect();
        assert_eq!(through, [1, 9, 2], "by the ferry");
        let expected = 5_000.0 / (55.0 / 3.6) + 600.0 / DEFAULT_SCALE + 1_000.0 / (55.0 / 3.6);
        assert!((route.seconds - expected).abs() < 0.1, "{}", route.seconds);
    }

    #[test]
    fn detour_pricing_near_and_far() {
        let nodes = vec![node(1, 0.0, 0.0), node(2, 1000.0, 0.0), node(3, 2000.0, 0.0), node(4, 1000.0, 2000.0)];
        let mut ways = Vec::new();
        ways.extend(road(0, 1, 0, 1000.0, RoadClass::Local));
        ways.extend(road(1, 2, 1, 1000.0, RoadClass::Local));
        ways.extend(road(1, 3, 2, 2000.0, RoadClass::Local));
        let graph = Graph::new(nodes, ways);
        let detours = graph.detours(0, 2, &[1, 3]);
        assert_eq!(detours[0], Some(0.0));
        assert!((detours[1].unwrap() - 4000.0 / (55.0 / 3.6)).abs() < 0.5);
    }

    fn private_ground() -> Graph {
        let nodes = vec![
            node(10, 0.0, 0.0),
            node(11, 1000.0, 0.0),
            node(12, 1200.0, 0.0),
            node(13, 2200.0, 0.0),
            node(14, 1100.0, 50.0),
            node(15, 1100.0, 150.0),
            node(16, 2200.0, 100.0),
        ];
        let mut ways = Vec::new();
        ways.extend(road(0, 1, 0, 1000.0, RoadClass::Local));
        ways.extend(road(1, 2, 1, 1000.0, RoadClass::Local));
        ways.extend(road(2, 3, 2, 1000.0, RoadClass::Local));
        ways.extend(private(1, 4, 3, 100.0));
        ways.extend(private(4, 2, 4, 100.0));
        ways.extend(private(4, 5, 5, 100.0));
        ways.extend(private(3, 6, 6, 100.0));
        Graph::new(nodes, ways)
    }

    #[test]
    fn private_roads_only_at_route_ends() {
        let graph = private_ground();
        let none = HashMap::new();
        let item = |from, to| {
            let route = graph.route(from, to, Plan::Shortest, &none).unwrap();
            route.ways.iter().map(|&w| graph.ways[w as usize].item).collect::<Vec<_>>()
        };
        assert_eq!(item(0, 3), [0, 1, 2]);
        assert_eq!(item(0, 5), [0, 3, 5]);
        assert_eq!(item(5, 0), [5, 3, 0]);
        assert_eq!(item(5, 6), [5, 4, 2, 6]);
        assert_eq!(item(6, 4), [6, 2, 4]);
    }

    #[test]
    fn times_respect_private_stages() {
        let graph = private_ground();
        let seconds = |metres: f32, kmh: f32| metres / (kmh / 3.6);
        let out = graph.times(0, f32::MAX, false);
        assert!((out[&3] - seconds(3000.0, 55.0)).abs() < 0.1, "{}", out[&3]);
        assert!((out[&6] - seconds(3000.0, 55.0) - seconds(100.0, 35.0)).abs() < 0.1, "{}", out[&6]);
        let back = graph.times(5, f32::MAX, true);
        assert!((back[&0] - seconds(1000.0, 55.0) - seconds(200.0, 35.0)).abs() < 0.1, "{}", back[&0]);
    }

    #[test]
    fn further_end_picks_last_reached() {
        let nodes = (0..4).map(|n| node(n, n as f32 * 100.0, 0.0)).collect();
        let mut ways = Vec::new();
        ways.extend(road(0, 1, 0, 100.0, RoadClass::Local));
        ways.extend(road(1, 2, 1, 100.0, RoadClass::Local));
        ways.extend(road(2, 3, 2, 100.0, RoadClass::Local));
        let graph = Graph::new(nodes, ways);
        assert_eq!(graph.further_end(0, 1, 2), 2);
        assert_eq!(graph.further_end(0, 2, 1), 2);
        assert_eq!(graph.further_end(3, 2, 1), 1);
        let nodes = (0..3).map(|n| node(n, n as f32 * 100.0, 0.0)).collect();
        let graph = Graph::new(nodes, vec![lane(0, 1, 0), lane(1, 2, 1)]);
        assert_eq!(graph.further_end(0, 2, 1), 2);
        assert_eq!(graph.further_end(0, 1, 2), 2);
    }

    #[test]
    fn networks_biggest_first() {
        let nodes = (0..8).map(|n| node(n, n as f32 * 100.0, 0.0)).collect();
        let mut ways = Vec::new();
        ways.extend(road(0, 1, 0, 100.0, RoadClass::Local));
        ways.push(lane(2, 3, 1));
        ways.push(lane(3, 4, 2));
        ways.push(lane(4, 2, 3));
        ways.extend(private(4, 5, 4, 100.0));
        ways.extend(road(5, 6, 5, 100.0, RoadClass::Local));
        let graph = Graph::new(nodes, ways);
        let networks = graph.networks(2);
        assert_eq!(networks.len(), 3);
        assert!(matches!(networks[0], 2..=4));
        assert_eq!(graph.networks(3), networks[..1]);
    }

    #[test]
    fn graph_file_round_trip() {
        let graph = two_ways();
        let mut bytes = Vec::new();
        graph.write(&mut bytes).unwrap();
        let read = Graph::read(&mut bytes.as_slice()).unwrap();
        assert_eq!(read.nodes, graph.nodes);
        assert_eq!(read.ways, graph.ways);
        assert_eq!(read.node(12), Some(2));
        assert!(Graph::read(&mut &b"WPRG\x09\x00\x00\x00"[..]).is_err());
        let mut hidden = two_ways();
        hidden.ways[0].invisible = true;
        hidden.ways[1].private = true;
        let mut bytes = Vec::new();
        hidden.write(&mut bytes).unwrap();
        assert_eq!(Graph::read(&mut bytes.as_slice()).unwrap().ways, hidden.ways);
    }

    #[test]
    fn waypoint_only_on_visible_public_roads() {
        let nodes = (0..13).map(|n| node(100 + n, n as f32 * 100.0, 0.0)).collect();
        let mut ways = Vec::new();
        ways.extend(road(0, 1, 0, 100.0, RoadClass::Local));
        ways.extend(road(1, 2, 1, 100.0, RoadClass::Local));
        ways.push(lane(2, 3, 2));
        ways.push(lane(4, 5, 3));
        ways.extend(road(5, 6, 4, 100.0, RoadClass::Local));
        ways.extend(road(6, 7, 5, 100.0, RoadClass::Local));
        let mut invisible = road(7, 8, 6, 100.0, RoadClass::Minor);
        for way in &mut invisible {
            way.invisible = true;
        }
        ways.extend(invisible);
        ways.extend(road(8, 9, 7, 100.0, RoadClass::Local));
        ways.extend(private(9, 10, 8, 100.0));
        ways.extend(road(10, 11, 9, 100.0, RoadClass::Local));
        ways.extend(road(11, 12, 10, 100.0, RoadClass::Local));
        let graph = Graph::new(nodes, ways);
        assert!(!graph.road_piece(9) && !graph.road_piece(10) && graph.road_piece(11));
        assert!(graph.road_piece(1) && graph.road_piece(6));
        assert!(!graph.road_piece(2) && !graph.road_piece(5));
        assert!(!graph.road_piece(7) && !graph.road_piece(8));
        assert!(!graph.road_piece(3));
    }

    #[test]
    fn stage_machine_never_reopens_after_entering_private_ground() {
        let mk = |kind: Kind, private: bool| Way {
            from: 0,
            to: 1,
            item: 0,
            length: 1.0,
            class: RoadClass::Local,
            kind,
            minutes: 0.0,
            invisible: false,
            private,
        };
        let (open_road, private_road) = (mk(Kind::Road, false), mk(Kind::Road, true));
        let junction_lane = mk(Kind::Junction, true);
        assert_eq!(Stage::Departing.advance(&private_road), Some(Stage::Departing));
        assert_eq!(Stage::Departing.advance(&open_road), Some(Stage::Public));
        assert_eq!(Stage::Public.advance(&private_road), Some(Stage::Entering));
        assert_eq!(Stage::Entering.advance(&private_road), Some(Stage::Entering));
        assert_eq!(Stage::Entering.advance(&open_road), None);
        // 路口車道不改變階段，即使標記為私人亦然。
        for stage in [Stage::Departing, Stage::Public, Stage::Entering] {
            assert_eq!(stage.advance(&junction_lane), Some(stage));
        }
        // 階段次序即優先佇列 tie-breaking 的一部分，不可調換。
        assert!(Stage::Departing < Stage::Public && Stage::Public < Stage::Entering);
    }

    #[test]
    fn graph_file_rejects_bad_magic_and_dangling_way() {
        let bad_magic = Graph::read(&mut &b"XXXX\x01\x00\x00\x00"[..]);
        assert!(bad_magic.is_err());
        // 合法檔頭、一個節點、一段指向不存在節點的路：錯誤訊息逐字保留。
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"WPRG");
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&7u64.to_le_bytes());
        bytes.extend_from_slice(&0.0f32.to_le_bytes());
        bytes.extend_from_slice(&0.0f32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        for value in [0u32, 9, 0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&1.0f32.to_le_bytes());
        bytes.extend_from_slice(&0.0f32.to_le_bytes());
        bytes.extend_from_slice(&[1u8, 0]);
        let err = Graph::read(&mut bytes.as_slice()).err().unwrap();
        assert_eq!(err.to_string(), "route graph: a way to a node it doesn't have");
    }

    #[test]
    fn nearest_skips_nodes_without_outgoing_ways_and_breaks_ties_by_scan() {
        // 節點 0 與 2 距查詢點等距、皆有出路；節點 1 最近但無出路。
        let nodes = vec![node(1, -100.0, 0.0), node(2, 0.0, 0.0), node(3, 100.0, 0.0), node(4, 300.0, 0.0)];
        let mut ways = Vec::new();
        ways.extend(road(0, 3, 0, 400.0, RoadClass::Local));
        ways.extend(road(2, 3, 1, 200.0, RoadClass::Local));
        let graph = Graph::new(nodes, ways);
        // min_by 對等距者取掃描中較後者，行為須與基準一致。
        assert_eq!(graph.nearest(0.0, 0.0), Some(2));
        assert_eq!(graph.node(99), None);
    }

    #[test]
    fn overlap_share_of_zero_length_route_is_full() {
        let graph = two_ways();
        let empty = Route { ways: Vec::new(), length: 0.0, seconds: 0.0 };
        assert_eq!(graph.overlap_share(&empty, &empty), 1.0);
    }
}
