//! 誰壓在誰上面。地圖是平的，遊戲裏的路不是：一片表面躺在另一片之上時（橋、路口的
//! 高架），上面那片要後畫。這裏的層級不給整條路：每個面片比它跨過的最高面片高一層，
//! 所以路只在有東西從底下穿過的地方才抬高；匝道怎樣互相繞，每一點最上面的表面
//! 都是畫在最上面的那片。

use std::collections::HashMap;
use std::ops::RangeInclusive;

use super::Kind;

/// 兩片表面要相隔多遠才算一片在另一片之上（米）：再近便是同一片表面相接。
pub const CLEAR: f64 = 2.5;
/// 高出地面的層數上限。
pub const MOST: u8 = 3;
/// 找重疊面片時用的格網大小（米）。
const GRID_CELL: f64 = 16.0;
/// 小於這個面積的重疊只是表面擦過（平方米）。
const MIN_OVERLAP_AREA: f64 = 0.25;

pub type Triangle = [[f64; 3]; 3];

/// 一片可能壓在別片之上、或被別片壓住的面。
#[derive(Clone, Copy, Debug)]
pub struct Face {
    pub t: Triangle,
    pub kind: Kind,
    pub near: bool,
}

/// 三角形在地面上的範圍：[最小 x, 最小 z, 最大 x, 最大 z]。
fn ground_bounds(triangle: &Triangle) -> [f64; 4] {
    let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for corner in triangle {
        bounds[0] = bounds[0].min(corner[0]);
        bounds[1] = bounds[1].min(corner[2]);
        bounds[2] = bounds[2].max(corner[0]);
        bounds[3] = bounds[3].max(corner[2]);
    }
    bounds
}

/// 一個地面座標落在哪一格。
fn cell_of(x: f64, z: f64) -> (i32, i32) {
    ((x / GRID_CELL).floor() as i32, (z / GRID_CELL).floor() as i32)
}

/// 一個地面範圍跨過的格：x 的範圍與 z 的範圍。
fn cells_spanned(bounds: [f64; 4]) -> (RangeInclusive<i32>, RangeInclusive<i32>) {
    let [x0, z0, x1, z1] = bounds;
    (
        (x0 / GRID_CELL).floor() as i32..=(x1 / GRID_CELL).floor() as i32,
        (z0 / GRID_CELL).floor() as i32..=(z1 / GRID_CELL).floor() as i32,
    )
}

/// 三角形壓平到地面，角的次序統一成逆時針，之後裁剪才有一致的內外判斷。
fn flattened_counterclockwise(triangle: &Triangle) -> [[f64; 2]; 3] {
    let corners = [
        [triangle[0][0], triangle[0][2]],
        [triangle[1][0], triangle[1][2]],
        [triangle[2][0], triangle[2][2]],
    ];
    let signed_area =
        (corners[1][0] - corners[0][0]) * (corners[2][1] - corners[0][1])
            - (corners[2][0] - corners[0][0]) * (corners[1][1] - corners[0][1]);
    if signed_area < 0.0 {
        [corners[0], corners[2], corners[1]]
    } else {
        corners
    }
}

/// 用一條有向邊（`from` 到 `to`）裁剪多邊形，保留邊左邊的部分（Sutherland–Hodgman 的一步）。
fn clip_against_edge(polygon: &[[f64; 2]], from: [f64; 2], to: [f64; 2]) -> Vec<[f64; 2]> {
    let side_of = |point: [f64; 2]| (to[0] - from[0]) * (point[1] - from[1]) - (to[1] - from[1]) * (point[0] - from[0]);
    let mut kept = Vec::with_capacity(polygon.len() + 1);
    for index in 0..polygon.len() {
        let (here, next) = (polygon[index], polygon[(index + 1) % polygon.len()]);
        let (here_side, next_side) = (side_of(here), side_of(next));
        if here_side >= 0.0 {
            kept.push(here);
        }
        if (here_side >= 0.0) != (next_side >= 0.0) {
            let share = here_side / (here_side - next_side);
            kept.push([here[0] + share * (next[0] - here[0]), here[1] + share * (next[1] - here[1])]);
        }
    }
    kept
}

/// 多邊形的面積與加權中心分子：以第一個角為扇心逐塊累積，回傳（面積，x 分子，z 分子）。
fn fan_area_and_centroid_sums(polygon: &[[f64; 2]]) -> (f64, f64, f64) {
    let (mut area, mut x_sum, mut z_sum) = (0.0, 0.0, 0.0);
    for index in 1..polygon.len() - 1 {
        let (origin, here, next) = (polygon[0], polygon[index], polygon[index + 1]);
        let part =
            ((here[0] - origin[0]) * (next[1] - origin[1]) - (next[0] - origin[0]) * (here[1] - origin[1])) / 2.0;
        area += part;
        x_sum += part * (origin[0] + here[0] + next[0]) / 3.0;
        z_sum += part * (origin[1] + here[1] + next[1]) / 3.0;
    }
    (area, x_sum, z_sum)
}

/// 兩個三角形在地面上重疊的地方：面積與中心。重疊太小便當作沒有。
fn ground_overlap(first: &Triangle, second: &Triangle) -> Option<(f64, [f64; 2])> {
    let (subject, clipper) = (flattened_counterclockwise(first), flattened_counterclockwise(second));
    let mut polygon: Vec<[f64; 2]> = subject.to_vec();
    for edge in 0..3 {
        polygon = clip_against_edge(&polygon, clipper[edge], clipper[(edge + 1) % 3]);
        if polygon.len() < 3 {
            return None;
        }
    }
    let (area, x_sum, z_sum) = fan_area_and_centroid_sums(&polygon);
    (area > MIN_OVERLAP_AREA).then(|| (area, [x_sum / area, z_sum / area]))
}

/// 三角形所在平面在 (x, z) 的高度。三角形在地面上退化成線時，取三個角的平均高度。
fn plane_height_at(triangle: &Triangle, x: f64, z: f64) -> f64 {
    let [a, b, c] = *triangle;
    let determinant = (b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2]);
    if determinant.abs() < 1e-12 {
        return (a[1] + b[1] + c[1]) / 3.0;
    }
    let weight_b = ((x - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (z - a[2])) / determinant;
    let weight_c = ((b[0] - a[0]) * (z - a[2]) - (x - a[0]) * (b[2] - a[2])) / determinant;
    a[1] + weight_b * (b[1] - a[1]) + weight_c * (c[1] - a[1])
}

/// 面片三個角的平均高度，用來決定處理次序。
fn mean_height(face: &Face) -> f64 {
    (face.t[0][1] + face.t[1][1] + face.t[2][1]) / 3.0
}

/// `upper` 是否在重疊處確實高過 `lower` 至少 [`CLEAR`]。
fn clears_above(upper: &Face, lower: &Face) -> bool {
    match ground_overlap(&upper.t, &lower.t) {
        Some((_, at)) => plane_height_at(&upper.t, at[0], at[1]) - plane_height_at(&lower.t, at[0], at[1]) >= CLEAR,
        None => false,
    }
}

/// 每個面片的層級：0，或者比它跨過的最高面片高一層。
pub fn levels(faces: &[Face]) -> Vec<u8> {
    // 先把每個面片登記進它跨過的每一格，之後只跟同格的面片比。
    let mut occupants: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
    for (index, face) in faces.iter().enumerate() {
        let (cell_xs, cell_zs) = cells_spanned(ground_bounds(&face.t));
        for cell_x in cell_xs {
            for cell_z in cell_zs.clone() {
                occupants.entry((cell_x, cell_z)).or_default().push(index as u32);
            }
        }
    }
    // 由低至高處理：輪到一片時，它底下的都已定層。平均高度打平的保持原來次序
    // （穩定排序），結果才可重現。
    let mut processing_order: Vec<u32> = (0..faces.len() as u32).collect();
    processing_order.sort_by(|&a, &b| mean_height(&faces[a as usize]).total_cmp(&mean_height(&faces[b as usize])));
    let mut level_of = vec![0u8; faces.len()];
    let mut settled = vec![false; faces.len()];
    for &index in &processing_order {
        let face = &faces[index as usize];
        let bounds = ground_bounds(&face.t);
        let [x0, z0, x1, z1] = bounds;
        let mut candidate = 0u8;
        let (cell_xs, cell_zs) = cells_spanned(bounds);
        for cell_x in cell_xs {
            for cell_z in cell_zs.clone() {
                for &other in occupants.get(&(cell_x, cell_z)).map_or(&[][..], Vec::as_slice) {
                    let under = &faces[other as usize];
                    // 未定層的不算；層級已低於現時候選的，就算跨過也抬不高這片。
                    if !settled[other as usize] || level_of[other as usize] < candidate {
                        continue;
                    }
                    let [ox0, oz0, ox1, oz1] = ground_bounds(&under.t);
                    if ox0 > x1 || ox1 < x0 || oz0 > z1 || oz1 < z0 {
                        continue;
                    }
                    if clears_above(face, under) {
                        candidate = level_of[other as usize] + 1;
                    }
                }
            }
        }
        level_of[index as usize] = candidate.min(MOST);
        settled[index as usize] = true;
    }
    level_of
}

/// 面片索引，用來問地面某點有甚麼。
pub struct FaceIndex<'a> {
    /// 面片的完整清單：先 `head` 的，再 `tail` 的（兩份清單一起索引而不複製成一份：
    /// 一個區塊的地面與道路，在城市裏可以有幾百 MB）。
    head: &'a [Face],
    tail: &'a [Face],
    cells: super::Cells,
}

impl<'a> FaceIndex<'a> {
    pub fn new(faces: &'a [Face]) -> Self {
        Self::both(faces, &[])
    }

    /// `first` 與 `then` 的面片，依這個次序當作一份清單索引。
    pub fn both(first: &'a [Face], then: &'a [Face]) -> Self {
        let mut registrations = Vec::new();
        for (index, face) in first.iter().chain(then).enumerate() {
            let (cell_xs, cell_zs) = cells_spanned(ground_bounds(&face.t));
            for cell_x in cell_xs {
                for cell_z in cell_zs.clone() {
                    registrations.push(((cell_x, cell_z), index as u32));
                }
            }
        }
        Self { head: first, tail: then, cells: super::Cells::new(registrations) }
    }

    /// 清單裏第 `index` 片。
    fn face_at_index(&self, index: usize) -> &Face {
        self.head.get(index).unwrap_or_else(|| &self.tail[index - self.head.len()])
    }

    /// (x, z) 處各面片的高度。
    pub fn heights(&self, x: f64, z: f64) -> impl Iterator<Item = f64> + '_ {
        self.faces_at(x, z).map(|(_, height)| height)
    }

    /// (x, z) 處的面片：第幾片，以及多高。
    pub fn faces_at(&self, x: f64, z: f64) -> impl Iterator<Item = (usize, f64)> + '_ {
        self.cells.at(cell_of(x, z)).iter().filter_map(move |&index| {
            let triangle = &self.face_at_index(index as usize).t;
            let [a, b, c] = *triangle;
            let side_of = |from: [f64; 3], to: [f64; 3]| {
                (to[0] - from[0]) * (z - from[2]) - (to[2] - from[2]) * (x - from[0])
            };
            let (s0, s1, s2) = (side_of(a, b), side_of(b, c), side_of(c, a));
            // 三邊同號（或在邊上）便在三角形裏，不論角的繞向。
            let inside = (s0 >= 0.0 && s1 >= 0.0 && s2 >= 0.0) || (s0 <= 0.0 && s1 <= 0.0 && s2 <= 0.0);
            inside.then(|| (index as usize, plane_height_at(triangle, x, z)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::RoadClass;

    fn strip(from: [f64; 2], to: [f64; 2], y: f64) -> Vec<Face> {
        let (a, b, c, d) = ([from[0], y, from[1]], [to[0], y, from[1]], [to[0], y, to[1]], [from[0], y, to[1]]);
        let kind = Kind::Road(RoadClass::Local);
        vec![Face { t: [a, b, c], kind, near: false }, Face { t: [a, c, d], kind, near: false }]
    }

    #[test]
    fn a_road_over_another_is_one_up_only_where_it_passes_over() {
        // 沿地面一條，橫過它上方 6 米的一條分三段。
        let mut faces = strip([0.0, -5.0], [100.0, 5.0], 0.0);
        faces.extend(strip([40.0, -60.0], [60.0, -20.0], 6.0));
        faces.extend(strip([40.0, -20.0], [60.0, 20.0], 6.0));
        faces.extend(strip([40.0, 20.0], [60.0, 60.0], 6.0));
        let levels = levels(&faces);
        assert_eq!(levels, [0, 0, 0, 0, 1, 1, 0, 0]);
    }

    #[test]
    fn surfaces_meeting_at_their_height_stay_on_the_ground() {
        let mut faces = strip([0.0, -5.0], [100.0, 5.0], 0.0);
        faces.extend(strip([50.0, -30.0], [60.0, 30.0], 1.0));
        assert!(levels(&faces).iter().all(|&level| level == 0));
    }

    #[test]
    fn a_stack_of_flyovers_climbs_one_each() {
        let mut faces = strip([0.0, 0.0], [10.0, 10.0], 0.0);
        faces.extend(strip([0.0, 0.0], [10.0, 10.0], 6.0));
        faces.extend(strip([0.0, 0.0], [10.0, 10.0], 12.0));
        assert_eq!(levels(&faces), [0, 0, 1, 1, 2, 2]);
    }

    #[test]
    fn levels_are_capped_and_empty_input_is_empty() {
        assert!(levels(&[]).is_empty());
        let mut faces = Vec::new();
        for layer in 0..6 {
            faces.extend(strip([0.0, 0.0], [10.0, 10.0], f64::from(layer) * 6.0));
        }
        let result = levels(&faces);
        assert_eq!(result.len(), 12);
        assert!(result.iter().all(|&level| level <= MOST));
        assert_eq!(&result[10..], [MOST, MOST]);
    }

    #[test]
    fn clearance_of_exactly_clear_counts_as_over() {
        // 高出剛好 CLEAR 米算跨過（大於或等於），少一點便不算。
        let mut faces = strip([0.0, 0.0], [10.0, 10.0], 0.0);
        faces.extend(strip([0.0, 0.0], [10.0, 10.0], CLEAR));
        assert_eq!(levels(&faces), [0, 0, 1, 1]);
        let mut faces = strip([0.0, 0.0], [10.0, 10.0], 0.0);
        faces.extend(strip([0.0, 0.0], [10.0, 10.0], CLEAR - 0.1));
        assert_eq!(levels(&faces), [0, 0, 0, 0]);
    }

    #[test]
    fn tiny_overlap_is_brushing_not_crossing() {
        // 兩三角形完全重合但面積只有 0.125 平方米，不超過門檻。
        let tiny: Triangle = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.0, 0.0, 0.5]];
        assert_eq!(ground_overlap(&tiny, &tiny), None);
        let bigger: Triangle = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 0.0, 2.0]];
        let (area, centre) = ground_overlap(&bigger, &bigger).expect("overlap");
        assert_eq!(area, 2.0);
        assert_eq!(centre, [2.0 / 3.0, 2.0 / 3.0]);
    }

    #[test]
    fn plane_height_interpolates_and_degenerate_averages() {
        let sloped: Triangle = [[0.0, 0.0, 0.0], [10.0, 10.0, 0.0], [0.0, 0.0, 10.0]];
        assert_eq!(plane_height_at(&sloped, 5.0, 0.0), 5.0);
        assert_eq!(plane_height_at(&sloped, 0.0, 0.0), 0.0);
        let vertical: Triangle = [[0.0, 3.0, 0.0], [0.0, 6.0, 0.0], [0.0, 9.0, 5.0]];
        assert_eq!(plane_height_at(&vertical, 0.0, 2.0), 6.0);
    }

    #[test]
    fn face_index_reports_both_lists_with_global_indices() {
        let head = strip([0.0, 0.0], [10.0, 10.0], 2.0);
        let tail = strip([0.0, 0.0], [10.0, 10.0], 8.0);
        let index = FaceIndex::both(&head, &tail);
        let mut found: Vec<(usize, f64)> = index.faces_at(5.0, 5.0).collect();
        found.sort_by_key(|&(which, _)| which);
        // (5,5) 在兩條帶的對角線上，兩片三角形都包含它，四片全中。
        assert_eq!(found, [(0, 2.0), (1, 2.0), (2, 8.0), (3, 8.0)]);
        assert_eq!(index.heights(5.0, 5.0).count(), 4);
        assert_eq!(index.faces_at(50.0, 50.0).count(), 0);
        let single = FaceIndex::new(&head);
        assert_eq!(single.heights(5.0, 5.0).collect::<Vec<_>>(), [2.0, 2.0]);
    }

    #[test]
    fn ground_bounds_cover_x_and_z_only() {
        let triangle: Triangle = [[-1.0, 100.0, 3.0], [4.0, -50.0, -2.0], [0.0, 0.0, 7.0]];
        assert_eq!(ground_bounds(&triangle), [-1.0, -2.0, 4.0, 7.0]);
    }
}
