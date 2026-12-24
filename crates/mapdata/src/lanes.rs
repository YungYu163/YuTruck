//! 道路車道實際所在的位置。
//!
//! 遊戲把道路與預製件放在節點線上，繪製的道路圖亦沿這些線走；但節點線
//! 不一定是道路的正中：有些道路外觀把車道偏置在線的一側（例如高速公路
//! 三車道段，出口車道在兩條主線車道旁張開，節點線落在出口車道與主線
//! 之間），預製件的繪製圖又由線連到線，於是出現道路本身沒有的折角
//! （高速公路分岔成兩條車行道處，繪製圖是 V 形，車道卻直行）。遊戲的
//! 地圖把道路畫得夠粗，足以遮住這些偏差；本地圖的道路較細，便會露出來。
//!
//! 預製件的導航曲線正是車輛行駛的車道，位置準確：在每個預製件節點，
//! 於該處起始或結束的曲線就是接駁道路的車道。本模組據此讀出車道位置：
//! 節點處的車道（[`lanes_at`]、[`lanes_between`]、[`lanes_driven`]），
//! 以及每種道路外觀的車道中線偏離其節點線多少——在該外觀的道路與
//! 預製件相接的每一處量度（[`road_offsets`]）。

use std::collections::HashMap;

use crate::geometry::{self, Point, PrefabPlacement};
use crate::prefab::Prefab;
use crate::sector::ItemData;
use crate::sii;
use crate::world::{Map, Prefabs};

// ---------------------------------------------------------------------------
// 常數與量度結果的型別
// ---------------------------------------------------------------------------

/// 遊戲中一條車道的寬度（米）：相鄰車道中心相隔 4.5 米。
pub const GAME_LANE: f32 = 4.5;
/// 車道可比「自身半寬」再遠離節點多少（以車道數計）：中央分隔帶，
/// 或節點線本來就在車道旁邊的道路。
const NODE_REACH_SLACK: f32 = 2.0;

/// 中央分隔帶至少這麼寬（米，量度兩方向內側車道的邊緣之間）才把兩方向
/// 當作兩條分開繪製的車行道（高速公路約 4 米）；較窄者仍是一條路
/// （漆線間隔、路緣：不少道路是 2 米，以此為門檻曾因捨入隨機拆路）。
pub const RESERVATION: f32 = 3.0;

/// 量度值與某外觀偏移相距小於此距離（米）即視為與之吻合。
pub const AGREEMENT: f32 = 0.3;

/// 外觀的量度偏移要被採信所需的吻合比例與最少次數
/// （一個異常的預製件不應移動該外觀的每一條路）。
pub const TRUSTED_SHARE: f32 = 0.9;
pub const TRUSTED_COUNT: usize = 3;

/// 道路兩方向在中央分隔帶分開時的佈局：各自車道中線離節點線多遠
/// （向右為正，左邊一條為負，米）與各自的車道數。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Carriageways {
    pub left: f32,
    pub left_lanes: u32,
    pub right: f32,
    pub right_lanes: u32,
}

/// 一種道路外觀的量度偏移：其車道中線在節點線右邊多遠（面向道路
/// 行進方向，米），取全部量度的中位數並捨入至四分之一米；附量度次數
/// 與其中吻合的次數。另附其兩條車行道（如兩方向分開）：取量度到
/// 車行道者的中位數，及其中吻合的次數（兩邊車道數相同、兩中線皆在
/// [`AGREEMENT`] 內才算吻合；量度出一條路者不算）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LookOffset {
    pub offset: f32,
    pub measured: usize,
    pub agreeing: usize,
    pub carriageways: Option<Carriageways>,
    pub carriageways_agreeing: usize,
    /// 外觀分岔時：其右邊車行道（面向道路行進方向）是否承載該方向的
    /// 車流（靠右行駛），按絕大多數量度的結果；量度不一致時為 `None`。
    pub forward_right: Option<bool>,
}

impl LookOffset {
    /// 繪製該外觀道路時用的偏移：量度次數足夠且幾乎全部吻合時用
    /// 量度值，否則不用偏移（偏移小至捨入範圍內亦不用）。
    pub fn trusted(&self) -> f32 {
        let trusted = self.measured >= TRUSTED_COUNT && self.agreeing as f32 >= TRUSTED_SHARE * self.measured as f32;
        if trusted && self.offset.abs() >= AGREEMENT { self.offset } else { 0.0 }
    }

    /// 該外觀的兩條車行道，繪製時據此分開畫：須量度次數足夠、幾乎
    /// 全部量度出同一佈局，且兩邊車道數相同（分隔道路如此：高速公路
    /// 2+2 或 3+3、鄉郊路 1+1；1+2 道路的間隔只是漆線，預製件亦以
    /// 一條路接駁它）。否則為 `None`，即一條路。
    pub fn split(&self) -> Option<Carriageways> {
        let trusted =
            self.measured >= TRUSTED_COUNT && self.carriageways_agreeing as f32 >= TRUSTED_SHARE * self.measured as f32;
        self.carriageways.filter(|split| trusted && split.left_lanes == split.right_lanes)
    }
}

/// 在一個預製件末端對一種外觀的一次量度：車道中線、車行道佈局
/// （如分岔），以及沿道路方向行駛的車道是否在節點線右邊。
#[derive(Clone, Copy, Debug)]
struct Sample {
    centre: f32,
    divided: Option<Carriageways>,
    runs_on_right: Option<bool>,
}

// ---------------------------------------------------------------------------
// 基本幾何
// ---------------------------------------------------------------------------

/// 向量 `v` 在方向 `way` 右邊的投影長度（x 向東、z 向南）。
pub fn right_of(way: Point, v: Point) -> f32 {
    v[0] * -way[1] + v[1] * way[0]
}

/// 一組點的平均位置（無點時為 `None`）。
pub fn middle(points: &[Point]) -> Option<Point> {
    let n = points.len() as f32;
    (!points.is_empty())
        .then(|| [points.iter().map(|p| p[0]).sum::<f32>() / n, points.iter().map(|p| p[1]).sum::<f32>() / n])
}

/// 把方向正規化；零方向回傳 `None`。
fn unit_way(direction: Point) -> Option<Point> {
    let length = direction[0].hypot(direction[1]);
    (length != 0.0).then(|| [direction[0] / length, direction[1] / length])
}

/// 節點位置沿橫越道路的方向移 `side` 米（向右為正）後的點。
fn shifted_across(position: Point, way: Point, side: f32) -> Point {
    [position[0] - way[1] * side, position[1] + way[0] * side]
}

// ---------------------------------------------------------------------------
// 節點處的車道
// ---------------------------------------------------------------------------

/// 一組曲線在節點一端的端點位置：`at_start` 為真取起點，否則取終點；
/// 不存在的曲線略過，次序跟隨清單。
fn curve_endpoints(prefab: &Prefab, curves: &[usize], at_start: bool) -> Vec<Point> {
    curves
        .iter()
        .filter_map(|&curve| prefab.curves.get(curve).map(|curve| if at_start { curve.start } else { curve.end }))
        .collect()
}

/// 預製件節點 `node` 處的車道位置（預製件自身空間）：於該處起始的曲線
/// 取其起點、結束的取其終點，起始者排在前面。若任何一條離節點遠得
/// 不像一條路的車道，整組作廢回傳空：有些預製件的節點列了不屬於該路
/// 的車道（邊境閘口的節點列出其通道車道，在閘口橫向散開，離唯一接駁
/// 的道路可達 35 米），該處用節點線本身估計反而較準。
pub fn lanes_at(prefab: &Prefab, node: usize) -> Vec<Point> {
    let Some(at) = prefab.nodes.get(node) else { return Vec::new() };
    let mut lanes = curve_endpoints(prefab, &at.curves_in, true);
    lanes.extend(curve_endpoints(prefab, &at.curves_out, false));
    let reach = (lanes.len() as f32 / 2.0 + NODE_REACH_SLACK) * GAME_LANE;
    let near = |p: &Point| (p[0] - at.position[0]).hypot(p[1] - at.position[1]) <= reach;
    if !lanes.iter().all(near) {
        return Vec::new();
    }
    lanes
}

/// 由 `first` 出發沿曲線後繼可達的全部曲線（包括起點本身）。
/// 以棧作深度優先走訪，次序與到訪標記的時機固定，結果次序由此決定。
fn reachable_curves(prefab: &Prefab, first: &[usize]) -> Vec<usize> {
    let mut seen = vec![false; prefab.curves.len()];
    let mut stack: Vec<usize> = first.iter().copied().filter(|&curve| curve < seen.len()).collect();
    let mut found = Vec::new();
    while let Some(curve) = stack.pop() {
        if std::mem::replace(&mut seen[curve], true) {
            continue;
        }
        found.push(curve);
        stack.extend(prefab.curves[curve].next.iter().copied().filter(|&next| next < seen.len() && !seen[next]));
    }
    found
}

/// 曲線 `first` 出發能否抵達 `goal` 中任何一條。
fn can_reach(prefab: &Prefab, first: usize, goal: &[usize]) -> bool {
    reachable_curves(prefab, &[first]).iter().any(|curve| goal.contains(curve))
}

/// 節點 `from` 處通往或來自節點 `to` 的車道位置（預製件自身空間）：
/// 兩節點之間通路在 `from` 一端所用的車道。`from` 的車道不像一條路
/// 時（見 [`lanes_at`]）回傳空。
pub fn lanes_between(prefab: &Prefab, from: usize, to: usize) -> Vec<Point> {
    let (Some(start), Some(end)) = (prefab.nodes.get(from), prefab.nodes.get(to)) else { return Vec::new() };
    if lanes_at(prefab, from).is_empty() {
        return Vec::new();
    }
    // 離開 from 而能抵達 to 的車道，取其起點；由 to 來到 from 的，取其終點。
    let leaving: Vec<usize> =
        start.curves_in.iter().copied().filter(|&curve| can_reach(prefab, curve, &end.curves_out)).collect();
    let arrived_from_to = reachable_curves(prefab, &end.curves_in);
    let arriving: Vec<usize> =
        start.curves_out.iter().copied().filter(|curve| arrived_from_to.contains(curve)).collect();
    let mut lanes = curve_endpoints(prefab, &leaving, true);
    lanes.extend(curve_endpoints(prefab, &arriving, false));
    lanes
}

/// 節點 `at` 處、往來節點 `other` 的通路實際行駛的車道位置
/// （預製件自身空間）：`entering` 為真時是駛入 `at` 前往 `other` 的，
/// 否則是自 `other` 來到 `at` 駛出的。例如高速公路出口前三條車道中
/// 繼續直行的兩條，不含離開的一條。`at` 的車道不像一條路時
/// （見 [`lanes_at`]）回傳空。
pub fn lanes_driven(prefab: &Prefab, at: usize, other: usize, entering: bool) -> Vec<Point> {
    let (Some(here), Some(there)) = (prefab.nodes.get(at), prefab.nodes.get(other)) else { return Vec::new() };
    if lanes_at(prefab, at).is_empty() {
        return Vec::new();
    }
    if entering {
        let used: Vec<usize> =
            here.curves_in.iter().copied().filter(|&curve| can_reach(prefab, curve, &there.curves_out)).collect();
        curve_endpoints(prefab, &used, true)
    } else {
        let reached = reachable_curves(prefab, &there.curves_in);
        let used: Vec<usize> = here.curves_out.iter().copied().filter(|curve| reached.contains(curve)).collect();
        curve_endpoints(prefab, &used, false)
    }
}

/// 入口一條車道往路線出口的可用性（預製件自身空間）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntryLane {
    /// 車道在入口節點處的中心位置。
    pub at: Point,
    /// 能沿後繼曲線抵達路線出口。
    pub usable: bool,
    /// 只能抵達路線出口（專用／分流車道）；共用車道為假。
    pub dedicated: bool,
}

/// 節點 `from` 的全部入口車道，逐條判定能否抵達出口 `to`、是否專用。
///
/// 專用性不靠外觀名稱猜：逐入口曲線算可達出口集合，集合只有路線
/// 出口者為專用，含其他出口者為共用。同一處分岔的曲線（起點相距
/// 不足 1 米）合併為一條車道，任一支共用即整條作共用。有貨車可走
/// 的可用車道時，只留貨車車道（收費站小型車通道不亮給貨車）。
/// 入口車道整組不像一條路（見 [`lanes_at`]）時回傳空，呼叫者不畫。
pub fn entry_lanes(prefab: &Prefab, from: usize, to: usize) -> Vec<EntryLane> {
    // 護欄前置：同節點、入口無曲線、入口車道整組不像一條路，
    // 一律不給候選，呼叫者不畫（箭頭 fallback），不做無謂可達計算。
    if from == to {
        return Vec::new();
    }
    let (Some(here), Some(_there)) = (prefab.nodes.get(from), prefab.nodes.get(to)) else {
        return Vec::new();
    };
    if here.curves_in.is_empty() || lanes_at(prefab, from).is_empty() {
        return Vec::new();
    }
    let mut lanes: Vec<(EntryLane, bool)> = Vec::new();
    for &curve in &here.curves_in {
        let Some(nav) = prefab.curves.get(curve) else { continue };
        let exits: Vec<usize> = (0..prefab.nodes.len())
            .filter(|&end| end != from)
            .filter(|&end| can_reach(prefab, curve, &prefab.nodes[end].curves_out))
            .collect();
        let usable = exits.contains(&to);
        let lane = EntryLane { at: nav.start, usable, dedicated: usable && exits.len() == 1 };
        match lanes.iter_mut().find(|(known, _)| {
            (known.at[0] - lane.at[0]).hypot(known.at[1] - lane.at[1]) < 1.0
        }) {
            Some((known, trucks)) => {
                known.usable = known.usable || lane.usable;
                known.dedicated = known.dedicated && lane.dedicated;
                *trucks = *trucks || nav.trucks;
            }
            None => lanes.push((lane, nav.trucks)),
        }
    }
    let truck_usable = lanes.iter().any(|(lane, trucks)| lane.usable && *trucks);
    // 有貨車可用車道時只留貨車車道（可用與不可用皆然）：呼叫者
    // 的 all_count 只計貨車車道，小型車專用道不令「全部可用」
    // 判定失真；無貨車可用時保留全部作 fallback 判定。
    lanes
        .into_iter()
        .filter(|(_, trucks)| !truck_usable || *trucks)
        .map(|(lane, _)| lane)
        .collect()
}

/// 一組車道在節點 `node` 的橫線上的位置（預製件自身空間）：把節點
/// 橫越道路移到車道中線處（無車道時為 `None`）。只橫移、不沿路移：
/// 有些預製件的車道在節點沿路稍前或稍後才開始／結束（地磅站的在
/// 7 米外），道路仍應在節點結束。
pub fn across(prefab: &Prefab, node: usize, lanes: &[Point]) -> Option<Point> {
    let (at, centre) = (prefab.nodes.get(node)?, middle(lanes)?);
    let Some(way) = unit_way(at.direction) else {
        return Some(centre);
    };
    let side = right_of(way, [centre[0] - at.position[0], centre[1] - at.position[1]]);
    Some(shifted_across(at.position, way, side))
}

/// 節點 `node` 處道路兩條車行道與預製件相接的位置（預製件自身空間，
/// 按駛入預製件的方向分左右），前提是該處車道確實分成兩條車行道
/// （見 [`carriageways_of`]）。
pub fn carriageways_at(prefab: &Prefab, node: usize) -> Option<(Point, Point)> {
    let at = prefab.nodes.get(node)?;
    let way = unit_way(at.direction)?;
    let offsets: Vec<f32> = lanes_at(prefab, node)
        .iter()
        .map(|lane| right_of(way, [lane[0] - at.position[0], lane[1] - at.position[1]]))
        .collect();
    let split = carriageways_of(&offsets)?;
    Some((shifted_across(at.position, way, split.left), shifted_across(at.position, way, split.right)))
}

// ---------------------------------------------------------------------------
// 由車道偏移分方向與車行道
// ---------------------------------------------------------------------------

/// 一組偏移的平均（總和除以數目，次序不變）。
fn mean_of(values: &[f32]) -> f32 {
    values.iter().sum::<f32>() / values.len() as f32
}

/// 道路的兩方向：車道以其離節點線的右偏（左邊為負）給出，按節點線
/// 分左右兩組。只有一邊有車道時（單行路）為 `None`；恰在線上的車道
/// 歸入右邊。
pub fn directions_of(offsets: &[f32]) -> Option<Carriageways> {
    let (left, right): (Vec<f32>, Vec<f32>) = offsets.iter().partition(|&&offset| offset < 0.0);
    if left.is_empty() || right.is_empty() {
        return None;
    }
    Some(Carriageways {
        left: mean_of(&left),
        left_lanes: left.len() as u32,
        right: mean_of(&right),
        right_lanes: right.len() as u32,
    })
}

/// 道路末端的車道（見 [`directions_of`]）：中央分隔帶夠寬
/// （見 [`RESERVATION`]）時分成兩條車行道，否則為 `None`
/// （單行路，或兩方向之間無分隔）。
pub fn carriageways_of(offsets: &[f32]) -> Option<Carriageways> {
    let ways = directions_of(offsets)?;
    // 車道並排時，一邊的內緣離其中線半個該邊總寬。
    let inner_edge = |centre: f32, lanes: u32| centre.abs() - lanes as f32 * GAME_LANE / 2.0;
    (inner_edge(ways.right, ways.right_lanes) + inner_edge(ways.left, ways.left_lanes) >= RESERVATION).then_some(ways)
}

// ---------------------------------------------------------------------------
// 道路外觀定義中的車道
// ---------------------------------------------------------------------------

/// 外觀定義中某鍵的陣列項目值：陣列大小（如 `lanes_left: 2`）亦列在
/// 同一鍵下，純數字者不是項目，濾走。
fn entry_values<'a>(unit: &'a sii::Unit, key: &'static str) -> impl Iterator<Item = &'a str> {
    unit.all(key).filter(|value| value.parse::<u32>().is_err())
}

/// 逐條車道的額外橫移（米）：定義以 `(4.5, 0)` 形式給出
/// （橫越道路、沿道路），只取橫移分量；寫法不合者作零。
fn lane_shifts(unit: &sii::Unit, key: &'static str) -> Vec<f32> {
    entry_values(unit, key)
        .map(|pair| pair.trim_matches(['(', ')']).split(',').next().and_then(|x| x.trim().parse().ok()))
        .map(|x| x.unwrap_or(0.0))
        .collect()
}

/// 道路外觀定義所排的車道：每條離節點線的右偏（左邊為負，米）。
/// 兩邊各自的中線（例如美卡某外觀為 8.75 米）正是預製件車道與之
/// 相接之處。
pub fn look_lanes(unit: &sii::Unit) -> Vec<f32> {
    let base = unit.number("road_offset").unwrap_or(0.0);
    // 一邊的車道由節點線向外逐條排：第一條中心在半條車道寬加基礎
    // 偏移處，再加該條自身的額外橫移；左邊取負。
    let side = |lanes: &'static str, moved: &'static str, sign: f32| -> Vec<f32> {
        let shifts = lane_shifts(unit, moved);
        (0..entry_values(unit, lanes).count())
            .map(|i| sign * (base + (i as f32 + 0.5) * GAME_LANE + shifts.get(i).copied().unwrap_or(0.0)))
            .collect()
    };
    let mut across = side("lanes_left", "lane_offsets_left", -1.0);
    across.extend(side("lanes_right", "lane_offsets_right", 1.0));
    across
}

// ---------------------------------------------------------------------------
// 量度每種外觀的偏移
// ---------------------------------------------------------------------------

/// 每種道路外觀的偏移（[`LookOffset`]）：在該外觀的道路與有車道的
/// 預製件相接的每個節點量度——車道中線相對該處的道路線（道路沿其
/// 節點方向離開與抵達，見 [`geometry::road_curve`]）。只採用車道數
/// 與外觀吻合的末端量度（如有此類量度）：預製件車道較多時（例如
/// 單車道道路接入雙車道的加油站或路口），其中線不是該路的中線，
/// 混入會把整種外觀的道路移偏、令路口接不上。
pub fn road_offsets(map: &Map, prefabs: &mut Prefabs) -> HashMap<u64, LookOffset> {
    let definitions = prefabs.definitions();
    // 每條道路屬於哪種外觀，以道路的 uid 查。
    let look_of_road: HashMap<u64, u64> = map
        .items
        .iter()
        .filter_map(|item| match &item.data {
            ItemData::Road { look, .. } => Some((item.uid, *look)),
            _ => None,
        })
        .collect();
    // 每種外觀的量度分兩堆：車道數吻合的末端，與其餘末端。
    let mut samples: HashMap<u64, (Vec<Sample>, Vec<Sample>)> = HashMap::new();
    for item in &map.items {
        let ItemData::Prefab { model, nodes, origin, .. } = &item.data else { continue };
        let Some(prefab) = prefabs.get(*model) else { continue };
        let (Some(first), Some(origin_node)) =
            (nodes.first().and_then(|uid| map.nodes.get(uid)), prefab.nodes.get(*origin as usize))
        else {
            continue;
        };
        let placement = PrefabPlacement::new(origin_node, first);
        for (world, uid) in nodes.iter().enumerate() {
            let Some(node) = map.nodes.get(uid) else { continue };
            let own = geometry::prefab_own_node(world, *origin as usize, prefab.nodes.len());
            let lanes = lanes_at(prefab, own);
            if lanes.is_empty() {
                continue;
            }
            // 每條車道放到世界座標後，量它在道路線右邊多遠。
            let (way, line) = (geometry::node_forward(node), geometry::node_point(node));
            let offsets: Vec<f32> = lanes
                .iter()
                .map(|&lane| {
                    let at = placement.place(lane);
                    right_of(way, [at[0] - line[0], at[1] - line[1]])
                })
                .collect();
            let centre = offsets.iter().sum::<f32>() / offsets.len() as f32;
            let divided = carriageways_of(&offsets);
            // 沿道路方向行駛的車道在哪邊：道路在此駛入預製件時，是於節點
            // 起始的車道（lanes_at 把它們排在前面）；否則是駛出的車道。
            let at = &prefab.nodes[own];
            let into = {
                let (a, b) = (
                    placement.place(at.position),
                    placement.place([at.position[0] + at.direction[0], at.position[1] + at.direction[1]]),
                );
                [b[0] - a[0], b[1] - a[1]]
            };
            let entering = at.curves_in.len().min(offsets.len());
            let running_in = into[0] * way[0] + into[1] * way[1] > 0.0;
            let forward: Vec<f32> =
                if running_in { offsets[..entering].to_vec() } else { offsets[entering..].to_vec() };
            let runs_on_right = (!forward.is_empty()).then(|| forward.iter().sum::<f32>() > 0.0);
            // 本節點接駁的兩條道路（前、後）各按其外觀記一次量度。
            for road in [node.forward_item, node.backward_item] {
                if let Some(&look) = look_of_road.get(&road) {
                    let fits = definitions.road_looks.get(&look).is_some_and(|look| look.lanes as usize == lanes.len());
                    let (fitting, others) = samples.entry(look).or_default();
                    let sample = Sample { centre, divided, runs_on_right };
                    if fits { fitting.push(sample) } else { others.push(sample) }
                }
            }
        }
    }
    samples
        .into_iter()
        .map(|(look, (fitting, others))| (look, aggregate(if fitting.is_empty() { others } else { fitting })))
        .collect()
}

/// 捨入至最接近的四分之一米。
fn quarter_round(value: f32) -> f32 {
    (value * 4.0).round() / 4.0
}

/// 一組數值排序後的上中位數（偶數個時取較大的一個）。
fn upper_median(mut values: Vec<f32>) -> f32 {
    values.sort_by(f32::total_cmp);
    values[values.len() / 2]
}

/// 一組計數排序後的上中位數。
fn upper_median_count(mut counts: Vec<u32>) -> u32 {
    counts.sort_unstable();
    counts[counts.len() / 2]
}

/// 把一種外觀的全部量度匯總成其偏移：中線與車行道取中位數，
/// 吻合次數按 [`AGREEMENT`] 計，行駛方向按絕大多數定。
fn aggregate(samples: Vec<Sample>) -> LookOffset {
    let offset = quarter_round(upper_median(samples.iter().map(|s| s.centre).collect()));
    let agreeing = samples.iter().filter(|s| (s.centre - offset).abs() < AGREEMENT).count();

    let found: Vec<Carriageways> = samples.iter().filter_map(|s| s.divided).collect();
    // 分岔時哪邊承載道路方向的車流：按量度出分岔者的絕大多數。
    let sides: Vec<bool> = samples.iter().filter(|s| s.divided.is_some()).filter_map(|s| s.runs_on_right).collect();
    let right = sides.iter().filter(|&&right| right).count();
    let forward_right = [true, false].into_iter().find(|&side| {
        let agreeing = if side { right } else { sides.len() - right };
        !sides.is_empty() && agreeing as f32 >= TRUSTED_SHARE * sides.len() as f32
    });

    let carriageways = (!found.is_empty()).then(|| Carriageways {
        left: quarter_round(upper_median(found.iter().map(|c| c.left).collect())),
        left_lanes: upper_median_count(found.iter().map(|c| c.left_lanes).collect()),
        right: quarter_round(upper_median(found.iter().map(|c| c.right).collect())),
        right_lanes: upper_median_count(found.iter().map(|c| c.right_lanes).collect()),
    });
    let carriageways_agreeing = carriageways.map_or(0, |centre| {
        found
            .iter()
            .filter(|c| {
                c.left_lanes == centre.left_lanes
                    && c.right_lanes == centre.right_lanes
                    && (c.left - centre.left).abs() < AGREEMENT
                    && (c.right - centre.right).abs() < AGREEMENT
            })
            .count()
    });

    LookOffset { offset, measured: samples.len(), agreeing, carriageways, carriageways_agreeing, forward_right }
}

// ---------------------------------------------------------------------------
// 測試
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefab::{NavCurve, PrefabNode};

    fn node(position: Point, direction: Point, curves_in: Vec<usize>, curves_out: Vec<usize>) -> PrefabNode {
        PrefabNode { height: 0.0, position, direction, rise: 0.0, lanes: 0, curves_in, curves_out, terrain_points: Vec::new() }
    }

    fn lane(start: Point, end: Point, next: Vec<usize>) -> NavCurve {
        let way = [(end[0] - start[0]) / 15.0, (end[1] - start[1]) / 15.0];
        NavCurve {
            heights: [0.0, 0.0],
            start,
            end,
            start_direction: way,
            end_direction: way,
            rotations: [[1.0, 0.0, 0.0, 0.0]; 2],
            length: 15.0,
            next,
            trucks: true,
            semaphore: None,
            semaphore_id: None,
            semaphore_words: None,
        }
    }

    /// 遊戲中的高速公路分岔：節點 0 是雙向高速公路，節點 1、2 是兩條
    /// 車行道（各偏 6.5 米），每條車道皆直行。
    fn split() -> Prefab {
        Prefab {
            nodes: vec![
                node([0.0, 0.0], [0.0, 1.0], vec![1, 0], vec![2, 3]),
                node([6.5, 15.0], [0.0, -1.0], vec![2, 3], vec![]),
                node([-6.5, 15.0], [0.0, -1.0], vec![], vec![1, 0]),
            ],
            map_points: Vec::new(),
            spawn_points: Vec::new(),
            triggers: Vec::new(),
            sign_count: 0,
            signal_model: false,
            material_sample: Vec::new(),
            curves: vec![
                lane([-8.75, 0.0], [-8.75, 15.0], vec![]),
                lane([-4.25, 0.0], [-4.25, 15.0], vec![]),
                lane([4.25, 15.0], [4.25, 0.0], vec![]),
                lane([8.75, 15.0], [8.75, 0.0], vec![]),
            ],
        }
    }

    #[test]
    fn node_lanes_and_lanes_on_the_way_to_another_node() {
        let prefab = split();
        assert_eq!(middle(&lanes_at(&prefab, 0)), Some([0.0, 0.0]));
        // 由高速公路往每條車行道的通路用該車行道的車道：直行。
        assert_eq!(middle(&lanes_between(&prefab, 0, 1)), Some([6.5, 0.0]));
        assert_eq!(middle(&lanes_between(&prefab, 0, 2)), Some([-6.5, 0.0]));
        assert_eq!(middle(&lanes_between(&prefab, 1, 0)), Some([6.5, 15.0]));
        // 兩條車行道之間無車道相通。
        assert!(lanes_between(&prefab, 1, 2).is_empty());
        // 只橫越道路對齊：車道在節點沿路稍後才開始，道路仍在節點結束。
        let mut late = split();
        late.curves[0].start = [-8.75, 7.0];
        late.curves[1].start = [-4.25, 7.0];
        assert_eq!(across(&late, 0, &lanes_between(&late, 0, 2)), Some([-6.5, 0.0]));
    }

    #[test]
    fn lanes_spread_wider_than_a_road_are_rejected() {
        // 邊境閘口的節點：一條車道在旁，另一條列在閘口另一邊，離節點 44.75 米。
        let mut gate = split();
        gate.nodes[1] = node([23.5, 15.0], [0.0, -1.0], vec![2, 3], vec![]);
        gate.curves[3] = lane([-21.25, 15.0], [-21.25, 0.0], vec![]);
        gate.curves[2] = lane([21.25, 15.0], [21.25, 0.0], vec![]);
        assert!(lanes_at(&gate, 1).is_empty());
        assert!(lanes_between(&gate, 1, 0).is_empty());
        // 高速公路四條車道連中央分隔帶（17.5 米）仍是一條路的車道。
        assert_eq!(lanes_at(&split(), 0).len(), 4);
    }

    #[test]
    fn look_offset_trusted_only_when_measurements_agree() {
        let one = |centres: Vec<f32>| {
            aggregate(
                centres.into_iter().map(|centre| Sample { centre, divided: None, runs_on_right: None }).collect(),
            )
        };
        let offset = one(vec![-2.25, -2.24, -2.26, -2.25, -2.25, -2.25, -2.25, -2.25, -2.25, 1.0]);
        assert_eq!((offset.offset, offset.measured, offset.agreeing), (-2.25, 10, 9));
        assert_eq!(offset.trusted(), -2.25);
        assert_eq!(offset.split(), None);
        // 分散者不採信；在節點線上者不用偏移；量度太少者不採信。
        assert_eq!(one(vec![-2.25, 0.0, 2.25, 4.5]).trusted(), 0.0);
        assert_eq!(one(vec![0.1, -0.1, 0.0]).trusted(), 0.0);
        assert_eq!(one(vec![-2.25, -2.25]).trusted(), 0.0);
    }

    #[test]
    fn central_reservation_separates_carriageways() {
        // 遊戲的雙向高速公路：每方向兩條車道，在 4.25 與 8.75 米處
        // （中央分隔帶 4 米）。
        let motorway = carriageways_of(&[-8.75, -4.25, 4.25, 8.75]);
        assert_eq!(motorway, Some(Carriageways { left: -6.5, left_lanes: 2, right: 6.5, right_lanes: 2 }));
        // 雙向街道（車道之間無分隔）與單行路（車道全在線一邊，或一邊
        // 多一條）：皆是一條路。芬蘭某路每方向兩條車道、中間 2 米：
        // 地圖上是一條路，其上分兩方向。
        let road = [-7.75, -3.25, 3.25, 7.75];
        assert_eq!(carriageways_of(&road), None);
        assert_eq!(directions_of(&road), Some(Carriageways { left: -5.5, left_lanes: 2, right: 5.5, right_lanes: 2 }));
        assert_eq!(directions_of(&[-2.25, 2.25]), Some(Carriageways { left: -2.25, left_lanes: 1, right: 2.25, right_lanes: 1 }));
        assert_eq!(directions_of(&[2.25, 6.75]), None);
        assert_eq!(carriageways_of(&[-2.25, 2.25]), None);
        assert_eq!(carriageways_of(&[-2.25, 2.25, 6.75]), None);
        assert_eq!(carriageways_of(&[2.25, 6.75]), None);
        // 高速公路分岔的節點處，車行道在車道所在之處：面向預製件內
        // （向南，+z）時，東（+x）在左邊。
        assert_eq!(carriageways_at(&split(), 0), Some(([6.5, 0.0], [-6.5, 0.0])));
        assert_eq!(carriageways_at(&split(), 1), None);
    }

    #[test]
    fn look_split_only_when_measurements_agree() {
        let measured = |divided, runs_on_right| Sample { centre: 0.0, divided, runs_on_right };
        let found = Some(Carriageways { left: -6.5, left_lanes: 2, right: 6.5, right_lanes: 2 });
        let all: Vec<_> = (0..10).map(|_| measured(found, Some(true))).collect();
        let look = aggregate(all.clone());
        assert_eq!(look.split(), found);
        assert_eq!(look.forward_right, Some(true));
        // 兩邊不均（1+2 道路的漆線間隔）：不分岔。
        let uneven = Some(Carriageways { left: -6.75, left_lanes: 1, right: 4.5, right_lanes: 2 });
        assert_eq!(aggregate((0..10).map(|_| measured(uneven, Some(true))).collect()).split(), None);
        // 只在部分末端量度到分岔：不分岔。
        let some: Vec<_> = all.iter().enumerate().map(|(i, &m)| if i < 3 { measured(None, None) } else { m }).collect();
        assert_eq!(aggregate(some).split(), None);
        // 方向不一致：哪邊承載車流未知。
        let mixed: Vec<_> = (0..10).map(|i| measured(found, Some(i % 2 == 0))).collect();
        assert_eq!(aggregate(mixed).forward_right, None);
    }

    #[test]
    fn look_definition_places_its_lanes() {
        let unit = |attributes: &[(&str, &str)]| sii::Unit {
            class: "road_look".to_owned(),
            name: "road.test".to_owned(),
            attributes: attributes.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect(),
        };
        // 美卡某外觀：左三右一、偏離節點線 2 米，陣列大小亦列在同鍵下。
        let freeway = unit(&[
            ("road_offset", "2"),
            ("lanes_left", "3"),
            ("lanes_left", "traffic_lane.road.freeway"),
            ("lanes_left", "traffic_lane.road.freeway"),
            ("lanes_left", "traffic_lane.road.freeway"),
            ("lanes_right", "1"),
            ("lanes_right", "traffic_lane.road.freeway"),
        ]);
        assert_eq!(look_lanes(&freeway), [-4.25, -8.75, -13.25, 4.25]);
        // 一條車道額外向外移。
        let moved = unit(&[
            ("lanes_right", "traffic_lane.road.local"),
            ("lanes_right", "traffic_lane.road.local"),
            ("lane_offsets_right", "(1.5, 0)"),
            ("lane_offsets_right", "(0, 0)"),
        ]);
        assert_eq!(look_lanes(&moved), [3.75, 6.75]);
    }

    #[test]
    fn right_of_measures_across_the_direction_of_travel() {
        // 向北行（-z）時，東在右邊。
        assert_eq!(right_of([0.0, -1.0], [2.0, 0.0]), 2.0);
        assert_eq!(right_of([0.0, -1.0], [-2.0, 0.0]), -2.0);
    }

    // ---- 以下為重寫時補的邊界測試 ----

    #[test]
    fn driven_lanes_follow_the_way_through() {
        let prefab = split();
        // 駛入節點 0 前往車行道 1：用右邊兩條車道。
        assert_eq!(middle(&lanes_driven(&prefab, 0, 1, true)), Some([6.5, 0.0]));
        // 自車行道 1 來到節點 0 駛出：同樣是該邊兩條。
        assert_eq!(middle(&lanes_driven(&prefab, 0, 1, false)), Some([6.5, 0.0]));
        // 自車行道 2 無車道在節點 0 駛出（其車道是駛入的）。
        assert!(lanes_driven(&prefab, 0, 2, false).is_empty());
        // 節點不存在時一律空。
        assert!(lanes_at(&prefab, 99).is_empty());
        assert!(lanes_between(&prefab, 0, 99).is_empty());
        assert!(lanes_driven(&prefab, 99, 0, true).is_empty());
        assert_eq!(across(&prefab, 99, &[[0.0, 0.0]]), None);
        assert_eq!(across(&prefab, 0, &[]), None);
    }

    #[test]
    fn reservation_threshold_is_inclusive() {
        // 兩邊各一條車道、中線各偏 3.75 米：內緣間隔恰為 3 米，分岔。
        assert_eq!(
            carriageways_of(&[-3.75, 3.75]),
            Some(Carriageways { left: -3.75, left_lanes: 1, right: 3.75, right_lanes: 1 })
        );
        // 中線各偏 3.5 米：間隔 2.5 米，一條路。
        assert_eq!(carriageways_of(&[-3.5, 3.5]), None);
        // 恰在節點線上的車道歸入右邊；只有右邊時無兩方向可分。
        assert_eq!(directions_of(&[0.0]), None);
        assert_eq!(
            directions_of(&[-2.25, 0.0]),
            Some(Carriageways { left: -2.25, left_lanes: 1, right: 0.0, right_lanes: 1 })
        );
        assert_eq!(middle(&[]), None);
        assert_eq!(middle(&[[2.0, -4.0]]), Some([2.0, -4.0]));
    }

    #[test]
    fn aggregate_takes_the_upper_median() {
        // 偶數個量度取排序後較大的一個中位：[0, 10] 取 10，
        // 吻合者只有量度出 10 的那次。
        let look = aggregate(vec![
            Sample { centre: 0.0, divided: None, runs_on_right: None },
            Sample { centre: 10.0, divided: None, runs_on_right: None },
        ]);
        assert_eq!((look.offset, look.measured, look.agreeing), (10.0, 2, 1));
        assert_eq!(look.carriageways, None);
        assert_eq!(look.carriageways_agreeing, 0);
        assert_eq!(look.forward_right, None);
    }

    #[test]
    fn entry_lanes_mark_dedicated_and_shared() {
        // 出口分岔：三條入口車道，右邊一條只能出出口（專用），
        // 中間一條直行與出口皆可（共用），左邊一條只能直行。
        let prefab = Prefab {
            nodes: vec![
                node([0.0, 0.0], [0.0, -1.0], vec![0, 1, 2], vec![]),
                node([0.0, -40.0], [0.0, 1.0], vec![], vec![0, 1]),
                node([20.0, -38.0], [-0.3, 0.95], vec![], vec![2, 3]),
            ],
            map_points: Vec::new(),
            spawn_points: Vec::new(),
            triggers: Vec::new(),
            sign_count: 0,
            signal_model: false,
            material_sample: Vec::new(),
            curves: vec![
                lane([-4.5, 0.0], [-4.5, -40.0], vec![]),
                lane([0.0, 0.0], [0.0, -40.0], vec![3]),
                lane([4.5, 0.0], [20.0, -38.0], vec![]),
                lane([0.0, -20.0], [20.0, -38.0], vec![]),
            ],
        };
        // 往出口（節點 2）：中間共用、右邊專用、左邊不可用。
        let exit = entry_lanes(&prefab, 0, 2);
        assert_eq!(exit.len(), 3);
        assert_eq!((exit[0].usable, exit[0].dedicated), (false, false));
        assert_eq!((exit[1].usable, exit[1].dedicated), (true, false));
        assert_eq!((exit[2].usable, exit[2].dedicated), (true, true));
        // 直行（節點 1）：左邊專用直行、中間共用、右邊不可用。
        let straight = entry_lanes(&prefab, 0, 1);
        assert_eq!((straight[0].usable, straight[0].dedicated), (true, true));
        assert_eq!((straight[1].usable, straight[1].dedicated), (true, false));
        assert_eq!((straight[2].usable, straight[2].dedicated), (false, false));
        assert!(entry_lanes(&prefab, 0, 99).is_empty());
        assert!(entry_lanes(&prefab, 99, 1).is_empty());
    }
}
