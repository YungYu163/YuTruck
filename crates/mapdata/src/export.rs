//! 地圖匯出：把已掛載的遊戲資料（本體、DLC 與地圖 MOD）整理成駕駛室地圖
//! 直接取用的成品，寫進呼叫端指定的資料夾。
//!
//! 成品佈局如下：
//! - `tiles-<時間戳>/{z}/{x}/{y}.pbf`：向量磚塊，同一資料夾內另放路牌圖集、
//!   `places.json`、`countries.json`、路線圖與表面磚塊；
//! - `map.json`：清單（manifest），記錄磚塊資料夾、縮放級別、範圍、起始位置、
//!   地名標籤，以及這份地圖的來源（`source`，由呼叫端給定，決定日後是否重建）。
//!
//! 每次匯出都用一個新的磚塊資料夾，舊資料夾在新清單寫好後才逐步清理，
//! 因此正在顯示上一份地圖的畫面不會中途失去磚塊。清單永遠最後寫入，
//! 寫入途中被讀到也只會看到上一份完整的清單。

use std::cell::Cell;
use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

use crate::area::{self, Bounds, Counts};
use crate::buildings;
use crate::countries;
use crate::dlc;
use crate::files::{FileError, GameFiles};
use crate::landmarks;
use crate::locale::Strings;
use crate::meshes;
use crate::no_entry;
use crate::routing;
use crate::sea::SeaOptions;
use crate::sector::ItemData;
use crate::signs;
use crate::surface;
use crate::tiles::{self, TileOptions};
use crate::token::{string_to_token, token_to_string};
use crate::world::{self, Map, MapError, Prefabs};
use crate::world_picture::{self, WorldPicture};

// ---------------------------------------------------------------------------
// 固定參數
// ---------------------------------------------------------------------------

/// 沒有貨車可跟隨時（瀏覽器、companion 畫面）地圖的起始城市。
/// 選本體遊戲必有的城市，保證每位玩家的地圖都找得到：ETS2 用加來（Calais），
/// ATS 用三藩市（San Francisco）——地圖正中央會隨擁有的州而變，可能落在
/// 無人荒漠。地圖上找不到該城市時，改以地圖範圍的中心為起點。
fn start_city(map: &str) -> &'static str {
    if map == "usa" {
        "san_francisc"
    } else {
        "calais"
    }
}

/// 全圖找海時用的網格邊長（米）。夠細才貼得住海岸線，夠粗才讓全圖網格
/// 放得進記憶體（格數以千萬計）。
const WHOLE_MAP_SEA_CELL: f32 = 20.0;

/// 表面磚塊放在磚塊資料夾內的子資料夾名稱。
const SURFACE_FOLDER: &str = "surface";

/// 新匯出完成後，舊磚塊資料夾至少保留多久（秒）：一天。
/// 期間內仍在顯示舊地圖的畫面不會被抽走磚塊。
const KEEP_TILES_SECONDS: u64 = 24 * 60 * 60;

/// 世界圖（遊戲自帶的世界海陸圖）寫在磚塊資料夾內的檔名。
const WORLD_FILE: &str = "world.json";

// ---------------------------------------------------------------------------
// 匯出選項與回報型別
// ---------------------------------------------------------------------------

/// 一次匯出的全部輸入。
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// 要匯出的地圖：`europe`（本體加 DLC 與改動它的 MOD），
    /// 或某個獨立地圖 MOD 自己的地圖名稱。
    pub map: String,
    /// 地名採用的語言（例如 `tr_tr`）；`None` 表示用地名本身的語言。
    pub language: Option<String>,
    /// 只匯出某城市周圍的範圍（城市 id 與半徑，米），供開發除錯用。
    pub around: Option<(String, f32)>,
    /// 這份地圖由什麼建成（呼叫端自訂內容），原樣存進 `map.json`，
    /// 日後靠它判斷是否需要重建。
    pub source: Option<serde_json::Value>,
    /// SDK 遊戲時間所在的時區（分鐘）；`None` 表示遊戲本身的時區（ETS2）。
    /// 供駕駛室時鐘使用（寫進 `countries.json` 的 `base`）。
    /// 這不算「建成來源」的一部分：舊地圖沒有此值，即視為 ETS2。
    pub game_zone: Option<i32>,
    /// 海的判定方式：`true` 時每個空位看最近的是陸是海
    /// （`SeaOptions::nearest`，ATS 用，內陸一路到地圖邊緣都是陸地）；
    /// `false` 時看連到地圖邊緣的區域（ETS2 用）。
    pub sea_by_nearest: bool,
    /// 遊戲地圖 DLC 守衛清單（dlc.rs 的 `read_guards`，讀自遊戲執行檔，ATS 用），
    /// 用來只畫玩家擁有的內容；`None` 表示整張地圖照畫（ETS2 的守衛未知）。
    pub dlc_guards: Option<Vec<String>>,
    /// 停止旗標（可由另一條執行緒設定）：匯出在下一個檢查點以
    /// [`ExportError::Stopped`] 結束並釋放所持資源。正在寫的地圖不受影響，
    /// 因為清單最後才寫。
    pub stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// 呼叫端略過的內容（讀不到檔案的地圖 MOD），以 `leftOut` 與地圖一併
    /// 寫進 `map.json`。必須同批寫入：若另寫一個檔案，寫入失敗會拖垮已建好的
    /// 地圖，兩步之間中斷又會令略過記錄遺失。
    pub left_out: Option<serde_json::Value>,
    /// 把每一片塗色水體都留到全部陸地就緒後才一次畫出，
    /// 如同水體遲到時重畫整張圖的做法（見 [`Counts::water_late`]），
    /// 而不是每片水體在它上方的陸地畫完便立即畫。記憶體用多些，成品相同。
    /// 供差分測試比對兩種畫法的位元組是否一致。
    pub water_held: bool,
}

/// 匯出進到哪一步。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub stage: Stage,
    /// 整體完成比例，0 到 1。
    pub done: f32,
    /// 地圖規模，只在開始繪製時附帶一次（繪製的記憶體用量隨它增長）。
    pub size: Option<MapSize>,
}

/// 待繪地圖的規模：物件數、道路伸展範圍
/// （min x、min z、max x、max z，米），以及其上找海網格的格數與格邊長（米）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapSize {
    pub items: usize,
    pub extent: [f32; 4],
    pub sea_cells: u64,
    pub sea_cell: f32,
}

/// 匯出的大階段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// 讀地圖的 sector 與定義。
    Reading,
    /// 把道路、路口、水體與陸地畫成形狀。
    Drawing,
    /// 把形狀切成磚塊並寫出。
    Tiles,
    Done,
}

/// 進度條上每一步的起點（佔整體的比例），按各步實測耗時分配
/// （本體地圖與 ProMods 的量測結果）。companion 的進度條以
/// [`share::READING`]、[`share::TILES`]、[`share::SAVING`]
/// 作為其階段的終點，改動數值前要一併核對那邊。
/// 某一步的工作量大變時應重新量測，不要憑感覺調整。
pub mod share {
    /// 定義與水體材質，由 0 起；其後讀 sector。
    pub const SECTORS: f32 = 0.005;
    /// sector 讀完之處，亦是 [`super::Stage::Reading`] 的終點；
    /// 其後處理地標、國家、DLC、字串與路線網。
    pub const READING: f32 = 0.03;
    /// 表面（surface 模組：路口排序、區塊處理）。
    pub const SURFACES: f32 = 0.035;
    /// 路牌圖集與世界圖。
    pub const SIGNS: f32 = 0.761;
    /// 區域繪製（area 模組：物件、水體、海、陸地、地點）。
    pub const AREA: f32 = 0.762;
    /// 水面上的架高道路、建築落點、標籤、地點與禁止進入標誌。
    pub const TAIL: f32 = 0.875;
    /// 切磚塊（[`super::Stage::Tiles`] 由此起）。
    pub const TILES: f32 = 0.881;
    /// 建築的真實形狀（meshes 模組）。
    pub const MESHES: f32 = 0.902;
    /// 牆體建築定位與建築磚塊。
    pub const BUILDING_TILES: f32 = 0.994;
    /// 圖集、地點、國家、路線圖與清單寫出，舊磚塊清理（主機端稱之為「儲存」）。
    pub const SAVING: f32 = 0.996;
}

/// 區域因水體遲到而重畫時（[`Counts::water_late`]），進度條的位置。
/// 重讀、重畫與其後各步，按各自耗時比例分享 [`share::TAIL`] 之後的
/// 剩餘進度，保證進度不倒退（主機端亦不會把較低的值傳下去）。
#[derive(Clone, Copy)]
enum Again {
    /// 重讀 sector 的進度（0 到 1）。
    Reading(f32),
    /// 重畫區域的進度（0 到 1）。
    Area(f32),
    /// 重畫之後的步驟；位置以「若沒有重畫、原本應在的比例」給定。
    After,
}

impl Again {
    /// 換算成進度條上的實際比例。`done` 只對 [`Again::After`] 有意義。
    fn bar_position(self, done: f32) -> f32 {
        // 三段工作的權重：重讀、重畫、以及 TAIL 之後原本剩下的部分。
        let reread = share::READING - share::SECTORS;
        let redraw = share::TAIL - share::AREA;
        let rest = 1.0 - share::TAIL;
        let total = reread + redraw + rest;
        let elapsed = match self {
            Again::Reading(fraction) => reread * fraction,
            Again::Area(fraction) => reread + redraw * fraction,
            Again::After => reread + redraw + (done - share::TAIL).max(0.0),
        };
        share::TAIL + (1.0 - share::TAIL) * elapsed / total
    }
}

/// 某一步在進度條上的位置：沒有重畫時用原定比例，
/// 重畫過則按 [`Again::After`] 的換算壓進剩餘進度。
fn bar_place(redrawn: bool, done: f32) -> f32 {
    if redrawn {
        Again::After.bar_position(done)
    } else {
        done
    }
}

/// 進度回報器：把階段與比例轉交呼叫端的回呼，
/// 地圖規模只附在知道它之後的第一次回報上，之後不再重複。
struct Reporter<F: FnMut(Progress)> {
    sink: F,
    pending_size: Cell<Option<MapSize>>,
}

impl<F: FnMut(Progress)> Reporter<F> {
    fn new(sink: F) -> Self {
        Reporter { sink, pending_size: Cell::new(None) }
    }

    /// 記下地圖規模，下一次回報時一併送出。
    fn announce_size(&self, size: MapSize) {
        self.pending_size.set(Some(size));
    }

    fn tell(&mut self, stage: Stage, done: f32) {
        let size = self.pending_size.take();
        (self.sink)(Progress { stage, done, size });
    }
}

// ---------------------------------------------------------------------------
// 匯出結果與錯誤
// ---------------------------------------------------------------------------

/// 一次匯出做出了什麼。
#[derive(Debug)]
pub struct Summary {
    pub items: usize,
    pub counts: Counts,
    pub tiles: usize,
    /// 只有開闊海面的磚塊數目，這些磚塊不寫出（見 tiles 模組的 `SeaTiles`）。
    pub sea_tiles: usize,
    pub places: usize,
    /// 磚塊資料夾名稱（位於輸出資料夾之內）。
    pub folder: String,
    /// 讀不到圖像而略過的路牌。
    pub missing_signs: Vec<String>,
    /// 國家時區讀不到的原因（如有）；地圖照建，駕駛室時鐘改顯示遊戲時間。
    pub time_zones_unread: Option<String>,
    /// 架起的建築數目（buildings 模組）。
    pub buildings: usize,
    /// 遊戲的世界圖與地圖的吻合程度（world_picture 模組：道路節點落在
    /// 圖上海面之外的比例），以及是否採用了它（吻合度達
    /// [`world_picture::FITS`]）；`None` 表示沒有檢查
    /// （世界落在海中的地圖如 ETS2，或不知道圖的擺放位置）。
    pub world: Option<(f32, bool)>,
    /// 因玩家未擁有而略過的內容（dlc 模組：守衛對應的 DLC、未擁有的州）；
    /// `None` 表示整張地圖照畫（未給 [`Options::dlc_guards`]）。
    pub not_owned: Option<dlc::Dropped>,
    /// 讀不到或看不懂的定義與 prefab 描述；它們定義的東西不會出現在地圖上
    /// （見 [`GameFiles::note_unread`]）。
    pub unread: crate::files::Unread,
}

#[derive(Debug)]
pub enum ExportError {
    Files(FileError),
    Map(MapError),
    /// 地圖沒有道路（它的 sector 一個都沒有掛載）。
    Empty(String),
    /// 要求的城市不在地圖上。
    UnknownCity(String),
    Io(std::io::Error),
    /// 被呼叫端叫停（見 [`Options::stop`]）。
    Stopped,
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Files(error) => write!(f, "{error}"),
            Self::Map(error) => write!(f, "{error}"),
            Self::Empty(map) => write!(f, "the map {map} has no roads"),
            Self::UnknownCity(city) => write!(f, "{city} isn't on the map"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Stopped => f.write_str("stopped"),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<FileError> for ExportError {
    fn from(error: FileError) -> Self {
        Self::Files(error)
    }
}

impl From<MapError> for ExportError {
    fn from(error: MapError) -> Self {
        Self::Map(error)
    }
}

impl From<std::io::Error> for ExportError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

// ---------------------------------------------------------------------------
// 世界圖（遊戲自帶的海陸圖）轉換
// ---------------------------------------------------------------------------

/// 地圖上全部道路節點的地面座標，用來核對世界圖是否對得上這張地圖。
fn road_points(map: &world::Map) -> impl Iterator<Item = [f32; 2]> + '_ {
    map.items
        .iter()
        .filter_map(|item| match &item.data {
            ItemData::Road { start_node, end_node, .. } => Some([*start_node, *end_node]),
            _ => None,
        })
        .flatten()
        .filter_map(|uid| map.nodes.get(&uid))
        .map(|node| [node.position[0], node.position[2]])
}

/// 把一串地面座標轉成經緯度並首尾相接成環，座標四捨五入到小數後五位
/// （世界圖的像素本身沒有更細的精度，寫再多位也是假的）。
fn closed_ring(points: &[[f32; 2]]) -> Vec<[f64; 2]> {
    let mut ring: Vec<[f64; 2]> = Vec::with_capacity(points.len() + 1);
    for point in points {
        let [lng, lat] = area::to_lng_lat(*point);
        ring.push([(lng * 1e5).round() / 1e5, (lat * 1e5).round() / 1e5]);
    }
    if let Some(&first) = ring.first() {
        ring.push(first);
    }
    ring
}

/// 世界圖的海面寫成駕駛室用的 GeoJSON（`kind` 為 `sea`），
/// 經緯度與磚塊同一套，畫在駕駛室地面的上方。
fn world_json(world: &WorldPicture) -> serde_json::Value {
    let mut polygons: Vec<Vec<Vec<[f64; 2]>>> = Vec::new();
    for shape in world.sea_shapes(world.placement.scale).iter() {
        let mut polygon = vec![closed_ring(&shape.outline)];
        for hole in &shape.holes {
            polygon.push(closed_ring(hole));
        }
        polygons.push(polygon);
    }
    let feature = json!({ "type": "Feature", "properties": { "kind": "sea" }, "geometry": { "type": "MultiPolygon", "coordinates": polygons } });
    json!({ "type": "FeatureCollection", "features": [feature] })
}

/// 世界圖在駕駛室地圖上的位置：`[west, south, east, north]`，度。
fn world_bounds(world: &WorldPicture) -> [f64; 4] {
    let [x0, z0, x1, z1] = world.bounds();
    let [west, north] = area::to_lng_lat([x0, z0]);
    let [east, south] = area::to_lng_lat([x1, z1]);
    [west, south, east, north]
}

/// 世界圖陸地被截斷的位置（world_picture 模組的 `cut`），換成駕駛室地圖的
/// `[west, south, east, north]`（度），沒有截斷的一邊為 `null`；
/// 駕駛室鏡頭停在這些邊界之內。
fn world_cut(world: &WorldPicture) -> [Option<f64>; 4] {
    let [min_x, min_z, max_x, max_z] = world.cut();
    let lng_of = |x: f32| area::to_lng_lat([x, 0.0])[0];
    let lat_of = |z: f32| area::to_lng_lat([0.0, z])[1];
    [min_x.map(lng_of), max_z.map(lat_of), max_x.map(lng_of), min_z.map(lat_of)]
}

// ---------------------------------------------------------------------------
// 地圖比例與 sector 來源記錄
// ---------------------------------------------------------------------------

/// 地圖 `map` 的城市間比例（世界比 GPS 給的距離縮小了多少倍），
/// 讀自 `/map/<map>.mbd`：ETS2 的 europe 是 19，ATS 的 usa 是 20
/// （檔案 0x3c 處的一個 float，其後是城市數 3）。
/// 檔案不存在或數值不合理時回 `None`。
pub fn world_scale(files: &GameFiles, map: &str) -> Option<f32> {
    let mbd = files.read(&format!("map/{map}.mbd")).ok()??;
    scale_in(&mbd)
}

/// 從 `.mbd` 內容取出比例，合理範圍 1 到 100。
fn scale_in(mbd: &[u8]) -> Option<f32> {
    let bytes: [u8; 4] = mbd.get(0x3c..0x40)?.try_into().ok()?;
    let scale = f32::from_le_bytes(bytes);
    if (1.0..=100.0).contains(&scale) {
        Some(scale)
    } else {
        None
    }
}

/// 分層加載的來源記錄：每個 sector 檔案來自哪個掛載來源，
/// 日後差異層靠它確切知道地圖 MOD 覆蓋了基礎層的哪些 sector，不用猜。
/// 只記名稱，不記路徑。
fn sector_layers(files: &GameFiles, map: &str) -> serde_json::Value {
    let dir = format!("/map/{map}");
    let mut sectors = serde_json::Map::new();
    if let Ok(list) = files.list(&dir) {
        for file in list {
            let is_sector = file.ends_with(".base") || file.ends_with(".aux") || file.ends_with(".data");
            if !is_sector {
                continue;
            }
            let from = files
                .source(&format!("{dir}/{file}"))
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            sectors.insert(file, json!(from));
        }
    }
    let (overridden, buffer) = sector_diff(&sectors);
    json!({ "sectors": sectors, "diff": { "overridden": overridden, "buffer": buffer } })
}

/// 由 sector 來源表算出差異清單：來源不是本體封存檔的 sector
/// 即被 MOD 覆蓋的（差異）sector；它們周圍八個鄰居是邊界緩衝，
/// 重算差異層時必須一併重算，其餘可直接複用基礎層。
/// 在真正信任磚塊複用之前，先把這份清單記錄下來核實。
/// 回傳（被覆蓋的 sector 檔名，緩衝 sector 名稱），兩者皆已排序。
fn sector_diff(sectors: &serde_json::Map<String, serde_json::Value>) -> (Vec<String>, Vec<String>) {
    let mut overridden: Vec<String> = Vec::new();
    let mut buffer: BTreeSet<String> = BTreeSet::new();
    for (file, from) in sectors {
        let from = from.as_str().unwrap_or_default();
        let from_base_game =
            from.is_empty() || from.starts_with("base") || from.starts_with("dlc") || from == "core.scs";
        if from_base_game {
            continue;
        }
        overridden.push(file.clone());
        if let Some((x, y)) = sector_coord(file) {
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if dx != 0 || dy != 0 {
                        buffer.insert(format!("sec{:+05}{:+05}", x + dx, y + dy));
                    }
                }
            }
        }
    }
    overridden.sort();
    (overridden, buffer.into_iter().collect())
}

/// 由 sector 檔名（`sec+0001-0002.base` 一類）取出其格座標。
fn sector_coord(name: &str) -> Option<(i32, i32)> {
    let stem = name.strip_prefix("sec")?.split('.').next()?;
    let (x, y) = stem.split_at(5);
    match (x.parse(), y.parse()) {
        (Ok(x), Ok(y)) => Some((x, y)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 範圍與位置的小工具
// ---------------------------------------------------------------------------

/// 某城市在地圖上的區域中心，以城市 id 查（例如 `calais`）；
/// 同一城市有多塊區域時取面積最大的一塊。不在地圖上回 `None`。
fn city_centre(map: &Map, city: &str) -> Option<[f32; 2]> {
    let token = string_to_token(city)?;
    let candidates = map.items.iter().filter_map(|item| match &item.data {
        ItemData::City { city, width, height, .. } if *city == token => {
            Some((width * height, [item.bounds[0] + width / 2.0, item.bounds[1] + height / 2.0]))
        }
        _ => None,
    });
    widest_centre(candidates)
}

/// 在（面積，中心）候選中取面積最大者的中心；面積相同時取最後一個。
fn widest_centre(candidates: impl Iterator<Item = (f32, [f32; 2])>) -> Option<[f32; 2]> {
    candidates.max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, centre)| centre)
}

/// 地圖道路與路口伸展到的範圍；一條道路都沒有時回 `None`。
fn road_extent(map: &Map) -> Option<Bounds> {
    let rects = map
        .items
        .iter()
        .filter(|item| matches!(item.data, ItemData::Road { .. } | ItemData::Prefab { .. }))
        .map(|item| [item.bounds[0], item.bounds[1], item.bounds[2], item.bounds[3]]);
    union_of(rects)
}

/// 一串矩形（min x、min z、max x、max z）的聯集範圍；空集合回 `None`。
fn union_of(rects: impl Iterator<Item = [f32; 4]>) -> Option<Bounds> {
    let mut extent = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    let mut any = false;
    for rect in rects {
        any = true;
        extent[0] = extent[0].min(rect[0]);
        extent[1] = extent[1].min(rect[1]);
        extent[2] = extent[2].max(rect[2]);
        extent[3] = extent[3].max(rect[3]);
    }
    if any {
        Some(Bounds(extent))
    } else {
        None
    }
}

/// 決定這次匯出的範圍與找海網格邊長：
/// 指定城市時取城市周圍的圓形範圍（網格用預設邊長），
/// 否則取全圖道路伸展到的範圍。不留邊距——四周一圈空地會把地圖
/// 邊緣的每個缺口都連成同一個區域、與海相通。
fn pick_bounds(map: &Map, options: &Options) -> Result<(Bounds, f32), ExportError> {
    match &options.around {
        Some((city, radius)) => {
            let centre = city_centre(map, city).ok_or_else(|| ExportError::UnknownCity(city.clone()))?;
            Ok((Bounds::around(centre, *radius), SeaOptions::default().cell))
        }
        None => {
            let extent = road_extent(map).ok_or_else(|| ExportError::Empty(options.map.clone()))?;
            Ok((extent, WHOLE_MAP_SEA_CELL))
        }
    }
}

/// 範圍之上找海網格的格數（寬高各向上取整，負值當零）。
fn sea_grid_cells(bounds: [f32; 4], cell: f32) -> u64 {
    let [x0, z0, x1, z1] = bounds;
    let across = ((x1 - x0) / cell).ceil().max(0.0) as u64;
    let down = ((z1 - z0) / cell).ceil().max(0.0) as u64;
    across * down
}

// ---------------------------------------------------------------------------
// 匯出主流程
// ---------------------------------------------------------------------------

/// 把 `options.map` 由 `files` 匯出到 `out`，沿途以 `progress` 回報進度。
///
/// 流程分四段，順序不可隨意調換：先讀定義、sector 與附屬資料；
/// 再畫表面、區域與建築落點；然後切磚塊與建築模型；
/// 最後寫附屬檔案、清單，並清理舊磚塊資料夾。
/// 各段內部的並行由各模組自行負責（流水線與多執行緒在那邊），
/// 這裡只負責編排、進度換算與停止檢查——改動呼叫順序或
/// 合併步驟都可能令並行退化或成品位元組改變。
pub fn export(
    files: &GameFiles,
    options: &Options,
    out: &Path,
    progress: &mut dyn FnMut(Progress),
) -> Result<Summary, ExportError> {
    let mut reporter = Reporter::new(progress);
    reporter.tell(Stage::Reading, 0.0);

    // ---- 讀取：定義、水體材質、sector ----
    crate::phases::mark("definitions");
    let mut definitions = world::load_definitions(files)?;
    crate::phases::mark("water materials");
    surface::find_water(files, &mut definitions);

    let stop = options.stop.clone().unwrap_or_default();
    let stopped = || stop.load(std::sync::atomic::Ordering::Relaxed);

    crate::phases::mark("sectors");
    reporter.tell(Stage::Reading, share::SECTORS);
    let mut game_map = world::load_drawn_map_telling(files, &options.map, &definitions, &mut |done| {
        reporter.tell(Stage::Reading, share::SECTORS + (share::READING - share::SECTORS) * done)
    })?;
    if stopped() {
        return Err(ExportError::Stopped);
    }

    // ---- 讀取的尾段：地標、國家與時區、擁有權、地名字串 ----
    // 遊戲本身沒有地標資料夾時，現在落點已知，補挑地標（landmarks 模組）。
    crate::phases::mark("landmarks, countries, DLCs, strings");
    landmarks::pick(&mut game_map, &options.map, &mut definitions, files);

    // 每處屬於哪個國家及其時區，供駕駛室時鐘用（countries 模組）。
    // 時區讀不到就略過（時鐘改顯示遊戲時間），絕不因時鐘拖垮整張地圖。
    let mut countries = countries::grid(game_map.nodes.values());
    let time_zones_unread = match countries::time_zones(files) {
        Ok((zones, areas)) => {
            countries.zones = zones;
            countries.areas = areas;
            countries.base = options.game_zone;
            None
        }
        Err(error) => Some(error.to_string()),
    };

    // 只保留玩家擁有的內容：守衛對應的 DLC、擁有的州（dlc 模組）。
    let owned = match &options.dlc_guards {
        Some(guards) => Some(dlc::Owned::read(files, guards)?),
        None => None,
    };
    let not_owned = owned.as_ref().map(|owned| dlc::keep_owned(&mut game_map, owned, &countries));

    let strings = match &options.language {
        Some(language) => Strings::load(files, language)?,
        None => Strings::default(),
    };
    let item_count = game_map.items.len();

    // ---- 範圍定案，規模隨下一次回報送出 ----
    let (bounds, cell) = pick_bounds(&game_map, options)?;
    let [x0, z0, x1, z1] = bounds.0;
    reporter.announce_size(MapSize {
        items: item_count,
        extent: bounds.0,
        sea_cells: sea_grid_cells(bounds.0, cell),
        sea_cell: cell,
    });
    reporter.tell(Stage::Drawing, share::READING);
    // 呼叫端收到規模後可在繪製建立大網格之前叫停。
    if stopped() {
        return Err(ExportError::Stopped);
    }

    let mut prefabs = Prefabs::new(files, &definitions);

    // 自家路線規劃用的路線網（routing 模組），稍後寫在磚塊旁邊。
    crate::phases::mark("route network");
    let route_graph = routing::build_telling(&game_map, &definitions, &mut prefabs, files, &mut |done| {
        reporter.tell(Stage::Drawing, share::READING + (share::SURFACES - share::READING) * done)
    })?
    .with_scale(world_scale(files, &options.map).unwrap_or(routing::DEFAULT_SCALE));

    // ---- 開新的磚塊資料夾，標記為未完成 ----
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    let tiles_folder = format!("tiles-{stamp}");
    let tiles_dir = out.join(&tiles_folder);
    // 寫入期間以標記檔標示未完成（見 `UNFINISHED`），整份寫好才除標記；
    // 本次匯出若走不到那一步，資料夾會被放棄清理，被強制結束留下的
    // 則由下一次匯出在這裡清理。舊清單指名的資料夾永遠不碰。
    remove_unfinished(out, previous_tiles(out).as_deref());
    std::fs::create_dir_all(&tiles_dir)?;
    std::fs::write(tiles_dir.join(UNFINISHED), b"")?;
    let unfinished = Unfinished(Some(tiles_dir.clone()));
    let surfaces_dir = tiles_dir.join(SURFACE_FOLDER);
    std::fs::create_dir_all(&surfaces_dir)?;

    // ---- 繪製：表面、路牌、世界圖、區域 ----
    crate::phases::mark("surfaces");
    let surfaces = surface::write(files, &definitions, &game_map, bounds.0, &surfaces_dir, &stop, None, &mut |done| {
        reporter.tell(Stage::Drawing, share::SURFACES + (share::SIGNS - share::SURFACES) * done)
    })?;
    if stopped() {
        return Err(ExportError::Stopped);
    }

    // 道路編號牌：圖像取自遊戲，拼成一張圖集。
    crate::phases::mark("signs, world picture");
    let shared_cache = out.parent().map(|maps| maps.join("shared-cache"));
    let (sprite, missing_signs) = signs::sprite_shared(files, &signs::road_signs(&game_map), shared_cache.as_deref());

    // 世界圖只用於世界不落在海中的地圖：海面受它約束，範圍之外的海與
    // 邊緣外的陸地由駕駛室補畫（world_picture 模組），前提是它對得上
    // 這張地圖的道路。
    let picture = if options.sea_by_nearest { WorldPicture::read(files, &options.map)? } else { None };
    let world_fit = picture.as_ref().map(|picture| picture.fits(road_points(&game_map)));
    let world = picture
        .filter(|_| world_fit.is_some_and(|fit| fit >= world_picture::FITS))
        .map(std::sync::Arc::new);
    let sea_options = SeaOptions { cell, nearest: options.sea_by_nearest, world: world.clone(), ..SeaOptions::default() };

    crate::phases::mark("area");
    let mut drawn = area::export(
        &mut game_map,
        &definitions,
        &surfaces,
        &route_graph,
        &strings,
        &mut prefabs,
        &sprite.signs,
        bounds,
        sea_options.clone(),
        !options.water_held,
        &stop,
        &mut |done| reporter.tell(Stage::Drawing, share::AREA + (share::TAIL - share::AREA) * done),
    )
    .ok_or(ExportError::Stopped)?;

    // 水體遲到：某片塗色水體的陸地在它畫好之後才出現（其伸展範圍被低估）。
    // 整張地圖重讀（繪製已放棄其地形資料）並以「全部水體留到最後」重畫，
    // 這種畫法一向正確。先放棄第一份地圖再重讀，免得兩份同時佔記憶體；
    // 重讀與重畫的進度照常回報，亦可叫停。
    let mut redrawn = false;
    if drawn.counts.water_late {
        drop(drawn);
        drop(game_map);
        redrawn = true;
        crate::phases::mark("area again (water late)");
        game_map = world::load_drawn_map_telling(files, &options.map, &definitions, &mut |done| {
            reporter.tell(Stage::Drawing, Again::Reading(done).bar_position(0.0))
        })?;
        if stopped() {
            return Err(ExportError::Stopped);
        }
        // 與第一次相同：只保留當時挑中的地標（重讀會帶回全部候選），
        // 未擁有的內容同樣略過。
        landmarks::keep_picked(&mut game_map, &definitions);
        if let Some(owned) = &owned {
            dlc::keep_owned(&mut game_map, owned, &countries);
        }
        drawn = area::export(
            &mut game_map,
            &definitions,
            &surfaces,
            &route_graph,
            &strings,
            &mut prefabs,
            &sprite.signs,
            bounds,
            sea_options,
            false,
            &stop,
            &mut |done| reporter.tell(Stage::Drawing, Again::Area(done).bar_position(0.0)),
        )
        .ok_or(ExportError::Stopped)?;
        drawn.counts.water_late = true;
    }

    // ---- 繪製尾段：架高道路、建築落點、標籤與地點 ----
    reporter.tell(Stage::Drawing, bar_place(redrawn, share::TAIL));
    crate::phases::mark("raised over water");
    let sea_grid = &drawn.sea;
    let water_marked = surface::raised::mark_water(&surfaces_dir, &|x, z| sea_grid.water_at(x, z), &stop, &mut |done| {
        reporter.tell(Stage::Drawing, bar_place(redrawn, share::TAIL + (share::TILES - share::TAIL) * 0.3 * done))
    })?;
    if !water_marked {
        return Err(ExportError::Stopped);
    }
    // 海的網格到此用完，立即釋放，不留到切磚塊。
    drop(drawn.sea);

    // 建築落點先記下，待其他磚塊寫好釋放後再逐幢架起。
    reporter.tell(Stage::Drawing, bar_place(redrawn, share::TAIL + (share::TILES - share::TAIL) * 0.3));
    crate::phases::mark("building placements");
    let mut placements = buildings::placements(&game_map, &definitions.buildings, bounds.0);
    // 地點自身的建築（其 prefab 的一部分），同樣架起，免得看起來扁平。
    placements.extend(buildings::prefab_placements(&game_map, &mut prefabs, bounds.0));
    // 由結構套件的牆體拼成的建築。
    reporter.tell(Stage::Drawing, bar_place(redrawn, share::TAIL + (share::TILES - share::TAIL) * 0.45));
    crate::phases::mark("structure buildings");
    let walled = buildings::structure_buildings(&game_map, &definitions.structure_sets, files, bounds.0);

    crate::phases::mark("labels, places");
    let map_centre = [(x0 + x1) / 2.0, (z0 + z1) / 2.0];
    let start_at = if options.around.is_some() {
        map_centre
    } else {
        city_centre(&game_map, start_city(&options.map)).unwrap_or(map_centre)
    };

    // 地名標籤，連同本地化名稱（如有）。
    let mut labels: Vec<serde_json::Value> = Vec::with_capacity(drawn.labels.len());
    for label in &drawn.labels {
        let mut entry =
            json!({ "name": label.name, "kind": label.kind, "at": area::to_lng_lat(label.at), "population": label.population });
        if let Some(localized) = &label.localized {
            entry["localized"] = json!(localized);
        }
        labels.push(entry);
    }

    // 玩家可被導航到的地點：附遊戲 GPS 認定的地圖節點（uid 超出 2^53，
    // 故用十六進位字串），以及以玩家語言寫的所屬城市名。
    let city_name = |city: u64| {
        let city = definitions.cities.get(&city)?;
        let localized = city.localized.as_deref().and_then(|text| strings.resolve(text));
        Some(localized.unwrap_or(&city.name).to_owned())
    };
    let mut places: Vec<serde_json::Value> = Vec::with_capacity(drawn.destinations.len());
    for place in &drawn.destinations {
        let mut entry = json!({ "kind": place.kind, "at": area::to_lng_lat(place.at), "node": format!("{:x}", place.node) });
        if let Some(also) = place.also {
            entry["also"] = json!(format!("{also:x}"));
        }
        if let Some(name) = &place.name {
            entry["name"] = json!(name);
        }
        if let Some(localized) = &place.localized {
            entry["localized"] = json!(localized);
        }
        if let Some(city) = place.city.and_then(city_name) {
            entry["city"] = json!(city);
        }
        // 城市 id（存檔用的名稱），供玩家的車庫與總部對照。
        if let Some(id) = place.city.and_then(token_to_string) {
            entry["cityId"] = json!(id);
        }
        places.push(entry);
    }

    // 隱藏道路入口的禁止進入標誌，地點已知後才算得出哪些入口要標。
    let reached: HashSet<u64> = drawn.destinations.iter().flat_map(|place| [Some(place.node), place.also]).flatten().collect();
    reporter.tell(Stage::Drawing, bar_place(redrawn, share::TAIL + (share::TILES - share::TAIL) * 0.8));
    crate::phases::mark("no-entry signs");
    let no_entry_signs = no_entry::signs(&game_map, &definitions, &mut prefabs, &reached);
    drawn.features.extend(no_entry_signs.iter().map(|&at| area::no_entry_feature(at)));
    let counts = drawn.counts;
    let traffic_lights = drawn.traffic_lights;
    let speed_cameras = drawn.speed_cameras;
    // 紅綠燈診斷計數：設定檔分類分佈與逐車道排除數，寫在清單旁邊，
    // 實機對照覆蓋率時傳回此檔即可，不必翻磚塊資料夾。
    let semaphore = &definitions.semaphore_diagnostics;
    // 分段合併：單一 json! 欄位過多會令宏展開超 recursion limit。
    let mut traffic_light_diagnostics = json!({});
    for chunk in [
        json!({
            "profiles": semaphore.profiles,
            "baseProfiles": semaphore.base_profiles,
            "variantOnlyProfiles": semaphore.variant_only_profiles,
            "ambiguousProfiles": semaphore.ambiguous_profiles,
            "inheritedTypeProfiles": semaphore.inherited_type_profiles,
            "typeCounts": semaphore.type_counts,
            "semaphoreCurves": counts.semaphore_curves,
            "includedModelOnly": counts.semaphore_model_only,
            "includedPhase": counts.semaphore_phase,
            "phaseProfiles": counts.semaphore_phase_profiles,
        }),
        json!({
            "phaseProfileDetails": semaphore.phase_profile_details,
            "phaseIsolatedDropped": counts.semaphore_phase_isolated,
            "phasePrefabs": counts.semaphore_phase_prefabs,
            "typedPrefabs": counts.semaphore_typed_prefabs,
            "phaseUnsignedRetained": counts.semaphore_phase_unsigned,
            "phaseSignCounts": counts.semaphore_phase_sign_counts,
            "typedSignCounts": counts.semaphore_typed_sign_counts,
            "phaseSignalModel": {"false": counts.semaphore_phase_signal_model[0], "true": counts.semaphore_phase_signal_model[1]},
            "typedSignalModel": {"false": counts.semaphore_typed_signal_model[0], "true": counts.semaphore_typed_signal_model[1]},
            "phaseOffsetMedianM": counts.phase_offset_median,
        }),
        json!({
            "snappedToRoadside": counts.traffic_light_snapped,
            "fallbackRoadside": counts.traffic_light_fallback,
            "typedOffsetMedianM": counts.typed_offset_median,
            "excludedBarrier": counts.semaphore_barrier,
            "excludedOther": counts.semaphore_other,
            "excludedMissingProfile": counts.semaphore_missing,
            "otherProfiles": counts.semaphore_other_profiles,
            "otherProfileDetails": semaphore.other_profile_details,
            "missingProfiles": counts.semaphore_missing_profiles,
            "phaseVariants": counts.semaphore_phase_variants,
        }),
        json!({
            "typedVariants": counts.semaphore_typed_variants,
            "phaseParts": counts.semaphore_phase_parts,
            "phaseClassRetained": counts.semaphore_phase_class_retained,
            "phaseClassDropped": counts.semaphore_phase_class_dropped,
            "typedGivewayDropped": counts.semaphore_typed_giveway_dropped,
            "typedUkCombos": counts.semaphore_typed_uk_combos,
            "phasePrefabParts": counts.semaphore_phase_prefab_parts,
            "typedParts": counts.semaphore_typed_parts,
            "materialSamples": counts.semaphore_materials,
            "exitDuplicatesDropped": counts.semaphore_exit_duplicates,
            "laneOffsetKnown": counts.traffic_light_lane_offset,
            "trafficLights": counts.traffic_lights,
            "speedCameras": counts.speed_cameras,
            "modelSignCameras": counts.model_sign_cameras,
            "speedCameraSources": counts.speed_camera_sources,
        }),
    ] {
        if let (Some(target), serde_json::Value::Object(source)) =
            (traffic_light_diagnostics.as_object_mut(), chunk)
        {
            target.extend(source);
        }
    }
    // 行車線探針診斷：道路外觀的左右車道數與逐條車道中心分佈，
    // 加每種佈局的路段數與樣本中點（經緯度），供實機對照語意
    // （單向/雙向、分隔、英國靠左、ProMods 一致性）。證明前不畫虛線。
    let lane_diagnostics = {
        use std::collections::BTreeMap;
        let mut looks: BTreeMap<String, usize> = BTreeMap::new();
        for look in definitions.road_looks.values() {
            *looks
                .entry(format!(
                    "{} L{} R{} offset{} centres{:?}",
                    look.class.name(),
                    look.left_lanes,
                    look.right_lanes,
                    look.offset,
                    &look.lane_centres[..look.lane_centre_count as usize]
                ))
                .or_default() += 1;
        }
        let mut segments: BTreeMap<String, usize> = BTreeMap::new();
        let mut samples: BTreeMap<String, Vec<serde_json::Value>> = BTreeMap::new();
        for item in &game_map.items {
            let ItemData::Road { look, start_node, end_node, .. } = &item.data else { continue };
            let Some(look) = definitions.road_looks.get(look) else { continue };
            let key = format!("{} L{} R{}", look.class.name(), look.left_lanes, look.right_lanes);
            *segments.entry(key.clone()).or_default() += 1;
            let bucket = samples.entry(key).or_default();
            if bucket.len() < 5 {
                if let (Some(start), Some(end)) = (game_map.nodes.get(start_node), game_map.nodes.get(end_node)) {
                    let mid = [
                        (start.position[0] + end.position[0]) / 2.0,
                        (start.position[2] + end.position[2]) / 2.0,
                    ];
                    bucket.push(json!(area::to_lng_lat(mid)));
                }
            }
        }
        json!({ "looks": looks, "segments": segments, "samples": samples })
    };
    drop(game_map);
    reporter.tell(Stage::Tiles, bar_place(redrawn, share::TILES));

    // ---- 切磚塊：一般磚塊、建築模型、建築磚塊 ----
    let previous_folder = previous_tiles(out);
    let tile_options = TileOptions::default();
    // 只有開闊海面的磚塊不寫出（駕駛室在那裡直接給海面，見 tiles 模組）。
    let sea_tiles = tiles::SeaTiles::default();

    crate::phases::mark("tiles");
    let tile_count = tiles::write_tiles(drawn.features, tile_options, &tiles_dir, Some(&sea_tiles), &mut |done| {
        reporter.tell(Stage::Tiles, bar_place(redrawn, share::TILES + (share::MESHES - share::TILES) * done));
    })?;

    // 建築以真實形狀寫進各自的檔案（meshes 模組）；仍只留輪廓的
    // （車道上的屋頂、結構套件的大廳）則進磚塊的建築圖層。
    let mut raised = Vec::new();
    let mut add_raised = |mut building: buildings::Building| {
        surfaces.decks.fit(&mut building);
        if building.height > building.base {
            raised.push(area::building_feature(&building));
        }
    };
    crate::phases::mark("meshes");
    let shaped = meshes::write(
        &placements,
        &definitions.buildings,
        &definitions.prefab_models,
        files,
        &surfaces.decks,
        &tiles_dir,
        &mut add_raised,
        &mut |done| {
            reporter.tell(Stage::Tiles, bar_place(redrawn, share::MESHES + (share::BUILDING_TILES - share::MESHES) * done))
        },
    )?;
    drop(placements);
    crate::phases::mark("walled buildings fitted");
    walled.into_iter().for_each(add_raised);
    let building_count = raised.len() + shaped.placings;

    let append_options = TileOptions { append: true, ..tile_options };
    crate::phases::mark("building tiles");
    tiles::write_tiles(raised, append_options, &tiles_dir, Some(&sea_tiles), &mut |done| {
        reporter.tell(
            Stage::Tiles,
            bar_place(redrawn, share::BUILDING_TILES + (share::SAVING - share::BUILDING_TILES) * done),
        )
    })?;
    let sea_listed = sea_tiles.write(&tiles_dir)?;

    // ---- 附屬檔案與清單 ----
    // 路牌圖集放在磚塊旁邊，MapLibre 以 `signs` 或 `signs@2x` 取用
    // （索引檔給出每張圖的像素比例）。
    crate::phases::mark("sheets, places, countries, route graph, manifest");
    let sign_index = serde_json::to_vec(&sprite.index).map_err(std::io::Error::other)?;
    for name in ["signs", "signs@2x"] {
        std::fs::write(tiles_dir.join(format!("{name}.png")), &sprite.png)?;
        std::fs::write(tiles_dir.join(format!("{name}.json")), &sign_index)?;
    }
    reporter.tell(Stage::Tiles, bar_place(redrawn, share::SAVING));

    let [west, north] = area::to_lng_lat([x0, z0]);
    let [east, south] = area::to_lng_lat([x1, z1]);
    let manifest = json!({
        "map": options.map,
        // `null` 表示讀不到（駕駛室改用 ETS2 的比例）。
        "scale": world_scale(files, &options.map),
        "minzoom": tile_options.min_zoom,
        "maxzoom": tile_options.max_zoom,
        "bounds": [west, south, east, north],
        "centre": area::to_lng_lat(start_at),
        "tiles": tiles_folder,
        // 只有開闊海面而未寫出的磚塊：其清單位置，駕駛室據此給海面磚塊。
        "seaTiles": sea_listed.then(|| format!("{tiles_folder}/{}", tiles::SEA_INDEX)),
        "surfaces": format!("{tiles_folder}/{SURFACE_FOLDER}"),
        // 真實形狀的建築（meshes 模組）。
        "meshes": format!("{tiles_folder}/{}", meshes::FOLDER),
        "signs": "signs",
        "language": options.language,
        "labels": labels,
        "places": format!("{tiles_folder}/places.json"),
        "trafficLights": format!("{tiles_folder}/traffic-lights.json"),
        "countries": format!("{tiles_folder}/countries.json"),
        // 世界圖：其檔案（海面）、位置與陸地截斷處；沒有時為 `null`，
        // 駕駛室便在地圖四周都畫海。
        "world": world.as_ref().map(|world| json!({ "file": format!("{tiles_folder}/{WORLD_FILE}"), "bounds": world_bounds(world), "cut": world_cut(world) })),
        "layers": sector_layers(files, &options.map),
        "source": options.source,
        "leftOut": options.left_out,
    });
    std::fs::write(tiles_dir.join("places.json"), serde_json::to_vec(&places).map_err(std::io::Error::other)?)?;
    // 紅綠燈位置：燈柱座標（經緯度，圖標位置）、停車線座標、行車
    // 方向（地面單位向量，沿路線距離提醒分方向用），以及車道綁定
    // laneDir（受管曲線精確方向，聚合不平均）與 laneOffset（停車線
    // 相對入口節點線的橫向偏移、右正，量不到為 null；符號即行車側，
    // 英國靠左為負）。車道索引拿不到，不匯出假值。
    // GeoJSON FeatureCollection：地圖圖層直供此檔（不經瓦片入磚），
    // 沿路線膠囊讀同一檔還原停車線與方向。
    let mut light_features: Vec<serde_json::Value> = traffic_lights.iter().map(|light| json!({
            "type": "Feature",
            "geometry": { "type": "Point", "coordinates": area::to_lng_lat(light.at) },
            "properties": {
                "dir": light.direction,
                "stop": area::to_lng_lat(light.stop),
                "laneDir": light.lane_dir,
                "laneOffset": light.lane_offset,
            },
        })).collect();
    // 測速點併入同一 GeoJSON（kind 區分）：免新增清單欄位與載入鏈，
    // 顯示層按 kind 分流；dir 為方向軸，符號未證實。
    light_features.extend(speed_cameras.iter().map(|camera| json!({
        "type": "Feature",
        "geometry": { "type": "Point", "coordinates": area::to_lng_lat(camera.at) },
        "properties": { "kind": "speed-camera", "dir": camera.dir },
    })));
    let lights = json!({ "type": "FeatureCollection", "features": light_features });
    std::fs::write(
        tiles_dir.join("traffic-lights.json"),
        serde_json::to_vec(&lights).map_err(std::io::Error::other)?,
    )?;
    std::fs::write(
        out.join("lane-diagnostics.json"),
        serde_json::to_vec_pretty(&lane_diagnostics).map_err(std::io::Error::other)?,
    )?;
    std::fs::write(
        out.join("traffic-light-diagnostics.json"),
        serde_json::to_vec_pretty(&traffic_light_diagnostics).map_err(std::io::Error::other)?,
    )?;
    if let Some(world) = &world {
        std::fs::write(tiles_dir.join(WORLD_FILE), world_json(world).to_string())?;
    }
    std::fs::write(tiles_dir.join("countries.json"), countries.to_json().to_string())?;
    let mut route_file = std::io::BufWriter::new(std::fs::File::create(tiles_dir.join(routing::FILE))?);
    route_graph.write(&mut route_file)?;
    std::io::Write::flush(&mut route_file)?;
    drop(route_graph);

    // 磚塊資料夾至此完整，除去未完成標記；清單最後整份寫入並改名就位，
    // 期間載入地圖的一方只會看到上一份清單。
    unfinished.done()?;
    publish_manifest(out, &manifest)?;

    // 舊磚塊資料夾清理：上一份清單指名的、以及最近一天內的都保留，
    // 仍在顯示舊地圖的畫面（連續多次匯出時）不會失去磚塊。
    crate::phases::mark("old tile sets");
    sweep_old_tile_sets(out, &tiles_folder, previous_folder.as_deref(), stamp);
    crate::phases::mark("done");
    reporter.tell(Stage::Done, 1.0);

    Ok(Summary {
        items: item_count,
        counts,
        tiles: tile_count,
        sea_tiles: sea_tiles.len(),
        places: places.len(),
        folder: tiles_folder,
        missing_signs,
        time_zones_unread,
        buildings: building_count,
        world: world_fit.map(|fit| (fit, world.is_some())),
        not_owned,
        unread: files.unread(),
    })
}

/// 清單整份寫到暫存檔再改名就位，讀取一方永遠只看到完整的一份。
fn publish_manifest(out: &Path, manifest: &serde_json::Value) -> Result<(), ExportError> {
    let partial = out.join("map.json.partial");
    std::fs::write(&partial, serde_json::to_vec(manifest).map_err(std::io::Error::other)?)?;
    std::fs::rename(&partial, out.join("map.json"))?;
    Ok(())
}

/// 清理舊磚塊資料夾：名稱為 `tiles` 或 `tiles-<時間戳>` 者，
/// 但本次的 `current`、上一份清單指名的 `previous`，
/// 以及 `now` 之前一天內建成的，一律保留。
fn sweep_old_tile_sets(out: &Path, current: &str, previous: Option<&str>, now: u64) {
    let entries = match std::fs::read_dir(out) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_tile_set = name == "tiles" || name.starts_with("tiles-");
        if !is_tile_set || name == current || Some(name.as_str()) == previous {
            continue;
        }
        let made = name.strip_prefix("tiles-").and_then(|made| made.parse::<u64>().ok()).unwrap_or(0);
        let recent = now.saturating_sub(made) < KEEP_TILES_SECONDS;
        if !recent {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

// ---------------------------------------------------------------------------
// 清單讀取與磚塊資料夾生命週期
// ---------------------------------------------------------------------------

/// 讀 `out` 內的清單；不存在或內容不是合法 JSON 時回 `None`。
fn read_manifest(out: &Path) -> Option<serde_json::Value> {
    let bytes = std::fs::read(out.join("map.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// `out` 內已有匯出的建成來源（清單的 `source`），如有。
pub fn built_from(out: &Path) -> Option<serde_json::Value> {
    let manifest = read_manifest(out)?;
    manifest.get("source").filter(|source| !source.is_null()).cloned()
}

/// 上一份匯出的清單指名的磚塊資料夾（清單未指名時為舊稱 `tiles`）。
fn previous_tiles(out: &Path) -> Option<String> {
    let manifest = read_manifest(out)?;
    let named = manifest.get("tiles").and_then(|tiles| tiles.as_str()).unwrap_or("tiles");
    Some(named.to_owned())
}

/// 磚塊資料夾寫入期間放的標記檔名。
/// 不改名資料夾本身：內含數萬檔案的資料夾很容易被正在讀其中一個檔案的
/// 程序（如防毒軟件）鎖住，一個小標記檔則很少。
const UNFINISHED: &str = ".unfinished";

/// 正在寫入的磚塊資料夾守衛：被丟棄時整個資料夾一併清理，
/// 除非先呼叫 [`Unfinished::done`] 表示已寫完整。
struct Unfinished(Option<PathBuf>);

impl Unfinished {
    /// 資料夾已完整：除去標記並保留資料夾。
    /// 標記可能正被其他程序持有，故隔一陣重試數次。
    fn done(mut self) -> std::io::Result<()> {
        let dir = self.0.take().expect("a folder being written");
        let mark = dir.join(UNFINISHED);
        // 共嘗試十一次，失敗之間相隔 200 毫秒。
        for attempt in 0..11 {
            match std::fs::remove_file(&mark) {
                Ok(()) => return Ok(()),
                Err(error) if attempt == 10 => {
                    // 標記除不掉：視作本次匯出失敗，資料夾隨守衛一併清理。
                    self.0 = Some(dir);
                    return Err(error);
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
            }
        }
        unreachable!("the last attempt returns")
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// 清理 `out` 內未寫完的磚塊資料夾（帶標記檔者；被強制結束的匯出
/// 無法清理自己留下的）。清單指名的 `named` 永遠不碰——
/// 不能只憑一個標記就刪掉正在使用的地圖。
fn remove_unfinished(out: &Path, named: Option<&str>) {
    let entries = match std::fs::read_dir(out) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let abandoned = name.starts_with("tiles-")
            && Some(name.as_str()) != named
            && entry.path().join(UNFINISHED).exists();
        if abandoned {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

// ---------------------------------------------------------------------------
// 測試
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unfinished_tile_folder_is_let_go_and_a_finished_one_kept() {
        let out = crate::test_dir::TempDir::new();
        let folder = |name: &str, marked: bool| {
            let dir = out.path.join(name);
            std::fs::create_dir_all(dir.join("14")).unwrap();
            std::fs::write(dir.join("14").join("1.pbf"), b"tile").unwrap();
            if marked {
                std::fs::write(dir.join(UNFINISHED), b"").unwrap();
            }
            dir
        };
        // 被強制結束留下的、清單指名的（帶標記也不刪）、以及完整的一份。
        let (left, named, whole) = (folder("tiles-1", true), folder("tiles-2", true), folder("tiles-3", false));
        remove_unfinished(&out.path, Some("tiles-2"));
        assert!(!left.exists() && named.exists() && whole.exists());
        // 失敗的匯出清理自己的資料夾；完成的保留，標記除去。
        let failed = folder("tiles-4", true);
        drop(Unfinished(Some(failed.clone())));
        assert!(!failed.exists());
        let done = folder("tiles-5", true);
        Unfinished(Some(done.clone())).done().unwrap();
        assert!(done.join("14").join("1.pbf").exists() && !done.join(UNFINISHED).exists());
    }

    #[test]
    fn after_the_area_drawn_again_the_bar_goes_on_up_to_the_end() {
        // 重畫的每一步，以及其後的步驟：進度只升不降，由區域終點走到 1。
        let steps = [
            Again::Reading(0.0).bar_position(0.0),
            Again::Reading(1.0).bar_position(0.0),
            Again::Area(0.5).bar_position(0.0),
            Again::Area(1.0).bar_position(0.0),
            Again::After.bar_position(share::TAIL),
            Again::After.bar_position(share::TILES),
            Again::After.bar_position(share::SAVING),
            Again::After.bar_position(1.0),
        ];
        assert!(steps.windows(2).all(|pair| pair[0] <= pair[1]), "{steps:?}");
        assert_eq!((steps[0], steps[7]), (share::TAIL, 1.0));
        // 各步比例由小到大排列。
        let order = [
            share::SECTORS,
            share::READING,
            share::SURFACES,
            share::SIGNS,
            share::AREA,
            share::TAIL,
            share::TILES,
            share::MESHES,
            share::BUILDING_TILES,
            share::SAVING,
        ];
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]) && order[9] < 1.0);
    }

    #[test]
    fn reads_the_maps_scale_from_its_mbd() {
        // ETS2 `europe.mbd` 與 ATS `usa.mbd` 的尾段：比例、城市數 3、最後一字節。
        let mbd = |scale: [u8; 4]| {
            let mut file = vec![0u8; 0x38];
            file.extend([0xde, 0xc0, 0xc0, 0xb2]);
            file.extend(scale);
            file.extend([0x00, 0x00, 0x40, 0x40, 0x01]);
            file
        };
        assert_eq!(scale_in(&mbd([0x00, 0x00, 0x98, 0x41])), Some(19.0));
        assert_eq!(scale_in(&mbd([0x00, 0x00, 0xa0, 0x41])), Some(20.0));
        // 太短，或該處沒有比例。
        assert_eq!(scale_in(&[0u8; 0x30]), None);
        assert_eq!(scale_in(&mbd([0, 0, 0, 0])), None);
    }

    /// 真實地圖的一個區域以三種方式完整建成，位元組須完全相同
    /// （`same_map` 比對），進度只升不降並走到 1：
    /// 一般方式（玩家建圖的樣子）；全部執行緒與區塊同時工作
    /// （companion 的加速準備）；全部塗色水體留到最後
    /// （水體遲到時重畫的樣子）。
    /// `YESTPLAY_AREA=<安裝資料夾>=<地圖>=<城市>`：選海邊城市，
    /// 同時覆蓋塗色水體與海（例如 `europe=calais`）。
    #[test]
    #[ignore = "builds a real map's area: YESTPLAY_AREA"]
    fn a_citys_area_built_end_to_end_is_the_same_however_its_work_is_shared() {
        let _turn = crate::threads::tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let area = std::env::var("YESTPLAY_AREA").expect("YESTPLAY_AREA: <install folder>=<map>=<city>");
        // 由尾段拆：資料夾路徑可含任何字元，唯最後兩段固定。
        let [city, map, dir] = area.rsplitn(3, '=').collect::<Vec<_>>()[..] else { panic!("<folder>=<map>=<city>") };
        let files = GameFiles::open(Path::new(dir)).expect("the game's archives");
        let options = Options { map: map.into(), around: Some((city.into(), 6000.0)), ..Options::default() };
        let build = |options: &Options, out: &Path| {
            let mut told = Vec::new();
            let summary = export(&files, options, out, &mut |progress: Progress| told.push(progress.done))
                .unwrap_or_else(|error| panic!("{error}"));
            (summary, told)
        };
        let check = |first: &Path, second: &Path, how: &str| {
            let (differ, same) = crate::same_map::differences(first, second).expect("both built");
            assert!(differ.is_empty(), "{how}: {differ:?}");
            assert!(same > 0, "{how}: no tiles");
        };
        let (normal, fast, held) =
            (crate::test_dir::TempDir::new(), crate::test_dir::TempDir::new(), crate::test_dir::TempDir::new());
        let (summary, told) = build(&options, &normal.path);
        println!("{summary:?}");
        assert!(summary.tiles > 0 && summary.places > 0);
        assert!(told.windows(2).all(|pair| pair[0] <= pair[1]), "progress went back: {told:?}");
        assert_eq!(told.last(), Some(&1.0));
        {
            let _full = crate::threads::Effort::full(std::sync::Arc::new(|| true));
            build(&options, &fast.path);
        }
        check(&normal.path, &fast.path, "every thread, blocks at once");
        let (summary, _) = build(&Options { water_held: true, ..options.clone() }, &held.path);
        assert!(!summary.counts.water_late, "held to the end, no water comes late");
        check(&normal.path, &held.path, "water held to the end");
    }

    /// 各遊戲地圖的比例，安裝位置由 `YESTPLAY_GAMES` 給定
    /// （多個以 `;` 分隔，各附地圖名：`<資料夾>=europe`）。
    #[test]
    #[ignore = "needs the games: YESTPLAY_GAMES"]
    fn reads_each_games_scale() {
        let games = std::env::var("YESTPLAY_GAMES").expect("YESTPLAY_GAMES");
        for game in games.split(';').filter(|game| !game.is_empty()) {
            let (dir, map) = game.split_once('=').expect("<folder>=<map>");
            let files = GameFiles::open(Path::new(dir)).unwrap();
            println!("{map}: {:?}", world_scale(&files, map));
        }
    }

    // ---- 以下為重寫時補的差分測試：鎖定純邏輯的既有行為 ----

    #[test]
    fn share_values_and_error_text_are_unchanged() {
        // 黃金值：進度比例與錯誤訊息逐字保留，companion 與主機端都依賴它們。
        assert_eq!(share::SECTORS, 0.005);
        assert_eq!(share::READING, 0.03);
        assert_eq!(share::SURFACES, 0.035);
        assert_eq!(share::SIGNS, 0.761);
        assert_eq!(share::AREA, 0.762);
        assert_eq!(share::TAIL, 0.875);
        assert_eq!(share::TILES, 0.881);
        assert_eq!(share::MESHES, 0.902);
        assert_eq!(share::BUILDING_TILES, 0.994);
        assert_eq!(share::SAVING, 0.996);
        assert_eq!(ExportError::Empty("europe".into()).to_string(), "the map europe has no roads");
        assert_eq!(ExportError::UnknownCity("nowhere".into()).to_string(), "nowhere isn't on the map");
        assert_eq!(ExportError::Stopped.to_string(), "stopped");
        assert_eq!(start_city("usa"), "san_francisc");
        assert_eq!(start_city("europe"), "calais");
        assert_eq!(start_city(""), "calais");
        assert_eq!(start_city("USA"), "calais");
    }

    #[test]
    fn scale_in_accepts_only_the_sane_range() {
        let mbd = |scale: f32| {
            let mut file = vec![0u8; 0x40];
            file[0x3c..0x40].copy_from_slice(&scale.to_le_bytes());
            file
        };
        assert_eq!(scale_in(&mbd(1.0)), Some(1.0));
        assert_eq!(scale_in(&mbd(100.0)), Some(100.0));
        assert_eq!(scale_in(&mbd(0.5)), None);
        assert_eq!(scale_in(&mbd(100.5)), None);
        assert_eq!(scale_in(&mbd(f32::NAN)), None);
        assert_eq!(scale_in(&mbd(f32::INFINITY)), None);
        // 差一個字節也讀不到。
        assert_eq!(scale_in(&mbd(19.0)[..0x3f]), None);
        assert_eq!(scale_in(&[]), None);
    }

    #[test]
    fn bar_position_is_monotonic_and_clamps_below_tail() {
        // 重讀與重畫全程掃描：只升不降，起點為 TAIL，終點為 1。
        let mut previous = share::TAIL;
        for step in 0..=10 {
            let fraction = step as f32 / 10.0;
            let reading = Again::Reading(fraction).bar_position(0.0);
            assert!(reading >= previous, "reading {fraction}: {reading} < {previous}");
            previous = reading;
        }
        for step in 0..=10 {
            let fraction = step as f32 / 10.0;
            let area = Again::Area(fraction).bar_position(0.0);
            assert!(area >= previous, "area {fraction}: {area} < {previous}");
            previous = area;
        }
        assert_eq!(Again::After.bar_position(1.0), 1.0);
        // TAIL 之前的位置被夾到 TAIL 處，不倒退。
        assert_eq!(Again::After.bar_position(0.0), Again::After.bar_position(share::TAIL));
        // 沒有重畫時原樣通過。
        assert_eq!(bar_place(false, 0.5), 0.5);
        assert_eq!(bar_place(true, 1.0), 1.0);
    }

    #[test]
    fn sector_diff_marks_mod_sectors_and_their_neighbours() {
        let mut sectors = serde_json::Map::new();
        let mut put = |file: &str, from: &str| {
            sectors.insert(file.to_string(), json!(from));
        };
        put("sec+0000+0000.base", "base.scs");
        put("sec+0001+0000.base", "dlc_east.scs");
        put("sec+0002+0000.base", "core.scs");
        put("sec+0003+0000.base", "");
        // 以 base 開頭的來源一律視作本體（既有判定，照舊保留）。
        put("sec+0004+0000.base", "based-mod.scs");
        put("sec+0001-0002.base", "promods.scs");
        put("sec+0001-0002.data", "promods.scs");
        put("notes.base", "promods.scs");
        let (overridden, buffer) = sector_diff(&sectors);
        assert_eq!(overridden, ["notes.base", "sec+0001-0002.base", "sec+0001-0002.data"]);
        // 被覆蓋 sector 的八個鄰居，去重並排序；非 sector 名稱不產生緩衝。
        assert_eq!(
            buffer,
            [
                "sec+0000-0001",
                "sec+0000-0002",
                "sec+0000-0003",
                "sec+0001-0001",
                "sec+0001-0003",
                "sec+0002-0001",
                "sec+0002-0002",
                "sec+0002-0003",
            ]
        );
        // 空表與全本體：差異為空。
        assert_eq!(sector_diff(&serde_json::Map::new()), (Vec::<String>::new(), Vec::<String>::new()));
    }

    #[test]
    fn closed_ring_closes_and_handles_empty() {
        assert!(closed_ring(&[]).is_empty());
        let ring = closed_ring(&[[1000.0, 2000.0]]);
        assert_eq!(ring.len(), 2);
        assert_eq!(ring.first(), ring.last());
        let ring = closed_ring(&[[0.0, 0.0], [500.0, 0.0], [500.0, 500.0]]);
        assert_eq!(ring.len(), 4);
        assert_eq!(ring.first(), ring.last());
    }

    #[test]
    fn sea_grid_cells_rounds_up_and_never_negative() {
        assert_eq!(sea_grid_cells([0.0, 0.0, 100.0, 50.0], 20.0), 15);
        assert_eq!(sea_grid_cells([0.0, 0.0, 40.0, 40.0], 20.0), 4);
        assert_eq!(sea_grid_cells([0.0, 0.0, 0.0, 50.0], 20.0), 0);
        assert_eq!(sea_grid_cells([100.0, 0.0, 0.0, 50.0], 20.0), 0);
        assert_eq!(sea_grid_cells([-30.0, -30.0, 30.0, 30.0], 20.0), 9);
    }

    #[test]
    fn union_and_widest_centre_pick_the_extremes() {
        assert!(union_of(std::iter::empty()).is_none());
        let union = union_of([[0.0, 0.0, 10.0, 10.0], [-5.0, 2.0, 3.0, 20.0]].into_iter()).unwrap();
        assert_eq!(union.0, [-5.0, 0.0, 10.0, 20.0]);
        assert!(widest_centre(std::iter::empty()).is_none());
        // 面積相同取最後一個（max_by 的既有行為）。
        let centre = widest_centre([(10.0, [1.0, 1.0]), (10.0, [2.0, 2.0]), (5.0, [3.0, 3.0])].into_iter());
        assert_eq!(centre, Some([2.0, 2.0]));
    }

    #[test]
    fn manifest_round_trip_and_missing_cases() {
        let out = crate::test_dir::TempDir::new();
        // 沒有清單：兩者皆無。
        assert_eq!(built_from(&out.path), None);
        assert_eq!(previous_tiles(&out.path), None);
        // 寫入後讀回來源與磚塊資料夾，暫存檔不留。
        publish_manifest(&out.path, &json!({ "source": { "mods": [1, 2] }, "tiles": "tiles-9" })).unwrap();
        assert_eq!(built_from(&out.path), Some(json!({ "mods": [1, 2] })));
        assert_eq!(previous_tiles(&out.path), Some("tiles-9".to_string()));
        assert!(!out.path.join("map.json.partial").exists());
        // source 為 null 視作沒有來源；清單未指名磚塊資料夾時用舊稱。
        publish_manifest(&out.path, &json!({ "source": null })).unwrap();
        assert_eq!(built_from(&out.path), None);
        assert_eq!(previous_tiles(&out.path), Some("tiles".to_string()));
        // 損壞的清單視作沒有。
        std::fs::write(out.path.join("map.json"), b"{not json").unwrap();
        assert_eq!(built_from(&out.path), None);
        assert_eq!(previous_tiles(&out.path), None);
    }

    #[test]
    fn sweep_keeps_current_previous_and_recent() {
        let out = crate::test_dir::TempDir::new();
        let now = 2_000_000_000u64;
        let recent = format!("tiles-{}", now - 60);
        for name in ["tiles-100", "tiles-200", "tiles-400", recent.as_str(), "tiles", "other-100"] {
            std::fs::create_dir_all(out.path.join(name)).unwrap();
        }
        sweep_old_tile_sets(&out.path, "tiles-400", Some("tiles-200"), now);
        // 舊的與舊稱 `tiles` 被清理；本次、上一份、一天內的、非磚塊的保留。
        assert!(!out.path.join("tiles-100").exists());
        assert!(!out.path.join("tiles").exists());
        assert!(out.path.join("tiles-200").exists());
        assert!(out.path.join("tiles-400").exists());
        assert!(out.path.join(&recent).exists());
        assert!(out.path.join("other-100").exists());
        // 輸出資料夾不存在也不出錯。
        sweep_old_tile_sets(&out.path.join("missing"), "tiles-400", None, now);
        remove_unfinished(&out.path.join("missing"), None);
    }

    #[test]
    fn remove_unfinished_only_touches_marked_tile_folders() {
        let out = crate::test_dir::TempDir::new();
        // 帶標記但不是磚塊資料夾：不碰。
        let other = out.path.join("other-1");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join(UNFINISHED), b"").unwrap();
        // 磚塊資料夾但沒有標記：不碰。
        let whole = out.path.join("tiles-7");
        std::fs::create_dir_all(&whole).unwrap();
        remove_unfinished(&out.path, None);
        assert!(other.exists() && whole.exists());
    }
}
