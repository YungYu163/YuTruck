//! 遊戲自己塗出來的地面：地形項目、道路兩旁的地形、prefab 邊緣的地形、貝茲曲面片。
//! 大部分只是普通土地；塗成鋪面的是安靜地面，車道穿過時便算道路（地圖 mod 會用塗出來的
//! 地形砌出整個路口，再在上面鋪看不見的車道），除非有別的東西蓋在上面：遊戲會在草坪底下
//! 先塗鋪面。

use std::collections::HashMap;

use crate::files::GameFiles;
use crate::geometry;
use crate::prefab::PrefabNode;
use crate::sector::{Node, Relief, TerrainSide};
use crate::sii;
use crate::terrain::{self, QuadGrid};
use crate::token::string_to_token;
use crate::world::{Definitions, TerrainProfile};

use super::faces::{Material, Materials};
use super::sort::is_paved;
use super::{frame, rotate};

/// 一種地形材質對地圖而言是甚麼。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Painted {
    /// 根本不生成。
    Unseen,
    Water,
    /// 瀝青、混凝土、地磚：由它的物料說了算。
    Paved,
    /// 裸地，或者甚麼都沒說：有車道穿過便是道路，否則只是普通地面。
    Bare,
    Grass,
}

/// 依材質本身的說法分類；優先次序固定：不畫的最大，其次水、鋪面、草。
fn classify_material(material: &Material) -> Painted {
    if material.unseen {
        Painted::Unseen
    } else if material.effect.starts_with("eut2.water") {
        Painted::Water
    } else if is_paved(&material.substance) {
        Painted::Paved
    } else if material.substance == "grass" {
        Painted::Grass
    } else {
        Painted::Bare
    }
}

/// 地形材質表，以 token 索引。
#[derive(Default)]
pub struct Paints {
    by_token: HashMap<u64, Painted>,
}

impl Paints {
    pub fn load(files: &GameFiles, materials: &Materials) -> Self {
        let mut by_token = HashMap::new();
        for unit in sii::read_family_or_note(files, "/def/world", "terrain_material") {
            let token = unit.name.strip_prefix("terrain_mat.").and_then(string_to_token);
            let (Some(token), Some(path)) = (token, unit.get("path")) else { continue };
            let material = materials.get(files, path.trim_matches('"'));
            by_token.insert(token, classify_material(&material));
        }
        Self { by_token }
    }

    /// 格網某一格的塗法；查不到的材質當作裸地。
    fn paint_at(&self, grid: &QuadGrid, row: u16, col: u16) -> Painted {
        match grid.material_at(row, col).and_then(|token| self.by_token.get(&token)) {
            Some(kind) => *kind,
            None => Painted::Bare,
        }
    }
}

/// 一片地面裏，哪些塗法是想要的。
pub type Wanted = fn(Painted) -> bool;

/// 會畫出來或被認領的（不是普通草地，也不是水，水由 [`crate::area`] 畫）。
pub fn drawn(paint: Painted) -> bool {
    matches!(paint, Painted::Paved | Painted::Bare)
}

/// 蓋在鋪面之上、把鋪面遮住的。
pub fn laid_over(paint: Painted) -> bool {
    !matches!(paint, Painted::Paved | Painted::Unseen)
}

/// 一格塗出來的地面：四個角（x, y, z）順序繞它一圈。
#[derive(Clone, Copy, Debug)]
pub struct Quad {
    pub corners: [[f64; 3]; 4],
    pub paint: Painted,
}

/// 格網裏第 `col` 欄、第 `row` 行那一格的四個角，次序固定繞一圈。
fn cell_corners(vertex: &dyn Fn(usize, usize) -> [f64; 3], col: usize, row: usize) -> [[f64; 3]; 4] {
    [vertex(col, row), vertex(col + 1, row), vertex(col + 1, row + 1), vertex(col, row + 1)]
}

/// 把格網裏想要的格子逐格變成四邊形；頂點由 `vertex`（欄，行）給出。
/// 遍歷次序是欄在外、行在內，輸出的次序跟著走。
fn emit_grid_quads(
    paints: &Paints,
    grid: &QuadGrid,
    wanted: Wanted,
    vertex: &dyn Fn(usize, usize) -> [f64; 3],
    out: &mut Vec<Quad>,
) {
    for col in 0..grid.cols {
        for row in 0..grid.rows {
            let paint = paints.paint_at(grid, row, col);
            if wanted(paint) {
                let corners = cell_corners(vertex, col as usize, row as usize);
                out.push(Quad { corners, paint });
            }
        }
    }
}

/// 格網裏有沒有任何想要的格子。
fn grid_has_wanted(paints: &Paints, grid: &QuadGrid, wanted: Wanted) -> bool {
    (0..grid.cols).any(|col| (0..grid.rows).any(|row| wanted(paints.paint_at(grid, row, col))))
}

/// `relief` 所用剖面的步距與高度；剖面不存在便兩者皆空。
fn profile_slices<'a>(definitions: &'a Definitions, relief: &Relief) -> (&'a [f32], &'a [f32]) {
    let profile: Option<&TerrainProfile> = definitions.terrain_profiles.get(&relief.profile);
    match profile {
        Some(found) => (&found.steps, &found.heights),
        None => (&[], &[]),
    }
}

/// 第 `row` 行的剖面高度：超出剖面便沿用最後一個，剖面是空的便是 0。
fn height_for_row(heights: &[f32], row: usize) -> f32 {
    heights.get(row).or(heights.last()).copied().unwrap_or(0.0)
}

/// 兩個節點之間一側地形的四邊形：欄沿著兩點的曲線等距排，行由離曲線 `inner` 米處向外排，
/// 在右邊（`sign` 為 1）或左邊（-1）。
#[allow(clippy::too_many_arguments)]
pub fn side_quads(
    definitions: &Definitions,
    paints: &Paints,
    a: &Node,
    b: &Node,
    length: f64,
    side: &TerrainSide,
    relief: &Relief,
    inner: f64,
    sign: f64,
    wanted: Wanted,
    out: &mut Vec<Quad>,
) {
    let grid = &side.grid;
    if grid.rows == 0 || grid.cols == 0 || !grid_has_wanted(paints, grid, wanted) {
        return;
    }
    let (steps, heights) = profile_slices(definitions, relief);
    let row_offsets = terrain::row_edges(steps, side.size, grid.rows);
    let column_total = grid.cols as usize;
    let frames: Vec<([f64; 3], [f64; 2])> =
        (0..=column_total).map(|i| frame(a, b, length, i as f64 / column_total as f64, true)).collect();
    let row_total = grid.rows as usize + 1;
    // 格網自帶的頂點位移：絕對位置以節點 a 為原點，後寫的覆蓋先寫的。
    let mut displaced: HashMap<(usize, usize), [f64; 3]> = HashMap::new();
    for &([col, row], offset) in &grid.offsets {
        let placed = [0, 1, 2].map(|k| f64::from(a.position[k]) + f64::from(offset[k]));
        displaced.insert((col as usize, row as usize), placed);
    }
    let vertex = |col: usize, row: usize| -> [f64; 3] {
        if let Some(placed) = displaced.get(&(col, row)) {
            return *placed;
        }
        let (point, normal) = frames[col];
        let outward = sign * (inner + f64::from(row_offsets[row.min(row_total - 1)]));
        let rise = f64::from(height_for_row(heights, row)) * f64::from(relief.coefficient)
            + f64::from(relief.height_offset);
        [point[0] + normal[0] * outward, point[1] + rise, point[2] + normal[1] * outward]
    };
    emit_grid_quads(paints, grid, wanted, &vertex, out);
}

/// 一片貝茲曲面的四邊形：行沿它的 x 走，欄沿它的 z 走。
pub fn patch_quads(
    paints: &Paints,
    node: &Node,
    control_points: &[[[f32; 3]; 4]; 4],
    grid: &QuadGrid,
    wanted: Wanted,
    out: &mut Vec<Quad>,
) {
    if grid.rows == 0 || grid.cols == 0 || !grid_has_wanted(paints, grid, wanted) {
        return;
    }
    let (turn, origin) = (node.rotation.map(f64::from), node.position.map(f64::from));
    let vertex = |col: usize, row: usize| -> [f64; 3] {
        let local = geometry::bezier_patch_point(
            control_points,
            row as f32 / grid.rows as f32,
            col as f32 / grid.cols as f32,
        );
        let turned = rotate(turn, local.map(f64::from));
        [origin[0] + turned[0], origin[1] + turned[1], origin[2] + turned[2]]
    };
    emit_grid_quads(paints, grid, wanted, &vertex, out);
}

/// 把二維向量縮成單位長；長度有下限，免得零向量除出無限大。
fn unit_or_floor(x: f32, z: f32) -> [f32; 2] {
    let length = x.hypot(z).max(1e-6);
    [x / length, z / length]
}

/// prefab 地形邊緣上的一點若落在某節點的橫線上，它離那條線多遠、以及沿橫線向外的方向
/// （prefab 自身空間）。不在橫線附近（沿節點方向偏了 0.2 米或以上）便不是候選。
fn node_line_candidate(point: [f32; 3], node_position: [f32; 2], node_direction: [f32; 2]) -> Option<(f32, [f32; 2])> {
    let (dx, dz) = (node_direction[0], node_direction[1]);
    let (ox, oz) = (point[0] - node_position[0], point[2] - node_position[1]);
    if (ox * dx + oz * dz).abs() >= 0.2 {
        return None;
    }
    let across = [-dz, dx];
    let signed_distance = ox * across[0] + oz * across[1];
    let outward = [across[0] * signed_distance.signum(), across[1] * signed_distance.signum()];
    Some((signed_distance.abs(), outward))
}

/// prefab 地形邊緣上的一點，沿它所在節點的橫線向外是哪個方向（prefab 自身空間），
/// 若它不在任何節點的橫線上便是 `None`。多個節點都合資格時取離橫線最近的，
/// 距離打平取先出現的。
fn outward_along_node_line(nodes: &[PrefabNode], point: [f32; 3]) -> Option<[f32; 2]> {
    let mut nearest: Option<(f32, [f32; 2])> = None;
    for node in nodes {
        let Some(candidate) = node_line_candidate(point, node.position, node.direction) else { continue };
        if nearest.is_none_or(|current| candidate.0 < current.0) {
            nearest = Some(candidate);
        }
    }
    nearest.map(|found| found.1)
}

/// 邊緣上一點的方正向外方向：前後兩段邊的法線平均後縮成單位長。
fn square_outward(points: &[[f32; 3]], index: usize) -> [f32; 2] {
    let segment_normal = |from: [f32; 3], to: [f32; 3]| {
        let (dx, dz) = (to[0] - from[0], to[2] - from[2]);
        let length = dx.hypot(dz).max(1e-6);
        [-dz / length, dx / length]
    };
    let before = segment_normal(points[index.saturating_sub(1)], points[index.max(1).min(points.len() - 1)]);
    let after = segment_normal(points[index.min(points.len() - 2)], points[(index + 1).min(points.len() - 1)]);
    unit_or_floor(before[0] + after[0], before[1] + after[1])
}

/// prefab 地形離開它邊緣的方向（prefab 自身空間），逐點給出：兩端沿它們所在節點的橫線，
/// 中間沿邊緣在兩端之間混合（以遊戲存下的包圍盒量度：十邊有九邊留在盒內；
/// 改用兩邊法線平均則十邊只有七邊）。不在任何節點上的端點走方正方向。
fn outward_directions_along_edge(points: &[[f32; 3]], nodes: &[PrefabNode]) -> Vec<[f32; 2]> {
    let last_index = points.len() - 1;
    let first_way = outward_along_node_line(nodes, points[0]);
    let last_way = outward_along_node_line(nodes, points[last_index]);
    // 由起點沿邊緣累積的距離，逐段加上去。
    let mut travelled: Vec<f32> = Vec::with_capacity(points.len().saturating_sub(1));
    let mut running: f32 = 0.0;
    for pair in points.windows(2) {
        running += (pair[1][0] - pair[0][0]).hypot(pair[1][2] - pair[0][2]);
        travelled.push(running);
    }
    let whole_length = travelled.last().copied().unwrap_or(1.0).max(1e-6);
    let mut directions = Vec::with_capacity(points.len());
    for index in 0..points.len() {
        let direction = match (first_way, last_way) {
            (Some(start_way), Some(end_way)) => {
                let share = if index == 0 { 0.0 } else { travelled[index - 1] / whole_length };
                unit_or_floor(
                    start_way[0] * (1.0 - share) + end_way[0] * share,
                    start_way[1] * (1.0 - share) + end_way[1] * share,
                )
            }
            (Some(start_way), None) if index == 0 => start_way,
            (None, Some(end_way)) if index == last_index => end_way,
            _ => square_outward(points, index),
        };
        directions.push(direction);
    }
    directions
}

/// prefab 一邊地形的四邊形（它自身空間）：欄在 `points` 之間，行向外排。
#[allow(clippy::too_many_arguments)]
pub fn edge_quads(
    definitions: &Definitions,
    paints: &Paints,
    side: &TerrainSide,
    relief: &Relief,
    points: &[[f32; 3]],
    nodes: &[PrefabNode],
    place: &dyn Fn([f64; 3]) -> [f64; 3],
    wanted: Wanted,
    out: &mut Vec<Quad>,
) {
    if !grid_has_wanted(paints, &side.grid, wanted) {
        return;
    }
    let Some(vertex) = edge_vertex_lookup(definitions, side, relief, points, nodes, place) else { return };
    emit_grid_quads(paints, &side.grid, wanted, &vertex, out);
}

/// prefab 一邊地形裏凡是存在的每一格：`each` 收到它的四個角，以及它是不是水。
#[allow(clippy::too_many_arguments)]
pub fn edge_ground(
    definitions: &Definitions,
    paints: &Paints,
    side: &TerrainSide,
    relief: &Relief,
    points: &[[f32; 3]],
    nodes: &[PrefabNode],
    place: &dyn Fn([f64; 3]) -> [f64; 3],
    each: &mut dyn FnMut([[f64; 3]; 4], bool),
) {
    let grid = &side.grid;
    let Some(vertex) = edge_vertex_lookup(definitions, side, relief, points, nodes, place) else { return };
    for col in 0..grid.cols {
        for row in 0..grid.rows {
            let paint = paints.paint_at(grid, row, col);
            if paint != Painted::Unseen {
                let corners = cell_corners(&vertex, col as usize, row as usize);
                each(corners, paint == Painted::Water);
            }
        }
    }
}

/// prefab 一邊地形的頂點位置，以欄、行查詢；欄數與 `points` 對不上便沒有。
fn edge_vertex_lookup<'a>(
    definitions: &Definitions,
    side: &TerrainSide,
    relief: &'a Relief,
    points: &'a [[f32; 3]],
    nodes: &[PrefabNode],
    place: &'a dyn Fn([f64; 3]) -> [f64; 3],
) -> Option<impl Fn(usize, usize) -> [f64; 3] + 'a> {
    let grid = &side.grid;
    if grid.rows == 0 || grid.cols == 0 || points.len() != grid.cols as usize + 1 {
        return None;
    }
    let (steps, profile_heights) = profile_slices(definitions, relief);
    let heights = profile_heights.to_vec();
    let row_offsets = terrain::row_edges(steps, side.size, grid.rows);
    let ways = outward_directions_along_edge(points, nodes);
    Some(move |col: usize, row: usize| -> [f64; 3] {
        let (point, way) = (points[col], ways[col]);
        let outward = row_offsets[row.min(row_offsets.len() - 1)];
        // 這裏的高度運算在 f32 裏做完才轉 f64，與道路旁地形的 f64 運算不同，不要統一。
        let height = height_for_row(&heights, row) * relief.coefficient;
        place([
            f64::from(point[0] + way[0] * outward),
            f64::from(point[1] + height),
            f64::from(point[2] + way[1] * outward),
        ])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn material(effect: &str, substance: &str, unseen: bool) -> Material {
        Material { effect: effect.to_owned(), substance: substance.to_owned(), textures: Vec::new(), unseen }
    }

    #[test]
    fn classification_priority_is_unseen_then_water_then_paved_then_grass() {
        assert_eq!(classify_material(&material("eut2.water.x", "road", true)), Painted::Unseen);
        assert_eq!(classify_material(&material("eut2.water.x", "road", false)), Painted::Water);
        assert_eq!(classify_material(&material("eut2.dif", "concrete", false)), Painted::Paved);
        assert_eq!(classify_material(&material("eut2.dif", "grass", false)), Painted::Grass);
        assert_eq!(classify_material(&material("", "", false)), Painted::Bare);
        // 水的判斷是前綴：不以它開頭的 effect 不算水。
        assert_eq!(classify_material(&material("x.eut2.water", "", false)), Painted::Bare);
    }

    #[test]
    fn drawn_and_laid_over_partition_the_paints() {
        let all = [Painted::Unseen, Painted::Water, Painted::Paved, Painted::Bare, Painted::Grass];
        let drawn_flags: Vec<bool> = all.iter().map(|paint| drawn(*paint)).collect();
        let over_flags: Vec<bool> = all.iter().map(|paint| laid_over(*paint)).collect();
        assert_eq!(drawn_flags, [false, false, true, true, false]);
        assert_eq!(over_flags, [false, true, false, true, true]);
    }

    #[test]
    fn row_height_clamps_to_last_and_defaults_to_zero() {
        assert_eq!(height_for_row(&[1.0, 2.0], 0), 1.0);
        assert_eq!(height_for_row(&[1.0, 2.0], 5), 2.0);
        assert_eq!(height_for_row(&[], 0), 0.0);
    }

    #[test]
    fn node_line_candidate_rejects_points_off_the_cross_line() {
        // 節點在原點、方向沿 +x：橫線是 z 軸方向，點在 (0, z=3) 在橫線上。
        let found = node_line_candidate([0.0, 0.0, 3.0], [0.0, 0.0], [1.0, 0.0]);
        assert_eq!(found, Some((3.0, [0.0, 1.0])));
        // 沿節點方向偏了剛好 0.2 米便不算在橫線上（嚴格小於）。
        assert_eq!(node_line_candidate([0.2, 0.0, 3.0], [0.0, 0.0], [1.0, 0.0]), None);
        // 在橫線另一邊，方向反過來。
        assert_eq!(
            node_line_candidate([0.0, 0.0, -3.0], [0.0, 0.0], [1.0, 0.0]),
            Some((3.0, [0.0, -1.0]))
        );
    }

    #[test]
    fn straight_edge_without_nodes_points_square() {
        let points = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [20.0, 0.0, 0.0]];
        let directions = outward_directions_along_edge(&points, &[]);
        assert_eq!(directions, [[0.0, 1.0], [0.0, 1.0], [0.0, 1.0]]);
    }

    #[test]
    fn unit_or_floor_survives_zero_vector() {
        assert_eq!(unit_or_floor(0.0, 0.0), [0.0, 0.0]);
        assert_eq!(unit_or_floor(3.0, 4.0), [0.6, 0.8]);
    }
}
