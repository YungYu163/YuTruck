//! 玩家的遊戲實際擁有哪些地圖內容。ATS 的基礎地圖收錄了每個州的道路、路口、
//! 地形與建築，各自由所需的地圖 DLC 把關（通往華盛頓州的道路，對未擁有該 DLC
//! 的玩家也存在於地圖中，只是在遊戲內隱藏）。把關編號對應遊戲自家的一份名稱
//! 清單（`dlc_<state>`，兩州共用的內容則為 `dlc_<state>_and_<state>`），每個州
//! 以其 `country_code` 識別；而一個州是否為遊戲所擁有，視乎其城市有否定義
//! （每個州的 DLC 帶來自己的 `def/city.<dlc>.sii`，基礎遊戲則帶來加州的）。
//!
//! 那份清單只存在於遊戲執行檔（`amtrucks.exe`，沒有 def 檔案收錄），因此每次
//! 建置都從執行檔讀取（見 [`read_guards`]）：清單是一串連續的名稱，把關 1 是
//! 第一個，0 屬基礎遊戲。把關編號的位置：路口、地圖區域、覆蓋圖與公司的在
//! 物件 flags 的第二個位元組，道路的在它自己的資料裡；地形、建築、模型之類
//! 沒有地圖可見的把關編號，改以它們所在的州決定去留。玩家未擁有之州裡，每條
//! 可見道路都有把關（該處無把關的是隱藏的範本道路）。超出清單範圍的把關編號
//! （地圖確有這類，屬尚未推出的州）視為無人擁有的 DLC。兩州共用的把關視為
//! 兩州都要擁有，確保不會顯示玩家走不了的道路。

use std::collections::{HashMap, HashSet};

use crate::countries::Countries;
use crate::files::{FileError, GameFiles};
use crate::sector::ItemData;
use crate::sii;
use crate::world::Map;

/// 一個名稱是否為把關名稱：`dlc_` 後接以 `_and_` 相連的兩字母小寫州代碼。
fn is_guard_name(name: &[u8]) -> bool {
    let Some(codes) = name.strip_prefix(b"dlc_") else { return false };
    let codes: Vec<&[u8]> = split_state_codes(codes);
    !codes.is_empty() && codes.iter().all(|code| code.len() == 2 && code.iter().all(u8::is_ascii_lowercase))
}

/// 由 `start` 起收集一串以 NUL 分隔的把關名稱，回傳名稱與掃描停下的位置。
fn collect_guard_run(executable: &[u8], start: usize) -> (Vec<String>, usize) {
    let mut run = Vec::new();
    let mut next = start;
    while let Some(end) = executable[next..].iter().position(|b| *b == 0).map(|i| next + i) {
        let name = &executable[next..end];
        if !is_guard_name(name) {
            break;
        }
        run.push(String::from_utf8_lossy(name).into_owned());
        next = end;
        while executable.get(next) == Some(&0) {
            next += 1;
        }
    }
    (run, next)
}

/// 遊戲的地圖 DLC 把關清單，取自其執行檔的位元組，按原有次序排列
/// （把關 `n` 即第 `n - 1` 個）：執行檔中唯一一串以 NUL 結尾的
/// `dlc_<xx>` 與 `dlc_<xx>_and_<yy>` 名稱（兩字母州代碼），長度至少為二。
/// 若找不到或多於一串，則回傳 `None`：無從得知哪一串才是清單。
pub fn read_guards(executable: &[u8]) -> Option<Vec<String>> {
    let mut runs: Vec<Vec<String>> = Vec::new();
    let mut at = 0;
    while let Some(found) = find_bytes(&executable[at..], b"dlc_").map(|i| at + i) {
        // 名稱之前必須是 NUL（字串以 NUL 結尾，並以更多 NUL 填充）。
        if found > 0 && executable[found - 1] != 0 {
            at = found + 1;
            continue;
        }
        let (run, next) = collect_guard_run(executable, found);
        at = next.max(found + 1);
        if run.len() >= 2 {
            runs.push(run);
        }
    }
    (runs.len() == 1).then(|| runs.remove(0))
}

/// 把 `a_and_b_and_c` 拆成 `[a, b, c]`。
fn split_state_codes(codes: &[u8]) -> Vec<&[u8]> {
    let mut parts = Vec::new();
    let mut rest = codes;
    while let Some(i) = find_bytes(rest, b"_and_") {
        parts.push(&rest[..i]);
        rest = &rest[i + 5..];
    }
    parts.push(rest);
    parts
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// 玩家的遊戲擁有哪些把關、哪些國家（州）。
#[derive(Debug, Clone)]
pub struct Owned {
    /// 以把關編號為索引：遊戲是否擁有它所需的全部內容。
    guard_owned: [bool; 256],
    /// 以國家 id 為索引（如地圖節點所給）：遊戲是否擁有該國。
    country_owned: [bool; 256],
}

/// 遊戲定義的一個國家：其 id（地圖節點所用）、代碼（如 `NV`）與名稱（如 `nevada`）。
#[derive(Debug, Clone, PartialEq)]
pub struct Country {
    pub id: u8,
    pub code: String,
    pub name: String,
}

impl Owned {
    /// 玩家的遊戲擁有什麼，按其把關名稱判斷（取自執行檔：見 [`read_guards`]）。
    pub fn read(files: &GameFiles, guards: &[String]) -> Result<Self, FileError> {
        let countries = read_countries(files)?;
        let with_cities: HashSet<String> = sii::read_family(files, "/def", "city")?
            .iter()
            .filter_map(|city| city.get("country").map(|country| country.trim_matches('"').to_owned()))
            .collect();
        Ok(Self::from_parts(guards, &countries, &with_cities))
    }

    /// 由把關名稱、遊戲的國家清單，以及有城市定義的國家名稱組裝。
    pub fn from_parts(guards: &[impl AsRef<str>], countries: &[Country], with_cities: &HashSet<String>) -> Self {
        let mut owned_countries = [false; 256];
        let by_code: HashMap<String, &Country> = countries.iter().map(|c| (c.code.to_lowercase(), c)).collect();
        for country in countries {
            owned_countries[country.id as usize] = with_cities.contains(&country.name);
        }
        let mut owned_guards = [false; 256];
        owned_guards[0] = true;
        // 把關 1 起逐個判斷：它提到的每個州，遊戲都要擁有。
        for (slot, name) in owned_guards.iter_mut().skip(1).zip(guards.iter()) {
            if let Some(codes) = name.as_ref().strip_prefix("dlc_") {
                *slot = codes
                    .split("_and_")
                    .all(|code| by_code.get(code).is_some_and(|country| owned_countries[country.id as usize]));
            }
        }
        Self { guard_owned: owned_guards, country_owned: owned_countries }
    }

    pub fn guard(&self, guard: u8) -> bool {
        self.guard_owned[guard as usize]
    }

    /// 遊戲是否擁有國家 `id`（0 表示沒有國家：保留）。
    pub fn country(&self, id: u8) -> bool {
        id == 0 || self.country_owned[id as usize]
    }
}

/// 遊戲的國家清單（`def/country.sii`、其 include 的檔案，以及 DLC 或 mod
/// 帶來的每個 `country.*.sii`）。
pub fn read_countries(files: &GameFiles) -> Result<Vec<Country>, FileError> {
    let units = sii::read_family(files, "/def", "country")?;
    let mut countries = Vec::new();
    for unit in units.iter().filter(|unit| unit.class == "country_data") {
        let (Some(name), Some(id), Some(code)) = (
            unit.name.strip_prefix("country.data."),
            unit.get("country_id").and_then(|value| value.split_whitespace().next()).and_then(|word| word.parse().ok()),
            unit.get("country_code"),
        ) else {
            continue;
        };
        countries.push(Country { id, code: code.trim_matches('"').to_owned(), name: name.to_owned() });
    }
    Ok(countries)
}

/// [`keep_owned`] 從地圖移除了多少：按把關移除的，與按所在州移除的。
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Dropped {
    pub guarded: usize,
    pub elsewhere: usize,
}

/// 一個物件的把關編號（如有）與它是否被遊戲隱藏。
fn item_guard(data: &ItemData) -> (Option<u8>, bool) {
    match data {
        ItemData::Road { flags, .. }
        | ItemData::Prefab { flags, .. }
        | ItemData::MapArea { flags, .. }
        | ItemData::MapOverlay { flags, .. } => (Some(flags.dlc_guard), flags.hidden),
        ItemData::Company { dlc_guard, .. } => (Some(*dlc_guard), false),
        _ => (None, false),
    }
}

/// 把地圖修剪成玩家的遊戲所擁有的樣子：把關需要未擁有 DLC 的物件移除；
/// 無把關的物件（地形、建築、模型等）若位於未擁有的州（按 `countries`
/// 國家網格判斷）亦移除。
pub fn keep_owned(map: &mut Map, owned: &Owned, countries: &Countries) -> Dropped {
    let mut dropped = Dropped::default();
    let in_owned = |x: f32, z: f32| owned.country(countries.at(x, z));
    map.items.retain(|item| {
        let (guard, hidden) = item_guard(&item.data);
        let [x0, z0, x1, z1] = item.bounds;
        let inside = in_owned((x0 + x1) / 2.0, (z0 + z1) / 2.0);
        // 隱藏的道路、路口或地圖區域（只供遊戲導航、從不繪製：各州都有
        // 這類無把關的範本）還須位於遊戲擁有的州才保留。
        let keep = match (guard, hidden) {
            (Some(guard), true) => owned.guard(guard) && inside,
            (Some(guard), false) => owned.guard(guard),
            (None, _) => inside,
        };
        if !keep {
            match guard {
                Some(_) => dropped.guarded += 1,
                None => dropped.elsewhere += 1,
            }
        }
        keep
    });
    let nodes = &map.nodes;
    let at_node = |uid: u64| nodes.get(&uid).is_none_or(|node| in_owned(node.position[0], node.position[2]));
    let before = map.models.len() + map.walls.len();
    map.models.retain(|model| at_node(model.node));
    map.walls.retain(|wall| at_node(wall.start));
    dropped.elsewhere += before - map.models.len() - map.walls.len();
    dropped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_country(id: u8, code: &str, name: &str) -> Country {
        Country { id, code: code.to_owned(), name: name.to_owned() }
    }

    #[test]
    fn a_guard_needs_every_state_it_names_and_a_state_needs_its_cities() {
        let countries = [make_country(1, "CA", "california"), make_country(37, "OR", "oregon"), make_country(47, "WA", "washington")];
        let with_cities: HashSet<String> = ["california", "oregon"].iter().map(|c| c.to_string()).collect();
        let owned = Owned::from_parts(&["dlc_or", "dlc_wa", "dlc_wa_and_or", "dlc_xx"], &countries, &with_cities);
        assert!(owned.guard(0), "the base game's");
        assert!(owned.guard(1), "Oregon's");
        assert!(!owned.guard(2), "Washington's");
        assert!(!owned.guard(3), "Washington and Oregon's: both needed");
        assert!(!owned.guard(4), "a state the game doesn't define");
        assert!(!owned.guard(5), "past the list");
        assert!(owned.country(0) && owned.country(1) && owned.country(37));
        assert!(!owned.country(47));
    }

    #[test]
    fn reads_the_one_list_of_guards_in_the_executable() {
        let mut exe = b"\x01\x02.bat\0\0\0dlc_nv\0dlc_az\0\0\0\0dlc_wa_and_or\0dlc_tx\0dlc_\0".to_vec();
        exe.extend_from_slice(b"\0\0xdlc_ca\0dlc_nope\0dlc_xx_and\0");
        assert_eq!(read_guards(&exe), Some(vec!["dlc_nv".into(), "dlc_az".into(), "dlc_wa_and_or".into(), "dlc_tx".into()]));
        // 兩串清單：無從得知哪一串是遊戲的。
        exe.extend_from_slice(b"\0dlc_ut\0dlc_id\0");
        assert_eq!(read_guards(&exe), None);
        assert_eq!(read_guards(b"\0dlc_nv\0other\0"), None, "one name is no list");
    }

    /// 已安裝遊戲的清單本身（`WESTPLAY_ATS_EXE`：其 `amtrucks.exe`），
    /// 於 1.61.3.18 與 1.62.1.1 量度所得。
    #[test]
    #[ignore = "needs the game: WESTPLAY_ATS_EXE"]
    fn reads_the_games_own_list() {
        let exe = std::fs::read(std::env::var("WESTPLAY_ATS_EXE").expect("WESTPLAY_ATS_EXE")).unwrap();
        let guards = read_guards(&exe).expect("a list");
        assert_eq!((guards.len(), guards[0].as_str(), guards[21].as_str()), (57, "dlc_nv", "dlc_mt"));
        assert_eq!(guards[56], "dlc_sd_and_wy");
    }

    #[test]
    fn no_bytes_and_no_guards_own_nothing_but_the_base_game() {
        assert_eq!(read_guards(b""), None);
        assert_eq!(read_guards(b"no guards here"), None);
        let owned = Owned::from_parts(&[] as &[&str], &[], &HashSet::new());
        assert!(owned.guard(0) && owned.country(0));
        assert!(!owned.guard(1) && !owned.country(1));
    }
}
