//! 地圖各處屬於哪個國家，以及各國的時區：供駕駛室時鐘顯示貨車所在地的遊戲時間
//! （例如芬蘭比中歐快一小時，時鐘便要早一小時）。
//!
//! 遊戲時鐘會加上貨車所在國家的時區（其 `country_data` 的 `time_zone`，單位分鐘：
//! 英國與葡萄牙 60、中歐 120、芬蘭、波羅的海三國、羅馬尼亞、保加利亞、希臘與
//! 土耳其 180）。SDK 給的遊戲時間則不會，讀出來是中歐時間。
//!
//! 國家歸屬來自地圖節點的 flags：節點兩側道路各自的國家，以 `country_id` 記錄
//! （第 8–15 位元是前方道路、16–23 位元是後方道路）。並非每個節點都有國家
//! （約 750 萬個節點中約 33 萬個沒有），但每個國家都有數以千計的節點。因此把
//! 地圖切成 [`CELL`] 大小的方格，每格取其節點多數所屬的國家；沒有國家道路的
//! 方格，則取 `LOOK_RINGS` 格範圍內最近一格的國家。這一步在此一次算好，
//! 頁面只需查自己所在的那一格。

use std::collections::{BTreeMap, HashMap};

use crate::files::{FileError, GameFiles};
use crate::sector::Node;

/// 網格方格的邊長，單位米。
pub const CELL: f32 = 1000.0;

/// 地圖各國在網格上的分布，以及各國時區。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Countries {
    /// 網格的起點（西緣與北緣），單位米。
    pub x: f32,
    pub z: f32,
    pub width: usize,
    pub height: usize,
    /// 每格的國家 id，由西北角逐行排列；0 表示附近沒有國家。
    pub cells: Vec<u8>,
    /// 各國時區（與 UTC 相差的分鐘數），以 id 為鍵。
    pub zones: BTreeMap<u8, i32>,
    /// 國家中時區與其餘部分不同的地區。
    pub areas: Vec<ZoneArea>,
    /// SDK 遊戲時間所屬的時區（分鐘），由遊戲給出（`None` 表示未有說明，
    /// 即 ETS2 的中歐時間）。
    pub base: Option<i32>,
}

/// 一個國家中時區與其餘部分不同的地區（`country_data` 的
/// `secondary_time_zone_area[]` 與 `secondary_time_zone[]`，例如 ATS 中亞利桑那州的
/// 納瓦霍族保留地、德州的 El Paso，屬山地時間）：所屬國家、其矩形範圍
/// （x 的西、東界與 z 的北、南界，單位米）與其時區（與 UTC 相差的分鐘數）。
#[derive(Clone, Debug, PartialEq)]
pub struct ZoneArea {
    pub country: u8,
    pub x: [f32; 2],
    pub z: [f32; 2],
    pub zone: i32,
}

/// 節點兩側道路的國家（前方、後方），0 表示沒有。
fn node_countries(node: &Node) -> [u8; 2] {
    [(node.flags >> 8) as u8, (node.flags >> 16) as u8]
}

/// 節點所在的網格座標（欄、列）。
fn cell_of(node: &Node) -> (i32, i32) {
    ((node.position[0] / CELL).floor() as i32, (node.position[2] / CELL).floor() as i32)
}

/// 逐格統計各國得到的票數：每格一張「國家 → 票數」表。
fn tally_votes<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> HashMap<(i32, i32), HashMap<u8, u32>> {
    let mut votes: HashMap<(i32, i32), HashMap<u8, u32>> = HashMap::new();
    for node in nodes {
        let cell = cell_of(node);
        for country in node_countries(node).into_iter().filter(|&country| country != 0) {
            *votes.entry(cell).or_default().entry(country).or_default() += 1;
        }
    }
    votes
}

/// 一格的得勝國家：票數最多者；平手取 id 較小者，令每次建置結果一致。
fn winning_country(counts: &HashMap<u8, u32>) -> u8 {
    counts
        .iter()
        .map(|(&country, &count)| (country, count))
        .max_by_key(|&(country, count)| (count, std::cmp::Reverse(country)))
        .map_or(0, |(country, _)| country)
}

/// 由地圖節點建立網格：每格取其節點多數所屬的國家，否則取 `LOOK_RINGS` 格
/// 範圍內最近一格的；網格涵蓋有道路的方格，及其周圍同樣距離的一圈。
pub fn grid<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Countries {
    let votes = tally_votes(nodes);
    let Some(columns) = votes.keys().map(|cell| cell.0).min().zip(votes.keys().map(|cell| cell.0).max()) else {
        return Countries::default();
    };
    let rows = (votes.keys().map(|cell| cell.1).min().unwrap(), votes.keys().map(|cell| cell.1).max().unwrap());
    // 有道路的方格，以及方格向外尋找國家的距離範圍。
    let rings = LOOK_RINGS as i32;
    let (columns, rows) = ((columns.0 - rings, columns.1 + rings), (rows.0 - rings, rows.1 + rings));
    let (width, height) = ((columns.1 - columns.0 + 1) as usize, (rows.1 - rows.0 + 1) as usize);
    let mut voted = vec![0u8; width * height];
    for ((column, row), counts) in &votes {
        let at = (row - rows.0) as usize * width + (column - columns.0) as usize;
        voted[at] = winning_country(counts);
    }
    let cells = fill_from_neighbours(&voted, width, height, &votes, columns.0, rows.0);
    let (x, z) = (columns.0 as f32 * CELL, rows.0 as f32 * CELL);
    Countries { x, z, width, height, cells, zones: BTreeMap::new(), areas: Vec::new(), base: None }
}

/// 沒有自己國家的方格，取 `LOOK_RINGS` 格內最近一格的國家。只有在有票方格
/// 該範圍內的空格才可能找到，故只檢查這些空格（若逐格全查，遠處一個孤立節點
/// 便會引發以十億計的查詢）。
fn fill_from_neighbours(
    voted: &[u8],
    width: usize,
    height: usize,
    votes: &HashMap<(i32, i32), HashMap<u8, u32>>,
    first_column: i32,
    first_row: i32,
) -> Vec<u8> {
    let mut cells = voted.to_vec();
    let mut looked = vec![false; width * height];
    for &(column, row) in votes.keys() {
        let (column, row) = ((column - first_column) as i64, (row - first_row) as i64);
        for r in (row - LOOK_RINGS).max(0)..=(row + LOOK_RINGS).min(height as i64 - 1) {
            for c in (column - LOOK_RINGS).max(0)..=(column + LOOK_RINGS).min(width as i64 - 1) {
                let at = r as usize * width + c as usize;
                if voted[at] == 0 && !looked[at] {
                    looked[at] = true;
                    cells[at] = nearest_country(voted, width, height, c, r);
                }
            }
        }
    }
    cells
}

/// `column`、`row` 在 `LOOK_RINGS` 格內最近一個有國家的方格的國家（以直線距離
/// 計，只看第一個有國家的圈；平手取最先找到的）；沒有則為 0。
fn nearest_country(voted: &[u8], width: usize, height: usize, column: i64, row: i64) -> u8 {
    let get = |column: i64, row: i64| -> u8 {
        if column < 0 || row < 0 || column >= width as i64 || row >= height as i64 {
            return 0;
        }
        voted[row as usize * width + column as usize]
    };
    for ring in 1..=LOOK_RINGS {
        let mut best: Option<(i64, u8)> = None;
        // 逐圈向外，圈內按列、欄次序掃描，平手保留最先找到的。
        let offsets = (-ring..=ring).flat_map(|dr| (-ring..=ring).map(move |dc| (dr, dc)));
        for (dr, dc) in offsets.filter(|(dr, dc)| dr.abs().max(dc.abs()) == ring) {
            let country = get(column + dc, row + dr);
            let far = dr * dr + dc * dc;
            if country != 0 && best.is_none_or(|(nearest, _)| far < nearest) {
                best = Some((far, country));
            }
        }
        if let Some((_, country)) = best {
            return country;
        }
    }
    0
}

/// 各國時區（分鐘，以 id 為鍵），以及國家中時區不同的地區：來自遊戲的國家定義
/// （`def/country/*.sui`，以及 mod 的 `def/country.<mod>.sii`），地圖 mod 的
/// 國家連同其時區一併讀入。
pub fn time_zones(files: &GameFiles) -> Result<(BTreeMap<u8, i32>, Vec<ZoneArea>), FileError> {
    let (mut zones, mut areas) = (BTreeMap::new(), Vec::new());
    for path in definition_paths(files)? {
        let Some(bytes) = files.read(&path)? else { continue };
        let text = String::from_utf8_lossy(&bytes);
        zones.extend(parse_country_zones(&text));
        areas.extend(parse_zone_areas(&text));
    }
    Ok((zones, areas))
}

/// 一行是否為新的國家定義的開頭。
fn starts_country(line: &str) -> bool {
    line.contains("country_data") && line.contains(':') && !line.trim_start().starts_with('#')
}

/// 國家定義檔案的路徑：`def/country` 之下的，以及 `def` 之下 DLC 或 mod 的，
/// 按此先後次序。
fn definition_paths(files: &GameFiles) -> Result<Vec<String>, FileError> {
    let mut paths: Vec<String> = files
        .list("def/country")?
        .into_iter()
        .filter(|name| name.ends_with(".sui") || name.ends_with(".sii"))
        .map(|name| format!("def/country/{name}"))
        .collect();
    paths.extend(
        files
            .list("def")?
            .into_iter()
            .filter(|name| name.starts_with("country.") && name.ends_with(".sii"))
            .map(|name| format!("def/{name}")),
    );
    Ok(paths)
}

/// 一個欄位值的第一個詞（以空白或 `#` 為界）。
fn first_token(value: &str) -> Option<&str> {
    value.split(|c: char| c.is_whitespace() || c == '#').next()
}

/// 解析 `(x0, x1, z0, z1)` 形式的矩形；數字數目不符時為 `None`。
fn parse_rectangle(value: &str) -> Option<[f32; 4]> {
    let inside = value.trim_start_matches('(').split(')').next().unwrap_or_default();
    let numbers: Vec<f32> = inside.split(',').filter_map(|number| number.trim().parse().ok()).collect();
    match numbers[..] {
        [x0, x1, z0, z1] => Some([x0, x1, z0, z1]),
        _ => None,
    }
}

/// 一段檔案文字中，國家時區不同的地區（見 [`ZoneArea`]）：每個國家定義的
/// `secondary_time_zone_area[]: (x0, x1, z0, z1)` 與 `secondary_time_zone[]`，
/// 按出現次序配對。
fn parse_zone_areas(text: &str) -> Vec<ZoneArea> {
    let mut found = Vec::new();
    let (mut id, mut rectangles, mut zones) = (None::<u8>, Vec::new(), Vec::new());
    // 結算目前這個國家定義累積的矩形與時區，逐對配成地區。
    let mut flush = |id: Option<u8>, rectangles: &mut Vec<[f32; 4]>, zones: &mut Vec<i32>| {
        if let Some(country) = id {
            for (r, &zone) in rectangles.iter().zip(zones.iter()) {
                found.push(ZoneArea { country, x: [r[0], r[1]], z: [r[2], r[3]], zone });
            }
        }
        rectangles.clear();
        zones.clear();
    };
    for line in text.lines() {
        let line = line.trim();
        if line.contains("country_data") && line.contains(':') && !line.starts_with('#') {
            flush(id, &mut rectangles, &mut zones);
            id = None;
        }
        let after = |name: &str| Some(line.strip_prefix(name)?.trim_start().strip_prefix(':')?.trim());
        if let Some(value) = after("country_id") {
            id = first_token(value).and_then(|word| word.parse().ok());
        } else if let Some(value) = after("secondary_time_zone_area[]") {
            if let Some(rectangle) = parse_rectangle(value) {
                rectangles.push(rectangle);
            }
        } else if let Some(value) = after("secondary_time_zone[]")
            && let Some(zone) = first_token(value).and_then(|word| word.parse().ok())
        {
            zones.push(zone);
        }
    }
    flush(id, &mut rectangles, &mut zones);
    found
}

/// 一段檔案文字中，每個國家定義的 `country_id` 與 `time_zone`。
fn parse_country_zones(text: &str) -> Vec<(u8, i32)> {
    // 一行中某欄位的整數值（欄位名、冒號、值，其後可有註解）。
    fn field_number(line: &str, name: &str) -> Option<i64> {
        let rest = line.trim().strip_prefix(name)?.trim_start().strip_prefix(':')?;
        rest.split(|c: char| c.is_whitespace() || c == '#').find(|word| !word.is_empty())?.parse().ok()
    }
    let mut found = Vec::new();
    let (mut id, mut zone) = (None, None);
    for line in text.lines() {
        if starts_country(line) {
            (id, zone) = (None, None);
        }
        id = field_number(line, "country_id").or(id);
        zone = field_number(line, "time_zone").or(zone);
        if let (Some(country), Some(minutes)) = (id, zone) {
            if let (Ok(country), Ok(minutes)) = (u8::try_from(country), i32::try_from(minutes)) {
                found.push((country, minutes));
            }
            (id, zone) = (None, None);
        }
    }
    found
}

impl Countries {
    /// `[x, z]` 所屬的國家：其方格的國家（沒有國家道路的方格已填入最近一格的）；
    /// 沒有則為 0。
    pub fn at(&self, x: f32, z: f32) -> u8 {
        let column = ((x - self.x) / CELL).floor() as i64;
        let row = ((z - self.z) / CELL).floor() as i64;
        if column < 0 || row < 0 || column >= self.width as i64 || row >= self.height as i64 {
            return 0;
        }
        self.cells[row as usize * self.width + column as usize]
    }

    /// `[x, z]` 的時區（分鐘）：該處若屬國家中時區不同的地區（見 [`ZoneArea`]）
    /// 則取該地區的，否則取所屬國家的；兩者都未知則為 `None`。
    /// 頁面以同一方法計算（maps/countries.ts）。
    pub fn zone_at(&self, x: f32, z: f32) -> Option<i32> {
        let country = self.at(x, z);
        let special = self.areas.iter().find(|area| {
            area.country == country && (area.x[0]..=area.x[1]).contains(&x) && (area.z[0]..=area.z[1]).contains(&z)
        });
        match special {
            Some(area) => Some(area.zone),
            None => self.zones.get(&country).copied(),
        }
    }

    /// 頁面讀取的格式（`countries.json`）：網格，方格以十六進位數字對組成的字串表示。
    pub fn to_json(&self) -> serde_json::Value {
        let cells: String = self.cells.iter().map(|cell| format!("{cell:02x}")).collect();
        let zones: BTreeMap<String, &i32> =
            self.zones.iter().map(|(id, minutes)| (id.to_string(), minutes)).collect();
        let areas: Vec<serde_json::Value> = self
            .areas
            .iter()
            .map(|area| {
                serde_json::json!({
                    "country": area.country, "x": area.x, "z": area.z, "zone": area.zone,
                })
            })
            .collect();
        serde_json::json!({
            "cell": CELL,
            "x": self.x,
            "z": self.z,
            "width": self.width,
            "height": self.height,
            "cells": cells,
            "zones": zones,
            "base": self.base,
            "areas": areas,
        })
    }
}

/// 沒有國家道路的地方，向外多少格尋找國家。
const LOOK_RINGS: i64 = 5;

#[cfg(test)]
mod tests {
    use super::*;

    fn make_node(x: f32, z: f32, forward: u8, backward: u8) -> Node {
        Node {
            uid: 0,
            position: [x, 0.0, z],
            rotation: [1.0, 0.0, 0.0, 0.0],
            backward_item: 0,
            forward_item: 0,
            flags: u32::from(forward) << 8 | u32::from(backward) << 16 | 1,
        }
    }

    /// 每格的結果須與「逐格各自向外看」的舊做法一致：相距甚遠的幾簇隨機道路。
    #[test]
    fn only_squares_near_roads_look_round_and_each_comes_out_as_before() {
        let mut seed = 0x51_7C_C1_B7_27_22_0A_95u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..20 {
            let mut nodes = Vec::new();
            for cluster in 0..3 {
                let (cx, cz) = (cluster as f32 * 60_000.0, (next() % 40_000) as f32);
                for _ in 0..40 {
                    let (x, z) = (cx + (next() % 20_000) as f32, cz + (next() % 20_000) as f32);
                    let country = (next() % 4) as u8;
                    nodes.push(make_node(x, z, country, if next() % 3 == 0 { 0 } else { country }));
                }
            }
            let countries = grid(&nodes);
            let (width, height) = (countries.width, countries.height);
            // 重新數每格自己的票，再讓每格如舊做法般向外看。
            let mut voted = vec![0u8; width * height];
            for (at, own_vote) in voted.iter_mut().enumerate() {
                let (x, z) = (countries.x + (at % width) as f32 * CELL, countries.z + (at / width) as f32 * CELL);
                let inside =
                    |n: &&Node| (x..x + CELL).contains(&n.position[0]) && (z..z + CELL).contains(&n.position[2]);
                let own: Vec<&Node> = nodes.iter().filter(inside).collect();
                let mut counts: HashMap<u8, u32> = HashMap::new();
                for n in own {
                    for country in node_countries(n).into_iter().filter(|&c| c != 0) {
                        *counts.entry(country).or_default() += 1;
                    }
                }
                *own_vote = counts.into_iter().max_by_key(|&(c, n)| (n, std::cmp::Reverse(c))).map_or(0, |(c, _)| c);
            }
            for at in 0..width * height {
                let before = match voted[at] {
                    0 => nearest_country(&voted, width, height, (at % width) as i64, (at / width) as i64),
                    country => country,
                };
                assert_eq!(countries.cells[at], before, "square {at}");
            }
        }
    }

    #[test]
    fn each_square_is_the_country_most_of_its_roads_are_in() {
        // 西邊是德國（5），東邊兩格是芬蘭（23）；中間的邊境節點多數屬芬蘭。
        let nodes = [
            make_node(100.0, 100.0, 5, 5),
            make_node(200.0, 300.0, 5, 0),
            make_node(2100.0, 100.0, 23, 23),
            make_node(2200.0, 200.0, 23, 5),
            make_node(1500.0, 500.0, 0, 0),
        ];
        let countries = grid(&nodes);
        // 有道路的三格，加上其周圍尋找國家的距離。
        let rings = LOOK_RINGS as usize;
        assert_eq!((countries.width, countries.height), (3 + 2 * rings, 1 + 2 * rings));
        assert_eq!(countries.at(500.0, 500.0), 5);
        assert_eq!(countries.at(2500.0, 500.0), 23);
        // 沒有自己國家的方格：取最近一格的（此處為西邊，平手取最先找到的）。
        assert_eq!(countries.at(1100.0, 500.0), 5);
        // 道路範圍之外、搜尋距離之內：取所在一側最近的。
        assert_eq!(countries.at(-1500.0, 500.0), 5);
        assert_eq!(countries.at(5500.0, -1500.0), 23);
        // 再遠：沒有。
        assert_eq!(countries.at(-1500.0 - rings as f32 * CELL, 500.0), 0);
        assert_eq!(countries.at(90_000.0, 0.0), 0);
    }

    #[test]
    fn reads_each_countrys_id_and_time_zone() {
        let text = "SiiNunit\n{\ncountry_data : country.data.finland\n{\n\tname: \"Suomi\"\n\tcountry_id: 23\n\ttime_zone: 180\t\t# +3 hours in minutes\n\ttime_zone_name: \"@@tz_eest@@\"\n}\ncountry_data : country.data.uk\n{\n\tcountry_id: 10\n\ttime_zone: 60\n}\n}\n";
        assert_eq!(parse_country_zones(text), [(23, 180), (10, 60)]);
        // 沒有時區的定義：不收。
        assert_eq!(parse_country_zones("country_data : x\n{\ncountry_id: 3\n}\n"), []);
    }

    #[test]
    fn reads_the_parts_of_countries_in_another_time_zone() {
        // ATS 的德州（1.61），以及一個沒有此類地區的國家。
        let text = "SiiNunit\n{\ncountry_data : country.data.texas\n{\n\tcountry_id: 43\n\ttime_zone: -300\t# -5 hours\n\ttime_zone_name: \"@@tz_cdt@@\"\n\tsecondary_time_zone_area[]: (-51286.5, -43729.5, 37159.7, 42864.0)\n\tsecondary_time_zone[]: -360\n\tsecondary_time_zone_name[]: \"@@tz_mdt@@\"\n}\ncountry_data : country.data.illinois\n{\n\tcountry_id: 14\n\ttime_zone: -300\n}\n}\n";
        assert_eq!(parse_country_zones(text), [(43, -300), (14, -300)]);
        assert_eq!(
            parse_zone_areas(text),
            [ZoneArea { country: 43, x: [-51286.5, -43729.5], z: [37159.7, 42864.0], zone: -360 }]
        );
        // El Paso 在該地區內（山地時間），Dallas 在外（中部時間）：網格全屬德州。
        let mut texas = grid(&[make_node(-49616.0, 38395.0, 43, 43), make_node(-30000.0, 38000.0, 43, 43)]);
        (texas.zones, texas.areas) = (BTreeMap::from([(43, -300)]), parse_zone_areas(text));
        assert_eq!(texas.zone_at(-49616.0, 38395.0), Some(-360));
        assert_eq!(texas.zone_at(-30000.0, 38000.0), Some(-300));
    }

    #[test]
    fn the_page_reads_the_squares_as_hex() {
        let mut countries = grid(&[make_node(100.0, 100.0, 23, 23), make_node(1100.0, 100.0, 5, 5)]);
        countries.zones = BTreeMap::from([(5, 120), (23, 180)]);
        let json = countries.to_json();
        let (width, height) = (countries.width, countries.height);
        assert_eq!((json["width"].as_u64(), json["height"].as_u64()), (Some(width as u64), Some(height as u64)));
        let cells = json["cells"].as_str().unwrap();
        assert_eq!(cells.len(), width * height * 2);
        // 有道路的方格，位於網格中間一行、周圍圈數之後：23（0x17），然後 5。
        let rings = LOOK_RINGS as usize;
        let at = (rings * width + rings) * 2;
        assert_eq!(&cells[at..at + 4], "1705");
        assert_eq!(json["zones"]["23"], 180);
    }

    #[test]
    fn an_empty_map_has_no_country_and_no_zone() {
        let countries = grid(&[] as &[Node]);
        assert_eq!((countries.width, countries.height), (0, 0));
        assert_eq!(countries.at(0.0, 0.0), 0);
        assert_eq!(countries.zone_at(0.0, 0.0), None);
    }

    #[test]
    fn a_tied_square_takes_the_lower_country_id() {
        // 同一格內 23 與 5 各得兩票。
        let countries = grid(&[make_node(100.0, 100.0, 23, 23), make_node(200.0, 200.0, 5, 5)]);
        assert_eq!(countries.at(500.0, 500.0), 5);
    }
}
