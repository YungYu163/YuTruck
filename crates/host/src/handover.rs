//! 把玩家選定的路線交給遊戲的 GPS（我們規劃、遊戲駕駛）。
//!
//! 做法：先只給遊戲目的地，讀回它自己規劃的路線（route.rs），再與選定路線比對。
//! 比對只看「道路片段」上的節點——選定路線行經路口、邊境或收費站的隱形車道時，
//! 讓遊戲自己選車道，因為它才知道貨車該走哪條（owner 2026-10-22：我們的路線曾
//! 穿過邊境旁的圍欄場地）。遊戲若改走別的路，就在它避開的那段選定路線中間放一個
//! 中途點把它拉回來，中途點只准落在道路片段上（owner 2026-10-22），然後讓遊戲
//! 重新規劃，如此重複，上限為遊戲容許的中途點數目。遊戲跟隨後，再逐個試著拿掉
//! 中途點，只留下真正必要的最少數目（owner 2026-10-21）。若始終拉不回來，
//! 就保留遊戲自己的路線，並通知頁面。

use std::collections::HashSet;

/// 為拉住遊戲最多放的中途點數目：即遊戲容許的上限，連目的地共十個（owner 2026-10-21）。
pub const MOST_VIAS: usize = yestplay_shared::MAX_VIAS;
/// 被避開的路段內沒有可用道路片段時，向路段之後最多再找多少個節點放中途點。
const FALLBACK_LOOKAHEAD_NODES: usize = 12;

/// 路線節點是否只落在道路片段上（`yestplay_mapdata::routing::Graph::road_piece`：
/// 進出它的每條路都是玩家看得見的道路）。只有這類節點可放中途點，
/// 也只有這類節點參與與遊戲路線的比對；其餘（路口邊緣或內部、隱形道路）一律 `No`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    Road,
    No,
}

/// 讀完遊戲路線後下一步做甚麼。`Hold`、`TryWithout`、`PutBack` 都要把
/// [`Handover::handed`] 再交給遊戲一次：分別是加了一個中途點（在選定路線的
/// `via` 處，遊戲在 `parts` 處離開選定路線）、拿掉一個試試遊戲還跟不跟、
/// 或試出必要後原樣放回。`Follows` 與 `GivesUp` 是終局。
#[derive(Debug, PartialEq)]
pub enum Step {
    Follows,
    Hold { parts: usize, via: usize },
    TryWithout(u64),
    PutBack,
    GivesUp,
}

/// 交接進行到哪個階段：正逐個加中途點拉住遊戲（`already_pruned` 表示已修剪過、
/// 不再拿掉任何一個）；或正逐個試拿掉中途點（`testing_out` 是現在試拿掉的那個，
/// `confirmed_needed` 是已證實拿掉便跟不上的，`awaiting_trial` 是尚未試的，
/// 按路線次序）；或正把拉得住的那組放回去。
#[derive(Debug)]
enum Stage {
    Anchoring { already_pruned: bool },
    Trimming { testing_out: u64, confirmed_needed: Vec<u64>, awaiting_trial: Vec<u64> },
    Restoring,
}

/// 一條正交給遊戲 GPS 的路線：選定路線（地圖節點次序、每個節點能否放中途點、
/// 沿路線的累積距離，米），以及上次交給遊戲的中途點。
#[derive(Debug)]
pub struct Handover {
    chosen_nodes: Vec<u64>,
    node_kinds: Vec<Hold>,
    distance_along_m: Vec<f32>,
    issued_vias: Vec<u64>,
    stage: Stage,
}

impl Handover {
    /// 以選定路線建立交接：地圖節點按次序、每個節點能否放中途點、每個節點的位置
    /// （[x, z]，米）。起初不給遊戲任何中途點。
    pub fn new(picked: Vec<u64>, holds: Vec<Hold>, positions: &[[f32; 2]]) -> Self {
        let distance_along_m = if positions.len() == picked.len() {
            cumulative_distances(positions)
        } else {
            // 位置未知：每個節點當作相隔一步。
            (0..picked.len()).map(|index| index as f32).collect()
        };
        Self {
            chosen_nodes: picked,
            node_kinds: holds,
            distance_along_m,
            issued_vias: Vec::new(),
            stage: Stage::Anchoring { already_pruned: false },
        }
    }

    /// 選定路線的節點次序。
    pub fn picked(&self) -> &[u64] {
        &self.chosen_nodes
    }

    /// 要交給遊戲（亦即上次已交給它）的中途點，按路線到達次序排列。
    pub fn handed(&self) -> &[u64] {
        &self.issued_vias
    }

    /// 讀遊戲在收到上次中途點後規劃的路線（`game`：地圖節點次序，路口內部的點為 0），
    /// 決定下一步。
    pub fn read(&mut self, game: &[u64]) -> Step {
        let game_follows = self.first_divergence(game).is_none();
        // 先把階段取出來處理，預設落點是「已修剪的拉住階段」；各分支按需要再改寫。
        match std::mem::replace(&mut self.stage, Stage::Anchoring { already_pruned: true }) {
            Stage::Anchoring { already_pruned } if game_follows => {
                if already_pruned || self.issued_vias.len() < 2 {
                    // 只剩一個中途點時它必然必要：沒有它時遊戲走自己的路（第一輪已證明）。
                    Step::Follows
                } else {
                    let mut awaiting_trial = self.issued_vias.clone();
                    let testing_out = awaiting_trial.remove(0);
                    self.trial_without(testing_out, Vec::new(), awaiting_trial)
                }
            }
            Stage::Anchoring { already_pruned } => {
                self.stage = Stage::Anchoring { already_pruned };
                self.anchor_once(game)
            }
            Stage::Trimming { testing_out, mut confirmed_needed, mut awaiting_trial } => {
                // 拿掉 testing_out 後遊戲離開選定路線：它必要。
                if !game_follows {
                    confirmed_needed.push(testing_out);
                }
                if awaiting_trial.is_empty() {
                    if game_follows {
                        Step::Follows
                    } else {
                        self.issued_vias = self.sort_by_route(confirmed_needed);
                        self.stage = Stage::Restoring;
                        Step::PutBack
                    }
                } else if confirmed_needed.is_empty() && awaiting_trial.len() == 1 {
                    // 只剩最後一個、其餘全拿掉了：它必要（全無中途點時遊戲走自己的路，
                    // 第一輪已證明）。遊戲現在只帶著它而且跟隨。
                    Step::Follows
                } else {
                    let next_trial = awaiting_trial.remove(0);
                    self.trial_without(next_trial, confirmed_needed, awaiting_trial)
                }
            }
            // 已把拉得住的那組放回去：遊戲重新跟隨，或要重新拉住。
            Stage::Restoring if game_follows => Step::Follows,
            Stage::Restoring => self.anchor_once(game),
        }
    }

    /// 把中途點改成「已證實必要的加尚未試的」（即拿掉 `testing_out`）交給遊戲，
    /// 下一輪讀它還跟不跟。
    fn trial_without(&mut self, testing_out: u64, confirmed_needed: Vec<u64>, awaiting_trial: Vec<u64>) -> Step {
        self.issued_vias =
            self.sort_by_route(confirmed_needed.iter().chain(&awaiting_trial).copied().collect());
        self.stage = Stage::Trimming { testing_out, confirmed_needed, awaiting_trial };
        Step::TryWithout(testing_out)
    }

    /// 遊戲離開選定路線時多放一個中途點拉住它；放不了（已達上限或無處可放）就放棄。
    fn anchor_once(&mut self, game: &[u64]) -> Step {
        let Some(parts) = self.first_divergence(game) else { return Step::Follows };
        if self.issued_vias.len() >= MOST_VIAS {
            return Step::GivesUp;
        }
        let Some(via) = self.anchor_position(parts, game) else { return Step::GivesUp };
        let mut with_extra = self.issued_vias.clone();
        with_extra.push(self.chosen_nodes[via]);
        self.issued_vias = self.sort_by_route(with_extra);
        Step::Hold { parts, via }
    }

    /// 遊戲路線（`game`：地圖節點次序，路口內部的點為 0）首次離開選定路線之處：
    /// 選定路線中第一個遊戲沒有經過的道路片段節點的索引（起點除外，貨車可能已駛過）；
    /// 全部經過時回 `None`。
    fn first_divergence(&self, game: &[u64]) -> Option<usize> {
        let visited = game_node_set(game);
        (1..self.chosen_nodes.len())
            .find(|&index| self.is_road_node(index) && !visited.contains(&self.chosen_nodes[index]))
    }

    /// 選定路線在 `index` 的節點是否只落在道路片段上（超出種類表長度視為否）。
    fn is_road_node(&self, index: usize) -> bool {
        self.node_kinds.get(index) == Some(&Hold::Road)
    }

    /// 遊戲在 `parts` 處離開選定路線時，中途點放哪裏拉得住它：在它避開的路段內
    /// （由 `parts` 到它重回選定路線之處）盡量靠近路段中點，令遊戲要走完整段才到達。
    /// 只准落在道路片段上（owner 2026-10-22），永不放在目的地：路段內有就放路段內，
    /// 否則放路段之後附近第一個；再沒有就回 `None`，讓遊戲走自己的路。
    fn anchor_position(&self, parts: usize, game: &[u64]) -> Option<usize> {
        let visited = game_node_set(game);
        let destination = self.chosen_nodes.len().saturating_sub(1);
        let rejoins_at = (parts + 1..destination)
            .find(|&index| visited.contains(&self.chosen_nodes[index]))
            .unwrap_or(destination);
        let segment_midpoint_m = (self.distance_along_m[parts] + self.distance_along_m[rejoins_at]) / 2.0;
        let available = |index: &usize| self.is_road_node(*index) && !self.issued_vias.contains(&self.chosen_nodes[*index]);
        (parts..rejoins_at.min(destination))
            .filter(available)
            .min_by(|&a, &b| {
                (self.distance_along_m[a] - segment_midpoint_m)
                    .abs()
                    .total_cmp(&(self.distance_along_m[b] - segment_midpoint_m).abs())
            })
            .or_else(|| (rejoins_at..destination).take(FALLBACK_LOOKAHEAD_NODES).find(available))
    }

    /// 把中途點按選定路線到達的次序排列；不在路線上的排到最後。
    fn sort_by_route(&self, mut vias: Vec<u64>) -> Vec<u64> {
        vias.sort_by_key(|via| self.chosen_nodes.iter().position(|node| node == via).unwrap_or(usize::MAX));
        vias
    }
}

/// 每個位置沿路線的累積距離（米）：逐段把與前一點的直線距離加上去，起點為 0。
fn cumulative_distances(positions: &[[f32; 2]]) -> Vec<f32> {
    let mut travelled_m = 0.0;
    let mut distances = Vec::with_capacity(positions.len());
    for (index, here) in positions.iter().enumerate() {
        if let Some(previous) = index.checked_sub(1).map(|before| positions[before]) {
            travelled_m += (here[0] - previous[0]).hypot(here[1] - previous[1]);
        }
        distances.push(travelled_m);
    }
    distances
}

/// 遊戲路線經過的節點集合（0 是路口內部的點，不算節點）。
fn game_node_set(game: &[u64]) -> HashSet<u64> {
    game.iter().copied().filter(|&node| node != 0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一條 `count` 個節點（1、2、3……）的選定路線，全部在道路片段上，相鄰相隔 100 米。
    fn straight_route(count: u64) -> Handover {
        let nodes: Vec<u64> = (1..=count).collect();
        let positions: Vec<[f32; 2]> = (0..count).map(|index| [index as f32 * 100.0, 0.0]).collect();
        Handover::new(nodes, vec![Hold::Road; count as usize], &positions)
    }

    /// 遊戲沿選定路線走、但繞開 `avoids` 裏節點時的路線：每段繞開的連續節點
    /// 以遊戲自己的一個節點（100 加該段首節點）代替，模擬另一條路。
    fn simulated_game_route(chosen: &[u64], avoids: &[u64]) -> Vec<u64> {
        let mut game = Vec::new();
        for &node in chosen {
            if !avoids.contains(&node) {
                game.push(node);
            } else if game.last().is_none_or(|&last| last < 100) {
                game.push(100 + node);
            }
        }
        game
    }

    /// 把一次交接跑到底：遊戲避開哪些節點由 `avoids` 按已交的中途點與已規劃次數決定。
    /// 回傳走過的每一步。
    fn drive_to_completion(handover: &mut Handover, avoids: impl Fn(&[u64], usize) -> Vec<u64>) -> Vec<Step> {
        let mut steps = Vec::new();
        loop {
            let game = simulated_game_route(handover.picked(), &avoids(handover.handed(), steps.len()));
            let step = handover.read(&game);
            let finished = matches!(step, Step::Follows | Step::GivesUp);
            steps.push(step);
            if finished || steps.len() > 40 {
                return steps;
            }
        }
    }

    /// 遊戲避開 `stretches` 中每個沒有中途點壓住的路段。
    fn unheld_stretches(stretches: &[&[u64]], handed: &[u64]) -> Vec<u64> {
        stretches
            .iter()
            .filter(|stretch| !stretch_is_held(stretch, handed))
            .flat_map(|stretch| stretch.iter().copied())
            .collect()
    }

    fn stretch_is_held(stretch: &[u64], handed: &[u64]) -> bool {
        stretch.iter().any(|node| handed.contains(node))
    }

    const FIRST_STRETCH: &[u64] = &[3, 4, 5];
    const SECOND_STRETCH: &[u64] = &[8, 9, 10];
    const THIRD_STRETCH: &[u64] = &[13, 14, 15];

    #[test]
    fn a_game_route_that_passes_every_node_follows() {
        // 路口內部的點（0）與貨車已駛過起點都無礙。
        assert_eq!(straight_route(6).read(&[2, 0, 3, 4, 0, 5, 6]), Step::Follows);
    }

    #[test]
    fn a_waypoint_goes_in_the_middle_of_the_stretch_the_game_avoids() {
        // 遊戲走 1 → 2 → 9 → 7 → 8：避開 3 至 6（200–500 米），在 7（600 米）重回；
        // 中途點放在中點 5（400 米）。
        let mut handover = straight_route(8);
        assert_eq!(handover.read(&[1, 2, 9, 7, 8]), Step::Hold { parts: 2, via: 4 });
        assert_eq!(handover.handed(), [5]);
        // 一直避到目的地：路段在目的地之前結束。
        let mut handover = straight_route(5);
        assert_eq!(handover.read(&[1, 2, 9, 5]), Step::Hold { parts: 2, via: 3 });
        assert_eq!(handover.handed(), [4]);
    }

    #[test]
    fn the_middle_is_by_distance_not_by_nodes() {
        // 被避開的路段 2 至 5（100 米、200 米、1.1 公里、1.2 公里；在 6、即 1.3 公里重回）：
        // 中點（700 米）最接近 4。
        let positions = [[0.0, 0.0], [100.0, 0.0], [200.0, 0.0], [1100.0, 0.0], [1200.0, 0.0], [1300.0, 0.0]];
        let mut handover = Handover::new((1..=6).collect(), vec![Hold::Road; 6], &positions);
        assert_eq!(handover.read(&[1, 9, 6]), Step::Hold { parts: 1, via: 3 });
    }

    #[test]
    fn a_waypoint_goes_only_on_a_road_piece() {
        use Hold::{No, Road};
        let positions: Vec<[f32; 2]> = (0..8).map(|index| [index as f32 * 100.0, 0.0]).collect();
        // 遊戲避開 3 至 6、在 7 重回：路段內只有 4 是道路片段（3、5、6 是路口邊緣與內部），
        // 中途點放 4，雖然 5 更接近中點。
        let kinds = [Road, Road, No, Road, No, No, Road];
        let mut handover = Handover::new((1..=7).collect(), kinds.to_vec(), &positions[..7]);
        assert_eq!(handover.read(&[1, 2, 9, 7]), Step::Hold { parts: 3, via: 3 });
        assert_eq!(handover.handed(), [4]);
        // 路段內的道路片段已交了中途點仍被避開（遊戲到達中途點卻不經過它）：
        // 改放路段之後下一個道路片段，絕不放其他位置。
        let kinds = [Road, Road, No, Road, No, No, Road, Road];
        let mut handover = Handover::new((1..=8).collect(), kinds.to_vec(), &positions);
        handover.issued_vias = vec![4];
        assert_eq!(handover.read(&[1, 2, 9, 7, 8]), Step::Hold { parts: 3, via: 6 });
        assert_eq!(handover.handed(), [4, 7]);
        // 附近沒有可用位置：遊戲走自己的路，甚麼都不交。
        let kinds = [Road, Road, No, Road, No, No, No];
        let mut handover = Handover::new((1..=7).collect(), kinds.to_vec(), &positions[..7]);
        handover.issued_vias = vec![4];
        assert_eq!(handover.read(&[1, 2, 9, 7]), Step::GivesUp);
    }

    #[test]
    fn the_games_own_lane_where_the_route_runs_on_no_road_piece_is_followed() {
        use Hold::{No, Road};
        // 邊境（owner 2026-10-22）：選定路線走 2 → 3…6（隱形車道、非道路片段）→ 7；
        // 遊戲在那裏走自己的車道 20、21、22，兩邊道路相同。
        let positions: Vec<[f32; 2]> = (0..8).map(|index| [index as f32 * 100.0, 0.0]).collect();
        let kinds = [Road, Road, No, No, No, No, Road, Road];
        let mut handover = Handover::new((1..=8).collect(), kinds.to_vec(), &positions);
        assert_eq!(handover.read(&[1, 2, 20, 21, 0, 22, 7, 8]), Step::Follows);
        assert!(handover.handed().is_empty());
        // 路口內改走另一邊（只避開其內部）：同樣算跟隨。
        let kinds = [Road, Road, No, Road, Road];
        let mut handover = Handover::new((1..=5).collect(), kinds.to_vec(), &positions[..5]);
        assert_eq!(handover.read(&[1, 2, 0, 4, 5]), Step::Follows);
    }

    #[test]
    fn one_waypoint_that_holds_the_game_is_kept_without_trying() {
        let mut handover = straight_route(10);
        let steps = drive_to_completion(&mut handover, |handed, _| unheld_stretches(&[&[4, 5, 6]], handed));
        assert_eq!(steps, [Step::Hold { parts: 3, via: 4 }, Step::Follows]);
        assert_eq!(handover.handed(), [5]);
    }

    #[test]
    fn a_waypoint_tried_out_and_needed_is_put_back() {
        // 兩段路各需一個中途點：逐個試拿掉，最後一個也要試（另一個或能獨力拉住），
        // 試完放回去。
        let mut handover = straight_route(12);
        let steps = drive_to_completion(&mut handover, |handed, _| {
            unheld_stretches(&[FIRST_STRETCH, SECOND_STRETCH], handed)
        });
        assert_eq!(
            steps,
            [
                Step::Hold { parts: 2, via: 3 },
                Step::Hold { parts: 7, via: 8 },
                Step::TryWithout(4),
                Step::TryWithout(9),
                Step::PutBack,
                Step::Follows,
            ]
        );
        assert_eq!(handover.handed(), [4, 9]);
    }

    #[test]
    fn a_later_waypoint_can_make_an_earlier_one_unneeded() {
        // 遊戲避開第一段，除非第一段或第三段有中途點（去第三段中途點的路經過第一段）；
        // 第三段除非有中途點：先壓 4、再壓 14，之後沒有 4 也跟隨。
        let mut handover = straight_route(20);
        let steps = drive_to_completion(&mut handover, |handed, _| {
            let mut avoids = unheld_stretches(&[THIRD_STRETCH], handed);
            if !stretch_is_held(FIRST_STRETCH, handed) && !stretch_is_held(THIRD_STRETCH, handed) {
                avoids.extend(FIRST_STRETCH);
            }
            avoids
        });
        assert_eq!(
            steps,
            [Step::Hold { parts: 2, via: 3 }, Step::Hold { parts: 12, via: 13 }, Step::TryWithout(4), Step::Follows]
        );
        assert_eq!(handover.handed(), [14]);
    }

    #[test]
    fn a_waypoint_not_needed_is_taken_out_and_the_needed_ones_stay() {
        // 遊戲避開第一段，除非有中途點；第二段只在首兩次規劃避開：
        // 試拿 4（必要）、再試拿 9（不必要）。
        let mut handover = straight_route(12);
        let steps = drive_to_completion(&mut handover, |handed, plans| {
            let mut avoids = unheld_stretches(&[FIRST_STRETCH], handed);
            if plans < 2 && !stretch_is_held(SECOND_STRETCH, handed) {
                avoids.extend(SECOND_STRETCH);
            }
            avoids
        });
        assert_eq!(
            steps,
            [
                Step::Hold { parts: 2, via: 3 },
                Step::Hold { parts: 7, via: 8 },
                Step::TryWithout(4),
                Step::TryWithout(9),
                Step::Follows,
            ]
        );
        assert_eq!(handover.handed(), [4]);
    }

    #[test]
    fn gives_up_after_the_most_waypoints() {
        // 遊戲避開比中途點上限多一段的路段，每段都要有中途點才不避。
        let stretches: Vec<Vec<u64>> =
            (0..MOST_VIAS as u64 + 1).map(|index| vec![4 * index + 3, 4 * index + 4, 4 * index + 5]).collect();
        let stretches: Vec<&[u64]> = stretches.iter().map(|stretch| stretch.as_slice()).collect();
        let mut handover = straight_route(50);
        let steps = drive_to_completion(&mut handover, |handed, _| unheld_stretches(&stretches, handed));
        assert_eq!(steps.len(), MOST_VIAS + 1);
        assert!(steps[..MOST_VIAS].iter().all(|step| matches!(step, Step::Hold { .. })));
        assert_eq!(steps.last(), Some(&Step::GivesUp));
        assert_eq!(handover.handed().len(), MOST_VIAS);
        // 路段數目剛好等於上限：全部壓住後跟隨（逐個試拿、再放回）。
        let mut handover = straight_route(50);
        let steps = drive_to_completion(&mut handover, |handed, _| unheld_stretches(&stretches[..MOST_VIAS], handed));
        assert_eq!(steps.last(), Some(&Step::Follows));
        assert_eq!(handover.handed().len(), MOST_VIAS);
    }

    #[test]
    fn waypoints_are_handed_in_the_order_the_route_reaches_them() {
        let mut handover = straight_route(20);
        // 遊戲先在後段分岔，壓住後改在前段分岔。
        handover.read(&simulated_game_route(handover.picked(), THIRD_STRETCH));
        assert_eq!(handover.handed(), [14]);
        handover.read(&simulated_game_route(handover.picked(), FIRST_STRETCH));
        assert_eq!(handover.handed(), [4, 14]);
    }

    #[test]
    fn empty_and_single_node_routes_follow_at_once() {
        let mut empty = Handover::new(Vec::new(), Vec::new(), &[]);
        assert_eq!(empty.read(&[]), Step::Follows);
        assert!(empty.handed().is_empty());
        let mut single = straight_route(1);
        assert_eq!(single.read(&[1]), Step::Follows);
        // 起點不參與比對：遊戲路線甚至不含它也算跟隨。
        assert_eq!(straight_route(1).read(&[]), Step::Follows);
    }

    #[test]
    fn mismatched_positions_fall_back_to_one_step_per_node() {
        // 位置數目與節點數目不符：以節點序號當距離，中點仍落在路段中央。
        let mut handover = Handover::new((1..=8).collect(), vec![Hold::Road; 8], &[[0.0, 0.0], [10.0, 0.0]]);
        assert_eq!(handover.read(&[1, 2, 9, 7, 8]), Step::Hold { parts: 2, via: 4 });
        assert_eq!(handover.handed(), [5]);
    }

    #[test]
    fn nodes_beyond_the_kinds_table_are_never_compared() {
        // 種類表比路線短：表外節點不算道路片段，遊戲不經過也不算分岔。
        let positions: Vec<[f32; 2]> = (0..4).map(|index| [index as f32 * 100.0, 0.0]).collect();
        let mut handover = Handover::new((1..=4).collect(), vec![Hold::Road], &positions);
        assert_eq!(handover.read(&[1]), Step::Follows);
    }

    #[test]
    fn cumulative_distances_add_each_leg() {
        // 3-4-5 三角形兩段：0、500、1000。
        assert_eq!(
            cumulative_distances(&[[0.0, 0.0], [300.0, 400.0], [600.0, 800.0]]),
            vec![0.0, 500.0, 1000.0]
        );
        assert_eq!(cumulative_distances(&[]), Vec::<f32>::new());
        assert_eq!(cumulative_distances(&[[5.0, 5.0]]), vec![0.0]);
    }

    #[test]
    fn game_node_set_drops_junction_points_and_duplicates() {
        let visited = game_node_set(&[0, 7, 7, 0, 9]);
        assert_eq!(visited.len(), 2);
        assert!(visited.contains(&7) && visited.contains(&9));
        assert!(game_node_set(&[]).is_empty());
    }
}
