//! 道路橫切面與接合處的邊線緩和。
//!
//! 一條道路自身顏色的範圍由其外觀定義決定：範本道路看範本繪出的路面，
//! 舊式道路看其尺寸與路肩；邊緣模型帶出的硬路肩、行人路等則歸入安靜地面。
//! 道路物件很短，橫切面相同的一串物件組成一條鏈，鏈的邊線沿全長緩和，
//! 去遷就兩端所接事物的寬度。本模組負責讀取外觀表、算出每條道路的切面、
//! 把道路串成鏈並決定緩和量，再沿道路產生輪廓與判定用三角面。

use std::collections::{HashMap, HashSet};

use crate::files::GameFiles;
use crate::lanes;
use crate::sector::{Item, ItemData, Node};
use crate::sii;
use crate::token::string_to_token;
use crate::world::{Definitions, Map, RoadClass};

use super::faces::{Materials, Piece, model_pieces};
use super::lines::Tubes;
use super::sort::Rules;
use super::{Kind, LANE_HALF, TRACK_HALF, frame};

/// 接合差異的下限與上限：小於下限肉眼難辨，大於上限是道路開入廣場或場地，
/// 兩者都不緩和。
const JOINT_NOISE: f64 = 0.05;
const JOINT_OPENING: f64 = 4.0;
/// 邊線每橫移一米至少要走的縱向距離；緩和段最短長度，以及最多佔鏈長的比例。
const TAPER_RUN: f64 = 20.0;
const TAPER_MIN_RUN: f64 = 8.0;
const TAPER_CHAIN_SHARE: f64 = 0.45;
/// 鏈兩端同向緩和、而中間剩餘不足此長度時，邊線全程保持遷就而不來回擺動，單位米。
const HOLD_GAP: f64 = 100.0;
/// 沿道路取橫切站的間距，單位米；邊線抽稀前以此密度取點。
const CROSS_LINE_STEP: f64 = 2.0;
/// 道路邊線抽稀時，偏離超過此值（米）的點才保留。
const EDGE_KEEP_TOLERANCE: f64 = 0.02;
/// 判定「誰壓誰」的道路三角面約長，單位米（架高道路在其檔案中有更長的步距）。
pub const FACE_STEP: f64 = 4.0;

/// 範本繪出路面在模型 x 方向的起訖。
#[derive(Clone, Copy, Debug, PartialEq)]
struct TemplateReach {
    low: f64,
    high: f64,
}

/// 一種道路外觀的橫切面資料，照其定義讀入。
#[derive(Clone, Debug, Default)]
pub struct Look {
    right_template: Option<TemplateReach>,
    left_template: Option<TemplateReach>,
    centre_offset: f64,
    /// 舊式外觀：車行道左右尺寸，與左右路肩尺寸。
    legacy_sizes: Option<(f64, f64)>,
    legacy_shoulders: (f64, f64),
    /// 沒有車道：以道路形式鋪設的行人路。
    no_lanes: bool,
    /// 遊戲不繪出的外觀：範本只是佔位，道路只有其車道；此為車道在右、左
    /// 兩側離中心最遠到達的位置。
    undrawn_reach: Option<[f64; 2]>,
    /// 兩方向車道的佈置，照定義排列（見 [`lanes::directions_of`]）。
    pub ways: Option<lanes::Carriageways>,
}

/// 道路邊緣模型的一條帶，由道路邊緣向外量起。
#[derive(Clone, Copy, Debug)]
struct ShoulderBand {
    inner_at: f64,
    surface_to: f64,
    /// 模型本身到達的最遠處。
    model_end: f64,
    height: f64,
    /// 地形或漸隱過渡帶：不算路面。
    is_ground: bool,
}

/// 一條道路落位後的橫切面：各部分在橫向的位置，單位米，
/// 以中心線為零、向右為正（左側為負，惟註明以距離計者除外）。
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    /// 自身顏色在右、左兩側的終點（皆以離中心的距離計）。
    pub outer: [f64; 2],
    /// 中央分隔帶在右、左兩側的起點，同樣以距離計。
    pub inner: Option<[f64; 2]>,
    /// 旁邊的安靜色帶：橫向起、訖與高度。
    pub strips: Vec<[f64; 3]>,
    /// 地形在右、左兩側開始的位置（以距離計）。
    pub ground_from: [f64; 2],
}

/// 讀道路所需的遊戲資料表：外觀與邊緣模型。
pub struct Looks {
    by_token: HashMap<u64, Look>,
    edge_bands: HashMap<u64, Vec<ShoulderBand>>,
}

/// 由定義單位讀一種外觀；範本範圍經快取共用，避免重複解析同一模型。
fn read_look(
    files: &GameFiles,
    materials: &Materials,
    unit: &sii::Unit,
    template_cache: &mut HashMap<String, Option<TemplateReach>>,
) -> Look {
    let number = |key: &str| unit.get(key).and_then(|value| value.parse::<f64>().ok());
    let mut reach_of_template = |key: &str| -> Option<TemplateReach> {
        let path = unit.get(key)?.trim_matches('"');
        if let Some(known) = template_cache.get(path) {
            return *known;
        }
        let reach = template_drawn_reach(files, materials, path);
        template_cache.insert(path.to_owned(), reach);
        reach
    };
    let lane_total = unit.all("lanes_left").count() + unit.all("lanes_right").count();
    let invisible = unit.get("invisible") == Some("true");
    Look {
        right_template: reach_of_template("template_right"),
        left_template: reach_of_template("template_left"),
        centre_offset: number("road_offset").unwrap_or(0.0),
        legacy_sizes: number("road_size_left").zip(number("road_size_right")),
        legacy_shoulders: (number("shoulder_size_left").unwrap_or(0.0), number("shoulder_size_right").unwrap_or(0.0)),
        no_lanes: lane_total == 0,
        undrawn_reach: invisible.then(|| undrawn_lane_reach(unit)),
        ways: lanes::directions_of(&lanes::look_lanes(unit)),
    }
}

/// 由邊緣模型讀其各條帶；碰撞部件與貼花不算表面。
fn read_edge_bands(
    files: &GameFiles,
    materials: &Materials,
    rules: &Rules,
    unit: &sii::Unit,
) -> Option<Vec<ShoulderBand>> {
    let model = unit.get("model")?;
    let variant = unit.get("variant_15").and_then(string_to_token);
    let pieces = model_pieces(files, materials, model.trim_matches('"'), variant, 0);
    let bands = pieces
        .iter()
        .filter(|piece| !piece.part.starts_with("coll") && !piece.material.effect.contains(".decal"))
        .map(|piece| {
            let (inner_at, model_end) = (f64::from(piece.box_x.0), f64::from(piece.box_x.1));
            let first_texture = piece.material.textures.first().map_or("", String::as_str);
            // 過渡帶把道路漸隱入地形：實心路面到此為止。
            let is_ground = piece.part.starts_with("tran") || rules.is_ground(first_texture);
            ShoulderBand {
                inner_at,
                surface_to: if is_ground { inner_at } else { model_end },
                model_end,
                height: f64::from(piece.box_y.1),
                is_ground,
            }
        })
        .collect();
    Some(bands)
}

impl Looks {
    pub fn load(files: &GameFiles, materials: &Materials, rules: &Rules) -> Self {
        let mut by_token = HashMap::new();
        let mut template_cache: HashMap<String, Option<TemplateReach>> = HashMap::new();
        for unit in sii::read_family_or_note(files, "/def/world", "road_look") {
            let Some(token) = unit.name.strip_prefix("road.").and_then(string_to_token) else { continue };
            let look = read_look(files, materials, &unit, &mut template_cache);
            by_token.insert(token, look);
        }
        let mut edge_bands = HashMap::new();
        for unit in sii::read_family_or_note(files, "/def/world", "road_edge") {
            let Some(token) = unit.name.strip_prefix("road_edge.").and_then(string_to_token) else { continue };
            let Some(bands) = read_edge_bands(files, materials, rules, &unit) else { continue };
            edge_bands.insert(token, bands);
        }
        Self { by_token, edge_bands }
    }

    pub fn get(&self, look: u64) -> Option<&Look> {
        self.by_token.get(&look)
    }

    /// 在橫向位置 `at` 沿 `outward` 方向（1 為向右）套用一個邊緣模型：
    /// 其表面帶加入安靜色帶，回傳模型到達的最遠距離。
    fn apply_edge_model(&self, token: u64, at: f64, outward: f64, strips: &mut Vec<[f64; 3]>) -> f64 {
        let mut reach: f64 = 0.0;
        for band in self.edge_bands.get(&token).map_or(&[][..], Vec::as_slice) {
            reach = reach.max(band.model_end);
            if !band.is_ground && band.surface_to > band.inner_at {
                let (a, b) = (at + outward * band.inner_at.max(0.0), at + outward * band.surface_to);
                strips.push([a.min(b), a.max(b), band.height + 0.02]);
            }
        }
        reach
    }

    /// 一條道路的橫切面：其外觀的切面，配上 `sides` 指明的邊緣模型
    /// （右範本的右與左、左範本的右與左，位於索引 4 至 8），
    /// 以及舊式市區道路的行人路寬（`sidewalks`，左與右，單位米）。
    pub fn section(&self, look: &Look, sides: &[u64; 8], sidewalks: [f64; 2]) -> Option<Section> {
        let drawn = self.visible_section(look, sides, sidewalks);
        let Some(outer) = look.undrawn_reach else { return drawn };
        // 不繪出的道路，車道即其範圍；地形起點仍照範本所說。
        let ground_from = drawn.map_or(outer, |section| section.ground_from);
        Some(Section { outer, inner: None, strips: Vec::new(), ground_from })
    }

    /// 舊式道路的切面：尺寸加路肩，行人路作安靜色帶附在兩側。
    fn legacy_section(look: &Look, sidewalks: [f64; 2]) -> Option<Section> {
        let (size_left, size_right) = look.legacy_sizes?;
        // 舊式道路所接的路口，終點落在它一米地形漸隱帶的中央。
        let outer = [
            look.centre_offset + size_right + look.legacy_shoulders.1 + 0.5,
            look.centre_offset + size_left + look.legacy_shoulders.0 + 0.5,
        ];
        let mut strips = Vec::new();
        if sidewalks[1] > 0.0 {
            strips.push([outer[0], outer[0] + sidewalks[1], 0.1]);
        }
        if sidewalks[0] > 0.0 {
            strips.push([-outer[1] - sidewalks[0], -outer[1], 0.1]);
        }
        let inner = (look.centre_offset > 0.0).then_some([look.centre_offset, look.centre_offset]);
        let ground_from = [outer[0] + 0.5 + sidewalks[1], outer[1] + 0.5 + sidewalks[0]];
        Some(Section { outer, inner, strips, ground_from })
    }

    /// 照範本繪出的切面（不繪出外觀的車道範圍另行覆蓋）。
    fn visible_section(&self, look: &Look, sides: &[u64; 8], sidewalks: [f64; 2]) -> Option<Section> {
        if look.legacy_sizes.is_some() {
            return Self::legacy_section(look, sidewalks);
        }
        let mut strips = Vec::new();
        let right = look.right_template?;
        let (right_low, right_high) = (right.low + look.centre_offset, right.high + look.centre_offset);
        let right_reach = self.apply_edge_model(sides[4], right_high, 1.0, &mut strips);
        let inward_of_right = self.apply_edge_model(sides[5], right_low, -1.0, &mut strips);
        if let Some(left) = look.left_template {
            let (left_low, left_high) = (left.low + look.centre_offset, left.high + look.centre_offset);
            let left_reach = self.apply_edge_model(sides[6], -left_high, -1.0, &mut strips);
            self.apply_edge_model(sides[7], -left_low, 1.0, &mut strips);
            Some(Section {
                outer: [right_high, left_high],
                inner: Some([right_low, left_low]),
                strips,
                ground_from: [right_high + right_reach, left_high + left_reach],
            })
        } else {
            Some(Section {
                outer: [right_high, -right_low],
                inner: None,
                strips,
                ground_from: [right_high + right_reach, -right_low + inward_of_right],
            })
        }
    }
}

/// 不繪出道路的車道在右、左兩側到達的位置。雙向車道由中心向外排，
/// 各受其外觀較近一側的 `lane_offsets_*` 影響；單向車道橫跨中心線，
/// 奇數條時左邊多一條（0-1、0-2、0-3 外觀的車道在預製件節點上分別止於
/// -2.25、±2.25 與 +2.25、-2.25、-6.75，歐卡、美卡與 ProMods 皆然），
/// 屬左側車道時鏡像。
fn undrawn_lane_reach(unit: &sii::Unit) -> [f64; 2] {
    let (right_count, left_count) = (unit.all("lanes_right").count(), unit.all("lanes_left").count());
    let lane_width = 2.0 * LANE_HALF;
    let has_rail = unit
        .all("lanes_right")
        .chain(unit.all("lanes_left"))
        .any(|lane| lane.starts_with("traffic_lane.rail"));
    let nearer_offset = |key: &str| -> f64 {
        let text = unit.get(key).unwrap_or("");
        text.trim_matches(|c| c == '(' || c == ')')
            .split(',')
            .next()
            .and_then(|first| first.trim().parse().ok())
            .unwrap_or(0.0)
    };
    match (right_count, left_count) {
        // 單向外觀的車道上是一條軌道。
        (_, _) if has_rail => [TRACK_HALF - LANE_HALF, TRACK_HALF + LANE_HALF],
        (n, 0) => [(n / 2) as f64 * lane_width, n.div_ceil(2) as f64 * lane_width],
        (0, n) => [n.div_ceil(2) as f64 * lane_width, (n / 2) as f64 * lane_width],
        (r, l) => [
            r as f64 * lane_width + nearer_offset("lane_offsets_right"),
            l as f64 * lane_width + nearer_offset("lane_offsets_left"),
        ],
    }
}

/// 範本繪出路面的橫向範圍：取其 `vis` 部件，沒有時取 `coll`，貼花不計。
fn template_drawn_reach(files: &GameFiles, materials: &Materials, path: &str) -> Option<TemplateReach> {
    let pieces = model_pieces(files, materials, path, None, 0);
    let parts_named = |part: &str| -> Vec<&Piece> {
        pieces.iter().filter(|piece| piece.part == part && !piece.material.effect.contains(".decal")).collect()
    };
    let visible = parts_named("vis");
    let chosen = if visible.is_empty() { parts_named("coll") } else { visible };
    let low = chosen.iter().map(|piece| f64::from(piece.box_x.0)).reduce(f64::min)?;
    let high = chosen.iter().map(|piece| f64::from(piece.box_x.1)).reduce(f64::max)?;
    Some(TemplateReach { low, high })
}

/// 舊式市區道路旗標所需的資料：左右行人路寬，單位米。
/// （儲存值 0 為 8 米、1 為 4 米、2 為 2 米、3 為無。）
pub fn sidewalk_widths(flags: u8) -> [f64; 2] {
    let width = |bits: u8| [8.0, 4.0, 2.0, 0.0][usize::from(bits & 3)];
    [width(flags), width(flags >> 2)]
}

/// 一側邊線沿鏈的變化，以切面自身位置為基準的增減量表示。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edge {
    pub start: f64,
    pub end: f64,
}

/// 真正需要緩和的接合差異；太小或太大者歸零。
fn joint_delta(difference: f64) -> f64 {
    if difference.abs() <= JOINT_NOISE || difference.abs() > JOINT_OPENING { 0.0 } else { difference }
}

/// 平滑階梯曲線，緩和進出兩端都柔和。
fn smoothstep(fraction: f64) -> f64 {
    fraction * fraction * (3.0 - 2.0 * fraction)
}

/// 某差異在鏈上需要的緩和段長度；差異為零時不佔長度。
fn taper_length(difference: f64, chain_length: f64) -> f64 {
    if difference == 0.0 {
        0.0
    } else {
        (TAPER_RUN * difference.abs()).max(TAPER_MIN_RUN).min(chain_length * TAPER_CHAIN_SHARE)
    }
}

impl Edge {
    /// 邊線在長 `length` 的鏈上走到 `at` 米處時，已橫移多少。
    pub fn at(&self, at: f64, length: f64) -> f64 {
        let (start, end) = (joint_delta(self.start), joint_delta(self.end));
        let (start_run, end_run) = (taper_length(start, length), taper_length(end, length));
        if start * end > 0.0 && length - start_run - end_run < HOLD_GAP {
            // 兩端同向而鏈又短：全程在兩端之間平滑過渡，不回到自身寬度。
            return start + (end - start) * smoothstep((at / length).clamp(0.0, 1.0));
        }
        let fade = |difference: f64, run: f64, from_end: f64| {
            if difference == 0.0 {
                0.0
            } else {
                difference * smoothstep((1.0 - from_end / run).clamp(0.0, 1.0))
            }
        };
        fade(start, start_run, at) + fade(end, end_run, length - at)
    }
}

/// 橫切面相同的一串道路物件。
#[derive(Clone, Debug, Default)]
pub struct Chain {
    pub length: f64,
    /// 四條邊線：右、左、分隔帶右、分隔帶左，以鏈的方向為準。
    pub edges: [Edge; 4],
}

/// 全地圖接合緩和的統計（稽核用）：每條鏈每端每條邊線各計一次。
#[derive(Clone, Debug, Default)]
pub struct EaseReport {
    /// 無需緩和的邊線（差異在 5 厘米內）。
    pub meeting: u64,
    /// 差異逾 4 米：道路開入廣場或場地。
    pub opening: u64,
    /// 以足長緩和者：差異的 20 倍，至少 8 米。
    pub full: u64,
    /// 鏈太短、只能用鏈長 45% 緩和者，按陡峭程度分桶：
    /// 每米縱向的橫移量，至 1:20、1:10、1:5 與更陡。
    pub short: [u64; 4],
    /// 短鏈兩端同向而全程保持遷就者。
    pub held: u64,
    /// 鏈的總數，與實際緩和的最大差異（米）。
    pub chains: u64,
    pub most: f64,
}

/// 一條道路物件在其鏈上的位置。
#[derive(Clone, Copy, Debug)]
pub struct OnChain {
    pub chain: u32,
    /// 沿鏈起點的距離（順鏈向時為其起點，逆向時為其終點）。
    pub from: f64,
    /// 是否與鏈同向。
    pub forward: bool,
}

/// 每條顯示道路的切面與其在鏈上的位置。
pub struct Network {
    pub chains: Vec<Chain>,
    pub roads: HashMap<usize, (Section, OnChain)>,
}

/// 左右配對在逆向時互換；同向原樣。
fn oriented(pair: [f64; 2], same_way: bool) -> [f64; 2] {
    if same_way { pair } else { [pair[1], pair[0]] }
}

/// 四條邊線的差異在逆向時左右互換（外側一對、分隔帶一對）。
fn oriented_edges(differences: [f64; 4], forward: bool) -> [f64; 4] {
    if forward { differences } else { [differences[1], differences[0], differences[3], differences[2]] }
}

/// 兩個切面是否可視為同一橫切面而串成一鏈（容差內、方向已計）。
fn sections_match(a: &Section, b: &Section, same_way: bool) -> bool {
    let close = |x: f64, y: f64| (x - y).abs() <= JOINT_NOISE;
    let (b_outer, b_inner) = (oriented(b.outer, same_way), b.inner.map(|pair| oriented(pair, same_way)));
    close(a.outer[0], b_outer[0])
        && close(a.outer[1], b_outer[1])
        && match (a.inner, b_inner) {
            (None, None) => true,
            (Some(x), Some(y)) => close(x[0], y[0]) && close(x[1], y[1]),
            _ => false,
        }
}

impl Network {
    /// 各鏈邊線的緩和統計。
    pub fn report(&self) -> EaseReport {
        let mut report = EaseReport { chains: self.chains.len() as u64, ..EaseReport::default() };
        for chain in &self.chains {
            for edge in &chain.edges {
                let (start, end) = (joint_delta(edge.start), joint_delta(edge.end));
                // 統計口徑的緩和段長不設零差異特例，與逐端分類一併照原式計算。
                let run_of = |d: f64| (TAPER_RUN * d.abs()).max(TAPER_MIN_RUN).min(chain.length * TAPER_CHAIN_SHARE);
                let held = start * end > 0.0 && chain.length - run_of(start) - run_of(end) < HOLD_GAP;
                for (raw, d) in [(edge.start, start), (edge.end, end)] {
                    if raw.abs() <= JOINT_NOISE {
                        report.meeting += 1;
                    } else if d == 0.0 {
                        report.opening += 1;
                    } else if held {
                        report.held += 1;
                    } else {
                        report.most = report.most.max(d.abs());
                        let wanted = (TAPER_RUN * d.abs()).max(TAPER_MIN_RUN);
                        if run_of(d) >= wanted {
                            report.full += 1;
                        } else {
                            let slope = d.abs() / run_of(d);
                            let bucket = if slope <= 0.05 {
                                0
                            } else if slope <= 0.1 {
                                1
                            } else if slope <= 0.2 {
                                2
                            } else {
                                3
                            };
                            report.short[bucket] += 1;
                        }
                    }
                }
            }
        }
        report
    }

    /// 把 `roads` 的道路（物件索引連切面）串成鏈，再定各鏈的邊線：
    /// `joint` 給出一條道路的端點要橫移多少才接得上節點上的事物
    /// （右、左、分隔帶右、分隔帶左，以道路自身方向為準），
    /// 用於端點接到的不是道路的情況；`on_prefab` 指明哪些節點有預製件。
    pub fn new(
        items: &[Item],
        roads: Vec<(usize, Section)>,
        on_prefab: &HashSet<u64>,
        joint: &(dyn Fn(usize, &Section, bool) -> [f64; 4] + Sync),
    ) -> Self {
        let nodes_of = |index: usize| match &items[index].data {
            ItemData::Road { start_node, end_node, .. } => (*start_node, *end_node),
            _ => (0, 0),
        };
        let length_of = |index: usize| match &items[index].data {
            ItemData::Road { length, .. } => f64::from(*length),
            _ => 0.0,
        };
        let sections: HashMap<usize, Section> = roads.into_iter().collect();
        // 每個節點上有哪些道路端點：(物件索引, 是否以終點抵達)。
        let mut ends_at: HashMap<u64, Vec<(usize, bool)>> = HashMap::new();
        let mut order: Vec<usize> = sections.keys().copied().collect();
        order.sort_unstable();
        for &index in &order {
            let (start_node, end_node) = nodes_of(index);
            ends_at.entry(end_node).or_default().push((index, true));
            ends_at.entry(start_node).or_default().push((index, false));
        }
        // 由一條道路的端點越過節點後，是否同一條道路延續下去。
        let continuation = |node: u64, from: (usize, bool)| -> Option<(usize, bool)> {
            if on_prefab.contains(&node) {
                return None;
            }
            let list = ends_at.get(&node)?;
            if list.len() != 2 {
                return None;
            }
            let other = if list[0] == from { list[1] } else { list[0] };
            let same_way = from.1 != other.1;
            sections_match(&sections[&from.0], &sections[&other.0], same_way).then_some(other)
        };
        // 每個道路端點的接合幾何平行計算；其後串鏈只查雜湊表，維持串行。
        let joint_jobs: Vec<(usize, bool)> = order.iter().flat_map(|&i| [(i, false), (i, true)]).collect();
        let joints: HashMap<(usize, bool), [f64; 4]> = crate::threads::in_order_telling(
            &joint_jobs,
            64,
            |&(index, arrives)| ((index, arrives), joint(index, &sections[&index], arrives)),
            &mut |_| {},
        )
        .into_iter()
        .collect();
        let mut placed: HashMap<usize, (u32, f64, bool)> = HashMap::new();
        let mut chains: Vec<Chain> = Vec::new();
        for &first in &order {
            if placed.contains_key(&first) {
                continue;
            }
            // 先逆鏈向走回鏈的起點，再順向逐段編排（環狀道路走回原處即止）。
            let (mut at, mut forward) = (first, true);
            let mut seen = HashSet::from([first]);
            loop {
                let (start_node, end_node) = nodes_of(at);
                let (node, this_end) = if forward { (start_node, (at, false)) } else { (end_node, (at, true)) };
                let Some(previous) = continuation(node, this_end) else { break };
                if !seen.insert(previous.0) {
                    break;
                }
                at = previous.0;
                // 以其終點離開它，代表它抵達此處、與回走方向相反。
                forward = previous.1;
            }
            let chain_id = chains.len() as u32;
            let mut along = 0.0;
            let mut members = Vec::new();
            loop {
                placed.insert(at, (chain_id, along, forward));
                members.push((at, forward));
                along += length_of(at);
                let (start_node, end_node) = nodes_of(at);
                let (node, this_end) = if forward { (end_node, (at, true)) } else { (start_node, (at, false)) };
                let Some(following) = continuation(node, this_end) else { break };
                if placed.contains_key(&following.0) {
                    break;
                }
                at = following.0;
                forward = !following.1;
            }
            // 鏈兩端的接合差異換算到鏈的方向，組成四條邊線。
            let (head, head_way) = members[0];
            let (tail, tail_way) = members[members.len() - 1];
            let at_start = oriented_edges(joints[&(head, !head_way)], head_way);
            let at_end = oriented_edges(joints[&(tail, tail_way)], tail_way);
            let edges = std::array::from_fn(|k| Edge { start: at_start[k], end: at_end[k] });
            chains.push(Chain { length: along.max(1e-3), edges });
        }
        let roads = sections
            .into_iter()
            .map(|(index, section)| {
                let (chain, from, forward) = placed[&index];
                (index, (section, OnChain { chain, from, forward }))
            })
            .collect();
        Self { chains, roads }
    }

    /// 一條道路四條邊線在其全長比例 `s`（0 至 1）處各橫移了多少，
    /// 以道路自身方向為準。
    pub fn moved(&self, place: &OnChain, length: f64, s: f64) -> [f64; 4] {
        let chain = &self.chains[place.chain as usize];
        let at = place.from + if place.forward { s * length } else { (1.0 - s) * length };
        let shifts: [f64; 4] = std::array::from_fn(|k| chain.edges[k].at(at, chain.length));
        oriented_edges(shifts, place.forward)
    }
}

/// 兩種外觀在無預製件的節點相接時，各自端點要橫移多少：雙方各走一半。
pub fn halfway(
    own: &Section,
    arrives: bool,
    other: &Section,
    other_arrives: bool,
) -> [f64; 4] {
    let same_way = arrives != other_arrives;
    let other_outer = oriented(other.outer, same_way);
    let outer_shift = [(other_outer[0] - own.outer[0]) / 2.0, (other_outer[1] - own.outer[1]) / 2.0];
    let median_shift = match (own.inner, other.inner.map(|pair| oriented(pair, same_way))) {
        (Some(a), Some(b)) => [(b[0] - a[0]) / 2.0, (b[1] - a[1]) / 2.0],
        _ => [0.0, 0.0],
    };
    [outer_shift[0], outer_shift[1], median_shift[0], median_shift[1]]
}

/// 沿道路的判定三角面：每段約 `step` 米長，用於決定誰壓在誰之上。
pub fn faces(a: &Node, b: &Node, length: f64, section: &Section, kind: Kind, step: f64, out: &mut dyn FnMut(Kind, [[f64; 3]; 3])) {
    let steps = ((length / step).ceil() as usize).clamp(1, 100);
    let stations: Vec<([f64; 3], [f64; 2])> =
        (0..=steps).map(|i| frame(a, b, length, i as f64 / steps as f64, true)).collect();
    let [right, left] = section.outer;
    let mut bands: Vec<(Kind, f64, f64)> = match section.inner {
        Some([inner_right, inner_left]) => vec![(kind, inner_right, right), (kind, -left, -inner_left)],
        None => vec![(kind, -left, right)],
    };
    bands.extend(section.strips.iter().map(|strip| (Kind::Quiet, strip[0], strip[1])));
    for (band_kind, from, to) in bands {
        for pair in stations.windows(2) {
            let ((p, n), (q, m)) = (pair[0], pair[1]);
            let corner = |origin: [f64; 3], side: [f64; 2], across: f64| {
                [origin[0] + side[0] * across, origin[1], origin[2] + side[1] * across]
            };
            let (w, x, y, z) = (corner(p, n, from), corner(q, m, from), corner(q, m, to), corner(p, n, to));
            out(band_kind, [w, x, y]);
            out(band_kind, [w, y, z]);
        }
    }
}

/// 一條道路沿其橫切站繪出的形狀。
pub struct RoadShape {
    /// 世界座標（x、y、z）的輪廓環，連同其種類。
    pub rings: Vec<(Kind, Vec<[f64; 3]>)>,
}

/// 一條道路車行道所屬的種類：無車道者為安靜地面，軌道自成一類。
pub fn road_kind(look: &Look, class: RoadClass) -> Kind {
    if look.no_lanes {
        Kind::Quiet
    } else if class == RoadClass::Rail {
        Kind::Rail
    } else {
        Kind::Road(class)
    }
}

/// 兩節點之間一條道路的輪廓：車行道至其緩和後的邊線（隧道段分開），
/// 緩和讓出的部分作安靜地面，另加其色帶。
#[allow(clippy::too_many_arguments)]
pub fn shape(
    a: &Node,
    b: &Node,
    length: f64,
    section: &Section,
    kind: Kind,
    tubes: &Tubes,
    tunnel: bool,
    moved: &dyn Fn(f64) -> [f64; 4],
) -> RoadShape {
    let segments = ((length / CROSS_LINE_STEP).ceil() as usize).clamp(4, 400);
    let stations: Vec<([f64; 3], [f64; 2])> =
        (0..=segments).map(|i| frame(a, b, length, i as f64 / segments as f64, true)).collect();
    let offsets: Vec<[f64; 4]> = (0..=segments).map(|i| moved(i as f64 / segments as f64)).collect();
    let [outer_right, outer_left] = section.outer;
    let inner = section.inner.unwrap_or([0.0, 0.0]);
    // 四條邊線在各站的橫向位置（左側為負）。
    let right_line = |i: usize| outer_right + offsets[i][0];
    let left_line = |i: usize| -(outer_left + offsets[i][1]);
    let median_right_line = |i: usize| inner[0] + offsets[i][2];
    let median_left_line = |i: usize| -(inner[1] + offsets[i][3]);
    // 兩條邊線之間一段的閉合輪廓：去程一邊、回程另一邊，各自抽稀。
    let ribbon = |start: usize,
                  end: usize,
                  from: &dyn Fn(usize) -> f64,
                  to: &dyn Fn(usize) -> f64,
                  lift: f64|
     -> Vec<[f64; 3]> {
        let side_points = |across: &dyn Fn(usize) -> f64| -> Vec<[f64; 3]> {
            let line: Vec<[f64; 3]> = (start..=end)
                .map(|i| {
                    let (p, n) = stations[i];
                    let d = across(i);
                    [p[0] + n[0] * d, p[1] + lift, p[2] + n[1] * d]
                })
                .collect();
            super::shapes::thin_line(&line, |p| [p[0], p[2]], EDGE_KEEP_TOLERANCE)
        };
        let mut ring = side_points(from);
        let mut back = side_points(to);
        back.reverse();
        ring.extend(back);
        ring
    };
    let full_band = |from: &dyn Fn(usize) -> f64, to: &dyn Fn(usize) -> f64, lift: f64| {
        ribbon(0, segments, from, to, lift)
    };
    // 逐段是否行經隧道：整段標示，或逐站查隧道管體。
    let in_tunnel: Vec<bool> = match kind {
        Kind::Road(_) if tunnel => vec![true; segments],
        Kind::Road(_) if !tubes.is_empty() => {
            let centre_line: Vec<[f64; 3]> = stations.iter().map(|station| station.0).collect();
            tubes.steps_inside(&centre_line, (outer_right + outer_left) as f32)
        }
        _ => vec![false; segments],
    };
    let mut rings = Vec::new();
    let lift = 0.02;
    // 連續同屬隧道或同屬露天的段落合併成一幅輪廓。
    let mut run_start = 0;
    for step in 1..=segments {
        if step == segments || in_tunnel[step] != in_tunnel[run_start] {
            let stretch_kind = match kind {
                Kind::Road(class) if in_tunnel[run_start] => Kind::Tunnel(class),
                other => other,
            };
            if section.inner.is_some() {
                rings.push((stretch_kind, ribbon(run_start, step, &median_right_line, &right_line, lift)));
                rings.push((stretch_kind, ribbon(run_start, step, &left_line, &median_left_line, lift)));
            } else {
                rings.push((stretch_kind, ribbon(run_start, step, &left_line, &right_line, lift)));
            }
            run_start = step;
        }
    }
    // 邊線向內緩和讓出的路面仍然存在，作安靜地面補回。
    let eased_inward = |edge_index: usize| offsets.iter().any(|o| o[edge_index] < -JOINT_NOISE);
    if eased_inward(0) {
        rings.push((Kind::Quiet, full_band(&right_line, &|_| outer_right, lift)));
    }
    if eased_inward(1) {
        rings.push((Kind::Quiet, full_band(&|_| -outer_left, &left_line, lift)));
    }
    if section.inner.is_some() {
        if offsets.iter().any(|o| o[2] > JOINT_NOISE) {
            rings.push((Kind::Quiet, full_band(&|_| inner[0], &median_right_line, lift)));
        }
        if offsets.iter().any(|o| o[3] > JOINT_NOISE) {
            rings.push((Kind::Quiet, full_band(&median_left_line, &|_| -inner[1], lift)));
        }
    }
    for strip in &section.strips {
        rings.push((Kind::Quiet, full_band(&|_| strip[0], &|_| strip[1], strip[2])));
    }
    RoadShape { rings }
}

/// 地圖中各道路的切面，以物件索引標示。
pub fn road_sections(map: &Map, definitions: &Definitions, looks: &Looks) -> Vec<(usize, Section)> {
    // 逐物件查切面平行進行，結果按地圖次序合併。
    let jobs: Vec<usize> = (0..map.items.len()).collect();
    crate::threads::in_order_telling(
        &jobs,
        64,
        |&index| {
            let item = &map.items[index];
            let ItemData::Road { look, sides, city_sidewalks, flags, .. } = &item.data else { return None };
            // 在遊戲地圖上隱藏的道路仍然存在；只有秘密道路要先被發現。
            if flags.secret || !definitions.road_looks.contains_key(look) {
                return None;
            }
            let table = looks.get(*look)?;
            let sidewalks = city_sidewalks.map_or([0.0, 0.0], sidewalk_widths);
            Some((index, looks.section(table, sides, sidewalks)?))
        },
        &mut |_| {},
    )
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edge_eases_over_twenty_times_its_difference() {
        let edge = Edge { start: 1.0, end: 0.0 };
        assert!((edge.at(0.0, 500.0) - 1.0).abs() < 1e-9);
        assert!((edge.at(10.0, 500.0) - 0.5).abs() < 1e-9);
        assert_eq!(edge.at(20.0, 500.0), 0.0);
    }

    #[test]
    fn differences_no_joint_has_are_left_alone() {
        assert_eq!(Edge { start: 0.04, end: 0.0 }.at(0.0, 100.0), 0.0);
        assert_eq!(Edge { start: 5.0, end: 0.0 }.at(0.0, 100.0), 0.0);
    }

    #[test]
    fn a_short_chain_wanting_the_same_both_ways_holds() {
        let edge = Edge { start: 1.0, end: 1.0 };
        assert!((edge.at(30.0, 60.0) - 1.0).abs() < 1e-9);
        // 鏈夠長時，中段回到道路自身寬度。
        assert_eq!(edge.at(250.0, 500.0), 0.0);
    }

    fn look_unit(attributes: &[(&str, &str)]) -> sii::Unit {
        sii::Unit {
            class: "road_look".into(),
            name: "road.test".into(),
            attributes: attributes.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect(),
        }
    }

    #[test]
    fn an_undrawn_roads_lanes_are_where_the_game_has_them() {
        let right = ("lanes_right", "traffic_lane.slow_road");
        let left = ("lanes_left", "traffic_lane.slow_road");
        assert_eq!(undrawn_lane_reach(&look_unit(&[right])), [0.0, 4.5]);
        assert_eq!(undrawn_lane_reach(&look_unit(&[right, right])), [4.5, 4.5]);
        assert_eq!(undrawn_lane_reach(&look_unit(&[right, right, right])), [4.5, 9.0]);
        assert_eq!(undrawn_lane_reach(&look_unit(&[left])), [4.5, 0.0]);
        assert_eq!(undrawn_lane_reach(&look_unit(&[left, right])), [4.5, 4.5]);
        let narrow = [left, right, ("lane_offsets_left", "(-1.5, 0.0)"), ("lane_offsets_right", "(-1.5, 0.0)")];
        assert_eq!(undrawn_lane_reach(&look_unit(&narrow)), [3.0, 3.0]);
    }

    #[test]
    fn sidewalks_are_read_as_the_game_stores_them() {
        assert_eq!(sidewalk_widths(0b0100), [8.0, 4.0]);
        assert_eq!(sidewalk_widths(0b1011), [0.0, 2.0]);
    }

    #[test]
    fn easing_thresholds_are_exact() {
        // 恰在下限歸零，恰在上限仍緩和；負差異對稱處理。
        assert_eq!(Edge { start: 0.05, end: 0.0 }.at(0.0, 500.0), 0.0);
        assert_eq!(Edge { start: 4.0, end: 0.0 }.at(0.0, 500.0), 4.0);
        assert_eq!(Edge { start: -1.0, end: 0.0 }.at(0.0, 500.0), -1.0);
        assert!((Edge { start: -1.0, end: 0.0 }.at(10.0, 500.0) + 0.5).abs() < 1e-9);
        // 兩端反向不進入保持模式，中點兩邊互相抵銷。
        assert_eq!(Edge { start: 1.0, end: -1.0 }.at(30.0, 60.0), 0.0);
    }

    #[test]
    fn sidewalk_codes_cover_all_widths() {
        assert_eq!(sidewalk_widths(0b0000), [8.0, 8.0]);
        assert_eq!(sidewalk_widths(0b1111), [0.0, 0.0]);
        assert_eq!(sidewalk_widths(0b1000), [8.0, 2.0]);
        assert_eq!(sidewalk_widths(0b0110), [2.0, 4.0]);
    }

    fn section_of(outer: [f64; 2], inner: Option<[f64; 2]>) -> Section {
        Section { outer, inner, strips: Vec::new(), ground_from: outer }
    }

    #[test]
    fn halfway_splits_the_difference_and_mirrors_when_reversed() {
        let own = section_of([5.0, 5.0], Some([1.0, 1.0]));
        let other = section_of([7.0, 3.0], Some([2.0, 0.0]));
        assert_eq!(halfway(&own, true, &other, false), [1.0, -1.0, 0.5, -0.5]);
        // 對方同向抵達代表逆向相接，左右互換後再各走一半。
        assert_eq!(halfway(&own, true, &other, true), [-1.0, 1.0, -0.5, 0.5]);
        let plain = section_of([5.0, 5.0], None);
        assert_eq!(halfway(&plain, true, &other, false), [1.0, -1.0, 0.0, 0.0]);
    }

    #[test]
    fn sections_match_within_tolerance_and_direction() {
        let a = section_of([5.0, 3.0], Some([1.0, 2.0]));
        assert!(sections_match(&a, &section_of([5.04, 3.0], Some([1.0, 2.0])), true));
        assert!(!sections_match(&a, &section_of([5.06, 3.0], Some([1.0, 2.0])), true));
        assert!(sections_match(&a, &section_of([3.0, 5.0], Some([2.0, 1.0])), false));
        assert!(!sections_match(&a, &section_of([5.0, 3.0], None), true));
    }

    #[test]
    fn footpaths_are_quiet_and_rails_are_rails() {
        let footpath = Look { no_lanes: true, ..Look::default() };
        assert_eq!(road_kind(&footpath, RoadClass::Rail), Kind::Quiet);
        let plain = Look::default();
        assert_eq!(road_kind(&plain, RoadClass::Rail), Kind::Rail);
        assert_eq!(road_kind(&plain, RoadClass::Local), Kind::Road(RoadClass::Local));
    }

    #[test]
    fn undrawn_rail_lanes_use_the_track_width() {
        let rail = [("lanes_right", "traffic_lane.rail")];
        assert_eq!(undrawn_lane_reach(&look_unit(&rail)), [TRACK_HALF - LANE_HALF, TRACK_HALF + LANE_HALF]);
        assert_eq!(undrawn_lane_reach(&look_unit(&[])), [0.0, 0.0]);
    }
}
