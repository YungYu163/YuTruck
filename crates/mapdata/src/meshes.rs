//! 建築物的真實形狀：取遊戲實際繪製的三角形，而不是把輪廓拉高到
//! 同一高度的柱體。模型的三角形保留在其形狀所站的地面範圍之內，
//! 高度以該地面為基準量度（地點的 prefab 站在自己的場地上），
//! 並在近距離格網上合併頂點；地標建築則原樣保留、足本細節。
//! 另外再在較粗的格網上合併一份，供遠距離繪製。
//!
//! 架在車道上方的屋頂（加油站、邊境檢查站的模型，或地點 prefab
//! 架空的部分）維持輪廓形式交回，方便駕駛室在車輛駛到其下時
//! 將它隱藏；其他建築架空的部分（例如體育場看台）則計入形狀。
//!
//! 每個模型的三角形只儲存一次（全圖逐個擺放計會有一億五千萬級，
//! 逐個模型只計一次則是五百萬級），放在 MODELS 子資料夾的獨立
//! 檔案；每個擺放記錄則放在其所屬圖磚的檔案。橋樑模型按道路
//! 繪製方式逐點擺放，其三角形直接寫入所屬圖磚的檔案。
//!
//! 模型檔案（小端序）：標記、座標單位（米，f32）、高出地面的
//! 最高點（米，f32）、細節層級數目（u32），以及每層的頂點數、
//! 索引數、每索引位元組數（各 u32）；其後每層先是頂點
//! （x、y、z 以單位計，各 i16），再是索引（三角形，u16 或 u32），
//! 每段補齊到 4 位元組。圖磚檔案（FILE_ZOOM 級）：標記、擺放
//! 記錄數與橋樑頂點數（各 u32）；擺放記錄（每條固定長度：模型
//! 編號 u32、在圖磚內的位置（每邊外加邊距，u16 各一）、朝向
//! （弧度，f32）、縮放（x、y、z，f32 各一）、上方道路容許的
//! 最高高度（厘米，u16；u16::MAX 代表上方無路）、旗標 u16），
//! 按模型編號排序；其後是橋樑三角形的頂點（圖磚內位置 u16
//! 各一、高度厘米 u16）。兩種檔案都經 gzip 壓縮。

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::buildings::{self, Building, Ground, Levels, Placement, PrefabLook, ShapePart};
use crate::files::GameFiles;
use crate::geometry::Point;
use crate::sea;
use crate::sector::Node;
use crate::surface::raised::Decks;
use crate::surface::tile;
use crate::world::{BuildingKind, BuildingModel};

/// 檔案所在的資料夾，位於圖磚資料夾之內。
pub const FOLDER: &str = "meshes";
/// 模型檔案的子資料夾，位於 FOLDER 之內。
pub const MODELS: &str = "models";
/// 擺放記錄按哪一級圖磚歸檔：每塊約兩公里寬。
pub const FILE_ZOOM: u8 = 14;
/// 擺放記錄或橋樑頂點可超出其圖磚多遠（以圖磚邊長為單位）：
/// 橋樑的三角形可以很長。
const TILE_MARGIN: f64 = 0.5;
const MODEL_TAG: u32 = u32::from_le_bytes(*b"WPM1");
const TILE_TAG: u32 = u32::from_le_bytes(*b"WPT1");
/// 一條擺放記錄的位元組數。
const ENTRY_BYTES: usize = 28;
/// 近距離時模型頂點合併的格網邊長（米）：一米。遠距離用較粗的一檔。
const NEAR_GRID: f32 = 1.0;
const FAR_GRID: f32 = 4.0;
/// 高出地面不超過此值的三角形視為貼地（米）：地板、鋪面、場地。
const GROUND_EPS: f32 = 0.05;
/// 橋樑的一個部件（以角點相連的三角形群）若不寬於此值
/// （米，包圍盒對角線），在上方道路之下整體保留：橋墩的角點
/// 在路邊之外，而同一模型在各處擺放時高度一致。
const PIECE_SPAN: f32 = 40.0;
/// 擺放記錄上方沒有道路時的高度上限標記。
const UNCAPPED: u16 = u16::MAX;

/// 一個要繪製的模型：建築物本身，或地點 prefab 的其中一個變體。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum ModelRef {
    Single(u64),
    PrefabVariant(u64, u64),
}

/// 取出模型編號（prefab 變體亦然）。
fn underlying_model(reference: ModelRef) -> u64 {
    match reference {
        ModelRef::Single(model) | ModelRef::PrefabVariant(model, _) => model,
    }
}

/// 一個模型準備好的成品，及其擺放記錄需要知道的資料。
struct PreparedModel {
    /// 模型編號（檔案名與擺放記錄引用）。
    slot: u32,
    /// 描出的形狀（輪廓與地面）。
    outline: buildings::ModelShape,
    /// 模型檔案是否已寫出：即它有站在地面上的三角形。
    has_file: bool,
    /// 橋樑的三角形（模型自身座標，遊戲原樣），供逐點擺放。
    bridge_tris: Option<Vec<[[f32; 3]; 3]>>,
}

/// 一條擺放記錄，如圖磚檔案中所存。
struct TileEntry {
    slot: u32,
    pos: [u16; 2],
    heading: f32,
    stretch: [f32; 3],
    ceiling: u16,
}

/// 一塊圖磚檔案的製作中狀態：擺放記錄，及橋樑頂點（圖磚內位置、高度）。
type TileBucket = (Vec<TileEntry>, Vec<[u16; 3]>);

/// write 的成果統計。
#[derive(Debug, Default)]
pub struct Written {
    pub models: usize,
    pub placings: usize,
    pub bridge_triangles: usize,
}

/// 點 (x, z) 是否在 rings 之內（輪廓連同其洞），以奇偶規則判定：
/// 落在奇數個環之內才算在內。
fn within_rings(rings: &[Vec<Point>], x: f32, z: f32) -> bool {
    rings.iter().filter(|ring| sea::contains(ring, [x, z])).count() % 2 == 1
}

/// 從 triangles 中挑出屬於 parts、並以地面為基準量度的部分：
/// 站在地面上的（以及架空的，除非 roofs 為假、即架在車道上的
/// 屋頂要留給輪廓），不包括貼地的（地板、鋪面）。地面之下的
/// 部分壓回地面。
fn grounded_triangles(
    triangles: &[[[f32; 3]; 3]],
    parts: &[ShapePart],
    levels: &Levels,
    roofs: bool,
) -> Vec<[[f32; 3]; 3]> {
    let relevant: Vec<&ShapePart> =
        parts.iter().filter(|part| roofs || part.bottom <= 0.0).collect();
    triangles
        .iter()
        .filter(|t| {
            let cx = (t[0][0] + t[1][0] + t[2][0]) / 3.0;
            let cz = (t[0][2] + t[1][2] + t[2][2]) / 3.0;
            relevant.iter().any(|part| within_rings(&part.rings, cx, cz))
        })
        .map(|t| t.map(|v| [v[0], v[1] - levels.at(v[0], v[2]), v[2]]))
        .filter(|t| t.iter().any(|v| v[1] > GROUND_EPS))
        .map(|t| t.map(|v| [v[0], v[1].max(0.0), v[2]]))
        .collect()
}

/// 把 triangles 的頂點在邊長 cell（米）的格網上合併：每格的頂點
/// 取其平均位置；退化成線或點、或重複出現的三角形略去。
/// cell 為 0（或負）時原樣交回。
fn weld_on_grid(triangles: &[[[f32; 3]; 3]], cell: f32) -> Vec<[[f32; 3]; 3]> {
    if cell <= 0.0 {
        return triangles.to_vec();
    }
    let cell_of = |v: [f32; 3]| v.map(|c| (c / cell).floor() as i32);
    // 每格累計座標總和與頂點數，之後取平均。
    let mut sums: HashMap<[i32; 3], ([f64; 3], f64)> = HashMap::new();
    for v in triangles.iter().flatten() {
        let entry = sums.entry(cell_of(*v)).or_insert(([0.0; 3], 0.0));
        for (sum, c) in entry.0.iter_mut().zip(v) {
            *sum += f64::from(*c);
        }
        entry.1 += 1.0;
    }
    let mut emitted = std::collections::HashSet::new();
    let mut out = Vec::new();
    for t in triangles {
        let cells = t.map(cell_of);
        if cells[0] == cells[1] || cells[1] == cells[2] || cells[0] == cells[2] {
            continue;
        }
        let mut canonical = cells;
        canonical.sort_unstable();
        if emitted.insert(canonical) {
            out.push(cells.map(|k| {
                let (sum, count) = sums[&k];
                sum.map(|c| (c / count) as f32)
            }));
        }
    }
    out
}

/// 把位元組向量補零到 4 的倍數長度。
fn pad_to_word(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// 一層細節量化後的頂點與索引：頂點去重，索引按三角形次序。
fn quantize_level(
    triangles: &[[[f32; 3]; 3]],
    unit: f32,
) -> (Vec<[i16; 3]>, Vec<u32>) {
    let mut lookup: HashMap<[i16; 3], u32> = HashMap::new();
    let mut vertices: Vec<[i16; 3]> = Vec::new();
    let mut indices: Vec<u32> = Vec::with_capacity(triangles.len() * 3);
    for v in triangles.iter().flatten() {
        let q = v.map(|c| (c / unit).round().clamp(-32767.0, 32767.0) as i16);
        let fresh = vertices.len() as u32;
        let at = *lookup.entry(q).or_insert_with(|| {
            vertices.push(q);
            fresh
        });
        indices.push(at);
    }
    (vertices, indices)
}

/// 組裝模型檔案的位元組：各細節層級，近的在前。
fn encode_model(levels: &[Vec<[[f32; 3]; 3]>], top: f32) -> Vec<u8> {
    let reach = levels
        .iter()
        .flatten()
        .flatten()
        .flatten()
        .fold(1.0f32, |most, c| most.max(c.abs()));
    let unit = (reach / f32::from(i16::MAX)).max(1.0 / 512.0);
    let mut header = Vec::new();
    let mut body = Vec::new();
    header.extend(MODEL_TAG.to_le_bytes());
    header.extend(unit.to_le_bytes());
    header.extend(top.to_le_bytes());
    header.extend((levels.len() as u32).to_le_bytes());
    for triangles in levels {
        let (vertices, indices) = quantize_level(triangles, unit);
        let wide = vertices.len() > usize::from(u16::MAX);
        header.extend((vertices.len() as u32).to_le_bytes());
        header.extend((indices.len() as u32).to_le_bytes());
        header.extend((if wide { 4u32 } else { 2 }).to_le_bytes());
        for v in &vertices {
            for c in v {
                body.extend(c.to_le_bytes());
            }
        }
        pad_to_word(&mut body);
        for &i in &indices {
            if wide {
                body.extend(i.to_le_bytes());
            } else {
                body.extend((i as u16).to_le_bytes());
            }
        }
        pad_to_word(&mut body);
    }
    header.extend(body);
    header
}

/// 以 gzip 壓縮位元組。
fn gzip_bytes(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(
        Vec::with_capacity(bytes.len() / 2),
        flate2::Compression::default(),
    );
    encoder.write_all(bytes)?;
    encoder.finish()
}

/// 地面上一點在 FILE_ZOOM 圖磚 (tile) 內的檔案座標。
fn tile_position(x: f64, z: f64, tile: [u32; 2]) -> [u16; 2] {
    let [mx, my] = tile::mercator(x, z);
    let side = f64::from(1u32 << FILE_ZOOM);
    let axis = |at: f64, index: u32| {
        ((at * side - f64::from(index) + TILE_MARGIN) / (1.0 + 2.0 * TILE_MARGIN) * 65535.0)
            .round()
            .clamp(0.0, 65535.0) as u16
    };
    [axis(mx, tile[0]), axis(my, tile[1])]
}

/// 把模型自身座標的一點按四元數 q（w, x, y, z）旋轉。
fn apply_quaternion(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let [w, x, y, z] = q;
    let t = [
        2.0 * (y * v[2] - z * v[1]),
        2.0 * (z * v[0] - x * v[2]),
        2.0 * (x * v[1] - y * v[0]),
    ];
    [
        v[0] + w * t[0] + y * t[2] - z * t[1],
        v[1] + w * t[1] + z * t[0] - x * t[2],
        v[2] + w * t[2] + x * t[1] - y * t[0],
    ]
}

/// 把橋樑三角形按 node 的位置與縮放擺到世界中，如其道路的繪製
/// 方式：每點高出地圖多少，按其高出最近道路多少計；不寬於
/// PIECE_SPAN 的部件若有道路在其上方，整體壓到路下。
/// 交回的每點為（x, z, 繪製高度）。
fn lay_bridge(
    triangles: &[[[f32; 3]; 3]],
    node: &Node,
    scale: [f32; 3],
    decks: &Decks,
) -> Vec<[[f32; 3]; 3]> {
    let origin = node.position.map(f64::from);
    let (quat, stretch) = (node.rotation.map(f64::from), scale.map(f64::from));
    let low = decks.low_at(node.position[0], node.position[2]).unwrap_or(node.position[1]);
    // 先把三角形按共用角點分組（部件）：座標量化到厘米作鍵。
    let corner_key = |v: &[f32; 3]| v.map(|c| (c * 100.0).round() as i32);
    let mut parent: Vec<usize> = (0..triangles.len()).collect();
    fn root_of(parent: &mut [usize], mut at: usize) -> usize {
        while parent[at] != at {
            parent[at] = parent[parent[at]];
            at = parent[at];
        }
        at
    }
    let mut first_seen: HashMap<[i32; 3], usize> = HashMap::new();
    for (index, t) in triangles.iter().enumerate() {
        for v in t {
            let other = *first_seen.entry(corner_key(v)).or_insert(index);
            let (a, b) = (root_of(&mut parent, index), root_of(&mut parent, other));
            parent[a] = b;
        }
    }
    // 逐點變換到世界座標，高度交由道路面決定。
    let world: Vec<[[f32; 3]; 3]> = triangles
        .iter()
        .map(|t| {
            t.map(|v| {
                let local = [
                    f64::from(v[0]) * stretch[0],
                    f64::from(v[1]) * stretch[1],
                    f64::from(v[2]) * stretch[2],
                ];
                let turned = apply_quaternion(quat, local);
                let (x, z) = ((origin[0] + turned[0]) as f32, (origin[2] + turned[2]) as f32);
                [x, z, decks.bridge_point(x, z, (origin[1] + turned[1]) as f32, Some(low))]
            })
        })
        .collect();
    // 每個部件的平面包圍盒。
    let mut boxes: HashMap<usize, [f32; 4]> = HashMap::new();
    for (index, t) in world.iter().enumerate() {
        let root = root_of(&mut parent, index);
        let b = boxes.entry(root).or_insert([f32::MAX, f32::MAX, f32::MIN, f32::MIN]);
        for v in t {
            *b = [b[0].min(v[0]), b[1].min(v[1]), b[2].max(v[0]), b[3].max(v[1])];
        }
    }
    // 小部件若有道路在其上方，記下整體高度上限。
    let ceilings: HashMap<usize, f32> = boxes
        .iter()
        .filter(|(_, b)| (b[2] - b[0]).hypot(b[3] - b[1]) < PIECE_SPAN)
        .filter_map(|(&root, b)| {
            let outline = [[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]];
            decks.over(&outline, node.position[1]).map(|top| (root, top))
        })
        .collect();
    world
        .iter()
        .enumerate()
        .filter_map(|(index, t)| {
            let root = root_of(&mut parent, index);
            let capped = t.map(|v| {
                [v[0], v[1], ceilings.get(&root).map_or(v[2], |top| v[2].min(*top))]
            });
            capped.iter().any(|v| v[2] > 0.0).then_some(capped)
        })
        .collect()
}

/// 一個擺放的處理結果。
enum PlacementOutcome {
    Empty,
    /// 橋樑的三角形，已擺到世界座標。
    BridgeTris(Vec<[[f32; 3]; 3]>),
    /// 建築物：維持輪廓的部分（架在車道上的屋頂），
    /// 以及它在所屬圖磚的擺放記錄。
    Building {
        outlines: Vec<Building>,
        entry: Option<([u32; 2], TileEntry)>,
    },
}

/// 上方道路高度上限換算成檔案中的厘米值；無路時為 UNCAPPED。
fn ceiling_cm(cap: Option<f32>) -> u16 {
    cap.map_or(UNCAPPED, |cap| {
        (cap.max(0.0) * 100.0).round().min(f32::from(UNCAPPED - 1)) as u16
    })
}

/// 處理一個擺放：其模型已按 prepared 準備好，models 供查種類，
/// decks 供查橋樑與上方道路。結果只依賴這些輸入，
/// 故各擺放可在建置執行緒上同時處理。
fn resolve_placement(
    placed: &Placement,
    prepared: &HashMap<ModelRef, PreparedModel>,
    models: &HashMap<u64, BuildingModel>,
    decks: &Decks,
) -> PlacementOutcome {
    let reference = match placed.prefab {
        Some(PrefabLook { variant, .. }) => ModelRef::PrefabVariant(placed.model, variant),
        None => ModelRef::Single(placed.model),
    };
    let Some(made) = prepared.get(&reference) else {
        return PlacementOutcome::Empty;
    };
    let [x, _, z] = placed.node.position;
    if let Some(triangles) = &made.bridge_tris {
        return PlacementOutcome::BridgeTris(lay_bridge(
            triangles,
            &placed.node,
            placed.scale,
            decks,
        ));
    }
    let kind = match reference {
        ModelRef::PrefabVariant(..) => BuildingKind::Building,
        ModelRef::Single(model) => {
            models.get(&model).map_or(BuildingKind::Building, |building| building.kind)
        }
    };
    // 地點 prefab 若沒有任何部分（例如只剩加油站的價錢牌），
    // 甚麼都不畫，更不會畫它的包圍盒。
    if matches!(reference, ModelRef::PrefabVariant(..)) && made.outline.parts.is_empty() {
        return PlacementOutcome::Empty;
    }
    let parts = buildings::place(&made.outline, &placed.node, placed.scale, kind, placed.uid);
    if parts.is_empty() {
        return PlacementOutcome::Empty;
    }
    let roofs_lifted =
        matches!(reference, ModelRef::PrefabVariant(..)) || kind == BuildingKind::Canopy;
    let mut cap: Option<f32> = None;
    let mut standing_parts = 0;
    let mut outlines = Vec::new();
    for part in parts {
        if part.kind == BuildingKind::Canopy && roofs_lifted {
            outlines.push(part);
            continue;
        }
        standing_parts += 1;
        if let Some(top) = part.rings.first().and_then(|ring| decks.over(ring, part.ground)) {
            cap = Some(cap.map_or(top, |cap| cap.min(top)));
        }
    }
    if standing_parts == 0 || !made.has_file {
        return PlacementOutcome::Building { outlines, entry: None };
    }
    let [w, _, y, _] = placed.node.rotation;
    let tile = tile::tile_of(f64::from(x), f64::from(z), FILE_ZOOM);
    let entry = TileEntry {
        slot: made.slot,
        pos: tile_position(f64::from(x), f64::from(z), tile),
        heading: 2.0 * y.atan2(w),
        stretch: placed.scale,
        ceiling: ceiling_cm(cap),
    };
    PlacementOutcome::Building { outlines, entry: Some((tile, entry)) }
}

/// write 各階段在整體進度中的起點，按各階段實際耗時比例劃分
/// （模型約八成三、擺放約一成、寫檔約百分之七）。
mod progress_share {
    pub const MODELS_DONE: f32 = 0.83;
    pub const PLACEMENTS_DONE: f32 = 0.925;
}

/// 每批同時處理多少個擺放，處理完才歸檔。
const PLACEMENT_BATCH: usize = 1 << 16;

/// 記下第一個發生的錯誤（多執行緒共用），其餘略去。
fn note_failure(slot: &std::sync::Mutex<Option<std::io::Error>>, error: std::io::Error) {
    slot.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert(error);
}

/// 把 placements 的模型與擺放記錄檔案寫到 dir 之下的 FOLDER：
/// 模型資料在 models、地點 prefab 在 prefab_models，
/// 橋樑按 decks 繪製其道路的方式擺放。維持輪廓的部分
/// （架空的屋頂）經 outlines 交回，作為其圖磚特徵
/// （與 decks 的貼合由呼叫方處理）。progress 為 0 到 1。
#[allow(clippy::too_many_arguments)]
pub fn write(
    placements: &[Placement],
    models: &HashMap<u64, BuildingModel>,
    prefab_models: &HashMap<u64, String>,
    files: &GameFiles,
    decks: &Decks,
    dir: &Path,
    outlines: &mut dyn FnMut(Building),
    progress: &mut dyn FnMut(f32),
) -> std::io::Result<Written> {
    let folder = dir.join(FOLDER);
    let model_dir = folder.join(MODELS);
    std::fs::create_dir_all(&model_dir)?;
    // 每個模型只做一次，按次序編號（同一地圖產出同一批檔案）。
    let mut wanted: Vec<(ModelRef, Option<[f32; 3]>)> = placements
        .iter()
        .map(|placed| match placed.prefab {
            Some(PrefabLook { variant, road }) => {
                (ModelRef::PrefabVariant(placed.model, variant), Some(road))
            }
            None => (ModelRef::Single(placed.model), None),
        })
        .collect();
    wanted.sort_by_key(|(reference, _)| *reference);
    wanted.dedup_by_key(|(reference, _)| *reference);
    // 一件工作：模型編號、引用、以及其 prefab 所站的道路。
    type Job = (u32, ModelRef, Option<[f32; 3]>);
    let jobs: Vec<Job> = wanted
        .into_iter()
        .enumerate()
        .map(|(id, (reference, road))| (id as u32, reference, road))
        .collect();
    // 同一 prefab 的各變體放在一起：模型只讀一次；相同顯示部件與
    // 道路組合的變體，描繪結果共用。
    let same_prefab = |a: &Job, b: &Job| {
        matches!(
            (a.1, b.1),
            (ModelRef::PrefabVariant(x, _), ModelRef::PrefabVariant(y, _)) if x == y
        )
    };
    let groups: Vec<&[Job]> = jobs.chunk_by(same_prefab).collect();
    let failed: std::sync::Mutex<Option<std::io::Error>> = std::sync::Mutex::new(None);
    let unseen = buildings::UnseenMaterials::default();
    // 每個模型在建置執行緒上逐個讀取與描繪（耗時長且不均），
    // 完成時逐個匯報進度。
    let models_done = &mut |done: f32| progress(progress_share::MODELS_DONE * done);
    let prepared: HashMap<ModelRef, PreparedModel> =
        crate::threads::in_order_telling(&groups, 1, |group| {
            let (path, landmark, bridge) = match group[0].1 {
                ModelRef::Single(model) => {
                    let Some(building) = models.get(&model) else {
                        return Vec::new();
                    };
                    (
                        building.path.as_str(),
                        building.kind == BuildingKind::Landmark,
                        buildings::is_bridge(&building.path),
                    )
                }
                ModelRef::PrefabVariant(model, _) => {
                    let Some(path) = prefab_models.get(&model) else {
                        return Vec::new();
                    };
                    (path.as_str(), false, false)
                }
            };
            let Some(pmg) = path
                .strip_suffix(".pmd")
                .and_then(|stem| files.read(&format!("{stem}.pmg")).ok().flatten())
            else {
                return Vec::new();
            };
            let Some(model_box) = buildings::model_box(&pmg) else {
                return Vec::new();
            };
            // 每種顯示部件與道路組合的成品：形狀、模型檔案位元組
            // （若有繪製）、或橋樑三角形。
            type Making =
                Option<(buildings::ModelShape, Option<Vec<u8>>, Option<Vec<[[f32; 3]; 3]>>)>;
            type Shown = (Option<Vec<bool>>, Option<[u32; 3]>);
            let mut making: HashMap<Shown, Making> = HashMap::new();
            let mut made = Vec::new();
            for &(id, reference, road) in *group {
                let variant = match reference {
                    ModelRef::Single(_) => 0,
                    ModelRef::PrefabVariant(_, variant) => variant,
                };
                let seen = buildings::seen_pieces(files, path, &pmg, variant, &unseen);
                let cache_key = (seen, road.map(|road| road.map(f32::to_bits)));
                let as_made = making.entry(cache_key).or_insert_with_key(|(seen, _)| {
                    let triangles = buildings::shown_triangles(&pmg, seen.as_deref())?;
                    let ground = match road {
                        Some(road) => Ground::Own(road),
                        None => Ground::Level,
                    };
                    if bridge {
                        let shape = buildings::ModelShape { model_box, parts: Vec::new() };
                        let cell = if landmark { 0.0 } else { NEAR_GRID };
                        return Some((shape, None, Some(weld_on_grid(&triangles, cell))));
                    }
                    let (parts, levels) = buildings::trace_levelled(&model_box, &triangles, ground);
                    let shape = buildings::ModelShape { model_box, parts };
                    // 架在車道上的屋頂留給輪廓：加油站、邊境檢查站、地點 prefab。
                    let roofs = !matches!(reference, ModelRef::PrefabVariant(..))
                        && models
                            .get(&underlying_model(reference))
                            .is_some_and(|building| building.kind != BuildingKind::Canopy);
                    let kept = grounded_triangles(&triangles, &shape.parts, &levels, roofs);
                    let near = weld_on_grid(&kept, if landmark { 0.0 } else { NEAR_GRID });
                    let far = weld_on_grid(&kept, FAR_GRID);
                    let top = near.iter().flatten().fold(0.0f32, |most, v| most.max(v[1]));
                    let bytes = if near.is_empty() {
                        None
                    } else {
                        match gzip_bytes(&encode_model(&[near, far], top)) {
                            Ok(bytes) => Some(bytes),
                            Err(error) => {
                                note_failure(&failed, error);
                                None
                            }
                        }
                    };
                    Some((shape, bytes, None))
                });
                let Some((shape, bytes, bridge_tris)) = as_made else {
                    continue;
                };
                if let Some(bytes) = bytes
                    && let Err(error) = std::fs::write(model_dir.join(format!("{id}.bin")), bytes)
                {
                    note_failure(&failed, error);
                }
                let (has_file, bridge_tris) = (bytes.is_some(), bridge_tris.clone());
                made.push((
                    reference,
                    PreparedModel { slot: id, outline: shape.clone(), has_file, bridge_tris },
                ));
            }
            made
        }, models_done)
        .into_iter()
        .flatten()
        .collect();
    progress(progress_share::MODELS_DONE);
    if let Some(error) = failed.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(error);
    }
    let mut tiles: BTreeMap<[u32; 2], TileBucket> = BTreeMap::new();
    let mut written = Written {
        models: prepared.values().filter(|made| made.has_file).count(),
        ..Written::default()
    };
    // 每個擺放在建置執行緒上處理（其部分站在何處、上方有否道路），
    // 再按 placements 的原次序歸檔，與逐個順序處理的結果逐位元組相同。
    crate::phases::mark("meshes: placements");
    let placed_progress = &mut |done: f32| {
        progress(
            progress_share::MODELS_DONE
                + (progress_share::PLACEMENTS_DONE - progress_share::MODELS_DONE) * done,
        )
    };
    // 逐批處理、逐批歸檔，不把全部擺放的結果（連橋樑三角形）同時留在記憶體。
    let batch_count = placements.len().div_ceil(PLACEMENT_BATCH).max(1);
    for (index, batch) in placements.chunks(PLACEMENT_BATCH).enumerate() {
        let told = &mut |done: f32| placed_progress((index as f32 + done) / batch_count as f32);
        let outcomes = crate::threads::in_order_telling(
            batch,
            64,
            |one| resolve_placement(one, &prepared, models, decks),
            told,
        );
        for outcome in outcomes {
            match outcome {
                PlacementOutcome::Empty => {}
                PlacementOutcome::BridgeTris(triangles) => {
                    // 每個三角形歸入其第一點所在的圖磚。
                    for t in triangles {
                        let tile = tile::tile_of(f64::from(t[0][0]), f64::from(t[0][1]), FILE_ZOOM);
                        let (_, vertices) = tiles.entry(tile).or_default();
                        for v in t {
                            let [u, w] = tile_position(f64::from(v[0]), f64::from(v[1]), tile);
                            vertices.push([u, w, (v[2] * 100.0).round().clamp(0.0, 65534.0) as u16]);
                        }
                        written.bridge_triangles += 1;
                    }
                }
                PlacementOutcome::Building { outlines: lifted, entry } => {
                    lifted.into_iter().for_each(&mut *outlines);
                    if let Some((tile, entry)) = entry {
                        tiles.entry(tile).or_default().0.push(entry);
                        written.placings += 1;
                    }
                }
            }
        }
    }
    progress(progress_share::PLACEMENTS_DONE);
    crate::phases::mark("meshes: files");
    // 每塊圖磚的檔案在建置執行緒上打包寫出（逐塊進行）；
    // 索引清單按圖磚次序。
    let tiles: Vec<([u32; 2], TileBucket)> = tiles
        .into_iter()
        .map(|(tile, (mut entries, vertices))| {
            entries.sort_by_key(|entry| entry.slot);
            (tile, (entries, vertices))
        })
        .collect();
    let files_done = &mut |done: f32| {
        progress(progress_share::PLACEMENTS_DONE + (1.0 - progress_share::PLACEMENTS_DONE) * done)
    };
    let emit = |(tile, (entries, vertices)): &([u32; 2], TileBucket)| {
        emit_tile(&folder, *tile, entries, vertices)
    };
    let put = crate::threads::in_order_telling(&tiles, 16, emit, files_done);
    put.into_iter().collect::<std::io::Result<()>>()?;
    let list: Vec<[u32; 2]> = tiles.iter().map(|(tile, _)| *tile).collect();
    std::fs::write(
        folder.join("index.json"),
        serde_json::to_vec(&list).map_err(std::io::Error::other)?,
    )?;
    progress(1.0);
    Ok(written)
}

/// 把一塊圖磚的擺放記錄與橋樑三角形寫到 folder 之下。
fn emit_tile(
    folder: &Path,
    tile: [u32; 2],
    entries: &[TileEntry],
    vertices: &[[u16; 3]],
) -> std::io::Result<()> {
    let mut bytes =
        Vec::with_capacity(12 + entries.len() * ENTRY_BYTES + vertices.len() * 6);
    bytes.extend(TILE_TAG.to_le_bytes());
    bytes.extend((entries.len() as u32).to_le_bytes());
    bytes.extend((vertices.len() as u32).to_le_bytes());
    for entry in entries {
        bytes.extend(entry.slot.to_le_bytes());
        bytes.extend(entry.pos[0].to_le_bytes());
        bytes.extend(entry.pos[1].to_le_bytes());
        bytes.extend(entry.heading.to_le_bytes());
        for s in entry.stretch {
            bytes.extend(s.to_le_bytes());
        }
        bytes.extend(entry.ceiling.to_le_bytes());
        bytes.extend(0u16.to_le_bytes());
    }
    for v in vertices {
        for c in v {
            bytes.extend(c.to_le_bytes());
        }
    }
    pad_to_word(&mut bytes);
    let path = folder.join(tile[0].to_string());
    std::fs::create_dir_all(&path)?;
    std::fs::write(path.join(format!("{}.bin", tile[1])), gzip_bytes(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x0: f32, z0: f32, x1: f32, z1: f32) -> Vec<Point> {
        vec![[x0, z0], [x1, z0], [x1, z1], [x0, z1]]
    }

    #[test]
    fn standing_triangles_are_kept_and_flat_ones_dropped() {
        let part = ShapePart { rings: vec![square(0.0, 0.0, 10.0, 10.0)], bottom: 0.0, top: 8.0 };
        let wall = [[1.0, 0.0, 1.0], [9.0, 0.0, 1.0], [9.0, 8.0, 1.0]];
        let floor = [[1.0, 0.0, 1.0], [9.0, 0.0, 1.0], [9.0, 0.0, 9.0]];
        let outside = [[20.0, 0.0, 20.0], [29.0, 0.0, 20.0], [29.0, 8.0, 20.0]];
        let below = [[1.0, -3.0, 2.0], [9.0, -3.0, 2.0], [9.0, 2.0, 2.0]];
        let model_box = buildings::ModelBox { min: [0.0, -3.0, 0.0], max: [30.0, 8.0, 30.0] };
        let levels = Levels::new(&model_box, &[], Ground::Level);
        let kept = grounded_triangles(&[wall, floor, outside, below], &[part], &levels, false);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0], wall);
        // 地面之下的部分壓回地面。
        assert_eq!(kept[1][0][1], 0.0);
        assert_eq!(kept[1][2][1], 2.0);
    }

    #[test]
    fn roof_over_lanes_stays_an_outline() {
        let roof = ShapePart { rings: vec![square(0.0, 0.0, 10.0, 10.0)], bottom: 4.5, top: 6.0 };
        let face = [[1.0, 5.0, 1.0], [9.0, 5.0, 1.0], [9.0, 6.0, 1.0]];
        let model_box = buildings::ModelBox { min: [0.0, 0.0, 0.0], max: [10.0, 6.0, 10.0] };
        let levels = Levels::new(&model_box, &[], Ground::Level);
        assert!(grounded_triangles(&[face], std::slice::from_ref(&roof), &levels, false).is_empty());
        // 體育場看台架在地面之上：計入形狀。
        assert_eq!(grounded_triangles(&[face], &[roof], &levels, true).len(), 1);
    }

    #[test]
    fn welding_keeps_each_surviving_triangle_once() {
        let a = [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 4.0, 0.0]];
        let tiny = [[0.1, 0.1, 0.1], [0.2, 0.1, 0.1], [0.2, 0.2, 0.1]];
        let kept = weld_on_grid(&[a, a, tiny], 1.0);
        assert_eq!(kept.len(), 1);
        assert_eq!(weld_on_grid(&[a, tiny], 0.0).len(), 2);
    }

    #[test]
    fn model_file_reads_back_as_written() {
        let t = [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 4.0, 0.0]];
        let bytes = encode_model(&[vec![t, t], vec![t]], 4.0);
        let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        assert_eq!(word(0), MODEL_TAG);
        assert_eq!(word(12), 2);
        // 近：3 頂點、6 索引、每索引 2 位元組；遠：3、3、2。
        assert_eq!(
            [word(16), word(20), word(24), word(28), word(32), word(36)],
            [3, 6, 2, 3, 3, 2]
        );
        let unit = f32::from_le_bytes(bytes[4..8].try_into().unwrap());
        let x = i16::from_le_bytes(bytes[40 + 6..40 + 8].try_into().unwrap());
        assert!((f32::from(x) * unit - 4.0).abs() < 0.01);
    }

    #[test]
    fn boundary_cases_behave() {
        // 空輸入與非正格網。
        assert!(weld_on_grid(&[], 1.0).is_empty());
        let t = [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 4.0, 0.0]];
        assert_eq!(weld_on_grid(&[t], -1.0), vec![t]);
        // 單位四元數不改變向量。
        assert_eq!(apply_quaternion([1.0, 0.0, 0.0, 0.0], [3.0, -2.0, 5.0]), [3.0, -2.0, 5.0]);
        // 洞內的點不算在輪廓之內，洞外而輪廓內則算。
        let rings = vec![square(0.0, 0.0, 10.0, 10.0), square(4.0, 4.0, 6.0, 6.0)];
        assert!(within_rings(&rings, 2.0, 2.0));
        assert!(!within_rings(&rings, 5.0, 5.0));
        assert!(!within_rings(&rings, 20.0, 20.0));
        // 高度上限換算：無路、負值與超上限。
        assert_eq!(ceiling_cm(None), UNCAPPED);
        assert_eq!(ceiling_cm(Some(-1.0)), 0);
        assert_eq!(ceiling_cm(Some(1_000.0)), UNCAPPED - 1);
        assert_eq!(ceiling_cm(Some(4.5)), 450);
    }
}
