//! 表面圖塊的產生。
//!
//! 一批圖塊（block）一次算完：伸進這批範圍的形狀、塗裝地面與無自身表面
//! 的車道主張，先按種類與層級歸組，在最深縮放級別聯集並裁到圖塊範圍，
//! 寫成向量圖塊。較遠的級別只保留從遠處仍顯示的內容（模型內的水體），
//! 由內一級的四塊圖塊合併而成，逐級向外推。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use crate::area::METRES_PER_DEGREE;
use crate::tiles::{bytes_field, command, push_point, varint_field};
use crate::world::RoadClass;

use super::ground::{Painted, Quad};
use super::levels::{Face, FaceIndex};
use super::shapes::{self, Ring, Spot};
use super::{
    CLAIM_REACH, Kind, LANE_HALF, SURFACE_FAR_ZOOM, SURFACE_ZOOM, TRACK_HALF, quad_near, raised,
    ring_box,
};

/// 圖塊的座標單位邊長，與地圖頁面所用一致。
pub const EXTENT: u32 = 8192;
/// 輪廓聯集所用格比圖塊單位細的倍數。
const FINE_FACTOR: i32 = 8;
/// 形狀越過圖塊邊緣仍要納入的距離（最深級別的米數）。
pub const REACH: f64 = 20.0;
/// 近處輪廓抽稀容許的偏移（圖塊單位）。
const THIN_NEAR: f64 = 0.25;
/// 遠處輪廓抽稀容許的偏移（圖塊單位）。
const THIN_DISTANT: f64 = 0.5;
/// 遠處環的最小面積（圖塊單位平方）；再小便看不見，不寫入。
const SMALLEST_DISTANT: i64 = 4;
/// 地面比鋪面高出此數（米）便算蓋在鋪面之上；
/// 遊戲把草坪鋪在原有鋪面之上約 15 厘米。
const OVERLAP_LIFT: f64 = 0.02;
/// 鋪面裁切所用格密度（每米格數）。
const CUT_SCALE: f64 = 32.0;
/// 一個輪廓連同其洞的環數上限：地圖填色只處理最大的 500 個環，
/// 超出者會被填滿（例如方池連同周邊草坪），故要先切細，留有餘裕。
const RING_LIMIT: usize = 400;

/// 地面點換算成 Web Mercator 世界座標（0..1）。
pub fn mercator(x: f64, z: f64) -> [f64; 2] {
    let latitude = (-z / METRES_PER_DEGREE).to_radians();
    [
        (x / METRES_PER_DEGREE + 180.0) / 360.0,
        0.5 - (std::f64::consts::FRAC_PI_4 + latitude / 2.0).tan().ln()
            / (2.0 * std::f64::consts::PI),
    ]
}

/// [`mercator`] 世界座標還原成地面點 `(x, z)`。
pub fn ground_of(x: f64, y: f64) -> [f64; 2] {
    let latitude = (std::f64::consts::PI * (1.0 - 2.0 * y)).sinh().atan().to_degrees();
    [(x * 360.0 - 180.0) * METRES_PER_DEGREE, -latitude * METRES_PER_DEGREE]
}

/// 地面點所在的圖塊。超出世界邊緣的點（只會來自損壞的物件；遊戲座標
/// 最遠約 2^23 米，約 Mercator 的 75 度）歸入邊緣圖塊，
/// 令圖塊範圍永不越出世界。
pub fn tile_of(x: f64, z: f64, zoom: u8) -> [u32; 2] {
    // 過了極點投影會反轉（正切的週期性）：先夾到極點，落在最後一行。
    let pole = 90.0 * METRES_PER_DEGREE;
    let [mx, my] = mercator(x, z.clamp(-pole, pole));
    let scale = (1u64 << zoom) as f64;
    let last = scale - 1.0;
    [
        (mx * scale).floor().clamp(0.0, last) as u32,
        (my * scale).floor().clamp(0.0, last) as u32,
    ]
}

/// 圖塊覆蓋的地面範圍（最小 x、最小 z、最大 x、最大 z），
/// 與 [`tile_of`] 分配地面的方式一致。
pub fn tile_box(x: u32, y: u32, zoom: u8) -> [f64; 4] {
    let span = 1u32 << (SURFACE_ZOOM - zoom);
    let frame = TileFrame::new(x * span, y * span);
    let side = f64::from(span) * f64::from(EXTENT) * f64::from(FINE_FACTOR);
    let [x0, z0] = frame.ground_point(0.0, 0.0);
    let [x1, z1] = frame.ground_point(side, side);
    [x0, z0, x1, z1]
}

/// 地面上的一個形狀：種類、是否不在遊戲自身地圖上、輪廓點（x, y, z）。
/// `raw` 表示直接畫出的輪廓（道路帶、四邊形），繞行方向不限；
/// 否則來自聯集輪廓，洞與外框繞行方向相反。
pub struct Shape {
    pub kind: Kind,
    pub near: bool,
    pub raw: bool,
    pub ring: Vec<[f64; 3]>,
}

/// 一段其下沒有預製件自身表面的車道。其主張範圍內塗成鋪面或裸地的地面
/// 歸它作道路；`band` 表示它位於兩條顯示中道路之間，本身即是道路，
/// 不論其下是甚麼（例如模型只有瀝青的路口支臂、吊橋活動橋面、平交道軌）。
pub struct Claim {
    pub line: Vec<[f64; 3]>,
    pub class: RoadClass,
    /// 不在遊戲自身地圖上。
    pub near: bool,
    pub band: bool,
    pub tunnel: bool,
}

/// 伸進一批圖塊的全部材料。
pub struct Block {
    origin_tile: (u32, u32),
    block_zoom: u8,
    shape_list: Vec<Shape>,
    /// 塗裝地面：鋪面處是安靜地面，車道經過處是道路。
    pub quads: Vec<Quad>,
    /// 可能蓋在鋪面之上的地面。
    pub over: Vec<Quad>,
    /// 無自身表面的車道。
    pub claims: Vec<Claim>,
    /// 可能互相遮蓋的面片，連同各自層級（無遮蓋者為零）。
    pub faces: Vec<Face>,
    pub levels: Vec<u8>,
    /// 哪些形狀與面片屬於升起部分（按其高度繪製的道路，見 raised.rs）。
    pub raised_shapes: HashSet<u32>,
    pub raised_faces: HashSet<u32>,
    /// 要核查其下畫了甚麼的車道點（審計用）：標記與位置。
    pub probes: Option<Vec<(u32, [f64; 2])>>,
}

/// 圖塊內容的歸組鍵：層級、種類、是否只在近處顯示、是否按高度繪製。
type SurfaceKey = (u8, Kind, bool, bool);

/// 一塊圖塊算好的內容：按鍵歸組、已聯集並裁切的輪廓，
/// 以及升起道路的真邊線（按層級、近處顯示與否、按高度繪製與否歸組）。
#[derive(Default)]
struct Layer {
    grouped: BTreeMap<SurfaceKey, Vec<Vec<Ring>>>,
    edge_lines: BTreeMap<(u8, bool, bool), Vec<Vec<Spot>>>,
}

impl Layer {
    fn is_empty(&self) -> bool {
        self.grouped.is_empty() && self.edge_lines.is_empty()
    }
}

impl Block {
    pub fn new(tile: (u32, u32), zoom: u8) -> Self {
        Self {
            origin_tile: tile,
            block_zoom: zoom,
            shape_list: Vec::new(),
            quads: Vec::new(),
            over: Vec::new(),
            claims: Vec::new(),
            faces: Vec::new(),
            levels: Vec::new(),
            raised_shapes: HashSet::new(),
            raised_faces: HashSet::new(),
            probes: None,
        }
    }

    /// 加入一個形狀；不足三點的退化輪廓直接丟棄。
    pub fn add(&mut self, shape: Shape) {
        if shape.ring.len() >= 3 {
            self.shape_list.push(shape);
        }
    }

    /// 目前已加入的形狀數目。
    pub fn shape_count(&self) -> usize {
        self.shape_list.len()
    }

    /// 把鋪面中被其上地面蓋住的部分裁走，結果加入形狀清單；
    /// 回傳每塊鋪面四邊形各自結果在清單中的範圍。
    pub fn uncover(&mut self) -> Vec<std::ops::Range<usize>> {
        let cover_index = QuadLookup::new(&self.over);
        let mut spans = Vec::new();
        for quad in &self.quads {
            if quad.paint == Painted::Paved {
                let from = self.shape_list.len();
                self.shape_list.extend(paving_without_cover(quad, &self.over, &cover_index));
                spans.push(from..self.shape_list.len());
            }
        }
        spans
    }

    /// 形狀清單某範圍內的道路表面，分成小塊：直接畫出的輪廓自成一塊，
    /// 其餘按種類連同其洞歸組。
    pub fn road_surface(&self, span: std::ops::Range<usize>) -> Vec<Vec<Vec<[f64; 3]>>> {
        let mut pieces = Vec::new();
        let mut grouped: BTreeMap<Kind, Vec<Vec<[f64; 3]>>> = BTreeMap::new();
        for shape in self.shape_list[span].iter().filter(|shape| matches!(shape.kind, Kind::Road(_))) {
            if shape.raw {
                pieces.push(vec![shape.ring.clone()]);
            } else {
                grouped.entry(shape.kind).or_default().push(shape.ring.clone());
            }
        }
        pieces.extend(grouped.into_values());
        pieces
    }

    /// 各範圍內的安靜地面，分成小塊：直接畫出的輪廓自成一塊，
    /// 其餘連同其洞歸作一塊。只取不在遊戲地圖上標記以外的部分。
    pub fn quiet_pieces(&self, spans: &[std::ops::Range<usize>]) -> Vec<Vec<Vec<[f64; 3]>>> {
        let mut pieces = Vec::new();
        for span in spans {
            let mut grouped = Vec::new();
            for shape in self.shape_list[span.clone()]
                .iter()
                .filter(|shape| shape.kind == Kind::Quiet && !shape.near)
            {
                if shape.raw {
                    pieces.push(vec![shape.ring.clone()]);
                } else {
                    grouped.push(shape.ring.clone());
                }
            }
            if !grouped.is_empty() {
                pieces.push(grouped);
            }
        }
        pieces
    }

    /// 有鋪面的格子集合。
    pub fn paving(&self) -> Paving {
        let mut paving = Paving::default();
        for quad in self.quads.iter().filter(|quad| quad.paint == Painted::Paved) {
            let [x0, z0, x1, z1] = ring_box(&quad.corners);
            for cell in cells_covering(x0, z0, x1, z1) {
                paving.paved_cells.insert(cell);
            }
        }
        paving
    }

    /// 把這批圖塊寫到 `dir` 之下，回傳寫了多少塊、共多少位元組。
    /// `seen` 會逐一收到每個審計點之下畫了甚麼。
    pub fn write(
        self,
        dir: &Path,
        seen: &mut dyn FnMut(u32, [f64; 2], Option<Kind>),
    ) -> std::io::Result<(usize, u64)> {
        let levels = SURFACE_ZOOM - self.block_zoom;
        let span = 1u32 << levels;
        let (base_x, base_y) = (self.origin_tile.0 << levels, self.origin_tile.1 << levels);
        let tiles_touching = |[x0, z0, x1, z1]: [f64; 4]| {
            let [tx0, ty0] = tile_of(x0 - REACH, z0 - REACH, SURFACE_ZOOM);
            let [tx1, ty1] = tile_of(x1 + REACH, z1 + REACH, SURFACE_ZOOM);
            (tx0.max(base_x)..=tx1.min(base_x + span - 1))
                .flat_map(move |x| (ty0.max(base_y)..=ty1.min(base_y + span - 1)).map(move |y| (x, y)))
        };

        // 每塊最深級別圖塊伸進了哪些形狀。
        let mut shapes_in: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
        for (index, shape) in self.shape_list.iter().enumerate() {
            for tile in tiles_touching(ring_box(&shape.ring)) {
                shapes_in.entry(tile).or_default().push(index as u32);
            }
        }
        // 車道主張本身亦可構成一塊圖塊：其點在主張距離內觸及的圖塊都要算，
        // 否則伸進空圖塊的鐵路帶或隱形車道鋪面會在邊界被裁斷。
        for claim in &self.claims {
            for point in &claim.line {
                let around = [
                    point[0] - CLAIM_REACH,
                    point[2] - CLAIM_REACH,
                    point[0] + CLAIM_REACH,
                    point[2] + CLAIM_REACH,
                ];
                for tile in tiles_touching(around) {
                    shapes_in.entry(tile).or_default();
                }
            }
        }
        // 升起的面片按圖塊歸組（層級為零者不遮蓋任何東西，不必處理）。
        let mut faces_in: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
        for (index, face) in self.faces.iter().enumerate() {
            if self.levels[index] > 0 {
                for tile in tiles_touching(ring_box(&face.t)) {
                    faces_in.entry(tile).or_default().push(index as u32);
                    shapes_in.entry(tile).or_default();
                }
            }
        }
        let face_index = FaceIndex::new(&self.faces);
        let quad_index = QuadLookup::new(&self.quads);
        let mut probes_in: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
        for (index, (_, at)) in self.probes.iter().flatten().enumerate() {
            let [x, y] = tile_of(at[0], at[1], SURFACE_ZOOM);
            if (base_x..base_x + span).contains(&x) && (base_y..base_y + span).contains(&y) {
                probes_in.entry((x, y)).or_default().push(index as u32);
            }
        }

        let mut written = 0;
        let mut bytes = 0u64;
        let mut current: HashMap<(u32, u32), Layer> = HashMap::new();
        for ((x, y), list) in &shapes_in {
            let upper = faces_in.get(&(*x, *y)).map_or(&[][..], Vec::as_slice);
            let layer = self.deepest_layer(*x, *y, list, upper, &face_index, &quad_index);
            if let (Some(probes), Some(here)) = (&self.probes, probes_in.get(&(*x, *y))) {
                audit_probes(&layer, &TileFrame::new(*x, *y), probes, here, seen);
            }
            if layer.is_empty() {
                continue;
            }
            let encoded = encode_tile(
                &layer,
                f64::from(FINE_FACTOR),
                THIN_NEAR * f64::from(FINE_FACTOR),
                0,
                raised_file_id(*x, *y),
            );
            bytes += write_tile_file(dir, SURFACE_ZOOM, *x, *y, &encoded)?;
            written += 1;
            current.insert((*x, *y), layer);
        }

        // 向外逐級：只留從遠處顯示的內容，每塊由內一級的四塊合併。
        for zoom in (SURFACE_FAR_ZOOM..SURFACE_ZOOM).rev() {
            let mut parents: HashMap<(u32, u32), Vec<ChildTile>> = HashMap::new();
            for (tile, layer) in current {
                parents.entry((tile.0 / 2, tile.1 / 2)).or_default().push((tile, layer));
            }
            current = HashMap::new();
            for (tile, children) in parents {
                let layer = parent_layer(tile, &children);
                if layer.is_empty() {
                    continue;
                }
                let encoded = encode_tile(
                    &layer,
                    f64::from(FINE_FACTOR),
                    THIN_DISTANT * f64::from(FINE_FACTOR),
                    SMALLEST_DISTANT,
                    0,
                );
                bytes += write_tile_file(dir, zoom, tile.0, tile.1, &encoded)?;
                written += 1;
                current.insert(tile, layer);
            }
        }
        Ok((written, bytes))
    }

    /// 算出一塊最深級別圖塊的內容：形狀與升起面片落到圖塊細格、
    /// 按鍵歸組、聯集並裁到圖塊（連同邊緣餘量），再補上道路之下的
    /// 安靜地面與升起道路的真邊線。
    fn deepest_layer(
        &self,
        x: u32,
        y: u32,
        list: &[u32],
        upper: &[u32],
        index: &FaceIndex,
        quads: &QuadLookup,
    ) -> Layer {
        let frame = TileFrame::new(x, y);
        let mut groups: BTreeMap<SurfaceKey, Vec<Ring>> = BTreeMap::new();
        // 升起部分按高度繪製的是其道路與相隨的地面。
        let at_height = |kind: Kind| matches!(kind, Kind::Road(_) | Kind::Quiet | Kind::Rail);
        for &shape_index in list {
            let shape = &self.shape_list[shape_index as usize];
            let ring: Ring = shape.ring.iter().map(|point| frame.fine_spot(point[0], point[2])).collect();
            let ring = if shape.raw { shapes::outward(ring) } else { ring };
            let raised = at_height(shape.kind) && self.raised_shapes.contains(&shape_index);
            groups.entry((0, shape.kind, shape.near, raised)).or_default().push(ring);
        }
        for &face_index in upper {
            let raised = self.raised_faces.contains(&face_index);
            let level = self.levels[face_index as usize];
            let face = &self.faces[face_index as usize];
            let ring: Ring = face.t.iter().map(|point| frame.fine_spot(point[0], point[2])).collect();
            if shapes::twice_area(&ring) != 0 {
                groups
                    .entry((level, face.kind, face.near, raised && at_height(face.kind)))
                    .or_default()
                    .push(shapes::outward(ring));
            }
        }
        self.apply_claims(&frame, quads, &mut groups);

        // 安靜地面墊在道路之下，免得道路之間露出空隙；
        // 按高度繪製與否分開墊，各跟隨其道路。
        for risen in [false, true] {
            let under: Vec<Ring> = groups
                .iter()
                .filter(|((level, kind, _, raised), _)| {
                    *level == 0 && matches!(kind, Kind::Road(_)) && *raised == risen
                })
                .flat_map(|(_, rings)| rings.iter().cloned())
                .collect();
            if !under.is_empty() {
                groups.entry((0, Kind::Quiet, false, risen)).or_default().extend(under);
            }
        }

        let (side, margin) = fine_side_and_margin();
        let clip = clip_rectangle(side, margin);
        let mut layer = Layer::default();
        for (key, rings) in groups {
            let parts = split_oversized(shapes::intersect_shapes(&rings, &clip));
            if !parts.is_empty() {
                layer.grouped.insert(key, parts);
            }
        }
        // 升起道路的真邊線，逐組由其裁切後輪廓求出。
        for (key, parts) in &layer.grouped {
            if key.0 > 0 && matches!(key.1, Kind::Road(_)) {
                let edges = genuine_edges(&frame, parts, index, side, margin);
                layer.edge_lines.entry((key.0, key.2, key.3)).or_default().extend(edges);
            }
        }
        layer
    }

    /// 車道主張的落實：主張範圍內的塗裝地面歸其道路，
    /// 兩條顯示中道路之間的帶本身即是道路。
    fn apply_claims(
        &self,
        frame: &TileFrame,
        index: &QuadLookup,
        groups: &mut BTreeMap<SurfaceKey, Vec<Ring>>,
    ) {
        let scale = frame.per_metre;
        let (x0, z0, x1, z1) = frame.ground_box(CLAIM_REACH + REACH);
        let mut by_class: BTreeMap<(RoadClass, bool, bool), Vec<&Claim>> = BTreeMap::new();
        for claim in &self.claims {
            let reaches = claim.line.iter().any(|p| p[0] >= x0 && p[0] <= x1 && p[2] >= z0 && p[2] <= z1);
            if reaches {
                by_class.entry((claim.class, claim.near, claim.tunnel)).or_default().push(claim);
            }
        }
        // 主張折線換算到圖塊單位（細格除以每米格數），供帶狀聯集使用。
        let on_tile = |line: &[[f64; 3]]| -> Vec<[f64; 2]> {
            line.iter()
                .map(|point| {
                    let fine = frame.fine_point(point[0], point[2]);
                    [fine[0] / scale, fine[1] / scale]
                })
                .collect()
        };
        for ((class, near, tunnel), claims) in by_class {
            let kind = if tunnel { Kind::Tunnel(class) } else { Kind::from_class(class) };
            let bands: Vec<Vec<[f64; 2]>> =
                claims.iter().filter(|claim| claim.band).map(|claim| on_tile(&claim.line)).collect();
            let half = if class == RoadClass::Rail { TRACK_HALF } else { LANE_HALF };
            let band = shapes::around_lines(&bands, half, scale);
            if !band.is_empty() {
                groups.entry((0, kind, near, false)).or_default().extend(band);
            }
            if class == RoadClass::Rail {
                continue;
            }
            let near_quads =
                index.near_points(&self.quads, claims.iter().flat_map(|claim| claim.line.iter()), CLAIM_REACH);
            if near_quads.is_empty() {
                continue;
            }
            let ground: Vec<Ring> = near_quads
                .iter()
                .map(|&quad| {
                    shapes::outward(
                        self.quads[quad as usize]
                            .corners
                            .iter()
                            .map(|corner| frame.fine_spot(corner[0], corner[2]))
                            .collect(),
                    )
                })
                .filter(|ring: &Ring| shapes::twice_area(ring) != 0)
                .collect();
            let lines: Vec<Vec<[f64; 2]>> = claims.iter().map(|claim| on_tile(&claim.line)).collect();
            let around = shapes::around_lines(&lines, CLAIM_REACH, scale);
            let road = shapes::intersect(&shapes::union(&ground), &around);
            if !road.is_empty() {
                groups.entry((0, kind, near, false)).or_default().extend(road);
            }
        }
    }
}

/// 圖塊細格的邊長與裁切餘量（細格單位）：餘量是邊長的六十四分之一，
/// 令相鄰圖塊的輪廓在邊界外仍有重疊可供接合。
fn fine_side_and_margin() -> (i32, i32) {
    ((EXTENT as i32) * FINE_FACTOR, ((f64::from(EXTENT) / 64.0) as i32) * FINE_FACTOR)
}

/// 裁切矩形：圖塊範圍四邊各放寬 `margin`。
fn clip_rectangle(side: i32, margin: i32) -> Vec<Ring> {
    vec![shapes::rectangle(-margin, -margin, side + margin, side + margin)]
}

/// 把環數超過 [`RING_LIMIT`] 的輪廓（外框連同其洞）反覆切成兩半，
/// 直至每塊都不超限。兩半重疊一個細格單位，免得接縫透光。
fn split_oversized(parts: Vec<Vec<Ring>>) -> Vec<Vec<Ring>> {
    let mut done = Vec::with_capacity(parts.len());
    let mut pending = parts;
    while let Some(shape) = pending.pop() {
        if shape.len() <= RING_LIMIT {
            done.push(shape);
            continue;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for point in &shape[0] {
            (x0, y0, x1, y1) = (x0.min(point.x), y0.min(point.y), x1.max(point.x), y1.max(point.y));
        }
        let (mid_x, mid_y) = ((x0 + x1) / 2, (y0 + y1) / 2);
        let halves = if x1 - x0 >= y1 - y0 {
            [
                shapes::rectangle(x0, y0, mid_x + FINE_FACTOR, y1),
                shapes::rectangle(mid_x - FINE_FACTOR, y0, x1, y1),
            ]
        } else {
            [
                shapes::rectangle(x0, y0, x1, mid_y + FINE_FACTOR),
                shapes::rectangle(x0, mid_y - FINE_FACTOR, x1, y1),
            ]
        };
        for half in halves {
            pending.extend(shapes::intersect_shapes(&shape, &[half]));
        }
    }
    done
}

/// 四邊形索引的格邊長（米）。
const QUAD_CELL_SIZE: f64 = 16.0;

/// 一個包圍盒觸及的全部索引格（先 x 後 z，逐格列出）。
fn cells_covering(x0: f64, z0: f64, x1: f64, z1: f64) -> impl Iterator<Item = (i32, i32)> {
    let first_z = (z0 / QUAD_CELL_SIZE).floor() as i32;
    let last_z = (z1 / QUAD_CELL_SIZE).floor() as i32;
    ((x0 / QUAD_CELL_SIZE).floor() as i32..=(x1 / QUAD_CELL_SIZE).floor() as i32)
        .flat_map(move |x| (first_z..=last_z).map(move |z| (x, z)))
}

/// 一批地面中哪些格有鋪面。
#[derive(Default)]
pub struct Paving {
    paved_cells: HashSet<(i32, i32)>,
}

impl Paving {
    pub fn is_empty(&self) -> bool {
        self.paved_cells.is_empty()
    }

    /// 包圍盒（最小 x、最小 z、最大 x、最大 z）是否觸及任何鋪面格。
    pub fn reaches(&self, [x0, z0, x1, z1]: [f64; 4]) -> bool {
        cells_covering(x0, z0, x1, z1).any(|cell| self.paved_cells.contains(&cell))
    }
}

/// 四邊形地面在某點的高度：按點所在的一半三角形平面推算。
/// 兩半都退化時取四角平均。
fn quad_height_at(corners: &[[f64; 3]; 4], x: f64, z: f64) -> f64 {
    // 點在三角形平面上的高度，以及是否落在三角形內。
    let on_triangle = |a: [f64; 3], b: [f64; 3], c: [f64; 3]| -> Option<(f64, bool)> {
        let (ux, uz, vx, vz) = (b[0] - a[0], b[2] - a[2], c[0] - a[0], c[2] - a[2]);
        let determinant = ux * vz - uz * vx;
        if determinant.abs() < 1e-9 {
            return None;
        }
        let (dx, dz) = (x - a[0], z - a[2]);
        let (s, t) = ((dx * vz - dz * vx) / determinant, (ux * dz - uz * dx) / determinant);
        Some((a[1] + s * (b[1] - a[1]) + t * (c[1] - a[1]), s >= 0.0 && t >= 0.0 && s + t <= 1.0))
    };
    let [a, b, c, d] = *corners;
    match (on_triangle(a, b, c), on_triangle(a, c, d)) {
        (Some((height, true)), _) | (_, Some((height, _))) | (Some((height, false)), None) => height,
        (None, None) => (a[1] + b[1] + c[1] + d[1]) / 4.0,
    }
}

/// 一塊鋪面四邊形作安靜地面，裁走被其上地面蓋住的部分。
/// 是否蓋住以重疊範圍中心點的高度差判斷（超過 [`OVERLAP_LIFT`]）。
fn paving_without_cover(quad: &Quad, over: &[Quad], index: &QuadLookup) -> Vec<Shape> {
    let whole = ring_box(&quad.corners);
    let [x0, z0, x1, z1] = whole;
    let above: Vec<&Quad> = index
        .candidates_in(whole)
        .into_iter()
        .map(|other| &over[other as usize])
        .filter(|other| {
            let [ox0, oz0, ox1, oz1] = ring_box(&other.corners);
            let centre_x = (x0.max(ox0) + x1.min(ox1)) / 2.0;
            let centre_z = (z0.max(oz0) + z1.min(oz1)) / 2.0;
            quad_height_at(&other.corners, centre_x, centre_z)
                - quad_height_at(&quad.corners, centre_x, centre_z)
                > OVERLAP_LIFT
        })
        .collect();
    if above.is_empty() {
        return vec![Shape { kind: Kind::Quiet, near: false, raw: true, ring: quad.corners.to_vec() }];
    }
    // 在以鋪面左下角為原點的裁切格上做差集，再換算回地面座標（高度歸零）。
    let to_cut_spot = |point: &[f64; 3]| {
        Spot::new(
            ((point[0] - x0) * CUT_SCALE).round() as i32,
            ((point[2] - z0) * CUT_SCALE).round() as i32,
        )
    };
    let cut_ring = |corners: &[[f64; 3]; 4]| -> Ring {
        let mut ring: Ring = corners.iter().map(to_cut_spot).collect();
        ring.dedup();
        shapes::outward(ring)
    };
    let cut: Vec<Ring> = above
        .iter()
        .map(|other| cut_ring(&other.corners))
        .filter(|ring| shapes::twice_area(ring) != 0)
        .collect();
    shapes::difference(&[cut_ring(&quad.corners)], &cut)
        .into_iter()
        .map(|left| Shape {
            kind: Kind::Quiet,
            near: false,
            raw: false,
            ring: left
                .iter()
                .map(|point| [x0 + f64::from(point.x) / CUT_SCALE, 0.0, z0 + f64::from(point.y) / CUT_SCALE])
                .collect(),
        })
        .collect()
}

/// 塗裝地面四邊形的格索引：按其包圍盒觸及的格登記。
struct QuadLookup {
    by_cell: HashMap<(i32, i32), Vec<u32>>,
}

impl QuadLookup {
    fn new(quads: &[Quad]) -> Self {
        let mut by_cell: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (position, quad) in quads.iter().enumerate() {
            let [x0, z0, x1, z1] = ring_box(&quad.corners);
            for cell in cells_covering(x0, z0, x1, z1) {
                by_cell.entry(cell).or_default().push(position as u32);
            }
        }
        Self { by_cell }
    }

    /// 包圍盒觸及格內的四邊形編號，排序去重。
    fn candidates_in(&self, [x0, z0, x1, z1]: [f64; 4]) -> Vec<u32> {
        let mut found: Vec<u32> = cells_covering(x0, z0, x1, z1)
            .flat_map(|cell| self.by_cell.get(&cell).into_iter().flatten().copied())
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// 距任一給定點不超過 `reach`（且高度相近）的四邊形編號，排序去重。
    fn near_points<'a>(
        &self,
        quads: &[Quad],
        points: impl Iterator<Item = &'a [f64; 3]>,
        reach: f64,
    ) -> Vec<u32> {
        let mut found: Vec<u32> = Vec::new();
        for point in points {
            let cell_x = (
                ((point[0] - reach) / QUAD_CELL_SIZE).floor() as i32,
                ((point[0] + reach) / QUAD_CELL_SIZE).floor() as i32,
            );
            let cell_z = (
                ((point[2] - reach) / QUAD_CELL_SIZE).floor() as i32,
                ((point[2] + reach) / QUAD_CELL_SIZE).floor() as i32,
            );
            for x in cell_x.0..=cell_x.1 {
                for z in cell_z.0..=cell_z.1 {
                    for &quad in self.by_cell.get(&(x, z)).map_or(&[][..], Vec::as_slice) {
                        if quad_near(&quads[quad as usize], point, reach) {
                            found.push(quad);
                        }
                    }
                }
            }
        }
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// 地面座標與一塊最深級別圖塊細格之間的換算。
struct TileFrame {
    tile_origin: [f64; 2],
    fine_side: f64,
    per_metre: f64,
}

impl TileFrame {
    fn new(x: u32, y: u32) -> Self {
        let tiles = (1u64 << SURFACE_ZOOM) as f64;
        let world_fine = tiles * f64::from(EXTENT) * f64::from(FINE_FACTOR);
        // 圖塊在地面的寬度換算：細格單位每米多少。
        let per_metre = world_fine / (360.0 * METRES_PER_DEGREE);
        Self {
            tile_origin: [f64::from(x), f64::from(y)],
            fine_side: f64::from(EXTENT) * f64::from(FINE_FACTOR),
            per_metre,
        }
    }

    /// 地面點在圖塊細格上的浮點位置。
    fn fine_point(&self, x: f64, z: f64) -> [f64; 2] {
        let tiles = (1u64 << SURFACE_ZOOM) as f64;
        let [mx, my] = mercator(x, z);
        [
            (mx * tiles - self.tile_origin[0]) * self.fine_side,
            (my * tiles - self.tile_origin[1]) * self.fine_side,
        ]
    }

    /// 地面點落到圖塊細格的整數格點。
    fn fine_spot(&self, x: f64, z: f64) -> Spot {
        let [fx, fy] = self.fine_point(x, z);
        Spot::new(fx.round() as i32, fy.round() as i32)
    }

    /// 圖塊細格上一點對應的地面座標 `(x, z)`。
    fn ground_point(&self, fx: f64, fy: f64) -> [f64; 2] {
        let tiles = (1u64 << SURFACE_ZOOM) as f64;
        let mx = (fx / self.fine_side + self.tile_origin[0]) / tiles;
        let my = (fy / self.fine_side + self.tile_origin[1]) / tiles;
        let latitude =
            (2.0 * ((0.5 - my) * 2.0 * std::f64::consts::PI).exp().atan() - std::f64::consts::FRAC_PI_2)
                .to_degrees();
        [(mx * 360.0 - 180.0) * METRES_PER_DEGREE, -latitude * METRES_PER_DEGREE]
    }

    /// 圖塊覆蓋的地面連同四周 `margin` 米：最小 x、最小 z、最大 x、最大 z。
    /// 由四角推算；圖塊各行在地面的間距並不均勻（近 z 為零處近似均勻，
    /// 離開 200 公里約差 33 米，仍在主張搜尋餘量之內）。
    fn ground_box(&self, margin: f64) -> (f64, f64, f64, f64) {
        let [x0, z0] = self.ground_point(0.0, 0.0);
        let [x1, z1] = self.ground_point(self.fine_side, self.fine_side);
        (x0 - margin, z0 - margin, x1 + margin, z1 + margin)
    }
}

/// 審計索引的行高（細格單位）：輪廓邊按其跨越的行登記。
const PROBE_ROW_HEIGHT: i32 = 512;
/// 審計點在接縫旁探測的偏移（細格單位，約 4 厘米）。
const PROBE_OFFSET: f64 = 2.0;

/// 逐一報告每個審計點之下畫了甚麼：有道路類者優先，否則取其餘首個。
fn audit_probes(
    layer: &Layer,
    frame: &TileFrame,
    probes: &[(u32, [f64; 2])],
    here: &[u32],
    seen: &mut dyn FnMut(u32, [f64; 2], Option<Kind>),
) {
    // 每種種類的輪廓邊按行分組，供繞數（winding）判斷點在內外。
    let mut rows_by_kind: BTreeMap<Kind, HashMap<i32, Vec<(Spot, Spot)>>> = BTreeMap::new();
    for ((_, kind, ..), parts) in &layer.grouped {
        let kind_rows = rows_by_kind.entry(*kind).or_default();
        for ring in parts.iter().flatten() {
            for index in 0..ring.len() {
                let (a, b) = (ring[index], ring[(index + 1) % ring.len()]);
                let first_row = a.y.min(b.y).div_euclid(PROBE_ROW_HEIGHT);
                let last_row = a.y.max(b.y).div_euclid(PROBE_ROW_HEIGHT);
                for row in first_row..=last_row {
                    kind_rows.entry(row).or_default().push((a, b));
                }
            }
        }
    }
    let covers = |sides: &HashMap<i32, Vec<(Spot, Spot)>>, x: f64, y: f64| -> bool {
        let mut winding = 0;
        let row = (y as i32).div_euclid(PROBE_ROW_HEIGHT);
        for (a, b) in sides.get(&row).map_or(&[][..], Vec::as_slice) {
            let (ay, by) = (f64::from(a.y), f64::from(b.y));
            if (ay <= y) != (by <= y) {
                let cross = f64::from(a.x) + (y - ay) / (by - ay) * f64::from(b.x - a.x);
                if cross > x {
                    winding += if by > ay { 1 } else { -1 };
                }
            }
        }
        winding != 0
    };
    // 車道端點恰落在道路與路口的接縫上：接縫兩側任一邊算數，
    // 故除原點外再探四個鄰近偏移，首個有結果的偏移定案。
    let offsets = [
        [0.0, 0.0],
        [PROBE_OFFSET, 0.0],
        [-PROBE_OFFSET, 0.0],
        [0.0, PROBE_OFFSET],
        [0.0, -PROBE_OFFSET],
    ];
    for &index in here {
        let (what, at) = probes[index as usize];
        let [x, y] = frame.fine_point(at[0], at[1]);
        let mut found = None;
        for [dx, dy] in offsets {
            for (kind, sides) in &rows_by_kind {
                let is_road = matches!(kind, Kind::Road(_) | Kind::Tunnel(_) | Kind::Rail);
                if covers(sides, x + dx, y + dy) && (found.is_none() || is_road) {
                    found = Some(*kind);
                }
            }
            if found.is_some() {
                break;
            }
        }
        seen(what, at, found);
    }
}

/// 升起道路輪廓中真正是邊的部分：與同高延續路面相接處不算邊
/// （例如接回它升起自的那條道路）。逐邊取中點，比較內側最高面與
/// 外側有無同高面；連續的邊拼成折線。
fn genuine_edges(
    frame: &TileFrame,
    parts: &[Vec<Ring>],
    index: &FaceIndex,
    side: i32,
    margin: i32,
) -> Vec<Vec<Spot>> {
    let metre = frame.per_metre;
    let mut lines = Vec::new();
    for ring in parts.iter().flatten() {
        let mut line: Vec<Spot> = Vec::new();
        for position in 0..ring.len() {
            let (a, b) = (ring[position], ring[(position + 1) % ring.len()]);
            let (ax, ay, bx, by) = (f64::from(a.x), f64::from(a.y), f64::from(b.x), f64::from(b.y));
            let length = (bx - ax).hypot(by - ay);
            let on_frame = [a, b]
                .iter()
                .all(|p| p.x <= -margin || p.y <= -margin || p.x >= side + margin || p.y >= side + margin);
            let mut is_edge = false;
            if length > 0.0 && !on_frame {
                let (mx, my) = ((ax + bx) / 2.0, (ay + by) / 2.0);
                // 輪廓繞行時內側在行進方向左方，故法線取此向。
                let (nx, ny) = ((by - ay) / length, -(bx - ax) / length);
                let inside = frame.ground_point(mx - nx * 0.3 * metre, my - ny * 0.3 * metre);
                let outside = frame.ground_point(mx + nx * 0.6 * metre, my + ny * 0.6 * metre);
                let inside_heights: Vec<f64> = index.heights(inside[0], inside[1]).collect();
                is_edge = match inside_heights.iter().copied().reduce(f64::max) {
                    Some(highest) => {
                        !index.heights(outside[0], outside[1]).any(|h| (h - highest).abs() < 1.5)
                    }
                    None => false,
                };
            }
            if is_edge {
                if line.is_empty() {
                    line.push(a);
                }
                line.push(b);
            } else if line.len() >= 2 {
                lines.push(std::mem::take(&mut line));
            } else {
                line.clear();
            }
        }
        if line.len() >= 2 {
            lines.push(line);
        }
    }
    lines
}

/// 內一級圖塊及其內容，待合併成外一級。
type ChildTile = ((u32, u32), Layer);

/// 由內一級四塊合併出外一級圖塊的內容：只保留從遠處仍顯示者
/// （非近處限定的模型內水體），座標減半落到外一級的格上再聯集。
fn parent_layer(tile: (u32, u32), children: &[ChildTile]) -> Layer {
    let (side, _) = fine_side_and_margin();
    let mut groups: BTreeMap<SurfaceKey, Vec<Ring>> = BTreeMap::new();
    for (child, layer) in children {
        let dx = ((child.0 - tile.0 * 2) as i32) * side;
        let dy = ((child.1 - tile.1 * 2) as i32) * side;
        let halved = |point: &Spot| Spot::new((point.x + dx) / 2, (point.y + dy) / 2);
        for ((level, kind, near, _), parts) in &layer.grouped {
            if *near || *kind != Kind::Water {
                continue;
            }
            let rings = groups.entry((*level, *kind, false, false)).or_default();
            for ring in parts.iter().flatten() {
                rings.push(ring.iter().map(halved).collect());
            }
        }
    }
    let mut out = Layer::default();
    for (key, rings) in groups {
        let parts = shapes::shapes(&rings);
        if !parts.is_empty() {
            out.grouped.insert(key, parts);
        }
    }
    out
}

/// 把一塊圖塊的位元組寫到 `dir/zoom/x/y.pbf`，回傳位元組數。
fn write_tile_file(dir: &Path, zoom: u8, x: u32, y: u32, bytes: &[u8]) -> std::io::Result<u64> {
    let folder = dir.join(zoom.to_string()).join(x.to_string());
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join(format!("{y}.pbf")), bytes)?;
    Ok(bytes.len() as u64)
}

/// 把服務區地面加到 `dir` 之下既有圖塊：作 `service` 圖層附在每塊之後
/// （一塊圖塊就是其圖層首尾相接）。服務區由各批鋪面合算而得，
/// 故待全部圖塊寫好後才補上。`rings` 是外框連同其洞（繞行方向相反）。
/// 回傳觸及的圖塊數與寫入位元組數。
pub fn add_service(dir: &Path, rings: &[&Vec<[f64; 3]>]) -> std::io::Result<(usize, u64)> {
    let mut in_tile: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
    for (index, ring) in rings.iter().enumerate() {
        let [x0, z0, x1, z1] = ring_box(ring);
        let [tx0, ty0] = tile_of(x0 - REACH, z0 - REACH, SURFACE_ZOOM);
        let [tx1, ty1] = tile_of(x1 + REACH, z1 + REACH, SURFACE_ZOOM);
        for x in tx0..=tx1 {
            for y in ty0..=ty1 {
                in_tile.entry((x, y)).or_default().push(index as u32);
            }
        }
    }
    let (side, margin) = fine_side_and_margin();
    let clip = clip_rectangle(side, margin);
    let round = |point: &Spot| {
        [
            (f64::from(point.x) / f64::from(FINE_FACTOR)).round() as i64,
            (f64::from(point.y) / f64::from(FINE_FACTOR)).round() as i64,
        ]
    };
    let mut written = 0;
    let mut bytes = 0u64;
    for ((x, y), list) in in_tile {
        let frame = TileFrame::new(x, y);
        let here: Vec<Ring> = list
            .iter()
            .map(|&ring| rings[ring as usize].iter().map(|p| frame.fine_spot(p[0], p[2])).collect())
            .collect();
        let parts = split_oversized(shapes::intersect_shapes(&here, &clip));
        let (commands, _) = polygon_stream(&parts, &round, THIN_NEAR * f64::from(FINE_FACTOR), 0);
        if commands.is_empty() {
            continue;
        }
        let mut writer = LayerWriter::new("service", &[]);
        writer.push_feature(None, &[], 3, &commands);
        let mut tile_bytes = Vec::new();
        writer.append_to(&mut tile_bytes);
        let folder = dir.join(SURFACE_ZOOM.to_string()).join(x.to_string());
        std::fs::create_dir_all(&folder)?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(folder.join(format!("{y}.pbf")))?;
        std::io::Write::write_all(&mut file, &tile_bytes)?;
        written += 1;
        bytes += tile_bytes.len() as u64;
    }
    Ok((written, bytes))
}

/// 種類在圖塊屬性中的名稱。
fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Quiet => "quiet",
        Kind::Building => "building",
        Kind::Water => "water",
        Kind::Rail => "rail",
        Kind::Road(_) => "road",
        Kind::Tunnel(_) => "tunnel",
    }
}

/// 圖層屬性值。
#[derive(Clone, PartialEq)]
enum TagValue {
    Text(String),
    Flag,
    Number(f64),
}

/// 一個圖層的鍵、值與要素，邊寫邊累積；值去重後以序號引用。
struct LayerWriter {
    tag_keys: &'static [&'static str],
    tag_values: Vec<TagValue>,
    buffer: Vec<u8>,
}

impl LayerWriter {
    fn new(name: &str, keys: &'static [&'static str]) -> Self {
        let mut buffer = Vec::new();
        varint_field(&mut buffer, 15, 2);
        bytes_field(&mut buffer, 1, name.as_bytes());
        Self { tag_keys: keys, tag_values: Vec::new(), buffer }
    }

    /// 登記一個屬性值，回傳其序號；已有相同值時重用。
    fn intern_value(&mut self, value: TagValue) -> u32 {
        match self.tag_values.iter().position(|known| *known == value) {
            Some(index) => index as u32,
            None => {
                self.tag_values.push(value);
                self.tag_values.len() as u32 - 1
            }
        }
    }

    /// 寫入一個要素：`kind` 為 2 表示折線、3 表示多邊形；
    /// `id` 有值時一併寫入。
    fn push_feature(&mut self, id: Option<u64>, tags: &[u32], kind: u64, commands: &[u32]) {
        let packed = |list: &[u32]| {
            let mut bytes = Vec::new();
            for value in list {
                crate::tiles::varint(&mut bytes, u64::from(*value));
            }
            bytes
        };
        let mut feature = Vec::new();
        if let Some(id) = id {
            varint_field(&mut feature, 1, id);
        }
        bytes_field(&mut feature, 2, &packed(tags));
        varint_field(&mut feature, 3, kind);
        bytes_field(&mut feature, 4, &packed(commands));
        bytes_field(&mut self.buffer, 2, &feature);
    }

    /// 補上鍵、值與座標單位，作為圖塊的一個欄位附到 `tile` 之後。
    fn append_to(mut self, tile: &mut Vec<u8>) {
        for key in self.tag_keys {
            bytes_field(&mut self.buffer, 3, key.as_bytes());
        }
        for value in &self.tag_values {
            let mut encoded = Vec::new();
            match value {
                TagValue::Text(text) => bytes_field(&mut encoded, 1, text.as_bytes()),
                TagValue::Flag => varint_field(&mut encoded, 7, 1),
                TagValue::Number(number) => {
                    crate::tiles::varint(&mut encoded, (3 << 3) | 1);
                    encoded.extend(number.to_le_bytes());
                }
            }
            bytes_field(&mut self.buffer, 4, &encoded);
        }
        varint_field(&mut self.buffer, 5, u64::from(EXTENT));
        bytes_field(tile, 3, &self.buffer);
    }
}

/// 抽稀並取整一條環：連續重複點只留一點，首尾重合時去掉尾點。
fn rounded_ring_points(
    thinned: &Ring,
    round: &impl Fn(&Spot) -> [i64; 2],
) -> Vec<[i64; 2]> {
    let mut points: Vec<[i64; 2]> = Vec::with_capacity(thinned.len());
    for point in thinned {
        let rounded = round(point);
        if points.last() != Some(&rounded) {
            points.push(rounded);
        }
    }
    if points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    points
}

/// 環的有號面積兩倍；正負即繞行方向。
fn signed_double_area(points: &[[i64; 2]]) -> i64 {
    (0..points.len())
        .map(|index| {
            let a = points[index];
            let b = points[(index + 1) % points.len()];
            a[0] * b[1] - b[0] * a[1]
        })
        .sum()
}

/// 把一組多邊形（外框連同其洞）編成圖塊的繪圖指令，回傳指令與寫入的環數。
/// 每環先以 `thin` 抽稀、再以 `round` 取整，面積小於 `smallest` 者略去。
///
/// 讀取方只靠繞行方向分辨外框與洞，故抽稀取整後方向反轉的環必須丟棄：
/// 一個被誤認作外框的洞碎片，會令其後全部洞脫離所屬外框，
/// 草坪連同其上的水池便會被填滿。外框本身不合格時，整組連同其洞一併放棄。
fn polygon_stream(
    parts: &[Vec<Ring>],
    round: &impl Fn(&Spot) -> [i64; 2],
    thin: f64,
    smallest: i64,
) -> (Vec<u32>, usize) {
    let mut commands: Vec<u32> = Vec::new();
    let mut cursor = [0i64; 2];
    let mut rings_written = 0;
    // 本要素外框的繞行方向（首個外框定下）。
    let mut outline_way = 0;
    for shape in parts {
        for (index, ring) in shape.iter().enumerate() {
            let Some(thinned) = shapes::thin_ring(ring, thin) else {
                if index == 0 {
                    break;
                }
                continue;
            };
            let points = rounded_ring_points(&thinned, round);
            let area = signed_double_area(&points);
            if outline_way == 0 && index == 0 {
                outline_way = area.signum();
            }
            let expected_way = if index == 0 { outline_way } else { -outline_way };
            let turns_right = area.signum() == expected_way;
            if points.len() < 3 || area.abs() < 2 * smallest.max(1) || !turns_right {
                if index == 0 {
                    break;
                }
                continue;
            }
            commands.push(command(1, 1));
            push_point(&mut commands, &mut cursor, points[0]);
            commands.push(command(2, points.len() as u32 - 1));
            for &point in &points[1..] {
                push_point(&mut commands, &mut cursor, point);
            }
            commands.push(command(7, 1));
            rings_written += 1;
        }
    }
    (commands, rings_written)
}

/// 折線編成繪圖指令；取整後不足兩點時回傳 `None`。
fn line_stream(line: &[Spot], round: &impl Fn(&Spot) -> [i64; 2]) -> Option<Vec<u32>> {
    let mut points: Vec<[i64; 2]> = Vec::with_capacity(line.len());
    for point in line {
        let rounded = round(point);
        if points.last() != Some(&rounded) {
            points.push(rounded);
        }
    }
    if points.len() < 2 {
        return None;
    }
    let mut commands = Vec::with_capacity(points.len() * 2 + 2);
    let mut cursor = [0i64; 2];
    commands.push(command(1, 1));
    push_point(&mut commands, &mut cursor, points[0]);
    commands.push(command(2, points.len() as u32 - 1));
    for &point in &points[1..] {
        push_point(&mut commands, &mut cursor, point);
    }
    Some(commands)
}

/// 圖塊 `(x, y)` 按高度繪製內容所屬的升起檔案編號（由 1 起；
/// 要素 id 為 0 表示沒有，即駕駛室端的 flatCopyId）。
fn raised_file_id(x: u32, y: u32) -> u64 {
    let shift = SURFACE_ZOOM - raised::FILE_ZOOM;
    (u64::from(x >> shift) << raised::FILE_ZOOM) + u64::from(y >> shift) + 1
}

/// 把一塊圖塊的內容編成位元組：表面作 `surface` 圖層、每種一個要素，
/// 輪廓以 `thin`（細格單位）抽稀、除以 `divide` 取整，
/// 面積小於 `smallest`（圖塊單位平方）者略去；
/// 升起道路邊線作 `surface_edge` 圖層。按高度繪製者以 `file` 標記所屬檔案。
fn encode_tile(layer: &Layer, divide: f64, thin: f64, smallest: i64, file: u64) -> Vec<u8> {
    let round = |point: &Spot| {
        [
            (f64::from(point.x) / divide).round() as i64,
            (f64::from(point.y) / divide).round() as i64,
        ]
    };
    let mut tile = Vec::new();
    let mut writer = LayerWriter::new("surface", &["kind", "class", "near", "level"]);
    for ((level, kind, near, raised), parts) in &layer.grouped {
        let (commands, _) = polygon_stream(parts, &round, thin, smallest);
        if commands.is_empty() {
            continue;
        }
        let mut tags = vec![0u32, writer.intern_value(TagValue::Text(kind_name(*kind).to_owned()))];
        if let Kind::Road(class) | Kind::Tunnel(class) = kind {
            tags.extend([1, writer.intern_value(TagValue::Text(class.name().to_owned()))]);
        }
        if *near {
            tags.extend([2, writer.intern_value(TagValue::Flag)]);
        }
        if *level > 0 {
            tags.extend([3, writer.intern_value(TagValue::Number(f64::from(*level)))]);
        }
        writer.push_feature(raised.then_some(file), &tags, 3, &commands);
    }
    writer.append_to(&mut tile);

    if !layer.edge_lines.is_empty() {
        let mut writer = LayerWriter::new("surface_edge", &["level", "near"]);
        for ((level, near, raised), lines) in &layer.edge_lines {
            let mut tags = vec![0, writer.intern_value(TagValue::Number(f64::from(*level)))];
            if *near {
                tags.extend([1, writer.intern_value(TagValue::Flag)]);
            }
            for commands in lines.iter().filter_map(|line| line_stream(line, &round)) {
                writer.push_feature(raised.then_some(file), &tags, 2, &commands);
            }
        }
        writer.append_to(&mut tile);
    }
    tile
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 圖塊的地面範圍就是其四角所在的地面，不論離 z 為零多遠
    /// （各行間距不均勻）：每角稍內側的點在圖塊內，稍外側的不在。
    #[test]
    fn a_tiles_box_is_its_corners_ground() {
        let places = [(1_000.0, 2_000.0), (150_000.0, -180_000.0), (-300_000.0, 290_000.0), (1_400_000.0, 1_300_000.0)];
        for (x, z) in places {
            let [tx, ty] = tile_of(x, z, SURFACE_ZOOM);
            let frame = TileFrame::new(tx, ty);
            let (x0, z0, x1, z1) = frame.ground_box(0.0);
            assert!(x0 <= x && x <= x1 && z0 <= z && z <= z1, "{x} {z}: {:?}", (x0, z0, x1, z1));
            for (cx, cz) in [(x0, z0), (x1, z0), (x0, z1), (x1, z1)] {
                let inward_x = if cx == x0 { 0.01 } else { -0.01 };
                let inward_z = if cz == z0 { 0.01 } else { -0.01 };
                assert_eq!(tile_of(cx + inward_x, cz + inward_z, SURFACE_ZOOM), [tx, ty], "{x} {z}: corner {cx} {cz}");
                assert_ne!(tile_of(cx - inward_x, cz - inward_z, SURFACE_ZOOM), [tx, ty], "{x} {z}: past {cx} {cz}");
            }
        }
    }

    /// 超出世界邊緣的點（只會來自損壞物件）歸入邊緣圖塊，
    /// 永不越過該級別的最後一塊；遊戲自身最遠座標（每邊 2^23 米）遠在其內。
    #[test]
    fn a_point_past_the_worlds_edge_is_in_the_tile_at_its_edge() {
        for zoom in [crate::surface::BLOCK_ZOOM, SURFACE_ZOOM] {
            let last = (1u32 << zoom) - 1;
            for (x, z, tile) in [
                (1e30, 1e30, [last, last]),
                (-1e30, -1e30, [0, 0]),
                (f64::INFINITY, f64::NEG_INFINITY, [last, 0]),
                (f64::NAN, f64::NAN, [0, 0]),
            ] {
                assert_eq!(tile_of(x, z, zoom), tile, "{x} {z} at {zoom}");
            }
            let reach = f64::from(1u32 << 23);
            for (x, z) in [(reach, reach), (-reach, -reach), (reach, -reach)] {
                let [tx, ty] = tile_of(x, z, zoom);
                assert!(tx > 0 && tx < last && ty > 0 && ty < last, "{x} {z} at {zoom}: {tx} {ty}");
            }
        }
    }

    fn turned(ring: Ring) -> Ring {
        ring.into_iter().rev().collect()
    }

    #[test]
    fn a_road_that_rises_goes_by_its_file_and_what_passes_under_it_does_not() {
        let (x, y) = (16385, 16386);
        let [x0, z0, x1, z1] = tile_box(x, y, SURFACE_ZOOM);
        let band = |from: f64, to: f64| {
            let (a, b) = (z0 + (z1 - z0) * from, z0 + (z1 - z0) * to);
            vec![[x0, 0.0, a], [x1, 0.0, a], [x1, 0.0, b], [x0, 0.0, b]]
        };
        let road = Kind::Road(RoadClass::Local);
        let mut block = Block::new((x, y), SURFACE_ZOOM);
        block.add(Shape { kind: road, near: false, raw: true, ring: band(0.2, 0.3) });
        block.add(Shape { kind: road, near: false, raw: true, ring: band(0.6, 0.7) });
        block.raised_shapes.insert(0);
        let layer = block.deepest_layer(
            x,
            y,
            &[0, 1],
            &[],
            &FaceIndex::new(&block.faces),
            &QuadLookup::new(&block.quads),
        );
        // 每條道路與其下安靜地面各一組：升起者之下那組亦升起。
        for key in [
            (0, road, false, true),
            (0, road, false, false),
            (0, Kind::Quiet, false, true),
            (0, Kind::Quiet, false, false),
        ] {
            assert!(layer.grouped.contains_key(&key), "{:?}", layer.grouped.keys().collect::<Vec<_>>());
        }
        // 檔案編號與駕駛室端算法一致：其在檔案級別的圖塊。
        assert_eq!(raised_file_id(x, y), (8192 << 14) + 8193 + 1);
    }

    /// 鐵路帶由有道路的圖塊伸進空無一物的圖塊時，該圖塊亦要產生，
    /// 帶在其中續畫。
    #[test]
    fn a_claim_alone_makes_a_tile() {
        let (x, y) = (16385, 16386);
        let [x0, z0, x1, z1] = tile_box(x, y, SURFACE_ZOOM);
        let (width, middle) = (x1 - x0, (z0 + z1) / 2.0);
        let mut block = Block::new((x >> 2, y >> 2), SURFACE_ZOOM - 2);
        let road = Kind::Road(RoadClass::Local);
        let ring = vec![[x0, 0.0, z0], [x0 + width / 4.0, 0.0, z0], [x0 + width / 4.0, 0.0, z1], [x0, 0.0, z1]];
        block.add(Shape { kind: road, near: false, raw: true, ring });
        // 由本圖塊中部向東伸進下一塊，每隔數米一點。
        let line: Vec<[f64; 3]> =
            (0..=60).map(|i| [x0 + width / 2.0 + width * f64::from(i) / 40.0, 0.0, middle]).collect();
        block.claims.push(Claim { line, class: RoadClass::Rail, near: false, band: true, tunnel: false });
        let dir = crate::test_dir::TempDir::new();
        let (written, _) = block.write(&dir.path, &mut |_, _, _| {}).unwrap();
        let file =
            |x: u32, y: u32| dir.path.join(SURFACE_ZOOM.to_string()).join(x.to_string()).join(format!("{y}.pbf"));
        assert!(file(x, y).is_file());
        assert!(file(x + 1, y).is_file(), "the tile the band reaches into, nothing else in it");
        assert!(written >= 2);
    }

    #[test]
    fn a_hole_rounding_turned_round_goes_and_those_after_it_stay_holes() {
        let outline = shapes::rectangle(0, 0, 8000, 8000);
        let hole = |x: i32| turned(shapes::rectangle(x, 100, x + 200, 300));
        // 與外框同向的碎片，如取整後可能出現者。
        let sliver = shapes::rectangle(1000, 100, 1200, 300);
        let parts = vec![vec![outline, hole(100), sliver, hole(2000)]];
        let (_, rings) = polygon_stream(&parts, &|p: &Spot| [i64::from(p.x), i64::from(p.y)], 0.0, 0);
        assert_eq!(rings, 3);
    }

    #[test]
    fn an_outline_with_too_many_holes_for_the_map_is_cut_up() {
        let mut shape = vec![shapes::rectangle(0, 0, 100_000, 1000)];
        for i in 0..1000 {
            let x = 10 + i * 100;
            shape.push(turned(shapes::rectangle(x, 10, x + 50, 60)));
        }
        let parts = split_oversized(vec![shape]);
        assert!(parts.len() > 1);
        assert!(parts.iter().all(|shape| shape.len() <= RING_LIMIT));
        assert_eq!(parts.iter().map(|shape| shape.len() - 1).sum::<usize>(), 1000);
    }

    #[test]
    fn mercator_and_ground_of_round_trip() {
        for (x, z) in [(0.0, 0.0), (12_345.0, -67_890.0), (-500_000.0, 400_000.0)] {
            let [mx, my] = mercator(x, z);
            let [back_x, back_z] = ground_of(mx, my);
            assert!((back_x - x).abs() < 1e-6, "{x} -> {back_x}");
            assert!((back_z - z).abs() < 1e-6, "{z} -> {back_z}");
        }
        // 原點在世界座標正中。
        assert_eq!(mercator(0.0, 0.0), [0.5, 0.5]);
    }

    #[test]
    fn empty_inputs_stay_empty() {
        assert!(split_oversized(Vec::new()).is_empty());
        let (commands, rings) = polygon_stream(&[], &|p: &Spot| [i64::from(p.x), i64::from(p.y)], 0.0, 0);
        assert!(commands.is_empty() && rings == 0);
        assert!(line_stream(&[], &|p: &Spot| [i64::from(p.x), i64::from(p.y)]).is_none());
        let paving = Paving::default();
        assert!(paving.is_empty());
        assert!(!paving.reaches([0.0, 0.0, 100.0, 100.0]));
        let mut block = Block::new((0, 0), SURFACE_ZOOM);
        block.add(Shape { kind: Kind::Quiet, near: false, raw: true, ring: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]] });
        assert_eq!(block.shape_count(), 0);
    }

    #[test]
    fn quad_height_at_interpolates_and_falls_back() {
        let flat = [[0.0, 3.0, 0.0], [10.0, 3.0, 0.0], [10.0, 3.0, 10.0], [0.0, 3.0, 10.0]];
        assert_eq!(quad_height_at(&flat, 5.0, 5.0), 3.0);
        // 全部角重合時兩半皆退化，取平均。
        let degenerate = [[1.0, 2.0, 1.0], [1.0, 4.0, 1.0], [1.0, 6.0, 1.0], [1.0, 8.0, 1.0]];
        assert_eq!(quad_height_at(&degenerate, 1.0, 1.0), 5.0);
    }

    #[test]
    fn kind_names_are_the_tile_property_values() {
        assert_eq!(kind_name(Kind::Quiet), "quiet");
        assert_eq!(kind_name(Kind::Building), "building");
        assert_eq!(kind_name(Kind::Water), "water");
        assert_eq!(kind_name(Kind::Rail), "rail");
        assert_eq!(kind_name(Kind::Road(RoadClass::Local)), "road");
        assert_eq!(kind_name(Kind::Tunnel(RoadClass::Local)), "tunnel");
    }
}
