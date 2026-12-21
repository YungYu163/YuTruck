//! 判斷預製件模型每一面在地圖上屬於甚麼：依據遊戲的清單，以及車道實際行經的位置。
//!
//! 單看紋理並不可靠：`stripes_01`、`sidewalk_*`、`concrete_gs_01` 是整張分帶圖，
//! `cargo_01` 是圖集，而 `substance` 這項輪胎屬性在多數已編譯材質中已經遺失。
//! 在所有地圖與模組上都成立的依據是車道：車道行經的面是道路，與其同高並平順
//! 延續的平面亦然，但延續不能越入地形——道路旁的草地與場地同樣與路面等高。
//! 其餘與車道分開的面按高度歸類：高出路緣的屬行人路或安全島，再高的是建築物，
//! 與車道等高的則是鋪裝地面。物理碰撞面（`coll*`）、地形過渡面（`tran*`）、
//! 貼花與玻璃永遠不作地面顯示。

use std::collections::{HashMap, HashSet};

use crate::files::GameFiles;
use crate::prefab::{NavCurve, Prefab};
use crate::sii;

use super::faces::{Material, Materials, Piece};

/// 高出車道不超過此值仍屬路緣高度：行人路或安全島（米）。
const SIDEWALK_MAX_RISE_M: f32 = 0.45;
/// 距離車道多遠以內，其高度仍能說明一個面的性質（米）。
const LANE_INFLUENCE_M: f32 = 12.0;
/// 車道取樣點空間索引的格邊長（米）。
const HEIGHT_GRID_M: f32 = 6.0;
/// 相鄰平面轉向多少以內仍視為同一塊地面，以夾角餘弦表示（約 6 度）。
const COPLANAR_COSINE: f32 = 0.9945;
/// 車道取樣點高出或低於一個面多少以內，視為行經該面（米）。
const LANE_HEIGHT_TOLERANCE_M: f32 = 0.12;
/// 路面可高出車道多少仍屬道路（米）：低於最低的路緣（法國為 10 厘米）。
const ROAD_RISE_LIMIT_M: f32 = 0.06;
/// 車道種子面空間索引的格邊長（米）。
const SEED_GRID_M: f32 = 4.0;
/// 面相鄰關係空間索引的格邊長（米）。
const ADJACENCY_GRID_M: f32 = 2.0;
/// 角點距離一條邊多近才算落在該邊上（米）。
const ADJACENCY_TOLERANCE_M: f32 = 0.015;

pub type Triangle = [[f32; 3]; 3];

/// 模型一面在地圖上顯示為甚麼。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FaceKind {
    Ground,
    Water,
    /// 鋪裝地面、行人路：地圖上唯一的低調顏色。
    Quiet,
    Building,
    Road,
}

/// 三角形三個角的平均位置。
fn triangle_centroid(triangle: &Triangle) -> [f32; 3] {
    std::array::from_fn(|axis| (triangle[0][axis] + triangle[1][axis] + triangle[2][axis]) / 3.0)
}

/// 三角形投影到地面後的面積。
fn projected_area(triangle: &Triangle) -> f32 {
    ((triangle[1][0] - triangle[0][0]) * (triangle[2][2] - triangle[0][2])
        - (triangle[2][0] - triangle[0][0]) * (triangle[1][2] - triangle[0][2]))
        .abs()
        * 0.5
}

/// 三角形在 (x, z) 處的高度；該點不在三角形內則回傳 `None`。
pub fn under_point(t: &Triangle, x: f32, z: f32) -> Option<f32> {
    let [corner_a, corner_b, corner_c] = *t;
    let double_area =
        (corner_b[0] - corner_a[0]) * (corner_c[2] - corner_a[2]) - (corner_c[0] - corner_a[0]) * (corner_b[2] - corner_a[2]);
    if double_area.abs() < 1e-6 {
        return None;
    }
    let weight_a = ((corner_b[0] - x) * (corner_c[2] - z) - (corner_c[0] - x) * (corner_b[2] - z)) / double_area;
    let weight_b = ((corner_c[0] - x) * (corner_a[2] - z) - (corner_a[0] - x) * (corner_c[2] - z)) / double_area;
    let weight_c = 1.0 - weight_a - weight_b;
    (weight_a >= -1e-4 && weight_b >= -1e-4 && weight_c >= -1e-4)
        .then(|| weight_a * corner_a[1] + weight_b * corner_b[1] + weight_c * corner_c[1])
}

/// 點是否落在線段上（容許微小偏差，投影位置夾在兩端之間）。
fn point_on_segment(point: [f32; 3], seg_start: [f32; 3], seg_end: [f32; 3]) -> bool {
    let direction = [seg_end[0] - seg_start[0], seg_end[1] - seg_start[1], seg_end[2] - seg_start[2]];
    let offset = [point[0] - seg_start[0], point[1] - seg_start[1], point[2] - seg_start[2]];
    let length_sq = direction[0] * direction[0] + direction[1] * direction[1] + direction[2] * direction[2];
    if length_sq < 1e-8 {
        return false;
    }
    let along = ((offset[0] * direction[0] + offset[1] * direction[1] + offset[2] * direction[2]) / length_sq).clamp(0.0, 1.0);
    let residual = [offset[0] - along * direction[0], offset[1] - along * direction[1], offset[2] - along * direction[2]];
    residual[0] * residual[0] + residual[1] * residual[1] + residual[2] * residual[2]
        <= ADJACENCY_TOLERANCE_M * ADJACENCY_TOLERANCE_M
}

/// 把多邊形以首個頂點為扇心切成三角形列。
fn fan_triangulate(polygon: Vec<[f32; 3]>) -> Vec<Triangle> {
    (1..polygon.len().saturating_sub(1)).map(|index| [polygon[0], polygon[index], polygon[index + 1]]).collect()
}

/// 沿道路層佔比跨越一半的位置切開三角形：回傳道路一側與其餘部分。
fn split_by_paint_share(triangle: Triangle, share: [f32; 3]) -> (Vec<Triangle>, Vec<Triangle>) {
    let mut road_polygon = Vec::with_capacity(4);
    let mut rest_polygon = Vec::with_capacity(4);
    for index in 0..3 {
        let next = (index + 1) % 3;
        let (corner, next_corner) = (triangle[index], triangle[next]);
        let (corner_share, next_share) = (share[index], share[next]);
        if corner_share >= 0.5 {
            road_polygon.push(corner);
        } else {
            rest_polygon.push(corner);
        }
        if (corner_share >= 0.5) != (next_share >= 0.5) {
            let fraction = (0.5 - corner_share) / (next_share - corner_share);
            let crossing: [f32; 3] =
                std::array::from_fn(|axis| corner[axis] + fraction * (next_corner[axis] - corner[axis]));
            road_polygon.push(crossing);
            rest_polygon.push(crossing);
        }
    }
    (fan_triangulate(road_polygon), fan_triangulate(rest_polygon))
}

/// 三次 Hermite 插值的四個權重。
fn hermite_weights(fraction: f64) -> (f64, f64, f64, f64) {
    let (squared, cubed) = (fraction * fraction, fraction * fraction * fraction);
    (
        2.0 * cubed - 3.0 * squared + 1.0,
        cubed - 2.0 * squared + fraction,
        -2.0 * cubed + 3.0 * squared,
        cubed - squared,
    )
}

/// 車道在其預製件自身座標中的取樣點，沿真實三維曲線約每 `step` 一個
/// （兩端位置與旋轉決定形狀，切線長度取車道全長）；每點附帶該處路面的
/// 右方向，由兩端右方向按遊戲相同方式混合，藉此保留路面橫坡。
pub fn lane_frames(curve: &NavCurve, step: f32) -> Vec<([f32; 3], [f32; 3])> {
    let rotate = |q: [f32; 4], v: [f64; 3]| crate::surface::rotate(q.map(f64::from), v);
    let length = f64::from(curve.length);
    let start_pos = [f64::from(curve.start[0]), f64::from(curve.heights[0]), f64::from(curve.start[1])];
    let end_pos = [f64::from(curve.end[0]), f64::from(curve.heights[1]), f64::from(curve.end[1])];
    let [start_rotation, end_rotation] = curve.rotations;
    let (start_tangent, end_tangent) =
        (rotate(start_rotation, [0.0, 0.0, -length]), rotate(end_rotation, [0.0, 0.0, -length]));
    let (start_right, end_right) =
        (rotate(start_rotation, [1.0, 0.0, 0.0]), rotate(end_rotation, [1.0, 0.0, 0.0]));
    let steps = ((curve.length / step).ceil() as usize).clamp(1, 512);
    (0..=steps)
        .map(|index| {
            let fraction = index as f64 / steps as f64;
            let (w_start, w_start_tangent, w_end, w_end_tangent) = hermite_weights(fraction);
            let position = [0, 1, 2].map(|axis| {
                (w_start * start_pos[axis]
                    + w_start_tangent * start_tangent[axis]
                    + w_end * end_pos[axis]
                    + w_end_tangent * end_tangent[axis]) as f32
            });
            let right = [0, 1, 2].map(|axis| (w_start * start_right[axis] + w_end * end_right[axis]) as f32);
            (position, right)
        })
        .collect()
}

/// 車道取樣點所屬的空間格。
fn height_bucket(x: f32, z: f32) -> (i32, i32) {
    ((x / HEIGHT_GRID_M).floor() as i32, (z / HEIGHT_GRID_M).floor() as i32)
}

/// 預製件的車道取樣點，用作量度各面的相對高度。
pub struct Levels {
    samples: Vec<[f32; 3]>,
    /// 每個取樣點在地面上的右方向（x、z 單位向量）與路面沿該方向每米的升幅。
    cross_slope: Vec<([f32; 2], f32)>,
    sample_lane: Vec<u32>,
    /// `samples` 中屬於車道的數目；其後是道路端點。
    lane_sample_count: usize,
    buckets: HashMap<(i32, i32), Vec<u32>>,
}

impl Levels {
    pub fn new(prefab: &Prefab) -> Self {
        let (mut samples, mut cross_slope, mut sample_lane) = (Vec::new(), Vec::new(), Vec::new());
        for (curve_index, curve) in prefab.curves.iter().enumerate() {
            for (position, right) in lane_frames(curve, 1.0) {
                samples.push(position);
                let flat_length = right[0].hypot(right[2]).max(1e-6);
                cross_slope.push(([right[0] / flat_length, right[2] / flat_length], right[1] / flat_length));
                sample_lane.push(curve_index as u32);
            }
        }
        let lane_sample_count = samples.len();
        for (node_index, node) in prefab.nodes.iter().enumerate() {
            samples.push([node.position[0], node.height, node.position[1]]);
            cross_slope.push(([1.0, 0.0], 0.0));
            sample_lane.push((prefab.curves.len() + node_index) as u32);
        }
        let mut buckets: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (index, position) in samples.iter().enumerate() {
            buckets.entry(height_bucket(position[0], position[2])).or_default().push(index as u32);
        }
        Self { samples, cross_slope, sample_lane, lane_sample_count, buckets }
    }

    /// 高度 `y` 在 (x, z) 附近車道之上多少：每條車道取其最近取樣點
    /// （沿車道的坡度不計），再按橫坡延伸至 (x, z)；多條車道高度不一時
    /// （例如路口），取高度最接近者。
    pub fn raise(&self, x: f32, y: f32, z: f32) -> Option<f32> {
        let (cell_x, cell_z) = height_bucket(x, z);
        let mut nearest_per_lane: HashMap<u32, (f32, f32)> = HashMap::new();
        for offset_x in -2..=2 {
            for offset_z in -2..=2 {
                for &index in self.buckets.get(&(cell_x + offset_x, cell_z + offset_z)).map_or(&[][..], Vec::as_slice) {
                    let sample = self.samples[index as usize];
                    let distance = (sample[0] - x).hypot(sample[2] - z);
                    if distance < LANE_INFLUENCE_M {
                        let entry = nearest_per_lane.entry(self.sample_lane[index as usize]).or_insert((f32::INFINITY, 0.0));
                        if distance < entry.0 {
                            let (right, rise_per_metre) = self.cross_slope[index as usize];
                            let lateral = (x - sample[0]) * right[0] + (z - sample[2]) * right[1];
                            *entry = (distance, y - (sample[1] + lateral * rise_per_metre));
                        }
                    }
                }
            }
        }
        nearest_per_lane.values().map(|lane| lane.1).min_by(|a, b| a.abs().total_cmp(&b.abs()))
    }

    /// 高度 `y` 在全體取樣點中最近一點之上多少，不論距離多遠。
    pub fn raise_far(&self, x: f32, y: f32, z: f32) -> Option<f32> {
        self.samples
            .iter()
            .min_by(|a, b| (a[0] - x).hypot(a[2] - z).total_cmp(&(b[0] - x).hypot(b[2] - z)))
            .map(|sample| y - sample[1])
    }
}

/// 正在分類的一個面。
struct PendingFace {
    triangle: Triangle,
    piece_index: usize,
    unit_normal: [f32; 3],
    /// 朝上的程度，0..1。
    upward: f32,
    /// 不論高度如何都已確定的類別：水體、地面、清單上的行人路。
    predetermined: Option<FaceKind>,
    /// 以地形方式貼圖（`.tg0.`）：草地、場地瀝青；道路條帶從不如此。
    terrain_mapped: bool,
    /// 材質本身是裸露地面（泥土、碎石、雪）：有車道行經則為道路，否則為地面。
    bare_ground: bool,
    /// 雙層材質中地面層與道路層並存時，每個角顯示道路層的比例。
    paint_road_share: Option<[f32; 3]>,
}

/// 是否有資格參與平面分類：未被材質預先定性，且大致朝上。
fn is_flat_candidate(face: &PendingFace) -> bool {
    face.predetermined.is_none() && face.upward >= 0.8
}

/// 一個面與它的一個角。
type CornerRef = (u32, [f32; 3]);

/// 哪些面彼此相接：共用角點，或一面的角落在另一面的邊上（模型有
/// T 形接縫，細分條帶貼著道路的長邊）。
struct AdjacencyIndex {
    corner_buckets: HashMap<(i32, i32, i32), Vec<u32>>,
    side_buckets: HashMap<(i32, i32), Vec<u32>>,
    point_buckets: HashMap<(i32, i32), Vec<CornerRef>>,
}

/// 沿一條邊逐格走訪其穿過的空間格，同一格只報告一次。
fn walk_edge_cells(from: [f32; 3], to: [f32; 3], mut visit: impl FnMut((i32, i32))) {
    let steps = ((from[0] - to[0]).hypot(from[2] - to[2]) / (ADJACENCY_GRID_M * 0.5)).ceil().max(1.0) as usize;
    let mut previous_cell = None;
    for step_index in 0..=steps {
        let fraction = step_index as f32 / steps as f32;
        let cell = AdjacencyIndex::grid_cell(
            from[0] + fraction * (to[0] - from[0]),
            from[2] + fraction * (to[2] - from[2]),
        );
        if previous_cell != Some(cell) {
            previous_cell = Some(cell);
            visit(cell);
        }
    }
}

impl AdjacencyIndex {
    fn corner_key(vertex: [f32; 3]) -> (i32, i32, i32) {
        ((vertex[0] * 100.0).round() as i32, (vertex[1] * 100.0).round() as i32, (vertex[2] * 100.0).round() as i32)
    }

    fn grid_cell(x: f32, z: f32) -> (i32, i32) {
        ((x / ADJACENCY_GRID_M).floor() as i32, (z / ADJACENCY_GRID_M).floor() as i32)
    }

    fn build<'a>(faces: impl Iterator<Item = (usize, &'a Triangle)>) -> Self {
        let mut index = Self { corner_buckets: HashMap::new(), side_buckets: HashMap::new(), point_buckets: HashMap::new() };
        for (face_index, triangle) in faces {
            for corner_index in 0..3 {
                let vertex = triangle[corner_index];
                index.corner_buckets.entry(Self::corner_key(vertex)).or_default().push(face_index as u32);
                index
                    .point_buckets
                    .entry(Self::grid_cell(vertex[0], vertex[2]))
                    .or_default()
                    .push((face_index as u32, vertex));
                let next_vertex = triangle[(corner_index + 1) % 3];
                walk_edge_cells(vertex, next_vertex, |cell| {
                    index.side_buckets.entry(cell).or_default().push(face_index as u32);
                });
            }
        }
        index
    }

    /// 與目標三角形相接的所有面，寫入 `out`（先清空，結果排序並去重）。
    fn neighbours(&self, lookup: &dyn Fn(usize) -> Triangle, target: &Triangle, out: &mut Vec<u32>) {
        out.clear();
        for vertex in target {
            out.extend(self.corner_buckets.get(&Self::corner_key(*vertex)).map_or(&[][..], Vec::as_slice));
            // 本面的角落在其他面的邊上。
            for &candidate in self.side_buckets.get(&Self::grid_cell(vertex[0], vertex[2])).map_or(&[][..], Vec::as_slice) {
                let other = lookup(candidate as usize);
                if point_on_segment(*vertex, other[0], other[1])
                    || point_on_segment(*vertex, other[1], other[2])
                    || point_on_segment(*vertex, other[2], other[0])
                {
                    out.push(candidate);
                }
            }
        }
        // 其他面的角落在本面的邊上。
        for corner_index in 0..3 {
            let (vertex, next_vertex) = (target[corner_index], target[(corner_index + 1) % 3]);
            walk_edge_cells(vertex, next_vertex, |cell| {
                for &(candidate, point) in self.point_buckets.get(&cell).map_or(&[][..], Vec::as_slice) {
                    if point_on_segment(point, vertex, next_vertex) {
                        out.push(candidate);
                    }
                }
            });
        }
        out.sort_unstable();
        out.dedup();
    }
}

/// 分類過程中的暫定狀態。
#[derive(Clone, Copy, PartialEq)]
enum Verdict {
    Pending,
    Decided(FaceKind),
}

/// 把平面候選面登記進種子索引，供車道取樣點查詢其下方有甚麼面。
fn build_seed_index(faces: &[PendingFace]) -> HashMap<(i32, i32), Vec<u32>> {
    let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
    for (index, face) in faces.iter().enumerate() {
        if !is_flat_candidate(face) {
            continue;
        }
        let triangle = &face.triangle;
        let (min_x, max_x) = (
            triangle[0][0].min(triangle[1][0]).min(triangle[2][0]),
            triangle[0][0].max(triangle[1][0]).max(triangle[2][0]),
        );
        let (min_z, max_z) = (
            triangle[0][2].min(triangle[1][2]).min(triangle[2][2]),
            triangle[0][2].max(triangle[1][2]).max(triangle[2][2]),
        );
        for grid_x in (min_x / SEED_GRID_M).floor() as i32..=(max_x / SEED_GRID_M).floor() as i32 {
            for grid_z in (min_z / SEED_GRID_M).floor() as i32..=(max_z / SEED_GRID_M).floor() as i32 {
                cells.entry((grid_x, grid_z)).or_default().push(index as u32);
            }
        }
    }
    cells
}

/// 塗有道路層的面自稱道路：只要它位於車道高度，便以此為種子。
fn seed_painted_roads(
    faces: &[PendingFace],
    heights: &Levels,
    verdicts: &mut [Verdict],
    queue: &mut Vec<u32>,
) {
    for (index, face) in faces.iter().enumerate() {
        if verdicts[index] == Verdict::Pending && face.paint_road_share.is_some() {
            let centre = triangle_centroid(&face.triangle);
            if heights.raise(centre[0], centre[1], centre[2]).is_none_or(|rise| rise <= ROAD_RISE_LIMIT_M) {
                verdicts[index] = Verdict::Decided(FaceKind::Road);
                queue.push(index as u32);
            }
        }
    }
}

/// 車道取樣點正下方、高度吻合的面是道路種子。
fn seed_lane_roads(
    faces: &[PendingFace],
    heights: &Levels,
    seed_index: &HashMap<(i32, i32), Vec<u32>>,
    verdicts: &mut [Verdict],
    queue: &mut Vec<u32>,
) {
    for sample in &heights.samples[..heights.lane_sample_count] {
        let cell = ((sample[0] / SEED_GRID_M).floor() as i32, (sample[2] / SEED_GRID_M).floor() as i32);
        for &index in seed_index.get(&cell).map_or(&[][..], Vec::as_slice) {
            if verdicts[index as usize] != Verdict::Pending {
                continue;
            }
            if under_point(&faces[index as usize].triangle, sample[0], sample[2])
                .is_some_and(|surface_y| (surface_y - sample[1]).abs() <= LANE_HEIGHT_TOLERANCE_M)
            {
                verdicts[index as usize] = Verdict::Decided(FaceKind::Road);
                queue.push(index);
            }
        }
    }
}

/// 由道路種子向外蔓延：同一塊平面在車道高度延續到哪裡，道路便到哪裡。
fn spread_road_surface(
    faces: &[PendingFace],
    heights: &Levels,
    adjacency: &AdjacencyIndex,
    verdicts: &mut [Verdict],
    queue: &mut Vec<u32>,
    neighbours_buf: &mut Vec<u32>,
) {
    let lookup = |index: usize| faces[index].triangle;
    while let Some(index) = queue.pop() {
        let current = &faces[index as usize];
        adjacency.neighbours(&lookup, &current.triangle, neighbours_buf);
        for &neighbour in neighbours_buf.iter() {
            if verdicts[neighbour as usize] != Verdict::Pending {
                continue;
            }
            let candidate = &faces[neighbour as usize];
            let facing = current.unit_normal[0] * candidate.unit_normal[0]
                + current.unit_normal[1] * candidate.unit_normal[1]
                + current.unit_normal[2] * candidate.unit_normal[2];
            if facing < COPLANAR_COSINE {
                continue;
            }
            // 蔓延進另一種材質時必須仍在車道高度：不能爬上抬高的行人路。
            let centre = triangle_centroid(&candidate.triangle);
            if current.piece_index != candidate.piece_index
                && heights.raise(centre[0], centre[1], centre[2]).is_some_and(|rise| rise > ROAD_RISE_LIMIT_M)
            {
                continue;
            }
            // 地形面只有車道行經時才是道路：路旁草地與場地同樣與路面等高。
            if candidate.terrain_mapped && !current.terrain_mapped {
                continue;
            }
            verdicts[neighbour as usize] = Verdict::Decided(FaceKind::Road);
            queue.push(neighbour);
        }
    }
}

/// 其餘平面按連通塊整體歸類，以面積佔多數者為準：高出路緣的是建築物，
/// 明顯傾斜的斜坡讓地面透出，其餘是鋪裝地面。
fn classify_leftover_slabs(
    faces: &[PendingFace],
    heights: &Levels,
    adjacency: &AdjacencyIndex,
    verdicts: &[Verdict],
    neighbours_buf: &mut Vec<u32>,
) -> Vec<Option<FaceKind>> {
    let lookup = |index: usize| faces[index].triangle;
    let mut slab_kind: Vec<Option<FaceKind>> = vec![None; faces.len()];
    let mut visited = vec![false; faces.len()];
    for first in 0..faces.len() {
        if visited[first] || verdicts[first] != Verdict::Pending || !is_flat_candidate(&faces[first]) {
            continue;
        }
        let mut members = vec![first as u32];
        let mut stack = vec![first as u32];
        visited[first] = true;
        while let Some(index) = stack.pop() {
            adjacency.neighbours(&lookup, &faces[index as usize].triangle, neighbours_buf);
            for &neighbour in neighbours_buf.iter() {
                if !visited[neighbour as usize] && verdicts[neighbour as usize] == Verdict::Pending {
                    visited[neighbour as usize] = true;
                    members.push(neighbour);
                    stack.push(neighbour);
                }
            }
        }
        let (mut total_area, mut upward_area, mut tall_area) = (0.0f32, 0.0f32, 0.0f32);
        for &index in &members {
            let face = &faces[index as usize];
            let centre = triangle_centroid(&face.triangle);
            let area = projected_area(&face.triangle);
            total_area += area;
            upward_area += area * face.upward;
            let rise = heights
                .raise(centre[0], centre[1], centre[2])
                .or_else(|| heights.raise_far(centre[0], centre[1], centre[2]));
            if rise.unwrap_or(f32::INFINITY) > SIDEWALK_MAX_RISE_M {
                tall_area += area;
            }
        }
        let kind = if tall_area * 2.0 > total_area {
            Some(FaceKind::Building)
        } else if upward_area / total_area.max(1e-6) < 0.97 {
            // 沒有車道行經的斜坡：顯示地面本身。
            None
        } else {
            Some(FaceKind::Quiet)
        };
        for &index in &members {
            slab_kind[index as usize] = kind;
        }
    }
    slab_kind
}

/// 判定每一面屬於甚麼。道路是車道行經的面，以及在車道高度平順延續的
/// 平面；回傳 `None` 表示該面從上方看不顯示為任何東西。
fn classify_faces(faces: &[PendingFace], heights: &Levels) -> Vec<Option<FaceKind>> {
    let mut verdicts: Vec<Verdict> = faces
        .iter()
        .map(|face| face.predetermined.map_or(Verdict::Pending, Verdict::Decided))
        .collect();
    let seed_index = build_seed_index(faces);
    let mut queue: Vec<u32> = Vec::new();
    seed_painted_roads(faces, heights, &mut verdicts, &mut queue);
    seed_lane_roads(faces, heights, &seed_index, &mut verdicts, &mut queue);
    let adjacency =
        AdjacencyIndex::build(faces.iter().enumerate().filter(|(_, face)| is_flat_candidate(face)).map(|(index, face)| (index, &face.triangle)));
    let mut neighbours_buf: Vec<u32> = Vec::new();
    spread_road_surface(faces, heights, &adjacency, &mut verdicts, &mut queue, &mut neighbours_buf);
    for (index, face) in faces.iter().enumerate() {
        if face.bare_ground && verdicts[index] == Verdict::Pending {
            verdicts[index] = Verdict::Decided(FaceKind::Ground);
        }
    }
    let slab_kind = classify_leftover_slabs(faces, heights, &adjacency, &verdicts, &mut neighbours_buf);
    faces
        .iter()
        .enumerate()
        .map(|(index, face)| {
            if let Verdict::Decided(kind) = verdicts[index] {
                return (face.upward >= 0.8).then_some(kind);
            }
            if is_flat_candidate(face) {
                return slab_kind[index];
            }
            // 不夠平：高聳的是屋頂，其餘從上方看不顯示。
            let centre = triangle_centroid(&face.triangle);
            let rise = heights
                .raise(centre[0], centre[1], centre[2])
                .or_else(|| heights.raise_far(centre[0], centre[1], centre[2]));
            (rise.unwrap_or(f32::INFINITY) > SIDEWALK_MAX_RISE_M && face.upward >= 0.2).then_some(FaceKind::Building)
        })
        .collect()
}

/// 遊戲清單中查閱地面性質所需的紋理集合。
pub struct Rules {
    /// 非鋪裝地形的紋理。
    pub ground_textures: HashSet<String>,
    pub sidewalk_textures: HashSet<String>,
}

/// 某種物質是否屬鋪裝路面。
pub fn is_paved(substance: &str) -> bool {
    substance.starts_with("road") || substance == "concrete"
}

impl Rules {
    pub fn load(files: &GameFiles, materials: &Materials) -> Self {
        let mut sidewalk_textures = HashSet::new();
        for unit in sii::read_family_or_note(files, "/def/world", "road_sidewalk") {
            if let Some(path) = unit.get("path") {
                sidewalk_textures.extend(materials.get(files, path.trim_matches('"')).textures.iter().cloned());
            }
        }
        let mut ground_textures = HashSet::new();
        for unit in sii::read_family_or_note(files, "/def/world", "terrain_material") {
            let Some(path) = unit.get("path") else { continue };
            let material = materials.get(files, path.trim_matches('"'));
            if material.unseen || material.effect.starts_with("eut2.water") || is_paved(&material.substance) {
                continue;
            }
            ground_textures.extend(material.textures.first().cloned());
        }
        Self { ground_textures, sidewalk_textures }
    }

    /// 紋理是否屬地面：清單上的地形，或過渡材質地形一側的替身紋理。
    pub fn is_ground(&self, texture: &str) -> bool {
        self.ground_textures.contains(texture) || texture.contains("ter_trans")
    }
}

/// 模型部件是否永遠不作地面顯示：物理碰撞、地形過渡、貼花、燈光、玻璃。
pub fn never_surface(piece: &Piece) -> bool {
    let effect = &piece.material.effect;
    piece.part.starts_with("coll")
        || piece.part.starts_with("tran")
        || effect.contains(".decal")
        || effect.contains("lightmap")
        || effect.contains(".a.")
}

/// 從材質讀出的分類線索，同一部件的每一面共用。
struct MaterialReading {
    predetermined: Option<FaceKind>,
    bare_ground: bool,
    terrain_mapped: bool,
    /// 雙層材質兩層各自是否屬地面。
    layer_is_ground: Option<(bool, bool)>,
    /// 兩層一地面一道路，且物質本身不是裸露地面。
    mixed_layers: bool,
}

fn read_material(material: &Material, rules: &Rules) -> MaterialReading {
    let first_texture = material.textures.first().map_or("", String::as_str);
    // 頂點塗色混合兩層：其透明度決定第二層顯示多少（凡車道行經的雙層面，
    // 道路層皆完全顯示）。
    let layer_is_ground = (material.effect.contains(".weight.weight.") && material.textures.len() >= 2)
        .then(|| (rules.is_ground(&material.textures[0]), rules.is_ground(&material.textures[1])));
    // 只有鋪裝的第二層才屬道路：行人路旁「草加泥」的條帶兩層都是地面。
    let loose_substance = matches!(material.substance.as_str(), "grass" | "dirt" | "gravel" | "snow");
    let mixed_layers = matches!(layer_is_ground, Some((true, false) | (false, true))) && !loose_substance;
    // 材質本身的說法優先於其第一張紋理。
    let predetermined = if material.effect.starts_with("eut2.water") {
        Some(FaceKind::Water)
    } else if mixed_layers {
        None
    } else if material.substance == "grass" || (material.substance.is_empty() && rules.is_ground(first_texture)) {
        Some(FaceKind::Ground)
    } else if rules.sidewalk_textures.contains(first_texture) {
        Some(FaceKind::Quiet)
    } else {
        None
    };
    MaterialReading {
        predetermined,
        bare_ground: matches!(material.substance.as_str(), "dirt" | "gravel" | "snow"),
        terrain_mapped: material.effect.contains(".tg0."),
        layer_is_ground,
        mixed_layers,
    }
}

/// 三角形的單位法線（統一朝上）與朝上程度；退化三角形回傳 `None`。
fn face_orientation(triangle: &Triangle) -> Option<([f32; 3], f32)> {
    let (corner_a, corner_b, corner_c) = (triangle[0], triangle[1], triangle[2]);
    let edge_u = [corner_b[0] - corner_a[0], corner_b[1] - corner_a[1], corner_b[2] - corner_a[2]];
    let edge_v = [corner_c[0] - corner_a[0], corner_c[1] - corner_a[1], corner_c[2] - corner_a[2]];
    let cross = [
        edge_u[1] * edge_v[2] - edge_u[2] * edge_v[1],
        edge_u[2] * edge_v[0] - edge_u[0] * edge_v[2],
        edge_u[0] * edge_v[1] - edge_u[1] * edge_v[0],
    ];
    let length = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    if length < 1e-6 {
        return None;
    }
    let sign = if cross[1] < 0.0 { -1.0 } else { 1.0 };
    Some(([sign * cross[0] / length, sign * cross[1] / length, sign * cross[2] / length], cross[1].abs() / length))
}

/// 模型各面分類後的結果：三角形連同其顯示類別。雙層道路面會按塗色切開。
pub fn sorted_faces(pieces: &[Piece], level: &Levels, rules: &Rules) -> Vec<(Triangle, FaceKind)> {
    let mut faces: Vec<PendingFace> = Vec::new();
    for (piece_index, piece) in pieces.iter().enumerate() {
        if never_surface(piece) {
            continue;
        }
        let reading = read_material(&piece.material, rules);
        for (triangle, paint) in piece.triangles.iter().zip(&piece.paint) {
            let paint_road_share = match reading.layer_is_ground {
                Some((true, false)) if reading.mixed_layers => Some(*paint),
                Some((false, true)) if reading.mixed_layers => Some(paint.map(|alpha| 1.0 - alpha)),
                _ => None,
            };
            let predetermined = if paint_road_share.is_some_and(|share| share.iter().all(|&value| value < 0.5)) {
                Some(FaceKind::Ground)
            } else {
                reading.predetermined
            };
            let Some((unit_normal, upward)) = face_orientation(triangle) else { continue };
            faces.push(PendingFace {
                triangle: *triangle,
                piece_index,
                unit_normal,
                upward,
                predetermined,
                terrain_mapped: reading.terrain_mapped,
                bare_ground: reading.bare_ground,
                paint_road_share,
            });
        }
    }
    let kinds = classify_faces(&faces, level);
    let mut output = Vec::with_capacity(faces.len());
    for (face, kind) in faces.iter().zip(kinds) {
        let Some(kind) = kind else { continue };
        match (kind, face.paint_road_share) {
            (FaceKind::Road, Some(share)) => {
                let (road_parts, rest_parts) = split_by_paint_share(face.triangle, share);
                output.extend(road_parts.into_iter().map(|triangle| (triangle, FaceKind::Road)));
                output.extend(rest_parts.into_iter().map(|triangle| (triangle, FaceKind::Ground)));
            }
            _ => output.push((face.triangle, kind)),
        }
    }
    output
}

/// 預製件車道的通達距離：每條車道由每個節點入口到達它的距離，
/// 以及由它前往每個節點出口的距離。
pub struct LaneReach {
    pub from: Vec<Vec<Option<f32>>>,
    pub to: Vec<Vec<Option<f32>>>,
}

/// 由種子車道出發，沿鄰接關係把最短距離傳播開去。
fn propagate_distances(
    table: &mut [Vec<Option<f32>>],
    node: usize,
    seeds: impl Iterator<Item = usize>,
    lengths: &[f32],
    adjacency: &[Vec<usize>],
) {
    let mut queue: Vec<usize> = Vec::new();
    for seed in seeds {
        table[seed][node] = Some(0.0);
        queue.push(seed);
    }
    while let Some(current) = queue.pop() {
        let reached = table[current][node].unwrap_or(0.0) + lengths[current];
        for &next in &adjacency[current] {
            if table[next][node].is_none_or(|known: f32| reached < known) {
                table[next][node] = Some(reached);
                queue.push(next);
            }
        }
    }
}

pub fn lane_reach(prefab: &Prefab) -> LaneReach {
    let (curve_count, node_count) = (prefab.curves.len(), prefab.nodes.len());
    let mut from = vec![vec![None; node_count]; curve_count];
    let mut to: Vec<Vec<Option<f32>>> = vec![vec![None; node_count]; curve_count];
    let lengths: Vec<f32> = prefab.curves.iter().map(|curve| curve.length).collect();
    let mut successors: Vec<Vec<usize>> = vec![Vec::new(); curve_count];
    let mut predecessors: Vec<Vec<usize>> = vec![Vec::new(); curve_count];
    for (curve_index, curve) in prefab.curves.iter().enumerate() {
        for &next in &curve.next {
            if next < curve_count {
                successors[curve_index].push(next);
                predecessors[next].push(curve_index);
            }
        }
    }
    for (node_index, node) in prefab.nodes.iter().enumerate() {
        propagate_distances(&mut from, node_index, node.curves_in.iter().copied(), &lengths, &successors);
        propagate_distances(&mut to, node_index, node.curves_out.iter().copied(), &lengths, &predecessors);
    }
    LaneReach { from, to }
}

impl LaneReach {
    /// 是否有車道由預製件的一個節點通往另一個節點（任一方向）。
    pub fn linked(&self, prefab: &Prefab, a: usize, b: usize) -> bool {
        prefab.nodes[b].curves_out.iter().any(|&curve| self.from[curve][a].is_some())
            || prefab.nodes[a].curves_out.iter().any(|&curve| self.from[curve][b].is_some())
    }
}

/// 預製件中某種觸發動作（例如 `hud_parking`）的每個區域，
/// 以其自身座標的角點環表示（x, z）。
pub fn trigger_rings(prefab: &Prefab, action: u64) -> Vec<Vec<[f32; 2]>> {
    let triggers = &prefab.triggers;
    let mut visited = vec![false; triggers.len()];
    let mut rings = Vec::new();
    for first in 0..triggers.len() {
        if visited[first] || triggers[first].action != action {
            continue;
        }
        let mut ring = Vec::new();
        let (mut current, mut previous) = (first, usize::MAX);
        loop {
            visited[current] = true;
            ring.push(triggers[current].position);
            let next = triggers[current]
                .links
                .iter()
                .filter(|&&link| link >= 0 && (link as usize) < triggers.len() && link as usize != previous)
                .map(|&link| link as usize)
                .find(|&link| !visited[link]);
            match next {
                Some(next) => {
                    previous = current;
                    current = next;
                }
                None => break,
            }
        }
        rings.push(ring);
    }
    rings
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_painted_face_is_cut_where_its_road_layer_ends() {
        let t = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 0.0, 2.0]];
        let (road, rest) = split_by_paint_share(t, [1.0, 0.0, 0.0]);
        let area = |list: &[Triangle]| -> f32 {
            list.iter()
                .map(|t| ((t[1][0] - t[0][0]) * (t[2][2] - t[0][2]) - (t[2][0] - t[0][0]) * (t[1][2] - t[0][2])).abs() / 2.0)
                .sum()
        };
        assert!((area(&road) - 0.5).abs() < 1e-5, "{}", area(&road));
        assert!((area(&rest) - 1.5).abs() < 1e-5, "{}", area(&rest));
    }

    #[test]
    fn paint_share_at_exactly_half_counts_as_road() {
        let t = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 0.0, 2.0]];
        let (road, rest) = split_by_paint_share(t, [0.5, 0.5, 0.5]);
        assert_eq!(road.len(), 1);
        assert!(rest.is_empty());
        let (road, rest) = split_by_paint_share(t, [0.0, 0.0, 0.0]);
        assert!(road.is_empty());
        assert_eq!(rest.len(), 1);
    }

    #[test]
    fn road_goes_on_over_a_shoulder_but_not_on_to_terrain_at_its_level() {
        // 一條沿 x 的車道，位於道路條帶上，一側是另一種材質的路肩，
        // 另一側是草地，三者等高。
        let samples: Vec<[f32; 3]> = (0..=40).map(|x| [x as f32, 0.0, 0.0]).collect();
        let count = samples.len();
        let mut buckets: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (index, sample) in samples.iter().enumerate() {
            buckets.entry(height_bucket(sample[0], sample[2])).or_default().push(index as u32);
        }
        let heights = Levels {
            samples,
            cross_slope: vec![([0.0, 1.0], 0.0); count],
            sample_lane: vec![0; count],
            lane_sample_count: count,
            buckets,
        };
        let band = |piece_index: usize, terrain_mapped: bool, z0: f32, z1: f32| {
            let (a, b, c, d) = ([0.0, 0.0, z0], [40.0, 0.0, z0], [40.0, 0.0, z1], [0.0, 0.0, z1]);
            [[a, b, c], [a, c, d]].map(|triangle| PendingFace {
                triangle,
                piece_index,
                unit_normal: [0.0, 1.0, 0.0],
                upward: 1.0,
                predetermined: None,
                terrain_mapped,
                bare_ground: false,
                paint_road_share: None,
            })
        };
        let faces: Vec<PendingFace> =
            [band(0, false, -4.0, 4.0), band(1, false, 4.0, 7.0), band(2, true, -30.0, -4.0)].into_iter().flatten().collect();
        let kinds = classify_faces(&faces, &heights);
        assert_eq!(kinds[..4], [Some(FaceKind::Road); 4], "{kinds:?}");
        assert!(kinds[4..].iter().all(|kind| *kind != Some(FaceKind::Road)), "{kinds:?}");
    }

    #[test]
    fn height_on_a_face_is_found_inside_it_only() {
        let t = [[0.0, 0.0, 0.0], [10.0, 1.0, 0.0], [0.0, 0.0, 10.0]];
        assert!((under_point(&t, 5.0, 2.0).unwrap() - 0.5).abs() < 1e-5);
        assert_eq!(under_point(&t, 11.0, 2.0), None);
    }

    #[test]
    fn height_on_a_degenerate_face_is_never_found() {
        let t = [[0.0, 0.0, 0.0], [5.0, 1.0, 5.0], [10.0, 2.0, 10.0]];
        assert_eq!(under_point(&t, 5.0, 5.0), None);
        let t = [[0.0, 3.0, 0.0], [10.0, 1.0, 0.0], [0.0, 0.0, 10.0]];
        assert!((under_point(&t, 0.0, 0.0).unwrap() - 3.0).abs() < 1e-5);
    }

    #[test]
    fn a_point_on_a_segment_respects_the_tolerance_and_endpoints() {
        assert!(point_on_segment([1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [2.0, 0.0, 0.0]));
        assert!(point_on_segment([2.01, 0.0, 0.0], [0.0, 0.0, 0.0], [2.0, 0.0, 0.0]));
        assert!(!point_on_segment([1.0, 0.0, 1.0], [0.0, 0.0, 0.0], [2.0, 0.0, 0.0]));
        assert!(!point_on_segment([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]));
    }

    #[test]
    fn empty_levels_have_no_height_to_measure_against() {
        let heights = Levels {
            samples: Vec::new(),
            cross_slope: Vec::new(),
            sample_lane: Vec::new(),
            lane_sample_count: 0,
            buckets: HashMap::new(),
        };
        assert_eq!(heights.raise(0.0, 1.0, 0.0), None);
        assert_eq!(heights.raise_far(0.0, 1.0, 0.0), None);
    }

    #[test]
    fn paved_substances_are_recognised_exactly() {
        assert!(is_paved("road"));
        assert!(is_paved("road_asphalt"));
        assert!(is_paved("concrete"));
        assert!(!is_paved("concrete_slab"));
        assert!(!is_paved("grass"));
        assert!(!is_paved(""));
    }

    #[test]
    fn physics_fades_decals_and_glass_never_show_as_surfaces() {
        let make_piece = |part: &str, effect: &str| Piece {
            part: part.to_owned(),
            material: Arc::new(Material { effect: effect.to_owned(), ..Material::default() }),
            box_x: (0.0, 0.0),
            box_y: (0.0, 0.0),
            triangles: Vec::new(),
            paint: Vec::new(),
        };
        assert!(never_surface(&make_piece("coll", "eut2.dif.spec")));
        assert!(never_surface(&make_piece("tran", "eut2.dif.spec")));
        assert!(never_surface(&make_piece("body", "eut2.dif.decal")));
        assert!(never_surface(&make_piece("body", "eut2.lightmap")));
        assert!(never_surface(&make_piece("body", "eut2.a.glass")));
        assert!(!never_surface(&make_piece("body", "eut2.dif.spec")));
    }
}
