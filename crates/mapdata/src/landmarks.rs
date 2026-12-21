//! 遊戲沒有自家 `landmark` 資料夾時的地標。ATS 按地點存放地標：
//! `model/panorama/<place>/`（金門大橋橋塔、胡佛水壩、聖路易斯拱門，連同供遠眺的
//! 山脈與整片天際線），以及城市自家的資料夾（`model/lv`：Bellagio、Caesars、
//! 摩天輪；`model/reno`、`model/ely`、`model/carson_city`、`model/winn`）。
//! 真正的地標是一棟建築，在整張地圖上只放置一至兩次；放置更多次的是填充物
//! （例如 `lv/panorama1` 是一塊 403 × 489 米的城市街區，放置了 8 次；
//! `ca_sf/yachts` 放置了 9 次）。在放置次數合乎要求者之中，再挑體積大得足以
//! 算是建築、且名稱本身不表明它是地形、船隻、廣告牌、牆壁、隧道，或沒有指名
//! 任何建築的城市街區者。

use std::collections::HashMap;

use crate::buildings::model_box;
use crate::files::GameFiles;
use crate::world::{BuildingKind, BuildingModel, Definitions, Map};

/// 城市自家的地標資料夾。
const CITY_FOLDERS: [&str; 5] = ["/model/lv/", "/model/reno/", "/model/ely/", "/model/carson_city/", "/model/winn/"];
/// 在全圖放置多於此次數的模型，視為填充物。
const MAX_PLACEMENTS: usize = 2;
/// 地標至少要佔的地面面積（平方米）與高度（米）。
const MIN_FOOTPRINT: f32 = 300.0;
const MIN_HEIGHT: f32 = 8.0;
/// 模型自身名稱中的字眼（已除去資料夾名：例如 `wy_rock_springs_church` 是一座
/// 教堂），表明它不是建築：地形、船隻、廣告牌、牆壁、道路的地下入口。
const REJECT_WORDS: [&str; 32] = [
    "mountain", "mountains", "forest", "rock", "rocks", "hill", "hills", "ridge", "cliff", "cliffs", "canyon", "vegetation", "tree",
    "trees", "peak", "mound", "yacht", "yachts", "boat", "boats", "ship", "ships", "submarine", "empress", "advert", "billboard",
    "bilboard", "wall", "wallpaint", "trolley", "tunnel", "underground",
];
/// 「panorama」或「skyline」之後可以跟隨、仍不算指名建築的字眼。
const NAMELESS_TAILS: [&str; 9] = ["north", "south", "far", "close", "single", "ggb", "to", "sf", "part3"];
/// 擁有者指定排除者：胡佛水壩——地圖上沒有承載它的峽谷。
const OWNER_EXCLUDED: [&str; 1] = ["/model/panorama/us_93/az_us_93_hoover_dam.pmd"];
/// 地標按地點存放的地圖：ATS 的（其 `landmark` 資料夾只有 19 個模型；
/// ETS2 的有 2,624 個、放置 7,144 次，而 ETS2 放在自家 `panorama` 的內容
/// 尚未處理）。
const PLACE_FILED_MAP: &str = "usa";

/// 一個模型檔案是否位於「沒有 `landmark` 資料夾的遊戲」存放地標之處。
pub fn candidate(path: &str) -> bool {
    path.contains("/panorama/") || CITY_FOLDERS.iter().any(|city| path.starts_with(city))
}

/// 模型自身的字眼：檔案名除去資料夾名後，以 `_` 與 `-` 切開。
fn model_words(path: &str) -> Vec<String> {
    let mut parts = path.trim_end_matches(".pmd").rsplit('/');
    let stem = parts.next().unwrap_or("");
    let folder = parts.next().unwrap_or("");
    let stem = stem.strip_prefix(folder).unwrap_or(stem);
    stem.split(['_', '-']).filter(|word| !word.is_empty()).map(str::to_owned).collect()
}

/// 一個字眼是否不指名任何建築：純數字、太短，或屬無名字尾清單。
fn is_nameless(word: &String) -> bool {
    word.chars().all(|c| c.is_ascii_digit()) || word.len() <= 2 || NAMELESS_TAILS.contains(&word.as_str())
}

/// 道路後方的一塊城市街區：「panorama」或「skyline」之後沒有指名建築，
/// 或以字母編號的市中心（例如 `ut_salt_lake_city_downtown_a`）。
fn is_city_block(words: &[String]) -> bool {
    words.iter().enumerate().any(|(at, word)| {
        let tail = word.strip_prefix("panorama").or(word.strip_prefix("skyline"));
        let block = tail.is_some_and(|tail| tail.len() <= 2) && words[at + 1..].iter().all(is_nameless);
        block || (word == "downtown" && at + 1 < words.len() && words[at + 1..].iter().all(|next| next.len() <= 2))
    })
}

/// 一個候選模型的檔案名，按其自身字眼判斷，是否指名一座地標。
fn names_a_landmark(path: &str) -> bool {
    let words = model_words(path);
    !OWNER_EXCLUDED.contains(&path)
        && !words.iter().any(|word| REJECT_WORDS.contains(&word.as_str()))
        && !is_city_block(&words)
}

/// 模型是否大得足以算是一座地標建築：讀其 `.pmg` 的包圍盒量度。
/// 讀不到或量不到時為 `false`。
fn big_enough(path: &str, files: &GameFiles) -> bool {
    let pmg = path.strip_suffix(".pmd").map(|stem| format!("{stem}.pmg"));
    let Some(model_box) = pmg.and_then(|pmg| files.read(&pmg).ok().flatten()).and_then(|pmg| model_box(&pmg)) else {
        return false;
    };
    let size = [0, 1, 2].map(|k| model_box.max[k] - model_box.min[k]);
    size[0] * size[2] >= MIN_FOOTPRINT && size[1] >= MIN_HEIGHT
}

/// 從 `definitions` 的候選模型中，按 `map` 放置每個模型的次數與其體積，
/// 挑出地圖 `name` 的地標：它們自此成為建築，類別為地標。其餘模型的放置移除。
pub fn pick(map: &mut Map, name: &str, definitions: &mut Definitions, files: &GameFiles) {
    if name != PLACE_FILED_MAP {
        definitions.landmark_candidates.clear();
    }
    if definitions.landmark_candidates.is_empty() {
        keep_picked(map, definitions);
        return;
    }
    let mut placements: HashMap<u64, usize> = HashMap::new();
    for model in map.models.iter().filter(|model| definitions.landmark_candidates.contains_key(&model.model)) {
        *placements.entry(model.model).or_default() += 1;
    }
    for (model, count) in placements {
        let path = &definitions.landmark_candidates[&model];
        if count > MAX_PLACEMENTS || !names_a_landmark(path) {
            continue;
        }
        if big_enough(path, files) {
            definitions.buildings.insert(model, BuildingModel { path: path.clone(), kind: BuildingKind::Landmark });
        }
    }
    keep_picked(map, definitions);
}

/// `map` 放置的模型中，只保留建築（即 [`pick`] 挑出的地標）：
/// `pick` 之後重新讀入的地圖，保留的與當時一致。
pub fn keep_picked(map: &mut Map, definitions: &Definitions) {
    map.models.retain(|model| definitions.buildings.contains_key(&model.model));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_of_city_is_no_landmark_but_a_tower_named_in_one_is() {
        assert!(!names_a_landmark("/model/panorama/or_portland/or_portland_panorama3.pmd"));
        assert!(!names_a_landmark("/model/panorama/ca_los_angeles/ca_la_skyline.pmd"));
        assert!(!names_a_landmark("/model/panorama/ut_salt_lake_city/ut_salt_lake_city_downtown_a.pmd"));
        assert!(!names_a_landmark("/model/reno/panorama1.pmd"));
        assert!(names_a_landmark("/model/panorama/ca_san_francisco/ca_sf_panorama_salesforce.pmd"));
        assert!(names_a_landmark("/model/reno/panorama3_harrahs.pmd"));
    }

    #[test]
    fn its_own_words_say_what_it_is_its_folder_doesnt() {
        assert!(!names_a_landmark("/model/panorama/ca_sf/yachts.pmd"));
        assert!(!names_a_landmark("/model/panorama/or_roxy_ann_peak.pmd"));
        assert!(names_a_landmark("/model/panorama/wy_rock_springs/wy_rock_springs_church.pmd"));
        assert!(names_a_landmark("/model/panorama/ca_san_francisco/ca_sf_ggb_pillar_1.pmd"));
        assert!(!names_a_landmark("/model/panorama/us_93/az_us_93_hoover_dam.pmd"));
        assert!(names_a_landmark("/model/panorama/us_93/az_us_93_hoover_dam_bridge.pmd"));
    }

    #[test]
    fn candidates_live_in_panorama_or_a_citys_own_folder() {
        assert!(candidate("/model/panorama/ca_sf/ca_sf_ggb_pillar_1.pmd"));
        assert!(candidate("/model/lv/bellagio.pmd"));
        assert!(candidate("/model/winn/casino.pmd"));
        assert!(!candidate("/model/landmark/tower.pmd"));
        assert!(!candidate("/model/lvx/tower.pmd"));
        assert!(!candidate(""));
    }
}
