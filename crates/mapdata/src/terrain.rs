//! 地形：遊戲在道路與路口兩側、以及獨立地形物件與貝茲曲面片上鋪設的
//! 地面。它是一張四邊形格網，每格塗一種材質；水（海、湖、河）同樣是
//! 塗了水材質的地面，因此地圖找水的地方就在這裡。

use std::collections::HashMap;

use crate::geometry::Frame;
use crate::reader::{OutOfBounds, Reader};
use crate::sea;
use crate::sector::{Relief, TerrainSide};
use crate::world::TerrainProfile;

/// 一張地形格網：材質清單，以及每格塗的是哪一種。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QuadGrid {
    /// 材質 token（`def/world/terrain_material*.sii` 的 `terrain_mat.*`）；
    /// 第一個是主材質。
    pub materials: Vec<u64>,
    /// 橫向格數（由中心線向外）。
    pub rows: u16,
    /// 縱向格數（沿中心線）。
    pub cols: u16,
    /// 每格一個材質索引，逐欄存放（見 [`QuadGrid::material_at`]）。
    pub quads: Vec<u8>,
    /// 手工雕塑的頂點偏移：格網內座標 (x, y) 與偏移量 (x, y, z)，單位米。
    pub offsets: Vec<([u16; 2], [f32; 3])>,
}

impl QuadGrid {
    /// 第 `row` 列（由中心線向外）、第 `col` 欄那格的材質。
    ///
    /// 格子逐欄存放而非逐列：量度整張原版地圖，水格的鄰居在逐欄
    /// 順序下同為水的比例（94%）明顯高於逐列順序（85%）。
    pub fn material_at(&self, row: u16, col: u16) -> Option<u64> {
        let slot = col as usize * self.rows as usize + row as usize;
        let picked = *self.quads.get(slot)?;
        self.materials.get(picked as usize).copied()
    }

    /// `wanted`（以列、欄判定）挑中的格子，逐欄收成連續段：
    /// 每段為 `(欄, 起始列, 結束列)`。
    pub fn runs(&self, wanted: impl Fn(u16, u16) -> bool) -> Vec<(u16, u16, u16)> {
        let mut found = Vec::new();
        for col in 0..self.cols {
            let mut open_from: Option<u16> = None;
            // 多走一列哨兵，令貼著末端的段也能正常收尾。
            for row in 0..=self.rows {
                let hit = row < self.rows && wanted(row, col);
                match (hit, open_from) {
                    (true, None) => open_from = Some(row),
                    (false, Some(first)) => {
                        found.push((col, first, row - 1));
                        open_from = None;
                    }
                    _ => {}
                }
            }
        }
        found
    }
}

/// 格網讀取失敗：資料越界，或格子數目與列乘欄對不上。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridError {
    OutOfBounds(OutOfBounds),
    /// 原版、ProMods 與 Oyuncuyusbis 三張地圖合共約六百萬張格網，
    /// 格子數全都等於列乘欄（2026-11-12 以 `examples/grid_sizes`
    /// 量度）；對不上的即已損壞或讀錯，其列欄各自是獨立數字，
    /// 不可拿來定地面大小（各 65,535 便會變成四十億個頂點）。
    Quads {
        rows: u16,
        cols: u16,
        quads: u32,
    },
}

impl std::fmt::Display for GridError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfBounds(error) => error.fmt(f),
            Self::Quads { rows, cols, quads } => {
                write!(f, "a terrain grid of {rows} rows and {cols} columns with {quads} quads")
            }
        }
    }
}

impl std::error::Error for GridError {}

impl From<OutOfBounds> for GridError {
    fn from(error: OutOfBounds) -> Self {
        Self::OutOfBounds(error)
    }
}

/// 讀材質清單：每種材質一個 token，後跟兩位元組旋轉值（不用，跳過）。
fn read_materials(r: &mut Reader) -> Result<Vec<u64>, GridError> {
    let count = r.u16()?;
    let mut materials = Vec::with_capacity(count.into());
    for _ in 0..count {
        materials.push(r.u64()?);
        r.skip(2)?; // 旋轉
    }
    Ok(materials)
}

/// 讀每格的主材質索引：每格四位元組，主材質在第一位元組的低半字節。
fn read_quad_materials(r: &mut Reader, quad_count: u32) -> Result<Vec<u8>, GridError> {
    let bytes = r.bytes((quad_count as usize).saturating_mul(4))?;
    Ok(bytes.chunks_exact(4).map(|quad| quad[0] & 0x0f).collect())
}

/// 讀手工雕塑的頂點偏移；預留容量以剩餘資料量封頂，
/// 避免損壞的計數令配置失控。
fn read_vertex_offsets(r: &mut Reader) -> Result<Vec<([u16; 2], [f32; 3])>, GridError> {
    let count = r.count()?;
    let mut offsets = Vec::with_capacity((count as usize).min(r.remaining() / 0x10));
    for _ in 0..count {
        let vertex = [r.u16()?, r.u16()?];
        offsets.push((vertex, [r.f32()?, r.f32()?, r.f32()?]));
    }
    Ok(offsets)
}

/// 讀一張四邊形格網。法線（雕塑頂點的光照）直接跳過。
pub(crate) fn read_quad_grid(r: &mut Reader) -> Result<QuadGrid, GridError> {
    let materials = read_materials(r)?;
    let colors = r.u16()?;
    r.skip_records(colors.into(), 4)?;
    let rows = r.u16()?;
    let cols = r.u16()?;
    let quad_count = r.count()?;
    if quad_count as usize != usize::from(rows) * usize::from(cols) {
        return Err(GridError::Quads { rows, cols, quads: quad_count });
    }
    let quads = read_quad_materials(r, quad_count)?;
    let offsets = read_vertex_offsets(r)?;
    let normals = r.count()?;
    r.skip_records(normals, 0x10)?;
    Ok(QuadGrid { materials, rows, cols, quads, offsets })
}

/// 沒有地形剖面時各列的寬度（米），由中心線向外；這是遊戲的預設列寬，
/// 最後一值在列數更多時重複使用。
const FALLBACK_ROW_WIDTHS: [f32; 15] =
    [1.0, 1.0, 1.0, 2.0, 6.0, 6.0, 10.0, 10.0, 10.0, 20.0, 40.0, 50.0, 50.0, 50.0, 100.0];

/// 一側 `rows + 1` 條列邊各自離中心線多遠：逐列累加剖面的步寬
/// （最後一步重複），最外邊截在該側的 `size`。
pub fn row_edges(steps: &[f32], size: f32, rows: u16) -> Vec<f32> {
    let widths = if steps.is_empty() { &FALLBACK_ROW_WIDTHS[..] } else { steps };
    let mut edges = Vec::with_capacity(rows as usize + 1);
    let mut distance = 0.0;
    edges.push(0.0);
    for row in 0..rows as usize {
        distance = (distance + widths[row.min(widths.len() - 1)]).min(size.max(distance));
        edges.push(distance);
    }
    edges
}

/// 一側地形的地面：各頂點的位置與高度，按遊戲本身的建法。
pub struct SideGround {
    pub rows: u16,
    pub cols: u16,
    /// 逐欄存放，每欄 `rows + 1` 個（由中心線向外）：x、高度、z。
    pub vertices: Vec<[f32; 3]>,
}

impl SideGround {
    pub fn vertex(&self, col: u16, row: u16) -> [f32; 3] {
        self.vertices[col as usize * (self.rows as usize + 1) + row as usize]
    }
}

/// 剖面在某一列的高度貢獻：超出剖面長度時沿用最後一值，
/// 再乘地形係數；沒有剖面高度時為零。
fn profile_lift(heights: &[f32], row: usize, coefficient: f32) -> f32 {
    heights.get(row).or(heights.last()).copied().unwrap_or(0.0) * coefficient
}

/// 建立一側地形的地面。`frames` 是其曲線的 `cols + 1` 個取樣框；
/// 該側由離曲線 `inner` 米處開始，位於右側（`sign` 為 1）或
/// 左側（-1）。每個頂點落在對應列邊上，高度為曲線高度加剖面
/// 高度（乘係數）加該側高度偏移；手工雕塑過的頂點例外——
/// 格網存的是它相對 `origin`（該段起始節點）在世界軸上的位置。
pub fn side_ground(
    frames: &[Frame],
    inner: f32,
    sign: f32,
    side: &TerrainSide,
    relief: &Relief,
    profile: Option<&TerrainProfile>,
    origin: [f32; 3],
) -> SideGround {
    let grid = &side.grid;
    let steps = profile.map_or(&[][..], |p| &p.steps);
    let heights = profile.map_or(&[][..], |p| &p.heights);
    let edges = row_edges(steps, side.size, grid.rows);
    let mut vertices = Vec::with_capacity((grid.cols as usize + 1) * (grid.rows as usize + 1));
    for frame in frames.iter().take(grid.cols as usize + 1) {
        for (row, &edge) in edges.iter().enumerate() {
            let across = sign * (inner + edge);
            vertices.push([
                frame.point[0] + frame.right[0] * across,
                frame.height + profile_lift(heights, row, relief.coefficient) + relief.height_offset,
                frame.point[1] + frame.right[1] * across,
            ]);
        }
    }
    apply_sculpted(&mut vertices, grid, origin);
    SideGround { rows: grid.rows, cols: grid.cols, vertices }
}

/// 把手工雕塑的頂點覆寫到已建好的地面上：存的是相對起始節點
/// 的世界軸位置，超出格網範圍的偏移直接忽略。
fn apply_sculpted(vertices: &mut [[f32; 3]], grid: &QuadGrid, origin: [f32; 3]) {
    let stride = grid.rows as usize + 1;
    for &([col, row], position) in &grid.offsets {
        if let Some(vertex) = vertices.get_mut(col as usize * stride + row as usize)
            && (row as usize) < stride
        {
            *vertex = [origin[0] + position[0], origin[1] + position[1], origin[2] + position[2]];
        }
    }
}

/// 格網的一個角：(欄, 列)，範圍 0 至 `cols` 與 0 至 `rows`。
pub type Corner = (u16, u16);

/// 一條有向邊：由一個格角指向相鄰格角。
type GridEdge = (Corner, Corner);

/// 收集區域的全部外向邊：每格朝向區域外的一邊，按格子自身角的
/// 繞行方向（(c, r)、(c + 1, r)、(c + 1, r + 1)、(c, r + 1)）定向，
/// 令區域恆在邊的左側。
fn boundary_edges(rows: u16, cols: u16, inside: &impl Fn(u16, u16) -> bool) -> Vec<GridEdge> {
    let member = |col: i32, row: i32| {
        col >= 0 && row >= 0 && col < i32::from(cols) && row < i32::from(rows) && inside(row as u16, col as u16)
    };
    let mut edges: Vec<GridEdge> = Vec::new();
    for col in 0..cols {
        for row in 0..rows {
            if !inside(row, col) {
                continue;
            }
            let (c, r) = (i32::from(col), i32::from(row));
            if !member(c, r - 1) {
                edges.push(((col, row), (col + 1, row)));
            }
            if !member(c + 1, r) {
                edges.push(((col + 1, row), (col + 1, row + 1)));
            }
            if !member(c, r + 1) {
                edges.push(((col + 1, row + 1), (col, row + 1)));
            }
            if !member(c - 1, r) {
                edges.push(((col, row + 1), (col, row)));
            }
        }
    }
    edges
}

/// 邊的方向向量（欄、列兩軸的分量）。
fn edge_heading((a, b): GridEdge) -> (i32, i32) {
    (i32::from(b.0) - i32::from(a.0), i32::from(b.1) - i32::from(a.1))
}

/// 在多條邊交匯的角上挑下一條的優先序：先取最向區域內轉的
/// （這樣只在角上相觸的格子不會被併成同一區），其次直行，
/// 最後向外轉。數值越小越優先。
fn turn_priority(from: (i32, i32), to: (i32, i32)) -> i32 {
    match from.0 * to.1 - from.1 * to.0 {
        cross if cross > 0 => 0,
        0 => 1,
        _ => 2,
    }
}

/// 把外向邊逐條接成閉合環：沿邊走到角上，按轉向優先序選下一條，
/// 回到起點邊即成一環。每條邊只用一次。
fn stitch_rings(edges: &[GridEdge]) -> Vec<Vec<Corner>> {
    let mut starting: HashMap<Corner, Vec<usize>> = HashMap::new();
    for (index, &(from, _)) in edges.iter().enumerate() {
        starting.entry(from).or_default().push(index);
    }
    let mut used = vec![false; edges.len()];
    let mut rings: Vec<Vec<Corner>> = Vec::new();
    for first in 0..edges.len() {
        if used[first] {
            continue;
        }
        used[first] = true;
        let mut ring = vec![edges[first].0];
        let mut current = first;
        loop {
            let corner = edges[current].1;
            let heading = edge_heading(edges[current]);
            let next = starting[&corner]
                .iter()
                .copied()
                .filter(|&edge| !used[edge] || edge == first)
                .min_by_key(|&edge| turn_priority(heading, edge_heading(edges[edge])));
            match next {
                Some(edge) if edge == first => break,
                Some(edge) => {
                    ring.push(corner);
                    used[edge] = true;
                    current = edge;
                }
                None => break,
            }
        }
        rings.push(ring);
    }
    rings
}

/// 環的有向面積（兩倍）：正值代表繞行方向與格子角的順序一致
/// （外輪廓），負值為洞。
fn signed_double_area(ring: &[Corner]) -> i64 {
    (0..ring.len())
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            i64::from(a.0) * i64::from(b.1) - i64::from(b.0) * i64::from(a.1)
        })
        .sum()
}

/// 洞內的一個取樣點：洞第一條邊右側那格的中心。
fn hole_sample_point(hole: &[Corner]) -> (f32, f32) {
    let (a, b) = (hole[0], hole[1 % hole.len()]);
    let (dx, dy) = (f32::from(b.0) - f32::from(a.0), f32::from(b.1) - f32::from(a.1));
    (
        (f32::from(a.0) + f32::from(b.0)) / 2.0 + dy * 0.5,
        (f32::from(a.1) + f32::from(b.1)) / 2.0 - dx * 0.5,
    )
}

/// 把環分成外輪廓與洞，再把每個洞歸入包住它的最小外輪廓。
fn group_rings(rings: Vec<Vec<Corner>>) -> Vec<Vec<Vec<Corner>>> {
    let (outlines, holes): (Vec<_>, Vec<_>) = rings.into_iter().partition(|ring| signed_double_area(ring) > 0);
    let mut polygons: Vec<Vec<Vec<Corner>>> = outlines.into_iter().map(|outline| vec![outline]).collect();
    for hole in holes {
        let point = hole_sample_point(&hole);
        let host = polygons
            .iter_mut()
            .filter(|polygon| ring_contains(&polygon[0], point))
            .min_by_key(|polygon| signed_double_area(&polygon[0]));
        if let Some(polygon) = host {
            polygon.push(hole);
        }
    }
    polygons
}

/// 格網中 `inside` 為真的格子所組成區域的輪廓，以格角多邊形表示：
/// 每個區域一條外輪廓加若干洞。只在角上相觸的格子屬不同區域。
/// 外輪廓繞行方向與格子角的順序相同，洞則相反。
pub fn region_outlines(rows: u16, cols: u16, inside: impl Fn(u16, u16) -> bool) -> Vec<Vec<Vec<Corner>>> {
    group_rings(stitch_rings(&boundary_edges(rows, cols, &inside)))
}

/// 點是否落在格角環之內（奇偶判定，見 [`sea::contains`]）。
fn ring_contains(ring: &[Corner], (x, y): (f32, f32)) -> bool {
    sea::contains_by(ring.len(), |i| [f32::from(ring[i].0), f32::from(ring[i].1)], [x, y])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_regions_of_quads_with_their_holes() {
        // 3x3 水環圍著乾的中心：一條外輪廓加一個洞。
        let ring = region_outlines(3, 3, |row, col| !(row == 1 && col == 1));
        assert_eq!(ring.len(), 1);
        assert_eq!(ring[0].len(), 2, "an outline and its hole");
        assert_eq!(ring[0][0].len(), 12, "the outline's corners: 3 a side, round 4 sides");
        assert_eq!(ring[0][1].len(), 4);
        // 兩列寬、四欄長的帶狀區：一條外輪廓，長邊經過每欄的角。
        let band = region_outlines(5, 4, |row, _| (1..3).contains(&row));
        assert_eq!(band.len(), 1);
        assert_eq!(
            band[0],
            [vec![(0, 1), (1, 1), (2, 1), (3, 1), (4, 1), (4, 2), (4, 3), (3, 3), (2, 3), (1, 3), (0, 3), (0, 2)]]
        );
        // 只在角上相觸的格子：兩個區域。
        assert_eq!(region_outlines(2, 2, |row, col| row == col).len(), 2);
        assert!(region_outlines(2, 2, |_, _| false).is_empty());
    }

    #[test]
    fn rows_follow_the_profile_and_stop_at_the_side_edge() {
        assert_eq!(row_edges(&[], 10.0, 5), [0.0, 1.0, 2.0, 3.0, 5.0, 10.0]);
        // 1+1+1+2+6+6+10+10+10+20+40+50+50+50+100 = 357，其後每列 100 米。
        assert_eq!(row_edges(&[], 500.0, 17).last(), Some(&500.0));
        assert_eq!(row_edges(&[40.0], 100.0, 3), [0.0, 40.0, 80.0, 100.0]);
    }

    #[test]
    fn ground_follows_the_profile_unless_sculpted() {
        let frames: Vec<Frame> =
            (0..=1).map(|i| Frame { point: [0.0, -10.0 * i as f32], right: [1.0, 0.0], height: 5.0 }).collect();
        let side = TerrainSide {
            size: 3.0,
            grid: QuadGrid {
                rows: 2,
                cols: 1,
                quads: vec![0, 0],
                offsets: vec![([1, 2], [3.0, -20.0, -10.0])],
                ..Default::default()
            },
        };
        let profile = TerrainProfile { steps: vec![1.0, 2.0], heights: vec![0.0, 1.0, 4.0] };
        let relief = Relief { profile: 1, coefficient: -2.0, height_offset: 0.5 };
        let ground = side_ground(&frames, 0.0, 1.0, &side, &relief, Some(&profile), [0.0, 5.0, 0.0]);
        assert_eq!(ground.vertex(0, 0), [0.0, 5.5, 0.0]);
        assert_eq!(ground.vertex(0, 1), [1.0, 5.0 - 2.0 + 0.5, 0.0]);
        assert_eq!(ground.vertex(0, 2), [3.0, 5.0 - 8.0 + 0.5, 0.0]);
        // 雕塑頂點：用存下來的、相對起始節點的位置。
        assert_eq!(ground.vertex(1, 2), [3.0, -15.0, -10.0]);
        // 左側的列向相反方向展開。
        let left = side_ground(&frames, 2.0, -1.0, &side, &relief, Some(&profile), [0.0, 5.0, 0.0]);
        assert_eq!(left.vertex(0, 1)[0], -3.0);
    }

    #[test]
    fn reads_materials_and_each_quads_main_material() {
        let mut data = Vec::new();
        data.extend(2u16.to_le_bytes());
        for token in [9u64, 42] {
            data.extend(token.to_le_bytes());
            data.extend(0u16.to_le_bytes());
        }
        data.extend(1u16.to_le_bytes());
        data.extend([255, 255, 255, 0]);
        let at_rows = data.len();
        data.extend(2u16.to_le_bytes()); // 列
        data.extend(1u16.to_le_bytes()); // 欄
        data.extend(2u32.to_le_bytes());
        data.extend([0x10, 0, 0, 0, 0x01, 0, 0, 0]);
        data.extend(0u32.to_le_bytes());
        data.extend(0u32.to_le_bytes());
        let grid = read_quad_grid(&mut Reader::new(&data)).unwrap();
        assert_eq!((grid.rows, grid.cols, grid.quads.as_slice()), (2, 1, &[0, 1][..]));
        assert_eq!((grid.material_at(0, 0), grid.material_at(1, 0)), (Some(9), Some(42)));
        assert_eq!(grid.material_at(2, 0), None);
        // 格子數與列乘欄對不上：拒絕，絕不按其列欄定大小。
        let mut lying = data.clone();
        lying[at_rows..at_rows + 4].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
        assert_eq!(
            read_quad_grid(&mut Reader::new(&lying)),
            Err(GridError::Quads { rows: u16::MAX, cols: u16::MAX, quads: 2 })
        );
    }

    #[test]
    fn finds_runs_of_a_material_in_each_column() {
        // 兩欄三列，逐欄存放：水（0）在第一欄的第 1–2 列、第二欄的第 0 列。
        let grid =
            QuadGrid { materials: vec![7, 3], rows: 3, cols: 2, quads: vec![1, 0, 0, 0, 1, 1], ..Default::default() };
        assert_eq!(grid.runs(|row, col| grid.material_at(row, col) == Some(7)), [(0, 1, 2), (1, 0, 0)]);
        assert_eq!(grid.runs(|row, col| grid.material_at(row, col) == Some(3)), [(0, 0, 0), (1, 1, 2)]);
    }

    #[test]
    fn degenerate_grids_stay_empty() {
        assert_eq!(row_edges(&[1.0], 10.0, 0), [0.0]);
        assert!(region_outlines(0, 0, |_, _| true).is_empty());
        let grid = QuadGrid::default();
        assert_eq!(grid.material_at(0, 0), None);
        assert!(grid.runs(|_, _| true).is_empty());
    }
}
