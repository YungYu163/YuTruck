//! 預製件（prefab）在自身座標系內的表面處理。
//!
//! 一個模型只分類一次：模型面片按用途分好、車道與各連通表面對應起來，
//! 結果存放在 [`Sorted`]。之後每逢它以某種方式接上地圖（各車道屬於哪個
//! 道路等級、哪些節點從遠處看得見），便由 [`Sorted::draw`] 依當次接法
//! 切出要畫的輪廓，不必重新分類。轉角模型另行貼合到地形邊上，一併計入。

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::files::GameFiles;
use crate::pmd::Pmd;
use crate::prefab::{self, MapPoint, MapPointKind, Prefab, SpawnKind};
use crate::sea;
use crate::token::string_to_token;
use crate::world::RoadClass;

use super::faces::{Materials, Piece, model_pieces, model_pieces_with};
use super::shapes::{self, Ring, Spot};
use super::sort::{
    FaceKind, LaneReach, Levels, Rules, Triangle, lane_frames, lane_reach, sorted_faces,
    trigger_rings, under_point,
};
use super::{Kind, Own3};

/// 預製件自身輪廓所用的整數格密度：每米的格數。
pub const OWN_GRID: f64 = 256.0;
/// 路口沒有交代時，路面越過車道向外伸展的預設距離（米）。
const DEFAULT_SHOULDER: f64 = 4.0;
/// 面片索引的格邊長（米）；查詢一點只看它所在的一格。
const LOOKUP_CELL: f32 = 3.0;
/// 路口內道路等級分界的取樣間距（米）。
const CLASS_STEP: f32 = 1.0;
/// 車道點與表面高度相差不超過此數（米），便算落在該表面上。
const SURFACE_TOLERANCE: f32 = 0.5;
/// 平交道口道路與鐵路共用同一表面時，距道路車道此距離（米）內歸道路，
/// 其餘留作路軌道床；約是一條車道連路肩的寬度。
const CROSSING_KEEP: f64 = 3.5;

/// 把自身座標（米）落到 [`OWN_GRID`] 整數格上。
fn grid_spot(x: f32, z: f32) -> Spot {
    Spot::new(
        (f64::from(x) * OWN_GRID).round() as i32,
        (f64::from(z) * OWN_GRID).round() as i32,
    )
}

/// 一塊三角面的平面輪廓；退化成線或點（面積為零）時不算輪廓。
fn face_outline(face: &Triangle) -> Option<Ring> {
    let ring: Ring = face.iter().map(|corner| grid_spot(corner[0], corner[2])).collect();
    (shapes::twice_area(&ring) != 0).then(|| shapes::outward(ring))
}

/// 某類面片在整數格上的聯集輪廓；沒有該類面片時為空。
fn outlines_of_kind(faces: &Faces, wanted: FaceKind) -> Vec<Ring> {
    let rings: Vec<Ring> = faces
        .iter()
        .filter(|(_, kind)| *kind == wanted)
        .filter_map(|(face, _)| face_outline(face))
        .collect();
    shapes::union(&rings)
}

/// 已分類面片的共享清單：每塊面片只存一份，索引與各用途檢視都指向它，
/// 避免同一模型的面片在記憶體中重複數份。
pub type Faces = Arc<[(Triangle, FaceKind)]>;

/// 一批面片（清單中屬於指定種類者）的空間索引。
///
/// 索引只記面片在共享清單中的位置，不複製面片本身；查詢順序維持清單原序，
/// 令同高面片的取捨與未建索引時一致。
pub struct FaceGrid {
    shared: Faces,
    cells: super::Cells,
}

impl FaceGrid {
    /// 只索引這批三角形本身（全部當作道路面）。
    pub fn new(list: Vec<Triangle>) -> Self {
        let faces: Faces = list.into_iter().map(|face| (face, FaceKind::Road)).collect();
        Self::of(&faces, |_| true)
    }

    /// 索引 `faces` 中種類合乎 `keep` 的面片，維持原有次序。
    pub fn of(faces: &Faces, keep: impl Fn(FaceKind) -> bool) -> Self {
        let mut entries = Vec::new();
        for (position, (face, kind)) in faces.iter().enumerate() {
            if !keep(*kind) {
                continue;
            }
            // 面片的平面包圍盒逐軸取三個角的極值，再換算成索引格範圍。
            let span = |axis: usize| {
                let low = face[0][axis].min(face[1][axis]).min(face[2][axis]);
                let high = face[0][axis].max(face[1][axis]).max(face[2][axis]);
                (low / LOOKUP_CELL).floor() as i32..=(high / LOOKUP_CELL).floor() as i32
            };
            for cell_x in span(0) {
                for cell_z in span(2) {
                    entries.push(((cell_x, cell_z), position as u32));
                }
            }
        }
        Self { shared: faces.clone(), cells: super::Cells::new(entries) }
    }

    /// 點所在格內的候選面片（可能覆蓋該點者必在其中）。
    fn candidates(&self, x: f32, z: f32) -> impl Iterator<Item = &Triangle> {
        let cell = ((x / LOOKUP_CELL).floor() as i32, (z / LOOKUP_CELL).floor() as i32);
        self.cells.at(cell).iter().map(|&position| &self.shared[position as usize].0)
    }

    /// 是否有面片覆蓋平面點 `(x, z)`，且高度與 `height` 相差不超過 1.5 米。
    pub fn covered(&self, x: f32, z: f32, height: f32) -> bool {
        self.candidates(x, z)
            .any(|face| under_point(face, x, z).is_some_and(|y| (y - height).abs() <= 1.5))
    }

    /// 覆蓋 `(x, z)` 的面片中，高度最接近 `height` 者有多高；
    /// 相差超過 `reach` 的不計，沒有合資格者回傳 `None`。
    pub fn height(&self, x: f32, z: f32, height: f32, reach: f32) -> Option<f32> {
        self.candidates(x, z)
            .filter_map(|face| under_point(face, x, z))
            .filter(|y| (y - height).abs() <= reach)
            .min_by(|a, b| (a - height).abs().total_cmp(&(b - height).abs()))
    }

    /// `(x, z)` 處最高一塊面片的高度。點恰在輪廓邊上時可能因取整落在面外，
    /// 此時退而取最近一個角的高度；附近全無面片則為零。
    fn highest_at(&self, x: f32, z: f32) -> f32 {
        if let Some(top) = self.candidates(x, z).filter_map(|face| under_point(face, x, z)).reduce(f32::max) {
            return top;
        }
        let corner_distance = |corner: &[f32; 3]| (corner[0] - x).hypot(corner[2] - z);
        self.candidates(x, z)
            .flatten()
            .min_by(|a, b| corner_distance(a).total_cmp(&corner_distance(b)))
            .map_or(0.0, |corner| corner[1])
    }

    /// 節點內側（中央分隔帶一側）表面的起點：由節點向內半米、橫向偏移 `u`
    /// 的探測線上，自 `from` 向中心走，表面連續存在的最內位置。
    /// 若表面一路連到中心，代表此處沒有分隔帶，回傳 `None`。
    pub fn inner_edge(
        &self,
        position: [f32; 2],
        height: f32,
        direction: [f32; 2],
        sign: f32,
        from: f32,
    ) -> Option<f32> {
        let probe = ProbeLine::new(position, direction, sign);
        let (mut offset, mut innermost, mut gap) = (from, from, 0.0f32);
        while offset > 0.0 {
            let point = probe.at(offset);
            if self.covered(point[0], point[1], height) {
                innermost = offset;
                gap = 0.0;
            } else {
                gap += 0.05;
                if gap > 0.3 {
                    return Some(innermost);
                }
            }
            offset -= 0.05;
        }
        None
    }

    /// 節點一側表面的外緣：探測線同上，`sign` 為 +1 表示節點右側
    /// （`direction` 為進入方向）、-1 為左側。先由 `inner` 向外找到表面起點，
    /// 再續走至表面中斷超過 0.3 米為止；`outer` 之內全無表面時回傳 `None`。
    pub fn edge(
        &self,
        position: [f32; 2],
        height: f32,
        direction: [f32; 2],
        sign: f32,
        inner: f32,
        outer: f32,
    ) -> Option<f32> {
        let probe = ProbeLine::new(position, direction, sign);
        // 第一程：找表面開始的位置，步距較粗。
        let mut start = None;
        let mut offset = inner + 0.2;
        while offset < outer {
            let point = probe.at(offset);
            if self.covered(point[0], point[1], height) {
                start = Some(offset);
                break;
            }
            offset += 0.1;
        }
        let start = start?;
        // 第二程：沿表面向外走，容許 0.3 米以內的缺口。
        let (mut offset, mut outermost, mut gap) = (start, start, 0.0f32);
        while offset < outer + 14.0 && gap <= 0.3 {
            let point = probe.at(offset);
            if self.covered(point[0], point[1], height) {
                outermost = offset;
                gap = 0.0;
            } else {
                gap += 0.05;
            }
            offset += 0.05;
        }
        Some(outermost)
    }
}

/// 節點旁的橫向探測線：起點在節點向內半米處，`at(u)` 是橫向偏移 `u` 米的點。
struct ProbeLine {
    position: [f32; 2],
    direction: [f32; 2],
    right: [f32; 2],
    sign: f32,
}

impl ProbeLine {
    fn new(position: [f32; 2], direction: [f32; 2], sign: f32) -> Self {
        Self { position, direction, right: [-direction[1], direction[0]], sign }
    }

    fn at(&self, offset: f32) -> [f32; 2] {
        [
            self.position[0] + 0.5 * self.direction[0] + self.sign * offset * self.right[0],
            self.position[1] + 0.5 * self.direction[1] + self.sign * offset * self.right[1],
        ]
    }
}

/// 轉角模型貼合到一條地形邊的方式：先繞其第一節點 `anchor` 轉動，
/// 再平移到 `target`；`rotation` 為轉角的餘弦與正弦。
#[derive(Clone, Copy, Debug)]
pub struct Fitted {
    anchor: [f32; 3],
    target: [f32; 3],
    rotation: (f32, f32),
}

impl Fitted {
    /// 全部參數的位元表示，供 [`SortedFrom::fingerprint`] 逐位元比對。
    fn fingerprint_bits(&self) -> [u32; 8] {
        let [a, b, c] = self.anchor.map(f32::to_bits);
        let [d, e, f] = self.target.map(f32::to_bits);
        [a, b, c, d, e, f, self.rotation.0.to_bits(), self.rotation.1.to_bits()]
    }

    /// 把轉角模型自身座標的一點搬到貼合後的位置。
    pub fn place(&self, v: [f32; 3]) -> [f32; 3] {
        let (dx, dz) = (v[0] - self.anchor[0], v[2] - self.anchor[2]);
        let (cos, sin) = self.rotation;
        [
            self.target[0] + cos * dx - sin * dz,
            self.target[1] + v[1] - self.anchor[1],
            self.target[2] + sin * dx + cos * dz,
        ]
    }
}

/// 把轉角模型的兩個節點對齊到它所安放地形邊的兩端。
/// 模型不足兩個節點、或地形邊為空時回傳 `None`。
pub fn fit_corner(corner: &Prefab, edge: &[([f32; 3], [f32; 3])]) -> Option<Fitted> {
    let first = corner.nodes.first()?;
    let second = corner.nodes.get(1)?;
    let start = edge.first()?.0;
    let end = edge.last()?.0;
    let own_angle = (second.position[1] - first.position[1]).atan2(second.position[0] - first.position[0]);
    let placed_angle = (end[2] - start[2]).atan2(end[0] - start[0]);
    let (sin, cos) = (placed_angle - own_angle).sin_cos();
    Some(Fitted {
        anchor: [first.position[0], first.height, first.position[1]],
        target: start,
        rotation: (cos, sin),
    })
}

/// 決定一份分類結果的全部輸入身分：模型、變體、外觀，
/// 以及每個轉角的模型、變體與外觀。
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelKey {
    pub model: u64,
    pub variant: u64,
    pub look: u64,
    pub corners: [[u64; 3]; 6],
    /// 附加部件。
    pub parts: Vec<u64>,
}

/// 遊戲定義的預製件轉角目錄：每個轉角的模型路徑與描述檔路徑，
/// 描述檔按需讀入並快取。
#[derive(Default)]
pub struct CornerModels {
    catalogue: HashMap<u64, (String, String)>,
    cache: std::sync::Mutex<HashMap<u64, Option<Arc<Prefab>>>>,
}

impl CornerModels {
    /// 由 `/def/world` 的 `prefab_corner` 定義建立目錄。
    pub fn load(files: &GameFiles) -> Self {
        let mut catalogue = HashMap::new();
        for unit in crate::sii::read_family_or_note(files, "/def/world", "prefab_corner") {
            let Some(token) = unit.name.strip_prefix("corner.").and_then(string_to_token) else {
                continue;
            };
            if let (Some(model), Some(prefab)) = (unit.get("model_desc"), unit.get("prefab_desc")) {
                catalogue.insert(
                    token,
                    (model.trim_matches('"').to_owned(), prefab.trim_matches('"').to_owned()),
                );
            }
        }
        Self { catalogue, cache: Default::default() }
    }

    /// 某轉角的模型路徑；目錄中沒有時回傳 `None`。
    pub fn model_path(&self, token: u64) -> Option<&str> {
        self.catalogue.get(&token).map(|entry| entry.0.as_str())
    }

    /// 某轉角的描述（節點等），首次讀入後快取，讀不到的結果亦快取。
    pub fn descriptor(&self, files: &GameFiles, token: u64) -> Option<Arc<Prefab>> {
        if let Some(known) = self.cache.lock().unwrap_or_else(|e| e.into_inner()).get(&token) {
            return known.clone();
        }
        let loaded = self
            .catalogue
            .get(&token)
            .and_then(|(_, path)| prefab::parse(&files.read(path).ok()??).ok())
            .map(Arc::new);
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).insert(token, loaded.clone());
        loaded
    }
}

/// 模型某變體在 `.pmd` 中的序號，決定取哪一組地形點。
pub fn variant_index(pmd: &[u8], variant: u64) -> Option<usize> {
    Pmd::read(pmd)?.variant(variant)
}

/// 兩端加油站中真正貫通的道路（若有），與繞油泵的車道區分。
///
/// 沿雙向道路擺放、兩端朝相反方向、且遊戲地圖直通無分叉時，
/// 回傳每個方向的車道（按起訖節點）。兩端朝向不合此格局者是接往
/// 站外道路的出入口，站內沒有道路，回傳空清單。單向匝道穿過相對兩端時，
/// 繞油泵的車道便是全部，且地圖上的分叉屬遊戲本身，回傳 `None`。
fn station_through_road(prefab: &Prefab) -> Option<Vec<(usize, usize, Vec<usize>)>> {
    let is_road_point = |point: &MapPoint| matches!(point.kind, MapPointKind::Road(_));
    // 遊戲地圖已有自己的一套道路圖時，僅供導航的那套只是重複。
    let drawn = prefab.map_points.iter().any(|point| is_road_point(point) && !point.navigation_only);
    let mut graph = prefab
        .map_points
        .iter()
        .filter(|point| is_road_point(point) && point.navigation_only != drawn);
    let forks = graph.any(|point| {
        point.neighbours.iter().filter(|&&next| is_road_point(&prefab.map_points[next])).count() > 2
    });
    let ([first, second], false) = (&prefab.nodes[..], forks) else {
        return None;
    };
    if !prefab.spawn_points.iter().any(|point| point.kind == SpawnKind::Fuel) {
        return None;
    }
    if first.direction[0] * second.direction[0] + first.direction[1] * second.direction[1] > -0.5 {
        return Some(Vec::new());
    }
    let ways = vec![(0, 1, prefab.road(0, 1)), (1, 0, prefab.road(1, 0))];
    ways.iter().all(|(.., lanes)| !lanes.is_empty()).then_some(ways)
}

/// 一個模型分類完成的表面，同一 [`ModelKey`] 只算一次。
pub struct Sorted {
    pub is_place: bool,
    /// 沿道路擺放的加油站中貫通的道路（見 `station_through_road`），按方向的起訖節點列出。
    pub station_road: Option<Vec<(usize, usize, Vec<usize>)>>,
    /// 變體序號，供取地形點用。
    pub variant: Option<usize>,
    /// 每個轉角的貼合方式，按預製件自身節點對應。
    pub fitted: [Option<Fitted>; 6],
    /// 每個連通道路表面的輪廓。
    road_outlines: Vec<Vec<Ring>>,
    /// 每個連通表面上經過的車道。
    surface_lanes: Vec<Vec<usize>>,
    /// 全部面片各一份、按分類次序；顯示、地面與各索引皆源於此。
    all_faces: Faces,
    /// 全部道路面片，供在接縫處沿表面探測。
    pub road_faces: FaceGrid,
    /// 全部表面面片，供查高度。
    height_grid: FaceGrid,
    quiet_outlines: Vec<Ring>,
    building_outlines: Vec<Ring>,
    water_outlines: Vec<Ring>,
    /// 全部面片在地面的凸包連同高度，即預製件佔據的地面範圍。
    pub hull: Vec<[f32; 3]>,
    /// 顯示面片的最低與最高高度。
    pub heights: (f32, f32),
    pub reach: LaneReach,
    /// 每條車道的取樣點，間距 2 米。
    pub lanes: Vec<Vec<[f32; 3]>>,
    /// 每條車道每個取樣點之下是否有預製件自身的表面。
    pub surfaced: Vec<Vec<bool>>,
    /// 同上，該表面是否為道路。
    pub on_road: Vec<Vec<bool>>,
    parking_outlines: Vec<Ring>,
}

/// 分類的原料：某 [`ModelKey`] 對應變體、外觀與部件的模型部件，
/// 加上貼合到各節點的轉角部件（供 [`Sorted::of`] 使用）。
pub struct SortedFrom {
    model_token: u64,
    variant_at: Option<usize>,
    corner_fits: [Option<Fitted>; 6],
    source_pieces: Vec<Piece>,
}

impl SortedFrom {
    /// 讀入 `key`（屬 `prefab`，其模型在 `pmd_path`）分類所需的全部部件。
    pub fn read(
        prefab: &Prefab,
        files: &GameFiles,
        materials: &Materials,
        corners: &CornerModels,
        key: &ModelKey,
        pmd_path: &str,
    ) -> Self {
        let variant_at =
            files.read(pmd_path).ok().flatten().and_then(|pmd| variant_index(&pmd, key.variant));
        let mut source_pieces =
            model_pieces_with(files, materials, pmd_path, Some(key.variant), key.look, &key.parts);
        let mut corner_fits = [None; 6];
        for (index, [model, corner_variant, look]) in key.corners.iter().enumerate() {
            if *model == 0 {
                continue;
            }
            let Some(path) = corners.model_path(*model) else { continue };
            let (Some(node), Some(corner)) =
                (prefab.nodes.get(index), corners.descriptor(files, *model))
            else {
                continue;
            };
            let edge = node.terrain_points.get(variant_at.unwrap_or(0)).or(node.terrain_points.first());
            let Some(fit) = edge.and_then(|edge| fit_corner(&corner, edge)) else { continue };
            corner_fits[index] = Some(fit);
            for mut piece in model_pieces(files, materials, path, Some(*corner_variant), *look) {
                for face in &mut piece.triangles {
                    *face = face.map(|corner_point| fit.place(corner_point));
                }
                source_pieces.push(piece);
            }
        }
        Self { model_token: key.model, variant_at, corner_fits, source_pieces }
    }

    /// 原料的指紋（128 位元，兩份不同原料撞值的機會可忽略）：
    /// 模型、變體、各轉角貼合位置，以及每個部件的部位、材質、
    /// 三角面與塗裝，全部逐位元計入。指紋相同者分類結果必然相同，
    /// 可共用同一份 [`Sorted`] 而不必重算。
    pub fn fingerprint(&self) -> u128 {
        use std::hash::{Hash, Hasher};
        let half = |salt: u8| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            salt.hash(&mut hasher);
            self.model_token.hash(&mut hasher);
            self.variant_at.hash(&mut hasher);
            for fit in &self.corner_fits {
                match fit {
                    Some(fit) => fit.fingerprint_bits().hash(&mut hasher),
                    None => 0u8.hash(&mut hasher),
                }
            }
            self.source_pieces.len().hash(&mut hasher);
            for piece in &self.source_pieces {
                piece.fingerprint_into(&mut hasher);
            }
            hasher.finish()
        };
        (u128::from(half(0)) << 64) | u128::from(half(1))
    }
}

/// 車道取樣點與表面的對應結果：每條車道經過哪些連通表面，
/// 以及每個取樣點之下有無表面、是否為道路。
struct LaneSurfaceScan {
    surface_lanes: Vec<Vec<usize>>,
    surfaced: Vec<Vec<bool>>,
    on_road: Vec<Vec<bool>>,
}

/// 逐條車道、逐個取樣點掃描：點下有道路表面者，把車道記到該表面名下
/// （同一車道在同一表面只記一次，按首次出現的次序）；
/// 同時記錄每點之下有無任何表面、是否為道路。
fn scan_lane_surfaces(
    lanes: &[Vec<[f32; 3]>],
    road_groups: &[Vec<Triangle>],
    height_grid: &FaceGrid,
) -> LaneSurfaceScan {
    let road_grids: Vec<FaceGrid> =
        road_groups.iter().map(|group| FaceGrid::new(group.clone())).collect();
    let mut surface_lanes = vec![Vec::new(); road_groups.len()];
    let mut surfaced = Vec::with_capacity(lanes.len());
    let mut on_road = Vec::with_capacity(lanes.len());
    for (lane, points) in lanes.iter().enumerate() {
        let mut under_any = Vec::with_capacity(points.len());
        let mut under_road = Vec::with_capacity(points.len());
        for point in points {
            for (surface, grid) in road_grids.iter().enumerate() {
                let on_this = grid.height(point[0], point[2], point[1], SURFACE_TOLERANCE).is_some();
                if on_this && surface_lanes[surface].last() != Some(&lane) {
                    surface_lanes[surface].push(lane);
                }
            }
            under_any.push(height_grid.height(point[0], point[2], point[1], SURFACE_TOLERANCE).is_some());
            under_road.push(
                road_grids
                    .iter()
                    .any(|grid| grid.height(point[0], point[2], point[1], SURFACE_TOLERANCE).is_some()),
            );
        }
        surfaced.push(under_any);
        on_road.push(under_road);
    }
    LaneSurfaceScan { surface_lanes, surfaced, on_road }
}

impl Sorted {
    /// 非地面面片連同其種類，按分類次序，供分層處理。
    pub fn shown(&self) -> impl Iterator<Item = &(Triangle, FaceKind)> {
        self.all_faces.iter().filter(|(_, kind)| *kind != FaceKind::Ground)
    }

    /// 地面面片（預製件內的草坪等），按分類次序。
    pub fn ground(&self) -> impl Iterator<Item = &Triangle> {
        self.all_faces.iter().filter(|(_, kind)| *kind == FaceKind::Ground).map(|(face, _)| face)
    }

    /// 由原料分類出全部表面。同一模型的兩個 key 若原料指紋相同，
    /// 分類結果相同，呼叫方應先以指紋去重（實測基礎遊戲約三成多 key 如此）。
    pub fn of(prefab: &Prefab, rules: &Rules, from: SortedFrom, parking_action: u64) -> Self {
        let SortedFrom { variant_at: variant, corner_fits: fitted, source_pieces, .. } = from;
        let levels = Levels::new(prefab);
        let faces: Faces = sorted_faces(&source_pieces, &levels, rules).into();

        // 道路面先按相觸關係分組，每組聯集成該連通表面的輪廓。
        let road_face_list: Vec<Triangle> = faces
            .iter()
            .filter(|(_, kind)| *kind == FaceKind::Road)
            .map(|(face, _)| *face)
            .collect();
        let road_groups = touching_groups(&road_face_list);
        let road_outlines: Vec<Vec<Ring>> = road_groups
            .iter()
            .map(|group| shapes::union(&group.iter().filter_map(face_outline).collect::<Vec<_>>()))
            .collect();

        let lanes: Vec<Vec<[f32; 3]>> = prefab
            .curves
            .iter()
            .map(|curve| lane_frames(curve, 2.0).into_iter().map(|frame| frame.0).collect())
            .collect();
        let height_grid = FaceGrid::of(&faces, |kind| kind != FaceKind::Water);
        let scan = scan_lane_surfaces(&lanes, &road_groups, &height_grid);

        let parking_outlines: Vec<Ring> = trigger_rings(prefab, parking_action)
            .iter()
            .map(|ring| shapes::outward(ring.iter().map(|point| grid_spot(point[0], point[1])).collect()))
            .filter(|ring: &Ring| ring.len() >= 3)
            .collect();
        let hull = convex_hull(faces.iter().flat_map(|(face, _)| face.iter().copied()).collect());
        let heights = faces
            .iter()
            .filter(|(_, kind)| *kind != FaceKind::Ground)
            .flat_map(|(face, _)| face.iter().map(|corner| corner[1]))
            .fold((f32::MAX, f32::MIN), |(low, high), y| (low.min(y), high.max(y)));

        Self {
            is_place: !prefab.spawn_points.is_empty(),
            station_road: station_through_road(prefab),
            variant,
            fitted,
            road_faces: FaceGrid::of(&faces, |kind| kind == FaceKind::Road),
            road_outlines,
            surface_lanes: scan.surface_lanes,
            quiet_outlines: outlines_of_kind(&faces, FaceKind::Quiet),
            building_outlines: outlines_of_kind(&faces, FaceKind::Building),
            water_outlines: outlines_of_kind(&faces, FaceKind::Water),
            height_grid,
            hull,
            heights,
            all_faces: faces,
            reach: lane_reach(prefab),
            lanes,
            surfaced: scan.surfaced,
            on_road: scan.on_road,
            parking_outlines,
        }
    }

    /// 把整數格輪廓還原成自身座標的三維環，高度取該處最高表面。
    fn lift_rings(&self, rings: &[Ring]) -> Vec<Own3> {
        rings
            .iter()
            .map(|ring| {
                ring.iter()
                    .map(|point| {
                        let x = (f64::from(point.x) / OWN_GRID) as f32;
                        let z = (f64::from(point.y) / OWN_GRID) as f32;
                        [x, self.height_grid.highest_at(x, z), z]
                    })
                    .collect()
            })
            .collect()
    }

    /// 車道是否由一個可用節點通往另一個可用節點。
    pub fn is_through(&self, lane: usize, usable: &dyn Fn(usize) -> bool) -> bool {
        if let Some(ways) = &self.station_road {
            return ways.iter().any(|(from, to, lanes)| usable(*from) && usable(*to) && lanes.contains(&lane));
        }
        let node_count = self.reach.from[lane].len();
        let starts = (0..node_count).filter(|&i| usable(i) && self.reach.from[lane][i].is_some());
        starts.into_iter().any(|start| {
            (0..node_count)
                .filter(|&j| usable(j) && self.reach.to[lane][j].is_some())
                .any(|end| start != end)
        })
    }

    /// 車道的平面折線（自身座標，米）。
    fn lane_polyline(&self, lane: usize) -> Vec<[f64; 2]> {
        self.lanes[lane].iter().map(|point| [f64::from(point[0]), f64::from(point[2])]).collect()
    }

    /// 一批車道的平面折線。
    fn lane_polylines(&self, lanes: &[usize]) -> Vec<Vec<[f64; 2]>> {
        lanes.iter().map(|&lane| self.lane_polyline(lane)).collect()
    }

    /// 場所的貫通車道按道路等級分組，畫成繞車道伸展 `reach` 米的帶狀輪廓。
    /// 鐵路車道不入帶（其道床另行處理）。
    fn through_bands(
        &self,
        lanes: &[usize],
        classes: &[Option<RoadClass>],
        reach: f64,
    ) -> Vec<(RoadClass, Vec<Ring>)> {
        let mut grouped: BTreeMap<RoadClass, Vec<Vec<[f64; 2]>>> = BTreeMap::new();
        for &lane in lanes {
            if let Some(class) = classes[lane].filter(|class| *class != RoadClass::Rail) {
                grouped.entry(class).or_default().push(self.lane_polyline(lane));
            }
        }
        grouped
            .into_iter()
            .map(|(class, lines)| (class, shapes::around_lines(&lines, reach, OWN_GRID)))
            .collect()
    }

    /// 節點一側路面越過最外車道的距離：`edge` 是路面距節點中心的距離，
    /// `sign` 為 +1 表示節點右側。該側沒有車道時回傳 `None`。
    pub fn past_lanes(&self, prefab: &Prefab, node: usize, sign: f32, edge: f64) -> Option<f64> {
        self.farthest_lane_offset(&prefab.nodes[node], sign).map(|lane| edge - f64::from(lane))
    }

    /// 節點一側最外車道距節點中心的橫向距離（只看節點 12 米內的車道端點）。
    fn farthest_lane_offset(&self, node: &prefab::PrefabNode, sign: f32) -> Option<f32> {
        let right = [-node.direction[1], node.direction[0]];
        let mut farthest: Option<f32> = None;
        for &curve in node.curves_in.iter().chain(&node.curves_out) {
            let Some(points) = self.lanes.get(curve) else { continue };
            for point in [points.first(), points.last()].into_iter().flatten() {
                let dx = point[0] - node.position[0];
                let dz = point[2] - node.position[1];
                if dx.hypot(dz) < 12.0 {
                    let offset = sign * (dx * right[0] + dz * right[1]);
                    farthest = Some(farthest.map_or(offset, |best: f32| best.max(offset)));
                }
            }
        }
        farthest
    }

    /// 依某次接法切出要畫的表面：`classes` 是每條車道的等級
    /// （`None` 表示不接任何顯示中的道路），`at_nodes` 是每個節點的等級
    /// （`None` 表示節點上沒有東西），`far` 標示哪些節點有從遠處顯示的道路
    /// （該處可省略其餘路面），`reach` 是場所貫通車道越過車道的伸展距離。
    pub fn draw(
        &self,
        classes: &[Option<RoadClass>],
        at_nodes: &[Option<RoadClass>],
        far: &[bool],
        reach: f64,
        prefab: &Prefab,
    ) -> Drawing {
        let mut drawing = Drawing::default();
        let everywhere = |node: usize| !self.is_place || at_nodes.get(node).copied().flatten().is_some();
        let from_far = |node: usize| far.get(node).copied().unwrap_or(false);
        let through_near: Vec<usize> =
            (0..self.lanes.len()).filter(|&lane| self.is_through(lane, &everywhere)).collect();
        let through_far: Vec<usize> =
            (0..self.lanes.len()).filter(|&lane| self.is_through(lane, &from_far)).collect();
        let arms: Vec<usize> = (0..self.lanes.len()).filter(|lane| !through_far.contains(lane)).collect();

        let mut quiet = self.quiet_outlines.clone();
        let mut road_near: Vec<(RoadClass, Vec<Ring>)> = Vec::new();
        let mut road_far: Vec<(RoadClass, Vec<Ring>)> = Vec::new();

        // 節點上全無東西者是裝飾（例如加油站的油泵島），本身沒有道路；
        // 場所亦然，其地面歸自己所有。
        let floors_only = self.is_place || at_nodes.iter().all(Option::is_none);
        // 路面在此越過車道的距離，在顯示中的節點入口處量度。
        let shoulder = if arms.is_empty() || through_far.is_empty() {
            DEFAULT_SHOULDER
        } else {
            self.shoulder_width(prefab, far)
        };
        // 從遠處看，非貫通的支臂路面要裁走，只留貫通道路連同其路肩。
        let far_cut = if !self.is_place && !arms.is_empty() && !through_far.is_empty() {
            let arm_area = shapes::around_lines(&self.lane_polylines(&arms), shoulder + 3.0, OWN_GRID);
            let keep = shapes::around_lines(&self.lane_polylines(&through_far), shoulder, OWN_GRID);
            shapes::difference(&arm_area, &keep)
        } else {
            Vec::new()
        };

        if floors_only {
            quiet.extend(self.road_outlines.iter().flatten().cloned());
            if self.is_place {
                road_near = self.through_bands(&through_near, classes, reach);
                road_far = self.through_bands(&through_far, classes, reach);
            }
        }

        // 停車區環只是粗略範圍：它伸進貫通道路的部分仍是道路。
        let parking = if self.parking_outlines.is_empty() {
            Vec::new()
        } else {
            let every_node = vec![true; prefab.nodes.len()];
            let ways = shapes::around_lines(
                &self.lane_polylines(&through_near),
                self.shoulder_width(prefab, &every_node),
                OWN_GRID,
            );
            shapes::difference(&self.parking_outlines, &ways)
        };

        if !floors_only {
            for (surface, rings) in self.road_outlines.iter().enumerate() {
                let mut whole = rings.clone();
                if !parking.is_empty() {
                    quiet.extend(shapes::intersect(&whole, &parking));
                    whole = shapes::difference(&whole, &parking);
                }
                whole = self.keep_crossing_road(surface, whole, classes, &mut quiet);
                let far_rings = shapes::difference(&whole, &far_cut);
                road_near.extend(self.split_by_class(surface, &whole, classes));
                road_far.extend(self.split_by_class(surface, &far_rings, classes));
            }
        }

        let differs = road_near != road_far;
        for (class, rings) in road_far {
            drawing.rings.push((Kind::from_class(class), false, self.lift_rings(&rings)));
        }
        if differs {
            for (class, rings) in road_near {
                drawing.rings.push((Kind::from_class(class), true, self.lift_rings(&rings)));
            }
        }
        drawing.rings.push((Kind::Quiet, false, self.lift_rings(&shapes::union(&quiet))));
        drawing.rings.push((Kind::Building, false, self.lift_rings(&self.building_outlines)));
        drawing.rings.push((Kind::Water, false, self.lift_rings(&self.water_outlines)));
        drawing.rings.retain(|(_, _, rings)| !rings.is_empty());
        drawing
    }

    /// 平交道口處理：表面同時有道路與鐵路車道時，道路只保留其車道周圍
    /// [`CROSSING_KEEP`] 米，餘下部分撥入安靜地面（路軌道床）。
    /// 非此情況原樣回傳。
    fn keep_crossing_road(
        &self,
        surface: usize,
        whole: Vec<Ring>,
        classes: &[Option<RoadClass>],
        quiet: &mut Vec<Ring>,
    ) -> Vec<Ring> {
        let road_lanes: Vec<usize> = self.surface_lanes[surface]
            .iter()
            .filter(|lane| lane_class(classes, lane).is_some_and(|class| class != RoadClass::Rail))
            .copied()
            .collect();
        if road_lanes.len() >= self.surface_lanes[surface].len() || road_lanes.is_empty() {
            return whole;
        }
        let keep = shapes::around_lines(&self.lane_polylines(&road_lanes), CROSSING_KEEP, OWN_GRID);
        quiet.extend(shapes::difference(&whole, &keep));
        shapes::intersect(&whole, &keep)
    }

    /// 把一個連通表面按其上車道的等級切分：每部分歸該等級，
    /// 分界在兩種等級車道的中間。鐵路只在沒有其他車道時才算數。
    fn split_by_class(
        &self,
        surface: usize,
        rings: &[Ring],
        classes: &[Option<RoadClass>],
    ) -> Vec<(RoadClass, Vec<Ring>)> {
        if rings.is_empty() {
            return Vec::new();
        }
        let mut present: Vec<RoadClass> = self.surface_lanes[surface]
            .iter()
            .filter_map(|lane| lane_class(classes, lane))
            .collect();
        if present.iter().any(|class| *class != RoadClass::Rail) {
            present.retain(|class| *class != RoadClass::Rail);
        }
        present.sort_unstable();
        present.dedup();
        let Some(&lowest) = present.first() else {
            // 表面上沒有車道接上顯示中的道路：按周圍最高的非鐵路等級算，
            // 全無則當作本地道路。
            let fallback = classes.iter().flatten().copied().filter(|c| *c != RoadClass::Rail).max();
            return vec![(fallback.unwrap_or(RoadClass::Local), rings.to_vec())];
        };
        if present.len() == 1 {
            return vec![(lowest, rings.to_vec())];
        }
        let points_of = |wanted: &dyn Fn(RoadClass) -> bool| -> Vec<[f32; 2]> {
            self.surface_lanes[surface]
                .iter()
                .filter(|lane| lane_class(classes, lane).is_some_and(wanted))
                .flat_map(|&lane| self.lanes[lane].iter().map(|point| [point[0], point[2]]))
                .collect()
        };
        // 由最高等級開始切：每一級取走比所有較低等級車道更接近自己的部分，
        // 最低一級拿剩下的全部。
        let mut parts = Vec::new();
        let mut left = rings.to_vec();
        for &class in present.iter().rev() {
            if class == lowest {
                parts.push((class, left.clone()));
                break;
            }
            let own = points_of(&|candidate| candidate == class);
            let rest = points_of(&|candidate| candidate < class);
            let region = nearer_region(&left, &own, &rest);
            parts.push((class, shapes::intersect(&left, &region)));
            left = shapes::difference(&left, &region);
        }
        parts
    }

    /// 顯示中節點處路面越過最外車道的最大距離（米）；
    /// 量不到或太窄時用預設路肩寬。
    fn shoulder_width(&self, prefab: &Prefab, far: &[bool]) -> f64 {
        let mut widest: f32 = 0.0;
        for (index, node) in prefab.nodes.iter().enumerate() {
            if !far.get(index).copied().unwrap_or(false) {
                continue;
            }
            for sign in [1.0f32, -1.0] {
                let lane = self.farthest_lane_offset(node, sign);
                let edge = self.road_faces.edge(node.position, node.height, node.direction, sign, 0.0, 12.0);
                if let (Some(lane), Some(edge)) = (lane, edge) {
                    widest = widest.max(edge - lane);
                }
            }
        }
        if widest > 0.5 { f64::from(widest) + 0.05 } else { DEFAULT_SHOULDER }
    }
}

/// 某車道的等級；車道編號超出清單或不接顯示中道路時為 `None`。
fn lane_class(classes: &[Option<RoadClass>], lane: &usize) -> Option<RoadClass> {
    classes.get(*lane).copied().flatten()
}

/// `rings` 包圍盒內，距 `own` 點比距 `rest` 點更近的區域，
/// 以 [`CLASS_STEP`] 間距取樣距離場再描出等值線。
fn nearer_region(rings: &[Ring], own: &[[f32; 2]], rest: &[[f32; 2]]) -> Vec<Ring> {
    let grid = OWN_GRID as f32;
    let (mut x0, mut z0, mut x1, mut z1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for point in rings.iter().flatten() {
        let (x, z) = (point.x as f32 / grid, point.y as f32 / grid);
        (x0, z0, x1, z1) = (x0.min(x), z0.min(z), x1.max(x), z1.max(z));
    }
    let (x0, z0) = (x0 - 2.0 * CLASS_STEP, z0 - 2.0 * CLASS_STEP);
    let width = ((x1 - x0) / CLASS_STEP).ceil() as usize + 3;
    let height = ((z1 - z0) / CLASS_STEP).ceil() as usize + 3;
    let nearest = |list: &[[f32; 2]], x: f32, z: f32| {
        list.iter().map(|point| (point[0] - x).hypot(point[1] - z)).fold(f32::INFINITY, f32::min)
    };
    let mut field = vec![-1.0f32; width * height];
    for row in 1..height - 1 {
        for column in 1..width - 1 {
            let x = x0 + column as f32 * CLASS_STEP;
            let z = z0 + row as f32 * CLASS_STEP;
            field[row * width + column] = nearest(rest, x, z) - nearest(own, x, z);
        }
    }
    sea::trace(&field, width, height, 0.0)
        .into_iter()
        .map(|ring| {
            ring.iter()
                .map(|point| grid_spot(x0 + point[0] * CLASS_STEP, z0 + point[1] * CLASS_STEP))
                .collect()
        })
        .collect()
}

/// 平面凸包（單調鏈）：點按 x、z 排序去重後左右兩程掃描，
/// 每點保留自身高度。共線中間點不留；不足三點時原樣回傳（已排序去重）。
fn convex_hull(mut points: Vec<[f32; 3]>) -> Vec<[f32; 3]> {
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[2].total_cmp(&b[2])));
    points.dedup_by(|a, b| a[0] == b[0] && a[2] == b[2]);
    if points.len() < 3 {
        return points;
    }
    let cross = |origin: [f32; 3], a: [f32; 3], b: [f32; 3]| {
        (a[0] - origin[0]) * (b[2] - origin[2]) - (a[2] - origin[2]) * (b[0] - origin[0])
    };
    let mut hull: Vec<[f32; 3]> = Vec::with_capacity(points.len());
    // 下鏈由左至右、上鏈由右至左；每程結束彈走與下一程重複的端點。
    for reversed in [false, true] {
        let chain_start = hull.len();
        for step in 0..points.len() {
            let point = points[if reversed { points.len() - 1 - step } else { step }];
            while hull.len() >= chain_start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], point) <= 0.0
            {
                hull.pop();
            }
            hull.push(point);
        }
        hull.pop();
    }
    hull
}

/// 並查集：把相觸的面片併成同一組。合併方向固定（前者的根掛到後者的根下），
/// 令組別編號與最終排序穩定。
struct DisjointSet {
    parent: Vec<usize>,
}

impl DisjointSet {
    fn new(count: usize) -> Self {
        Self { parent: (0..count).collect() }
    }

    fn find(&mut self, mut index: usize) -> usize {
        while self.parent[index] != index {
            self.parent[index] = self.parent[self.parent[index]];
            index = self.parent[index];
        }
        index
    }

    fn union(&mut self, first: usize, second: usize) {
        let (a, b) = (self.find(first), self.find(second));
        self.parent[a] = b;
    }
}

/// 把面片按相觸關係分組：共用一個角（相距一厘米內視作同一角）即相觸。
/// 組別按其最先出現的面片次序排列，組內維持輸入次序。
fn touching_groups(faces: &[Triangle]) -> Vec<Vec<Triangle>> {
    let corner_key = |corner: &[f32; 3]| {
        (
            (corner[0] * 50.0).round() as i32,
            (corner[1] * 50.0).round() as i32,
            (corner[2] * 50.0).round() as i32,
        )
    };
    let mut sets = DisjointSet::new(faces.len());
    let mut first_seen: HashMap<(i32, i32, i32), usize> = HashMap::new();
    for (index, face) in faces.iter().enumerate() {
        for corner in face {
            match first_seen.get(&corner_key(corner)) {
                Some(&other) => sets.union(index, other),
                None => {
                    first_seen.insert(corner_key(corner), index);
                }
            }
        }
    }
    let mut groups: HashMap<usize, Vec<Triangle>> = HashMap::new();
    for (index, face) in faces.iter().enumerate() {
        groups.entry(sets.find(index)).or_default().push(*face);
    }
    let mut list: Vec<(usize, Vec<Triangle>)> = groups.into_iter().collect();
    list.sort_by_key(|(group, _)| *group);
    list.into_iter().map(|(_, group)| group).collect()
}

/// 某次接法下要畫的輪廓：每組的種類、是否只在近處顯示，
/// 以及自身座標的環（洞的繞行方向與外框相反）。
#[derive(Default)]
pub struct Drawing {
    pub rings: Vec<(Kind, bool, Vec<Own3>)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefab::{NavCurve, PrefabNode, SpawnPoint};

    fn make_node(curves_in: Vec<usize>, curves_out: Vec<usize>) -> PrefabNode {
        PrefabNode {
            height: 0.0,
            position: [0.0, 0.0],
            direction: [0.0, -1.0],
            rise: 0.0,
            lanes: 2,
            curves_in,
            curves_out,
            terrain_points: Vec::new(),
        }
    }

    fn make_lane(start: [f32; 2], end: [f32; 2], next: Vec<usize>) -> NavCurve {
        let length = (end[0] - start[0]).hypot(end[1] - start[1]);
        let direction = [(end[0] - start[0]) / length, (end[1] - start[1]) / length];
        let rotations = [[1.0, 0.0, 0.0, 0.0]; 2];
        NavCurve {
            start,
            end,
            heights: [0.0, 0.0],
            start_direction: direction,
            end_direction: direction,
            rotations,
            length,
            next,
            trucks: true,
            semaphore: None,
        }
    }

    fn make_point(neighbours: Vec<usize>) -> MapPoint {
        MapPoint {
            position: [0.0, 0.0],
            kind: MapPointKind::Road(None),
            lane_offset: 0.0,
            area_color: 0,
            area_over_roads: false,
            navigation_only: false,
            control_node: None,
            neighbours,
        }
    }

    /// 沿道路的加油站：每方向一條車道，另有一條由第一條分出、
    /// 繞過油泵再接回的車道。
    fn make_station(kind: SpawnKind, map_points: Vec<MapPoint>) -> Prefab {
        Prefab {
            nodes: vec![
                make_node(vec![0], vec![1, 3]),
                PrefabNode { direction: [0.0, 1.0], ..make_node(vec![1], vec![2, 4]) },
            ],
            map_points,
            spawn_points: vec![SpawnPoint { position: [0.0, 0.0], kind }],
            triggers: Vec::new(),
            curves: vec![
                make_lane([0.0, 0.0], [0.0, 40.0], vec![2, 3]),
                make_lane([4.0, 100.0], [4.0, 0.0], vec![]),
                make_lane([0.0, 40.0], [0.0, 100.0], vec![]),
                make_lane([0.0, 40.0], [30.0, 60.0], vec![4]),
                make_lane([30.0, 60.0], [0.0, 100.0], vec![]),
            ],
        }
    }

    #[test]
    fn a_filling_station_along_a_road_has_that_road_and_not_its_way_past_the_pumps() {
        let straight = || vec![make_point(vec![1]), make_point(vec![0])];
        assert_eq!(
            station_through_road(&make_station(SpawnKind::Fuel, straight())),
            Some(vec![(0, 1, vec![0, 2]), (1, 0, vec![1])])
        );
        // 不是加油站的場所不算。
        assert_eq!(station_through_road(&make_station(SpawnKind::Other(99), straight())), None);
        // 遊戲地圖在此分叉亦不算。
        let forks = vec![make_point(vec![1, 2, 3]), make_point(vec![0]), make_point(vec![0]), make_point(vec![0])];
        assert_eq!(station_through_road(&make_station(SpawnKind::Fuel, forks)), None);
        // 單向匝道亦不算：繞油泵的車道便是全部。
        let mut one_way = make_station(SpawnKind::Fuel, straight());
        one_way.nodes[1].curves_in.clear();
        assert_eq!(station_through_road(&one_way), None);
        // 接往站外道路的出入口（並排或轉角）：站內沒有道路。
        for direction in [[0.0, -1.0], [1.0, 0.0]] {
            let mut driveways = make_station(SpawnKind::Fuel, straight());
            driveways.nodes[1].direction = direction;
            assert_eq!(station_through_road(&driveways), Some(Vec::new()));
        }
    }

    #[test]
    fn grid_spot_rounds_to_the_own_grid() {
        let origin = grid_spot(0.0, 0.0);
        assert_eq!((origin.x, origin.y), (0, 0));
        let scaled = grid_spot(1.0, -2.0);
        assert_eq!((scaled.x, scaled.y), (256, -512));
        // 半格向上取整（round 的既有行為）。
        assert_eq!(grid_spot(0.5 / 256.0, 0.0).x, 1);
    }

    #[test]
    fn face_grid_answers_coverage_and_nearest_height() {
        // 一塊蓋住原點附近、高度為 2 的水平面。
        let flat: Triangle = [[-10.0, 2.0, -10.0], [10.0, 2.0, -10.0], [0.0, 2.0, 10.0]];
        let grid = FaceGrid::new(vec![flat]);
        assert!(grid.covered(0.0, 0.0, 2.0));
        assert!(!grid.covered(0.0, 0.0, 5.0));
        assert!(!grid.covered(100.0, 100.0, 2.0));
        assert_eq!(grid.height(0.0, 0.0, 2.4, 0.5), Some(2.0));
        assert_eq!(grid.height(0.0, 0.0, 4.0, 0.5), None);
        assert_eq!(grid.highest_at(0.0, 0.0), 2.0);
    }

    #[test]
    fn face_grid_of_empty_list_covers_nothing() {
        let grid = FaceGrid::new(Vec::new());
        assert!(!grid.covered(0.0, 0.0, 0.0));
        assert_eq!(grid.height(0.0, 0.0, 0.0, 10.0), None);
        assert_eq!(grid.highest_at(0.0, 0.0), 0.0);
    }

    #[test]
    fn fit_corner_needs_two_nodes_and_an_edge() {
        let station = make_station(SpawnKind::Fuel, Vec::new());
        assert!(fit_corner(&station, &[]).is_none());
        let edge = [([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]), ([10.0, 1.0, 0.0], [10.0, 1.0, 0.0])];
        let fitted = fit_corner(&station, &edge).expect("two nodes and an edge fit");
        // 第一節點落在地形邊起點。
        let placed = fitted.place([0.0, 0.0, 0.0]);
        assert!((placed[0] - 0.0).abs() < 1e-6 && (placed[2] - 0.0).abs() < 1e-6);
    }

    #[test]
    fn convex_hull_drops_interior_and_collinear_points() {
        let square = vec![
            [0.0, 0.0, 0.0],
            [10.0, 1.0, 0.0],
            [10.0, 2.0, 10.0],
            [0.0, 3.0, 10.0],
            [5.0, 9.0, 5.0],
            [5.0, 9.0, 0.0],
        ];
        let hull = convex_hull(square);
        assert_eq!(hull.len(), 4);
        assert!(hull.iter().all(|point| point[1] != 9.0));
        // 不足三點原樣回傳（已排序）。
        assert_eq!(convex_hull(vec![[1.0, 0.0, 0.0]]).len(), 1);
        assert!(convex_hull(Vec::new()).is_empty());
    }

    #[test]
    fn touching_groups_join_faces_sharing_a_corner() {
        let first: Triangle = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 0.0, 10.0]];
        let sharing: Triangle = [[10.0, 0.0, 0.0], [20.0, 0.0, 0.0], [10.0, 0.0, 10.0]];
        let apart: Triangle = [[100.0, 0.0, 100.0], [110.0, 0.0, 100.0], [100.0, 0.0, 110.0]];
        let groups = touching_groups(&[first, apart, sharing]);
        assert_eq!(groups.len(), 2);
        // 組別按最先出現的面片排序，組內維持輸入次序。
        assert_eq!(groups[0], vec![first, sharing]);
        assert_eq!(groups[1], vec![apart]);
        assert!(touching_groups(&[]).is_empty());
    }
}
