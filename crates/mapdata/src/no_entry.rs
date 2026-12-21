//! 遊戲自家地圖不顯示的道路，其入口處的禁止駛入標誌。關鍵在於遊戲隱藏的道路
//! 物件：地圖上的一座路口就是路口，不論它的各條臂通往何處。彼此相連的隱藏
//! 道路視為同一段；段上有地點的，是前往該地點的路，不設標誌。

use std::collections::{HashMap, HashSet};

use crate::geometry::{self, Point};
use crate::sector::ItemData;
use crate::surface::root;
use crate::world::{Definitions, Map, Prefabs, RoadClass};

/// 標誌沿隱藏道路離入口多遠，單位米：落在道路上，與所接的路口保持距離。
const SIGN_OFFSET: f32 = 12.0;

/// 一條道路或一座路口：其節點、遊戲是否隱藏它、它是否為一個地點。
struct StretchPiece {
    node_ids: Vec<u64>,
    off_map: bool,
    has_place: bool,
}

/// 沒有地點的隱藏路段與遊戲地圖相接的節點。`places` 是地圖上各處地點
/// 的到達節點。
fn entrance_nodes(pieces: &[StretchPiece], places: &HashSet<u64>) -> HashSet<u64> {
    // 先把隱藏路段以並查集合併，同時記錄地圖上的節點與有地點的節點。
    let mut joined: HashMap<u64, u64> = HashMap::new();
    let mut on_map: HashSet<u64> = HashSet::new();
    let mut at_place: HashSet<u64> = places.clone();
    for piece in pieces {
        if piece.off_map {
            for pair in piece.node_ids.windows(2) {
                let (a, b) = (root(&mut joined, pair[0]), root(&mut joined, pair[1]));
                joined.insert(a, b);
            }
        } else {
            on_map.extend(piece.node_ids.iter().copied());
        }
        if piece.has_place {
            at_place.extend(piece.node_ids.iter().copied());
        }
    }
    let hidden_pieces = || pieces.iter().filter(|piece| piece.off_map && !piece.node_ids.is_empty());
    // 標出整段帶有地點的隱藏路段（以其並查集根代表）。
    let mut with_place: HashSet<u64> = HashSet::new();
    for piece in hidden_pieces() {
        if piece.node_ids.iter().any(|node| at_place.contains(node)) {
            with_place.insert(root(&mut joined, piece.node_ids[0]));
        }
    }
    // 其餘隱藏路段中，落在地圖上的節點即為入口。
    let mut found = HashSet::new();
    for piece in hidden_pieces() {
        if !with_place.contains(&root(&mut joined, piece.node_ids[0])) {
            found.extend(piece.node_ids.iter().filter(|node| on_map.contains(node)));
        }
    }
    found
}

/// 由地圖物件組裝路段清單：非秘密、非鐵路的道路，以及非秘密的 prefab
/// （帶有生成點的 prefab 算作地點）。
fn collect_pieces(map: &Map, definitions: &Definitions, prefabs: &mut Prefabs) -> Vec<StretchPiece> {
    let is_rail = |look: &u64| definitions.road_looks.get(look).is_some_and(|look| look.class == RoadClass::Rail);
    let mut pieces: Vec<StretchPiece> = Vec::new();
    for item in &map.items {
        match &item.data {
            ItemData::Road { flags, look, start_node, end_node, .. } if !flags.secret && !is_rail(look) => {
                pieces.push(StretchPiece { node_ids: vec![*start_node, *end_node], off_map: flags.hidden, has_place: false });
            }
            ItemData::Prefab { flags, model, nodes, .. } if !flags.secret => {
                let has_place = prefabs.get(*model).is_some_and(|prefab| !prefab.spawn_points.is_empty());
                pieces.push(StretchPiece { node_ids: nodes.clone(), off_map: flags.hidden, has_place });
            }
            _ => {}
        }
    }
    pieces
}

/// `map` 的禁止駛入標誌所在位置：在每條隱藏道路的入口處；隱藏路口與遊戲地圖
/// 相接之處，則在路口的端點。按地圖次序排列，令匯出結果可重現。
pub fn signs(map: &Map, definitions: &Definitions, prefabs: &mut Prefabs, places: &HashSet<u64>) -> Vec<Point> {
    let is_rail = |look: &u64| definitions.road_looks.get(look).is_some_and(|look| look.class == RoadClass::Rail);
    let pieces = collect_pieces(map, definitions, prefabs);
    let entrance_set = entrance_nodes(&pieces, places);
    let mut signs = Vec::new();
    let mut signed: HashSet<u64> = HashSet::new();
    for item in &map.items {
        let ItemData::Road { flags, look, start_node, end_node, .. } = &item.data else { continue };
        if !flags.hidden || flags.secret || is_rail(look) {
            continue;
        }
        let invisible = definitions.road_looks.get(look).is_some_and(|look| look.invisible);
        let (Some(start), Some(end)) = (map.nodes.get(start_node), map.nodes.get(end_node)) else { continue };
        for (node, backwards) in [(start_node, false), (end_node, true)] {
            if entrance_set.contains(node) {
                signed.insert(*node);
                if invisible {
                    continue;
                }
                let mut line = geometry::road_curve(start, end);
                if backwards {
                    line.reverse();
                }
                signs.push(point_along(&line, SIGN_OFFSET));
            }
        }
    }
    // 入口不在任何隱藏道路上（例如隱藏路口的端點）：標誌就放在該節點。
    for node in entrance_set.difference(&signed) {
        if let Some(node) = map.nodes.get(node) {
            signs.push([node.position[0], node.position[2]]);
        }
    }
    signs.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    signs
}

/// 沿折線走 `distance` 後的點；折線較短時取其終點。
fn point_along(line: &[Point], distance: f32) -> Point {
    let mut left = distance;
    for pair in line.windows(2) {
        let segment = (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]);
        if segment >= left && segment > 0.0 {
            let t = left / segment;
            return [pair[0][0] + (pair[1][0] - pair[0][0]) * t, pair[0][1] + (pair[1][1] - pair[0][1]) * t];
        }
        left -= segment;
    }
    line.last().copied().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible_piece(nodes: &[u64]) -> StretchPiece {
        StretchPiece { node_ids: nodes.to_vec(), off_map: false, has_place: false }
    }

    fn hidden_piece(nodes: &[u64]) -> StretchPiece {
        StretchPiece { node_ids: nodes.to_vec(), off_map: true, has_place: false }
    }

    #[test]
    fn a_hidden_street_has_its_entrance_where_it_joins_the_map() {
        // 1 — 2 — 3 在地圖上；2 — 4 — 5 隱藏。
        let pieces = [visible_piece(&[1, 2]), visible_piece(&[2, 3]), hidden_piece(&[2, 4]), hidden_piece(&[4, 5])];
        assert_eq!(entrance_nodes(&pieces, &HashSet::new()), HashSet::from([2]));
    }

    #[test]
    fn a_junction_on_the_map_with_no_hidden_road_has_no_entrance() {
        let pieces = [visible_piece(&[1, 2]), visible_piece(&[2, 3, 4]), visible_piece(&[4, 5])];
        assert!(entrance_nodes(&pieces, &HashSet::new()).is_empty());
    }

    #[test]
    fn a_stretch_with_a_place_on_it_or_at_its_end_has_none() {
        // 地點在節點 5 到達。
        let pieces = [visible_piece(&[1, 2]), hidden_piece(&[2, 4]), hidden_piece(&[4, 5])];
        assert!(entrance_nodes(&pieces, &HashSet::from([5])).is_empty());
        // 地圖上的一座車廠，其後門開在該路段上。
        let depot = StretchPiece { node_ids: vec![1, 5], off_map: false, has_place: true };
        assert!(entrance_nodes(&[depot, hidden_piece(&[5, 6])], &HashSet::new()).is_empty());
    }

    #[test]
    fn a_sign_stands_on_the_road_not_past_it() {
        assert_eq!(point_along(&[[0.0, 0.0], [5.0, 0.0], [5.0, 20.0]], 12.0), [5.0, 7.0]);
        assert_eq!(point_along(&[[0.0, 0.0], [5.0, 0.0]], 12.0), [5.0, 0.0]);
    }

    #[test]
    fn degenerate_lines_and_no_pieces_have_no_entrance() {
        assert_eq!(point_along(&[], 12.0), [0.0, 0.0]);
        assert_eq!(point_along(&[[3.0, 4.0]], 12.0), [3.0, 4.0]);
        assert_eq!(point_along(&[[0.0, 0.0], [0.0, 0.0], [10.0, 0.0]], 5.0), [5.0, 0.0]);
        assert!(entrance_nodes(&[], &HashSet::new()).is_empty());
        assert!(entrance_nodes(&[hidden_piece(&[])], &HashSet::new()).is_empty());
    }
}
