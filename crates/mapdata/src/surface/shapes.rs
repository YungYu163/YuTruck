//! 平面輪廓的整數格運算。
//!
//! 所有外框先落到整數格點再做聯集、交集與差集，貼合的邊界因此能真正重合，
//! 不會因浮點誤差留下髮絲縫。外框與洞以繞行方向區分：外框同一方向，洞相反。
//! 折線抽稀亦放在這裡，道路邊線與環狀輪廓共用同一套取捨準則。

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay::{Overlay, ShapeType};
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::i_float::int::point::IntPoint;

/// 格點座標，輪廓運算的最小單位。
pub type Spot = IntPoint<i32>;
/// 一條閉合輪廓；外框與洞靠繞行方向分辨。
pub type Ring = Vec<Spot>;

/// 圓端近似所用的多邊形邊數。
const CIRCLE_SIDES: usize = 12;

/// 環的有號面積兩倍；正負即繞行方向，零代表退化。
pub fn twice_area(ring: &[Spot]) -> i64 {
    let mut total = 0i64;
    for index in 0..ring.len() {
        let here = ring[index];
        let next = ring[(index + 1) % ring.len()];
        total += i64::from(here.x) * i64::from(next.y) - i64::from(next.x) * i64::from(here.y);
    }
    total
}

/// 把環轉到外框的繞行方向，令重疊輪廓相加而非互相抵銷。
pub fn outward(mut ring: Ring) -> Ring {
    if twice_area(&ring) < 0 {
        ring.reverse();
    }
    ring
}

/// 兩組輪廓的疊加運算核心：主體先入、裁剪組後入，保留分組結果。
fn overlay_grouped(subject: &[Ring], clip: &[Ring], rule: OverlayRule) -> Vec<Vec<Ring>> {
    let vertex_total: usize = subject.iter().chain(clip).map(Vec::len).sum();
    if vertex_total == 0 {
        return Vec::new();
    }
    let mut engine = Overlay::<i32>::new(vertex_total);
    for contour in subject {
        engine.add_contour(contour, ShapeType::Subject);
    }
    for contour in clip {
        engine.add_contour(contour, ShapeType::Clip);
    }
    engine.overlay(rule, FillRule::NonZero)
}

/// 同上，但把各組攤平成一串輪廓。
fn overlay_flat(subject: &[Ring], clip: &[Ring], rule: OverlayRule) -> Vec<Ring> {
    overlay_grouped(subject, clip, rule).into_iter().flatten().collect()
}

/// 一組輪廓合併後覆蓋的範圍，外框與洞一併回傳。
pub fn union(rings: &[Ring]) -> Vec<Ring> {
    overlay_flat(rings, &[], OverlayRule::Subject)
}

/// 兩組輪廓重疊的部分，攤平回傳。
pub fn intersect(rings: &[Ring], cut: &[Ring]) -> Vec<Ring> {
    overlay_flat(rings, cut, OverlayRule::Intersect)
}

/// 兩組輪廓重疊的部分，逐組保留外框與其洞。
pub fn intersect_shapes(rings: &[Ring], cut: &[Ring]) -> Vec<Vec<Ring>> {
    overlay_grouped(rings, cut, OverlayRule::Intersect)
}

/// 從一組輪廓扣掉另一組覆蓋的範圍；裁剪組為空時原樣交回。
pub fn difference(rings: &[Ring], cut: &[Ring]) -> Vec<Ring> {
    if cut.is_empty() {
        return rings.to_vec();
    }
    overlay_flat(rings, cut, OverlayRule::Difference)
}

/// 把一組輪廓整理成分組形狀：每組一條外框加其內的洞。
pub fn shapes(rings: &[Ring]) -> Vec<Vec<Ring>> {
    overlay_grouped(rings, &[], OverlayRule::Subject)
}

/// 以兩角點作矩形外框，繞行方向與一般外框一致。
pub fn rectangle(x0: i32, y0: i32, x1: i32, y1: i32) -> Ring {
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].into_iter().map(|(x, y)| Spot::new(x, y)).collect()
}

/// 點到線段的最短距離；投影超出端點時夾回端點，退化線段按點計。
fn point_segment_gap(point: [f64; 2], start: [f64; 2], finish: [f64; 2]) -> f64 {
    let (dx, dy) = (finish[0] - start[0], finish[1] - start[1]);
    let squared = dx * dx + dy * dy;
    let along = if squared > 0.0 {
        (((point[0] - start[0]) * dx + (point[1] - start[1]) * dy) / squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (point[0] - start[0] - along * dx).hypot(point[1] - start[1] - along * dy)
}

/// 折線抽稀（Douglas-Peucker）：偏離鄰居連線超過容差的點才保留，兩端必留。
pub fn thin_line<T: Copy>(points: &[T], at: impl Fn(&T) -> [f64; 2], tolerance: f64) -> Vec<T> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut kept = vec![false; points.len()];
    kept[0] = true;
    kept[points.len() - 1] = true;
    // 待查區間以堆疊處理；推入次序與原先一致，取捨結果不受影響。
    let mut pending = vec![(0, points.len() - 1)];
    while let Some((lo, hi)) = pending.pop() {
        let (anchor_a, anchor_b) = (at(&points[lo]), at(&points[hi]));
        let (mut farthest, mut farthest_at) = (0.0, 0);
        for (index, point) in points.iter().enumerate().take(hi).skip(lo + 1) {
            let gap = point_segment_gap(at(point), anchor_a, anchor_b);
            if gap > farthest {
                (farthest, farthest_at) = (gap, index);
            }
        }
        if farthest > tolerance {
            kept[farthest_at] = true;
            pending.push((lo, farthest_at));
            pending.push((farthest_at, hi));
        }
    }
    points.iter().zip(kept).filter_map(|(point, keep)| keep.then_some(*point)).collect()
}

/// 環狀輪廓抽稀：先在相距最遠的兩點切開成兩條開折線分別處理；
/// 剩餘點太少或面積歸零時視為無效，回傳空。
pub fn thin_ring(ring: &[Spot], tolerance: f64) -> Option<Ring> {
    if ring.len() < 3 {
        return None;
    }
    let coords = |p: &Spot| [f64::from(p.x), f64::from(p.y)];
    let opposite = (1..ring.len())
        .max_by_key(|&i| {
            let (dx, dy) = (i64::from(ring[i].x - ring[0].x), i64::from(ring[i].y - ring[0].y));
            dx * dx + dy * dy
        })
        .unwrap_or(1);
    let head_half: Vec<Spot> = ring[..=opposite].to_vec();
    let mut tail_half: Vec<Spot> = ring[opposite..].to_vec();
    tail_half.push(ring[0]);
    let mut merged = thin_line(&head_half, coords, tolerance);
    merged.pop();
    let mut remainder = thin_line(&tail_half, coords, tolerance);
    remainder.pop();
    merged.extend(remainder);
    (merged.len() >= 3 && twice_area(&merged) != 0).then_some(merged)
}

/// 把世界座標按比例落格，四捨五入到最近格點。
fn to_grid(x: f64, z: f64, scale: f64) -> Spot {
    Spot::new((x * scale).round() as i32, (z * scale).round() as i32)
}

/// 一條線段兩側各擴 `reach` 的矩形帶；太短的線段不產生形狀。
fn segment_band(a: [f64; 2], b: [f64; 2], reach: f64, scale: f64) -> Option<Ring> {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let length = dx.hypot(dz);
    if length < 1e-6 {
        return None;
    }
    let (nx, nz) = (-dz / length * reach, dx / length * reach);
    Some(outward(vec![
        to_grid(a[0] + nx, a[1] + nz, scale),
        to_grid(b[0] + nx, b[1] + nz, scale),
        to_grid(b[0] - nx, b[1] - nz, scale),
        to_grid(a[0] - nx, a[1] - nz, scale),
    ]))
}

/// 圍繞一點的正多邊形，作線端與轉折處的圓端。
fn disc_around(centre: [f64; 2], reach: f64, scale: f64) -> Ring {
    let outline: Ring = (0..CIRCLE_SIDES)
        .map(|k| {
            let turn = k as f64 / CIRCLE_SIDES as f64 * std::f64::consts::TAU;
            to_grid(centre[0] + reach * turn.cos(), centre[1] + reach * turn.sin(), scale)
        })
        .collect();
    outward(outline)
}

/// 線群周圍 `reach` 範圍內的面積，以每米 `scale` 格的解析度落格後合併。
pub fn around_lines(lines: &[Vec<[f64; 2]>], reach: f64, scale: f64) -> Vec<Ring> {
    let mut fragments = Vec::new();
    for line in lines {
        for pair in line.windows(2) {
            if let Some(band) = segment_band(pair[0], pair[1], reach, scale) {
                fragments.push(band);
            }
        }
        for point in line {
            fragments.push(disc_around(*point, reach, scale));
        }
    }
    union(&fragments)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: i32, y: i32, size: i32) -> Ring {
        rectangle(x, y, x + size, y + size)
    }

    fn area(rings: &[Ring]) -> i64 {
        rings.iter().map(|ring| twice_area(ring)).sum::<i64>() / 2
    }

    #[test]
    fn overlapping_outlines_add_up_whichever_way_they_turn() {
        let mut back = square(5, 0, 10);
        back.reverse();
        let joined = union(&[outward(square(0, 0, 10)), outward(back)]);
        assert_eq!(joined.len(), 1);
        assert_eq!(area(&joined), 150);
    }

    #[test]
    fn a_hole_stays_a_hole() {
        let frame = difference(&[square(0, 0, 10)], &[square(3, 3, 4)]);
        assert_eq!(area(&frame), 84);
        // 再與旁邊一塊合併，洞仍然存在。
        assert_eq!(area(&union(&[frame.clone(), vec![square(20, 0, 2)]].concat())), 88);
        assert_eq!(area(&intersect(&frame, &[square(0, 0, 5)])), 25 - 4);
    }

    #[test]
    fn thins_a_ring_and_keeps_its_corners() {
        let mut ring = Vec::new();
        for x in 0..10 {
            ring.push(Spot::new(x, 0));
        }
        ring.extend([Spot::new(10, 0), Spot::new(10, 10), Spot::new(0, 10)]);
        assert_eq!(thin_ring(&ring, 0.1).unwrap().len(), 4);
    }

    #[test]
    fn what_a_line_reaches_is_its_width_and_its_round_ends() {
        let around = around_lines(&[vec![[0.0, 0.0], [10.0, 0.0]]], 1.0, 16.0);
        let square_metres = area(&around) as f64 / (16.0 * 16.0);
        // 帶狀部分 20 平方米，加半徑 1 米的十二邊形圓端。
        assert!((square_metres - 23.0).abs() < 0.1, "{square_metres}");
    }

    #[test]
    fn empty_inputs_stay_empty() {
        assert!(union(&[]).is_empty());
        assert!(intersect(&[], &[square(0, 0, 4)]).is_empty());
        assert!(intersect_shapes(&[square(0, 0, 4)], &[]).is_empty());
        assert!(shapes(&[]).is_empty());
        assert_eq!(difference(&[square(0, 0, 4)], &[]), vec![square(0, 0, 4)]);
    }

    #[test]
    fn degenerate_rings_have_no_area_and_do_not_thin() {
        assert_eq!(twice_area(&[]), 0);
        assert_eq!(twice_area(&[Spot::new(3, 3)]), 0);
        assert!(thin_ring(&[Spot::new(0, 0), Spot::new(4, 0)], 0.1).is_none());
        // 共線三點抽稀後面積歸零，視為無效。
        assert!(thin_ring(&[Spot::new(0, 0), Spot::new(4, 0), Spot::new(8, 0)], 0.1).is_none());
    }

    #[test]
    fn thin_line_keeps_ends_and_drops_collinear_points() {
        let line: Vec<[f64; 2]> = (0..=4).map(|i| [f64::from(i), 0.0]).collect();
        assert_eq!(thin_line(&line, |p| *p, 0.01), vec![[0.0, 0.0], [4.0, 0.0]]);
        let short: Vec<[f64; 2]> = vec![[0.0, 0.0], [1.0, 1.0]];
        assert_eq!(thin_line(&short, |p| *p, 0.01), short);
    }

    #[test]
    fn grouped_results_keep_holes_with_their_outline() {
        let grouped = shapes(&difference(&[square(0, 0, 10)], &[square(3, 3, 4)]));
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped[0].len(), 2);
        let cut = intersect_shapes(&[square(0, 0, 10)], &[square(5, 0, 10)]);
        assert_eq!(cut.len(), 1);
        assert_eq!(area(&cut[0]), 50);
    }
}
