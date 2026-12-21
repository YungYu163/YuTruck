//! 非地形塗裝的水體：河流是沿曲線模型鋪開的帶狀面，水池與噴泉則藏在一般模型之中。
//! 遊戲自身的清單並不標明哪個模型有水，因此判定只看材質：模型任何一部分以水體
//! 特效繪製，便視為帶水，不理會模組如何命名。

use std::collections::HashMap;

use crate::files::GameFiles;
use crate::sector::{Node, SubCurve};
use crate::sii;
use crate::token::string_to_token;
use crate::world::Definitions;

use super::faces::{Materials, Piece, model_pieces};
use super::frame;
use super::prefabs::OWN_GRID;
use super::shapes::{self, Ring, Spot};

/// 河流每一格四邊形的大約長度（米）。
const RIVER_QUAD_LENGTH_M: f64 = 5.0;
/// 模型中的水面高出其曲線節點的距離（米）；原版三款模型皆如此。
const MODEL_WATER_LIFT_M: f64 = 0.05;

/// 單件模型是否以水體特效繪製。
fn piece_is_water(piece: &Piece) -> bool {
    piece.material.effect.starts_with("eut2.water")
}

/// 只看材質判斷模型是否帶水；大多數模型並不帶水，先以此快速篩走。
fn model_contains_water(files: &GameFiles, materials: &Materials, path: &str) -> bool {
    let Some(pmd_bytes) = files.read(path).ok().flatten() else { return false };
    crate::buildings::pmd_materials(&pmd_bytes)
        .iter()
        .any(|material_path| materials.get(files, material_path).effect.starts_with("eut2.water"))
}

/// 把一組橫向範圍擴闊至包含另一組，左右兩端各取較外者。
fn widen_span(span: (f32, f32), other: (f32, f32)) -> (f32, f32) {
    (span.0.min(other.0), span.1.max(other.1))
}

/// 曲線模型各部件的水體橫向範圍，以及全模型合併後的範圍。
fn curve_part_spans(
    files: &GameFiles,
    materials: &Materials,
    path: &str,
) -> (HashMap<u64, (f32, f32)>, (f32, f32)) {
    let mut by_part: HashMap<u64, (f32, f32)> = HashMap::new();
    let mut overall = (f32::MAX, f32::MIN);
    for piece in model_pieces(files, materials, path, None, 0).iter().filter(|piece| piece_is_water(piece)) {
        let Some(part_token) = string_to_token(&piece.part) else { continue };
        let entry = by_part.entry(part_token).or_insert((f32::MAX, f32::MIN));
        *entry = widen_span(*entry, piece.box_x);
        overall = widen_span(overall, piece.box_x);
    }
    (by_part, overall)
}

/// 找出帶水的一般模型與曲線模型，寫入 `definitions`，供讀取地圖時保留使用。
pub fn find_water(files: &GameFiles, definitions: &mut Definitions) {
    let materials = Materials::default();
    for unit in sii::read_family_or_note(files, "/def/world", "model") {
        let (Some(token), Some(desc)) =
            (unit.name.strip_prefix("model.").and_then(string_to_token), unit.get("model_desc"))
        else {
            continue;
        };
        let model_path = desc.trim_matches('"');
        if model_contains_water(files, &materials, model_path) {
            definitions.water_models.insert(token, model_path.to_owned());
        }
    }
    for unit in sii::read_family_or_note(files, "/def/world", "curve_model") {
        let (Some(token), Some(desc)) =
            (unit.name.strip_prefix("curve.").and_then(string_to_token), unit.get("model_desc"))
        else {
            continue;
        };
        let model_path = desc.trim_matches('"');
        if !model_contains_water(files, &materials, model_path) {
            continue;
        }
        let (part_spans, overall) = curve_part_spans(files, &materials, model_path);
        let mut variation_spans: HashMap<u64, (f32, f32)> = HashMap::new();
        for line in unit.all("variation") {
            let mut fields = line.trim_matches('"').split('|').map(str::trim);
            let Some(variation_name) = fields.next().and_then(string_to_token) else { continue };
            let mut span = (f32::MAX, f32::MIN);
            for part_token in fields.filter_map(|field| string_to_token(field.split(':').next()?.trim())) {
                if let Some(part_span) = part_spans.get(&part_token) {
                    span = widen_span(span, *part_span);
                }
            }
            if span.0 <= span.1 {
                variation_spans.insert(variation_name, span);
            }
        }
        definitions
            .water_curves
            .insert(token, crate::world::WaterCurve { variations: variation_spans, whole: overall });
    }
}

/// 河流沿線的一個取樣站：中心位置、橫向單位向量，以及該處的橫向偏移。
type RiverStation = ([f64; 3], [f64; 2], f64);

/// 沿曲線取樣各站。直線段直接在兩端節點之間插值；彎曲段交由上層的
/// 曲線框架計算位置與橫向方向。偏移由起點值線性過渡至終點值。
fn sample_river_stations(
    start: &Node,
    end: &Node,
    length: f64,
    linear: bool,
    sub: &SubCurve,
    steps: usize,
) -> Vec<RiverStation> {
    let start_pos = start.position.map(f64::from);
    let end_pos = end.position.map(f64::from);
    let straight_across = {
        let (dx, dz) = (end_pos[0] - start_pos[0], end_pos[2] - start_pos[2]);
        let span = dx.hypot(dz).max(1e-9);
        [-dz / span, dx / span]
    };
    (0..=steps)
        .map(|index| {
            let fraction = index as f64 / steps as f64;
            let shift =
                f64::from(sub.offsets[0]) + (f64::from(sub.offsets[2]) - f64::from(sub.offsets[0])) * fraction;
            if linear {
                let pos = [0, 1, 2].map(|axis| start_pos[axis] + (end_pos[axis] - start_pos[axis]) * fraction);
                (pos, straight_across, shift)
            } else {
                let (pos, across) = frame(start, end, length, fraction, false);
                (pos, across, shift)
            }
        })
        .collect()
}

/// 取樣站橫向 `distance` 處的邊緣點，水面高度另加固定抬升。
fn river_edge_point(station: &RiverStation, distance: f64) -> [f32; 3] {
    let (pos, across, shift) = station;
    [
        (pos[0] + across[0] * (distance + shift)) as f32,
        (pos[1] + MODEL_WATER_LIFT_M) as f32,
        (pos[2] + across[1] * (distance + shift)) as f32,
    ]
}

/// 沿曲線物件鋪開的河流帶：回傳四邊形列（x、高度、z）與俯視輪廓。
pub fn river(
    a: &Node,
    b: &Node,
    length: f32,
    linear: bool,
    sub: &SubCurve,
    reach: (f32, f32),
) -> (Vec<[[f32; 3]; 4]>, Vec<[f32; 2]>) {
    let length = f64::from(length);
    let steps = ((length / RIVER_QUAD_LENGTH_M).ceil() as usize).clamp(4, 400);
    let scale = f64::from(sub.scale);
    let (near_edge, far_edge) = (f64::from(reach.0) * scale, f64::from(reach.1) * scale);
    let stations = sample_river_stations(a, b, length, linear, sub, steps);
    let quads = stations
        .windows(2)
        .map(|pair| {
            [
                river_edge_point(&pair[0], near_edge),
                river_edge_point(&pair[1], near_edge),
                river_edge_point(&pair[1], far_edge),
                river_edge_point(&pair[0], far_edge),
            ]
        })
        .collect();
    let mut outline: Vec<[f32; 2]> =
        stations.iter().map(|station| river_edge_point(station, near_edge)).map(|v| [v[0], v[2]]).collect();
    outline.extend(
        stations.iter().rev().map(|station| river_edge_point(station, far_edge)).map(|v| [v[0], v[2]]),
    );
    (quads, outline)
}

/// 三角形投影到地面後的兩倍有向面積；接近零即退化，不構成水面。
fn projected_double_area(triangle: &[[f32; 3]; 3]) -> f32 {
    let u = [triangle[1][0] - triangle[0][0], triangle[1][2] - triangle[0][2]];
    let v = [triangle[2][0] - triangle[0][0], triangle[2][2] - triangle[0][2]];
    u[0] * v[1] - u[1] * v[0]
}

/// 把三角形三個角量化到模型自身的整數格網上，成為一圈輪廓。
fn grid_ring(triangle: &[[f32; 3]; 3]) -> Ring {
    triangle
        .iter()
        .map(|corner| {
            Spot::new(
                (f64::from(corner[0]) * OWN_GRID).round() as i32,
                (f64::from(corner[2]) * OWN_GRID).round() as i32,
            )
        })
        .collect()
}

/// 模型水體的俯視形狀（模型自身座標）：輪廓與孔洞，各點帶同一水面高度。
pub fn model_water(files: &GameFiles, materials: &Materials, path: &str) -> Vec<Vec<[f32; 3]>> {
    let pieces = model_pieces(files, materials, path, None, 0);
    let mut rings: Vec<Ring> = Vec::new();
    let mut surface_height = f32::MIN;
    for piece in pieces.iter().filter(|piece| piece_is_water(piece) && !piece.part.starts_with("coll")) {
        for triangle in &piece.triangles {
            if projected_double_area(triangle).abs() < 1e-6 {
                continue;
            }
            rings.push(shapes::outward(grid_ring(triangle)));
            surface_height = surface_height.max(triangle[0][1]).max(triangle[1][1]).max(triangle[2][1]);
        }
    }
    shapes::union(&rings)
        .iter()
        .map(|ring| {
            ring.iter()
                .map(|point| [(f64::from(point.x) / OWN_GRID) as f32, surface_height, (f64::from(point.y) / OWN_GRID) as f32])
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_node(x: f32, z: f32) -> Node {
        // 面向 +x：前方為 -z 方向再右轉四分之一圈。
        let half = std::f32::consts::FRAC_PI_4;
        Node {
            uid: 0,
            position: [x, 2.0, z],
            rotation: [half.cos(), 0.0, -half.sin(), 0.0],
            forward_item: 0,
            backward_item: 0,
            flags: 0,
        }
    }

    #[test]
    fn a_river_is_its_waters_width_times_its_scale_along_its_curve() {
        let sub = SubCurve { model: 0, flags: 0, stretch: 1.0, scale: 2.0, variation: 0, look: 0, offsets: [0.0; 4] };
        let (quads, outline) = river(&make_node(0.0, 0.0), &make_node(100.0, 0.0), 100.0, false, &sub, (-5.0, 5.0));
        assert_eq!(quads.len(), 20);
        assert_eq!(outline.len(), 42);
        let (low, high) = outline.iter().fold((f32::MAX, f32::MIN), |(low, high), p| (low.min(p[1]), high.max(p[1])));
        assert!((low + 10.0).abs() < 0.01 && (high - 10.0).abs() < 0.01, "{low} {high}");
        assert!((quads[0][0][1] - 2.05).abs() < 1e-4);
    }

    #[test]
    fn a_short_straight_river_still_gets_the_minimum_number_of_quads() {
        let sub = SubCurve { model: 0, flags: 0, stretch: 1.0, scale: 1.0, variation: 0, look: 0, offsets: [0.0; 4] };
        let (quads, outline) = river(&make_node(0.0, 0.0), &make_node(10.0, 0.0), 10.0, true, &sub, (-1.0, 1.0));
        assert_eq!(quads.len(), 4);
        assert_eq!(outline.len(), 10);
        assert!((quads[0][0][2] + 1.0).abs() < 1e-4);
        assert!((quads[0][3][2] - 1.0).abs() < 1e-4);
        assert!((quads[3][1][0] - 10.0).abs() < 1e-4);
    }

    #[test]
    fn a_very_long_river_is_capped_at_the_maximum_number_of_quads() {
        let sub = SubCurve { model: 0, flags: 0, stretch: 1.0, scale: 1.0, variation: 0, look: 0, offsets: [0.0; 4] };
        let (quads, outline) =
            river(&make_node(0.0, 0.0), &make_node(10000.0, 0.0), 10000.0, true, &sub, (-1.0, 1.0));
        assert_eq!(quads.len(), 400);
        assert_eq!(outline.len(), 802);
    }

    #[test]
    fn river_offsets_slide_the_strip_sideways_from_start_to_end() {
        let sub =
            SubCurve { model: 0, flags: 0, stretch: 1.0, scale: 1.0, variation: 0, look: 0, offsets: [1.0, 0.0, 3.0, 0.0] };
        let (quads, _) = river(&make_node(0.0, 0.0), &make_node(10.0, 0.0), 10.0, true, &sub, (-1.0, 1.0));
        assert!((quads[0][0][2] - 0.0).abs() < 1e-4);
        assert!((quads[3][1][2] - 2.0).abs() < 1e-4);
        assert!((quads[3][2][2] - 4.0).abs() < 1e-4);
    }
}
