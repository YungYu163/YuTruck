//! 逐格保存的舊版海網格（分塊版出現之前的做法）：整個範圍每一格都保存。
//! 保留作對照，驗證分塊版找到的海與陸地逐格、逐點相同。

use std::collections::{HashMap, VecDeque};

use super::{Cell, Ground, Region, SeaOptions, Shape, group_holes, simplify_ring};
use crate::geometry::Point;
use crate::world_picture::WorldPicture;

// ── 逐格網格 ──

/// 逐格保存全部格的尋海網格（對照用）。
pub struct DenseGrid {
    pub origin: Point,
    pub cell: f32,
    pub width: usize,
    pub height: usize,
    pub cells: Vec<Cell>,
    pub regions: Vec<Region>,
}

// ── 私有輔助函數 ──

/// 封口距離換算成格數：向上取整，並封頂於 250 格（距離以 u8 儲存）。
fn seal_radius_cells(seal_metres: f32, cell_metres: f32) -> u8 {
    ((seal_metres / cell_metres).ceil() as u32).min(250) as u8
}

/// 區域判定：觸及網格邊緣者為海；被圍者則看其邊界中塗水所佔比例是否達標。
fn region_is_sea(region: &Region, water_share: f32) -> bool {
    let edge = region.water_edge + region.land_edge;
    region.open || (edge > 0 && region.water_edge as f32 >= water_share * edge as f32)
}

/// 等值線與一條格邊的交點位置（沿邊線性插值，比例夾於 0 至 1）。
fn crossing_on_edge(edge: (usize, usize, bool), start_value: f32, end_value: f32, level: f32) -> Point {
    let (x, y, vertical) = edge;
    let (x2, y2) = if vertical { (x, y + 1) } else { (x + 1, y) };
    let t = ((level - start_value) / (end_value - start_value)).clamp(0.0, 1.0);
    [x as f32 + t * (x2 as f32 - x as f32), y as f32 + t * (y2 as f32 - y as f32)]
}

/// 把場座標的環換算回地面座標（米）。
fn ring_to_world(ring: &[Point], origin: Point, cell: f32, offset: f32) -> Vec<Point> {
    ring.iter().map(|p| [origin[0] + (p[0] - offset) * cell, origin[1] + (p[1] - offset) * cell]).collect()
}

// ── 區域標籤 ──

const UNLABELLED: u8 = 0;
const LABEL_SEA: u8 = 1;
const LABEL_LAND: u8 = 2;

// ── 網格操作與尋海 ──

impl DenseGrid {
    /// 在 bounds（min x, min z, max x, max z）上建空格網格，格邊長 cell 米。
    pub fn new(bounds: [f32; 4], cell: f32) -> Self {
        let width = ((bounds[2] - bounds[0]) / cell).ceil() as usize;
        let height = ((bounds[3] - bounds[1]) / cell).ceil() as usize;
        Self {
            origin: [bounds[0], bounds[1]],
            cell,
            width,
            height,
            cells: vec![Cell::Empty; width * height],
            regions: Vec::new(),
        }
    }

    /// 讀取 (x, y) 格。
    pub fn at(&self, x: usize, y: usize) -> Cell {
        self.cells[y * self.width + x]
    }

    /// 以格中心判定，把多邊形填入 value（奇偶規則）。
    pub fn paint(&mut self, ring: &[Point], value: Cell) {
        self.paint_rings(&[ring], value);
    }

    /// 多環多邊形（外框加洞，奇偶規則）填入 value，以格中心判定。
    pub fn paint_rings<R: AsRef<[Point]>>(&mut self, rings: &[R], value: Cell) {
        let runs = self.runs(rings);
        self.fill(&runs, value);
    }

    /// 多環多邊形覆蓋的格，以每行連續段表示（cells 的索引）；
    /// 只計算不改網格，可一次算多個再填。
    pub fn runs<R: AsRef<[Point]>>(&self, rings: &[R]) -> Vec<std::ops::Range<usize>> {
        let mut runs = Vec::new();
        let to_grid_coords = |p: &Point| [(p[0] - self.origin[0]) / self.cell, (p[1] - self.origin[1]) / self.cell];
        let rings: Vec<Vec<[f32; 2]>> = rings
            .iter()
            .map(AsRef::as_ref)
            .filter(|ring| ring.len() >= 3)
            .map(|ring| ring.iter().map(to_grid_coords).collect())
            .collect();
        if rings.is_empty() {
            return runs;
        }
        let (min_y, max_y) =
            rings.iter().flatten().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p[1]), hi.max(p[1])));
        let first_row = (min_y - 0.5).ceil().max(0.0) as usize;
        let last_row = ((max_y - 0.5).floor() as isize).min(self.height as isize - 1);
        let mut scanline_crossings = Vec::new();
        for row in first_row as isize..=last_row {
            let y = row as f32 + 0.5;
            scanline_crossings.clear();
            for points in &rings {
                for i in 0..points.len() {
                    let (a, b) = (points[i], points[(i + 1) % points.len()]);
                    if (a[1] <= y) != (b[1] <= y) {
                        scanline_crossings.push(a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
                    }
                }
            }
            scanline_crossings.sort_by(f32::total_cmp);
            for pair in scanline_crossings.chunks_exact(2) {
                let start = (pair[0] - 0.5).ceil().max(0.0) as usize;
                let end = ((pair[1] - 0.5).floor() as isize).min(self.width as isize - 1);
                if end >= start as isize {
                    let at = row as usize * self.width;
                    runs.push(at + start..at + end as usize + 1);
                }
            }
        }
        runs
    }

    /// 把 runs 的格填入 value。
    pub fn fill(&mut self, runs: &[std::ops::Range<usize>], value: Cell) {
        for run in runs {
            self.cells[run.clone()].fill(value);
        }
    }

    fn adjacent_indices(&self, index: usize) -> [Option<usize>; 4] {
        let (x, y) = (index % self.width, index / self.width);
        [
            (x > 0).then(|| index - 1),
            (x + 1 < self.width).then(|| index + 1),
            (y > 0).then(|| index - self.width),
            (y + 1 < self.height).then(|| index + self.width),
        ]
    }

    /// 陸地與塗水畫入後，在空格中尋找外海並標記，記錄判定過的區域。
    pub fn find_sea(&mut self, options: SeaOptions) {
        self.find_sea_telling(options, &mut |_| {});
    }

    /// 同 find_sea，並以 progress 回報進度（0 至 1）。
    pub fn find_sea_telling(&mut self, options: SeaOptions, progress: &mut dyn FnMut(f32)) {
        if options.nearest {
            return self.resolve_by_nearest(options.world.as_deref().map(|world| (world, options.world_reach)), progress);
        }
        let cell_count = self.cells.len();
        let progress_stride = (cell_count / 100).max(1);

        let seal_cells = seal_radius_cells(options.seal, self.cell);
        let mut land_distance = vec![u8::MAX; cell_count];
        let mut work_queue: VecDeque<u32> = VecDeque::new();
        for (index, cell) in self.cells.iter().enumerate() {
            if *cell == Cell::Land {
                land_distance[index] = 0;
                work_queue.push_back(index as u32);
            }
        }
        while let Some(index) = work_queue.pop_front() {
            let index = index as usize;
            if land_distance[index] >= seal_cells {
                continue;
            }
            for next in self.adjacent_indices(index).into_iter().flatten() {
                if self.cells[next] == Cell::Empty && land_distance[next] == u8::MAX {
                    land_distance[next] = land_distance[index] + 1;
                    work_queue.push_back(next as u32);
                }
            }
        }
        let beyond_seal = |grid: &DenseGrid, index: usize| grid.cells[index] == Cell::Empty && land_distance[index] > seal_cells;
        progress(0.25);

        let mut cell_labels = vec![UNLABELLED; cell_count];
        for start in 0..cell_count {
            if start % progress_stride == 0 {
                progress(0.25 + 0.6 * start as f32 / cell_count as f32);
            }
            if !beyond_seal(self, start) || cell_labels[start] != UNLABELLED {
                continue;
            }
            let mut region = Region { cells: 0, water_edge: 0, land_edge: 0, open: false, sea: false };
            cell_labels[start] = LABEL_SEA;
            work_queue.push_back(start as u32);
            while let Some(index) = work_queue.pop_front() {
                region.cells += 1;
                let (x, y) = (index as usize % self.width, index as usize / self.width);
                if x == 0 || y == 0 || x + 1 == self.width || y + 1 == self.height {
                    region.open = true;
                }
                for next in self.adjacent_indices(index as usize).into_iter().flatten() {
                    if beyond_seal(self, next) {
                        if cell_labels[next] == UNLABELLED {
                            cell_labels[next] = LABEL_SEA;
                            work_queue.push_back(next as u32);
                        }
                    } else if self.cells[next] == Cell::Water {
                        region.water_edge += 1;
                    } else {
                        region.land_edge += 1;
                    }
                }
            }
            region.sea = region_is_sea(&region, options.water_edge);
            if !region.sea {
                cell_labels[start] = LABEL_LAND;
                work_queue.push_back(start as u32);
                while let Some(index) = work_queue.pop_front() {
                    for next in self.adjacent_indices(index as usize).into_iter().flatten() {
                        if cell_labels[next] == LABEL_SEA && beyond_seal(self, next) {
                            cell_labels[next] = LABEL_LAND;
                            work_queue.push_back(next as u32);
                        }
                    }
                }
            }
            self.regions.push(region);
        }
        drop(land_distance);
        progress(0.85);

        let mut growth_steps = vec![u8::MAX; cell_count];
        for index in 0..cell_count {
            if cell_labels[index] == LABEL_SEA {
                self.cells[index] = Cell::Sea;
                growth_steps[index] = 0;
            }
        }

        let touches_empty =
            |index: usize| self.adjacent_indices(index).into_iter().flatten().any(|next| self.cells[next] == Cell::Empty);
        let growth_seeds = (0..cell_count).filter(|&index| self.cells[index] == Cell::Sea && growth_steps[index] == 0 && touches_empty(index));
        work_queue.extend(growth_seeds.map(|index| index as u32));
        drop(cell_labels);
        while let Some(index) = work_queue.pop_front() {
            let index = index as usize;
            if growth_steps[index] > seal_cells {
                continue;
            }
            for next in self.adjacent_indices(index).into_iter().flatten() {
                if self.cells[next] == Cell::Empty {
                    self.cells[next] = Cell::Sea;
                    growth_steps[next] = growth_steps[index] + 1;
                    work_queue.push_back(next as u32);
                }
            }
        }
        progress(1.0);
    }

    fn resolve_by_nearest(&mut self, world: Option<(&WorldPicture, f32)>, progress: &mut dyn FnMut(f32)) {
        const NONE: u8 = 0;
        const LAND: u8 = 1;
        const WATER: u8 = 2;
        let cell_count = self.cells.len();
        let mut nearest_kind = vec![NONE; cell_count];
        let mut work_queue: VecDeque<u32> = VecDeque::new();
        for (index, cell) in self.cells.iter().enumerate() {
            let kind = match cell {
                Cell::Land => LAND,
                Cell::Water => WATER,
                _ => continue,
            };
            nearest_kind[index] = kind;
            work_queue.push_back(index as u32);
        }
        progress(0.2);
        let progress_stride = (cell_count / 100).max(1);
        let mut reached_count = 0usize;
        while let Some(index) = work_queue.pop_front() {
            let index = index as usize;
            reached_count += 1;
            if reached_count.is_multiple_of(progress_stride) {
                progress(0.2 + 0.7 * reached_count as f32 / cell_count as f32);
            }
            for next in self.adjacent_indices(index).into_iter().flatten() {
                if self.cells[next] == Cell::Empty && nearest_kind[next] == NONE {
                    nearest_kind[next] = nearest_kind[index];
                    work_queue.push_back(next as u32);
                }
            }
        }
        let Some((world, reach)) = world else {
            for (cell, kind) in self.cells.iter_mut().zip(&nearest_kind) {
                if *cell == Cell::Empty && *kind != LAND {
                    *cell = Cell::Sea;
                }
            }
            progress(1.0);
            return;
        };

        let mut may_be_sea = vec![false; cell_count];
        let mut growth_seeds: Vec<u32> = Vec::new();
        for (index, cell) in self.cells.iter().enumerate() {
            if *cell != Cell::Empty {
                continue;
            }
            let [x, z] = self.cell_centre(index);
            let open = world.deep_sea(x, z, reach);
            may_be_sea[index] = open
                || match nearest_kind[index] {
                    WATER => world.sea_within(x, z, reach),
                    NONE => world.sea_at(x, z),
                    _ => false,
                };
            if open {
                growth_seeds.push(index as u32);
            }
        }
        progress(0.95);

        let mut reached = vec![false; cell_count];
        for &seed in &growth_seeds {
            reached[seed as usize] = true;
        }
        let mut stack = growth_seeds;
        while let Some(index) = stack.pop() {
            for next in self.adjacent_indices(index as usize).into_iter().flatten() {
                if !reached[next] && (may_be_sea[next] || self.cells[next] == Cell::Water) {
                    reached[next] = true;
                    stack.push(next as u32);
                }
            }
        }
        for (cell, reached) in self.cells.iter_mut().zip(&reached) {
            if *cell == Cell::Empty && *reached {
                *cell = Cell::Sea;
            }
        }
        progress(1.0);
    }

    fn cell_centre(&self, index: usize) -> Point {
        let (x, y) = (index % self.width, index / self.width);
        [self.origin[0] + (x as f32 + 0.5) * self.cell, self.origin[1] + (y as f32 + 0.5) * self.cell]
    }
}

// ── 入口與陸地輪廓 ──

/// 在 bounds 內就 ground 尋海。
pub fn fill(ground: &Ground, bounds: [f32; 4], options: SeaOptions) -> DenseGrid {
    let mut grid = DenseGrid::new(bounds, options.cell);
    for ring in &ground.land {
        grid.paint(ring, Cell::Land);
    }
    for ring in &ground.water {
        grid.paint(ring, Cell::Water);
    }
    grid.find_sea(options);
    grid
}

/// 陸地（海未填滿處）的平滑形狀：格值輕微模糊後於半強度描繪，
/// 容差 tolerance 米內多餘的點會刪去；網格以外視為海。
pub fn land_shapes(grid: &DenseGrid, tolerance: f32) -> Vec<Shape> {
    land_shapes_telling(grid, tolerance, &mut |_| {})
}

/// 同 land_shapes，並以 progress 回報進度（0 至 1）。
pub fn land_shapes_telling(grid: &DenseGrid, tolerance: f32, progress: &mut dyn FnMut(f32)) -> Vec<Shape> {
    outline_land(grid, tolerance, false, progress)
}

/// 同 land_shapes_telling，但邊緣陸地向外延一格，
/// 與範圍外陸地相接而不留海的細縫。
pub fn land_shapes_carried_on(grid: &DenseGrid, tolerance: f32, progress: &mut dyn FnMut(f32)) -> Vec<Shape> {
    outline_land(grid, tolerance, true, progress)
}

// ── 陸地描繪 ──

fn outline_land(grid: &DenseGrid, tolerance: f32, extend_edge_land: bool, progress: &mut dyn FnMut(f32)) -> Vec<Shape> {
    let padding = if extend_edge_land { 2 } else { 1 };
    let (w, h) = (grid.width + 2 * padding, grid.height + 2 * padding);
    let progress_stride = (grid.height / 100).max(1);

    let is_land = |nx: isize, ny: isize| {
        let (width, height) = (grid.width as isize, grid.height as isize);
        let reach = if extend_edge_land { 1 } else { 0 };
        if nx < -reach || ny < -reach || nx >= width + reach || ny >= height + reach {
            return false;
        }
        grid.at(nx.clamp(0, width - 1) as usize, ny.clamp(0, height - 1) as usize) != Cell::Sea
    };

    let mut strength_field = vec![0u8; w * h];
    let reach = padding as isize - 1;
    for y in -reach..grid.height as isize + reach {
        if y % progress_stride as isize == 0 {
            progress(0.4 * y.max(0) as f32 / grid.height.max(1) as f32);
        }
        for x in -reach..grid.width as isize + reach {
            let mut sum = 0;
            for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (0, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                sum += is_land(x + dx, y + dy) as u8;
            }
            strength_field[(y + padding as isize) as usize * w + (x + padding as isize) as usize] = sum;
        }
    }
    progress(0.4);
    let rings = marching_squares(&strength_field, w, h, 4.5);
    progress(0.9);
    let origin_offset = padding as f32 - 0.5;
    let rings = rings
        .into_iter()
        .map(|ring| {
            let ring: Vec<Point> = ring_to_world(&ring, grid.origin, grid.cell, origin_offset);
            simplify_ring(&ring, tolerance)
        })
        .filter(|ring| ring.len() >= 3)
        .collect();
    let shapes = group_holes(rings);
    progress(1.0);
    shapes
}

// ── 等值線描繪 ──

fn marching_squares<T: Copy + Into<f32>>(field: &[T], w: usize, h: usize, level: f32) -> Vec<Vec<Point>> {
    type CrossingKey = (usize, usize, bool);
    let field_value = |x: usize, y: usize| field[y * w + x].into();
    let crossing_at = |(x, y, vertical): CrossingKey| -> Point {
        let (x2, y2) = if vertical { (x, y + 1) } else { (x + 1, y) };
        crossing_on_edge((x, y, vertical), field_value(x, y), field_value(x2, y2), level)
    };
    let mut next: HashMap<CrossingKey, CrossingKey> = HashMap::new();
    for y in 0..h - 1 {
        for x in 0..w - 1 {
            let corner_values = [field_value(x, y), field_value(x + 1, y), field_value(x + 1, y + 1), field_value(x, y + 1)];
            let edge_keys: [CrossingKey; 4] = [(x, y, false), (x + 1, y, true), (x, y + 1, false), (x, y, true)];
            let is_inside = corner_values.map(|v| v > level);

            let mut exit_edges = Vec::new();
            let mut entry_edges = Vec::new();
            for i in 0..4 {
                match (is_inside[i], is_inside[(i + 1) % 4]) {
                    (true, false) => exit_edges.push(i),
                    (false, true) => entry_edges.push(i),
                    _ => {}
                }
            }
            match exit_edges.len() {
                1 => {
                    next.insert(edge_keys[exit_edges[0]], edge_keys[entry_edges[0]]);
                }
                2 => {
                    let saddle_centre = corner_values.iter().sum::<f32>() / 4.0 > level;
                    for &exit in &exit_edges {
                        let entry = if saddle_centre { (exit + 1) % 4 } else { (exit + 3) % 4 };
                        next.insert(edge_keys[exit], edge_keys[entry]);
                    }
                }
                _ => {}
            }
        }
    }
    let mut rings = Vec::new();

    let mut starting_nodes: Vec<CrossingKey> = next.keys().copied().collect();
    starting_nodes.sort_unstable();
    for start in starting_nodes {
        if !next.contains_key(&start) {
            continue;
        }
        let mut ring = Vec::new();
        let mut edge = start;
        while let Some(following) = next.remove(&edge) {
            ring.push(crossing_at(edge));
            edge = following;
        }
        rings.push(ring);
    }
    rings
}

// ── 測試 ──

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_grid_paints_nothing_and_traces_no_land() {
        let mut grid = DenseGrid::new([0.0, 0.0, 100.0, 100.0], 10.0);
        grid.paint(&[], Cell::Land);
        grid.paint(&[[10.0, 10.0], [20.0, 20.0]], Cell::Land);
        assert!(grid.cells.iter().all(|c| *c == Cell::Empty));
        // 全空網格尋海後全為海，陸地描繪無形狀。
        grid.find_sea(SeaOptions::default());
        assert!(grid.cells.iter().all(|c| *c == Cell::Sea));
        assert!(land_shapes(&grid, 1.0).is_empty());
    }
}
