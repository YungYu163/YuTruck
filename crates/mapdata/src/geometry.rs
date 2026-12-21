//! 把地圖的節點與物件化成地面平面上的形狀（x 向東、z 向南，單位米）。

use std::collections::HashMap;

use crate::prefab::PrefabNode;
use crate::sector::Node;

pub type Point = [f32; 2];

/// 節點在地面上的指向：沿道路由起點節點駛向終點節點的方向。
/// 節點的旋轉是四元數 (w, x, y, z)，旋轉遊戲的正前方 (0, 0, -1)。
pub fn node_forward(node: &Node) -> Point {
    let [w, _, y, _] = node.rotation;
    let yaw = 2.0 * y.atan2(w);
    [-yaw.sin(), -yaw.cos()]
}

/// 節點指向的陡度：每前進一米上升（正）或下降（負）多少。
fn slope_ratio(node: &Node) -> f32 {
    let [w, x, y, z] = node.rotation;
    // 旋轉後的正前方 (0, 0, -1)：取其向上分量，除以地面投影長度。
    let up = -2.0 * (y * z - w * x);
    let ground = (1.0 - up * up).max(0.0).sqrt().max(1e-3);
    up / ground
}

pub fn node_point(node: &Node) -> Point {
    [node.position[0], node.position[2]]
}

/// 把遊戲的正前方 (0, -1) 轉到 `direction` 所需的偏航角（繞向上軸）。
fn heading_yaw(direction: Point) -> f32 {
    (-direction[0]).atan2(-direction[1])
}

/// 把點繞原點轉 `yaw` 弧度（地面平面，x 東、z 南）。
fn spin_point(p: Point, yaw: f32) -> Point {
    let (sin, cos) = yaw.sin_cos();
    [p[0] * cos + p[1] * sin, -p[0] * sin + p[1] * cos]
}

/// 兩點的直線距離（米）。
fn straight_span(a: Point, b: Point) -> f32 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
}

/// 方向向量拉長到 `length`，作曲線切線用。
fn scaled_tangent(direction: Point, length: f32) -> Point {
    [direction[0] * length, direction[1] * length]
}

/// 三次 Hermite 基底權重，參數 `s` 在 0..1：依次對應起點位置、
/// 起點切線、終點位置、終點切線。
fn hermite_weights(s: f32) -> (f32, f32, f32, f32) {
    let (s2, s3) = (s * s, s * s * s);
    (2.0 * s3 - 3.0 * s2 + 1.0, s3 - 2.0 * s2 + s, -2.0 * s3 + 3.0 * s2, s3 - s2)
}

/// 道路的中心線：兩節點之間的三次 Hermite 曲線，出發與到達方向
/// 依兩節點指向，切線長度等於兩節點的直線距離（遊戲本身的道路曲線）。
pub fn road_curve(start: &Node, end: &Node) -> Vec<Point> {
    let (p0, p1) = (node_point(start), node_point(end));
    let length = straight_span(p0, p1);
    let (f0, f1) = (node_forward(start), node_forward(end));
    let (m0, m1) = (scaled_tangent(f0, length), scaled_tangent(f1, length));
    let segments = curve_step_count(start, end);
    // 切線本身已是所需長度：乘以 1，精確無誤差。
    (0..=segments).map(|i| hermite(p0, m0, p1, m1, 1.0, i as f32 / segments as f32)).collect()
}

/// 遊戲的道路曲線在參數 `s`（0..1）處的點：由 `p0` 沿 `f0` 出發、
/// 沿 `f1` 抵達 `p1`，切線長 `length`，即三次 Hermite 曲線。
pub fn hermite(p0: Point, f0: Point, p1: Point, f1: Point, length: f32, s: f32) -> Point {
    let (h00, h10, h01, h11) = hermite_weights(s);
    [
        h00 * p0[0] + h10 * f0[0] * length + h01 * p1[0] + h11 * f1[0] * length,
        h00 * p0[1] + h10 * f0[1] * length + h01 * p1[1] + h11 * f1[1] * length,
    ]
}

/// 道路中心線分多少段繪製（見 [`road_curve`]）：約每 8 米一段，
/// 足夠應付最近縮放下最急的彎。
fn curve_step_count(start: &Node, end: &Node) -> usize {
    let (p0, p1) = (node_point(start), node_point(end));
    let length = straight_span(p0, p1);
    ((length / 8.0).ceil() as usize).clamp(1, 64)
}

/// 道路中心線在 [`road_curve`] 每個取樣點的高度（米）：沿兩節點
/// 坡度爬升（見 [`curve_frames`]）。
pub fn road_heights(start: &Node, end: &Node) -> Vec<f32> {
    curve_frames(start, end, curve_step_count(start, end)).iter().map(|frame| frame.height).collect()
}

/// 單位方向：由 `a` 指向 `b`；兩點重合時 `None`。
fn unit_heading(a: Point, b: Point) -> Option<Point> {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let length = dx.hypot(dz);
    (length > 0.0).then(|| [dx / length, dz / length])
}

/// 折線在第 `i` 點的行進方向：前後兩段方向的角平分線；
/// 端點只取相鄰一段；前後皆退化（重合點）時 `None`。
fn heading_at(points: &[Point], i: usize) -> Option<Point> {
    let before = i.checked_sub(1).and_then(|b| unit_heading(points[b], points[i]));
    let after = points.get(i + 1).and_then(|&next| unit_heading(points[i], next));
    match (before, after) {
        (Some(b), Some(a)) => {
            let sum = [b[0] + a[0], b[1] + a[1]];
            let length = sum[0].hypot(sum[1]);
            // 恰好掉頭時平分線消失，退回後段方向。
            Some(if length > 1e-6 { [sum[0] / length, sum[1] / length] } else { a })
        }
        (Some(d), None) | (None, Some(d)) => Some(d),
        (None, None) => None,
    }
}

/// 把 `points` 整體向行進方向的右側移 `shift` 米（x 東、z 南），
/// 每點沿該處折線的角平分線橫移。
pub fn offset_line(points: &[Point], shift: f32) -> Vec<Point> {
    if shift == 0.0 {
        return points.to_vec();
    }
    offset_line_by(points, &vec![shift; points.len()])
}

/// 把 `points` 每點各向行進方向右側移對應的 `shifts` 米，
/// 方式同 [`offset_line`]。
pub fn offset_line_by(points: &[Point], shifts: &[f32]) -> Vec<Point> {
    if points.len() < 2 {
        return points.to_vec();
    }
    (0..points.len())
        .map(|i| {
            let Some(way) = heading_at(points, i) else { return points[i] };
            let shift = shifts.get(i).copied().unwrap_or(0.0);
            [points[i][0] - way[1] * shift, points[i][1] + way[0] * shift]
        })
        .collect()
}

/// 道路或地形曲線上的一個取樣點。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub point: Point,
    /// 行進方向右側的地面方向。
    pub right: Point,
    /// 曲線在該處的高度（米）。
    pub height: f32,
}

/// 道路或地形曲線的取樣框：參數均分 `segments` 步。
pub fn curve_frames(start: &Node, end: &Node, segments: usize) -> Vec<Frame> {
    let (p0, p1) = (node_point(start), node_point(end));
    let length = straight_span(p0, p1);
    let (f0, f1) = (node_forward(start), node_forward(end));
    let (m0, m1) = (scaled_tangent(f0, length), scaled_tangent(f1, length));
    let (y0, y1) = (start.position[1], end.position[1]);
    let (n0, n1) = (slope_ratio(start) * length, slope_ratio(end) * length);
    let steps = segments.max(1);
    (0..=steps)
        .map(|i| {
            let s = i as f32 / steps as f32;
            let (h00, h10, h01, h11) = hermite_weights(s);
            let point = [
                h00 * p0[0] + h10 * m0[0] + h01 * p1[0] + h11 * m1[0],
                h00 * p0[1] + h10 * m0[1] + h01 * p1[1] + h11 * m1[1],
            ];
        // 曲線方向（導數），向右轉四分之一圈即右側方向。
            let s2 = s * s;
            let (d00, d10, d01, d11) =
                (6.0 * s2 - 6.0 * s, 3.0 * s2 - 4.0 * s + 1.0, -6.0 * s2 + 6.0 * s, 3.0 * s2 - 2.0 * s);
            let tangent = [
                d00 * p0[0] + d10 * m0[0] + d01 * p1[0] + d11 * m1[0],
                d00 * p0[1] + d10 * m0[1] + d01 * p1[1] + d11 * m1[1],
            ];
            let norm = (tangent[0].powi(2) + tangent[1].powi(2)).sqrt().max(f32::EPSILON);
            Frame {
                point,
                right: [-tangent[1] / norm, tangent[0] / norm],
                height: h00 * y0 + h10 * n0 + h01 * y1 + h11 * n1,
            }
        })
        .collect()
}

/// 三次貝茲基底：參數 `t` 在 0..1 的四個權重。
fn cubic_basis(t: f32) -> [f32; 4] {
    let s = 1.0 - t;
    [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t]
}

/// 4×4 貝茲曲面片在 (`u`, `v`)（皆 0..1）處的點。
/// `points` 以 `[x][z]` 排列，每個為 (x, y, z)。
pub fn bezier_patch_point(points: &[[[f32; 3]; 4]; 4], u: f32, v: f32) -> [f32; 3] {
    let (bu, bv) = (cubic_basis(u), cubic_basis(v));
    let mut point = [0.0; 3];
    for (i, row) in points.iter().enumerate() {
        for (j, control) in row.iter().enumerate() {
            let weight = bu[i] * bv[j];
            for axis in 0..3 {
                point[axis] += weight * control[axis];
            }
        }
    }
    point
}

/// 把相對 `node` 給出的點（節點自身座標系：正前方為 -z）轉到世界座標。
pub fn from_node_frame(node: &Node, p: Point) -> Point {
    let r = spin_point(p, heading_yaw(node_forward(node)));
    [node.position[0] + r[0], node.position[2] + r[1]]
}

/// 預製件（prefab）的擺放：其 `origin` 節點落在世界節點 `at` 上，
/// 並轉到相同指向。負責把預製件自身空間的點映射到世界。
pub struct PrefabPlacement {
    origin: Point,
    at: Point,
    yaw: f32,
}

impl PrefabPlacement {
    pub fn new(origin: &PrefabNode, at: &Node) -> Self {
        Self {
            origin: origin.position,
            at: node_point(at),
            yaw: heading_yaw(node_forward(at)) - heading_yaw(origin.direction),
        }
    }

    pub fn place(&self, p: Point) -> Point {
        let r = spin_point([p[0] - self.origin[0], p[1] - self.origin[1]], self.yaw);
        [self.at[0] + r[0], self.at[1] + r[1]]
    }

    /// 一個能代表此擺放的節點（原點落在預製件 0 點映射處，
    /// 按其偏航角轉向），供「擺在節點上」的物件使用（buildings.rs）。
    pub fn as_node(&self) -> Node {
        let shift = spin_point(self.origin, self.yaw);
        let (sin, cos) = (self.yaw / 2.0).sin_cos();
        Node {
            uid: 0,
            position: [self.at[0] - shift[0], 0.0, self.at[1] - shift[1]],
            rotation: [cos, 0.0, sin, 0.0],
            backward_item: 0,
            forward_item: 0,
            flags: 0,
        }
    }
}

/// 預製件自身第 `index` 個節點，對應物件世界節點清單中的哪一個：
/// 物件由預製件的原點節點起列其節點。
pub fn prefab_world_node(index: usize, origin: usize, node_count: usize) -> usize {
    (index + node_count - origin % node_count) % node_count
}

/// 物件的第 `world` 個世界節點，是預製件自身的哪一個節點
/// （[`prefab_world_node`] 的反向）。
pub fn prefab_own_node(world: usize, origin: usize, node_count: usize) -> usize {
    (world + origin) % node_count.max(1)
}

/// 由多段拼成的一條線：其點，以及由哪些段組成。
#[derive(Clone, Debug, PartialEq)]
pub struct JoinedLine {
    pub points: Vec<Point>,
    pub pieces: Vec<usize>,
}

/// 拼線在三段以上交匯處容許的最大轉角（兩段相接時不論多急都跟
/// 道路走），弧度，約 50°。
pub(crate) const STROKE_TURN: f32 = 0.87;

/// 一個線段端點的標識：(線的索引, 是否為起點)。
type LineEnd = (usize, bool);

/// 視作同一個點的距離（米）：端點相距在此之內，拼合時不重複留點。
const COINCIDENT: f32 = 0.01;

/// 端點索引：按空間格子分桶，方便找某點附近的全部端點。
struct EndIndex<'a> {
    lines: &'a [Vec<Point>],
    cell: f32,
    buckets: HashMap<(i64, i64), Vec<LineEnd>>,
}

impl<'a> EndIndex<'a> {
    fn build(lines: &'a [Vec<Point>], snap: f32) -> Self {
        let cell = snap.max(COINCIDENT);
        let mut index = EndIndex { lines, cell, buckets: HashMap::new() };
        for (i, line) in lines.iter().enumerate().filter(|(_, line)| line.len() >= 2) {
            index.buckets.entry(index.cell_of(line[0])).or_default().push((i, true));
            index.buckets.entry(index.cell_of(line[line.len() - 1])).or_default().push((i, false));
        }
        index
    }

    fn cell_of(&self, p: Point) -> (i64, i64) {
        ((p[0] / self.cell).floor() as i64, (p[1] / self.cell).floor() as i64)
    }

    /// 端點本身的座標。
    fn end_point(&self, (index, start): LineEnd) -> Point {
        if start { self.lines[index][0] } else { self.lines[index][self.lines[index].len() - 1] }
    }

    /// `p` 的吸附距離內的全部端點，按 (線索引, 是否起點) 排序，
    /// 保證同一輸入永遠以同一方式拼合。
    fn ends_near(&self, p: Point) -> Vec<LineEnd> {
        let (cx, cy) = self.cell_of(p);
        let mut near: Vec<LineEnd> = (-1..=1)
            .flat_map(|dx| (-1..=1).map(move |dy| (cx + dx, cy + dy)))
            .filter_map(|key| self.buckets.get(&key))
            .flatten()
            .copied()
            .filter(|&end| distance(self.end_point(end), p) <= self.cell)
            .collect();
        near.sort_unstable();
        near
    }

    /// 由端點出發、朝遠離該端點方向排列的一段線。
    fn piece_from(&self, (index, start): LineEnd) -> Vec<Point> {
        if start {
            self.lines[index].clone()
        } else {
            self.lines[index].iter().rev().copied().collect()
        }
    }

    /// 一條以 `heading` 方向駛入 `p` 的線接下來走哪段：該處只有
    /// 另一個端點時就是它；三段以上交匯（路口）時取轉角最小、
    /// 且不超過 [`STROKE_TURN`] 的一段。已用過的段不再取。
    fn continuation(&self, p: Point, heading: Point, used: &[bool]) -> Option<LineEnd> {
        let ends = self.ends_near(p);
        let free = ends.iter().copied().filter(|&(index, _)| !used[index]);
        if ends.len() == 2 {
            return free.into_iter().next();
        }
        free.map(|end| {
            let piece = self.piece_from(end);
            (turn(heading, [piece[1][0] - piece[0][0], piece[1][1] - piece[0][1]]), end)
        })
        .filter(|(angle, _)| *angle < STROKE_TURN)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, end)| end)
    }
}

/// 把一段線接上正在拼的線的尾端：端點重合時跳過重複的第一點，
/// 有小間隙則直接跨接、不移動任何點。
fn append_piece(points: &mut Vec<Point>, piece: &[Point]) {
    let tail = points[points.len() - 1];
    let skip = usize::from(distance(piece[0], tail) <= COINCIDENT);
    points.extend(&piece[skip..]);
}

/// 把端點相接（相距 `snap` 米內；有間隙便跨接、不移動任何點）的線
/// 拼成長線：兩端相接便拼；三段以上交匯（路口）時，線沿最直的
/// 一段走下去，其餘各自成線（製圖所稱的 stroke）。少於兩點的線
/// 不入結果。同一組線永遠以同一方式拼合。
pub fn join_lines(lines: &[Vec<Point>], snap: f32) -> Vec<JoinedLine> {
    let index = EndIndex::build(lines, snap);
    let mut used = vec![false; lines.len()];
    let mut joined = Vec::new();
    for first in 0..lines.len() {
        if used[first] || lines[first].len() < 2 {
            continue;
        }
        used[first] = true;
        let mut points = lines[first].clone();
        let mut pieces = vec![first];
        // 接在起點之前的部分反向存放（逐段加在尾端，而非每段都插到
        // 最前面造成平方級搬移）：點由起點向後排，段號亦然，
        // 最後整體反轉接回。
        let (mut back, mut back_pieces): (Vec<Point>, Vec<usize>) = (Vec::new(), Vec::new());
        // 先由尾端向前接，再由起點向後接。
        loop {
            let (tail, before) = (points[points.len() - 1], points[points.len() - 2]);
            let Some(end) = index.continuation(tail, [tail[0] - before[0], tail[1] - before[1]], &used) else {
                break;
            };
            used[end.0] = true;
            pieces.push(end.0);
            append_piece(&mut points, &index.piece_from(end));
        }
        loop {
            // 已拼線的第一點與其後一點（考慮反向存放的 back）。
            let head = back.last().copied().unwrap_or(points[0]);
            let after = match back.len() {
                0 => points[1],
                1 => points[0],
                n => back[n - 2],
            };
            let Some(end) = index.continuation(head, [head[0] - after[0], head[1] - after[1]], &used) else {
                break;
            };
            used[end.0] = true;
            back_pieces.push(end.0);
            // back 為空時以 head 為錨點起步：先放入 head 本身，
            // 令 append_piece 的重合判斷與原行為一致。
            if back.is_empty() {
                back.push(head);
            }
            append_piece(&mut back, &index.piece_from(end));
        }
        back.reverse();
        // back 的首點（反轉後為末點）與 points 首點是同一點，去掉重複。
        if !back.is_empty() {
            back.pop();
        }
        back.extend(points);
        back_pieces.reverse();
        back_pieces.extend(pieces);
        joined.push(JoinedLine { points: back, pieces: back_pieces });
    }
    joined
}

/// `a` 與 `b` 相距多少（米）。
pub(crate) fn distance(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// 兩個方向之間的夾角（弧度）：直行 0、掉頭 π；
/// 任一方向長度為零時作 π。
pub(crate) fn turn(a: Point, b: Point) -> f32 {
    let lengths = a[0].hypot(a[1]) * b[0].hypot(b[1]);
    if lengths == 0.0 {
        return std::f32::consts::PI;
    }
    ((a[0] * b[0] + a[1] * b[1]) / lengths).clamp(-1.0, 1.0).acos()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_node(x: f32, z: f32, yaw: f32) -> Node {
        let half = yaw / 2.0;
        Node {
            uid: 0,
            position: [x, 0.0, z],
            rotation: [half.cos(), 0.0, half.sin(), 0.0],
            backward_item: 0,
            forward_item: 0,
            flags: 0,
        }
    }

    fn near_point(a: Point, b: Point) -> bool {
        (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
    }

    #[test]
    fn offsets_a_line_to_the_right_of_its_way() {
        // 向北行（-z）：右側是東。轉角沿角平分線移動。
        let line = offset_line(&[[0.0, 0.0], [0.0, -10.0], [10.0, -10.0]], 2.0);
        assert_eq!(line[0], [2.0, 0.0]);
        assert!((line[2][0] - 10.0).abs() < 1e-6 && (line[2][1] + 8.0).abs() < 1e-6);
        assert!((line[1][0] - 2f32.sqrt()).abs() < 1e-5 && (line[1][1] + 10.0 - 2f32.sqrt()).abs() < 1e-5);
    }

    #[test]
    fn unturned_nodes_face_north() {
        assert!(near_point(node_forward(&make_node(0.0, 0.0, 0.0)), [0.0, -1.0]));
        // 左轉四分之一圈（由上看逆時針）面向西。
        assert!(near_point(node_forward(&make_node(0.0, 0.0, std::f32::consts::FRAC_PI_2)), [-1.0, 0.0]));
    }

    #[test]
    fn straight_roads_stay_straight_and_end_on_their_nodes() {
        let points = road_curve(&make_node(0.0, 0.0, 0.0), &make_node(0.0, -100.0, 0.0));
        assert!(near_point(points[0], [0.0, 0.0]) && near_point(*points.last().unwrap(), [0.0, -100.0]));
        assert!(points.iter().all(|p| p[0].abs() < 1e-3));
    }

    #[test]
    fn curve_frames_point_right_of_travel() {
        let frames = curve_frames(&make_node(0.0, 0.0, 0.0), &make_node(0.0, -100.0, 0.0), 4);
        assert_eq!(frames.len(), 5);
        // 向北行駛：右側是東。
        assert!(frames.iter().all(|frame| near_point(frame.right, [1.0, 0.0])));
        assert!(near_point(frames[2].point, [0.0, -50.0]));
    }

    #[test]
    fn a_roads_heights_are_at_its_curves_points() {
        let mut high = make_node(30.0, -100.0, 0.0);
        high.position[1] = 10.0;
        let low = make_node(0.0, 0.0, 0.0);
        let curve = road_curve(&low, &high);
        let heights = road_heights(&low, &high);
        assert_eq!(heights.len(), curve.len());
        assert_eq!((heights[0], heights[heights.len() - 1]), (0.0, 10.0));
        let frames = curve_frames(&low, &high, curve.len() - 1);
        assert!(frames.iter().zip(&curve).all(|(frame, point)| near_point(frame.point, *point)));
    }

    #[test]
    fn curve_frames_climb_between_their_nodes() {
        let mut low = make_node(0.0, 0.0, 0.0);
        let mut high = make_node(0.0, -100.0, 0.0);
        high.position[1] = 10.0;
        let frames = curve_frames(&low, &high, 2);
        assert!((frames[0].height, frames[1].height, frames[2].height) == (0.0, 5.0, 10.0));
        // 兩節點同高但都微微上指：曲線在中間隆起。
        let tilt = |n: &mut Node| n.rotation = [0.9998, 0.02, 0.0, 0.0];
        tilt(&mut low);
        high.position[1] = 0.0;
        tilt(&mut high);
        assert!(curve_frames(&low, &high, 2)[1].height.abs() < 1e-3, "rise at the start, fall at the end cancel");
    }

    #[test]
    fn bezier_patches_pass_through_their_corners() {
        let mut points = [[[0.0; 3]; 4]; 4];
        for (i, row) in points.iter_mut().enumerate() {
            for (j, p) in row.iter_mut().enumerate() {
                *p = [i as f32 * 10.0, 2.0, j as f32 * 10.0];
            }
        }
        let ground = |p: [f32; 3]| [p[0], p[2]];
        assert!(near_point(ground(bezier_patch_point(&points, 0.0, 0.0)), [0.0, 0.0]));
        assert!(near_point(ground(bezier_patch_point(&points, 1.0, 1.0)), [30.0, 30.0]));
        assert!(near_point(ground(bezier_patch_point(&points, 0.5, 0.5)), [15.0, 15.0]));
        assert!((bezier_patch_point(&points, 0.3, 0.7)[1] - 2.0).abs() < 1e-4);
    }

    #[test]
    fn prefabs_turn_with_their_node() {
        let origin = PrefabNode {
            height: 0.0,
            position: [10.0, 0.0],
            direction: [0.0, -1.0],
            lanes: 2,
            curves_in: Vec::new(),
            curves_out: Vec::new(),
            rise: 0.0,
            terrain_points: Vec::new(),
        };
        // 世界節點面向西：預製件的北變成西。
        let placement = PrefabPlacement::new(&origin, &make_node(100.0, 100.0, std::f32::consts::FRAC_PI_2));
        assert!(near_point(placement.place([10.0, 0.0]), [100.0, 100.0]));
        assert!(near_point(placement.place([10.0, -5.0]), [95.0, 100.0]));
    }

    #[test]
    fn prefab_items_list_nodes_from_the_origin() {
        assert_eq!(prefab_world_node(2, 2, 4), 0);
        assert_eq!(prefab_world_node(1, 2, 4), 3);
        assert_eq!(prefab_world_node(0, 0, 3), 0);
    }

    /// 改用反向存放之前的 [`join_lines`] 寫法（逐段插到最前面，平方級），
    /// 保留作對照驗證。
    fn reference_join(lines: &[Vec<Point>], snap: f32) -> Vec<JoinedLine> {
        const SAME: f32 = 0.01;
        let cell = snap.max(SAME);
        let cell_of = |p: Point| ((p[0] / cell).floor() as i64, (p[1] / cell).floor() as i64);
        // Each line end, by the cell it's in: which line, and whether it's the line's start.
        let mut cells: HashMap<(i64, i64), Vec<(usize, bool)>> = HashMap::new();
        for (index, line) in lines.iter().enumerate().filter(|(_, line)| line.len() >= 2) {
            cells.entry(cell_of(line[0])).or_default().push((index, true));
            cells.entry(cell_of(line[line.len() - 1])).or_default().push((index, false));
        }
        let end_at =
            |(index, start): (usize, bool)| if start { lines[index][0] } else { lines[index][lines[index].len() - 1] };
        let ends_near = |p: Point| -> Vec<(usize, bool)> {
            let (cx, cy) = cell_of(p);
            let mut near: Vec<(usize, bool)> = (-1..=1)
                .flat_map(|dx| (-1..=1).map(move |dy| (cx + dx, cy + dy)))
                .filter_map(|key| cells.get(&key))
                .flatten()
                .copied()
                .filter(|&end| distance(end_at(end), p) <= cell)
                .collect();
            near.sort_unstable();
            near
        };
        // A piece starting from `end`, oriented away from it.
        let from_end = |(index, start): (usize, bool)| -> Vec<Point> {
            if start { lines[index].clone() } else { lines[index].iter().rev().copied().collect() }
        };
        // Where a line heading `heading` into `p` goes on: the one other end there, or at a junction the
        // straightest way on.
        let way_on = |p: Point, heading: Point, used: &[bool]| -> Option<(usize, bool)> {
            let ends = ends_near(p);
            let free = ends.iter().copied().filter(|&(index, _)| !used[index]);
            if ends.len() == 2 {
                return free.into_iter().next();
            }
            free.map(|end| {
                let piece = from_end(end);
                (turn(heading, [piece[1][0] - piece[0][0], piece[1][1] - piece[0][1]]), end)
            })
            .filter(|(angle, _)| *angle < STROKE_TURN)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, end)| end)
        };

        let mut used = vec![false; lines.len()];
        let mut joined = Vec::new();
        for first in 0..lines.len() {
            if used[first] || lines[first].len() < 2 {
                continue;
            }
            used[first] = true;
            let mut points = lines[first].clone();
            let mut pieces = vec![first];
            // On from its end, then back from its start.
            loop {
                let (tail, before) = (points[points.len() - 1], points[points.len() - 2]);
                let Some(end) = way_on(tail, [tail[0] - before[0], tail[1] - before[1]], &used) else { break };
                used[end.0] = true;
                pieces.push(end.0);
                let piece = from_end(end);
                let skip = usize::from(distance(piece[0], tail) <= SAME);
                points.extend(&piece[skip..]);
            }
            loop {
                let (head, after) = (points[0], points[1]);
                let Some(end) = way_on(head, [head[0] - after[0], head[1] - after[1]], &used) else { break };
                used[end.0] = true;
                pieces.insert(0, end.0);
                let mut piece = from_end(end);
                piece.reverse();
                if distance(piece[piece.len() - 1], head) <= SAME {
                    piece.pop();
                }
                points.splice(0..0, piece);
            }
            joined.push(JoinedLine { points, pieces });
        }
        joined
    }

    /// 隨機的鏈、路口與環段、各種方向下，拼合結果與舊寫法一致。
    #[test]
    fn lines_join_the_same_as_before() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..200 {
            let mut lines: Vec<Vec<Point>> = Vec::new();
            for _ in 0..(1 + next() % 6) {
                // 由一點出發的段鏈，偶爾自成環或碰上其他鏈的點。
                let mut at = [(next() % 40) as f32, (next() % 40) as f32];
                for _ in 0..(1 + next() % 8) {
                    let to = [at[0] + (next() % 7) as f32 - 3.0, at[1] + (next() % 7) as f32 - 3.0];
                    let mut piece = vec![at, [(at[0] + to[0]) / 2.0, (at[1] + to[1]) / 2.0 + 0.3], to];
                    if next() % 2 == 0 {
                        piece.reverse();
                    }
                    lines.push(piece);
                    at = to;
                }
            }
            // 打亂次序，令線以任意順序被遇上。
            for i in (1..lines.len()).rev() {
                lines.swap(i, (next() % (i as u64 + 1)) as usize);
            }
            for snap in [0.01, 1.5] {
                assert_eq!(join_lines(&lines, snap), reference_join(&lines, snap), "{lines:?}");
            }
        }
    }

    fn only_points(joined: &[JoinedLine]) -> Vec<Vec<Point>> {
        joined.iter().map(|line| line.points.clone()).collect()
    }

    #[test]
    fn joins_lines_end_to_end_turning_them_round() {
        // 一條路分三段，中間一段反向繪製。
        let road = [vec![[10.0, 0.0], [20.0, 0.0]], vec![[0.0, 0.0], [10.0, 0.0]], vec![[30.0, 0.0], [20.0, 0.0]]];
        let joined = join_lines(&road, 0.01);
        assert_eq!(only_points(&joined), [vec![[0.0, 0.0], [10.0, 0.0], [20.0, 0.0], [30.0, 0.0]]]);
        assert_eq!(joined[0].pieces, [1, 0, 2]);
    }

    #[test]
    fn goes_straight_on_through_a_junction() {
        // 一條路穿過路口，另有一條直角分支：主路拼合，分支自成一線。
        let junction = [vec![[0.0, 0.0], [10.0, 0.0]], vec![[10.0, 0.0], [10.0, 10.0]], vec![[10.0, 0.0], [20.0, 0.0]]];
        assert_eq!(
            only_points(&join_lines(&junction, 0.01)),
            [vec![[0.0, 0.0], [10.0, 0.0], [20.0, 0.0]], vec![[10.0, 0.0], [10.0, 10.0]]]
        );
        // Y 形路口，三路相隔 120°：沒有一路直通另一路。
        let y = [vec![[0.0, 0.0], [10.0, 0.0]], vec![[10.0, 0.0], [5.0, 8.66]], vec![[10.0, 0.0], [5.0, -8.66]]];
        assert_eq!(join_lines(&y, 0.01).len(), 3);
    }

    #[test]
    fn bridges_small_gaps_without_moving_points_and_stops_round_a_loop() {
        let gap = [vec![[0.0, 0.0], [5.0, 0.0]], vec![[8.0, 0.0], [15.0, 0.0]]];
        assert_eq!(join_lines(&gap, 0.01).len(), 2);
        assert_eq!(only_points(&join_lines(&gap, 5.0)), [vec![[0.0, 0.0], [5.0, 0.0], [8.0, 0.0], [15.0, 0.0]]]);
        let ring = [vec![[0.0, 0.0], [1.0, 0.0]], vec![[1.0, 0.0], [1.0, 1.0]], vec![[1.0, 1.0], [0.0, 0.0]]];
        let joined = join_lines(&ring, 0.01);
        assert_eq!((joined.len(), joined[0].points.len()), (1, 4));
    }

    #[test]
    fn degenerate_inputs_stay_put() {
        assert_eq!(offset_line(&[[1.0, 2.0]], 5.0), [[1.0, 2.0]]);
        assert_eq!(offset_line(&[[0.0, 0.0], [0.0, -10.0]], 0.0), [[0.0, 0.0], [0.0, -10.0]]);
        assert_eq!(prefab_own_node(0, 2, 4), 2);
        assert_eq!(turn([0.0, 0.0], [1.0, 0.0]), std::f32::consts::PI);
        assert_eq!(distance([0.0, 0.0], [3.0, 4.0]), 5.0);
        assert!(join_lines(&[vec![[0.0, 0.0]]], 1.0).is_empty());
    }
}
