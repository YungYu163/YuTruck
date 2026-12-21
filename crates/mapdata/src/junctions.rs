//! 路線穿過路口的方式。遊戲的路線是一串地圖節點；相鄰兩節點若同屬一個
//! prefab（路口、圓環、車道收窄段），中間走的是 prefab 自身的導航車道：
//! 繞圓環順車流方向、過路口沿轉向車道。只讀路線經過的 sector，新路線可
//! 即時解析。
//!
//! 每個有選擇的路口另給轉向指示（[`Maneuver`]），用詞跟隨遊戲語音導航：
//! 轉彎、靠左／靠右、出口、掉頭、圓環第 N 出口。
//!
//! 遊戲路線沿道路中心線走，雙 carriageway 道路（高速公路）上即中央分隔帶；
//! 因此每節點另計橫向偏移，把路線移到實際行駛的一側，路口車道兩端亦接
//! 到偏移後的位置。

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use crate::files::{FileError, GameFiles};
use crate::geometry::{self, Point, PrefabPlacement, distance};
use crate::lanes::{self, Carriageways};
use crate::prefab::Prefab;
use crate::sector::ItemData;
use crate::surface::{
    self,
    roads::{self, Looks, Section},
};
use crate::world::{self, Definitions, MapError, Prefabs};

#[derive(Clone, Copy, Debug)]
/// 路線上的地圖節點：uid 與位置。
pub struct RouteNode {
    pub uid: u64,
    pub position: Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// 路線在路口的轉向種類。
pub enum Turn {
    SlightLeft,
    Left,
    SharpLeft,
    SlightRight,
    Right,
    SharpRight,
    UTurn,
    KeepLeft,
    KeepRight,
    ExitLeft,
    ExitRight,
    Roundabout(u8),
}

impl Turn {
    /// 頁面認識的名稱字串。
    pub fn name(self) -> &'static str {
        match self {
            Self::SlightLeft => "slight-left",
            Self::Left => "left",
            Self::SharpLeft => "sharp-left",
            Self::SlightRight => "slight-right",
            Self::Right => "right",
            Self::SharpRight => "sharp-right",
            Self::UTurn => "u-turn",
            Self::KeepLeft => "keep-left",
            Self::KeepRight => "keep-right",
            Self::ExitLeft => "exit-left",
            Self::ExitRight => "exit-right",
            Self::Roundabout(_) => "roundabout",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
/// 路口轉向：種類與轉角（度，右正），供繪製圓環出口位置。
pub struct Maneuver {
    pub turn: Turn,
    pub angle: f32,
}

#[derive(Clone, Debug, PartialEq)]
/// 路線穿過一個路口的方式：起點在路線中的索引、車道點列、轉向指示。
pub struct Junction {
    pub span: usize,
    pub path: Vec<Point>,
    pub maneuver: Option<Maneuver>,
}

#[derive(Clone, Debug, Default, PartialEq)]
/// 由遊戲檔案解析出的路線資料：各路口走法、橫向偏移、道路走向。
pub struct Ways {
    pub junctions: Vec<Junction>,
    pub shifts: Vec<(usize, f32)>,
    pub forward: Vec<Point>,
}

/// 轉向判定門檻（度）：直行、匝道分岔、微轉、一般轉彎、急轉。
/// SHARP（165 度）同時是圓環原路折返判定為掉頭的門檻，語意不可更動。
const STRAIGHT_LIMIT: f32 = 20.0;
const FORK_OTHER_LIMIT: f32 = 25.0;
const FORK_TAKEN_LIMIT: f32 = 50.0;
const SLIGHT_LIMIT: f32 = 45.0;
const PLAIN_TURN_LIMIT: f32 = 135.0;
const SHARP: f32 = 165.0;

/// 路線在 prefab 內由 `from` 入、`to` 出的轉向指示；無選擇或直行時為 `None`。
///
/// 圓環須同時滿足 prefab 有環且路線車道鏈實際行經環上（`chain_rounds_ring`），
/// 其他位置的迴圈不算；經圓環原路折返（轉角達 SHARP）報掉頭，不報出口編號。
/// 其餘情況按轉角分級；另有直行去路時屬分岔，再以車道數分出口／靠邊／無指示。
pub fn maneuver(prefab: &Prefab, from: usize, to: usize) -> Option<Maneuver> {
    let (chain, taken) = prefab.lanes(from, to)?;
    let ways: Vec<(usize, f32)> = (0..prefab.nodes.len())
        .filter(|&end| end != from && end != to)
        .filter_map(|end| prefab.lanes(from, end).map(|(_, length)| (end, length)))
        .collect();
    if ways.is_empty() {
        return None;
    }
    let way_in = prefab.nodes[from].direction;
    let turn_to = |end: usize| turn_degrees(way_in, prefab.nodes[end].direction.map(|d| -d));
    let angle = turn_to(to);
    if prefab.has_ring() && chain_rounds_ring(prefab, &chain) {
        if angle.abs() >= SHARP {
            return Some(Maneuver { turn: Turn::UTurn, angle });
        }
        let nearer = ways.iter().filter(|&&(_, length)| length < taken).count();
        return Some(Maneuver { turn: Turn::Roundabout((nearer + 1).min(u8::MAX as usize) as u8), angle });
    }
    let other = ways
        .iter()
        .map(|&(end, _)| (end, turn_to(end)))
        .filter(|&(_, other)| other.abs() < FORK_OTHER_LIMIT)
        .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()));
    let turn = match (angle.abs(), other) {
        (taken_angle, Some((other, _))) if taken_angle < FORK_TAKEN_LIMIT => {
            let ends = (prefab.nodes[to].position, prefab.nodes[other].position);
            let across = (ends.0[0] - ends.1[0]) * -way_in[1] + (ends.0[1] - ends.1[1]) * way_in[0];
            let right = if across.abs() > 0.5 { across > 0.0 } else { angle > turn_to(other) };
            let lanes = |end: usize| prefab.nodes[end].curves_out.len();
            match (lanes(to).cmp(&lanes(other)), right) {
                (Ordering::Less, true) => Turn::ExitRight,
                (Ordering::Less, false) => Turn::ExitLeft,
                (Ordering::Greater, _) => return None,
                (Ordering::Equal, true) => Turn::KeepRight,
                (Ordering::Equal, false) => Turn::KeepLeft,
            }
        }
        (a, _) if a < STRAIGHT_LIMIT => return None,
        (a, _) if a < SLIGHT_LIMIT => {
            if angle > 0.0 {
                Turn::SlightRight
            } else {
                Turn::SlightLeft
            }
        }
        (a, _) if a < PLAIN_TURN_LIMIT => {
            if angle > 0.0 {
                Turn::Right
            } else {
                Turn::Left
            }
        }
        (a, _) if a < SHARP => {
            if angle > 0.0 {
                Turn::SharpRight
            } else {
                Turn::SharpLeft
            }
        }
        _ => Turn::UTurn,
    };
    Some(Maneuver { turn, angle })
}

/// 路線車道鏈是否實際行經環：鏈上任一車道能沿 `next` 回到自身。
fn chain_rounds_ring(prefab: &Prefab, chain: &[usize]) -> bool {
    chain.iter().any(|&start| {
        let mut seen = vec![false; prefab.curves.len()];
        let mut stack: Vec<usize> = prefab.curves.get(start).map(|c| c.next.clone()).unwrap_or_default();
        while let Some(curve) = stack.pop() {
            if curve == start {
                return true;
            }
            if seen.get(curve).copied().unwrap_or(true) {
                continue;
            }
            seen[curve] = true;
            if let Some(next) = prefab.curves.get(curve) {
                stack.extend(next.next.iter().copied());
            }
        }
        false
    })
}

/// 由一個方向轉到另一方向的帶號角度（度，右正；x 東、z 南）。
fn turn_degrees(from: Point, to: Point) -> f32 {
    let cross = from[0] * to[1] - from[1] * to[0];
    let dot = from[0] * to[0] + from[1] * to[1];
    cross.atan2(dot).to_degrees()
}

/// 遊戲檔案、地圖名與解析路口所需的定義，開啟時一次讀好。
pub struct Junctions {
    game_files: GameFiles,
    map_name: String,
    defs: Definitions,
    road_looks: Looks,
}

impl Junctions {
    pub fn open(dir: &Path, map: &str) -> Result<Self, FileError> {
        Self::new(GameFiles::open(dir)?, map)
    }

    pub fn new(files: GameFiles, map: &str) -> Result<Self, FileError> {
        let definitions = world::load_definitions(&files)?;
        let looks = surface::road_looks(&files);
        Ok(Self { game_files: files, map_name: map.to_owned(), defs: definitions, road_looks: looks })
    }

    pub fn junctions(&self, nodes: &[RouteNode]) -> Result<Ways, MapError> {
        let sectors: BTreeSet<(i32, i32)> = nodes
            .iter()
            .flat_map(|node| {
                let (x, z) = world::sector_of(node.position);
                (x - 1..=x + 1).flat_map(move |x| (z - 1..=z + 1).map(move |z| (x, z)))
            })
            .collect();
        let map = world::load_sectors(&self.game_files, &self.map_name, &sectors)?;
        let mut prefabs_at: HashMap<u64, Vec<usize>> = HashMap::new();
        for (index, item) in map.items.iter().enumerate() {
            if let ItemData::Prefab { nodes, .. } = &item.data {
                for &uid in nodes {
                    prefabs_at.entry(uid).or_default().push(index);
                }
            }
        }
        let mut prefabs = Prefabs::new(&self.game_files, &self.defs);
        let shifted = resolve_offsets(&map, &self.defs, &self.road_looks, &mut prefabs, &prefabs_at, nodes);
        let mut junctions = Vec::new();
        let mut on_lanes: HashMap<usize, [f32; 2]> = HashMap::new();
        for (span, pair) in nodes.windows(2).enumerate() {
            let (from, to) = (pair[0], pair[1]);
            let Some(items) = prefabs_at.get(&from.uid) else { continue };
            for &index in items {
                let ItemData::Prefab { model, nodes: ends, origin, .. } = &map.items[index].data else { continue };
                let (Some(a), Some(b)) =
                    (ends.iter().position(|&uid| uid == from.uid), ends.iter().position(|&uid| uid == to.uid))
                else {
                    continue;
                };
                let Some(prefab) = prefabs.get(*model) else { continue };
                let count = prefab.nodes.len();
                let (Some(first), Some(origin_node)) =
                    (ends.first().and_then(|uid| map.nodes.get(uid)), prefab.nodes.get(*origin as usize))
                else {
                    continue;
                };
                let own = |world: usize| geometry::prefab_own_node(world, *origin as usize, count);
                let Some(path) = prefab.path(own(a), own(b)) else { continue };
                let placement = PrefabPlacement::new(origin_node, first);
                let placed: Vec<Point> = path.iter().map(|&p| placement.place(p)).collect();
                let barriers = prefab
                    .lanes(own(a), own(b))
                    .and_then(|(chain, _)| barrier_span(prefab, &chain, &path, &self.defs.barriers));
                if let Some(along) = barriers {
                    on_lanes.insert(span, along);
                } else if prefab.trucks_kept_apart(own(a), own(b)) {
                    on_lanes.insert(span, [0.5, 0.5]);
                }
                junctions.push(Junction { span, path: placed, maneuver: maneuver(prefab, own(a), own(b)) });
                break;
            }
        }
        let ends: HashMap<usize, Point> =
            junctions.iter().map(|junction| (junction.span + 1, junction.path[junction.path.len() - 1])).collect();
        let starts: HashMap<usize, Point> =
            junctions.iter().map(|junction| (junction.span, junction.path[0])).collect();
        let at = |node: usize| {
            shifted[node]
                .map(|(point, _, _)| point)
                .or_else(|| ends.get(&node).copied())
                .or_else(|| starts.get(&node).copied())
                .unwrap_or(nodes[node].position)
        };
        for junction in &mut junctions {
            let (start, end) = (shifted[junction.span], shifted[junction.span + 1]);
            if let Some(&along) = on_lanes.get(&junction.span) {
                junction.path = blend_from_lane_span(&junction.path, at(junction.span), at(junction.span + 1), along);
                continue;
            }
            junction.path = match (junction.maneuver, start, end) {
                (None, Some((from, _, leaving)), Some((to, _, arriving))) => straight_curve(from, leaving, to, arriving),
                _ => blend_to_endpoints(&junction.path, at(junction.span), at(junction.span + 1)),
            };
        }
        let shifts = shifted
            .iter()
            .enumerate()
            .filter_map(|(node, shifted)| {
                shifted.filter(|&(_, shift, _)| shift != 0.0).map(|(_, shift, _)| (node, shift))
            })
            .collect();
        let forward =
            nodes.iter().map(|node| map.nodes.get(&node.uid).map_or([1.0, 0.0], geometry::node_forward)).collect();
        Ok(Ways { junctions, shifts, forward })
    }
}

/// 道路兩幅路面間距小於此值（米）視為同一幅瀝青。
const MERGED_GAP: f64 = 0.05;

#[derive(Clone, Copy)]
/// 路線所在的一段道路：橫切面、兩方向車道、路線是否順其走向。
struct RoadAtNode<'a> {
    cross_section: &'a Section,
    directions: Option<Carriageways>,
    with_flow: bool,
}

/// 兩方向車道中線離道路中心線的橫向距離；單向道路為 `None`。
/// 兩幅路面有間隔時取各幅中線，同一幅時取各方向車道中線。
fn carriageway_offsets(cross: &Section, dirs: Option<Carriageways>) -> Option<[f32; 2]> {
    let dirs = dirs?;
    let gap = cross.inner.filter(|inner| inner[0] + inner[1] >= MERGED_GAP);
    Some(gap.map_or([dirs.right, -dirs.left], |inner| {
        [((inner[0] + cross.outer[0]) / 2.0) as f32, ((inner[1] + cross.outer[1]) / 2.0) as f32]
    }))
}

/// 路線在道路上離中心線多遠（向行駛方向右方為正）：
/// 雙向分幅取自己一側，單向取路面中線。
fn lateral_offset(cross: &Section, dirs: Option<Carriageways>, with_flow: bool, keeps_right: bool) -> f32 {
    match (carriageway_offsets(cross, dirs), keeps_right, with_flow) {
        (Some([right, _]), true, true) => right,
        (Some([_, left]), true, false) => left,
        (Some([_, left]), false, true) => -left,
        (Some([right, _]), false, false) => -right,
        (None, ..) => {
            let middle = ((cross.outer[0] - cross.outer[1]) / 2.0) as f32;
            if with_flow { middle } else { -middle }
        }
    }
}

/// 路段兩端橫向位置差在此內（米）視為同一條車道。
const LANE_MATCH_TOL: f32 = 1.0;

/// 逐節點解析路線實際位置、右偏距離與行駛方向：
/// 在道路上按路面規則，夾在兩路口之間則按兩端車道推算。
fn resolve_offsets(
    map: &world::Map,
    definitions: &Definitions,
    looks: &Looks,
    prefabs: &mut Prefabs,
    prefabs_at: &HashMap<u64, Vec<usize>>,
    nodes: &[RouteNode],
) -> Vec<Option<(Point, f32, Point)>> {
    let mut driven = |at: usize, other: usize, entering: bool| -> (Vec<Point>, Vec<Point>) {
        let (Some(here), Some(there)) = (nodes.get(at).map(|n| n.uid), nodes.get(other).map(|n| n.uid)) else {
            return Default::default();
        };
        let Some(items) = prefabs_at.get(&here) else { return Default::default() };
        items
            .iter()
            .find_map(|&index| {
                let ItemData::Prefab { model, nodes: ends, origin, .. } = &map.items[index].data else { return None };
                let (a, b) = (ends.iter().position(|&uid| uid == here)?, ends.iter().position(|&uid| uid == there)?);
                let prefab = prefabs.get(*model)?;
                let first = ends.first().and_then(|uid| map.nodes.get(uid))?;
                let placement = PrefabPlacement::new(prefab.nodes.get(*origin as usize)?, first);
                let own = |world: usize| geometry::prefab_own_node(world, *origin as usize, prefab.nodes.len());
                let lanes = lanes::lanes_driven(prefab, own(a), own(b), entering);
                let end = &prefab.nodes[own(a)];
                let both_ways = !end.curves_in.is_empty()
                    && !end.curves_out.is_empty()
                    && lanes::carriageways_at(prefab, own(a)).is_none();
                let road = if both_ways { lanes::lanes_at(prefab, own(a)) } else { Vec::new() };
                let place = |lanes: Vec<Point>| lanes.into_iter().map(|lane| placement.place(lane)).collect();
                Some((place(lanes), place(road)))
            })
            .unwrap_or_default()
    };
    let sections: HashMap<usize, Section> = roads::road_sections(map, definitions, looks).into_iter().collect();
    let roads: HashMap<(u64, u64), usize> = map
        .items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| match &item.data {
            ItemData::Road { start_node, end_node, .. } => Some(((*start_node, *end_node), index)),
            _ => None,
        })
        .collect();
    let road = |from: usize, to: usize| -> Option<RoadAtNode> {
        let (a, b) = (nodes.get(from)?.uid, nodes.get(to)?.uid);
        let (index, along) =
            roads.get(&(a, b)).map(|&road| (road, true)).or_else(|| roads.get(&(b, a)).map(|&road| (road, false)))?;
        let ItemData::Road { look, .. } = &map.items[index].data else { return None };
        Some(RoadAtNode { cross_section: sections.get(&index)?, directions: looks.get(*look).and_then(|look| look.ways), with_flow: along })
    };
    let way_at = |index: usize, along: Option<bool>| -> Option<Point> {
        let forward = geometry::node_forward(map.nodes.get(&nodes[index].uid)?);
        let along = along.unwrap_or_else(|| {
            let before = nodes[index.saturating_sub(1)].position;
            let after = nodes[(index + 1).min(nodes.len() - 1)].position;
            forward[0] * (after[0] - before[0]) + forward[1] * (after[1] - before[1]) >= 0.0
        });
        Some(if along { forward } else { [-forward[0], -forward[1]] })
    };
    let across = |index: usize, way: Point, lanes: &[Point]| -> Vec<f32> {
        let line = nodes[index].position;
        lanes.iter().map(|lane| lanes::right_of(way, [lane[0] - line[0], lane[1] - line[1]])).collect()
    };
    let found: Vec<_> = (0..nodes.len())
        .map(|index| {
            let on_road = road(index, index + 1).map(|road| (road, index, index + 1)).or_else(|| {
                index.checked_sub(1).and_then(|before| road(before, index).map(|road| (road, before, index)))
            });
            let (on, first, last) = match on_road {
                Some((on, first, last)) => (Some(on), first, last),
                None => (None, index, index),
            };
            let along = on.map(|on| on.with_flow);
            let way = way_at(index, along)?;
            let (ahead_way, behind_way) = (way_at(last, along)?, way_at(first, along)?);
            let (ahead, ahead_road) = driven(last, last + 1, true);
            let (behind, behind_road) =
                first.checked_sub(1).map_or_else(Default::default, |before| driven(first, before, false));
            let (ahead, behind) = (across(last, ahead_way, &ahead), across(first, behind_way, &behind));
            let road_both_ways = [across(last, ahead_way, &ahead_road), across(first, behind_way, &behind_road)];
            let both: Vec<f32> =
                ahead.iter().copied().filter(|a| behind.iter().any(|b| (a - b).abs() < LANE_MATCH_TOL)).collect();
            let middle = |lanes: &[f32]| (!lanes.is_empty()).then(|| lanes.iter().sum::<f32>() / lanes.len() as f32);
            let driven = middle(&both).or_else(|| middle(&ahead)).or_else(|| middle(&behind));
            Some((way, on, driven, road_both_ways.iter().find_map(|lanes| middle(lanes))))
        })
        .collect();
    let says: Vec<Option<bool>> = found
        .iter()
        .map(|node| {
            let (_, on, lanes, _) = node.as_ref()?;
            on.filter(|on| carriageway_offsets(on.cross_section, on.directions).is_some())?;
            lanes.map(|lanes| lanes >= 0.0)
        })
        .collect();
    let keeps_right = |index: usize| {
        let (back, on) = (says[..=index].iter().rev().flatten().next(), says[index..].iter().flatten().next());
        back.or(on).copied().unwrap_or(true)
    };
    let shifts: Vec<Option<f32>> = found
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let (_, on, lanes, both_ways) = node.as_ref()?;
            match on {
                Some(on) => Some(lateral_offset(on.cross_section, on.directions, on.with_flow, keeps_right(index))),
                None => lanes.or(*both_ways),
            }
        })
        .collect();
    let off_lanes: Vec<Option<f32>> = found
        .iter()
        .zip(&shifts)
        .map(|(node, shift)| {
            let (_, on, lanes, _) = node.as_ref()?;
            on.as_ref()?;
            Some((*shift)? - (*lanes)?)
        })
        .collect();
    let between_junctions = |node: usize| matches!(found[node], Some((_, None, _, None)));
    let off_between = |index: usize| -> f32 {
        let before = (0..index).rev().find(|&node| !between_junctions(node));
        let after = (index + 1..nodes.len()).find(|&node| !between_junctions(node));
        let off = |node: Option<usize>| node.and_then(|node| off_lanes[node]).unwrap_or(0.0);
        let along = |from: usize, to: usize| {
            (from..to).map(|node| distance(nodes[node].position, nodes[node + 1].position)).sum::<f32>()
        };
        let (first, last) = (before.unwrap_or(0), after.unwrap_or(nodes.len() - 1));
        off(before) + (off(after) - off(before)) * along(first, index) / along(first, last).max(1e-3)
    };
    found
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let (way, ..) = node.as_ref()?;
            let shift = shifts[index]? + if between_junctions(index) { off_between(index) } else { 0.0 };
            let at = nodes[index].position;
            Some(([at[0] - way[1] * shift, at[1] + way[0] * shift], shift, *way))
        })
        .collect()
}

/// 直行穿過路口時的 Hermite 曲線：切線長等於兩端距離，約每 8 米一點。
fn straight_curve(from: Point, leaving: Point, to: Point, arriving: Point) -> Vec<Point> {
    let length = distance(from, to);
    let segments = (length / 8.0).ceil().clamp(1.0, 64.0) as usize;
    (0..=segments).map(|i| geometry::hermite(from, leaving, to, arriving, length, i as f32 / segments as f32)).collect()
}

/// 把車道點列平移到起訖點上，兩端偏移沿長度線性過渡。
fn blend_to_endpoints(path: &[Point], start: Point, end: Point) -> Vec<Point> {
    let (Some(&first), Some(&last)) = (path.first(), path.last()) else { return Vec::new() };
    let (from, to) = ([start[0] - first[0], start[1] - first[1]], [end[0] - last[0], end[1] - last[1]]);
    let mut along = vec![0.0];
    for pair in path.windows(2) {
        along.push(along.last().unwrap() + distance(pair[0], pair[1]));
    }
    let total = along.last().copied().unwrap_or(0.0).max(f32::EPSILON);
    path.iter()
        .zip(&along)
        .map(|(p, &at)| {
            let t = at / total;
            [p[0] + from[0] + (to[0] - from[0]) * t, p[1] + from[1] + (to[1] - from[1]) * t]
        })
        .collect()
}

/// 同上，但中段 `[on[0], on[1]]` 完全貼著車道（收費亭、邊境閘口）。
fn blend_from_lane_span(path: &[Point], start: Point, end: Point, on: [f32; 2]) -> Vec<Point> {
    let (Some(&first), Some(&last)) = (path.first(), path.last()) else { return Vec::new() };
    let (from, to) = ([start[0] - first[0], start[1] - first[1]], [end[0] - last[0], end[1] - last[1]]);
    let shares = length_shares(path);
    let [on_from, on_to] = [on[0].clamp(0.0, 1.0), on[1].clamp(0.0, 1.0)];
    path.iter()
        .zip(&shares)
        .map(|(p, &t)| {
            let a = if t < on_from { 1.0 - t / on_from } else { 0.0 };
            let b = if t > on_to { (t - on_to) / (1.0 - on_to) } else { 0.0 };
            [p[0] + from[0] * a + to[0] * b, p[1] + from[1] * a + to[1] * b]
        })
        .collect()
}

/// 每點沿路徑長度的比例（首點 0、末點 1）。
fn length_shares(path: &[Point]) -> Vec<f32> {
    let mut along = vec![0.0];
    for pair in path.windows(2) {
        along.push(along.last().unwrap() + distance(pair[0], pair[1]));
    }
    let total = along.last().copied().unwrap_or(0.0).max(f32::EPSILON);
    along.iter().map(|at| at / total).collect()
}

/// 車道鏈經過閘門（收費亭／邊境）的位置比例範圍；無閘門為 `None`。
fn barrier_span(
    prefab: &Prefab,
    chain: &[usize],
    path: &[Point],
    barriers: &std::collections::HashSet<u64>,
) -> Option<[f32; 2]> {
    let shares = length_shares(path);
    let mut found: Option<[f32; 2]> = None;
    for curve in chain.iter().filter_map(|&curve| prefab.curves.get(curve)) {
        if !curve.semaphore.is_some_and(|profile| barriers.contains(&profile)) {
            continue;
        }
        let middle = curve.points(2)[1].0;
        let nearest =
            (0..path.len()).min_by(|&a, &b| distance(path[a], middle).total_cmp(&distance(path[b], middle)))?;
        let share = shares[nearest];
        found = Some(found.map_or([share, share], |[first, last]| [first.min(share), last.max(share)]));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefab::{NavCurve, PrefabNode};

    fn section(outer: [f64; 2], inner: Option<[f64; 2]>) -> Section {
        Section { outer, inner, strips: Vec::new(), ground_from: outer }
    }

    fn apart(out: f32) -> Option<Carriageways> {
        Some(Carriageways { left: -out, left_lanes: 2, right: out, right_lanes: 2 })
    }

    #[test]
    fn split_carriageway_runs_on_own_surface_middle() {
        let motorway = section([17.25, 17.25], Some([4.25, 4.25]));
        assert_eq!(lateral_offset(&motorway, apart(6.5), true, true), 10.75);
        assert_eq!(lateral_offset(&motorway, apart(6.5), false, true), 10.75);
        assert_eq!(lateral_offset(&motorway, apart(6.5), true, false), -10.75);
        assert_eq!(lateral_offset(&motorway, apart(6.5), false, false), -10.75);
        let uneven = section([14.0, 18.0], Some([4.0, 4.0]));
        assert_eq!(
            (lateral_offset(&uneven, apart(6.5), true, true), lateral_offset(&uneven, apart(6.5), false, true)),
            (9.0, 11.0)
        );
        assert_eq!(lateral_offset(&section([19.0, 19.0], Some([1.0, 1.0])), apart(8.75), true, true), 10.0);
    }

    #[test]
    fn single_surface_runs_on_own_lanes() {
        let road = section([12.45, 12.45], None);
        assert_eq!(
            (lateral_offset(&road, apart(6.75), true, true), lateral_offset(&road, apart(6.75), false, true)),
            (6.75, 6.75)
        );
        assert_eq!(
            (lateral_offset(&road, apart(6.75), true, false), lateral_offset(&road, apart(6.75), false, false)),
            (-6.75, -6.75)
        );
    }

    #[test]
    fn two_way_road_runs_on_own_side() {
        let road = section([3.75, 3.75], None);
        assert_eq!(
            (lateral_offset(&road, apart(2.25), true, true), lateral_offset(&road, apart(2.25), false, true)),
            (2.25, 2.25)
        );
        assert_eq!(lateral_offset(&road, apart(2.25), true, false), -2.25);
        assert_eq!(lateral_offset(&section([9.5, 9.5], Some([0.0, 0.0])), apart(4.75), true, true), 4.75);
        let split = section([11.0, 11.0], Some([1.0, 1.0]));
        assert_eq!(
            (lateral_offset(&split, apart(5.5), true, true), lateral_offset(&split, apart(5.5), false, true)),
            (6.0, 6.0)
        );
    }

    #[test]
    fn one_way_road_runs_on_surface_middle() {
        assert_eq!(lateral_offset(&section([9.0, 9.0], None), None, true, true), 0.0);
        let aside = section([0.0, 4.5], None);
        assert_eq!((lateral_offset(&aside, None, true, true), lateral_offset(&aside, None, false, true)), (-2.25, 2.25));
    }

    #[test]
    fn straight_curve_keeps_carriageway_offset() {
        let curve = straight_curve([0.0, 6.5], [1.0, 0.0], [100.0, 6.5], [1.0, 0.0]);
        assert_eq!((curve[0], curve[curve.len() - 1]), ([0.0, 6.5], [100.0, 6.5]));
        assert!(curve.iter().all(|p| (p[1] - 6.5).abs() < 1e-4));
        assert_eq!(curve.len(), 14);
    }

    fn prefab(ends: &[(Point, Point)], lanes: &[(Point, Point, Vec<usize>)]) -> Prefab {
        let near = |a: Point, b: Point| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.1;
        let nodes = ends
            .iter()
            .map(|&(position, direction)| PrefabNode {
                height: 0.0,
                position,
                direction,
                lanes: 0,
                curves_in: (0..lanes.len()).filter(|&i| near(lanes[i].0, position)).collect(),
                curves_out: (0..lanes.len()).filter(|&i| near(lanes[i].1, position)).collect(),
                rise: 0.0,
                terrain_points: Vec::new(),
            })
            .collect();
        let curves = lanes
            .iter()
            .map(|(start, end, next)| {
                let length = (end[0] - start[0]).hypot(end[1] - start[1]);
                let way = [(end[0] - start[0]) / length, (end[1] - start[1]) / length];
                NavCurve {
                    heights: [0.0, 0.0],
                    start: *start,
                    end: *end,
                    start_direction: way,
                    end_direction: way,
                    rotations: [[1.0, 0.0, 0.0, 0.0]; 2],
                    length,
                    next: next.clone(),
                    trucks: true,
                    semaphore: None,
                }
            })
            .collect();
        Prefab { nodes, map_points: Vec::new(), spawn_points: Vec::new(), triggers: Vec::new(), curves }
    }

    fn turn(prefab: &Prefab, from: usize, to: usize) -> Option<Turn> {
        maneuver(prefab, from, to).map(|maneuver| maneuver.turn)
    }

    #[test]
    fn crossing_turns_by_exit_angle() {
        let (south, east, north, west) = ([0.0, 20.0], [20.0, 0.0], [0.0, -20.0], [-20.0, 0.0]);
        let crossing = prefab(
            &[(south, [0.0, -1.0]), (east, [-1.0, 0.0]), (north, [0.0, 1.0]), (west, [1.0, 0.0])],
            &[(south, east, vec![]), (south, north, vec![]), (south, west, vec![])],
        );
        assert_eq!(turn(&crossing, 0, 1), Some(Turn::Right));
        assert_eq!(turn(&crossing, 0, 3), Some(Turn::Left));
        assert_eq!(turn(&crossing, 0, 2), None);
        let bend = prefab(&[(south, [0.0, -1.0]), (east, [-1.0, 0.0])], &[(south, east, vec![])]);
        assert_eq!(turn(&bend, 0, 1), None);
    }

    #[test]
    fn slip_road_exit_and_mainline_silence() {
        let (start, on, off) = ([0.0, 0.0], [-2.0, -40.0], [15.0, -38.0]);
        let exit = prefab(
            &[(start, [0.0, -1.0]), (on, [0.0, 1.0]), (off, [-0.3, 0.95])],
            &[(start, on, vec![]), ([1.0, 0.0], on, vec![]), (start, off, vec![])],
        );
        assert_eq!(turn(&exit, 0, 2), Some(Turn::ExitRight));
        assert_eq!(turn(&exit, 0, 1), None);
        let fork = prefab(
            &[(start, [0.0, -1.0]), (on, [0.0, 1.0]), (off, [-0.3, 0.95])],
            &[(start, on, vec![]), (start, off, vec![])],
        );
        assert_eq!(turn(&fork, 0, 2), Some(Turn::KeepRight));
        assert_eq!(turn(&fork, 0, 1), Some(Turn::KeepLeft));
    }

    #[test]
    fn roundabout_exits_counted_with_traffic() {
        let ring = [[0.0, 10.0], [10.0, 0.0], [0.0, -10.0], [-10.0, 0.0]];
        let (south, east, north, west) = ([0.0, 30.0], [30.0, 0.0], [0.0, -30.0], [-30.0, 0.0]);
        let roundabout = prefab(
            &[(south, [0.0, -1.0]), (east, [-1.0, 0.0]), (north, [0.0, 1.0]), (west, [1.0, 0.0])],
            &[
                (south, ring[0], vec![1]),
                (ring[0], ring[1], vec![2, 5]),
                (ring[1], ring[2], vec![3, 6]),
                (ring[2], ring[3], vec![4, 7]),
                (ring[3], ring[0], vec![1]),
                (ring[1], east, vec![]),
                (ring[2], north, vec![]),
                (ring[3], west, vec![]),
            ],
        );
        assert!(roundabout.has_ring());
        assert_eq!(turn(&roundabout, 0, 1), Some(Turn::Roundabout(1)));
        assert_eq!(turn(&roundabout, 0, 2), Some(Turn::Roundabout(2)));
        assert_eq!(turn(&roundabout, 0, 3), Some(Turn::Roundabout(3)));
    }

    #[test]
    fn roundabout_full_circle_back_is_uturn() {
        let ring = [[0.0, 10.0], [10.0, 0.0], [0.0, -10.0], [-10.0, 0.0]];
        let (south, east, north, west, back) =
            ([0.0, 30.0], [30.0, 0.0], [0.0, -30.0], [-30.0, 0.0], [6.0, 30.0]);
        let roundabout = prefab(
            &[
                (south, [0.0, -1.0]),
                (east, [-1.0, 0.0]),
                (north, [0.0, 1.0]),
                (west, [1.0, 0.0]),
                (back, [0.0, -1.0]),
            ],
            &[
                (south, ring[0], vec![1]),
                (ring[0], ring[1], vec![2, 5]),
                (ring[1], ring[2], vec![3, 6]),
                (ring[2], ring[3], vec![4, 7]),
                (ring[3], ring[0], vec![1]),
                (ring[1], east, vec![]),
                (ring[2], north, vec![]),
                (ring[3], west, vec![]),
                (ring[3], back, vec![]),
            ],
        );
        assert!(roundabout.has_ring());
        assert_eq!(turn(&roundabout, 0, 4), Some(Turn::UTurn));
        assert_eq!(turn(&roundabout, 0, 1), Some(Turn::Roundabout(1)));
        assert_eq!(turn(&roundabout, 0, 2), Some(Turn::Roundabout(2)));
    }

    #[test]
    fn unrelated_loop_is_not_a_roundabout() {
        let (south, east, north, west) = ([0.0, 20.0], [20.0, 0.0], [0.0, -20.0], [-20.0, 0.0]);
        let (a, b, c, d) = ([60.0, 60.0], [70.0, 60.0], [70.0, 70.0], [60.0, 70.0]);
        let crossing = prefab(
            &[(south, [0.0, -1.0]), (east, [-1.0, 0.0]), (north, [0.0, 1.0]), (west, [1.0, 0.0])],
            &[
                (south, east, vec![]),
                (south, north, vec![]),
                (south, west, vec![]),
                (a, b, vec![4]),
                (b, c, vec![5]),
                (c, d, vec![6]),
                (d, a, vec![3]),
            ],
        );
        assert!(crossing.has_ring());
        assert_eq!(turn(&crossing, 0, 1), Some(Turn::Right));
        assert_eq!(turn(&crossing, 0, 3), Some(Turn::Left));
    }

    #[test]
    fn lane_path_blended_onto_route_nodes() {
        let lane = [[0.0, 2.0], [10.0, 2.0], [20.0, 2.0]];
        let path = blend_to_endpoints(&lane, [0.0, 0.0], [20.0, 0.0]);
        assert_eq!(path.first(), Some(&[0.0, 0.0]));
        assert_eq!(path.last(), Some(&[20.0, 0.0]));
        assert!((path[1][1]).abs() < 1e-6);
        let path = blend_to_endpoints(&lane, [0.0, 0.0], [20.0, 4.0]);
        assert!((path[1][1] - 2.0).abs() < 1e-6 && (path[1][0] - 10.0).abs() < 1e-6);
    }

    #[test]
    fn toll_plaza_path_stays_on_truck_booth_lane() {
        let lanes = [[0.0, 2.0], [10.0, 12.0], [20.0, 12.0], [30.0, 12.0], [40.0, 2.0]];
        let path = blend_from_lane_span(&lanes, [0.0, 0.0], [40.0, 0.0], [0.5, 0.5]);
        assert_eq!((path[0], path[4]), ([0.0, 0.0], [40.0, 0.0]));
        assert_eq!(path[2], [20.0, 12.0]);
        assert!(path[1][1] > 10.0 && path[1][1] < 12.0 && path[3][1] > 10.0 && path[3][1] < 12.0);
        let path = blend_from_lane_span(&lanes, [0.0, 0.0], [40.0, 0.0], [0.25, 0.75]);
        assert_eq!((path[1], path[2], path[3]), ([10.0, 12.0], [20.0, 12.0], [30.0, 12.0]));
        assert_eq!((path[0], path[4]), ([0.0, 0.0], [40.0, 0.0]));
    }

    #[test]
    fn turn_names_cover_every_variant() {
        let names = [
            Turn::SlightLeft.name(),
            Turn::Left.name(),
            Turn::SharpLeft.name(),
            Turn::SlightRight.name(),
            Turn::Right.name(),
            Turn::SharpRight.name(),
            Turn::UTurn.name(),
            Turn::KeepLeft.name(),
            Turn::KeepRight.name(),
            Turn::ExitLeft.name(),
            Turn::ExitRight.name(),
            Turn::Roundabout(2).name(),
        ];
        assert_eq!(
            names,
            [
                "slight-left", "left", "sharp-left", "slight-right", "right", "sharp-right", "u-turn",
                "keep-left", "keep-right", "exit-left", "exit-right", "roundabout",
            ]
        );
    }

    #[test]
    fn turn_degrees_sign_and_wrap_boundaries() {
        // x 向東、z 向南：向北（-z）右轉指向東為 +90，左轉指向西為 -90。
        assert!((turn_degrees([0.0, -1.0], [1.0, 0.0]) - 90.0).abs() < 1e-4);
        assert!((turn_degrees([0.0, -1.0], [-1.0, 0.0]) + 90.0).abs() < 1e-4);
        assert!(turn_degrees([0.0, -1.0], [0.0, -1.0]).abs() < 1e-4);
        // 完全反向的絕對值是 180，必然達到 SHARP（165）掉頭門檻。
        assert!((turn_degrees([0.0, -1.0], [0.0, 1.0]).abs() - 180.0).abs() < 1e-4);
        assert!(SHARP < 180.0 && SHARP > PLAIN_TURN_LIMIT);
    }

    #[test]
    fn blending_empty_and_single_point_paths() {
        assert!(blend_to_endpoints(&[], [0.0, 0.0], [1.0, 1.0]).is_empty());
        assert!(blend_from_lane_span(&[], [0.0, 0.0], [1.0, 1.0], [0.5, 0.5]).is_empty());
        // 單點路徑長度為零：比例以 EPSILON 兜底，結果仍落在起點偏移處。
        let single = blend_to_endpoints(&[[5.0, 5.0]], [0.0, 0.0], [9.0, 9.0]);
        assert_eq!(single, [[0.0, 0.0]]);
        assert_eq!(length_shares(&[[0.0, 0.0], [3.0, 4.0]]), [0.0, 1.0]);
    }
}
