//! 向量圖磚的產生：把地圖要素按縮放級別切成方格，以 Mapbox Vector Tile
//! 格式寫出，令駕駛室地圖只載入畫面範圍內的資料。
//!
//! 產生方式由上而下：父圖磚的形狀裁剪出子圖磚，避免每一級都重新處理
//! 整幅地圖。要素自其最低縮放級別起出現，並按該級別的像素大小簡化；
//! 最後一級用更細的座標單位，因為地圖會再放大超過該級別顯示。
//!
//! 上層圖磚先順序產生，到指定級別後把各棵子樹分給多條執行緒並行處理，
//! 較大的子樹先開始，以免最後只剩一棵長尾。純海面圖磚不逐塊寫檔，
//! 改為登記清單並為每個級別保留一塊代表圖磚，讀取時再還原。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Web Mercator 世界座標：x、y 均為 0 至 1，西至東、北至南。
pub type Mercator = [f64; 2];

#[derive(Clone, Debug, PartialEq)]
/// 要素屬性的值。
pub enum Value {
    Str(String),
    Num(f64),
    Bool(bool),
}

#[derive(Clone, Debug, PartialEq)]
/// 要素的形狀：地點、線條組，或多邊形（外框加孔洞）。
pub enum Geometry {
    Point(Mercator),
    Lines(Vec<Vec<Mercator>>),
    Polygon(Vec<Vec<Mercator>>),
}

#[derive(Clone, Debug, PartialEq)]
/// 一個待切入圖磚的地圖要素，連同其出現的縮放範圍與屬性。
pub struct Feature {
    pub layer: &'static str,
    pub minzoom: u8,
    pub maxzoom: u8,
    pub props: Vec<(&'static str, Value)>,
    pub geometry: Geometry,
}

#[derive(Clone, Copy, Debug)]
/// 圖磚產生的選項：縮放範圍、座標單位、邊界緩衝與追加模式。
pub struct TileOptions {
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub extent: u32,
    pub max_extent: u32,
    pub buffer: f64,
    pub append: bool,
}

impl Default for TileOptions {
    fn default() -> Self {
        Self { min_zoom: 6, max_zoom: 14, extent: 4096, max_extent: 16384, buffer: 1.0 / 64.0, append: false }
    }
}

/// 把一塊圖磚寫入目錄；純海面者改為登記，追加模式則接在既有內容之後。
fn store_tile_bytes(
    dir: &Path,
    (z, x, y): (u8, u32, u32),
    bytes: &[u8],
    TileOptions { append, buffer, .. }: TileOptions,
    sea: Option<&SeaTiles>,
) -> std::io::Result<bool> {
    if let Some(sea) = sea
        && !append
        && is_sea_only(bytes, buffer)
    {
        sea.withhold(z, x, y, bytes);
        return Ok(false);
    }
    let folder = dir.join(z.to_string()).join(x.to_string());
    std::fs::create_dir_all(&folder)?;
    let path = folder.join(format!("{y}.pbf"));
    if let Some(under) = sea.filter(|_| append).and_then(|sea| sea.release(z, x, y)) {
        std::fs::write(path, [under.as_slice(), bytes].concat())?;
    } else if append {
        use std::io::Write;
        std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(bytes)?;
    } else {
        std::fs::write(path, bytes)?;
    }
    Ok(true)
}
/// 開闊海面所屬的圖層名稱。
pub const SEA_LAYER: &str = "sea";
/// 純海面圖磚清單的檔案名稱。
pub const SEA_INDEX: &str = "sea.json";
const SEA_DIR_NAME: &str = "sea";

#[derive(Default)]
/// 純海面而保留未寫的圖磚登記表，可供多條執行緒共用。
pub struct SeaTiles {
    inner: Mutex<SeaRegistry>,
}

#[derive(Default)]
struct SeaRegistry {
    withheld: std::collections::BTreeSet<(u8, u32, u32)>,
    representative: std::collections::BTreeMap<u8, Vec<u8>>,
}

impl SeaTiles {
    fn guard(&self) -> std::sync::MutexGuard<'_, SeaRegistry> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn withhold(&self, z: u8, x: u32, y: u32, bytes: &[u8]) {
        let mut inner = self.guard();
        inner.withheld.insert((z, x, y));
        let kept = inner.representative.entry(z).or_insert_with(|| bytes.to_vec());
        if bytes < kept.as_slice() {
            *kept = bytes.to_vec();
        }
    }

    fn release(&self, z: u8, x: u32, y: u32) -> Option<Vec<u8>> {
        let mut inner = self.guard();
        if !inner.withheld.remove(&(z, x, y)) {
            return None;
        }
        inner.representative.get(&z).cloned()
    }

    /// 已登記保留的圖磚數量。
    pub fn len(&self) -> usize {
        self.guard().withheld.len()
    }

    /// 是否沒有任何保留圖磚。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 寫出清單與各級別的代表海面圖磚；沒有保留圖磚時不寫任何檔案。
    pub fn write(&self, dir: &Path) -> std::io::Result<bool> {
        let inner = self.guard();
        if inner.withheld.is_empty() {
            return Ok(false);
        }
        let runs = grouped_sea_runs(&inner.withheld);
        std::fs::create_dir_all(dir.join(SEA_DIR_NAME))?;
        let mut zooms = serde_json::Map::new();
        for (z, rows) in runs {
            let file = format!("{SEA_DIR_NAME}/{z}.pbf");
            std::fs::write(dir.join(&file), &inner.representative[&z])?;
            zooms.insert(z.to_string(), serde_json::json!({ "tile": file, "rows": rows }));
        }
        std::fs::write(dir.join(SEA_INDEX), serde_json::json!({ "zooms": zooms }).to_string())?;
        Ok(true)
    }
}

/// 判斷圖磚內容是否只有覆蓋全塊並越過邊界緩衝的海面方形。
pub fn is_sea_only(tile: &[u8], buffer: f64) -> bool {
    check_sea_square(tile, buffer).unwrap_or(false)
}

/// Protocol Buffers 欄位的兩種形態：整數或位元組串。
enum WireField<'a> {
    Whole(u64),
    Octets(&'a [u8]),
}

/// 解碼一個 varint 並推進讀取位置。
fn decode_varint(at: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = at.split_first()?;
        *at = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// 解析一則訊息的全部欄位；格式不合時回傳 `None`。
fn parse_wire_fields(mut at: &[u8]) -> Option<Vec<(u64, WireField<'_>)>> {
    let mut out = Vec::new();
    while !at.is_empty() {
        let key = decode_varint(&mut at)?;
        let field = match key & 7 {
            0 => WireField::Whole(decode_varint(&mut at)?),
            2 => {
                let length = usize::try_from(decode_varint(&mut at)?).ok()?;
                let (bytes, rest) = (at.get(..length)?, at.get(length..)?);
                at = rest;
                WireField::Octets(bytes)
            }
            _ => return None,
        };
        out.push((key >> 3, field));
    }
    Some(out)
}

/// 逐欄核對圖磚是否為單一海面方形的嚴格形態。
fn check_sea_square(tile: &[u8], buffer: f64) -> Option<bool> {
    let tile_fields = parse_wire_fields(tile)?;
    let [(3, WireField::Octets(layer))] = tile_fields[..] else { return Some(false) };
    let (mut name, mut features, mut extent) = (None, Vec::new(), 4096u64);
    for (number, field) in parse_wire_fields(layer)? {
        match (number, field) {
            (15, WireField::Whole(_)) => {}
            (1, WireField::Octets(text)) => name = Some(text),
            (2, WireField::Octets(feature)) => features.push(feature),
            (5, WireField::Whole(units)) => extent = units,
            _ => return Some(false),
        }
    }
    let [feature] = features[..] else { return Some(false) };
    if name != Some(SEA_LAYER.as_bytes()) {
        return Some(false);
    }
    let (mut kind, mut geometry) = (None, None);
    for (number, field) in parse_wire_fields(feature)? {
        match (number, field) {
            (3, WireField::Whole(value)) => kind = Some(value),
            (4, WireField::Octets(commands)) => geometry = Some(commands),
            _ => return Some(false),
        }
    }
    let (Some(3), Some(mut commands)) = (kind, geometry) else { return Some(false) };
    let mut words = Vec::new();
    while !commands.is_empty() {
        words.push(decode_varint(&mut commands)?);
    }
    let [move_to, first @ .., close] = &words[..] else { return Some(false) };
    let (Some(&line_to), true) = (first.get(2), *move_to == (1 << 3) | 1 && *close == (1 << 3) | 7) else {
        return Some(false);
    };
    let count = (line_to >> 3) as usize;
    if line_to & 7 != 2 || first.len() != 3 + 2 * count {
        return Some(false);
    }
    let mut point = [0i64; 2];
    let mut points = Vec::with_capacity(count + 1);
    for pair in [&first[..2], &first[3..]].concat().chunks(2) {
        point = [point[0] + unzigzag(pair[0]), point[1] + unzigzag(pair[1])];
        points.push(point);
    }
    let low = [points.iter().map(|p| p[0]).min()?, points.iter().map(|p| p[1]).min()?];
    let high = [points.iter().map(|p| p[0]).max()?, points.iter().map(|p| p[1]).max()?];
    let extent = i64::try_from(extent).ok()?;
    let past = (extent as f64 * buffer).round() as i64;
    let covers = low[0] <= -past && low[1] <= -past && high[0] >= extent + past && high[1] >= extent + past;
    let corners = points.iter().all(|p| (p[0] == low[0] || p[0] == high[0]) && (p[1] == low[1] || p[1] == high[1]));
    let mut distinct = points.clone();
    distinct.sort_unstable();
    distinct.dedup();
    let sides = (0..points.len()).all(|i| {
        let (a, b) = (points[i], points[(i + 1) % points.len()]);
        (a[0] == b[0]) != (a[1] == b[1]) || a == b
    });
    Some(covers && corners && distinct.len() == 4 && sides)
}

/// 把保留未寫的海面圖磚按縮放級別與行列分組，同行相鄰者合併成一段。
fn grouped_sea_runs(
    withheld: &std::collections::BTreeSet<(u8, u32, u32)>,
) -> std::collections::BTreeMap<u8, Vec<[u32; 3]>> {
    let mut runs: std::collections::BTreeMap<u8, Vec<[u32; 3]>> = std::collections::BTreeMap::new();
    let mut by_row: Vec<(u8, u32, u32)> = withheld.iter().map(|&(z, x, y)| (z, y, x)).collect();
    by_row.sort_unstable();
    for (z, y, x) in by_row {
        let zoom = runs.entry(z).or_default();
        match zoom.last_mut() {
            Some(run) if run[0] == y && run[2] + 1 == x => run[2] = x,
            _ => zoom.push([y, x, x]),
        }
    }
    runs
}

/// 還原 zigzag 編碼的有號整數。
fn unzigzag(word: u64) -> i64 {
    ((word >> 1) as i64) ^ -((word & 1) as i64)
}

/// 圖磚下一級的四個子圖磚座標，次序固定。
fn child_tiles(x: u32, y: u32) -> [(u32, u32); 4] {
    [(2 * x, 2 * y), (2 * x + 1, 2 * y), (2 * x, 2 * y + 1), (2 * x + 1, 2 * y + 1)]
}

/// 兩個邊界盒是否相交（邊界相觸亦算）。
fn boxes_overlap(a: [f64; 4], bounds: [f64; 4]) -> bool {
    a[0] <= bounds[2] && a[2] >= bounds[0] && a[1] <= bounds[3] && a[3] >= bounds[1]
}

/// 邊界盒是否完全落在範圍之內。
fn box_within(a: [f64; 4], bounds: [f64; 4]) -> bool {
    a[0] >= bounds[0] && a[2] <= bounds[2] && a[1] >= bounds[1] && a[3] <= bounds[3]
}

/// 把一串 u32 以 varint 連續打包。
fn packed_u32s(values: &[u32]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for value in values {
        varint(&mut bytes, *value as u64);
    }
    bytes
}

/// 把浮點座標四捨五入成圖磚單位，並去掉相鄰重複點。
fn quantize_points(points: &[[f64; 2]]) -> Vec<[i64; 2]> {
    let mut out: Vec<[i64; 2]> = Vec::with_capacity(points.len());
    for p in points {
        let q = [p[0].round() as i64, p[1].round() as i64];
        if out.last() != Some(&q) {
            out.push(q);
        }
    }
    out
}

/// 正在切分的要素：共用的屬性、形狀與邊界盒。
struct TileItem {
    meta: Arc<FeatureMeta>,
    shape: Arc<Geometry>,
    extent_box: [f64; 4],
}

struct FeatureMeta {
    layer: &'static str,
    minzoom: u8,
    maxzoom: u8,
    props: Vec<(&'static str, Value)>,
}

impl TileItem {
    fn from_feature(feature: Feature) -> Option<Self> {
        let Feature { layer, minzoom, maxzoom, props, geometry } = feature;
        let extent_box = geometry_box(&geometry)?;
        Some(Self { meta: Arc::new(FeatureMeta { layer, minzoom, maxzoom, props }), shape: Arc::new(geometry), extent_box })
    }
}

fn merge_boxes(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

fn geometry_box(geometry: &Geometry) -> Option<[f64; 4]> {
    let parts = match geometry {
        Geometry::Point(p) => return Some([p[0], p[1], p[0], p[1]]),
        Geometry::Lines(lines) => lines,
        Geometry::Polygon(rings) => rings,
    };
    parts.iter().flatten().map(|p| [p[0], p[1], p[0], p[1]]).reduce(merge_boxes)
}

/// 取出在某圖磚範圍內的要素，超出部分裁剪掉。
fn items_for_tile(items: &[TileItem], z: u8, bounds: [f64; 4]) -> Vec<TileItem> {
    items
        .iter()
        .filter(|item| item.meta.maxzoom >= z && boxes_overlap(item.extent_box, bounds))
        .filter_map(|item| {
            let inside = box_within(item.extent_box, bounds);
            let geometry = if inside { item.shape.clone() } else { Arc::new(clip_geometry(&item.shape, bounds)?) };
            let extent_box = geometry_box(&geometry)?;
            Some(TileItem { meta: item.meta.clone(), shape: geometry, extent_box })
        })
        .collect()
}

/// 把形狀裁剪到矩形範圍之內。
fn clip_geometry(geometry: &Geometry, bounds: [f64; 4]) -> Option<Geometry> {
    match geometry {
        Geometry::Point(p) => (bounds[0] <= p[0] && p[0] <= bounds[2] && bounds[1] <= p[1] && p[1] <= bounds[3])
            .then_some(geometry.clone()),
        Geometry::Lines(lines) => {
            let pieces: Vec<Vec<Mercator>> = lines.iter().flat_map(|line| clip_polyline(line, bounds)).collect();
            (!pieces.is_empty()).then_some(Geometry::Lines(pieces))
        }
        Geometry::Polygon(rings) => {
            let outline = clip_polygon_ring(&rings[0], bounds);
            if outline.len() < 3 {
                return None;
            }
            let mut clipped = vec![outline];
            clipped.extend(rings[1..].iter().map(|hole| clip_polygon_ring(hole, bounds)).filter(|hole| hole.len() >= 3));
            Some(Geometry::Polygon(clipped))
        }
    }
}

/// 把折線裁剪到矩形之內，回傳保留下來的各段。
fn clip_polyline(line: &[Mercator], [x0, y0, x1, y1]: [f64; 4]) -> Vec<Vec<Mercator>> {
    let mut pieces = Vec::new();
    let mut current: Vec<Mercator> = Vec::new();
    let mut open = false;
    for pair in line.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        let mut visible = true;
        for (p, q) in [(-dx, a[0] - x0), (dx, x1 - a[0]), (-dy, a[1] - y0), (dy, y1 - a[1])] {
            if p == 0.0 {
                if q < 0.0 {
                    visible = false;
                }
            } else {
                let t = q / p;
                if p < 0.0 {
                    t0 = t0.max(t);
                } else {
                    t1 = t1.min(t);
                }
            }
        }
        if !visible || t0 > t1 {
            if current.len() >= 2 {
                pieces.push(std::mem::take(&mut current));
            }
            current.clear();
            open = false;
            continue;
        }
        let start = if t0 <= 0.0 { a } else { [a[0] + t0 * dx, a[1] + t0 * dy] };
        let end = if t1 >= 1.0 { b } else { [a[0] + t1 * dx, a[1] + t1 * dy] };
        if !(open && t0 <= 0.0) {
            if current.len() >= 2 {
                pieces.push(std::mem::take(&mut current));
            }
            current = vec![start];
        }
        current.push(end);
        open = t1 >= 1.0;
        if !open {
            pieces.push(std::mem::take(&mut current));
        }
    }
    if current.len() >= 2 {
        pieces.push(current);
    }
    pieces
}

/// 把多邊形環逐邊裁剪到矩形之內。
fn clip_polygon_ring(ring: &[Mercator], [x0, y0, x1, y1]: [f64; 4]) -> Vec<Mercator> {
    let mut points = ring.to_vec();
    let edges: [(usize, f64, bool); 4] = [(0, x0, true), (0, x1, false), (1, y0, true), (1, y1, false)];
    for (axis, limit, keep_above) in edges {
        if points.is_empty() {
            break;
        }
        let inside = |p: &Mercator| if keep_above { p[axis] >= limit } else { p[axis] <= limit };
        let mut next = Vec::with_capacity(points.len());
        for i in 0..points.len() {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            let (a_in, b_in) = (inside(&a), inside(&b));
            if a_in {
                next.push(a);
            }
            if a_in != b_in {
                let t = (limit - a[axis]) / (b[axis] - a[axis]);
                next.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
            }
        }
        points = next;
    }
    points
}

/// 以 Douglas-Peucker 方法去掉偏離鄰點連線不足容差的點。
fn thin_polyline(line: &[[f64; 2]], tolerance: f64) -> Vec<[f64; 2]> {
    if line.len() < 3 {
        return line.to_vec();
    }
    let mut keep = vec![false; line.len()];
    keep[0] = true;
    keep[line.len() - 1] = true;
    let mut stack = vec![(0, line.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (mut worst, mut index) = (0.0, 0);
        for i in a + 1..b {
            let d = point_segment_gap(line[i], line[a], line[b]);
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

fn point_segment_gap(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length2 = dx * dx + dy * dy;
    let t = if length2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length2).clamp(0.0, 1.0) } else { 0.0 };
    ((p[0] - a[0] - t * dx).powi(2) + (p[1] - a[1] - t * dy).powi(2)).sqrt()
}

/// 環的有號面積兩倍；y 向下時正值代表畫面上順時針。
fn ring_twice_area(ring: &[[i64; 2]]) -> i64 {
    (0..ring.len())
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum()
}

#[derive(Default)]
/// 一個圖層的累積器：已編碼要素與共用的鍵、值表。
struct LayerAccumulator {
    encoded_features: Vec<Vec<u8>>,
    keys: Vec<&'static str>,
    values: Vec<Value>,
    key_index: HashMap<&'static str, u32>,
    value_index: HashMap<DedupKey, u32>,
}

impl LayerAccumulator {
    fn intern_key(&mut self, key: &'static str) -> u32 {
        *self.key_index.entry(key).or_insert_with(|| {
            self.keys.push(key);
            (self.keys.len() - 1) as u32
        })
    }

    fn intern_value(&mut self, value: &Value) -> u32 {
        let next = self.values.len() as u32;
        let at = match DedupKey::for_value(value) {
            Some(key) => *self.value_index.entry(key).or_insert(next),
            None => next,
        };
        if at == next {
            self.values.push(value.clone());
        }
        at
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
/// 屬性值的去重鍵；NaN 不等於任何值，故不產生鍵。
enum DedupKey {
    Str(String),
    Num(u64),
    Bool(bool),
}

impl DedupKey {
    fn for_value(value: &Value) -> Option<Self> {
        Some(match value {
            Value::Str(text) => Self::Str(text.clone()),
            Value::Num(number) if number.is_nan() => return None,
            Value::Num(number) => Self::Num(if *number == 0.0 { 0f64.to_bits() } else { number.to_bits() }),
            Value::Bool(yes) => Self::Bool(*yes),
        })
    }
}

/// 把圖磚內的要素編碼成向量圖磚位元組；無可顯示內容時回傳 `None`。
fn build_tile_bytes(items: &[TileItem], z: u8, x: u32, y: u32, extent: u32, options: TileOptions) -> Option<Vec<u8>> {
    let scale = (1u64 << z) as f64;
    let units = extent as f64;
    let to_tile = |p: &Mercator| [(p[0] * scale - x as f64) * units, (p[1] * scale - y as f64) * units];
    let pixels = if z == options.max_zoom { 512.0 * (options.max_extent / options.extent) as f64 } else { 512.0 };
    let tolerance = units / pixels * 0.5;

    let mut layers: Vec<(&'static str, LayerAccumulator)> = Vec::new();
    for item in items.iter().filter(|item| (item.meta.minzoom..=item.meta.maxzoom).contains(&z)) {
        let Some(geometry) = build_geometry_commands(&item.shape, &to_tile, tolerance) else { continue };
        let layer = match layers.iter().position(|(name, _)| *name == item.meta.layer) {
            Some(index) => &mut layers[index].1,
            None => {
                layers.push((item.meta.layer, LayerAccumulator::default()));
                &mut layers.last_mut().unwrap().1
            }
        };
        let mut tags = Vec::new();
        for (key, value) in &item.meta.props {
            tags.push(layer.intern_key(key));
            tags.push(layer.intern_value(value));
        }
        let mut feature = Vec::new();
        if !tags.is_empty() {
            bytes_field(&mut feature, 2, &packed_u32s(&tags));
        }
        let kind = match *item.shape {
            Geometry::Point(_) => 1,
            Geometry::Lines(_) => 2,
            Geometry::Polygon(_) => 3,
        };
        varint_field(&mut feature, 3, kind);
        bytes_field(&mut feature, 4, &packed_u32s(&geometry));
        layer.encoded_features.push(feature);
    }
    if layers.is_empty() {
        return None;
    }
    let mut tile = Vec::new();
    for (name, layer) in layers {
        let mut bytes = Vec::new();
        varint_field(&mut bytes, 15, 2);
        bytes_field(&mut bytes, 1, name.as_bytes());
        for feature in &layer.encoded_features {
            bytes_field(&mut bytes, 2, feature);
        }
        for key in &layer.keys {
            bytes_field(&mut bytes, 3, key.as_bytes());
        }
        for value in &layer.values {
            let mut encoded = Vec::new();
            match value {
                Value::Str(text) => bytes_field(&mut encoded, 1, text.as_bytes()),
                Value::Num(number) => {
                    varint(&mut encoded, (3 << 3) | 1);
                    encoded.extend(number.to_le_bytes());
                }
                Value::Bool(flag) => varint_field(&mut encoded, 7, *flag as u64),
            }
            bytes_field(&mut bytes, 4, &encoded);
        }
        varint_field(&mut bytes, 5, extent as u64);
        bytes_field(&mut tile, 3, &bytes);
    }
    Some(tile)
}

/// 把形狀編碼成繪圖指令；簡化後消失的形狀回傳 `None`。
fn build_geometry_commands(geometry: &Geometry, to_tile: &impl Fn(&Mercator) -> [f64; 2], tolerance: f64) -> Option<Vec<u32>> {
    let mut commands = Vec::new();
    let mut cursor = [0i64; 2];
    let mut draw = |commands: &mut Vec<u32>, points: &[[i64; 2]], close: bool| {
        commands.push(command(1, 1));
        push_point(commands, &mut cursor, points[0]);
        commands.push(command(2, points.len() as u32 - 1));
        for &p in &points[1..] {
            push_point(commands, &mut cursor, p);
        }
        if close {
            commands.push(command(7, 1));
        }
    };
    match geometry {
        Geometry::Point(p) => {
            let [x, y] = to_tile(p);
            commands.push(command(1, 1));
            push_point(&mut commands, &mut cursor, [x.round() as i64, y.round() as i64]);
        }
        Geometry::Lines(lines) => {
            for line in lines {
                let points: Vec<[f64; 2]> = line.iter().map(to_tile).collect();
                let points = quantize_points(&thin_polyline(&points, tolerance));
                let length: f64 =
                    points.windows(2).map(|w| ((w[1][0] - w[0][0]) as f64).hypot((w[1][1] - w[0][1]) as f64)).sum();
                if points.len() >= 2 && length >= tolerance * 2.0 {
                    draw(&mut commands, &points, false);
                }
            }
        }
        Geometry::Polygon(rings) => {
            for (index, ring) in rings.iter().enumerate() {
                let Some(first) = ring.first() else {
                    if index == 0 {
                        return None;
                    }
                    continue;
                };
                let mut points: Vec<[f64; 2]> = ring.iter().map(to_tile).collect();
                points.push(to_tile(first));
                let mut points = quantize_points(&thin_polyline(&points, tolerance));
                if points.len() > 1 && points.first() == points.last() {
                    points.pop();
                }
                if points.len() < 3 {
                    if index == 0 {
                        return None;
                    }
                    continue;
                }
                let area = ring_twice_area(&points);
                if area == 0 {
                    if index == 0 {
                        return None;
                    }
                    continue;
                }
                if (area > 0) != (index == 0) {
                    points.reverse();
                }
                draw(&mut commands, &points, true);
            }
        }
    }
    (!commands.is_empty()).then_some(commands)
}

pub(crate) fn command(id: u32, count: u32) -> u32 {
    (id & 7) | (count << 3)
}

pub(crate) fn push_point(commands: &mut Vec<u32>, cursor: &mut [i64; 2], p: [i64; 2]) {
    let zigzag = |n: i64| ((n << 1) ^ (n >> 63)) as u32;
    commands.push(zigzag(p[0] - cursor[0]));
    commands.push(zigzag(p[1] - cursor[1]));
    *cursor = p;
}

pub(crate) fn varint(bytes: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        bytes.push((value as u8) | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
}

pub(crate) fn varint_field(bytes: &mut Vec<u8>, field: u32, value: u64) {
    varint(bytes, (field as u64) << 3);
    varint(bytes, value);
}

pub(crate) fn bytes_field(bytes: &mut Vec<u8>, field: u32, value: &[u8]) {
    varint(bytes, ((field as u64) << 3) | 2);
    varint(bytes, value.len() as u64);
    bytes.extend(value);
}

/// 把全部要素切成圖磚寫入目錄，回傳實際寫出的檔案數，並報告進度。
pub fn write_tiles(
    features: Vec<Feature>,
    options: TileOptions,
    dir: &Path,
    sea: Option<&SeaTiles>,
    progress: &mut dyn FnMut(f32),
) -> std::io::Result<usize> {
    progress(0.0);
    let items: Vec<TileItem> = features.into_iter().filter_map(TileItem::from_feature).collect();
    let Some(all) = items.iter().map(|item| item.extent_box).reduce(merge_boxes) else { return Ok(0) };

    let z = options.min_zoom;
    let scale = (1u64 << z) as f64;
    let range =
        |lo: f64, hi: f64| ((lo * scale).floor().max(0.0) as u32)..=((hi * scale).floor().min(scale - 1.0) as u32);
    let split = options.max_zoom.min(PARALLEL_ZOOM).max(z);
    let mut tasks = Vec::new();
    let mut written = 0;
    for x in range(all[0], all[2]) {
        for y in range(all[1], all[3]) {
            let tile_items = items_for_tile(&items, z, padded_tile_rect(z, x, y, options.buffer));
            if !tile_items.is_empty() {
                written += walk_upper_levels(z, x, y, tile_items, split, options, dir, sea, &mut tasks)?;
            }
        }
    }
    drop(items);
    progress(0.1);
    tasks.sort_by_key(|(_, _, items)| items.len());
    let total = tasks.len().max(1);
    let finished = AtomicUsize::new(0);
    let tasks = Mutex::new(tasks);
    let written = Mutex::new(written);
    let failure = Mutex::new(None);
    let threads = crate::threads::for_a_build();
    let working = AtomicUsize::new(threads);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let _leaving = crate::threads::Leaving(&working);
                while failure.lock().unwrap().is_none()
                    && let Some((x, y, tile_items)) = tasks.lock().unwrap().pop()
                {
                    match emit_tile_tree(split, x, y, tile_items, options, dir, sea) {
                        Ok(count) => *written.lock().unwrap() += count,
                        Err(error) => {
                            failure.lock().unwrap().get_or_insert(error);
                        }
                    }
                    finished.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        while crate::threads::any_working(&working) {
            progress(0.1 + 0.9 * finished.load(Ordering::Relaxed) as f32 / total as f32);
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    });
    progress(1.0);
    match failure.into_inner().unwrap() {
        Some(error) => Err(error),
        None => Ok(written.into_inner().unwrap()),
    }
}

/// 自此縮放級別起改為多執行緒並行產生。
const PARALLEL_ZOOM: u8 = 10;

#[allow(clippy::too_many_arguments)]
/// 順序產生上層圖磚，並把到達並行級別的子樹排入工作清單。
fn walk_upper_levels(
    z: u8,
    x: u32,
    y: u32,
    items: Vec<TileItem>,
    split: u8,
    options: TileOptions,
    dir: &Path,
    sea: Option<&SeaTiles>,
    tasks: &mut Vec<(u32, u32, Vec<TileItem>)>,
) -> std::io::Result<usize> {
    if z == split {
        tasks.push((x, y, items));
        return Ok(0);
    }
    let mut written = 0;
    if let Some(bytes) = build_tile_bytes(&items, z, x, y, options.extent, options) {
        written += usize::from(store_tile_bytes(dir, (z, x, y), &bytes, options, sea)?);
    }
    for (cx, cy) in child_tiles(x, y) {
        let child = items_for_tile(&items, z + 1, padded_tile_rect(z + 1, cx, cy, options.buffer));
        if !child.is_empty() {
            written += walk_upper_levels(z + 1, cx, cy, child, split, options, dir, sea, tasks)?;
        }
    }
    Ok(written)
}

/// 產生一塊圖磚及其全部後代。
fn emit_tile_tree(
    z: u8,
    x: u32,
    y: u32,
    items: Vec<TileItem>,
    options: TileOptions,
    dir: &Path,
    sea: Option<&SeaTiles>,
) -> std::io::Result<usize> {
    let mut written = 0;
    let last = z == options.max_zoom;
    let extent = if last { options.max_extent } else { options.extent };
    let bytes = build_tile_bytes(&items, z, x, y, extent, options);
    if let Some(bytes) = bytes {
        written += usize::from(store_tile_bytes(dir, (z, x, y), &bytes, options, sea)?);
    }
    if !last {
        for (cx, cy) in child_tiles(x, y) {
            let child = items_for_tile(&items, z + 1, padded_tile_rect(z + 1, cx, cy, options.buffer));
            if !child.is_empty() {
                written += emit_tile_tree(z + 1, cx, cy, child, options, dir, sea)?;
            }
        }
    }
    Ok(written)
}

/// 圖磚在世界座標中的範圍，四邊各按緩衝比例外擴。
fn padded_tile_rect(z: u8, x: u32, y: u32, buffer: f64) -> [f64; 4] {
    let size = 1.0 / (1u64 << z) as f64;
    let pad = size * buffer;
    [x as f64 * size - pad, y as f64 * size - pad, (x + 1) as f64 * size + pad, (y + 1) as f64 * size + pad]
}

/// 統計目錄中各縮放級別已寫出的圖磚數。
pub fn count_tiles(dir: &Path) -> HashMap<u8, usize> {
    let mut counts = HashMap::new();
    for z in 0..=24u8 {
        let Ok(columns) = std::fs::read_dir(dir.join(z.to_string())) else { continue };
        let tiles = columns
            .flatten()
            .filter_map(|column| std::fs::read_dir(column.path()).ok())
            .map(|tiles| tiles.count())
            .sum();
        counts.insert(z, tiles);
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_ring_is_passed_over() {
        let to_tile = |p: &Mercator| [p[0] * 4096.0, p[1] * 4096.0];
        let square_feature = vec![[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]];
        let with_hole = Geometry::Polygon(vec![square_feature.clone(), Vec::new()]);
        let alone = Geometry::Polygon(vec![square_feature]);
        assert_eq!(build_geometry_commands(&with_hole, &to_tile, 0.5), build_geometry_commands(&alone, &to_tile, 0.5));
        assert_eq!(build_geometry_commands(&Geometry::Polygon(vec![Vec::new()]), &to_tile, 0.5), None);
    }

    #[test]
    fn keys_and_values_are_listed_once_as_equal_values_are() {
        let mut layer = LayerAccumulator::default();
        assert_eq!((layer.intern_key("kind"), layer.intern_key("height"), layer.intern_key("kind")), (0, 1, 0));
        let values = [
            Value::Str("road".into()),
            Value::Num(0.0),
            Value::Num(-0.0),
            Value::Str("road".into()),
            Value::Num(f64::NAN),
            Value::Num(f64::NAN),
            Value::Bool(true),
            Value::Num(12.5),
            Value::Num(12.5),
        ];
        let at: Vec<u32> = values.iter().map(|value| layer.intern_value(value)).collect();
        assert_eq!(at, [0, 1, 1, 0, 2, 3, 4, 5, 5]);
        assert_eq!(layer.values.len(), 6);
    }

    #[test]
    fn clips_lines_into_the_pieces_inside() {
        let line = vec![[-1.0, 0.5], [0.5, 0.5], [0.5, 2.0], [0.7, 0.2], [0.8, 0.2]];
        let pieces = clip_polyline(&line, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0], vec![[0.0, 0.5], [0.5, 0.5], [0.5, 1.0]]);
        assert_eq!(pieces[1].last(), Some(&[0.8, 0.2]));
    }

    #[test]
    fn clips_rings_along_the_edges() {
        let ring = vec![[-1.0, -1.0], [2.0, -1.0], [2.0, 2.0], [-1.0, 2.0]];
        let clipped = clip_polygon_ring(&ring, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(clipped.len(), 4);
        assert!(clipped.iter().all(|p| (0.0..=1.0).contains(&p[0]) && (0.0..=1.0).contains(&p[1])));
    }

    #[test]
    fn encodes_commands_with_zigzag_deltas_and_outlines_clockwise() {
        let to_tile = |p: &Mercator| [p[0], p[1]];
        let square_feature = Geometry::Polygon(vec![vec![[0.0, 0.0], [0.0, 10.0], [10.0, 10.0], [10.0, 0.0]]]);
        let commands = build_geometry_commands(&square_feature, &to_tile, 0.0).unwrap();
        assert_eq!(commands[0], command(1, 1));
        assert_eq!(&commands[1..3], &[20, 0]);
        assert_eq!(commands[3], command(2, 3));
        assert_eq!(&commands[4..6], &[0, 20]);
        assert_eq!(*commands.last().unwrap(), command(7, 1));
    }

    #[test]
    fn encodes_a_place_as_one_point_and_clips_it_by_position() {
        let to_tile = |p: &Mercator| [p[0], p[1]];
        let place = Geometry::Point([3.4, 7.6]);
        assert_eq!(build_geometry_commands(&place, &to_tile, 0.5).unwrap(), [command(1, 1), 6, 16]);
        assert_eq!(clip_geometry(&place, [0.0, 0.0, 5.0, 10.0]), Some(place.clone()));
        assert_eq!(clip_geometry(&place, [4.0, 0.0, 5.0, 10.0]), None);
    }

    #[test]
    fn adds_a_layer_to_the_tiles_already_written() {
        let dir = std::env::temp_dir().join(format!("yestplay-tiles-append-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let feature = |layer, at: f64| Feature {
            layer,
            minzoom: 4,
            maxzoom: u8::MAX,
            props: Vec::new(),
            geometry: Geometry::Polygon(vec![vec![
                [at, at],
                [at + 0.001, at],
                [at + 0.001, at + 0.001],
                [at, at + 0.001],
            ]]),
        };
        let options = TileOptions { min_zoom: 4, max_zoom: 4, ..TileOptions::default() };
        let other = TileOptions { min_zoom: 4, max_zoom: 4, append: true, ..TileOptions::default() };
        write_tiles(vec![feature("road", 0.5)], options, &dir, None, &mut |_| {}).unwrap();
        let tile = |x: u32, y: u32| dir.join("4").join(x.to_string()).join(format!("{y}.pbf"));
        let roads = std::fs::read(tile(8, 8)).unwrap();
        write_tiles(vec![feature("building", 0.5), feature("building", 0.1)], other, &dir, None, &mut |_| {}).unwrap();
        let both = std::fs::read(tile(8, 8)).unwrap();
        let alone = std::fs::read(tile(1, 1)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(both.len() > roads.len() && both[..roads.len()] == roads[..]);
        let added = build_tile_bytes(
            &[TileItem::from_feature(feature("building", 0.5)).unwrap()],
            4,
            8,
            8,
            other.max_extent,
            other,
        )
        .unwrap();
        assert_eq!(both[roads.len()..], added[..]);
        assert!(!alone.is_empty());
    }

    const SEA_BUFFER: f64 = 1.0 / 64.0;

    fn decode_hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
    }

    fn square_feature(layer: &'static str, low: f64, high: f64, hole: Option<[f64; 2]>) -> Feature {
        let ring = |a: f64, b: f64| vec![[a, a], [b, a], [b, b], [a, b]];
        let mut rings = vec![ring(low, high)];
        rings.extend(hole.map(|[a, b]| ring(a, b)));
        Feature { layer, minzoom: 1, maxzoom: u8::MAX, props: Vec::new(), geometry: Geometry::Polygon(rings) }
    }

    #[test]
    fn a_tile_of_open_sea_alone_is_told_from_any_other() {
        for alone in [
            "1a2578020a0373656112181803221409808402ff031a00808802ff87020000ff87020f28808001",
            "1a2578020a0373656112181803221409ff038084021a00ff870280880200008088020f28808001",
            "1a1f78020a0373656112131803220f0980417f1a008042ff410000ff410f288020",
        ] {
            assert!(is_sea_only(&decode_hex(alone), SEA_BUFFER), "{alone}");
        }
        let shore = "1a2278020a0373656112151803221109ef03ff031a008088020f0000ff87020f28808001";
        assert!(!is_sea_only(&decode_hex(shore), SEA_BUFFER));
        let land = "1a2578020a036c616e12181803221409808402ff031a00808802ff87020000ff87020f28808001";
        assert!(!is_sea_only(&decode_hex(land), SEA_BUFFER));
        assert!(!is_sea_only(&decode_hex("1a2578020a0373656112181803221409808402ff031a00808802ff87"), SEA_BUFFER));
        assert!(!is_sea_only(&[], SEA_BUFFER));
        let options = TileOptions::default();
        let tile = |features: Vec<Feature>| {
            let items: Vec<TileItem> = features.into_iter().filter_map(TileItem::from_feature).collect();
            let clipped = items_for_tile(&items, 4, padded_tile_rect(4, 8, 8, options.buffer));
            build_tile_bytes(&clipped, 4, 8, 8, options.extent, options).unwrap()
        };
        assert!(is_sea_only(&tile(vec![square_feature(SEA_LAYER, 0.25, 0.75, None)]), SEA_BUFFER));
        assert!(!is_sea_only(&tile(vec![square_feature(SEA_LAYER, 0.25, 0.75, Some([0.51, 0.52]))]), SEA_BUFFER));
        let road = square_feature("road", 0.51, 0.52, None);
        assert!(!is_sea_only(&tile(vec![square_feature(SEA_LAYER, 0.25, 0.75, None), road]), SEA_BUFFER));
        assert!(!is_sea_only(&tile(vec![square_feature(SEA_LAYER, 0.5, 0.75, None)]), SEA_BUFFER));
    }

    #[test]
    fn tiles_of_open_sea_alone_are_listed_not_written_and_given_back_under_what_comes_after() {
        let dir = crate::test_dir::TempDir::new();
        let options = TileOptions { min_zoom: 1, max_zoom: 4, ..TileOptions::default() };
        let island = square_feature("land", 0.4, 0.41, None);
        let sea = SeaTiles::default();
        let written =
            write_tiles(vec![square_feature(SEA_LAYER, 0.26, 0.74, None), island], options, &dir.path, Some(&sea), &mut |_| {})
                .unwrap();
        let file = |z: u8, x: u32, y: u32| dir.path.join(z.to_string()).join(x.to_string()).join(format!("{y}.pbf"));
        let listed: Vec<(u8, u32, u32)> = sea.guard().withheld.iter().copied().collect();
        assert!(listed.contains(&(4, 10, 10)) && !listed.contains(&(4, 6, 6)));
        assert!(listed.iter().all(|&(z, x, y)| !file(z, x, y).exists()), "listed, not written");
        assert!(file(4, 6, 6).exists() && file(4, 4, 4).exists(), "the island's and the shore's are written");
        assert_eq!(written, count_tiles(&dir.path).values().sum::<usize>());
        let kept = sea.guard().representative.clone();
        assert!(kept.values().all(|bytes| is_sea_only(bytes, SEA_BUFFER)));
        let append = TileOptions { append: true, ..options };
        write_tiles(vec![square_feature("building", 0.6, 0.601, None)], append, &dir.path, Some(&sea), &mut |_| {}).unwrap();
        let over = std::fs::read(file(4, 9, 9)).unwrap();
        assert_eq!(over[..kept[&4].len()], kept[&4][..]);
        assert!(!sea.guard().withheld.contains(&(4, 9, 9)) && sea.guard().withheld.contains(&(4, 10, 10)));
        assert!(sea.write(&dir.path).unwrap());
        let index: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path.join(SEA_INDEX)).unwrap()).unwrap();
        let zoom = &index["zooms"]["4"];
        assert_eq!(std::fs::read(dir.path.join(zoom["tile"].as_str().unwrap())).unwrap(), kept[&4]);
        let mut again = std::collections::BTreeSet::new();
        for (z, zoom) in index["zooms"].as_object().unwrap() {
            for run in zoom["rows"].as_array().unwrap() {
                let [y, first, last] = [0, 1, 2].map(|i| run[i].as_u64().unwrap() as u32);
                again.extend((first..=last).map(|x| (z.parse::<u8>().unwrap(), x, y)));
            }
        }
        assert_eq!(again, sea.guard().withheld.clone());
        assert!(!SeaTiles::default().write(&dir.path.join("none")).unwrap());
    }

    #[test]
    fn each_zooms_sea_tile_is_the_least_met_whatever_the_order() {
        let (one, other) = (SeaTiles::default(), SeaTiles::default());
        one.withhold(14, 1, 1, b"b");
        one.withhold(14, 2, 1, b"a");
        other.withhold(14, 2, 1, b"a");
        other.withhold(14, 1, 1, b"b");
        assert_eq!(one.guard().representative, other.guard().representative);
        assert_eq!(one.release(14, 1, 1), Some(b"a".to_vec()));
        assert_eq!(one.release(14, 1, 1), None);
    }

    #[test]
    fn writes_only_tiles_with_something_shown() {
        let dir = std::env::temp_dir().join(format!("yestplay-tiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let road = |minzoom, maxzoom| Feature {
            layer: "road",
            minzoom,
            maxzoom,
            props: vec![("class", Value::Str("local".into())), ("width", Value::Num(8.0))],
            geometry: Geometry::Lines(vec![vec![[0.5, 0.5], [0.51, 0.51]]]),
        };
        let options = TileOptions { min_zoom: 1, max_zoom: 4, ..TileOptions::default() };
        let written = write_tiles(vec![road(2, u8::MAX)], options, &dir, None, &mut |_| {}).unwrap();
        let counts = count_tiles(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!counts.contains_key(&1), "nothing shows at zoom 1");
        assert!(counts[&2] >= 1 && counts[&4] >= 1);
        assert_eq!(written, counts.values().sum::<usize>());

        write_tiles(vec![road(2, 3)], options, &dir, None, &mut |_| {}).unwrap();
        let counts = count_tiles(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(counts[&3] >= 1 && !counts.contains_key(&4));

        let short = Feature { geometry: Geometry::Lines(vec![vec![[0.5, 0.5], [0.5003, 0.5]]]), ..road(2, u8::MAX) };
        write_tiles(vec![short], options, &dir, None, &mut |_| {}).unwrap();
        let counts = count_tiles(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!counts.contains_key(&2) && counts[&3] >= 1);
    }
    #[test]
    fn empty_feature_list_writes_nothing() {
        let dir = std::env::temp_dir().join(format!("yestplay-tiles-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut seen = Vec::new();
        let written = write_tiles(Vec::new(), TileOptions::default(), &dir, None, &mut |p| seen.push(p)).unwrap();
        assert_eq!(written, 0);
        assert_eq!(seen.first(), Some(&0.0));
        assert!(!is_sea_only(b"not a tile", SEA_BUFFER));
        assert_eq!(child_tiles(3, 5), [(6, 10), (7, 10), (6, 11), (7, 11)]);
    }
}
