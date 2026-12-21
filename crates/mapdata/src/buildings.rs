//! 地圖建築的立體化資料：把模型由上而下看的形狀，放到遊戲擺放它的位置，
//! 並按各自的高度分段升起。
//!
//! 建築模型先由其 `.pmg` 三角形算出形狀（[`model_shape`]）：俯視鋪上格網，
//! 每格記錄幾何的頂部與向下延伸到何處；高度相近的格描成輪廓
//! （[`ShapePart`]），各自從底部升到頂部——塔身由地面起、塔上球體由其
//! 起始高度起、雨棚由棚頂下緣起。擺放時按節點的偏航角轉向、按項目
//! 縮放（負縮放即鏡像）。三角形讀不到的模型退回用其 `.pmg` 表頭的
//! 包圍盒。

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::area;
use crate::files::GameFiles;
use crate::geometry::{Point, PrefabPlacement, join_lines, road_curve};
use crate::pmd::Pmd;
use crate::pmg::Pmg;
use crate::sea::{contains, simplify_ring};
use crate::sector::{ItemData, Node};
use crate::terrain::region_outlines;
use crate::world::{BuildingKind, BuildingModel, Map, Prefabs, StructureSet};

// ── 門檻與格網參數 ──────────────────────────────────────────────
// 地面佔地、窄邊或高度小於這些數值者視為道具（充電樁、招牌），不是建築。
const MIN_FOOTPRINT_AREA: f32 = 12.0;
const MIN_FOOTPRINT_SIDE: f32 = 2.5;
const MIN_BUILDING_HEIGHT: f32 = 2.5;
// 讀不到三角形時，雨棚以包圍盒頂部下方這一厚度的薄板表示。
const BOX_CANOPY_SLAB: f32 = 1.2;
// 描形狀的格網：每格邊長；模型過大時放大格子，使每邊不超過上限格數。
// 格網由包圍盒向外擴半格，令貼邊的牆落在格中央，輪廓最多寬半格。
const BASE_CELL_SIZE: f32 = 0.5;
const MAX_GRID_SIDE: usize = 512;
// 單邊最多走多少個半格：一百萬（250 公里以上）已超出任何真實模型，
// 更長的邊只可能是損壞模型。
const MAX_EDGE_SAMPLES: f32 = 1_000_000.0;
// 頂部低於此者是地面雜物（鋪地、路緣），不算建築本體。
const MIN_SOLID_TOP: f32 = 1.5;
// 幾何向下伸到此高度以內視為落地（牆、柱）；更高則懸在空地之上
// （雨棚頂、塔上球體），前提是其下空地與外界相通。
const GROUND_CLEARANCE: f32 = 2.5;
// 每格高度以此步距分段（模型更高時步距放大）；格頂垂下幾何之下的
// 空隙達此高度即截斷（例如雨棚頂與其下油泵之間的空隙）。
const BASE_HEIGHT_STEP: f32 = 0.5;
const HEIGHT_BANDS: u32 = 64;
const COLUMN_GAP: f32 = 0.75;
// 面積小於此的分段捨棄（煙囪、柱子、獨立高度的裝飾邊）；
// 每個模型最多保留最大的若干段。
const MIN_PART_AREA: f32 = 8.0;
const MAX_MODEL_PARTS: usize = 6;
// 懸在空地上的頂若沿邊有此比例被牆圍住，便是建築而非雨棚
// （車庫大廳開著門；加油站棚頂只有柱子）。
const ENCLOSED_EDGE_SHARE: f32 = 0.5;
// 輪廓簡化時容許偏離格網階梯的距離。
const RING_SIMPLIFY_TOLERANCE: f32 = 0.6;
// 預製件中，厚度（約兩倍面積除以輪廓長度）小於此的分段捨棄：
// 圍欄、矮牆、樹籬、路障；橋樑懸起的索同樣捨棄。
const MIN_PART_THICKNESS: f32 = 1.5;
// 預製件最多保留的分段數（服務區的商店、工場、雨棚等）。
const MAX_PREFAB_PARTS: usize = 12;
// 預製件地面相鄰格之間容許的高差：路緣與斜坡可以，屋頂邊緣不行。
const MAX_GROUND_STEP: f32 = 1.0;
// 預製件中窄於兩倍此距離者是圍欄、矮牆或樹籬，捨棄。
const THIN_ERODE_REACH: f32 = 1.0;
// 在道路進入預製件的位置附近多遠範圍內尋找其地面。
const ROAD_SEED_REACH: f32 = 6.0;
// 不繪製的材質效果：碰撞網格與只投陰影者。
const HIDDEN_EFFECTS: [&str; 2] = ["eut2.none", "eut2.shadowonly"];
// 兩段牆端相距多遠仍視為相接：結構組的轉角件會令牆端差約一米。
const WALL_JOIN_TOLERANCE: f32 = 2.0;
// 未自行閉合的牆段，若首尾缺口不超過總長此比例且至少三段牆，
// 便跨缺口閉合（大廳一面貼著另一座建築而敞開）。
const WALL_GAP_LIMIT: f32 = 0.25;
// 牆段兩端各自延伸補回缺角時，每端延伸不超過總長此比例
// （矩形缺兩邊最多佔輪廓一半）。
const WALL_CORNER_LIMIT: f32 = 0.5;

// ── 公開資料型別 ────────────────────────────────────────────────

/// 模型的包圍盒：最小與最大角點（米，模型自身軸向：x 向右、y 向上、z 向後）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelBox {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// 模型的定位點：模型內供其他部件安裝的命名位置。
#[derive(Clone, Debug, PartialEq)]
pub struct Locator {
    pub name: String,
    /// 位置（米，模型自身軸向）。
    pub position: [f32; 3],
    /// 安裝物的轉向：四元數，w 在前。
    pub rotation: [f32; 4],
}

/// 模型形狀的一段：輪廓與孔洞（x、z，米，模型自身軸向），以及其底部與頂部高度（y，米）。
#[derive(Clone, Debug, PartialEq)]
pub struct ShapePart {
    pub rings: Vec<Vec<Point>>,
    pub bottom: f32,
    pub top: f32,
}

/// 模型的形狀：包圍盒，加上俯視分段（三角形讀不到時沒有分段，只剩包圍盒）。
#[derive(Clone, Debug, PartialEq)]
pub struct ModelShape {
    pub model_box: ModelBox,
    pub parts: Vec<ShapePart>,
}

/// 模型高度的量度基準。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ground {
    /// 以模型自身的 0 為地面：建築模型就站在它上面。
    Level,
    /// 以每格自身的地面為準：預製件模型內含其地面（場地、道路、所處斜坡，
    /// 可高於或低於其 0），故每格由該處裸露面（其上無高於門檻之物：鋪地、
    /// 道路、草地）的最低點量起，前提是該裸露面與道路進入點（給定的
    /// x、y、z，模型自身空間）處的地面相連；否則取最近一格的地面
    /// （建築或屋頂之下）。過薄的分段是場地圍欄或矮牆，不是建築。
    Own([f32; 3]),
}

/// 已放到地圖上的建築（或其一段）：輪廓與孔洞（米：x 向東、z 向南）、
/// 頂部高度、離地起始高度、種類與項目 uid；另有其所站地面的遊戲高度，
/// 以及是否屬於橋樑。
#[derive(Clone, Debug, PartialEq)]
pub struct Building {
    pub rings: Vec<Vec<Point>>,
    pub height: f32,
    pub base: f32,
    pub kind: BuildingKind,
    pub uid: u64,
    pub ground: f32,
    pub bridge: bool,
}

/// 建築在地圖上的擺放資料，繪製所需的全部（不含地圖本身）：節點
/// （位置與轉向）、模型、縮放與項目 uid；地點預製件另有其變體與
/// 道路進入點（此時模型是預製件的 token）。
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    pub node: Node,
    pub model: u64,
    pub scale: [f32; 3],
    pub uid: u64,
    pub prefab: Option<PrefabLook>,
}

/// 地點預製件的擺放外觀：模型變體（token），以及道路進入點
/// （其第一個節點：自身空間的 x、y、z），地面由此推斷。
#[derive(Clone, Copy, Debug)]
pub struct PrefabLook {
    pub variant: u64,
    pub road: [f32; 3],
}

/// 各材質是否不繪製的快取，按路徑保存，供整張地圖的模型共用
/// （預製件之間共用材質），可跨執行緒使用。
#[derive(Default)]
pub struct UnseenMaterials(std::sync::Mutex<HashMap<String, bool>>);

// ── 小型共用判斷 ────────────────────────────────────────────────

/// 點 (x, z) 是否在範圍 `[x0, z0, x1, z1]` 內（含邊界）。
fn within_bounds(bounds: [f32; 4], x: f32, z: f32) -> bool {
    x >= bounds[0] && x <= bounds[2] && z >= bounds[1] && z <= bounds[3]
}

/// 點 (x, z) 是否在範圍 `[x0, z0, x1, z1]` 外。與 [`within_bounds`] 分開寫，
/// 使各呼叫點對 NaN 的原有行為保持不變。
fn outside_bounds(bounds: [f32; 4], x: f32, z: f32) -> bool {
    x < bounds[0] || x > bounds[2] || z < bounds[1] || z > bounds[3]
}

/// `.mat` 宣告的效果名（`effect : "eut2.none.rfx" {`，或舊式的
/// `material : "…"`）；沒有宣告時為 `None`。
fn declared_effect(mat: &str) -> Option<&str> {
    let line = mat
        .lines()
        .map(str::trim_start)
        .find(|line| line.starts_with("effect") || line.starts_with("material"))?;
    line.split('"').nth(1)
}

// ── 讀取模型檔案 ────────────────────────────────────────────────

/// 由 `.pmg` 讀模型的包圍盒（模型的 `.pmd` 路徑換上 `.pmg` 副檔名）；
/// 不是本程式能讀的 `.pmg` 時為 `None`。
pub fn model_box(pmg: &[u8]) -> Option<ModelBox> {
    let (min, max) = Pmg::read(pmg)?.model_box()?;
    let sane = min.iter().chain(&max).all(|v| v.is_finite()) && (0..3).all(|axis| min[axis] <= max[axis]);
    sane.then_some(ModelBox { min, max })
}

/// `.pmg` 每一部分的定位點，依其原有次序；不是能讀的 `.pmg` 時為 `None`。
pub fn model_locators(pmg: &[u8]) -> Option<Vec<Locator>> {
    let model = Pmg::read(pmg)?;
    let mut locators = Vec::new();
    for part in 0..model.part_count()? {
        for index in model.part(part)?.locators {
            let locator = model.locator(index)?;
            let name = crate::token::token_to_string(locator.name)?;
            let (position, rotation) = (locator.position, locator.rotation);
            if position.iter().chain(&rotation).any(|v| !v.is_finite()) {
                return None;
            }
            locators.push(Locator { name, position, rotation });
        }
    }
    Some(locators)
}

/// 模型的三角形（每三個角點：x、y、z，米，模型自身軸向）；不是能讀的
/// 模型、或其部件記錄不在檔案內時為 `None`（讀不到的部件或三角形略過）。
pub fn model_triangles(pmg: &[u8]) -> Option<Vec<[[f32; 3]; 3]>> {
    shown_triangles(pmg, None)
}

/// 只取 `shown` 所示部件（見 [`visible_pieces`]）的三角形，或全部。
pub fn shown_triangles(pmg: &[u8], shown: Option<&[bool]>) -> Option<Vec<[[f32; 3]; 3]>> {
    let model = Pmg::read(pmg)?;
    let mut triangles = Vec::new();
    for index in 0..model.piece_count()? {
        if shown.is_some_and(|shown| !shown.get(index).copied().unwrap_or(true)) {
            continue;
        }
        // 讀不到的部件或三角形略過、其餘照畫，不因一處損壞丟掉整個模型；
        // 三角形只取到檔案實際持有的索引為止（其數目是檔案自稱的）。
        let Some(piece) = model.piece(index) else { continue };
        if piece.stride < 12 {
            continue;
        }
        triangles.extend(model.triangles(&piece));
    }
    Some(triangles)
}

/// `.pmg` 的部件在 `variant` 變體（token：項目的）中哪些可見：依其
/// `.pmd` 中各部分在該變體的 `visible` 屬性。描述檔讀不到或沒有該變體
/// 時為 `None`（此時視為全部可見）。
pub fn visible_pieces(pmd: &[u8], pmg: &[u8], variant: u64) -> Option<Vec<bool>> {
    let pmd = Pmd::read(pmd)?;
    let chosen = pmd.variant(variant)?;
    let visible_token = crate::token::string_to_token("visible")?;
    let model = Pmg::read(pmg)?;
    if model.part_count()? != pmd.parts() {
        return None;
    }
    let pieces = model.piece_count()?;
    let mut shown = vec![true; pieces];
    for part in 0..pmd.parts() {
        if pmd.part_visible(part, chosen, visible_token) != Some(false) {
            continue;
        }
        let range = model.part(part)?.pieces;
        let (start, end) = (range.start, range.end.min(pieces));
        if start < end {
            shown[start..end].fill(false);
        }
    }
    Some(shown)
}

/// `.pmd` 的材質（第一種外觀的）：其 `.mat` 路徑。
pub fn pmd_materials(pmd: &[u8]) -> Vec<String> {
    Pmd::read(pmd).map_or_else(Vec::new, |pmd| pmd.materials(None))
}

/// `.mat` 的效果是否屬於不繪製者（碰撞網格、只投陰影）。
pub fn unseen_material(mat: &str) -> bool {
    let Some(effect) = declared_effect(mat) else { return false };
    HIDDEN_EFFECTS
        .iter()
        .any(|hidden| effect == *hidden || effect.strip_prefix(hidden).is_some_and(|rest| rest.starts_with('.')))
}

impl UnseenMaterials {
    /// 路徑的材質是否不繪製（只讀一次；讀不到者視為會繪製）。
    fn is_hidden(&self, files: &GameFiles, path: String) -> bool {
        if let Some(&known) = self.0.lock().unwrap_or_else(|e| e.into_inner()).get(&path) {
            return known;
        }
        // 在鎖外讀檔：答案取決於檔案，哪條執行緒先找到都一樣。
        let read = files.read(&path).ok().flatten();
        let unseen = read.is_some_and(|mat| unseen_material(&String::from_utf8_lossy(&mat)));
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(path, unseen);
        unseen
    }
}

/// 預製件模型的部件在其項目 `variant` 中哪些看得見：變體顯示的
/// （[`visible_pieces`]；`pmd_path` 的 `.pmd` 沒說明時全部顯示）且會繪製的
/// （不繪製效果的材質捨棄，各材質的答案保存在 `unseen` 快取）。
/// `.pmg` 讀不到時為 `None`。
pub fn seen_pieces(
    files: &GameFiles,
    pmd_path: &str,
    pmg: &[u8],
    variant: u64,
    unseen: &UnseenMaterials,
) -> Option<Vec<bool>> {
    let model = Pmg::read(pmg)?;
    let pieces = model.piece_count()?;
    let pmd = files.read(pmd_path).ok().flatten().unwrap_or_default();
    let mut seen = visible_pieces(&pmd, pmg, variant).unwrap_or_else(|| vec![true; pieces]);
    let unseen: Vec<bool> = pmd_materials(&pmd).into_iter().map(|path| unseen.is_hidden(files, path)).collect();
    for (piece, seen) in seen.iter_mut().enumerate() {
        let material = model.material(piece);
        if material.and_then(|material| unseen.get(material)).copied().unwrap_or(false) {
            *seen = false;
        }
    }
    Some(seen)
}

// ── 形狀入口 ────────────────────────────────────────────────────

/// 由 `.pmg` 求模型形狀；不是能讀的 `.pmg` 時為 `None`。
pub fn model_shape(pmg: &[u8]) -> Option<ModelShape> {
    shape_with_ground(pmg, Ground::Level)
}

/// 預製件模型的形狀：只取 `shown` 所示部件（其項目變體，見
/// [`seen_pieces`]），地面由道路進入點 `road` 推斷；不是能讀的
/// `.pmg` 時為 `None`。
pub fn prefab_shape(pmg: &[u8], shown: Option<&[bool]>, road: [f32; 3]) -> Option<ModelShape> {
    let model_box = model_box(pmg)?;
    let parts = shown_triangles(pmg, shown)
        .map(|triangles| trace(&model_box, &triangles, Ground::Own(road)))
        .unwrap_or_default();
    Some(ModelShape { model_box, parts })
}

/// 模型是否橋樑或橋樑的一部分（在以建築繪製者之中）：遊戲把這類模型
/// 歸入地標目錄，檔名帶 bridge、viaduct、overpass、pillar 或 abutment。
pub fn is_bridge(path: &str) -> bool {
    path.rsplit('/').next().is_some_and(|file| ["bridge", "viaduct", "overpass", "pillar", "abutment"].iter().any(|name| file.contains(name)))
}

/// 以指定地面基準求模型形狀。
fn shape_with_ground(pmg: &[u8], ground: Ground) -> Option<ModelShape> {
    let model_box = model_box(pmg)?;
    let parts = model_triangles(pmg).map(|triangles| trace(&model_box, &triangles, ground)).unwrap_or_default();
    Some(ModelShape { model_box, parts })
}

// ── 俯視格網 ────────────────────────────────────────────────────

/// 模型俯視的格網：每格邊長 `size` 米，由 (`origin_x`, `origin_z`) 起，
/// `width` × `height` 格。
#[derive(Clone, Copy)]
struct Raster {
    size: f32,
    origin_x: f32,
    origin_z: f32,
    width: usize,
    height: usize,
}

impl Raster {
    /// 描模型形狀用的格網。
    fn for_box(model_box: &ModelBox) -> Self {
        let span = (model_box.max[0] - model_box.min[0]).max(model_box.max[2] - model_box.min[2]);
        let cell = BASE_CELL_SIZE.max(span / MAX_GRID_SIDE as f32);
        let (x0, z0) = (model_box.min[0] - cell / 2.0, model_box.min[2] - cell / 2.0);
        let cols = ((model_box.max[0] - x0) / cell).floor() as usize + 1;
        let rows = ((model_box.max[2] - z0) / cell).floor() as usize + 1;
        Raster { size: cell, origin_x: x0, origin_z: z0, width: cols, height: rows }
    }

    /// 線段 p→q（x、z）在格網上的範圍，以其長度的比例表示（起、訖）；
    /// 從不落在格網上時為 `None`。格網邊界向外多算一格，免得貼邊的點被漏掉。
    fn segment_span(&self, p: [f32; 2], q: [f32; 2]) -> Option<(f32, f32)> {
        let low = [self.origin_x - self.size, self.origin_z - self.size];
        let high = [self.origin_x + (self.width + 1) as f32 * self.size, self.origin_z + (self.height + 1) as f32 * self.size];
        let (mut enter, mut exit) = (0.0f32, 1.0f32);
        for axis in 0..2 {
            let along = q[axis] - p[axis];
            if along == 0.0 {
                if p[axis] < low[axis] || p[axis] > high[axis] {
                    return None;
                }
                continue;
            }
            let (a, b) = ((low[axis] - p[axis]) / along, (high[axis] - p[axis]) / along);
            enter = enter.max(a.min(b));
            exit = exit.min(a.max(b));
        }
        (enter <= exit).then_some((enter, exit))
    }

    /// 點 (x, z) 所在的格索引；在格網外時為 `None`。
    fn index_at(&self, x: f32, z: f32) -> Option<usize> {
        let (col, row) = (((x - self.origin_x) / self.size).floor(), ((z - self.origin_z) / self.size).floor());
        (col >= 0.0 && row >= 0.0 && col < self.width as f32 && row < self.height as f32)
            .then(|| row as usize * self.width + col as usize)
    }

    /// 把每個三角形在其覆蓋的格上的高度交給 `mark`（格、最低、最高）。
    fn rasterize(&self, triangles: &[[[f32; 3]; 3]], mark: &mut dyn FnMut(usize, f32, f32)) {
        let (cell, x0, z0) = (self.size, self.origin_x, self.origin_z);
        let mut heights: Vec<(usize, f32)> = Vec::new();
        for [a, b, c] in triangles {
            let (low_y, high_y) = (a[1].min(b[1]).min(c[1]), a[1].max(b[1]).max(c[1]));
            // 陡面（牆、柱側：與水平夾角逾 60°）取其覆蓋的每一格、整段高度；
            // 緩面逐格取該處高度。邊以俯視每半格取一點。
            let normal = [
                (b[1] - a[1]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[1] - a[1]),
                (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]),
                (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]),
            ];
            let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
            let steep = normal[1].abs() < 0.5 * length;
            for (p, q) in [(a, b), (b, c), (c, a)] {
                let Some((enter, exit)) = self.segment_span([p[0], p[2]], [q[0], q[2]]) else { continue };
                let span = (((q[0] - p[0]).hypot(q[2] - p[2])) / (cell * 0.5)).ceil().max(1.0);
                let mut at = |t: f32| {
                    if let Some(i) = self.index_at(p[0] + (q[0] - p[0]) * t, p[2] + (q[2] - p[2]) * t) {
                        heights.push((i, p[1] + (q[1] - p[1]) * t));
                    }
                };
                if span <= MAX_EDGE_SAMPLES {
                    let steps = span as usize;
                    let first = ((enter * span).floor().max(0.0) as usize).saturating_sub(1);
                    let last = ((exit * span).ceil() as usize).saturating_add(1).min(steps);
                    for k in first..=last {
                        at(k as f32 / steps as f32);
                    }
                } else {
                    let length = (exit - enter) * (q[0] - p[0]).hypot(q[2] - p[2]);
                    let steps = (length / (cell * 0.5)).ceil().clamp(1.0, MAX_EDGE_SAMPLES) as usize;
                    for k in 0..=steps {
                        at(enter + (exit - enter) * (k as f32 / steps as f32));
                    }
                }
            }
            // 面本身：格中心被覆蓋的每一格，取其該處高度（屋頂）或整段高度（陡面）。
            let area = (b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2]);
            let (min_x, max_x) = (a[0].min(b[0]).min(c[0]), a[0].max(b[0]).max(c[0]));
            let (min_z, max_z) = (a[2].min(b[2]).min(c[2]), a[2].max(b[2]).max(c[2]));
            let first_col = (((min_x - x0) / cell).floor().max(0.0)) as usize;
            let first_row = (((min_z - z0) / cell).floor().max(0.0)) as usize;
            let last_col = (((max_x - x0) / cell).floor().max(0.0) as usize).min(self.width - 1);
            let last_row = (((max_z - z0) / cell).floor().max(0.0) as usize).min(self.height - 1);
            if area.abs() >= 1e-6 {
                for row in first_row..=last_row {
                    for col in first_col..=last_col {
                        let (x, z) = (x0 + (col as f32 + 0.5) * cell, z0 + (row as f32 + 0.5) * cell);
                        let wb = ((b[0] - x) * (c[2] - z) - (c[0] - x) * (b[2] - z)) / area;
                        let wc = ((c[0] - x) * (a[2] - z) - (a[0] - x) * (c[2] - z)) / area;
                        let wa = 1.0 - wb - wc;
                        if wa >= 0.0
                            && wb >= 0.0
                            && wc >= 0.0
                            && let Some(i) = self.index_at(x, z)
                        {
                            heights.push((i, wa * a[1] + wb * b[1] + wc * c[1]));
                        }
                    }
                }
            }
            if steep {
                heights.sort_unstable_by_key(|&(i, _)| i);
                for run in heights.chunk_by(|a, b| a.0 == b.0) {
                    mark(run[0].0, low_y, high_y);
                }
            } else {
                for &(i, y) in &heights {
                    mark(i, y, y);
                }
            }
            heights.clear();
        }
    }

    /// 每格的地面：裸露且與道路進入點地面相連者取其最低面，
    /// 其餘取最近一格的（逐格擴散）；沒有一格相連時全用道路高度。
    fn infer_ground(&self, triangles: &[[[f32; 3]; 3]], road: [f32; 3]) -> Vec<f32> {
        let count = self.width * self.height;
        let (mut low, mut high) = (vec![f32::INFINITY; count], vec![f32::NEG_INFINITY; count]);
        self.rasterize(triangles, &mut |i, y0, y1| {
            low[i] = low[i].min(y0);
            high[i] = high[i].max(y1);
        });
        // 地面：由道路進入點附近（水平距離與高度差都在門檻內）的裸露格出發，
        // 逐格擴散，相鄰高差不超過門檻（平屋頂也是裸露的，但牆與落差把它與
        // 地面隔開）。道路附近一格也沒有時（棚頂下的油泵島、沒有自己的場地），
        // 全用道路高度。
        let bare = |i: usize| low[i].is_finite() && high[i] - low[i] < MIN_SOLID_TOP;
        let mut level = vec![f32::NAN; count];
        let mut queue = std::collections::VecDeque::new();
        let near_road = |i: usize| {
            let (x, z) = (
                self.origin_x + ((i % self.width) as f32 + 0.5) * self.size,
                self.origin_z + ((i / self.width) as f32 + 0.5) * self.size,
            );
            (x - road[0]).hypot(z - road[2]) <= ROAD_SEED_REACH && (low[i] - road[1]).abs() <= MAX_GROUND_STEP
        };
        queue.extend((0..count).filter(|&i| bare(i) && near_road(i)));
        if queue.is_empty() {
            return vec![road[1]; count];
        }
        for &i in &queue {
            level[i] = low[i];
        }
        while let Some(i) = queue.pop_front() {
            let (row, col) = (i / self.width, i % self.width);
            for (r, c) in neighbours(row, col) {
                if r >= self.height || c >= self.width {
                    continue;
                }
                let j = r * self.width + c;
                if level[j].is_nan() && bare(j) && (low[j] - low[i]).abs() <= MAX_GROUND_STEP {
                    level[j] = low[j];
                    queue.push_back(j);
                }
            }
        }
        // 其餘各處（建築或屋頂之下、庭院內）取最近地面的高度。
        queue.extend((0..count).filter(|&i| !level[i].is_nan()));
        while let Some(i) = queue.pop_front() {
            let (row, col) = (i / self.width, i % self.width);
            for (r, c) in neighbours(row, col) {
                if r < self.height && c < self.width && level[r * self.width + c].is_nan() {
                    level[r * self.width + c] = level[i];
                    queue.push_back(r * self.width + c);
                }
            }
        }
        level
    }
}

// ── 地面高度與形狀描繪 ──────────────────────────────────────────

/// 模型各處的地面高度（見 [`Ground`]）：模型的 0，或預製件自身推斷的地面。
pub struct Levels {
    raster: Raster,
    heights: Option<Vec<f32>>,
}

impl Levels {
    /// 由包圍盒、三角形與地面基準建立。
    pub fn new(model_box: &ModelBox, triangles: &[[[f32; 3]; 3]], ground: Ground) -> Self {
        let grid = Raster::for_box(model_box);
        let levels = match ground {
            Ground::Own(road) => Some(grid.infer_ground(triangles, road)),
            Ground::Level => None,
        };
        Self { raster: grid, heights: levels }
    }

    /// (x, z) 處的地面高度（模型自身空間）：最近一格的，格網外亦然。
    pub fn at(&self, x: f32, z: f32) -> f32 {
        let Some(levels) = &self.heights else { return 0.0 };
        let Raster { size: cell, origin_x: x0, origin_z: z0, width: cols, height: rows, .. } = self.raster;
        let col = (((x - x0) / cell).floor().max(0.0) as usize).min(cols - 1);
        let row = (((z - z0) / cell).floor().max(0.0) as usize).min(rows - 1);
        levels[row * cols + col]
    }
}

/// 格的四鄰（上、下、左、右，次序固定以保持搜尋的 tie-breaking）；
/// 越界的鄰居以 wrapping 表示，呼叫方自行檢查範圍。
fn neighbours(row: usize, col: usize) -> [(usize, usize); 4] {
    [(row.wrapping_sub(1), col), (row + 1, col), (row, col.wrapping_sub(1)), (row, col + 1)]
}

/// 高度值分帶：排序去重後，相鄰值相差不超過門檻者併入同一帶；
/// 每帶記錄其最低與最高值。
fn height_bands(mut values: Vec<f32>) -> Vec<(f32, f32)> {
    values.sort_by(f32::total_cmp);
    values.dedup();
    let mut bands: Vec<(f32, f32)> = Vec::new();
    for value in values {
        match bands.last_mut() {
            Some(band) if value - band.1 <= (0.1 * band.1).max(MIN_SOLID_TOP) => band.1 = value,
            _ => bands.push((value, value)),
        }
    }
    bands
}

/// 值所屬的帶：第一個最高值不小於它的帶；找不到時回 0（沿用原有行為）。
fn band_index(bands: &[(f32, f32)], value: f32) -> usize {
    bands.iter().position(|band| value <= band.1).unwrap_or(0)
}

/// 一組環的淨面積：外環減去各孔洞。
fn net_ring_area(rings: &[Vec<Point>]) -> f32 {
    rings.first().map_or(0.0, |ring| enclosed_area(ring))
        - rings.iter().skip(1).map(|ring| enclosed_area(ring)).sum::<f32>()
}

/// 每格的高度柱分類：落地部分的頂（至第一道夠高的空隙為止），以及
/// 其上方懸起部分的底；沒有者分別為負／正無限。
fn column_tops(column: &[u64], high: &[f32], step: f32, clear: u32) -> (Vec<f32>, Vec<f32>) {
    let height_of = |step_index: u32| step_index as f32 * step;
    let mut ground_top = vec![f32::NEG_INFINITY; column.len()];
    let mut upper_bottom = vec![f32::INFINITY; column.len()];
    for i in 0..column.len() {
        let heights = column[i];
        if heights == 0 || high[i] < MIN_SOLID_TOP {
            continue;
        }
        let lowest = heights.trailing_zeros();
        if lowest > clear {
            upper_bottom[i] = height_of(lowest);
            continue;
        }
        let (mut last, mut gap) = (lowest, 0.0);
        for index in lowest + 1..HEIGHT_BANDS {
            if heights & (1 << index) != 0 {
                (last, gap) = (index, 0.0);
            } else {
                gap += step;
                if gap >= COLUMN_GAP && height_of(index + 1) >= GROUND_CLEARANCE {
                    break;
                }
            }
        }
        ground_top[i] = height_of(last + 1).min(high[i]);
        let above = if last + 1 < HEIGHT_BANDS { heights >> (last + 1) } else { 0 };
        if above != 0 {
            upper_bottom[i] = height_of(last + 1 + above.trailing_zeros());
        }
    }
    (ground_top, upper_bottom)
}

/// 模型的俯視分段：三角形鋪上格網，每格記錄模型在其上方佔據的高度
/// （相對 `ground` 的高度柱）；每格分出落地部分（至第一道空隙為止）與
/// 懸起部分；底部與頂部相近的格描成輪廓。
pub fn trace(model_box: &ModelBox, triangles: &[[[f32; 3]; 3]], ground: Ground) -> Vec<ShapePart> {
    trace_levelled(model_box, triangles, ground).0
}

/// 同 [`trace`]，並一併回傳量度所用的地面高度（[`Levels`]），
/// 供保留落地物時重用，不必算兩次。
pub fn trace_levelled(model_box: &ModelBox, triangles: &[[[f32; 3]; 3]], ground: Ground) -> (Vec<ShapePart>, Levels) {
    let grid = Raster::for_box(model_box);
    let Raster { size: cell, origin_x: x0, origin_z: z0, width: cols, height: rows, .. } = grid;
    let own = matches!(ground, Ground::Own(_));
    let levelled = Levels::new(model_box, triangles, ground);
    let levels = &levelled.heights;
    let level = |i: usize| levels.as_ref().map_or(0.0, |levels| levels[i]);
    let reach = match levels {
        None => model_box.max[1],
        Some(levels) => levels.iter().map(|level| model_box.max[1] - level).fold(0.0, f32::max),
    };
    let step = BASE_HEIGHT_STEP.max(reach / HEIGHT_BANDS as f32);
    let step_of = |y: f32| ((y / step).floor().max(0.0) as u32).min(HEIGHT_BANDS - 1);
    let (mut column, mut high) = (vec![0u64; cols * rows], vec![f32::NEG_INFINITY; cols * rows]);
    // 每格相對其地面的高度柱：以步距分段，低於地面的併入第一段。
    grid.rasterize(triangles, &mut |at, y0, y1| {
        let (y0, y1) = (y0 - level(at), y1 - level(at));
        column[at] |= (u64::MAX >> (63 - step_of(y1))) & (u64::MAX << step_of(y0));
        high[at] = high[at].max(y1);
    });
    let at = |row: usize, col: usize| row * cols + col;
    let clear = step_of(GROUND_CLEARANCE);
    let (ground_top, upper_bottom) = column_tops(&column, &high, step, clear);
    // 落地物（牆、柱、塔身、棚下油泵）向外擴一格，封住兩格以內的缺口（門）。
    let solid: Vec<bool> = (0..cols * rows).map(|i| high[i] >= MIN_SOLID_TOP).collect();
    let standing: Vec<bool> = (0..cols * rows).map(|i| ground_top[i] >= MIN_SOLID_TOP).collect();
    let mut blocked = vec![false; cols * rows];
    for row in 0..rows {
        for col in 0..cols {
            if standing[at(row, col)] {
                for r in row.saturating_sub(1)..=(row + 1).min(rows - 1) {
                    for c in col.saturating_sub(1)..=(col + 1).min(cols - 1) {
                        blocked[at(r, c)] = true;
                    }
                }
            }
        }
    }
    // 與外界相通的空地：由格網邊緣出發，穿過未被封住的格。
    let mut open = vec![false; cols * rows];
    let mut queue: Vec<(usize, usize)> = Vec::new();
    for row in 0..rows {
        for col in 0..cols {
            if (row == 0 || col == 0 || row == rows - 1 || col == cols - 1) && !blocked[at(row, col)] {
                open[at(row, col)] = true;
                queue.push((row, col));
            }
        }
    }
    while let Some((row, col)) = queue.pop() {
        for (r, c) in neighbours(row, col) {
            if r < rows && c < cols && !open[at(r, c)] && !blocked[at(r, c)] {
                open[at(r, c)] = true;
                queue.push((r, c));
            }
        }
    }
    // 被擴格封住但本身沒有落地物、又鄰接空地的格（柱旁的棚頂下）也是空地：
    // 封格擋住的是擴散，不是地面。（屋內沿牆的窄條鄰接的是屋中央，不是空地。）
    let beside_open: Vec<bool> = (0..cols * rows)
        .map(|i| {
            let (row, col) = (i / cols, i % cols);
            blocked[i]
                && !standing[i]
                && neighbours(row, col)
                    .iter()
                    .any(|&(r, c)| r < rows && c < cols && open[at(r, c)])
        })
        .collect();
    for (i, beside) in beside_open.into_iter().enumerate() {
        open[i] |= beside;
    }
    // 每格的分段：落地者由地面升到其頂（沒有落地物而空地又到不了的格，
    // 如屋頂下的屋中央，整格算落地）；懸起者由其最低點升到格頂
    // （油泵上的棚、塔上艙、空地上的雨棚）。
    let mut ground: Vec<Option<f32>> = vec![None; cols * rows];
    let mut lifted: Vec<Option<(f32, f32)>> = vec![None; cols * rows];
    for i in 0..cols * rows {
        if !solid[i] {
            continue;
        }
        if standing[i] {
            ground[i] = Some(ground_top[i]);
            if upper_bottom[i].is_finite() {
                lifted[i] = Some((upper_bottom[i], high[i]));
            }
        } else if open[i] && upper_bottom[i].is_finite() {
            lifted[i] = Some((upper_bottom[i], high[i]));
        } else {
            ground[i] = Some(high[i]);
        }
    }
    // 空地上的頂若沿邊至少半數被牆圍住，是開了門或一面敞開的建築
    // （車庫大廳、場地可達其地面），不是懸在空地上的棚：改由地面起算。
    let mut seen = vec![false; cols * rows];
    let roof_only =
        |i: usize, ground: &[Option<f32>], lifted: &[Option<(f32, f32)>]| lifted[i].is_some() && ground[i].is_none();
    for start in 0..cols * rows {
        if seen[start] || !roof_only(start, &ground, &lifted) {
            continue;
        }
        let (mut roof, mut queue) = (vec![start], vec![start]);
        seen[start] = true;
        let (mut edges, mut walled) = (0usize, 0usize);
        while let Some(i) = queue.pop() {
            let (row, col) = (i / cols, i % cols);
            for (r, c) in neighbours(row, col) {
                let inside = r < rows && c < cols;
                if inside && roof_only(at(r, c), &ground, &lifted) {
                    if !seen[at(r, c)] {
                        seen[at(r, c)] = true;
                        roof.push(at(r, c));
                        queue.push(at(r, c));
                    }
                    continue;
                }
                edges += 1;
                walled += usize::from(inside && standing[at(r, c)]);
            }
        }
        if walled as f32 >= ENCLOSED_EDGE_SHARE * edges as f32 {
            for i in roof {
                (ground[i], lifted[i]) = (Some(high[i]), None);
            }
        }
    }
    // 預製件場地周圍的圍欄、矮牆與樹籬（窄於兩倍侵蝕距離）不論是否連著
    // 建築都捨棄：侵蝕後再膨脹回來，窄者消失、其餘回復。
    if own {
        let reach = (THIN_ERODE_REACH / cell).round() as usize;
        let kept = morph_open(&ground.iter().map(Option::is_some).collect::<Vec<_>>(), rows, cols, reach);
        let kept_lifted = morph_open(&lifted.iter().map(Option::is_some).collect::<Vec<_>>(), rows, cols, reach);
        for i in 0..cols * rows {
            if !kept[i] {
                ground[i] = None;
            }
            if !kept_lifted[i] {
                lifted[i] = None;
            }
        }
    }
    // 頂與底各自的高度帶：與帶頂相差超過門檻者另起一帶。
    let tops = height_bands(ground.iter().flatten().copied().chain(lifted.iter().flatten().map(|&(_, top)| top)).collect());
    let bottoms = height_bands(lifted.iter().flatten().map(|&(bottom, _)| bottom).collect());
    // 每格所屬分段的鍵：落地者底帶為 None，懸起者帶底帶。
    let mut keys: Vec<(Option<usize>, usize)> = Vec::new();
    let ground_key: Vec<Option<(Option<usize>, usize)>> =
        ground.iter().map(|top| top.map(|top| (None, band_index(&tops, top)))).collect();
    let lifted_key: Vec<Option<(Option<usize>, usize)>> = lifted
        .iter()
        .map(|part| part.map(|(bottom, top)| (Some(band_index(&bottoms, bottom)), band_index(&tops, top))))
        .collect();
    keys.extend(ground_key.iter().flatten().copied());
    keys.extend(lifted_key.iter().flatten().copied());
    keys.sort_unstable();
    keys.dedup();
    let corner = |(col, row): (u16, u16)| -> Point { [x0 + f32::from(col) * cell, z0 + f32::from(row) * cell] };
    let mut parts = Vec::new();
    for wanted in keys {
        let (bottom_band, top_band) = wanted;
        // 底取帶的最低值（薄板不薄於模型本身），頂取帶的最高值。
        let bottom = bottom_band.map_or(0.0, |band| bottoms[band].0);
        let top = tops[top_band].1;
        let cells = if bottom_band.is_some() { &lifted_key } else { &ground_key };
        let shapes =
            region_outlines(rows as u16, cols as u16, |row, col| cells[at(row.into(), col.into())] == Some(wanted));
        for shape in shapes {
            let rings: Vec<Vec<Point>> = shape
                .iter()
                .map(|ring| simplify_ring(&ring.iter().map(|&c| corner(c)).collect::<Vec<_>>(), RING_SIMPLIFY_TOLERANCE))
                .filter(|ring| ring.len() >= 3)
                .collect();
            let area = net_ring_area(&rings);
            let length: f32 = rings.iter().map(|ring| perimeter(ring)).sum();
            let thin = own && 2.0 * area < MIN_PART_THICKNESS * length;
            if area >= MIN_PART_AREA && !rings.is_empty() && !thin {
                parts.push((area, ShapePart { rings, bottom, top }));
            }
        }
    }
    // 按面積由大至小保留（穩定排序，同面積保持原有次序）。
    parts.sort_by(|a, b| b.0.total_cmp(&a.0));
    parts.truncate(if own { MAX_PREFAB_PARTS } else { MAX_MODEL_PARTS });
    let mut parts: Vec<ShapePart> = parts.into_iter().map(|(_, part)| part).collect();
    // 被捨棄的分段會在周圍留下孔洞，令實心屋頂透光。孔洞只有在模型該處
    // 本來無物、或有保留下來的分段時，才是真正的空地或庭院。
    let covers = |part: &ShapePart, p: Point| contains(&part.rings[0], p) && !part.rings[1..].iter().any(|hole| contains(hole, p));
    for index in 0..parts.len() {
        let left_out = |hole: &Vec<Point>| {
            let ([x_low, z_low], [x_high, z_high]) = hole.iter().fold(([f32::MAX; 2], [f32::MIN; 2]), |(low, high), p| {
                ([low[0].min(p[0]), low[1].min(p[1])], [high[0].max(p[0]), high[1].max(p[1])])
            });
            let (mut all, mut lost) = (0, 0);
            for row in ((z_low - z0) / cell) as usize..=(((z_high - z0) / cell) as usize).min(rows - 1) {
                for col in ((x_low - x0) / cell) as usize..=(((x_high - x0) / cell) as usize).min(cols - 1) {
                    let p = [x0 + (col as f32 + 0.5) * cell, z0 + (row as f32 + 0.5) * cell];
                    if contains(hole, p) {
                        all += 1;
                        lost += usize::from(solid[at(row, col)] && !parts.iter().enumerate().any(|(other, part)| other != index && covers(part, p)));
                    }
                }
            }
            lost * 2 > all
        };
        let kept: Vec<Vec<Point>> = parts[index].rings[1..].iter().filter(|hole| !left_out(hole)).cloned().collect();
        parts[index].rings.truncate(1);
        parts[index].rings.extend(kept);
    }
    (parts, levelled)
}

// ── 形態運算與環的量度 ──────────────────────────────────────────

/// `mask`（`rows` × `cols`）經侵蝕再膨脹各 `reach` 格後剩下的格：
/// 窄於兩倍 `reach` 者消失，其餘回復原狀。
fn morph_open(mask: &[bool], rows: usize, cols: usize, reach: usize) -> Vec<bool> {
    let sums = |cells: &[bool]| -> Vec<u32> {
        let mut sums = vec![0u32; (rows + 1) * (cols + 1)];
        for row in 0..rows {
            for col in 0..cols {
                sums[(row + 1) * (cols + 1) + col + 1] = u32::from(cells[row * cols + col])
                    + sums[row * (cols + 1) + col + 1]
                    + sums[(row + 1) * (cols + 1) + col]
                    - sums[row * (cols + 1) + col];
            }
        }
        sums
    };
    let window = |sums: &[u32], row: usize, col: usize| -> (u32, usize) {
        let (r0, c0) = (row.saturating_sub(reach), col.saturating_sub(reach));
        let (r1, c1) = ((row + reach + 1).min(rows), (col + reach + 1).min(cols));
        let count = sums[r1 * (cols + 1) + c1] + sums[r0 * (cols + 1) + c0]
            - sums[r0 * (cols + 1) + c1]
            - sums[r1 * (cols + 1) + c0];
        (count, (2 * reach + 1) * (2 * reach + 1))
    };
    let all = sums(mask);
    let worn: Vec<bool> = (0..rows * cols)
        .map(|i| {
            let (count, size) = window(&all, i / cols, i % cols);
            count as usize == size
        })
        .collect();
    let left = sums(&worn);
    (0..rows * cols).map(|i| mask[i] && window(&left, i / cols, i % cols).0 > 0).collect()
}

/// 環的周長（米）。
fn perimeter(ring: &[Point]) -> f32 {
    ring.iter().zip(ring.iter().cycle().skip(1)).map(|(a, b)| (b[0] - a[0]).hypot(b[1] - a[1])).sum()
}

/// 環的面積（平方米，不分方向）：以 f64 由其第一點起算
/// （在 f32 下由地圖中心起算，離中心 100 公里處的建築面積會差數千平方米）。
fn enclosed_area(ring: &[Point]) -> f32 {
    (crate::sea::signed_area(ring).abs() / 2.0) as f32
}

// ── 把形狀放到地圖上 ────────────────────────────────────────────

/// 把模型形狀放到 `node`、按 `scale` 縮放：其各分段（沒有分段時用
/// 包圍盒）；太小不算建築時回空。
pub fn place(shape: &ModelShape, node: &Node, scale: [f32; 3], kind: BuildingKind, uid: u64) -> Vec<Building> {
    let model = &shape.model_box;
    let (width, depth) =
        (((model.max[0] - model.min[0]) * scale[0]).abs(), ((model.max[2] - model.min[2]) * scale[2]).abs());
    let height = model.max[1] * scale[1].abs();
    if width.min(depth) < MIN_FOOTPRINT_SIDE || width * depth < MIN_FOOTPRINT_AREA || height < MIN_BUILDING_HEIGHT {
        return Vec::new();
    }
    let [w, _, y, _] = node.rotation;
    let yaw = 2.0 * y.atan2(w);
    let (sin, cos) = yaw.sin_cos();
    let at = |[x, z]: Point| -> Point {
        let (x, z) = (x * scale[0], z * scale[2]);
        [node.position[0] + x * cos + z * sin, node.position[2] - x * sin + z * cos]
    };
    let up = scale[1].abs();
    if shape.parts.is_empty() {
        let (x0, x1, z0, z1) = (model.min[0], model.max[0], model.min[2], model.max[2]);
        let base = match kind {
            BuildingKind::Canopy => (height - BOX_CANOPY_SLAB).max(0.0),
            _ => 0.0,
        };
        let ring = [[x0, z0], [x1, z0], [x1, z1], [x0, z1]].map(at).to_vec();
        return vec![Building { rings: vec![ring], height, base, kind, uid, ground: node.position[1], bridge: false }];
    }
    shape
        .parts
        .iter()
        .map(|part| Building {
            rings: part.rings.iter().map(|ring| ring.iter().copied().map(at).collect()).collect(),
            height: part.top * up,
            base: part.bottom * up,
            // 懸在空地上的分段是車可駛入其下的棚頂（加油站、邊境站、店門上方），
            // 不論其模型歸哪個目錄：在車上方時略去。落地者是建築。
            kind: if part.bottom > 0.0 {
                BuildingKind::Canopy
            } else if kind == BuildingKind::Canopy {
                BuildingKind::Building
            } else {
                kind
            },
            uid,
            ground: node.position[1],
            bridge: false,
        })
        .collect()
}

/// `map` 在 `bounds`（`[x0, z0, x1, z1]`）內的建築，以 [`Placement`] 表示，
/// 供放開地圖後繪製。
pub fn placements(map: &Map, models: &HashMap<u64, BuildingModel>, bounds: [f32; 4]) -> Vec<Placement> {
    map.models
        .iter()
        .filter(|placed| models.contains_key(&placed.model))
        .filter_map(|placed| {
            let node = *map.nodes.get(&placed.node)?;
            let [x, _, z] = node.position;
            within_bounds(bounds, x, z).then_some(Placement {
                node,
                model: placed.model,
                scale: placed.scale,
                uid: placed.uid,
                prefab: None,
            })
        })
        .collect()
}

/// `map` 在 `bounds` 內的地點預製件，以 [`Placement`] 表示：地圖標記為
/// 地點者（加油站、服務區、車庫、經銷商、酒店、休息區、招募處、地磅站：
/// 依其生成點與休息觸發器標記；以及公司的場站），在地圖上顯示。
/// 其建築是預製件模型的一部分，不是獨立模型。
pub fn prefab_placements(map: &Map, prefabs: &mut Prefabs, bounds: [f32; 4]) -> Vec<Placement> {
    let companies: HashSet<u64> = map
        .items
        .iter()
        .filter_map(|item| match item.data {
            ItemData::Company { prefab, .. } => Some(prefab),
            _ => None,
        })
        .collect();
    let mut placements = Vec::new();
    for item in &map.items {
        let ItemData::Prefab { flags, model, variant, nodes, origin, .. } = &item.data else { continue };
        if flags.hidden || flags.secret {
            continue;
        }
        let Some(prefab) = prefabs.get(*model) else { continue };
        if !companies.contains(&item.uid) && !area::has_places(prefab) {
            continue;
        }
        let (Some(own), Some(at)) =
            (prefab.nodes.get(*origin as usize), nodes.first().and_then(|uid| map.nodes.get(uid)))
        else {
            continue;
        };
        let [x, _, z] = at.position;
        if outside_bounds(bounds, x, z) {
            continue;
        }
        let node = PrefabPlacement::new(own, at).as_node();
        let Some(first) = prefab.nodes.first() else { continue };
        let road = [first.position[0], first.height, first.position[1]];
        let prefab = Some(PrefabLook { variant: *variant, road });
        placements.push(Placement { node, model: *model, scale: [1.0; 3], uid: item.uid, prefab });
    }
    placements.sort_by_key(|placed| placed.model);
    placements
}

// ── 結構組牆段 ──────────────────────────────────────────────────

/// 結構組一段牆的記錄：項目 uid、高度、起點、起點在遊戲中的高度。
type WallRecord = (u64, f32, Point, f32);

/// 地圖的結構組所成的建築（`map.walls`：沿曲線重複牆段拼成的建築；
/// 例如物流倉庫的結構組高 12 米、本身沒有屋頂，屋頂細節是牆頂的模型項目）。
/// 每段牆沿遊戲的曲線連接其兩端，在相接處接合；自行閉合（或接近閉合）的
/// 牆段串是建築輪廓，升到其最高牆的高度（其變體部件的頂部）。
/// 不閉合者（單牆、轉角）捨棄。以第一段牆的起點判斷是否在
/// `bounds`（`[x0, z0, x1, z1]`）內。
pub fn structure_buildings(
    map: &Map,
    sets: &HashMap<u64, StructureSet>,
    files: &GameFiles,
    bounds: [f32; 4],
) -> Vec<Building> {
    // 各結構組在各變體中的牆高，在建置執行緒上並行求（逐組求太慢）。
    let unseen = UnseenMaterials::default();
    let mut pairs: Vec<(u64, u64)> = map
        .walls
        .iter()
        .filter(|wall| sets.contains_key(&wall.model))
        .map(|wall| (wall.model, wall.variation))
        .collect();
    pairs.sort_unstable();
    pairs.dedup();
    let height = |&(model, variation): &(u64, u64)| variation_wall_top(&sets[&model], variation, files, &unseen);
    let found = crate::threads::in_order_telling(&pairs, 1, height, &mut |_| {});
    let heights: HashMap<(u64, u64), Option<f32>> = pairs.into_iter().zip(found).collect();
    // 每個結構組的牆分開接合：商場門面沿倉庫結構組的牆走，端點在同一處
    // 相遇，混在一起會互相誤認、兩者都閉合不了。
    let mut by_set: BTreeMap<u64, (Vec<Vec<Point>>, Vec<WallRecord>)> = BTreeMap::new();
    for wall in &map.walls {
        let (Some(start), Some(end)) = (map.nodes.get(&wall.start), map.nodes.get(&wall.end)) else { continue };
        let Some(height) = heights.get(&(wall.model, wall.variation)).copied().flatten() else { continue };
        let (lines, walls) = by_set.entry(wall.model).or_default();
        lines.push(road_curve(start, end));
        walls.push((wall.uid, height, [start.position[0], start.position[2]], start.position[1]));
    }
    // 各組的建築同樣在執行緒上求，保持組的次序。
    let sets: Vec<&(Vec<Vec<Point>>, Vec<WallRecord>)> = by_set.values().collect();
    let each = |(lines, walls): &&(Vec<Vec<Point>>, Vec<WallRecord>)| buildings_from_set(lines, walls, bounds);
    crate::threads::in_order_telling(&sets, 1, each, &mut |_| {}).into_iter().flatten().collect()
}

/// 一個結構組的牆段所成的建築（`lines` 與每段牆的記錄）：見 [`structure_buildings`]。
fn buildings_from_set(lines: &[Vec<Point>], walls: &[WallRecord], bounds: [f32; 4]) -> Vec<Building> {
    let mut buildings = Vec::new();
    for line in join_lines(lines, WALL_JOIN_TOLERANCE) {
        let Some(ring) = close_run(&line.points, line.pieces.len()) else { continue };
        let ring = simplify_ring(&ring, RING_SIMPLIFY_TOLERANCE);
        let (uid, _, at, ground) = walls[line.pieces[0]];
        if ring.len() < 3
            || enclosed_area(&ring) < MIN_FOOTPRINT_AREA
            || outside_bounds(bounds, at[0], at[1])
        {
            continue;
        }
        let height = line.pieces.iter().map(|&piece| walls[piece].1).fold(0.0, f32::max);
        buildings.push(Building { rings: vec![ring], height, base: 0.0, kind: BuildingKind::Building, uid, ground, bridge: false });
    }
    buildings
}

/// 一串牆（其點列，共 `walls` 段牆）作為建築輪廓，前提是它閉合：
/// 首尾相距在接合容差內；或至少三段牆、兩端延伸補回缺角
/// （末段向前延、首段向後延，在總長的容許比例內相交）；或跨越不超過
/// 總長容許比例的缺口。不閉合時為 `None`。
pub fn close_run(points: &[Point], walls: usize) -> Option<Vec<Point>> {
    let (&first, &last) = (points.first()?, points.last()?);
    let gap = (last[0] - first[0]).hypot(last[1] - first[1]);
    if gap <= WALL_JOIN_TOLERANCE {
        return (points.len() > 3).then(|| points[..points.len() - 1].to_vec());
    }
    if walls < 3 {
        return None;
    }
    let length: f32 = points.windows(2).map(|step| (step[1][0] - step[0][0]).hypot(step[1][1] - step[0][1])).sum();
    let reach = WALL_CORNER_LIMIT * length;
    // 每端的延伸方向：末段向前、首段向後（取至少一米內的點定方向）。
    let way = |from: Point, towards: Point| -> Option<Point> {
        let (dx, dz) = (from[0] - towards[0], from[1] - towards[1]);
        let length = dx.hypot(dz);
        (length > 1e-3).then(|| [dx / length, dz / length])
    };
    let far = |end: Point| move |p: &&Point| (p[0] - end[0]).hypot(p[1] - end[1]) >= 1.0;
    let on = points.iter().rev().find(far(last)).and_then(|&p| way(last, p));
    let back = points.iter().find(far(first)).and_then(|&p| way(first, p));
    if let (Some(on), Some(back)) = (on, back) {
        let cross = on[0] * back[1] - on[1] * back[0];
        if cross.abs() > 0.1 {
            let (dx, dz) = (first[0] - last[0], first[1] - last[1]);
            let t = (dx * back[1] - dz * back[0]) / cross;
            let s = (dx * on[1] - dz * on[0]) / cross;
            if (0.0..=reach).contains(&t) && (0.0..=reach).contains(&s) {
                let mut ring = points.to_vec();
                ring.push([last[0] + t * on[0], last[1] + t * on[1]]);
                return Some(ring);
            }
        }
    }
    (gap <= WALL_GAP_LIMIT * length).then(|| points.to_vec())
}

/// 結構組在 `variation` 變體中牆段高出其曲線多少（米）：其變體部件中
/// 會繪製者的頂部；變體沒指名任何部分時取整個模型。模型讀不到時為 `None`。
fn variation_wall_top(set: &StructureSet, variation: u64, files: &GameFiles, unseen: &UnseenMaterials) -> Option<f32> {
    let pmg = files.read(&format!("{}.pmg", set.path.strip_suffix(".pmd")?)).ok()??;
    let mut shown = seen_pieces(files, &set.path, &pmg, 0, unseen)?;
    if let Some(parts) = set.variations.get(&variation) {
        let model = Pmg::read(&pmg)?;
        let mut in_variation = vec![false; shown.len()];
        for part in 0..model.part_count()? {
            let part = model.part(part)?;
            if part.name.is_some_and(|name| parts.contains(&name)) {
                let (first, end) = (part.pieces.start, part.pieces.end.min(in_variation.len()));
                if first < end {
                    in_variation[first..end].fill(true);
                }
            }
        }
        if in_variation.iter().any(|&piece| piece) {
            for (seen, in_variation) in shown.iter_mut().zip(in_variation) {
                *seen &= in_variation;
            }
        }
    }
    let triangles = shown_triangles(&pmg, Some(&shown))?;
    let top = triangles.iter().flatten().map(|corner| corner[1]).fold(f32::NEG_INFINITY, f32::max);
    (top >= MIN_BUILDING_HEIGHT).then_some(top)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pmg::LOCATOR_SIZE;

    const PMG_MAGIC: u32 = crate::pmg::CURRENT;
    const BOX_AT: usize = 48;
    const PIECE_COUNT_AT: usize = 4;
    const PIECES_AT: usize = 84;
    const PIECE_SIZE: usize = 100;
    const PART_COUNT_AT: usize = 8;
    const PARTS_AT: usize = 76;
    const PART_SIZE: usize = 24;
    const LOCATORS_AT: usize = 80;

    fn flats_header() -> Vec<u8> {
        let words: [u32; 18] = [
            0x506d6715, 0x37, 0x0a, 0, 0, 1, 0, 0, 0x3e9482f0, 0x40b7db14, 0x3fe9d1e8, 0x414dd036, 0xc1002467,
            0xbf7e8349, 0xbffdf60d, 0x412adc61, 0x4144dda8, 0x4096c056,
        ];
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    fn node(x: f32, z: f32, rotation: [f32; 4]) -> Node {
        Node { uid: 1, position: [x, 0.0, z], rotation, backward_item: 0, forward_item: 0, flags: 0 }
    }

    fn pmg(triangles: &[[[f32; 3]; 3]]) -> Vec<u8> {
        let corners: Vec<[f32; 3]> = triangles.iter().flatten().copied().collect();
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for corner in &corners {
            for axis in 0..3 {
                min[axis] = min[axis].min(corner[axis]);
                max[axis] = max[axis].max(corner[axis]);
            }
        }
        let table = 112usize;
        let vertices_at = table + PIECE_SIZE;
        let indices_at = vertices_at + corners.len() * 12;
        let mut data = vec![0u8; indices_at + corners.len() * 2];
        fn put(data: &mut [u8], at: usize, value: u32) {
            data[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        put(&mut data, 0, PMG_MAGIC);
        put(&mut data, PIECE_COUNT_AT, 1);
        for axis in 0..3 {
            put(&mut data, BOX_AT + 4 * axis, min[axis].to_bits());
            put(&mut data, BOX_AT + 12 + 4 * axis, max[axis].to_bits());
        }
        put(&mut data, PIECES_AT, table as u32);
        put(&mut data, table, corners.len() as u32);
        put(&mut data, table + 4, corners.len() as u32);
        put(&mut data, table + 4 * 15, 12);
        put(&mut data, table + 4 * 16, vertices_at as u32);
        put(&mut data, table + 4 * 24, indices_at as u32);
        for (index, corner) in corners.iter().enumerate() {
            for (axis, value) in corner.iter().enumerate() {
                put(&mut data, vertices_at + index * 12 + axis * 4, value.to_bits());
            }
            data[indices_at + index * 2..indices_at + index * 2 + 2].copy_from_slice(&(index as u16).to_le_bytes());
        }
        data
    }

    fn box_faces(min: [f32; 3], max: [f32; 3], top: bool, bottom: bool) -> Vec<[[f32; 3]; 3]> {
        let [x0, y0, z0] = min;
        let [x1, y1, z1] = max;
        let quad = |a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]| [[a, b, c], [a, c, d]];
        let mut faces = Vec::new();
        faces.extend(quad([x0, y0, z0], [x1, y0, z0], [x1, y1, z0], [x0, y1, z0]));
        faces.extend(quad([x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]));
        faces.extend(quad([x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]));
        faces.extend(quad([x1, y0, z0], [x1, y0, z1], [x1, y1, z1], [x1, y1, z0]));
        if top {
            faces.extend(quad([x0, y1, z0], [x1, y1, z0], [x1, y1, z1], [x0, y1, z1]));
        }
        if bottom {
            faces.extend(quad([x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]));
        }
        faces
    }

    fn area(part: &ShapePart) -> f32 {
        enclosed_area(&part.rings[0]) - part.rings.iter().skip(1).map(|ring| enclosed_area(ring)).sum::<f32>()
    }

    #[test]
    fn reads_each_parts_locators() {
        let (parts_at, locators_at) = (112usize, 160usize);
        let mut data = vec![0u8; locators_at + 3 * LOCATOR_SIZE];
        let put = |data: &mut Vec<u8>, at: usize, value: u32| data[at..at + 4].copy_from_slice(&value.to_le_bytes());
        put(&mut data, 0, PMG_MAGIC);
        put(&mut data, PART_COUNT_AT, 2);
        put(&mut data, PARTS_AT, parts_at as u32);
        put(&mut data, LOCATORS_AT, locators_at as u32);
        for (part, (count, first)) in [(1u32, 0u32), (2, 1)].into_iter().enumerate() {
            put(&mut data, parts_at + part * PART_SIZE + 16, count);
            put(&mut data, parts_at + part * PART_SIZE + 20, first);
        }
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let turned = [s, 0.0, s, 0.0];
        let locators: [(&str, [f32; 3], [f32; 4]); 3] = [
            ("int_rearwall", [0.681, -0.025, 1.115], [1.0, 0.0, 0.0, 0.0]),
            ("doorpanel", [-0.157, -0.547, -0.288], [1.0, 0.0, 0.0, 0.0]),
            ("toyhang", [0.5, 0.2, -0.7], turned),
        ];
        for (index, (name, position, rotation)) in locators.iter().enumerate() {
            let at = locators_at + index * LOCATOR_SIZE;
            let token = crate::token::string_to_token(name).unwrap();
            put(&mut data, at, token as u32);
            put(&mut data, at + 4, (token >> 32) as u32);
            for (i, value) in position.iter().chain(&[1.0f32]).chain(rotation).enumerate() {
                put(&mut data, at + 8 + 4 * i, value.to_bits());
            }
        }
        let read = model_locators(&data).unwrap();
        let expected: Vec<Locator> = locators
            .iter()
            .map(|(name, position, rotation)| Locator {
                name: (*name).into(),
                position: *position,
                rotation: *rotation,
            })
            .collect();
        assert_eq!(read, expected);
        assert_eq!(model_locators(b"not a model"), None);
        put(&mut data, parts_at + PART_SIZE + 16, 3);
        assert_eq!(model_locators(&data), None);
    }

    #[test]
    fn a_piece_or_triangle_that_doesnt_read_is_left_out_not_the_model() {
        let triangle = [[0.0, 0.0, 0.0], [1.0, 2.0, 0.0], [0.0, 3.0, 4.0]];
        let mut data = pmg(&[triangle, triangle]);
        let table = 112;
        let indices_at = u32::from_le_bytes(data[table + 96..table + 100].try_into().unwrap()) as usize;
        data[indices_at + 10..indices_at + 12].copy_from_slice(&99u16.to_le_bytes());
        assert_eq!(model_triangles(&data), Some(vec![triangle]), "the triangle that reads");
        data[table..table + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let started = std::time::Instant::now();
        assert_eq!(model_triangles(&data), Some(vec![triangle]));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        data[table + 60..table + 64].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(model_triangles(&data), Some(vec![]), "the piece left out, the model still one");
    }

    #[test]
    fn reads_a_models_box_and_triangles() {
        let model = model_box(&flats_header()).unwrap();
        assert!((model.min[0] + 8.009).abs() < 0.001 && (model.max[1] - 12.304).abs() < 0.001);
        assert!((model.max[2] - 4.711).abs() < 0.001);
        assert_eq!(model_box(b"not a model"), None);
        assert_eq!(model_box(&flats_header()[..60]), None);
        let triangle = [[0.0, 0.0, 0.0], [1.0, 2.0, 0.0], [0.0, 3.0, 4.0]];
        assert_eq!(model_triangles(&pmg(&[triangle])), Some(vec![triangle]));
        assert_eq!(model_triangles(&flats_header()), None);
        assert_eq!(model_shape(&flats_header()).unwrap().parts, vec![]);
    }

    #[test]
    fn a_house_stands_on_the_ground_its_outline_traced() {
        let shape = model_shape(&pmg(&box_faces([0.0, 0.0, 0.0], [10.0, 8.0, 6.0], true, false))).unwrap();
        assert_eq!(shape.parts.len(), 1, "{:?}", shape.parts);
        let part = &shape.parts[0];
        assert!(part.bottom == 0.0 && (part.top - 8.0).abs() < 0.01, "{part:?}");
        assert!((60.0..=70.0).contains(&area(part)), "{}", area(part));
    }

    #[test]
    fn a_canopy_is_a_roof_over_open_ground_and_its_pillars_drop_out() {
        let mut faces = box_faces([0.0, 5.0, 0.0], [20.0, 5.2, 8.0], true, true);
        for (x, z) in [(1.0, 1.0), (18.6, 1.0), (1.0, 6.6), (18.6, 6.6)] {
            faces.extend(box_faces([x, 0.0, z], [x + 0.4, 5.0, z + 0.4], false, false));
        }
        let shape = model_shape(&pmg(&faces)).unwrap();
        let roof = shape.parts.iter().max_by(|a, b| area(a).total_cmp(&area(b))).unwrap();
        assert!((roof.bottom - 5.0).abs() < 0.01 && (roof.top - 5.2).abs() < 0.01, "{roof:?}");
        assert!(area(roof) > 140.0, "{}", area(roof));
        assert!(shape.parts.iter().all(|part| part.bottom > 0.0), "{:?}", shape.parts);
        let placed = place(&shape, &node(0.0, 0.0, [1.0, 0.0, 0.0, 0.0]), [1.0; 3], BuildingKind::Building, 7);
        assert!(placed.iter().all(|part| part.kind == BuildingKind::Canopy));
        let house = model_shape(&pmg(&box_faces([0.0, 0.0, 0.0], [10.0, 8.0, 6.0], true, false))).unwrap();
        let placed = place(&house, &node(0.0, 0.0, [1.0, 0.0, 0.0, 0.0]), [1.0; 3], BuildingKind::Canopy, 7);
        assert!(placed.iter().all(|part| part.kind == BuildingKind::Building && part.base == 0.0));
    }

    #[test]
    fn a_buildings_top_is_as_high_as_it_gets_all_along() {
        let corner = |x: f32, y: f32, z: f32| [x, y, z];
        let side = |z: f32| {
            let (a, b, c, d) = (corner(0.0, 0.0, z), corner(40.0, 0.0, z), corner(40.0, 4.0, z), corner(0.0, 20.0, z));
            [[a, b, c], [a, c, d]]
        };
        let (near, far) = (side(0.0), side(2.0));
        let top = [
            [corner(0.0, 20.0, 0.0), corner(40.0, 4.0, 0.0), corner(40.0, 4.0, 2.0)],
            [corner(0.0, 20.0, 0.0), corner(40.0, 4.0, 2.0), corner(0.0, 20.0, 2.0)],
        ];
        let triangles: Vec<[[f32; 3]; 3]> = near.into_iter().chain(far).chain(top).collect();
        let model_box = ModelBox { min: [0.0, 0.0, 0.0], max: [40.0, 20.0, 2.0] };
        let flat = trace(&model_box, &triangles, Ground::Level);
        assert!(flat.iter().all(|part| part.top > 17.0), "{flat:?}");
    }

    #[test]
    fn a_part_left_out_leaves_no_hole_in_what_s_round_it() {
        let mut faces = box_faces([0.0, 7.0, 0.0], [30.0, 8.0, 30.0], true, true);
        faces.extend(box_faces([14.0, 0.0, 14.0], [16.0, 8.0, 16.0], true, false));
        let shape = model_shape(&pmg(&faces)).unwrap();
        let roof = shape.parts.iter().find(|part| part.bottom > 0.0).expect("the roof");
        assert_eq!(roof.rings.len(), 1, "{roof:?}");
        let mut faces = Vec::new();
        for (from, to) in [([0.0, 0.0], [40.0, 10.0]), ([0.0, 30.0], [40.0, 40.0]), ([0.0, 10.0], [10.0, 30.0]), ([30.0, 10.0], [40.0, 30.0])] {
            faces.extend(box_faces([from[0], 0.0, from[1]], [to[0], 8.0, to[1]], true, false));
        }
        let shape = model_shape(&pmg(&faces)).unwrap();
        assert_eq!(shape.parts.iter().map(|part| part.rings.len()).max(), Some(2), "{:?}", shape.parts);
    }

    #[test]
    fn a_tower_and_its_sphere_are_parts_of_their_own() {
        let mut faces = box_faces([4.0, 0.0, 4.0], [8.0, 100.0, 8.0], true, false);
        faces.extend(box_faces([0.0, 80.0, 0.0], [12.0, 90.0, 12.0], true, true));
        let shape = model_shape(&pmg(&faces)).unwrap();
        let shaft = shape.parts.iter().find(|part| (part.top - 100.0).abs() < 0.01).expect("the shaft");
        assert_eq!(shaft.bottom, 0.0, "{:?}", shape.parts);
        let pod = shape.parts.iter().find(|part| (part.top - 90.0).abs() < 0.01).expect("the pod");
        assert!((pod.bottom - 80.0).abs() < 1.6, "{pod:?}");
        assert_eq!(shape.parts.iter().filter(|part| (part.top - 90.0).abs() < 0.01).count(), 1, "{:?}", shape.parts);
        assert!(area(pod) > 100.0 && area(shaft) < 40.0, "{} {}", area(pod), area(shaft));
    }

    fn bounds(building: &Building) -> [f32; 4] {
        building.rings[0].iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, p| {
            [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]
        })
    }

    #[test]
    fn stands_a_building_where_the_game_does() {
        let shape = ModelShape { model_box: model_box(&flats_header()).unwrap(), parts: Vec::new() };
        let cases = [
            ([-15982.09, 4004.8906], [0.9267056, 0.0, 0.3757882, 0.0], [-15988.992, 3997.7578, -15973.992, 4012.7422]),
            ([-15960.613, 4013.043], [0.38796425, 0.0, -0.9216745, 0.0], [-15968.617, 4005.1016, -15953.816, 4022.168]),
            (
                [-16979.719, 202.21094],
                [0.5787551, 0.0, -0.81550145, 0.0],
                [-16985.445, 193.60547, -16975.262, 210.57813],
            ),
        ];
        for (at, rotation, game) in cases {
            let placed = place(&shape, &node(at[0], at[1], rotation), [1.0; 3], BuildingKind::Building, 7);
            let ours = bounds(&placed[0]);
            let off = ours.iter().zip(game).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(off < 3.0, "{ours:?} against the game's {game:?}");
            assert!((placed[0].height - 12.304).abs() < 0.001 && placed[0].base == 0.0);
        }
    }

    #[test]
    fn a_shape_is_placed_scaled_and_turned_and_a_prop_is_no_building() {
        let shape = model_shape(&pmg(&box_faces([0.0, 0.0, 0.0], [10.0, 8.0, 6.0], true, false))).unwrap();
        let turn = std::f32::consts::FRAC_PI_4;
        let placed = place(
            &shape,
            &node(100.0, 200.0, [turn.cos(), 0.0, turn.sin(), 0.0]),
            [1.0, 2.0, 1.0],
            BuildingKind::Building,
            7,
        );
        assert_eq!(placed.len(), 1);
        assert!((placed[0].height - 16.0).abs() < 0.01);
        let b = bounds(&placed[0]);
        assert!((b[2] - b[0] - 6.5).abs() < 1.0 && (b[3] - b[1] - 10.5).abs() < 1.0, "{b:?}");
        assert!(
            place(&shape, &node(0.0, 0.0, [1.0, 0.0, 0.0, 0.0]), [0.05, 1.0, 0.05], BuildingKind::Building, 7)
                .is_empty()
        );
        let model_box = ModelBox { min: [0.0; 3], max: [20.0, 5.0, 8.0] };
        let canopy = place(
            &ModelShape { model_box, parts: Vec::new() },
            &node(0.0, 0.0, [1.0, 0.0, 0.0, 0.0]),
            [1.0; 3],
            BuildingKind::Canopy,
            7,
        );
        assert!((canopy[0].base - (5.0 - BOX_CANOPY_SLAB)).abs() < 0.001);
    }

    #[test]
    fn knows_a_collision_mesh_and_a_shadow_from_what_is_drawn() {
        assert!(unseen_material("material : \"eut2.none\" {\n}"));
        assert!(unseen_material("effect : \"eut2.none.rfx\" {\n\tmapping : 1\n}"));
        assert!(unseen_material("effect : \"eut2.shadowonly.rfx\" {\n}"));
        assert!(!unseen_material(
            "effect : \"eut2.dif.spec.rfx\" {\n\tsource : \"/material/tiled/bricks_gs_01.tobj\"\n}"
        ));
        assert!(!unseen_material("effect : \"eut2.nonesuch.rfx\" {\n}"));
        assert!(!unseen_material(""));
    }

    #[test]
    fn a_variant_shows_only_its_parts_pieces() {
        let mut pmg = vec![0u8; 160 + 3 * PIECE_SIZE];
        let put = |data: &mut Vec<u8>, at: usize, value: u32| data[at..at + 4].copy_from_slice(&value.to_le_bytes());
        put(&mut pmg, 0, PMG_MAGIC);
        put(&mut pmg, PIECE_COUNT_AT, 3);
        put(&mut pmg, PIECES_AT, 160);
        put(&mut pmg, PART_COUNT_AT, 2);
        put(&mut pmg, PARTS_AT, 100);
        for (part, (count, first)) in [(1, 0), (2, 1)].into_iter().enumerate() {
            put(&mut pmg, 100 + PART_SIZE * part + 8, count);
            put(&mut pmg, 100 + PART_SIZE * part + 12, first);
        }
        let token = |name: &str| crate::token::string_to_token(name).unwrap();
        let mut pmd = vec![0u8; 200];
        let put_long =
            |data: &mut Vec<u8>, at: usize, value: u64| data[at..at + 8].copy_from_slice(&value.to_le_bytes());
        for (index, value) in [4, 0, 0, 0, 2, 2, 2, 8, 0, 0, 64, 80, 96, 112].into_iter().enumerate() {
            put(&mut pmd, 4 * index, value);
        }
        put_long(&mut pmd, 64, token("default"));
        put_long(&mut pmd, 72, token("winter"));
        for (at, value) in [(80, 0), (84, 1), (88, 1), (92, 2)] {
            put(&mut pmd, at, value);
        }
        for (at, value) in [(96, 1), (100, 1), (104, 1), (108, 0)] {
            put(&mut pmd, at, value);
        }
        for (attribute, offset) in [(0, 0), (1, 4)] {
            put_long(&mut pmd, 112 + 16 * attribute, token("visible"));
            put(&mut pmd, 112 + 16 * attribute + 12, offset);
        }
        assert_eq!(visible_pieces(&pmd, &pmg, token("default")), Some(vec![true, true, true]));
        assert_eq!(visible_pieces(&pmd, &pmg, token("winter")), Some(vec![true, false, false]));
        assert_eq!(visible_pieces(&pmd, &pmg, token("summer")), None);
        assert_eq!(visible_pieces(b"not a model", &pmg, token("default")), None);
    }

    fn slope(x: f32) -> f32 {
        3.0 + 0.05 * x
    }

    #[test]
    fn a_prefab_stands_its_building_on_its_own_ground_and_leaves_its_yard_and_fence_out() {
        let ground = |x: f32, z: f32| [x, slope(x), z];
        let mut triangles = vec![
            [ground(0.0, 0.0), ground(40.0, 0.0), ground(40.0, 40.0)],
            [ground(0.0, 0.0), ground(40.0, 40.0), ground(0.0, 40.0)],
        ];
        let floor = slope(15.0) + 1.0;
        triangles.extend(box_faces([10.0, floor, 10.0], [20.0, floor + 8.0, 20.0], true, false));
        let fences = [
            ([2.0, 2.0], [38.0, 2.2]),
            ([2.0, 37.8], [38.0, 38.0]),
            ([2.0, 2.0], [2.2, 38.0]),
            ([37.8, 2.0], [38.0, 38.0]),
        ];
        for (min, max) in fences {
            let base = slope(min[0]);
            triangles.extend(box_faces([min[0], base, min[1]], [max[0], base + 2.0, max[1]], true, false));
        }
        triangles.extend(box_faces([2.2, slope(2.2), 15.0], [10.0, floor + 8.0, 15.2], true, false));
        let model_box = ModelBox { min: [0.0, 3.0, 0.0], max: [40.0, floor + 8.0, 40.0] };
        let parts = trace(&model_box, &triangles, Ground::Own([0.0, 3.0, 20.0]));
        assert_eq!(parts.len(), 1, "{parts:?}");
        let building = &parts[0];
        assert_eq!(building.bottom, 0.0);
        assert!((8.5..=10.0).contains(&building.top), "{building:?}");
        assert!((90.0..=130.0).contains(&area(building)), "{}", area(building));
        let west = building.rings[0].iter().map(|p| p[0]).fold(f32::MAX, f32::min);
        assert!(west > 9.0, "{building:?}");
    }

    #[test]
    fn a_pump_islands_roof_with_no_yard_of_its_own_is_over_the_road() {
        let mut triangles = box_faces([0.0, 5.5, 0.0], [16.0, 7.0, 14.0], true, true);
        triangles.extend(box_faces([2.0, 0.0, 6.0], [14.0, 0.2, 8.0], true, false));
        for (x, z) in [(1.0, 1.0), (14.6, 1.0), (1.0, 12.6), (14.6, 12.6)] {
            triangles.extend(box_faces([x, 0.0, z], [x + 0.4, 5.5, z + 0.4], false, false));
        }
        let model_box = ModelBox { min: [0.0, 0.0, 0.0], max: [16.0, 7.0, 14.0] };
        let parts = trace(&model_box, &triangles, Ground::Own([8.0, 0.0, -10.0]));
        let roof = parts.iter().max_by(|a, b| area(a).total_cmp(&area(b))).expect("the roof");
        assert!(roof.bottom >= 5.0 && (roof.top - 7.0).abs() < 0.6, "{roof:?}");
        assert!(area(roof) > 180.0, "{}", area(roof));
    }

    #[test]
    fn a_hall_open_on_one_side_is_a_building_not_a_roof() {
        let mut triangles = box_faces([0.0, 0.0, 0.0], [12.0, 6.0, 8.0], true, false);
        let open_side = [[0.0, 0.0, 8.0], [12.0, 0.0, 8.0], [12.0, 6.0, 8.0]];
        triangles.retain(|triangle| !triangle.iter().all(|corner| corner[2] == 8.0) || triangle == &open_side);
        triangles.retain(|triangle| triangle != &open_side);
        let model_box = ModelBox { min: [0.0; 3], max: [12.0, 6.0, 8.0] };
        let parts = trace(&model_box, &triangles, Ground::Level);
        let hall = parts.iter().max_by(|a, b| area(a).total_cmp(&area(b))).expect("the hall");
        assert_eq!(hall.bottom, 0.0, "{parts:?}");
        assert!(area(hall) > 90.0, "{}", area(hall));
        assert!(parts.iter().all(|part| part.bottom == 0.0), "{parts:?}");
    }

    #[test]
    fn whats_narrower_than_the_opening_goes_and_the_rest_stays() {
        let (rows, cols) = (10, 12);
        let mut mask = vec![false; rows * cols];
        for row in 2..8 {
            for col in 2..8 {
                mask[row * cols + col] = true;
            }
        }
        for col in 8..12 {
            mask[4 * cols + col] = true;
        }
        let kept = morph_open(&mask, rows, cols, 1);
        assert!((2..8).all(|row| (2..8).all(|col| kept[row * cols + col])));
        assert!((9..12).all(|col| !kept[4 * cols + col]));
        assert_eq!(kept.iter().filter(|&&k| k).count(), 36);
    }

    #[test]
    fn walls_round_a_building_close_and_a_corner_left_out_is_put_back() {
        let square = [[0.0, 0.0], [60.0, 0.0], [60.0, 30.0], [0.0, 30.0], [0.0, 1.0]];
        assert_eq!(close_run(&square, 4), Some(square[..4].to_vec()));
        let three = [[60.0, 10.0], [60.0, 0.0], [0.0, 0.0], [0.0, 30.0], [40.0, 30.0]];
        let ring = close_run(&three, 3).expect("closed");
        assert_eq!(ring.last(), Some(&[60.0, 30.0]));
        assert_eq!(close_run(&[[0.0, 30.0], [0.0, 0.0], [60.0, 0.0]], 2), None);
        assert_eq!(close_run(&[[0.0, 0.0], [60.0, 0.0]], 1), None);
    }

    #[test]
    fn a_structure_sets_closed_walls_are_a_building_as_high_as_its_walls() {
        let walls = [
            vec![[0.0, 0.0], [60.0, 0.0]],
            vec![[60.0, 0.5], [60.0, 30.0]],
            vec![[60.0, 30.0], [0.0, 30.0]],
            vec![[0.0, 30.0], [0.0, 0.0]],
            vec![[200.0, 0.0], [260.0, 0.0]],
        ];
        let heights = [
            (1, 12.0, [0.0, 0.0], 0.0),
            (2, 12.0, [60.0, 0.5], 0.0),
            (3, 8.0, [60.0, 30.0], 0.0),
            (4, 12.0, [0.0, 30.0], 0.0),
            (5, 12.0, [200.0, 0.0], 0.0),
        ];
        let buildings = buildings_from_set(&walls, &heights, [-1000.0, -1000.0, 1000.0, 1000.0]);
        assert_eq!(buildings.len(), 1, "{buildings:?}");
        let hall = &buildings[0];
        assert_eq!((hall.base, hall.height, hall.kind), (0.0, 12.0, BuildingKind::Building));
        assert!((enclosed_area(&hall.rings[0]) - 1800.0).abs() < 40.0, "{}", enclosed_area(&hall.rings[0]));
        assert!(buildings_from_set(&walls, &heights, [100.0, 100.0, 200.0, 200.0]).is_empty());
    }

    #[test]
    fn bridge_names_are_judged_by_file_name_only() {
        assert!(is_bridge("/model2/landmark/no/alta_bridge_01_poc.pmd"));
        assert!(is_bridge("ca_sf_ggb_pillar_1.pmd"));
        assert!(is_bridge("ca_sf_ggb_abutment_1.pmd"));
        assert!(!is_bridge("/bridge/house.pmd"));
        assert!(!is_bridge("house.pmd"));
        assert!(!is_bridge(""));
    }

    #[test]
    fn material_effect_edges() {
        assert!(unseen_material("  effect : \"eut2.shadowonly\" {\n}"));
        assert!(!unseen_material("effect : \"eut2.noneX.rfx\" {\n}"));
        // 第一行宣告為準：先宣告會繪製的效果，後面的不算。
        assert!(!unseen_material(
            "material : \"eut2.dif.spec\" {\n}\neffect : \"eut2.none.rfx\" {\n}"
        ));
        assert_eq!(declared_effect("mapping : 1"), None);
        assert_eq!(declared_effect("effect : \"eut2.dif.spec.rfx\""), Some("eut2.dif.spec.rfx"));
    }

    #[test]
    fn close_run_boundaries() {
        assert_eq!(close_run(&[], 3), None);
        assert_eq!(close_run(&[[0.0, 0.0]], 3), None);
        // 首尾恰好相距接合容差：閉合並去掉重複的尾點。
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 2.0]];
        assert_eq!(close_run(&square, 4), Some(square[..4].to_vec()));
        // 點太少，即使首尾接近也不成環。
        assert_eq!(close_run(&[[0.0, 0.0], [10.0, 0.0], [0.0, 1.0]], 3), None);
        // 缺口超過總長容許比例且補角方向平行：不閉合。
        let open = [[0.0, 0.0], [30.0, 0.0], [30.0, 40.0], [0.0, 40.0]];
        assert_eq!(close_run(&open, 3), None);
        // 缺口在容許比例內、補角方向平行：跨缺口閉合，點列不變。
        let near = [[0.0, 0.0], [40.0, 0.0], [40.0, 10.0], [10.0, 10.0]];
        assert_eq!(close_run(&near, 3), Some(near.to_vec()));
    }

    #[test]
    fn morphology_and_bands_edges() {
        let mask = [true, false, true, true];
        assert_eq!(morph_open(&mask, 2, 2, 0), mask.to_vec());
        assert_eq!(morph_open(&[], 0, 0, 1), Vec::<bool>::new());
        assert_eq!(height_bands(Vec::new()), Vec::<(f32, f32)>::new());
        let bands = height_bands(vec![20.0, 10.0, 11.5, 10.0]);
        assert_eq!(bands, vec![(10.0, 11.5), (20.0, 20.0)]);
        assert_eq!(band_index(&bands, 11.5), 0);
        assert_eq!(band_index(&bands, 11.6), 1);
        assert_eq!(band_index(&bands, 100.0), 0);
        assert_eq!(band_index(&[], 1.0), 0);
    }

    #[test]
    fn bounds_and_ring_measure_edges() {
        let bounds = [0.0, 0.0, 10.0, 10.0];
        assert!(within_bounds(bounds, 0.0, 10.0));
        assert!(!within_bounds(bounds, 10.5, 5.0));
        assert!(!outside_bounds(bounds, 10.0, 0.0));
        assert!(outside_bounds(bounds, -0.5, 5.0));
        let ring = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        assert_eq!(perimeter(&ring), 40.0);
        assert_eq!(enclosed_area(&ring), 100.0);
        let reversed = [[0.0, 0.0], [0.0, 10.0], [10.0, 10.0], [10.0, 0.0]];
        assert_eq!(enclosed_area(&reversed), 100.0);
        assert_eq!(net_ring_area(&[ring.to_vec()]), 100.0);
        assert_eq!(net_ring_area(&[]), 0.0);
        assert_eq!(neighbours(3, 4), [(2, 4), (4, 4), (3, 3), (3, 5)]);
    }

    #[test]
    fn place_height_boundary() {
        let shape = ModelShape {
            model_box: ModelBox { min: [0.0; 3], max: [10.0, MIN_BUILDING_HEIGHT, 6.0] },
            parts: Vec::new(),
        };
        let at = node(0.0, 0.0, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(place(&shape, &at, [1.0; 3], BuildingKind::Building, 7).len(), 1);
        assert!(place(&shape, &at, [1.0, 0.99, 1.0], BuildingKind::Building, 7).is_empty());
    }

}
