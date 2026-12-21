//! 外海判定。遊戲只沿道路走廊建地面，走廊之間是空地；海上空地顯示平坦水面，
//! 海岸處地面塗有水帶。故外海是塗水帶以外的空地，內陸道路之間的空隙則不是。
//!
//! 做法（在覆蓋範圍的網格上）：
//! 1. 畫入陸地（地形、道路、路口、地圖區域）與塗水；
//! 2. 陸地按 [`SeaOptions::seal`] 外擴，封閉走廊未畫出的缺口，免內陸空隙漏入海；
//! 3. 餘下空地分成區域：觸及地圖邊緣者為海；被圍者若其邊界有足夠比例是塗水
//!    （海岸、湖岸全程塗水，內陸空隙只碰到河的末端）亦為海；
//! 4. 海向外擴帶回填，但不越過陸地。
//!
//! 網格以分塊保存（[`SeaGrid`]），只保存有內容的分塊：地圖相距甚遠時
//! （玩家記錄達 1,561 × 1,389 km）格數以十億計，絕大部分是之間的海。

use std::collections::{HashMap, VecDeque};

use crate::geometry::Point;
use crate::world_picture::WorldPicture;

#[cfg(test)]
mod dense;

// ── 公開型別 ──

/// 網格一格所載的內容。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Cell {
    Empty,
    Land,
    Water,
    Sea,
}

/// 測試用地形：陸地與塗水形狀（地面座標，米）。
#[cfg(test)]
#[derive(Debug, Default)]
pub struct Ground {
    pub land: Vec<Vec<Point>>,
    pub water: Vec<Vec<Point>>,
}

/// 尋海參數。
#[derive(Clone, Debug)]
pub struct SeaOptions {
    pub cell: f32,
    pub seal: f32,
    pub water_edge: f32,
    pub nearest: bool,
    pub world: Option<std::sync::Arc<WorldPicture>>,
    pub world_reach: f32,
}

/// 與遊戲世界圖像對照時的容許距離（米）：圖像海岸約準確至一公里內，
/// 塗水海岸與圖像海面在此距離內相接。
pub const WORLD_REACH: f32 = 2000.0;

impl Default for SeaOptions {
    fn default() -> Self {
        Self { cell: 10.0, seal: 80.0, water_edge: 0.25, nearest: false, world: None, world_reach: WORLD_REACH }
    }
}

/// 一塊空地及其判定結果，供核對分類。
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub cells: usize,
    pub water_edge: usize,
    pub land_edge: usize,
    pub open: bool,
    pub sea: bool,
}

/// 多邊形：外框與其內的洞（陸地內的海：湖泊、封閉海灣）。
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub outline: Vec<Point>,
    pub holes: Vec<Vec<Point>>,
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
fn crossing_on_edge(edge: CrossingKey, start_value: f32, end_value: f32, level: f32) -> Point {
    let (x, y, vertical) = edge;
    let (x2, y2) = if vertical { (x, y + 1) } else { (x + 1, y) };
    let t = ((level - start_value) / (end_value - start_value)).clamp(0.0, 1.0);
    [x as f32 + t * (x2 as f32 - x as f32), y as f32 + t * (y2 as f32 - y as f32)]
}

/// 把場座標的環換算回地面座標（米）。
fn ring_to_world(ring: &[Point], origin: Point, cell: f32, offset: f32) -> Vec<Point> {
    ring.iter().map(|p| [origin[0] + (p[0] - offset) * cell, origin[1] + (p[1] - offset) * cell]).collect()
}

/// 環上離首點最遠的點的索引，作化簡時的切分點（同距時取後出現者，與 max_by 一致）。
fn split_index(ring: &[Point]) -> usize {
    (1..ring.len())
        .max_by(|&a, &b| squared_distance(ring[0], ring[a]).total_cmp(&squared_distance(ring[0], ring[b])))
        .unwrap_or(1)
}

// ── 分塊常數與鄰接分類 ──

const TILE_EDGE: usize = 64;
const TILE_SHIFT: u32 = 6;
const TILE_CELLS: usize = TILE_EDGE * TILE_EDGE;

const UNBUILT: u32 = u32::MAX;

const TILE_CAP: usize = 1 << (31 - 2 * TILE_SHIFT);

// ── 分塊網格 ──

/// 分塊儲存的尋海網格：有內容的分塊才逐格保存（已建），
/// 其餘整塊同一值。地圖相距甚遠時絕大部分是海，分塊可免逐格保存數十億格。
pub struct SeaGrid {
    pub origin: Point,
    pub cell: f32,
    pub width: usize,
    pub height: usize,
    tiles_across: usize,
    tiles_down: usize,
    tile_slots: Vec<u32>,
    built_cells: Vec<Cell>,
    built_tiles: Vec<u32>,
    uniform: Vec<Cell>,
    pub regions: Vec<Region>,
}

const UNLABELLED: u8 = 0;
const LABEL_SEA: u8 = 1;
const LABEL_LAND: u8 = 2;

const TILE_NODE: u32 = 1 << 31;

enum Adjacency {
    Open(u32),
    PaintedWater,
    Barrier,
}

impl SeaGrid {
    /// 描繪形狀可達的範圍（min x, min z, max x, max z）：網格再外半格。
    pub fn traced_bounds(&self) -> [f32; 4] {
        let half = self.cell / 2.0;
        let [x, z] = self.origin;
        [x - half, z - half, x + self.width as f32 * self.cell + half, z + self.height as f32 * self.cell + half]
    }

    /// 在 bounds（min x, min z, max x, max z）上建空格網格，格邊長 cell 米。
    pub fn new(bounds: [f32; 4], cell: f32) -> Self {
        let width = ((bounds[2] - bounds[0]) / cell).ceil() as usize;
        let height = ((bounds[3] - bounds[1]) / cell).ceil() as usize;
        Self::sized([bounds[0], bounds[1]], cell, width, height)
    }

    /// 以指定格數建網格（格數由外部決定時用，避免由 bounds 推算差一格）。
    pub fn sized(origin: Point, cell: f32, width: usize, height: usize) -> Self {
        let (tiles_across, tiles_down) = (width.div_ceil(TILE_EDGE), height.div_ceil(TILE_EDGE));
        Self {
            origin,
            cell,
            width,
            height,
            tiles_across,
            tiles_down,
            tile_slots: vec![UNBUILT; tiles_across * tiles_down],
            built_cells: Vec::new(),
            built_tiles: Vec::new(),
            uniform: vec![Cell::Empty; tiles_across * tiles_down],
            regions: Vec::new(),
        }
    }

    fn tile_index(&self, x: usize, y: usize) -> usize {
        (y >> TILE_SHIFT) * self.tiles_across + (x >> TILE_SHIFT)
    }

    fn offset_in_tile(x: usize, y: usize) -> usize {
        ((y & (TILE_EDGE - 1)) << TILE_SHIFT) | (x & (TILE_EDGE - 1))
    }

    fn tile_origin(&self, tile: usize) -> (usize, usize) {
        ((tile % self.tiles_across) << TILE_SHIFT, (tile / self.tiles_across) << TILE_SHIFT)
    }

    fn tile_extent(&self, tile: usize) -> (usize, usize) {
        let (x, y) = self.tile_origin(tile);
        ((self.width - x).min(TILE_EDGE), (self.height - y).min(TILE_EDGE))
    }

    fn built_index_at(&mut self, x: usize, y: usize) -> usize {
        let tile = self.tile_index(x, y);
        self.materialise(tile) * TILE_CELLS + Self::offset_in_tile(x, y)
    }

    fn materialise(&mut self, tile: usize) -> usize {
        if self.tile_slots[tile] == UNBUILT {
            assert!(
                self.built_tiles.len() < TILE_CAP,
                "the map's too big to find its sea in: more than {} cells of ground",
                TILE_CAP * TILE_CELLS
            );
            self.tile_slots[tile] = self.built_tiles.len() as u32;
            self.built_tiles.push(tile as u32);
            self.built_cells.extend(std::iter::repeat_n(self.uniform[tile], TILE_CELLS));
        }
        self.tile_slots[tile] as usize
    }

    fn built_coords(&self, at: usize) -> (usize, usize) {
        let (x, y) = self.tile_origin(self.built_tiles[at / TILE_CELLS] as usize);
        let offset = at % TILE_CELLS;
        (x + (offset & (TILE_EDGE - 1)), y + (offset >> TILE_SHIFT))
    }

    fn within_bounds(&self, at: usize) -> bool {
        let (x, y) = self.built_coords(at);
        x < self.width && y < self.height
    }

    fn existing_index(&self, x: usize, y: usize) -> Option<usize> {
        let slot = self.tile_slots[self.tile_index(x, y)];
        (slot != UNBUILT).then(|| slot as usize * TILE_CELLS + Self::offset_in_tile(x, y))
    }

    /// 讀取 (x, y) 格。
    pub fn at(&self, x: usize, y: usize) -> Cell {
        let tile = self.tile_index(x, y);
        match self.tile_slots[tile] {
            UNBUILT => self.uniform[tile],
            slot => self.built_cells[slot as usize * TILE_CELLS + Self::offset_in_tile(x, y)],
        }
    }

    /// 把 (x, y) 格設為 value。
    pub fn set(&mut self, x: usize, y: usize, value: Cell) {
        let tile = self.tile_index(x, y);
        if self.tile_slots[tile] == UNBUILT && self.uniform[tile] == value {
            return;
        }
        let at = self.built_index_at(x, y);
        self.built_cells[at] = value;
    }

    /// 地面 (x, z) 處是否為水：塗水或外海。
    pub fn water_at(&self, x: f32, z: f32) -> bool {
        let (col, row) = (((x - self.origin[0]) / self.cell).floor(), ((z - self.origin[1]) / self.cell).floor());
        let is_inside = col >= 0.0 && row >= 0.0 && (col as usize) < self.width && (row as usize) < self.height;
        is_inside && matches!(self.at(col as usize, row as usize), Cell::Water | Cell::Sea)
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

    /// 多環多邊形覆蓋的格，以每行連續段表示（y × width + x）；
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

    /// 把 runs 的格填入 value；整塊已是 value 的分塊不逐格建。
    pub fn fill(&mut self, runs: &[std::ops::Range<usize>], value: Cell) {
        for run in runs {
            let y = run.start / self.width;
            let (mut x, end) = (run.start % self.width, run.end - y * self.width);
            while x < end {
                let tile = self.tile_index(x, y);
                let stop = (((x >> TILE_SHIFT) + 1) << TILE_SHIFT).min(end);
                if self.tile_slots[tile] != UNBUILT || self.uniform[tile] != value {
                    let at = self.built_index_at(x, y);
                    self.built_cells[at..at + (stop - x)].fill(value);
                }
                x = stop;
            }
        }
    }

    fn adjacent_cells(&self, x: usize, y: usize) -> [Option<(usize, usize)>; 4] {
        [
            (x > 0).then(|| (x - 1, y)),
            (x + 1 < self.width).then(|| (x + 1, y)),
            (y > 0).then(|| (x, y - 1)),
            (y + 1 < self.height).then(|| (x, y + 1)),
        ]
    }

    /// 陸地與塗水畫入後，在空格中尋找外海並標記，記錄判定過的區域。
    #[cfg(test)]
    pub fn find_sea(&mut self, options: SeaOptions) {
        self.find_sea_telling(options, &mut |_| {});
    }

    /// 同 find_sea，並以 progress 回報進度（0 至 1）。
    pub fn find_sea_telling(&mut self, options: SeaOptions, progress: &mut dyn FnMut(f32)) {
        if options.nearest {
            return self.resolve_by_nearest(options.world.as_deref().map(|world| (world, options.world_reach)), progress);
        }

        let seal_cells = seal_radius_cells(options.seal, self.cell);
        let mut land_distance = vec![u8::MAX; self.built_cells.len()];
        let mut work_queue: VecDeque<u32> = VecDeque::new();
        for slot in 0..self.built_tiles.len() {
            let (w, h) = self.tile_extent(self.built_tiles[slot] as usize);
            for tile_offset in (0..h).flat_map(|y| (0..w).map(move |x| (y << TILE_SHIFT) | x)) {
                let at = slot * TILE_CELLS + tile_offset;
                if self.built_cells[at] == Cell::Land {
                    land_distance[at] = 0;
                    work_queue.push_back(at as u32);
                }
            }
        }
        while let Some(at) = work_queue.pop_front() {
            let at = at as usize;
            if land_distance[at] >= seal_cells {
                continue;
            }
            let (x, y) = self.built_coords(at);
            for (nx, ny) in self.adjacent_cells(x, y).into_iter().flatten() {
                let next = self.built_index_at(nx, ny);
                land_distance.resize(self.built_cells.len(), u8::MAX);
                if self.built_cells[next] == Cell::Empty && land_distance[next] == u8::MAX {
                    land_distance[next] = land_distance[at] + 1;
                    work_queue.push_back(next as u32);
                }
            }
        }
        progress(0.25);

        let beyond_seal = |grid: &SeaGrid, at: usize| grid.built_cells[at] == Cell::Empty && land_distance[at] > seal_cells;
        let mut cell_labels = vec![UNLABELLED; self.built_cells.len()];
        let mut tile_labels = vec![UNLABELLED; self.tile_slots.len()];
        let starting_nodes = (0..self.built_cells.len() as u32)
            .filter(|&at| self.within_bounds(at as usize))
            .chain((0..self.tile_slots.len()).filter(|&tile| self.tile_slots[tile] == UNBUILT).map(|b| TILE_NODE | b as u32));
        let progress_stride = (self.built_cells.len() / 100).max(1);
        let label = |cell_labels: &mut Vec<u8>, tile_labels: &mut Vec<u8>, node: u32, value: u8| {
            if node & TILE_NODE != 0 {
                tile_labels[(node & !TILE_NODE) as usize] = value;
            } else {
                cell_labels[node as usize] = value;
            }
        };
        let label_of = |cell_labels: &Vec<u8>, tile_labels: &Vec<u8>, node: u32| {
            if node & TILE_NODE != 0 { tile_labels[(node & !TILE_NODE) as usize] } else { cell_labels[node as usize] }
        };
        let mut pending_adjacency: Vec<Adjacency> = Vec::new();
        let mut regions: Vec<Region> = Vec::new();
        for (index, start) in starting_nodes.enumerate() {
            if index % progress_stride == 0 {
                progress(0.25 + 0.6 * (index as f32 / self.built_cells.len().max(1) as f32).min(1.0));
            }
            if start & TILE_NODE == 0 && !beyond_seal(self, start as usize) {
                continue;
            }
            if label_of(&cell_labels, &tile_labels, start) != UNLABELLED {
                continue;
            }
            let mut region = Region { cells: 0, water_edge: 0, land_edge: 0, open: false, sea: false };
            label(&mut cell_labels, &mut tile_labels, start, LABEL_SEA);
            work_queue.push_back(start);
            while let Some(node) = work_queue.pop_front() {
                let (cell_count, open) = self.node_extent(node);
                region.cells += cell_count;
                region.open |= open;
                self.collect_adjacency(node, &|at| beyond_seal(self, at), &mut pending_adjacency);
                for next in pending_adjacency.drain(..) {
                    match next {
                        Adjacency::Open(next) => {
                            if label_of(&cell_labels, &tile_labels, next) == UNLABELLED {
                                label(&mut cell_labels, &mut tile_labels, next, LABEL_SEA);
                                work_queue.push_back(next);
                            }
                        }
                        Adjacency::PaintedWater => region.water_edge += 1,
                        Adjacency::Barrier => region.land_edge += 1,
                    }
                }
            }
            region.sea = region_is_sea(&region, options.water_edge);
            if !region.sea {
                label(&mut cell_labels, &mut tile_labels, start, LABEL_LAND);
                work_queue.push_back(start);
                while let Some(node) = work_queue.pop_front() {
                    self.collect_adjacency(node, &|at| beyond_seal(self, at), &mut pending_adjacency);
                    for next in pending_adjacency.drain(..) {
                        if let Adjacency::Open(next) = next
                            && label_of(&cell_labels, &tile_labels, next) == LABEL_SEA
                        {
                            label(&mut cell_labels, &mut tile_labels, next, LABEL_LAND);
                            work_queue.push_back(next);
                        }
                    }
                }
            }
            regions.push(region);
        }
        self.regions.extend(regions);
        drop(land_distance);
        progress(0.85);

        let mut growth_steps = vec![u8::MAX; self.built_cells.len()];
        for at in 0..self.built_cells.len() {
            if cell_labels[at] == LABEL_SEA {
                self.built_cells[at] = Cell::Sea;
                growth_steps[at] = 0;
            }
        }
        for ((uniform_cell, slot), region) in self.uniform.iter_mut().zip(&self.tile_slots).zip(&tile_labels) {
            if *slot == UNBUILT && *region == LABEL_SEA {
                *uniform_cell = Cell::Sea;
            }
        }
        drop(cell_labels);
        drop(tile_labels);

        let touches_empty = |grid: &SeaGrid, at: usize| {
            let (x, y) = grid.built_coords(at);
            grid.adjacent_cells(x, y).into_iter().flatten().any(|(nx, ny)| grid.at(nx, ny) == Cell::Empty)
        };
        let growth_seeds: Vec<u32> = (0..self.built_cells.len())
            .filter(|&at| self.within_bounds(at) && self.built_cells[at] == Cell::Sea && growth_steps[at] == 0 && touches_empty(self, at))
            .map(|at| at as u32)
            .collect();
        work_queue.extend(growth_seeds);
        let mut neighbour_tile: Vec<u32> = Vec::new();
        for at in 0..self.built_cells.len() {
            if self.within_bounds(at) && self.built_cells[at] == Cell::Empty {
                let (x, y) = self.built_coords(at);
                let by_sea = self.adjacent_cells(x, y).into_iter().flatten().any(|(nx, ny)| {
                    let tile = self.tile_index(nx, ny);
                    self.tile_slots[tile] == UNBUILT && self.uniform[tile] == Cell::Sea
                });
                if by_sea {
                    neighbour_tile.push(at as u32);
                }
            }
        }
        for at in neighbour_tile {
            self.built_cells[at as usize] = Cell::Sea;
            growth_steps[at as usize] = 1;
            work_queue.push_back(at);
        }
        while let Some(at) = work_queue.pop_front() {
            let at = at as usize;
            if growth_steps[at] > seal_cells {
                continue;
            }
            let (x, y) = self.built_coords(at);
            for (nx, ny) in self.adjacent_cells(x, y).into_iter().flatten() {
                if self.at(nx, ny) == Cell::Empty {
                    let next = self.built_index_at(nx, ny);
                    growth_steps.resize(self.built_cells.len(), u8::MAX);
                    self.built_cells[next] = Cell::Sea;
                    growth_steps[next] = growth_steps[at] + 1;
                    work_queue.push_back(next as u32);
                }
            }
        }
        progress(1.0);
    }

    fn node_extent(&self, node: u32) -> (usize, bool) {
        if node & TILE_NODE != 0 {
            let tile = (node & !TILE_NODE) as usize;
            let ((x, y), (w, h)) = (self.tile_origin(tile), self.tile_extent(tile));
            (w * h, x == 0 || y == 0 || x + w == self.width || y + h == self.height)
        } else {
            let (x, y) = self.built_coords(node as usize);
            (1, x == 0 || y == 0 || x + 1 == self.width || y + 1 == self.height)
        }
    }

    fn collect_adjacency(&self, node: u32, beyond_seal: &dyn Fn(usize) -> bool, out: &mut Vec<Adjacency>) {
        let what = |at: usize| {
            if beyond_seal(at) {
                Adjacency::Open(at as u32)
            } else if self.built_cells[at] == Cell::Water {
                Adjacency::PaintedWater
            } else {
                Adjacency::Barrier
            }
        };
        if node & TILE_NODE == 0 {
            let (x, y) = self.built_coords(node as usize);
            for (nx, ny) in self.adjacent_cells(x, y).into_iter().flatten() {
                out.push(match self.existing_index(nx, ny) {
                    Some(at) => what(at),
                    None => Adjacency::Open(TILE_NODE | self.tile_index(nx, ny) as u32),
                });
            }
            return;
        }
        let tile = (node & !TILE_NODE) as usize;
        let ((x0, y0), (w, h)) = (self.tile_origin(tile), self.tile_extent(tile));
        let (bx, by) = (tile % self.tiles_across, tile / self.tiles_across);

        let sides = [
            (bx > 0).then(|| (tile - 1, (0..h).map(|i| (x0 - 1, y0 + i)).collect::<Vec<_>>())),
            (bx + 1 < self.tiles_across).then(|| (tile + 1, (0..h).map(|i| (x0 + w, y0 + i)).collect())),
            (by > 0).then(|| (tile - self.tiles_across, (0..w).map(|i| (x0 + i, y0 - 1)).collect())),
            (by + 1 < self.tiles_down).then(|| (tile + self.tiles_across, (0..w).map(|i| (x0 + i, y0 + h)).collect())),
        ];
        for (neighbour_tile, side_cells) in sides.into_iter().flatten() {
            if self.tile_slots[neighbour_tile] == UNBUILT {
                out.push(Adjacency::Open(TILE_NODE | neighbour_tile as u32));
            } else {
                for (cx, cy) in side_cells {
                    if let Some(at) = self.existing_index(cx, cy) {
                        out.push(what(at));
                    }
                }
            }
        }
    }

    fn resolve_by_nearest(&mut self, world: Option<(&WorldPicture, f32)>, progress: &mut dyn FnMut(f32)) {
        const NONE: u8 = 0;
        const LAND: u8 = 1;
        const WATER: u8 = 2;
        for tile in 0..self.tile_slots.len() {
            self.materialise(tile);
        }
        let (width, height, tiles_across) = (self.width, self.height, self.tiles_across);
        let grid_order = move || (0..height).flat_map(move |y| (0..width).map(move |x| (x, y)));

        let tile_slots_copy = self.tile_slots.clone();
        let index_of = move |x: usize, y: usize| {
            tile_slots_copy[(y >> TILE_SHIFT) * tiles_across + (x >> TILE_SHIFT)] as usize * TILE_CELLS + Self::offset_in_tile(x, y)
        };
        let cell_count = width * height;
        let mut nearest_kind = vec![NONE; self.built_cells.len()];
        let mut work_queue: VecDeque<u32> = VecDeque::new();
        for (x, y) in grid_order() {
            let at = index_of(x, y);
            let kind = match self.built_cells[at] {
                Cell::Land => LAND,
                Cell::Water => WATER,
                _ => continue,
            };
            nearest_kind[at] = kind;
            work_queue.push_back(at as u32);
        }
        progress(0.2);
        let progress_stride = (cell_count / 100).max(1);
        let mut reached_count = 0usize;
        while let Some(at) = work_queue.pop_front() {
            let at = at as usize;
            reached_count += 1;
            if reached_count.is_multiple_of(progress_stride) {
                progress(0.2 + 0.7 * reached_count as f32 / cell_count as f32);
            }
            let (x, y) = self.built_coords(at);
            for (nx, ny) in self.adjacent_cells(x, y).into_iter().flatten() {
                let next = index_of(nx, ny);
                if self.built_cells[next] == Cell::Empty && nearest_kind[next] == NONE {
                    nearest_kind[next] = nearest_kind[at];
                    work_queue.push_back(next as u32);
                }
            }
        }
        let Some((world, reach)) = world else {
            for (x, y) in grid_order() {
                let at = index_of(x, y);
                if self.built_cells[at] == Cell::Empty && nearest_kind[at] != LAND {
                    self.built_cells[at] = Cell::Sea;
                }
            }
            progress(1.0);
            return;
        };

        let mut may_be_sea = vec![false; self.built_cells.len()];
        let mut growth_seeds: Vec<u32> = Vec::new();
        for (x, y) in grid_order() {
            let at = index_of(x, y);
            if self.built_cells[at] != Cell::Empty {
                continue;
            }
            let [cx, cz] = self.cell_centre(x, y);
            let open = world.deep_sea(cx, cz, reach);
            may_be_sea[at] = open
                || match nearest_kind[at] {
                    WATER => world.sea_within(cx, cz, reach),
                    NONE => world.sea_at(cx, cz),
                    _ => false,
                };
            if open {
                growth_seeds.push(at as u32);
            }
        }
        progress(0.95);

        let mut reached = vec![false; self.built_cells.len()];
        for &seed in &growth_seeds {
            reached[seed as usize] = true;
        }
        let mut stack = growth_seeds;
        while let Some(at) = stack.pop() {
            let (x, y) = self.built_coords(at as usize);
            for (nx, ny) in self.adjacent_cells(x, y).into_iter().flatten() {
                let next = index_of(nx, ny);
                if !reached[next] && (may_be_sea[next] || self.built_cells[next] == Cell::Water) {
                    reached[next] = true;
                    stack.push(next as u32);
                }
            }
        }
        for (x, y) in grid_order() {
            let at = index_of(x, y);
            if self.built_cells[at] == Cell::Empty && reached[at] {
                self.built_cells[at] = Cell::Sea;
            }
        }
        progress(1.0);
    }

    fn cell_centre(&self, x: usize, y: usize) -> Point {
        [self.origin[0] + (x as f32 + 0.5) * self.cell, self.origin[1] + (y as f32 + 0.5) * self.cell]
    }
}

// ── 測試入口與陸地輪廓 ──

/// 在 bounds 內就 ground 尋海（測試入口）。
#[cfg(test)]
pub fn fill(ground: &Ground, bounds: [f32; 4], options: SeaOptions) -> SeaGrid {
    let mut grid = SeaGrid::new(bounds, options.cell);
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
#[cfg(test)]
pub fn land_shapes(grid: &SeaGrid, tolerance: f32) -> Vec<Shape> {
    land_shapes_telling(grid, tolerance, &mut |_| {})
}

/// 同 land_shapes，並以 progress 回報進度（0 至 1）。
pub fn land_shapes_telling(grid: &SeaGrid, tolerance: f32, progress: &mut dyn FnMut(f32)) -> Vec<Shape> {
    outline_land(grid, tolerance, false, progress)
}

/// 同 land_shapes_telling，但邊緣陸地向外延一格，
/// 與範圍外陸地相接而不留海的細縫。
pub fn land_shapes_carried_on(grid: &SeaGrid, tolerance: f32, progress: &mut dyn FnMut(f32)) -> Vec<Shape> {
    outline_land(grid, tolerance, true, progress)
}

fn outline_land(grid: &SeaGrid, tolerance: f32, extend_edge_land: bool, progress: &mut dyn FnMut(f32)) -> Vec<Shape> {
    let padding = if extend_edge_land { 2 } else { 1 };
    let (w, h) = (grid.width + 2 * padding, grid.height + 2 * padding);

    let is_land = |nx: isize, ny: isize| {
        let (width, height) = (grid.width as isize, grid.height as isize);
        let reach = if extend_edge_land { 1 } else { 0 };
        if nx < -reach || ny < -reach || nx >= width + reach || ny >= height + reach {
            return false;
        }
        grid.at(nx.clamp(0, width - 1) as usize, ny.clamp(0, height - 1) as usize) != Cell::Sea
    };

    let (padding, w, h) = (padding as isize, w as isize, h as isize);
    let mut crossing_links = CrossingLinks::new();
    let tile_total = grid.tile_slots.len();
    for tile in 0..tile_total {
        if tile % (tile_total / 100).max(1) == 0 {
            progress(0.4 * tile as f32 / tile_total.max(1) as f32);
        }
        if grid.tile_slots[tile] == UNBUILT && grid.uniform[tile] == Cell::Sea {
            continue;
        }

        let (x0, y0) = grid.tile_origin(tile);
        let (x0, y0) = (x0 as isize, y0 as isize);
        let (fx0, fx1) = ((x0 + padding - 2).max(0), (x0 + padding + TILE_EDGE as isize).min(w - 2));
        let (fy0, fy1) = ((y0 + padding - 2).max(0), (y0 + padding + TILE_EDGE as isize).min(h - 2));
        if fx0 > fx1 || fy0 > fy1 {
            continue;
        }

        let (cx0, cy0) = (fx0 - padding - 1, fy0 - padding - 1);
        let (cw, ch) = (fx1 + 1 - fx0 + 3, fy1 + 1 - fy0 + 3);
        let land_flags: Vec<u8> =
            (0..ch).flat_map(|j| (0..cw).map(move |i| (i, j))).map(|(i, j)| is_land(cx0 + i, cy0 + j) as u8).collect();
        let (sw, sh) = (fx1 + 2 - fx0, fy1 + 2 - fy0);
        let land_strength: Vec<u8> = (0..sh)
            .flat_map(|j| (0..sw).map(move |i| (i, j)))
            .map(|(i, j)| {
                let (fx, fy) = (fx0 + i, fy0 + j);
                if fx < 1 || fy < 1 || fx >= w - 1 || fy >= h - 1 {
                    return 0;
                }
                let mut sum = 0;
                for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (0, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                    sum += land_flags[((j + 1 + dy) * cw + (i + 1 + dx)) as usize];
                }
                sum
            })
            .collect();
        let at = |fx: isize, fy: isize| f32::from(land_strength[((fy - fy0) * sw + (fx - fx0)) as usize]);
        for fy in fy0..=fy1 {
            for fx in fx0..=fx1 {
                let corner_values = [at(fx, fy), at(fx + 1, fy), at(fx + 1, fy + 1), at(fx, fy + 1)];
                link_cell_square(&mut crossing_links, fx as usize, fy as usize, corner_values, 4.5);
            }
        }
    }
    progress(0.4);
    let rings = assemble_rings(crossing_links);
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

type CrossingKey = (usize, usize, bool);

type CrossingLinks = HashMap<CrossingKey, (CrossingKey, Point)>;

/// Marching squares：場值（w × h，整數座標）於 level 的等值線閉合環，
/// 內側恒在同一邊，外框與洞的繞向相反。
pub(crate) fn trace<T: Copy + Into<f32>>(field: &[T], w: usize, h: usize, level: f32) -> Vec<Vec<Point>> {
    let field_value = |x: usize, y: usize| field[y * w + x].into();
    let mut crossing_links = CrossingLinks::new();
    for y in 0..h - 1 {
        for x in 0..w - 1 {
            let corner_values = [field_value(x, y), field_value(x + 1, y), field_value(x + 1, y + 1), field_value(x, y + 1)];
            link_cell_square(&mut crossing_links, x, y, corner_values, level);
        }
    }
    assemble_rings(crossing_links)
}

fn link_cell_square(crossing_links: &mut CrossingLinks, x: usize, y: usize, corner_values: [f32; 4], level: f32) {
    let edge_keys: [CrossingKey; 4] = [(x, y, false), (x + 1, y, true), (x, y + 1, false), (x, y, true)];
    let edge_values = [(corner_values[0], corner_values[1]), (corner_values[1], corner_values[2]), (corner_values[3], corner_values[2]), (corner_values[0], corner_values[3])];
    let crossing_at = |i: usize| crossing_on_edge(edge_keys[i], edge_values[i].0, edge_values[i].1, level);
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
            crossing_links.insert(edge_keys[exit_edges[0]], (edge_keys[entry_edges[0]], crossing_at(exit_edges[0])));
        }
        2 => {
            let saddle_centre = corner_values.iter().sum::<f32>() / 4.0 > level;
            for &exit in &exit_edges {
                let entry = if saddle_centre { (exit + 1) % 4 } else { (exit + 3) % 4 };
                crossing_links.insert(edge_keys[exit], (edge_keys[entry], crossing_at(exit)));
            }
        }
        _ => {}
    }
}

fn assemble_rings(mut crossing_links: CrossingLinks) -> Vec<Vec<Point>> {
    let mut rings = Vec::new();
    let mut starting_nodes: Vec<CrossingKey> = crossing_links.keys().copied().collect();
    starting_nodes.sort_unstable();
    for start in starting_nodes {
        if !crossing_links.contains_key(&start) {
            continue;
        }
        let mut ring = Vec::new();
        let mut edge = start;
        while let Some((following, at)) = crossing_links.remove(&edge) {
            ring.push(at);
            edge = following;
        }
        rings.push(ring);
    }
    rings
}

// ── 化簡與幾何 ──

/// 刪去閉合環上偏離鄰點連線不足 tolerance 的點（Douglas-Peucker，
/// 環先於最遠兩點切開）。
pub(crate) fn simplify_ring(ring: &[Point], tolerance: f32) -> Vec<Point> {
    if ring.len() < 4 {
        return ring.to_vec();
    }
    let far = split_index(ring);
    let mut first = thin_polyline(&ring[..=far], tolerance);
    let mut second: Vec<Point> = ring[far..].to_vec();
    second.push(ring[0]);
    let second = thin_polyline(&second, tolerance);
    first.pop();
    first.extend(&second[..second.len() - 1]);
    first
}

fn thin_polyline(line: &[Point], tolerance: f32) -> Vec<Point> {
    let mut keep = vec![false; line.len()];
    keep[0] = true;
    keep[line.len() - 1] = true;
    let mut stack = vec![(0, line.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (mut worst, mut index) = (0.0, 0);
        for i in a + 1..b {
            let d = segment_distance(line[i], line[a], line[b]);
            if d > worst {
                (worst, index) = (d, i);
            }
        }
        if worst > tolerance {
            keep[index] = true;
            stack.push((a, index));
            stack.push((index, b));
        }
    }
    line.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

fn squared_distance(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

fn segment_distance(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let length2 = dx * dx + dz * dz;
    let t = if length2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / length2).clamp(0.0, 1.0) } else { 0.0 };
    squared_distance(p, [a[0] + t * dx, a[1] + t * dz]).sqrt()
}

/// 環的有號面積兩倍，正負表示繞向；以首點為原點用 f64 計算，
/// 避免遠離原點的小環在 f32 下符號失真。
pub(crate) fn signed_area(ring: &[Point]) -> f64 {
    let Some(&[x0, z0]) = ring.first() else { return 0.0 };
    let from = |p: Point| (f64::from(p[0]) - f64::from(x0), f64::from(p[1]) - f64::from(z0));
    (0..ring.len())
        .map(|i| {
            let ((ax, az), (bx, bz)) = (from(ring[i]), from(ring[(i + 1) % ring.len()]));
            ax * bz - bx * az
        })
        .sum()
}

/// 點 p 是否在環內（奇偶規則）。
pub(crate) fn contains(ring: &[Point], p: Point) -> bool {
    contains_by(ring.len(), |i| ring[i], p)
}

/// 同 contains，但環的點以函數逐點提供。
pub(crate) fn contains_by(count: usize, point: impl Fn(usize) -> Point, p: Point) -> bool {
    let mut is_inside = false;
    for i in 0..count {
        let (a, b) = (point(i), point((i + 1) % count));
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            is_inside = !is_inside;
        }
    }
    is_inside
}

/// 把洞（反向繞行的環）放入包住它的最小外框。
pub(crate) fn group_holes(rings: Vec<Vec<Point>>) -> Vec<Shape> {
    let (outlines, holes): (Vec<_>, Vec<_>) = rings.into_iter().partition(|ring| signed_area(ring) > 0.0);
    let mut shapes: Vec<Shape> = outlines.into_iter().map(|outline| Shape { outline, holes: Vec::new() }).collect();
    for hole in holes {
        let owner = shapes
            .iter()
            .enumerate()
            .filter(|(_, shape)| contains(&shape.outline, hole[0]))
            .min_by(|(_, a), (_, b)| signed_area(&a.outline).abs().total_cmp(&signed_area(&b.outline).abs()))
            .map(|(index, _)| index);
        if let Some(index) = owner {
            shapes[index].holes.push(hole);
        }
    }
    shapes
}

// ── 測試 ──

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_ring(x0: f32, z0: f32, x1: f32, z1: f32) -> Vec<Point> {
        vec![[x0, z0], [x1, z0], [x1, z1], [x0, z1]]
    }

    #[test]
    fn a_small_ring_far_out_winds_the_way_its_drawn() {
        for (x, z) in [(0.0, 0.0), (120_000.0, -95_000.0), (1_500_000.0, 1_350_000.0)] {
            let ring: Vec<Point> = vec![[x, z], [x + 3.0, z], [x + 3.0, z + 2.0], [x, z + 2.0]];
            assert_eq!(signed_area(&ring), 12.0, "{x} {z}");
            let back: Vec<Point> = ring.iter().rev().copied().collect();
            assert_eq!(signed_area(&back), -12.0, "{x} {z}");

            let hole: Vec<Point> = vec![[x + 1.0, z + 0.5], [x + 1.0, z + 1.5], [x + 2.0, z + 1.5], [x + 2.0, z + 0.5]];
            let shapes = group_holes(vec![ring.clone(), hole]);
            assert_eq!((shapes.len(), shapes[0].holes.len()), (1, 1), "{x} {z}");
        }
    }

    struct SeededRng(u64);

    impl SeededRng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn within(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (hi - lo) * (self.next() % 1_000_000) as f32 / 1_000_000.0
        }
    }

    fn synthetic_ground(rng: &mut SeededRng, size: f32) -> Ground {
        let mut ground = Ground::default();
        let clusters = 2 + rng.next() % 3;
        for _ in 0..clusters {
            let (cx, cz) = (rng.within(0.0, size), rng.within(0.0, size));
            let reach = rng.within(500.0, 2500.0);
            for _ in 0..(10 + rng.next() % 30) {
                let (x, z) = (cx + rng.within(-reach, reach), cz + rng.within(-reach, reach));
                let (w, h) = (rng.within(15.0, 400.0), rng.within(15.0, 400.0));
                match rng.next() % 6 {
                    0 => ground.land.push(rect_ring(x, z, x + w, z + 30.0)),
                    1 => ground.land.push(rect_ring(x, z, x + 30.0, z + h)),
                    2 => {
                        ground.land.push(rect_ring(x, z, x + w + 60.0, z + 30.0));
                        ground.land.push(rect_ring(x, z + h + 30.0, x + w + 60.0, z + h + 60.0));
                        ground.land.push(rect_ring(x, z, x + 30.0, z + h + 60.0));
                        ground.land.push(rect_ring(x + w + 30.0, z, x + w + 60.0, z + h + 60.0));
                    }
                    3 => {
                        ground.land.push(rect_ring(x, z, x + w, z + 40.0));
                        ground.water.push(rect_ring(x, z - h, x + w, z));
                    }
                    4 => ground.water.push(rect_ring(x, z, x + w / 4.0, z + h / 4.0)),
                    _ => ground.land.push(vec![[x, z], [x + w, z + h / 3.0], [x + w / 2.0, z + h]]),
                }
            }
        }

        if rng.next().is_multiple_of(2) {
            ground.land.push(rect_ring(-50.0, size * 0.4, 300.0, size * 0.45));
            ground.water.push(rect_ring(size * 0.6, size - 200.0, size * 0.7, size + 50.0));
        }
        ground
    }

    #[test]
    fn the_grid_in_blocks_finds_what_the_whole_grid_finds() {
        use crate::world_picture::{Placement, WorldPicture};
        let mut rng = SeededRng(0x9E37_79B9_7F4A_7C15);
        for map in 0..14 {
            let size = 9_000.0 + (map as f32) * 777.0;
            let ground = synthetic_ground(&mut rng, size);
            let bounds = [0.0, 0.0, size, size + 333.0];
            let cell = if map % 3 == 2 { 20.0 } else { 10.0 };
            let grey: Vec<u8> = (0..120 * 120)
                .map(|i| if (i % 120) as f32 * 120.0 < size * 0.3 || (i / 120) % 17 == 0 { 155 } else { 53 })
                .collect();
            let placement = Placement { origin: [-500.0, -500.0], scale: size / 100.0 };
            let world = WorldPicture::from_grey(&grey, 120, placement);
            let world = Some(std::sync::Arc::new(world));
            let rules = [
                SeaOptions { cell, ..SeaOptions::default() },
                SeaOptions { cell, seal: 40.0, water_edge: 0.1, ..SeaOptions::default() },
                SeaOptions { cell, nearest: true, ..SeaOptions::default() },
                SeaOptions { cell, nearest: true, world, world_reach: 300.0, ..SeaOptions::default() },
            ];
            for (rule, options) in rules.into_iter().enumerate() {
                let dense_grid = dense::fill(&ground, bounds, options.clone());
                let blocks = fill(&ground, bounds, options);
                assert_eq!((blocks.width, blocks.height), (dense_grid.width, dense_grid.height));
                for y in 0..dense_grid.height {
                    for x in 0..dense_grid.width {
                        assert_eq!(blocks.at(x, y), dense_grid.at(x, y), "map {map}, rule {rule}: cell {x} {y}");
                    }
                }
                let key = |r: &Region| (r.cells, r.water_edge, r.land_edge, r.open, r.sea);
                let mut found: Vec<_> = blocks.regions.iter().map(key).collect();
                let mut before: Vec<_> = dense_grid.regions.iter().map(key).collect();
                found.sort_unstable();
                before.sort_unstable();
                assert_eq!(found, before, "map {map}, rule {rule}: regions");
                assert_eq!(land_shapes(&blocks, 3.0), dense::land_shapes(&dense_grid, 3.0), "map {map}, rule {rule}");
                assert_eq!(
                    land_shapes_carried_on(&blocks, 3.0, &mut |_| {}),
                    dense::land_shapes_carried_on(&dense_grid, 3.0, &mut |_| {}),
                    "map {map}, rule {rule}: carried on"
                );
                if rule < 2 {
                    assert!(blocks.built_tiles.len() < blocks.tile_slots.len(), "map {map}: some blocks never made");
                }
            }
        }
    }

    #[test]
    fn parts_far_apart_hold_the_blocks_round_them_alone() {
        let mut ground = Ground::default();

        for (x, z) in [(10_000.0, 10_000.0), (1_500_000.0, 1_350_000.0)] {
            ground.water.push(rect_ring(x - 500.0, z, x, z + 2000.0));
            ground.land.push(rect_ring(x, z, x + 2000.0, z + 2000.0));
        }
        let bounds = [0.0, 0.0, 1_561_000.0, 1_389_000.0];
        let grid = fill(&ground, bounds, SeaOptions { cell: 20.0, ..SeaOptions::default() });
        assert_eq!(grid.width * grid.height, 78_050 * 69_450, "5.4 billion cells");
        assert!(grid.built_cells.len() < 50_000_000, "{} cells held", grid.built_cells.len());
        let at = |x: f32, z: f32| grid.at((x / 20.0) as usize, (z / 20.0) as usize);
        assert_eq!(at(11_000.0, 11_000.0), Cell::Land);
        assert_eq!(at(10_000.0 - 300.0, 11_000.0), Cell::Water);
        assert_eq!(at(700_000.0, 700_000.0), Cell::Sea, "the sea between");
        assert_eq!(at(1_501_000.0, 1_351_000.0), Cell::Land);
        assert_eq!(at(1_560_990.0, 1_388_990.0), Cell::Sea);
        let shapes = land_shapes(&grid, 5.0);
        assert_eq!(shapes.len(), 2, "each island's land");
    }

    #[test]
    fn traces_the_land_as_outlines_with_holes() {
        let mut grid = SeaGrid::new([0.0, 0.0, 600.0, 600.0], 10.0);
        for y in 0..60 {
            for x in 0..60 {
                let island = (10..50).contains(&x) && (10..50).contains(&y);
                let lake = (25..35).contains(&x) && (25..35).contains(&y);
                let edge = x < 4 && y < 4;
                grid.set(x, y, if (island && !lake) || edge { Cell::Land } else { Cell::Sea });
            }
        }
        let mut shapes = land_shapes(&grid, 1.0);
        assert_eq!(shapes.len(), 2);
        shapes.sort_by_key(|shape| shape.holes.len());
        let (edge, island) = (&shapes[0], &shapes[1]);
        assert!(edge.holes.is_empty() && contains(&edge.outline, [15.0, 15.0]));
        assert_eq!(island.holes.len(), 1);

        assert!(island.outline.len() <= 16, "{} points", island.outline.len());
        let xs: Vec<f32> = island.outline.iter().map(|p| p[0]).collect();
        let (min_x, max_x) = (xs.iter().copied().fold(f32::MAX, f32::min), xs.iter().copied().fold(f32::MIN, f32::max));
        assert!((min_x - 100.0).abs() < 6.0 && (max_x - 500.0).abs() < 6.0, "{min_x} {max_x}");
        assert!(contains(&island.holes[0], [300.0, 300.0]));
    }

    #[test]
    fn fills_polygons_at_cell_centres() {
        let mut grid = SeaGrid::new([0.0, 0.0, 100.0, 100.0], 10.0);
        grid.paint(&rect_ring(10.0, 10.0, 30.0, 20.0), Cell::Land);
        let land: Vec<(usize, usize)> =
            (0..10).flat_map(|y| (0..10).map(move |x| (x, y))).filter(|&(x, y)| grid.at(x, y) == Cell::Land).collect();
        assert_eq!(land, [(1, 1), (2, 1)]);
    }

    #[test]
    fn fills_the_sea_beyond_painted_water_but_not_gaps_inland() {
        let mut ground = Ground::default();
        ground.land.push(rect_ring(0.0, 500.0, 2000.0, 600.0));
        ground.water.push(rect_ring(0.0, 300.0, 2000.0, 500.0));

        ground.land.push(rect_ring(400.0, 600.0, 600.0, 2000.0));
        ground.land.push(rect_ring(1400.0, 600.0, 1600.0, 2000.0));
        ground.land.push(rect_ring(400.0, 1400.0, 1600.0, 1600.0));
        ground.water.push(rect_ring(900.0, 1350.0, 960.0, 1400.0));
        let grid = fill(&ground, [0.0, 0.0, 2000.0, 2000.0], SeaOptions::default());
        let at = |x: f32, z: f32| grid.at((x / 10.0) as usize, (z / 10.0) as usize);
        assert_eq!(at(1000.0, 100.0), Cell::Sea, "open sea");
        assert_eq!(at(1000.0, 295.0), Cell::Sea, "grown back up to the painted water");
        assert_eq!(at(1000.0, 1000.0), Cell::Empty, "inland gap");
        assert_eq!(at(1000.0, 550.0), Cell::Land);
    }

    #[test]
    fn by_the_nearest_the_ocean_is_sea_and_a_desert_reaching_the_edge_is_land() {
        let mut ground = Ground::default();
        ground.water.push(rect_ring(400.0, 0.0, 500.0, 2000.0));
        ground.land.push(rect_ring(500.0, 0.0, 600.0, 2000.0));
        ground.land.push(rect_ring(600.0, 900.0, 2000.0, 1000.0));
        ground.water.push(rect_ring(1800.0, 300.0, 1850.0, 350.0));
        let options = SeaOptions { nearest: true, ..SeaOptions::default() };
        let grid = fill(&ground, [0.0, 0.0, 2000.0, 2000.0], options);
        let at = |x: f32, z: f32| grid.at((x / 10.0) as usize, (z / 10.0) as usize);
        assert_eq!(at(100.0, 1000.0), Cell::Sea, "the ocean, out to the map's edge");
        assert_eq!(at(1200.0, 500.0), Cell::Empty, "the desert, inland");
        assert_eq!(at(1995.0, 1500.0), Cell::Empty, "the desert at the map's edge");
        assert_eq!(at(1830.0, 330.0), Cell::Water);

        let regions = fill(&ground, [0.0, 0.0, 2000.0, 2000.0], SeaOptions::default());
        assert_eq!(regions.at(120, 50), Cell::Sea);
    }

    #[test]
    fn held_to_the_games_picture_a_river_inland_makes_no_sea() {
        use crate::world_picture::{Placement, WorldPicture};
        let mut ground = Ground::default();
        ground.water.push(rect_ring(400.0, 0.0, 500.0, 2000.0));
        ground.land.push(rect_ring(500.0, 0.0, 600.0, 2000.0));
        ground.land.push(rect_ring(600.0, 900.0, 2000.0, 1000.0));
        ground.water.push(rect_ring(1500.0, 1600.0, 2000.0, 1640.0));

        let grey: Vec<u8> = (0..200 * 200).map(|i| if i % 200 < 30 { 155 } else { 53 }).collect();
        let world = WorldPicture::from_grey(&grey, 200, Placement { origin: [0.0, 0.0], scale: 10.0 });
        let world = Some(std::sync::Arc::new(world));
        let held = SeaOptions { nearest: true, world, world_reach: 150.0, ..SeaOptions::default() };
        let grid = fill(&ground, [0.0, 0.0, 2000.0, 2000.0], held);
        let at = |x: f32, z: f32| grid.at((x / 10.0) as usize, (z / 10.0) as usize);
        assert_eq!(at(100.0, 1000.0), Cell::Sea, "the ocean");
        assert_eq!(at(350.0, 1000.0), Cell::Sea, "out to the painted coast, the picture's coast near it");
        assert_eq!(at(1800.0, 1700.0), Cell::Empty, "the river's ground out in the desert");
        let alone = fill(&ground, [0.0, 0.0, 2000.0, 2000.0], SeaOptions { nearest: true, ..SeaOptions::default() });
        let alone_at = |x: f32, z: f32| alone.at((x / 10.0) as usize, (z / 10.0) as usize);
        assert_eq!(alone_at(1800.0, 1700.0), Cell::Sea, "where the nearest rule alone made sea");
    }

    #[test]
    fn land_at_the_edges_carried_on_a_cell_or_closed_inside() {
        let mut grid = SeaGrid::new([0.0, 0.0, 100.0, 100.0], 10.0);
        grid.paint(&rect_ring(0.0, 0.0, 100.0, 100.0), Cell::Land);
        let extent = |shapes: Vec<Shape>| {
            shapes[0].outline.iter().fold([f32::MAX, f32::MIN], |e, p| [e[0].min(p[0]), e[1].max(p[0])])
        };
        let [closed_min, closed_max] = extent(land_shapes(&grid, 0.5));
        assert!(closed_min > 0.0 && closed_max < 100.0, "closed inside the grid: {closed_min}..{closed_max}");
        let [on_min, on_max] = extent(land_shapes_carried_on(&grid, 0.5, &mut |_| {}));

        assert!(on_min < -5.0 && on_max > 105.0, "carried on past half a cell: {on_min}..{on_max}");
    }

    #[test]
    fn empty_and_degenerate_inputs_stay_empty() {
        // 空環不塗任何格；退化環（少於三點）同樣略過。
        let mut grid = SeaGrid::new([0.0, 0.0, 100.0, 100.0], 10.0);
        grid.paint(&[], Cell::Land);
        grid.paint(&[[10.0, 10.0], [20.0, 20.0]], Cell::Land);
        assert!((0..10).all(|y| (0..10).all(|x| grid.at(x, y) == Cell::Empty)));
        // 網格外不是水；網格內空格也不是。
        assert!(!grid.water_at(-1.0, 50.0));
        assert!(!grid.water_at(50.0, 100.0));
        assert!(!grid.water_at(50.0, 50.0));
        // 空環面積為零、不包含任何點、無洞可分組；短環化簡原樣返回。
        assert_eq!(signed_area(&[]), 0.0);
        assert!(!contains(&[], [0.0, 0.0]));
        assert!(group_holes(Vec::new()).is_empty());
        let short = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]];
        assert_eq!(simplify_ring(&short, 1.0), short);
    }
}
