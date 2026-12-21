//! 服務區地面範圍的推定。
//!
//! 遊戲本身不標示服務區，只在加油與休息設施處留下標記。因此做法是從標記
//! 出發，沿著夠寬的鋪面追蹤可達範圍：太窄的通道（例如市鎮行人路）不跟進，
//! 鋪面在道路底下延續的部分不越過道路，抵達鄰近地塊的部分則計入。
//! 最後把格點追蹤結果與鋪面本身的真實輪廓相交，得到地圖上專屬顏色的範圍。

use std::collections::{HashMap, HashSet};

use crate::sea;

use super::shapes::{self, Ring, Spot};

/// 設施標記周圍多遠內的鋪面仍可能屬於該服務區，單位米。
pub const REACH: f64 = 350.0;
/// 分組時視為同一地點的格距，單位米。
const PLACE_GRID: f64 = 64.0;
/// 追蹤時鋪面至少要有的半寬，單位米；窄於此視為通道而非場地。
const MIN_HALF_WIDTH: f64 = 2.5;
/// 標記與其鋪面起點容許的距離，單位米：油泵立在島上，泊車標記在地塊旁。
const SEED_SEARCH: f64 = 30.0;
/// 追蹤格的邊長（米），以及輪廓裁切格的密度（每米格數）。
const GRID_STEP: f64 = 1.0;
const CUT_SCALE: f64 = 32.0;
/// 遠大於格上任何實際距離的哨兵值。
const UNREACHED: f32 = 1e9;
/// 道路表面與已達鋪面相距多近仍算相接，單位米。
const ROAD_MEET_GAP: f64 = 1.0;
/// 已達範圍向外找回鋪面真邊界的距離，單位米：跨過最窄可通行地面再多一點。
const EDGE_RECOVERY: f64 = MIN_HALF_WIDTH + 3.0;

/// 一塊地面的輪廓組（x、y、z），洞的繞行方向與外框相反。
pub type Piece = Vec<Vec<[f64; 3]>>;

/// 一個區塊的鋪面資料：`within` 框（最小 x、最小 z、最大 x、最大 z）以內
/// 才可信，因為框外有甚麼覆蓋其上並不知道；另附該區道路與路口的表面，
/// 每項是地圖物件編號加其表面輪廓。
pub struct Paving {
    pub within: [f64; 4],
    pub pieces: Vec<Piece>,
    pub roads: Vec<(u32, Vec<Piece>)>,
}

/// 一處服務區的地面：設施標記、地面輪廓（x、y、z，y 不使用，洞方向相反），
/// 以及表面與之相接的道路與路口的地圖物件編號。
#[derive(Default)]
pub struct Area {
    pub points: Vec<[f64; 2]>,
    pub rings: Vec<Vec<[f64; 3]>>,
    pub roads: Vec<u32>,
}

/// 標記群的鋪面可能所在的範圍框：最小 x、最小 z、最大 x、最大 z。
pub fn reach_of(points: &[[f64; 2]]) -> [f64; 4] {
    let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for point in points {
        bounds = [
            bounds[0].min(point[0] - REACH),
            bounds[1].min(point[1] - REACH),
            bounds[2].max(point[0] + REACH),
            bounds[3].max(point[1] + REACH),
        ];
    }
    bounds
}

/// 把標記按地點分組：落在相鄰格（含對角）的標記視為同一處，逐組回傳。
pub fn places(points: &[[f64; 2]]) -> Vec<Vec<[f64; 2]>> {
    let cell_of = |p: &[f64; 2]| ((p[0] / PLACE_GRID).floor() as i32, (p[1] / PLACE_GRID).floor() as i32);
    let mut by_cell: HashMap<(i32, i32), Vec<[f64; 2]>> = HashMap::new();
    for point in points {
        by_cell.entry(cell_of(point)).or_default().push(*point);
    }
    // 起點次序固定，令分組結果不隨雜湊表排列而變。
    let mut starts: Vec<(i32, i32)> = by_cell.keys().copied().collect();
    starts.sort_unstable();
    let mut visited: HashSet<(i32, i32)> = HashSet::new();
    let mut groups = Vec::new();
    for start in starts {
        if !visited.insert(start) {
            continue;
        }
        let (mut frontier, mut group) = (vec![start], Vec::new());
        while let Some((cx, cz)) = frontier.pop() {
            group.extend(by_cell.get(&(cx, cz)).into_iter().flatten().copied());
            for neighbour in (cx - 1..=cx + 1).flat_map(|x| (cz - 1..=cz + 1).map(move |z| (x, z))) {
                if by_cell.contains_key(&neighbour) && visited.insert(neighbour) {
                    frontier.push(neighbour);
                }
            }
        }
        groups.push(group);
    }
    groups
}

/// 逐行掃描輪廓（格座標，奇偶填充），把中心落在輪廓內且在裁剪框內的格，
/// 以每行連續區段的形式交給回呼。
fn scan_rows(
    width: usize,
    height: usize,
    rings: &[Vec<[f64; 2]>],
    clip: [f64; 4],
    mut emit: impl FnMut(std::ops::RangeInclusive<usize>),
) {
    let (mut lowest, mut highest) = (f64::MAX, f64::MIN);
    for point in rings.iter().flatten() {
        (lowest, highest) = (lowest.min(point[1]), highest.max(point[1]));
    }
    if lowest > highest || highest < 0.0 || lowest >= height as f64 {
        return;
    }
    for row in lowest.floor().max(0.0) as usize..=(highest.ceil() as usize).min(height - 1) {
        let centre_y = row as f64 + 0.5;
        if centre_y < clip[1] || centre_y >= clip[3] {
            continue;
        }
        // 這一列中心線與各邊的交點，排序後兩兩配對即填充區段。
        let mut crossings: Vec<f64> = Vec::new();
        for ring in rings {
            for index in 0..ring.len() {
                let (a, b) = (ring[index], ring[(index + 1) % ring.len()]);
                if (a[1] <= centre_y) != (b[1] <= centre_y) {
                    crossings.push(a[0] + (centre_y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
                }
            }
        }
        crossings.sort_by(f64::total_cmp);
        for pair in crossings.chunks_exact(2) {
            let first = (pair[0].max(clip[0]) - 0.5).ceil().max(0.0) as usize;
            let last = (pair[1].min(clip[2] - 1e-9) - 0.5).floor().min(width as f64 - 1.0);
            if last >= first as f64 {
                emit(row * width + first..=row * width + last as usize);
            }
        }
    }
}

/// 每格到最近非遮罩格的距離（格數，斜邊以根號二計）；非遮罩格為零，
/// 格外以 `outside` 計。兩遍掃描（左上至右下、再反向）完成倒角距離變換。
fn chamfer_depth(mask: &[bool], width: usize, height: usize, outside: f32) -> Vec<f32> {
    let mut depth: Vec<f32> = mask.iter().map(|&on| if on { UNREACHED } else { 0.0 }).collect();
    let relax = |depth: &mut [f32], x: usize, y: usize, dx: i64, dy: i64, cost: f32| {
        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
        let neighbour = if nx < 0 || ny < 0 || nx >= width as i64 || ny >= height as i64 {
            outside
        } else {
            depth[ny as usize * width + nx as usize]
        };
        let at = y * width + x;
        depth[at] = depth[at].min(neighbour + cost);
    };
    let diagonal = std::f32::consts::SQRT_2;
    for y in 0..height {
        for x in 0..width {
            if mask[y * width + x] {
                relax(&mut depth, x, y, -1, 0, 1.0);
                relax(&mut depth, x, y, 0, -1, 1.0);
                relax(&mut depth, x, y, -1, -1, diagonal);
                relax(&mut depth, x, y, 1, -1, diagonal);
            }
        }
    }
    for y in (0..height).rev() {
        for x in (0..width).rev() {
            if mask[y * width + x] {
                relax(&mut depth, x, y, 1, 0, 1.0);
                relax(&mut depth, x, y, 0, 1, 1.0);
                relax(&mut depth, x, y, 1, 1, diagonal);
                relax(&mut depth, x, y, -1, 1, diagonal);
            }
        }
    }
    depth
}

/// 追蹤格的幾何：原點與尺寸，負責世界座標與格座標互換及鋪面落格。
struct TraceGrid {
    origin_x: f64,
    origin_z: f64,
    width: usize,
    height: usize,
}

impl TraceGrid {
    fn new(bounds: [f64; 4]) -> Self {
        let [x0, z0, x1, z1] = bounds;
        Self {
            origin_x: x0,
            origin_z: z0,
            width: ((x1 - x0) / GRID_STEP).ceil() as usize,
            height: ((z1 - z0) / GRID_STEP).ceil() as usize,
        }
    }

    /// 世界輪廓轉格座標（只取 x、z）。
    fn to_cells(&self, ring: &[[f64; 3]]) -> Vec<[f64; 2]> {
        ring.iter().map(|p| [(p[0] - self.origin_x) / GRID_STEP, (p[2] - self.origin_z) / GRID_STEP]).collect()
    }

    /// 世界範圍框轉格座標裁剪框。
    fn clip_of(&self, within: [f64; 4]) -> [f64; 4] {
        let [bx0, bz0, bx1, bz1] = within;
        [
            (bx0 - self.origin_x) / GRID_STEP,
            (bz0 - self.origin_z) / GRID_STEP,
            (bx1 - self.origin_x) / GRID_STEP,
            (bz1 - self.origin_z) / GRID_STEP,
        ]
    }

    fn everywhere(&self) -> [f64; 4] {
        [0.0, 0.0, self.width as f64, self.height as f64]
    }

    /// 把一組地面輪廓在裁剪框內落格，填入遮罩。
    fn paint(&self, mask: &mut [bool], pieces: &[Piece], clip: [f64; 4]) {
        for piece in pieces {
            let rings: Vec<Vec<[f64; 2]>> = piece.iter().map(|ring| self.to_cells(ring)).collect();
            scan_rows(self.width, self.height, &rings, clip, |span| mask[span].fill(true));
        }
    }

    /// 四鄰格座標，次序固定：左、右、上、下（越界以環繞值表示，呼叫方檢查）。
    fn neighbours(&self, x: usize, y: usize) -> [(usize, usize); 4] {
        [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)]
    }
}

/// 每個標記最近的可通行核心格，作為追蹤起點；搜尋半徑內沒有則跳過。
fn seed_cells(grid: &TraceGrid, points: &[[f64; 2]], core: &[bool]) -> Vec<usize> {
    let radius = (SEED_SEARCH / GRID_STEP) as i64;
    let mut seeds = Vec::new();
    for point in points {
        let (cx, cy) = (((point[0] - grid.origin_x) / GRID_STEP) as i64, ((point[1] - grid.origin_z) / GRID_STEP) as i64);
        let nearest = (cx - radius..=cx + radius)
            .flat_map(|x| (cy - radius..=cy + radius).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                x >= 0 && y >= 0 && x < grid.width as i64 && y < grid.height as i64 && core[y as usize * grid.width + x as usize]
            })
            .filter(|&(x, y)| (x - cx).pow(2) + (y - cy).pow(2) <= radius * radius)
            .min_by_key(|&(x, y)| (x - cx).pow(2) + (y - cy).pow(2));
        if let Some((x, y)) = nearest {
            seeds.push(y as usize * grid.width + x as usize);
        }
    }
    seeds
}

/// 由起點沿核心格四向擴散，得到可達範圍。
fn flood_core(grid: &TraceGrid, core: &[bool], seeds: Vec<usize>) -> Vec<bool> {
    let mut reached = vec![false; grid.width * grid.height];
    let mut stack = seeds;
    while let Some(at) = stack.pop() {
        if reached[at] {
            continue;
        }
        reached[at] = true;
        let (x, y) = (at % grid.width, at / grid.width);
        for (nx, ny) in grid.neighbours(x, y) {
            if nx < grid.width && ny < grid.height && core[ny * grid.width + nx] && !reached[ny * grid.width + nx] {
                stack.push(ny * grid.width + nx);
            }
        }
    }
    reached
}

/// 表面與已達範圍相接的道路編號，排序去重後回傳。
fn meeting_roads(grid: &TraceGrid, found: &[Paving], gap_to_reached: &[f32], threshold: f32) -> Vec<u32> {
    let mut roads: Vec<u32> = Vec::new();
    for paving in found {
        for (road, pieces) in &paving.roads {
            let mut near = false;
            for piece in pieces {
                let rings: Vec<Vec<[f64; 2]>> = piece.iter().map(|ring| grid.to_cells(ring)).collect();
                scan_rows(grid.width, grid.height, &rings, grid.everywhere(), |span| {
                    near = near || gap_to_reached[span].iter().any(|&d| d <= threshold);
                });
            }
            if near {
                roads.push(*road);
            }
        }
    }
    roads.sort_unstable();
    roads.dedup();
    roads
}

/// 把已達範圍逐層向外擴回鋪面真邊界附近；擴張不由道路底下穿出到道路外。
fn recover_edges(grid: &TraceGrid, reached: &[bool], on_road: &[bool]) -> Vec<f32> {
    let mut field: Vec<f32> = reached.iter().map(|&on| if on { 1.0 } else { -1.0 }).collect();
    let mut layer: Vec<usize> = (0..grid.width * grid.height).filter(|&at| reached[at]).collect();
    for _ in 0..(EDGE_RECOVERY / GRID_STEP).ceil() as usize {
        let mut next_layer = Vec::new();
        for &at in &layer {
            let (x, y) = (at % grid.width, at / grid.width);
            for (nx, ny) in grid.neighbours(x, y) {
                if nx < grid.width
                    && ny < grid.height
                    && field[ny * grid.width + nx] < 0.0
                    && (!on_road[at] || on_road[ny * grid.width + nx])
                {
                    field[ny * grid.width + nx] = 1.0;
                    next_layer.push(ny * grid.width + nx);
                }
            }
        }
        layer = next_layer;
    }
    field
}

/// 各區塊鋪面的精確輪廓：逐區塊落到裁切格、統一繞行方向，再裁回其可信框。
fn exact_paving(grid: &TraceGrid, found: &[Paving], bounds: [f64; 4]) -> Vec<Ring> {
    let [x0, z0, x1, z1] = bounds;
    let to_cut = |x: f64, z: f64| {
        Spot::new(((x - grid.origin_x) * CUT_SCALE).round() as i32, ((z - grid.origin_z) * CUT_SCALE).round() as i32)
    };
    let mut exact: Vec<Ring> = Vec::new();
    for paving in found {
        let mut own: Vec<Ring> = Vec::new();
        for piece in &paving.pieces {
            let mut rings: Vec<Ring> = piece.iter().map(|ring| ring.iter().map(|p| to_cut(p[0], p[2])).collect()).collect();
            // 外框方向統一，令重疊的鋪面相加而非抵銷。
            let largest = rings.iter().map(|ring| shapes::twice_area(ring)).max_by_key(|area| area.abs()).unwrap_or(0);
            if largest < 0 {
                rings.iter_mut().for_each(|ring| ring.reverse());
            }
            own.extend(rings);
        }
        let [bx0, bz0, bx1, bz1] = paving.within;
        let (from, to) = (to_cut(bx0.max(x0), bz0.max(z0)), to_cut(bx1.min(x1), bz1.min(z1)));
        exact.extend(shapes::intersect(&own, &[shapes::rectangle(from.x, from.y, to.x, to.y)]));
    }
    exact
}

/// 標記處服務區的地面：由 `found` 的鋪面追蹤而得，連同與之相接的道路。
pub fn ground(points: &[[f64; 2]], found: &[Paving]) -> (Vec<Vec<[f64; 3]>>, Vec<u32>) {
    let bounds = reach_of(points);
    let grid = TraceGrid::new(bounds);
    let cell_count = grid.width * grid.height;
    // 鋪面只在其區塊可信框內落格；道路表面則全域落格，之後從鋪面扣除。
    let mut paved = vec![false; cell_count];
    for paving in found {
        grid.paint(&mut paved, &paving.pieces, grid.clip_of(paving.within));
    }
    let mut on_road = vec![false; cell_count];
    for (_, pieces) in found.iter().flat_map(|paving| &paving.roads) {
        grid.paint(&mut on_road, pieces, grid.everywhere());
    }
    paved.iter_mut().zip(&on_road).for_each(|(cell, road)| *cell &= !road);
    // 沿夠寬的鋪面追蹤：深度達半寬下限的格才是可通行的核心。
    let half_width = (MIN_HALF_WIDTH / GRID_STEP) as f32;
    let depth = chamfer_depth(&paved, grid.width, grid.height, 0.0);
    let core: Vec<bool> = depth.iter().map(|&d| d >= half_width).collect();
    let reached = flood_core(&grid, &core, seed_cells(&grid, points, &core));
    if !reached.iter().any(|&on| on) {
        return (Vec::new(), Vec::new());
    }
    let not_reached: Vec<bool> = reached.iter().map(|&on| !on).collect();
    let gap_to_reached = chamfer_depth(&not_reached, grid.width, grid.height, UNREACHED);
    let roads = meeting_roads(&grid, found, &gap_to_reached, half_width + (ROAD_MEET_GAP / GRID_STEP) as f32);
    // 格追蹤只決定「哪一幅鋪面」；邊界以鋪面自身輪廓為準，道路底下不越界。
    let field = recover_edges(&grid, &reached, &on_road);
    let to_cut = |x: f64, z: f64| {
        Spot::new(((x - grid.origin_x) * CUT_SCALE).round() as i32, ((z - grid.origin_z) * CUT_SCALE).round() as i32)
    };
    let mask: Vec<Ring> = sea::trace(&field, grid.width, grid.height, 0.0)
        .iter()
        .map(|ring| {
            ring.iter()
                .map(|p| {
                    to_cut(
                        grid.origin_x + (f64::from(p[0]) + 0.5) * GRID_STEP,
                        grid.origin_z + (f64::from(p[1]) + 0.5) * GRID_STEP,
                    )
                })
                .collect()
        })
        .collect();
    let exact = exact_paving(&grid, found, bounds);
    let rings = shapes::intersect(&exact, &mask)
        .iter()
        .map(|ring| {
            ring.iter()
                .map(|p| [grid.origin_x + f64::from(p.x) / CUT_SCALE, 0.0, grid.origin_z + f64::from(p.y) / CUT_SCALE])
                .collect()
        })
        .collect();
    (rings, roads)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x0: f64, z0: f64, x1: f64, z1: f64) -> Piece {
        vec![vec![[x0, 0.0, z0], [x1, 0.0, z0], [x1, 0.0, z1], [x0, 0.0, z1]]]
    }

    /// 把鋪面當作單一區塊，全域可信。
    fn paving(pieces: Vec<Piece>) -> [Paving; 1] {
        [Paving { within: [-1e6, -1e6, 1e6, 1e6], pieces, roads: Vec::new() }]
    }

    fn area(rings: &[Vec<[f64; 3]>]) -> f64 {
        let twice: f64 = rings
            .iter()
            .map(|ring| {
                (0..ring.len())
                    .map(|i| {
                        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                        a[0] * b[2] - b[0] * a[2]
                    })
                    .sum::<f64>()
            })
            .sum();
        twice.abs() / 2.0
    }

    #[test]
    fn it_is_the_paving_reached_with_its_own_edges() {
        let (found, _) = ground(&[[50.0, 50.0]], &paving(vec![square(0.0, 0.0, 100.0, 100.0)]));
        assert!((area(&found) - 10000.0).abs() < 1.0, "{}", area(&found));
    }

    #[test]
    fn it_goes_on_over_wide_paving_and_not_along_a_sidewalk() {
        let lot = square(0.0, 0.0, 100.0, 100.0);
        let drive = square(100.0, 40.0, 120.0, 52.0);
        let more = square(120.0, 0.0, 200.0, 100.0);
        let sidewalk = square(200.0, 48.0, 240.0, 51.0);
        let town = square(240.0, 0.0, 300.0, 100.0);
        let (found, _) = ground(&[[50.0, 50.0]], &paving(vec![lot, drive, more, sidewalk, town]));
        let joined = 10000.0 + 240.0 + 8000.0;
        // 行人路最初數米仍在裁切可達範圍內；市鎮地塊則追蹤不到。
        assert!(area(&found) > joined && area(&found) < joined + 60.0, "{}", area(&found));
    }

    #[test]
    fn a_hole_in_the_paving_stays_one() {
        let mut lot = square(0.0, 0.0, 100.0, 100.0);
        lot.extend(square(40.0, 40.0, 60.0, 60.0).into_iter().map(|ring| ring.into_iter().rev().collect()));
        let (found, _) = ground(&[[20.0, 20.0]], &paving(vec![lot]));
        assert!((area(&found) - 9600.0).abs() < 1.0, "{}", area(&found));
    }

    #[test]
    fn a_pump_on_an_island_starts_from_the_paving_beside_it() {
        assert!(area(&ground(&[[-10.0, 50.0]], &paving(vec![square(0.0, 0.0, 100.0, 100.0)])).0) > 9000.0);
        assert!(ground(&[[-100.0, 50.0]], &paving(vec![square(0.0, 0.0, 100.0, 100.0)])).0.is_empty());
    }

    #[test]
    fn blocks_each_say_what_is_true_in_their_own_box() {
        // 同一幅鋪面被兩個區塊看見：第一個在其框內咬走一口，第二個不知道
        // 那裡有甚麼、看見完整鋪面，但只有其自身框內的部分作準。
        let whole = square(0.0, 0.0, 200.0, 100.0);
        let bitten = Paving {
            within: [-1e6, -1e6, 100.0, 1e6],
            pieces: vec![square(0.0, 0.0, 200.0, 40.0), square(0.0, 60.0, 200.0, 100.0), square(0.0, 40.0, 50.0, 60.0)],
            roads: Vec::new(),
        };
        let other = Paving { within: [100.0, -1e6, 1e6, 1e6], pieces: vec![whole], roads: Vec::new() };
        let (found, _) = ground(&[[20.0, 20.0]], &[bitten, other]);
        // 缺了 50 乘 20 的一塊。
        assert!((area(&found) - (20000.0 - 1000.0)).abs() < 1.0, "{}", area(&found));
    }

    #[test]
    fn a_road_meets_the_ground_if_its_surface_reaches_it_and_not_beside_a_verge() {
        let lot = square(0.0, 0.0, 100.0, 100.0);
        let touching = (1, vec![square(100.0, 0.0, 110.0, 100.0)]);
        let behind_a_verge = (2, vec![square(-20.0, 0.0, -8.0, 100.0)]);
        let found = [Paving { within: [-1e6, -1e6, 1e6, 1e6], pieces: vec![lot], roads: vec![touching, behind_a_verge] }];
        assert_eq!(ground(&[[50.0, 50.0]], &found).1, [1]);
    }

    #[test]
    fn it_stops_at_a_road_though_the_paving_goes_on_under_it() {
        // 鋪面橫貫全場，街道壓在其上：只有近側地塊屬於這處。
        let town = square(0.0, 0.0, 300.0, 100.0);
        let street = vec![square(100.0, -50.0, 112.0, 150.0)];
        let found = [Paving { within: [-1e6, -1e6, 1e6, 1e6], pieces: vec![town], roads: vec![(1, street)] }];
        let (rings, roads) = ground(&[[50.0, 50.0]], &found);
        // 抵達街道並在其下伸入數米；遠側地塊永不計入，沿街道遠側亦然。
        assert!(area(&rings) > 10000.0 && area(&rings) < 10000.0 + 700.0, "{}", area(&rings));
        assert_eq!(roads, [1]);
    }

    #[test]
    fn the_island_a_loop_of_road_goes_round_is_no_road() {
        // 路口表面成環狀，中央是鋪好的安全島。
        let mut circle = square(0.0, 0.0, 100.0, 60.0);
        circle.extend(square(10.0, 10.0, 90.0, 50.0).into_iter().map(|ring| ring.into_iter().rev().collect()));
        let found = [Paving { within: [-1e6, -1e6, 1e6, 1e6], pieces: vec![square(10.0, 10.0, 90.0, 50.0)], roads: vec![(1, vec![circle])] }];
        let (rings, roads) = ground(&[[50.0, 30.0]], &found);
        assert!((area(&rings) - 3200.0).abs() < 1.0, "{}", area(&rings));
        assert_eq!(roads, [1]);
    }

    #[test]
    fn points_close_together_are_one_place() {
        let list = places(&[[0.0, 0.0], [50.0, 0.0], [100.0, 30.0], [1000.0, 0.0]]);
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn reach_box_wraps_every_point() {
        assert_eq!(reach_of(&[[0.0, 0.0]]), [-350.0, -350.0, 350.0, 350.0]);
        assert_eq!(reach_of(&[[0.0, 0.0], [100.0, -50.0]]), [-350.0, -400.0, 450.0, 350.0]);
        // 無標記時維持哨兵框，呼叫方據此得到空範圍。
        assert_eq!(reach_of(&[]), [f64::MAX, f64::MAX, f64::MIN, f64::MIN]);
    }

    #[test]
    fn grouping_handles_empty_single_and_diagonal_neighbours() {
        assert!(places(&[]).is_empty());
        assert_eq!(places(&[[10.0, 10.0]]).len(), 1);
        // 對角相鄰格同屬一處；相隔兩格則分開。
        assert_eq!(places(&[[0.0, 0.0], [100.0, 100.0]]).len(), 1);
        assert_eq!(places(&[[0.0, 0.0], [200.0, 0.0]]).len(), 2);
    }

    #[test]
    fn no_points_or_no_paving_means_no_ground() {
        assert_eq!(ground(&[], &[]), (Vec::new(), Vec::new()));
        assert_eq!(ground(&[[50.0, 50.0]], &[]), (Vec::new(), Vec::new()));
    }
}
