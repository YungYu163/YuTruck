//! 遊戲自帶的世界圖，位於其世界地圖底層（`/material/ui/map/map0..3`，
//! 四塊 2048 像素的四分之一圖，逐欄由上而下：西北、西南、東北、東南）。
//! 以 ATS 為例，圖上是北美洲：海為灰、陸地為黑、遊戲內的州為深灰，
//! 各自帶邊界線。它補上道路說不出的資訊：遊戲世界以外（加拿大、
//! 墨西哥、墨西哥灣、太平洋）以及玩家尚未擁有的州，哪些是海、
//! 哪些是陸地。地圖的海（sea.rs，ATS 用最近者規則）受它約束，
//! 地圖範圍以外駕駛室畫的陸地也來自它（`world.json`）。
//!
//! 圖的位置由遊戲程式碼決定（`/material/ui/map/map%u.mat`），檔案裡
//! 沒有記載，只能量度（`examples/ui_map_fit`，2026-10-28，
//! ATS 1.61.3.18）：找一個擺放位置，令各州的道路落入圖上該州的
//! 區域、太平洋落在其海面上。該位置下 95.6% 的道路地面落在遊戲
//! 州份上、0.2% 落在海上，98.8% 的開闊海面落在海上，每州節點
//! 83–99% 在自身區域內（其餘壓在邊界線上：這圖是畫出來的、
//! 不是測量出來的，邊界與海岸精度約一公里）。較整齊的擺法
//! （繞世界中心、每像素 64 米）吻合較差（1.9% 道路落在海上）。
//! 每次匯出前都先核對它仍吻合玩家的地圖（[`WorldPicture::fits`]），
//! 才予以採信。

use crate::files::{FileError, GameFiles};
use crate::geometry::Point;
use crate::sea::{self, Cell, SeaGrid, Shape};

/// 一張圖在世界中的位置：像素 (0, 0) 的角，以及每像素多少米。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub origin: Point,
    pub scale: f32,
}

/// ATS 的擺放位置（量度所得，見模組說明）。
pub const USA_PLACEMENT: Placement = Placement { origin: [-132_660.14, -132_527.67], scale: 64.121_06 };

/// 地圖道路節點落在圖上海面以外的比例門檻：達到才視為擺放正確。
pub const FITS: f32 = 0.98;

/// 地圖 `map` 的圖擺放位置（若已量度）：目前只有 ATS 原版地圖，
/// ETS2 的尚未量度。
pub fn placement_of(map: &str) -> Option<Placement> {
    (map == "usa").then_some(USA_PLACEMENT)
}

/// 世界圖化成的海陸判定，外加每像素離另一類多遠。
pub struct WorldPicture {
    pub placement: Placement,
    /// 每邊像素數。
    pub size: usize,
    /// 逐行由西北起：是否為海。
    sea: Vec<bool>,
    /// 每像素到最近海像素、最近陸像素的距離（像素計，橫直與斜向
    /// 步進，精度足夠：一像素約 64 米），上限 `u16::MAX`。
    to_sea: Vec<u16>,
    to_land: Vec<u16>,
}

/// 圖上海的灰階（155，僅次於黑色的最常見值；海岸與線條的抗鋸齒
/// 灰圍繞其兩側）。
const SEA_GREY_BAND: std::ops::RangeInclusive<u8> = 140..=170;
/// 以海的灰畫的線（州邊界）最厚可達多少像素（每側計）而不被誤認作海。
const BORDER_HALF_WIDTH: usize = 2;

impl std::fmt::Debug for WorldPicture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WorldPicture({0}×{0}, {1:?})", self.size, self.placement)
    }
}

/// 把四塊四分之一圖拼成整張灰階圖：逐欄由上而下（西北、西南、
/// 東北、東南），每像素取 RGB 平均。回傳整圖邊長與灰階資料。
fn stitch_quarters(quarters: &[crate::texture::Texture]) -> Option<(usize, Vec<u8>)> {
    let half = quarters[0].width as usize;
    if quarters.iter().any(|q| q.width as usize != half || q.height as usize != half) {
        return None;
    }
    let size = half * 2;
    let mut grey = vec![0u8; size * size];
    for (i, quarter) in quarters.iter().enumerate() {
        let (ox, oy) = ((i / 2) * half, (i % 2) * half);
        for y in 0..half {
            for x in 0..half {
                let p = (y * half + x) * 4;
                let sum = quarter.rgba[p] as u16 + quarter.rgba[p + 1] as u16 + quarter.rgba[p + 2] as u16;
                grey[(oy + y) * size + ox + x] = (sum / 3) as u8;
            }
        }
    }
    Some((size, grey))
}

/// 開運算：先侵蝕再膨脹，抹掉比 `reach` 薄的結構（邊界線、
/// 抗鋸齒斑點），其餘形狀大致還原。
fn opened(mask: &[bool], size: usize, reach: usize) -> Vec<bool> {
    let worn = morph_square(mask, size, reach, true);
    morph_square(&worn, size, reach, false)
}

impl WorldPicture {
    /// 讀取地圖 `map` 的遊戲世界圖並擺放好（`None`：未量度擺放
    /// 位置，或遊戲沒有這張圖）。
    pub fn read(files: &GameFiles, map: &str) -> Result<Option<Self>, FileError> {
        let Some(placement) = placement_of(map) else { return Ok(None) };
        let mut quarters = Vec::new();
        for i in 0..4 {
            match files.read_texture(&format!("/material/ui/map/map{i}.tobj"))? {
                Some(texture) => quarters.push(texture),
                None => return Ok(None),
            }
        }
        let Some((size, grey)) = stitch_quarters(&quarters) else { return Ok(None) };
        Ok(Some(Self::from_grey(&grey, size, placement)))
    }

    /// 由灰階圖（每邊 `size` 像素）建立：海即海的灰階，再以
    /// [`BORDER_HALF_WIDTH`] 做開運算（侵蝕後膨脹），
    /// 令以該灰畫的邊界線歸為陸地。
    pub fn from_grey(grey: &[u8], size: usize, placement: Placement) -> Self {
        let raw: Vec<bool> = grey.iter().map(|g| SEA_GREY_BAND.contains(g)).collect();
        let sea = opened(&raw, size, BORDER_HALF_WIDTH);
        let to_sea = chamfer_distances(&sea, size, true);
        let to_land = chamfer_distances(&sea, size, false);
        Self { placement, size, sea, to_sea, to_land }
    }

    /// 世界座標 `[x, z]` 落在哪個像素（圖外為 `None`）。
    fn pixel_index(&self, x: f32, z: f32) -> Option<usize> {
        let px = (x - self.placement.origin[0]) / self.placement.scale;
        let py = (z - self.placement.origin[1]) / self.placement.scale;
        (px >= 0.0 && py >= 0.0 && (px as usize) < self.size && (py as usize) < self.size)
            .then(|| py as usize * self.size + px as usize)
    }

    /// `[x, z]` 是否為海（圖外一律作海：駕駛室地圖在那裡畫海）。
    pub fn sea_at(&self, x: f32, z: f32) -> bool {
        self.pixel_index(x, z).is_none_or(|i| self.sea[i])
    }

    /// `[x, z]` 的 `reach` 米範圍內是否有海。
    pub fn sea_within(&self, x: f32, z: f32, reach: f32) -> bool {
        self.pixel_index(x, z).is_none_or(|i| self.to_sea[i] as f32 * self.placement.scale <= reach)
    }

    /// `[x, z]` 本身是海，且四周 `reach` 米內全是海。
    pub fn deep_sea(&self, x: f32, z: f32, reach: f32) -> bool {
        self.pixel_index(x, z).is_none_or(|i| self.sea[i] && self.to_land[i] as f32 * self.placement.scale > reach)
    }

    /// `points`（一張地圖的道路節點）落在圖上海面以外的比例：
    /// 用來判斷擺放是否正確。
    pub fn fits(&self, points: impl IntoIterator<Item = Point>) -> f32 {
        let (mut on_land, mut all) = (0usize, 0usize);
        for [x, z] in points {
            all += 1;
            on_land += !self.sea_at(x, z) as usize;
        }
        if all == 0 { 0.0 } else { on_land as f32 / all as f32 }
    }

    /// 圖在地面平面上的範圍（最小 x、最小 z、最大 x、最大 z）。
    pub fn bounds(&self) -> [f32; 4] {
        let Placement { origin, scale } = self.placement;
        [origin[0], origin[1], origin[0] + self.size as f32 * scale, origin[1] + self.size as f32 * scale]
    }

    /// 圖上的陸地化成地面平面上的平滑形狀，描法與地圖自身陸地相同
    /// （sea.rs）：只供測試檢視（地圖實際畫的是海，見
    /// [`Self::sea_shapes`]）。
    #[cfg(test)]
    pub fn land_shapes(&self, tolerance: f32) -> Vec<Shape> {
        sea::land_shapes(&self.as_sea_grid(false), tolerance)
    }

    /// 圖上的海化成平滑形狀，描法與陸地相同，並向圖邊外延伸一像素
    /// （接上圖外畫的海）：駕駛室在自家地面之上畫這層，令未載入的
    /// 部分先顯示為陸地而非海（2026-10-28 實見：陸地在海面上
    /// 逐塊後到，放大時閃出一片海）。
    pub fn sea_shapes(&self, tolerance: f32) -> Vec<Shape> {
        sea::land_shapes_carried_on(&self.as_sea_grid(true), tolerance, &mut |_| {})
    }

    /// 把圖轉成像素級海格網：以陸地為陸，或（`sea_as_land`）以海
    /// 為陸，方便描任一邊。
    fn as_sea_grid(&self, sea_as_land: bool) -> SeaGrid {
        // 格網的格子就是圖的像素，一一對應、數目相同。
        let mut grid = SeaGrid::sized(self.placement.origin, self.placement.scale, self.size, self.size);
        for (index, sea) in self.sea.iter().enumerate() {
            grid.set(index % self.size, index / self.size, if *sea != sea_as_land { Cell::Sea } else { Cell::Land });
        }
        grid
    }

    /// 圖上陸地被截斷的位置（地面平面上的最小 x、最小 z、最大 x、
    /// 最大 z；沒有截斷的一邊為 `None`）：圖畫在海灰色的框內
    /// （ATS 的框 3 像素，2026-11-04 量度），陸地伸到框邊的一側
    /// （加拿大北面、墨西哥南面、大西洋岸東面）便在那裡直線截斷，
    /// 儘管世界在框外延續。遊戲沒有交代框外是什麼，便不在那裡
    /// 畫任何東西：駕駛室鏡頭停在截斷處（2026-10-30 定案：
    /// 世界不是無限的，鏡頭受限制）。把陸地直線延伸出框，曾令
    /// 每條被邊緣切到的海岸與島嶼變成永無止境的帶狀陸地
    /// （2026-11-04 回報的「怪異的無限陸地」）。海伸到邊緣的一側
    /// （太平洋）為 `None`：框外的海就是圖上海的延續。比邊界線
    /// 薄的斑點（[`BORDER_HALF_WIDTH`]：截斷在框上留下的抗鋸齒）
    /// 在此不算陸地。
    pub fn cut(&self) -> [Option<f32>; 4] {
        let Placement { origin, scale } = self.placement;
        let n = self.size;
        let cleaned = self.cleaned_land();
        let land = |x: usize, y: usize| cleaned[y * n + x];
        let row_has_land = |y: usize| (0..n).any(|x| land(x, y));
        let column_has_land = |x: usize| (0..n).any(|y| land(x, y));
        // 每邊由外數起、沒有陸地的行數：陸地伸到框邊時這就是框厚，
        // 海伸到邊緣時則多得多。
        let empty_lines = |line: &dyn Fn(usize) -> bool| (0..n).take_while(|&k| !line(k)).count();
        let sides = [
            empty_lines(&|k| column_has_land(k)),
            empty_lines(&|k| row_has_land(k)),
            empty_lines(&|k| column_has_land(n - 1 - k)),
            empty_lines(&|k| row_has_land(n - 1 - k)),
        ];
        let Some(frame) = sides.iter().copied().min().filter(|frame| *frame < n / 2) else { return [None; 4] };
        let edge_at = |side: usize| {
            let along = if side.is_multiple_of(2) { origin[0] } else { origin[1] };
            let pixels = if side < 2 { frame } else { n - frame };
            (sides[side] == frame).then_some(along + pixels as f32 * scale)
        };
        [edge_at(0), edge_at(1), edge_at(2), edge_at(3)]
    }

    /// 圖上的陸地，抹掉比邊界線（[`BORDER_HALF_WIDTH`]）薄的部分：
    /// 抗鋸齒斑點。
    fn cleaned_land(&self) -> Vec<bool> {
        let land: Vec<bool> = self.sea.iter().map(|sea| !sea).collect();
        opened(&land, self.size, BORDER_HALF_WIDTH)
    }
}

/// 方形形態學濾波：每像素只在 `reach` 方形鄰域內全部為真時才
/// 保留（侵蝕），或鄰域內任一為真便變真（膨脹）：
/// `erode = true` 侵蝕 `mask`，`false` 膨脹它。
fn morph_square(mask: &[bool], size: usize, reach: usize, erode: bool) -> Vec<bool> {
    // 先逐行、再逐欄：方形鄰域的最小（或最大）值等於先取行向、
    // 再取欄向的結果。
    let sweep = |source: &[bool], along_rows: bool| {
        let mut out = vec![false; source.len()];
        for line in 0..size {
            for at in 0..size {
                let lo = at.saturating_sub(reach);
                let hi = (at + reach).min(size - 1);
                let index = |k: usize| if along_rows { line * size + k } else { k * size + line };
                let target = if along_rows { line * size + at } else { at * size + line };
                out[target] =
                    if erode { (lo..=hi).all(|k| source[index(k)]) } else { (lo..=hi).any(|k| source[index(k)]) };
            }
        }
        out
    };
    sweep(&sweep(mask, true), false)
}

/// 每像素到最近一個 `mask` 為 `to` 的像素的距離（像素計，兩趟
/// chamfer 掃描：橫直 1、斜向 1.4，以十分之一為單位運算），
/// 沒有目標像素時為 `u16::MAX`。
fn chamfer_distances(mask: &[bool], size: usize, to: bool) -> Vec<u16> {
    const FAR: u32 = u32::MAX / 2;
    let mut d: Vec<u32> = mask.iter().map(|m| if *m == to { 0 } else { FAR }).collect();
    let (straight, diagonal) = (10u32, 14u32);
    // 第一趟：由西北向東南，傳播左、上、左上、右上的距離。
    for y in 0..size {
        for x in 0..size {
            let i = y * size + x;
            let mut best = d[i];
            if x > 0 {
                best = best.min(d[i - 1] + straight);
            }
            if y > 0 {
                best = best.min(d[i - size] + straight);
                if x > 0 {
                    best = best.min(d[i - size - 1] + diagonal);
                }
                if x + 1 < size {
                    best = best.min(d[i - size + 1] + diagonal);
                }
            }
            d[i] = best;
        }
    }
    // 第二趟：反向掃描，補上右、下、右下、左下。
    for y in (0..size).rev() {
        for x in (0..size).rev() {
            let i = y * size + x;
            let mut best = d[i];
            if x + 1 < size {
                best = best.min(d[i + 1] + straight);
            }
            if y + 1 < size {
                best = best.min(d[i + size] + straight);
                if x + 1 < size {
                    best = best.min(d[i + size + 1] + diagonal);
                }
                if x > 0 {
                    best = best.min(d[i + size - 1] + diagonal);
                }
            }
            d[i] = best;
        }
    }
    d.into_iter().map(|v| if v >= FAR { u16::MAX } else { (v / 10).min(u16::MAX as u32 - 1) as u16 }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一張 40 像素的圖：左半海、右半陸，一條 2 像素的海灰邊界線
    /// 橫過陸地，另有一個 3 像素的湖。
    fn sample_picture() -> WorldPicture {
        let size = 40;
        let mut grey = vec![0u8; size * size];
        for y in 0..size {
            for x in 0..size {
                let i = y * size + x;
                grey[i] = if x < 20 {
                    155
                } else if y == 20 || y == 21 {
                    156 // 邊界線
                } else if (30..33).contains(&x) && (5..8).contains(&y) {
                    155 // 湖，3 像素寬
                } else {
                    53
                };
            }
        }
        WorldPicture::from_grey(&grey, size, Placement { origin: [0.0, 0.0], scale: 10.0 })
    }

    /// 圖的格網就是它的像素、數目相同，不論擺放比例如何（ATS 的
    /// 比例不能整除其範圍：若由範圍反推格網，可能多出一欄，
    /// 像素便會逐行錯位）。
    #[test]
    fn the_pictures_grid_is_its_pixels() {
        let grey: Vec<u8> = (0..64 * 64).map(|i| if i % 64 < 20 { 155 } else { 53 }).collect();
        let placements =
            [USA_PLACEMENT, Placement { origin: [0.0, 0.0], scale: 10.0 }, Placement { origin: [-3.3, 7.7], scale: 0.3 }];
        for placement in placements {
            let picture = WorldPicture::from_grey(&grey, 64, placement);
            let grid = picture.as_sea_grid(false);
            assert_eq!((grid.width, grid.height), (64, 64));
            assert_eq!((grid.at(0, 5), grid.at(40, 5)), (Cell::Sea, Cell::Land), "its sea, then its land");
        }
    }

    #[test]
    fn the_sea_without_its_border_lines() {
        let p = sample_picture();
        assert!(p.sea_at(50.0, 205.0), "the sea");
        assert!(!p.sea_at(300.0, 205.0), "a border line across the land is land");
        assert!(!p.sea_at(315.0, 65.0), "so is a lake thinner than a line's width");
        assert!(!p.sea_at(300.0, 300.0), "the land");
        assert!(p.sea_at(-5.0, 10.0), "beyond the picture, sea");
    }

    #[test]
    fn how_far_the_sea_is() {
        let p = sample_picture();
        assert!(p.sea_within(250.0, 100.0, 60.0), "5 pixels from the coast");
        assert!(!p.sea_within(350.0, 100.0, 60.0), "15 pixels from it");
        assert!(p.deep_sea(50.0, 100.0, 100.0), "15 pixels out");
        assert!(!p.deep_sea(180.0, 100.0, 100.0), "2 pixels out");
    }

    #[test]
    fn fits_a_map_whose_roads_are_on_its_land() {
        let p = sample_picture();
        assert_eq!(p.fits([[300.0, 300.0], [250.0, 100.0]]), 1.0);
        assert_eq!(p.fits([[300.0, 300.0], [50.0, 100.0]]), 0.5);
    }

    #[test]
    fn cut_where_its_land_runs_off() {
        // 陸地半邊（x 200..400）伸出上、下、右三邊；海伸出左邊。
        assert_eq!(sample_picture().cut(), [None, Some(0.0), Some(400.0), Some(400.0)]);
    }

    /// 遊戲的圖畫在海灰色的框內（ATS 的框 3 像素），陸地在框內緣
    /// 截斷，框上留有一點截斷的抗鋸齒斑點：截斷點在框邊，
    /// 斑點不算陸地。
    #[test]
    fn cut_inside_its_frame() {
        let size = 40;
        let frame = 3;
        let mut grey = vec![155u8; size * size];
        for y in frame..size - frame {
            for x in 20..size - frame {
                grey[y * size + x] = 53;
            }
        }
        // 框上的抗鋸齒，緊貼截斷處：兩像素偏離海的灰，旁邊是陸地。
        grey[10 * size + size - frame] = 130;
        grey[11 * size + size - frame] = 130;
        let p = WorldPicture::from_grey(&grey, size, Placement { origin: [0.0, 0.0], scale: 10.0 });
        assert_eq!(p.cut(), [None, Some(30.0), Some(370.0), Some(370.0)]);
    }

    #[test]
    fn its_sea_traced_past_its_edges() {
        let shapes = sample_picture().sea_shapes(5.0);
        assert_eq!(shapes.len(), 1, "one sea");
        let (min, max) = shapes[0].outline.iter().fold((f32::MAX, f32::MIN), |m, p| (m.0.min(p[0]), m.1.max(p[0])));
        assert!(min < -5.0, "past the picture's west edge: {min}");
        assert!((190.0..=210.0).contains(&max), "the coast at x 200: {max}");
    }

    #[test]
    fn its_land_traced() {
        let shapes = sample_picture().land_shapes(5.0);
        assert_eq!(shapes.len(), 1, "one land, the line and the lake in it");
        let xs: Vec<f32> = shapes[0].outline.iter().map(|p| p[0]).collect();
        let (min, max) = xs.iter().fold((f32::MAX, f32::MIN), |m, x| (m.0.min(*x), m.1.max(*x)));
        assert!((190.0..=210.0).contains(&min), "the coast at x 200: {min}");
        // 到圖邊為止，扣去描邊器閉合輪廓時留的半像素（圖外作海時如此）。
        assert!(max >= 395.0, "to the picture's edge: {max}");
    }

    #[test]
    fn unknown_maps_and_empty_fits() {
        assert_eq!(placement_of("europe"), None);
        assert_eq!(placement_of("usa"), Some(USA_PLACEMENT));
        assert_eq!(sample_picture().fits(std::iter::empty::<[f32; 2]>()), 0.0);
        assert_eq!(sample_picture().bounds(), [0.0, 0.0, 400.0, 400.0]);
    }
}
