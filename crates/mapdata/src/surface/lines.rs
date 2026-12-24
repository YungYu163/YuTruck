//! 遠看時的道路線：縮到道路比一個像素還窄、路面顯示不出來時，畫的是每條路的行車道，
//! 以及穿過 prefab 時車道怎樣走。還有隧道：一段路的哪些部分走在管子裏。

use std::collections::HashMap;

use crate::area::to_mercator;
use crate::geometry::{self, Point};
use crate::lanes::GAME_LANE;
use crate::tiles::{Feature, Geometry, Value};
use crate::world::{RoadClass, RoadLook};

/// 路口的線由哪個 zoom 起顯示：再遠便小得看不見，而且路口線數量很多。
const JUNCTION_MIN_ZOOM: u8 = 11;
/// 道路以概括形式畫的最後一個 zoom：只按級別、用該級別的典型寬度，路口段併入道路
/// 令高速公路穿過交流道不斷開，小缺口也接上。
const GENERALISED_LAST_ZOOM: u8 = 11;
/// 概括道路接合時跨過的缺口（米）：概括最後一個 zoom 下七分之一個像素。
const GENERALISED_JOIN_GAP: f32 = 5.0;
/// 近看時只接真正相接的端點：一厘米。
const DETAILED_JOIN_GAP: f32 = 0.01;

/// 管子的線離道路線多遠（超出道路半寬的部分）仍算它的隧道（米）：管子沿路中心走，
/// 它的燈沿管壁走。
const TUBE_SIDE_REACH: f32 = 4.0;
/// 管子比道路高或低多少仍算它的隧道（米）：它的燈在管頂之下。隧道上方的路要麼高很多，
/// 要麼橫過它。
const TUBE_HEIGHT_TOLERANCE: f32 = 8.0;
/// 管子要與道路多接近平行才算它的隧道：兩者夾角的餘弦（橫過隧道口上方的路是橫著走的）。
const TUBE_PARALLEL_COSINE: f32 = 0.9;
/// 一條路裏在隧道內或外的最短一段（管子段與段之間的缺口、路擦過管子末端），米：
/// 比這短的，併入前後兩段。
const TUBE_SHORT_RUN: f32 = 20.0;
/// 路的一步超出管子段末端多遠仍算在它旁邊（米，管子段以角度相接的地方）。
const TUBE_END_SLACK: f32 = 0.5;
/// 找管子用的格網（每格米數）：比任何路到它管子的距離都寬。
const TUBE_CELL_SIZE: f32 = 64.0;

/// 一個級別的道路由哪個 zoom 起顯示。
pub fn road_zoom(class: RoadClass) -> u8 {
    match class {
        RoadClass::Motorway => 6,
        RoadClass::Trunk => 8,
        RoadClass::Local => 11,
        RoadClass::Rail => 12,
        RoadClass::Minor => 13,
    }
}

/// 一條路的線，或者穿過路口的一條線，尚未接成長線。
pub struct RoadLine {
    pub points: Vec<Point>,
    pub class: RoadClass,
    pub width: f32,
    pub minzoom: u8,
    pub tunnel: bool,
}

impl RoadLine {
    /// 穿過路口的一段路。
    pub fn junction(points: Vec<Point>, class: RoadClass) -> Self {
        let minzoom = road_zoom(class).max(JUNCTION_MIN_ZOOM);
        Self { points, class, width: class.typical_width(), minzoom, tunnel: false }
    }
}

/// 由 `from` 指向 `to` 的單位方向；兩點重合（或距離不是正數）便沒有方向。
fn unit_direction(from: Point, to: Point) -> Option<Point> {
    let (dx, dz) = (to[0] - from[0], to[1] - from[1]);
    let length = dx.hypot(dz);
    (length > 0.0).then(|| [dx / length, dz / length])
}

/// 一段管子：兩端，以及兩端各有多高。
type StoredTubeSegment = (Point, Point, f32, f32);

/// 隧道管子，照它們的曲線項目所鋪，或者遊戲沿管內鋪的東西（燈、路緣）。
#[derive(Default)]
pub struct Tubes {
    segments_by_cell: HashMap<(i32, i32), Vec<StoredTubeSegment>>,
}

fn tube_cell_of(point: Point) -> (i32, i32) {
    ((point[0] / TUBE_CELL_SIZE).floor() as i32, (point[1] / TUBE_CELL_SIZE).floor() as i32)
}

/// 一段管子是否罩著路的一步：方向夠平行、步在段的兩端之間（容許少許超出）、
/// 橫向距離與高度差都在容許範圍內。
fn segment_covers_step(segment: StoredTubeSegment, at: Point, height: f32, way: Point, width: f32) -> bool {
    let (start, end, start_height, end_height) = segment;
    let Some(along) = unit_direction(start, end) else { return false };
    if (along[0] * way[0] + along[1] * way[1]).abs() < TUBE_PARALLEL_COSINE {
        return false;
    }
    // 要在段的旁邊，不是超出它的兩端（管子停的地方，隧道也停）。
    let length = (end[0] - start[0]).hypot(end[1] - start[1]);
    let projected = (at[0] - start[0]) * along[0] + (at[1] - start[1]) * along[1];
    if projected < -TUBE_END_SLACK || projected > length + TUBE_END_SLACK {
        return false;
    }
    let share = (projected / length).clamp(0.0, 1.0);
    let nearest = [start[0] + (end[0] - start[0]) * share, start[1] + (end[1] - start[1]) * share];
    let side_distance = (at[0] - nearest[0]).hypot(at[1] - nearest[1]);
    let tube_height = start_height + (end_height - start_height) * share;
    side_distance <= width / 2.0 + TUBE_SIDE_REACH && (height - tube_height).abs() <= TUBE_HEIGHT_TOLERANCE
}

impl Tubes {
    pub fn add(&mut self, points: &[Point], heights: &[f32]) {
        for (index, pair) in points.windows(2).enumerate() {
            let (start, end) = (pair[0], pair[1]);
            let (Some(&start_height), Some(&end_height)) = (heights.get(index), heights.get(index + 1)) else {
                continue;
            };
            let low_cell = tube_cell_of([start[0].min(end[0]), start[1].min(end[1])]);
            let high_cell = tube_cell_of([start[0].max(end[0]), start[1].max(end[1])]);
            for cell_x in low_cell.0..=high_cell.0 {
                for cell_z in low_cell.1..=high_cell.1 {
                    self.segments_by_cell
                        .entry((cell_x, cell_z))
                        .or_default()
                        .push((start, end, start_height, end_height));
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.segments_by_cell.is_empty()
    }

    /// 路的一步（中點 `at`、高度 `height`、方向 `way`、路寬 `width`）是否在某段管子裏。
    fn covers_step(&self, at: Point, height: f32, way: Point, width: f32) -> bool {
        let (cell_x, cell_z) = tube_cell_of(at);
        let mut neighbourhood = (cell_x - 1..=cell_x + 1).flat_map(|x| (cell_z - 1..=cell_z + 1).map(move |z| (x, z)));
        neighbourhood.any(|key| {
            self.segments_by_cell
                .get(&key)
                .into_iter()
                .flatten()
                .any(|&segment| segment_covers_step(segment, at, height, way, width))
        })
    }

    /// 一條路的線（x, y, z 點）裏，哪些步走在管子裏。
    pub fn steps_inside(&self, line: &[[f64; 3]], width: f32) -> Vec<bool> {
        let mut inside: Vec<bool> = line
            .windows(2)
            .map(|pair| {
                let (start, end) =
                    ([pair[0][0] as f32, pair[0][2] as f32], [pair[1][0] as f32, pair[1][2] as f32]);
                let middle = [(start[0] + end[0]) / 2.0, (start[1] + end[1]) / 2.0];
                let height = ((pair[0][1] + pair[1][1]) / 2.0) as f32;
                unit_direction(start, end).is_some_and(|way| self.covers_step(middle, height, way, width))
            })
            .collect();
        if !inside.contains(&true) {
            return inside;
        }
        // 路中間的短段，無論在內在外，都併入前後（兩端不算：這條路之前或之後的路
        // 會延續在內或在外）。
        let mut cumulative: Vec<f32> = vec![0.0];
        let mut travelled = 0.0f32;
        for pair in line.windows(2) {
            travelled += (pair[1][0] - pair[0][0]).hypot(pair[1][2] - pair[0][2]) as f32;
            cumulative.push(travelled);
        }
        settle_short_runs(&mut inside, &cumulative);
        inside
    }
}

/// 把連續同值的步切成段，回傳每段的（起點，終點後一格）。
fn run_spans(inside: &[bool]) -> Vec<(usize, usize)> {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for step in 0..inside.len() {
        match spans.last_mut() {
            Some((_, end)) if inside[*end - 1] == inside[step] => *end = step + 1,
            _ => spans.push((step, step + 1)),
        }
    }
    spans
}

/// 路中間最短的一段（`along` 是每步起訖的累積米數），短於 [`TUBE_SHORT_RUN`] 才算；
/// 兩端段不考慮。長度打平時 `min_by` 取最後出現的那段，這個取捨要保留。
fn shortest_interior_run(spans: &[(usize, usize)], along: &[f32]) -> Option<(usize, usize)> {
    spans
        .iter()
        .skip(1)
        .take(spans.len().saturating_sub(2))
        .map(|&(start, end)| (along[end] - along[start], start, end))
        .filter(|&(length, ..)| length < TUBE_SHORT_RUN)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, start, end)| (start, end))
}

/// 路的步裏中間的短段（`inside`，`along` 是每步起訖的累積米數），無論在內在外，
/// 都併入前後：最短的先併，每併一次便與鄰段合體，直到中間沒有一段短於
/// [`TUBE_SHORT_RUN`]（兩端不算：這條路之前或之後的路會延續在內或在外）。
/// 只走一遍按最初的段劃分的話，一段短段在另一段之後會取對方已變成的那邊，
/// 只是把轉換點搬走而非接合（內、外、內、外，中間兩段都短：變成內到最後；
/// 2026-11-11 檢視，minor 14）。
fn settle_short_runs(inside: &mut [bool], along: &[f32]) {
    loop {
        let spans = run_spans(inside);
        let Some((start, end)) = shortest_interior_run(&spans, along) else { return };
        let flipped = !inside[start];
        for step in &mut inside[start..end] {
            *step = flipped;
        }
    }
}

/// 按 `key` 把道路分組：組的次序是首次出現的次序，組內保持原來次序，
/// 匯出才可重現。`key` 回傳 `None` 的路不入任何組。
fn group_road_indices<K: Copy + Eq + std::hash::Hash>(
    roads: &[RoadLine],
    key: impl Fn(&RoadLine) -> Option<K>,
) -> Vec<(K, Vec<usize>)> {
    let mut group_of: HashMap<K, usize> = HashMap::new();
    let mut groups: Vec<(K, Vec<usize>)> = Vec::new();
    for (index, road) in roads.iter().enumerate() {
        let Some(group_key) = key(road) else { continue };
        let group = *group_of.entry(group_key).or_insert_with(|| {
            groups.push((group_key, Vec::new()));
            groups.len() - 1
        });
        groups[group].1.push(index);
    }
    groups
}

/// 一組道路接成的線，每條連同它最早出現那段的 zoom。
fn join_group(roads: &[RoadLine], members: &[usize], snap: f32) -> Vec<(Vec<Point>, u8)> {
    let lines: Vec<Vec<Point>> = members.iter().map(|&index| roads[index].points.clone()).collect();
    let earliest_zoom = |pieces: &[usize]| pieces.iter().map(|&piece| roads[members[piece]].minzoom).min();
    geometry::join_lines(&lines, snap)
        .into_iter()
        .map(|line| (line.points, earliest_zoom(&line.pieces).unwrap_or(u8::MAX)))
        .collect()
}

/// 道路作為圖磚 feature：段接成線（[`geometry::join_lines`]），近看一份，
/// 再概括一份給更遠看（接成的線由它最早那段的 zoom 起出現）。
/// 組保持首次出現的次序，匯出才可重現。
pub fn road_features(roads: Vec<RoadLine>) -> Vec<Feature> {
    let mut features = Vec::new();
    // 近看：級別、實際寬度、是否隧道都相同的才接在一起。
    let detailed_key = |road: &RoadLine| Some((road.class, road.width.to_bits(), road.tunnel));
    for ((class, width_bits, tunnel), members) in group_road_indices(&roads, detailed_key) {
        for (line, earliest) in join_group(&roads, &members, DETAILED_JOIN_GAP) {
            let minzoom = earliest.max(GENERALISED_LAST_ZOOM + 1);
            features.push(make_road_feature(&line, class, f32::from_bits(width_bits), minzoom, u8::MAX, tunnel));
        }
    }
    // 遠看：只按級別與是否隧道分組，用典型寬度；太遲才出現的路不入概括版。
    let generalised_key =
        |road: &RoadLine| (road.minzoom <= GENERALISED_LAST_ZOOM).then_some((road.class, road.tunnel));
    for ((class, tunnel), members) in group_road_indices(&roads, generalised_key) {
        for (line, earliest) in join_group(&roads, &members, GENERALISED_JOIN_GAP) {
            let feature = make_road_feature(&line, class, class.typical_width(), earliest, GENERALISED_LAST_ZOOM, tunnel);
            features.push(feature);
        }
    }
    features
}

// ── 近看的車道虛線 ──────────────────────────────────────────

/// 車道虛線寫入圖磚的最低 zoom：主圖磚只建到 14，寫 15 永遠不會入磚；
/// 實際顯示門檻由駕駛室樣式控制（15 起淡入，見 ui 的 style.ts），
/// 14 的圖磚在更近時過度放大顯示，座標單位已細至約 0.15 米。
const LANE_DASH_TILE_ZOOM: u8 = 14;
/// 相鄰同向車道中心的可信間距（米）：遊戲車道寬 4.5，逐條橫移可令它
/// 略有出入；超出此範圍者不是並排車道，不畫虛線。
const LANE_SPACING_MIN: f32 = 2.8;
const LANE_SPACING_MAX: f32 = 6.2;
/// 虛線離路面邊緣至少這麼遠（米）才畫：落在邊線或路肩上的是假車道。
const LANE_DASH_EDGE_MARGIN: f64 = 0.5;

/// 一條車道虛線（相鄰同向車道之間的中線），尚未接成長線。
pub struct LaneDash {
    pub points: Vec<Point>,
    pub class: RoadClass,
    pub tunnel: bool,
}

/// 一種道路外觀的實際車道中心：左、右兩邊各自離節點線的右偏
/// （左負右正，米），已做單邊外觀平移修正（見下）。佈局不自洽
/// （中心數與左右車道數不符、鐵路、私人、不可見、非有限數）
/// 時回傳 `None`，呼叫者不畫任何車道。虛線與行車線高亮共用
/// 此函數，兩處公式不漂移。
pub fn actual_lane_centres(look: &RoadLook) -> Option<(Vec<f32>, Vec<f32>)> {
    if look.class == RoadClass::Rail || look.no_vehicles || look.invisible {
        return None;
    }
    let left = look.left_lanes as usize;
    let right = look.right_lanes as usize;
    let count = look.lane_centre_count as usize;
    if left + right != count || count > look.lane_centres.len() {
        return None;
    }
    let centres = &look.lane_centres[..count];
    if centres.iter().any(|centre| !centre.is_finite()) {
        return None;
    }
    // 單邊外觀（高速公路一條車行道）：定義把車道全列在一邊，但遊戲
    // 實際把車道橫跨節點線排，奇數條時左邊多一條（0-3 外觀的車道在
    // 預製件節點上止於 +2.25、-2.25、-6.75；見 roads::undrawn_lane_reach）。
    // 照定義中心直接用會把車道推到路肩甚至路面之外，故整組平移
    // 回實際位置；屬左邊車道時鏡像。雙邊外觀的中心已是實際位置。
    let shift = if left == 0 && right > 0 {
        -(right.div_ceil(2) as f32) * GAME_LANE
    } else if right == 0 && left > 0 {
        (left.div_ceil(2) as f32) * GAME_LANE
    } else {
        0.0
    };
    let side = |centres: &[f32]| centres.iter().map(|centre| centre + shift).collect::<Vec<f32>>();
    Some((side(&centres[..left]), side(&centres[left..])))
}

/// 一種道路外觀的車道虛線離節點線的右偏（米，左負右正，升序）。
///
/// 只取同側相鄰車道中心的中點：左右兩邊是相反方向，中間的對向分界
/// 不在此列（1+1 道路因此無虛線，1+2 只畫兩條那邊的一條）。英國靠左
/// 不影響位置——虛線在同向車道之間，與行駛方向無關；不對稱佈局亦然，
/// 只按定義的左右分組，不推斷哪邊行車。
///
/// 佈局不自洽便回傳空：車道中心數目與左右車道數之和不符（例如混入
/// 較低等級的路肩車道）、鐵路、私人路段、遊戲不繪出的外觀、或中心
/// 不是有限數。`outer` 是該道路切面右、左兩側的路面終點（離中心
/// 距離，米）；落在路面邊緣以外的虛線逐條略去。
pub fn dash_offsets(look: &RoadLook, outer: [f64; 2]) -> Vec<f32> {
    let Some((left, right)) = actual_lane_centres(look) else {
        return Vec::new();
    };
    let mut offsets = Vec::new();
    // 只在同一邊內取相鄰對，永不跨越對向分界。
    for side in [&left, &right] {
        for pair in side.windows(2) {
            let spacing = (pair[1] - pair[0]).abs();
            if !(LANE_SPACING_MIN..=LANE_SPACING_MAX).contains(&spacing) {
                continue;
            }
            let at = f64::from((pair[0] + pair[1]) / 2.0);
            if at > -outer[1] + LANE_DASH_EDGE_MARGIN && at < outer[0] - LANE_DASH_EDGE_MARGIN {
                offsets.push(at as f32);
            }
        }
    }
    offsets.sort_by(|a, b| a.total_cmp(b));
    offsets
}

/// 車道虛線作為圖磚 feature：同級別、同隧道狀態的段接成長線，
/// 令虛線圖案沿路連續，不在每段道路起點重新起跳。
pub fn lane_dash_features(dashes: Vec<LaneDash>) -> Vec<Feature> {
    let mut groups: Vec<((RoadClass, bool), Vec<usize>)> = Vec::new();
    for (index, dash) in dashes.iter().enumerate() {
        let key = (dash.class, dash.tunnel);
        match groups.iter_mut().find(|(group_key, _)| *group_key == key) {
            Some((_, members)) => members.push(index),
            None => groups.push((key, vec![index])),
        }
    }
    let mut features = Vec::new();
    for ((class, tunnel), members) in groups {
        let lines: Vec<Vec<Point>> = members.iter().map(|&index| dashes[index].points.clone()).collect();
        for line in geometry::join_lines(&lines, DETAILED_JOIN_GAP) {
            let mut props = vec![("class", Value::Str(class.name().into()))];
            if tunnel {
                props.push(("tunnel", Value::Bool(true)));
            }
            features.push(Feature {
                layer: "lane_dash",
                minzoom: LANE_DASH_TILE_ZOOM,
                maxzoom: u8::MAX,
                props,
                geometry: Geometry::Lines(vec![line.points.iter().map(|&point| to_mercator(point)).collect()]),
            });
        }
    }
    features
}

fn make_road_feature(line: &[Point], class: RoadClass, width: f32, minzoom: u8, maxzoom: u8, tunnel: bool) -> Feature {
    let mut props = vec![("class", Value::Str(class.name().into())), ("width", Value::Num(f64::from(width)))];
    if tunnel {
        props.push(("tunnel", Value::Bool(true)));
    }
    Feature {
        layer: "road",
        minzoom,
        maxzoom,
        props,
        geometry: Geometry::Lines(vec![line.iter().map(|&point| to_mercator(point)).collect()]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 短段併入它周圍的段，最短的先併；長段與兩端段保留。
    #[test]
    fn short_stretches_join_those_round_them() {
        // 每步 1 米，按每段在內或在外的長度給出。
        let steps = |stretches: &[(bool, usize)]| -> (Vec<bool>, Vec<f32>) {
            let inside: Vec<bool> = stretches.iter().flat_map(|&(inside, n)| std::iter::repeat_n(inside, n)).collect();
            let along = (0..=inside.len()).map(|i| i as f32).collect();
            (inside, along)
        };
        let smoothed = |stretches: &[(bool, usize)]| {
            let (mut inside, along) = steps(stretches);
            settle_short_runs(&mut inside, &along);
            inside
        };
        // 內、外（10 米）、內（15 米）、外：先一段內，然後外。
        assert_eq!(smoothed(&[(true, 50), (false, 10), (true, 15), (false, 50)]), steps(&[(true, 75), (false, 50)]).0);
        // 兩段長的內之間一段短的外：全程在內。
        assert_eq!(smoothed(&[(true, 50), (false, 5), (true, 50)]), steps(&[(true, 105)]).0);
        // 長的外段保留；短的兩端段保留。
        let kept = [(false, 5), (true, 50), (false, 30), (true, 50), (false, 3)];
        assert_eq!(smoothed(&kept), steps(&kept).0);
    }

    fn tube() -> Tubes {
        let mut tubes = Tubes::default();
        tubes.add(&[[0.0, 0.0], [100.0, 0.0]], &[0.0, 0.0]);
        tubes
    }

    fn road(z: f64, y: f64, across: bool) -> Vec<[f64; 3]> {
        (0..30).map(|i| if across { [50.0, y, -60.0 + 4.0 * f64::from(i)] } else { [-30.0 + 8.0 * f64::from(i), y, z] }).collect()
    }

    #[test]
    fn marks_the_stretch_of_a_road_in_a_tube() {
        let inside = tube().steps_inside(&road(1.0, 0.0, false), 8.0);
        // 由 x -30 起每步 8 米：到 0 為止在外，沿管子 100 米在內，之後再在外。
        assert!(!inside[0] && inside[10] && !inside[20]);
    }

    #[test]
    fn a_road_over_a_tunnel_or_across_it_is_not_in_it() {
        assert!(!tube().steps_inside(&road(1.0, 30.0, false), 8.0).contains(&true));
        assert!(!tube().steps_inside(&road(0.0, 0.0, true), 8.0).contains(&true));
    }

    #[test]
    fn road_zoom_and_junction_floor() {
        assert_eq!(road_zoom(RoadClass::Motorway), 6);
        assert_eq!(road_zoom(RoadClass::Trunk), 8);
        assert_eq!(road_zoom(RoadClass::Local), 11);
        assert_eq!(road_zoom(RoadClass::Rail), 12);
        assert_eq!(road_zoom(RoadClass::Minor), 13);
        // 路口線有 zoom 下限：高速公路的路口段也要等到 11，次要道路本來更遲便照舊。
        assert_eq!(RoadLine::junction(Vec::new(), RoadClass::Motorway).minzoom, 11);
        assert_eq!(RoadLine::junction(Vec::new(), RoadClass::Minor).minzoom, 13);
        assert!(!RoadLine::junction(Vec::new(), RoadClass::Local).tunnel);
    }

    #[test]
    fn equal_short_runs_flip_the_later_one_first() {
        // 內 50、外 10、內 10、外 50：中間兩段同樣短，min_by 取後者先翻，
        // 結果是內 50、外 60；若先翻前者便會變成內 70、外 50。
        let mut inside: Vec<bool> = [(true, 50), (false, 10), (true, 10), (false, 50)]
            .iter()
            .flat_map(|&(value, n)| std::iter::repeat_n(value, n))
            .collect();
        let along: Vec<f32> = (0..=inside.len()).map(|i| i as f32).collect();
        settle_short_runs(&mut inside, &along);
        let expected: Vec<bool> = [(true, 50), (false, 60)]
            .iter()
            .flat_map(|&(value, n)| std::iter::repeat_n(value, n))
            .collect();
        assert_eq!(inside, expected);
    }

    #[test]
    fn settling_empty_or_single_run_changes_nothing() {
        let mut empty: Vec<bool> = Vec::new();
        settle_short_runs(&mut empty, &[0.0]);
        assert!(empty.is_empty());
        let mut single = vec![true, true];
        settle_short_runs(&mut single, &[0.0, 1.0, 2.0]);
        assert_eq!(single, [true, true]);
    }

    #[test]
    fn segment_cover_boundaries_are_inclusive() {
        let segment: StoredTubeSegment = ([0.0, 0.0], [100.0, 0.0], 0.0, 0.0);
        // 路寬 8：半寬加側向容許剛好 8 米，高度差剛好 8 米，都算在內。
        assert!(segment_covers_step(segment, [50.0, 8.0], 8.0, [1.0, 0.0], 8.0));
        assert!(!segment_covers_step(segment, [50.0, 8.1], 0.0, [1.0, 0.0], 8.0));
        assert!(!segment_covers_step(segment, [50.0, 0.0], 8.1, [1.0, 0.0], 8.0));
        // 超出末端剛好容許的 0.5 米算在旁邊，再多便不算。
        assert!(segment_covers_step(segment, [100.5, 0.0], 0.0, [1.0, 0.0], 8.0));
        assert!(!segment_covers_step(segment, [100.6, 0.0], 0.0, [1.0, 0.0], 8.0));
        // 逆向走同樣算平行；橫向走不算。
        assert!(segment_covers_step(segment, [50.0, 0.0], 0.0, [-1.0, 0.0], 8.0));
        assert!(!segment_covers_step(segment, [50.0, 0.0], 0.0, [0.0, 1.0], 8.0));
    }

    #[test]
    fn empty_tubes_and_degenerate_lines() {
        let tubes = Tubes::default();
        assert!(tubes.is_empty());
        assert!(tubes.steps_inside(&[], 8.0).is_empty());
        assert!(tubes.steps_inside(&[[0.0, 0.0, 0.0]], 8.0).is_empty());
        assert_eq!(unit_direction([1.0, 1.0], [1.0, 1.0]), None);
        assert_eq!(unit_direction([0.0, 0.0], [3.0, 4.0]), Some([0.6, 0.8]));
    }

    fn dash_look(class: RoadClass, left: u32, right: u32, centres: &[f32]) -> RoadLook {
        let mut lane_centres = [0.0f32; 8];
        lane_centres[..centres.len()].copy_from_slice(centres);
        RoadLook {
            class,
            lanes: left + right,
            left_lanes: left,
            right_lanes: right,
            lane_centres,
            lane_centre_count: centres.len() as u8,
            offset: 0.0,
            invisible: false,
            no_vehicles: false,
        }
    }

    #[test]
    fn dashes_sit_between_same_direction_lanes() {
        // 高速公路一條車行道（0+3）：定義中心全在右邊，實際車道橫跨
        // 節點線（+2.25、-2.25、-6.75），虛線在 0 與 -4.5，不在路肩。
        let motorway = dash_look(RoadClass::Motorway, 0, 3, &[2.25, 6.75, 11.25]);
        assert_eq!(dash_offsets(&motorway, [4.5, 9.0]), [-4.5, 0.0]);
        // 鏡像的另一條車行道（3+0）：虛線在 0 與 +4.5。
        let mirrored = dash_look(RoadClass::Motorway, 3, 0, &[-2.25, -6.75, -11.25]);
        assert_eq!(dash_offsets(&mirrored, [9.0, 4.5]), [0.0, 4.5]);
        // 分隔式 3+3（road_offset 2）：每邊兩條，中央分隔帶無虛線。
        let divided = dash_look(
            RoadClass::Motorway,
            3,
            3,
            &[-4.25, -8.75, -13.25, 4.25, 8.75, 13.25],
        );
        assert_eq!(dash_offsets(&divided, [15.5, 15.5]), [-11.0, -6.5, 6.5, 11.0]);
        // 1+1：相鄰的是對向車道，不畫；1+2 只畫兩條那邊。
        let local = dash_look(RoadClass::Local, 1, 1, &[-2.25, 2.25]);
        assert!(dash_offsets(&local, [4.5, 4.5]).is_empty());
        let uneven = dash_look(RoadClass::Local, 1, 2, &[-2.25, 2.25, 6.75]);
        assert_eq!(dash_offsets(&uneven, [9.0, 4.5]), [4.5]);
    }

    #[test]
    fn incoherent_layouts_get_no_dashes() {
        // 中心數目與左右車道數不符（混入低等級路肩車道）：不畫。
        let mixed = dash_look(RoadClass::Motorway, 0, 3, &[2.25, 6.75, 11.25, 15.75]);
        assert!(dash_offsets(&mixed, [9.0, 9.0]).is_empty());
        // 鐵路、私人路段、遊戲不繪出的外觀：不畫。
        let mut rail = dash_look(RoadClass::Rail, 0, 2, &[2.25, 6.75]);
        assert!(dash_offsets(&rail, [4.5, 4.5]).is_empty());
        rail.class = RoadClass::Minor;
        rail.no_vehicles = true;
        assert!(dash_offsets(&rail, [4.5, 4.5]).is_empty());
        rail.no_vehicles = false;
        rail.invisible = true;
        assert!(dash_offsets(&rail, [4.5, 4.5]).is_empty());
        // 間距不像並排車道（例如兩條分開的路）：不畫。
        let apart = dash_look(RoadClass::Trunk, 0, 2, &[2.25, 12.25]);
        assert!(dash_offsets(&apart, [20.0, 20.0]).is_empty());
        // 虛線落在路面邊緣之外：逐條略去，不畫假車道。
        let narrow = dash_look(RoadClass::Motorway, 0, 3, &[2.25, 6.75, 11.25]);
        assert_eq!(dash_offsets(&narrow, [4.5, 4.0]), [0.0]);
    }

    #[test]
    fn actual_centres_match_dash_midpoints() {
        // 0+3 單邊外觀：實際中心橫跨節點線，虛線在其相鄰中點。
        let motorway = dash_look(RoadClass::Motorway, 0, 3, &[2.25, 6.75, 11.25]);
        assert_eq!(actual_lane_centres(&motorway), Some((Vec::new(), vec![-6.75, -2.25, 2.25])));
        // 1+1：左右各一條，中心即對向兩車道（高亮層據此判定不亮）。
        let local = dash_look(RoadClass::Local, 1, 1, &[-2.25, 2.25]);
        assert_eq!(actual_lane_centres(&local), Some((vec![-2.25], vec![2.25])));
        // 不自洽佈局：無中心可信。
        let mixed = dash_look(RoadClass::Motorway, 0, 3, &[2.25, 6.75, 11.25, 15.75]);
        assert_eq!(actual_lane_centres(&mixed), None);
    }
}
