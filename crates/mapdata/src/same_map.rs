//! 兩張已建置地圖是否逐位元組相同：它們的圖磚檔案（各自 `map.json` 指明的
//! 資料夾）、道路標誌，以及 `map.json` 本身——但不計圖磚資料夾的名稱
//! （那是建置時間）與建置來源（`source`：建置程式版本、mod 檔案及其列出
//! 次序，屬建置而非地圖本身）。這正是「改變建置方式必須保持不變」的判準，
//! 也是同一地圖兩次建置、不論工作如何分工都必須給出的結果。一塊只列出而
//! 未寫入的純海圖磚，與一塊已寫入的純海圖磚視為相同
//! （見 [`crate::tiles::is_sea_only`]）：駕駛室顯示的地圖是相同的。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::tiles::{SEA_INDEX, TileOptions, is_sea_only};

/// 兩邊同名圖磚是否相同；任一邊缺失時回傳 `None`，由呼叫者記錄缺失。
fn tiles_alike(one: Option<TileContent<'_>>, other: Option<TileContent<'_>>) -> Option<bool> {
    match (one, other) {
        (Some(TileContent::Written(a)), Some(TileContent::Written(b))) => Some(a == b),
        (Some(TileContent::ListedSea), Some(TileContent::ListedSea)) => Some(true),
        (Some(TileContent::ListedSea), Some(TileContent::Written(file)))
        | (Some(TileContent::Written(file)), Some(TileContent::ListedSea)) => {
            Some(is_sea_only(file, TileOptions::default().buffer))
        }
        _ => None,
    }
}

/// 在 `first` 與 `second` 建置的地圖（各自是含 `map.json` 的資料夾）有何不同：
/// 只在一邊出現、或兩邊都有但內容不同者（`map.json` 按上文判準），以及
/// 相同檔案的數目。任一邊不是已建置地圖時回傳錯誤。
pub fn differences(first: &Path, second: &Path) -> Result<(Vec<String>, usize), String> {
    let (a, b) = (load_built_map(first)?, load_built_map(second)?);
    let mut differ: Vec<String> = Vec::new();
    if a.normalised_manifest != b.normalised_manifest {
        differ.push("map.json".into());
    }
    let mut same = 0;
    let names: BTreeSet<&String> = a
        .file_bytes
        .keys()
        .chain(&a.sea_tiles)
        .chain(b.file_bytes.keys())
        .chain(&b.sea_tiles)
        .collect();
    for name in names {
        match (a.content_of(name), b.content_of(name)) {
            (Some(_), None) => differ.push(format!("{name}: only in the first")),
            (None, _) => differ.push(format!("{name}: only in the second")),
            (one, other) => {
                if tiles_alike(one, other).unwrap_or(false) {
                    same += 1;
                } else {
                    differ.push(format!("{name}: different"));
                }
            }
        }
    }
    Ok((differ, same))
}

/// 已建置地圖的一塊圖磚：一個檔案，或只列出而未寫入的純海。
enum TileContent<'a> {
    Written(&'a [u8]),
    ListedSea,
}

/// 一張已建置地圖：除去圖磚資料夾名稱後的清單（清單中每個路徑都除去：
/// 圖磚、地點、表面、網格、國家、世界），以及按地圖內路徑索引的檔案
/// （圖磚與標誌）。
struct BuiltMap {
    normalised_manifest: serde_json::Value,
    file_bytes: BTreeMap<String, Vec<u8>>,
    /// 只列出而未寫入的純海圖磚，路徑格式與 `file_bytes` 相同。
    sea_tiles: BTreeSet<String>,
}

impl BuiltMap {
    fn content_of(&self, name: &str) -> Option<TileContent<'_>> {
        match self.file_bytes.get(name) {
            Some(file) => Some(TileContent::Written(file)),
            None => self.sea_tiles.contains(name).then_some(TileContent::ListedSea),
        }
    }
}

fn load_built_map(dir: &Path) -> Result<BuiltMap, String> {
    let at = |error: &dyn std::fmt::Display| format!("{}: {error}", dir.display());
    let text = std::fs::read_to_string(dir.join("map.json")).map_err(|error| at(&error))?;
    let mut manifest: serde_json::Value = serde_json::from_str(&text).map_err(|error| at(&error))?;
    let tiles = manifest["tiles"].as_str().ok_or_else(|| at(&"map.json names no tiles"))?.to_owned();
    // 資料夾名稱是建置時間，出現在指向它的每個路徑中；其內容在下方另行比較。
    let fields = manifest.as_object_mut().ok_or_else(|| at(&"map.json isn't an object"))?;
    fields.remove("source");
    // 只列出的純海圖磚：作為圖磚，與另一張地圖在同一位置的內容比較。
    let listed = fields.remove("seaTiles").and_then(|index| index.as_str().map(str::to_owned));
    rewrite_folder_prefix(&mut manifest, &tiles);
    let mut files = BTreeMap::new();
    for (folder, under) in [(dir.join(&tiles), "tiles"), (dir.join("signs"), "signs")] {
        read_tree(&folder, &folder, under, &mut files).map_err(|error| at(&error))?;
    }
    let mut sea = BTreeSet::new();
    if let Some(index) = listed {
        load_sea_index(dir, &index, &mut files, &mut sea).map_err(|error| at(&error))?;
    }
    Ok(BuiltMap { normalised_manifest: manifest, file_bytes: files, sea_tiles: sea })
}

/// 讀入純海圖磚的索引：把列出的圖磚登記到 `sea`，並從 `files` 移除
/// 索引本身與每個縮放級別的範例海圖磚（它們是圖磚的存放方式，不是圖磚）。
/// 錯誤以字串回傳，由呼叫者加上資料夾前綴。
fn load_sea_index(
    dir: &Path,
    index: &str,
    files: &mut BTreeMap<String, Vec<u8>>,
    sea: &mut BTreeSet<String>,
) -> Result<(), String> {
    let text = std::fs::read_to_string(dir.join(index)).map_err(|error| error.to_string())?;
    let index: serde_json::Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    for (z, zoom) in index["zooms"].as_object().ok_or("the sea's list has no zooms")? {
        if let Some(tile) = zoom["tile"].as_str() {
            files.remove(&format!("tiles/{tile}"));
        }
        for run in zoom["rows"].as_array().ok_or("the sea's list has no rows")? {
            let run: Vec<u64> =
                run.as_array().into_iter().flatten().filter_map(serde_json::Value::as_u64).collect();
            let [y, first, last] = run[..] else { return Err("a run of sea tiles isn't a row, first, last".into()) };
            sea.extend((first..=last).map(|x| format!("tiles/{z}/{x}/{y}.pbf")));
        }
    }
    files.remove(&format!("tiles/{SEA_INDEX}"));
    Ok(())
}

/// 把 `value` 中任何以 `folder` 開頭的路徑，改為以 `tiles` 開頭。
fn rewrite_folder_prefix(value: &mut serde_json::Value, folder: &str) {
    match value {
        serde_json::Value::String(text) => {
            if let Some(rest) = text.strip_prefix(folder) {
                *text = format!("tiles{rest}");
            }
        }
        serde_json::Value::Array(values) => values.iter_mut().for_each(|value| rewrite_folder_prefix(value, folder)),
        serde_json::Value::Object(fields) => fields.values_mut().for_each(|value| rewrite_folder_prefix(value, folder)),
        _ => {}
    }
}

/// `dir` 之下的每個檔案（資料夾不存在則沒有檔案），以其相對 `root` 的路徑
/// 冠上 `under` 作為鍵。
fn read_tree(root: &Path, dir: &Path, under: &str, files: &mut BTreeMap<String, Vec<u8>>) -> std::io::Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(()) };
    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            read_tree(root, &path, under, files)?;
        } else {
            let name = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            files.insert(format!("{under}/{name}"), std::fs::read(&path)?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TempDir;

    fn write_built_map(dir: &Path, folder: &str, tile: &[u8]) {
        std::fs::create_dir_all(dir.join(folder).join("10")).unwrap();
        std::fs::write(dir.join(folder).join("10/1.pbf"), tile).unwrap();
        let places = format!("{folder}/places.json");
        let manifest = serde_json::json!({ "tiles": folder, "places": places, "source": folder });
        std::fs::write(dir.join("map.json"), manifest.to_string()).unwrap();
    }

    #[test]
    fn two_builds_differ_only_by_what_they_hold() {
        let (a, b) = (TempDir::new(), TempDir::new());
        // 建置時間不同（資料夾名稱與建置來源不同）：視為相同。
        write_built_map(&a.path, "tiles-100", b"tile");
        write_built_map(&b.path, "tiles-200", b"tile");
        assert_eq!(differences(&a.path, &b.path), Ok((Vec::new(), 1)));
        // 一塊圖磚不同；一塊圖磚只在一邊。
        write_built_map(&b.path, "tiles-200", b"other");
        std::fs::write(b.path.join("tiles-200/10/2.pbf"), b"more").unwrap();
        let (differ, same) = differences(&a.path, &b.path).unwrap();
        assert_eq!(differ, ["tiles/10/1.pbf: different", "tiles/10/2.pbf: only in the second"]);
        assert_eq!(same, 0);
        assert!(differences(&a.path, &a.path.join("none")).is_err());
    }

    #[test]
    fn a_tile_listed_as_open_sea_is_the_same_as_one_written_of_it() {
        // 縮放 12 的純海圖磚（基礎地圖的），以及一塊帶海岸線的圖磚。
        let hex = |text: &str| -> Vec<u8> {
            (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
        };
        let sea = hex("1a1f78020a0373656112131803220f0980417f1a008042ff410000ff410f288020");
        let shore = hex("1a2278020a0373656112151803221109ef03ff031a008088020f0000ff87020f28808001");
        let (listed, written) = (TempDir::new(), TempDir::new());
        // 一張地圖把圖磚 12/5/7 列為海（檔案不存在）；另一張把它寫了出來。
        write_built_map(&listed.path, "tiles-1", b"tile");
        std::fs::create_dir_all(listed.path.join("tiles-1/sea")).unwrap();
        std::fs::write(listed.path.join("tiles-1/sea/12.pbf"), &sea).unwrap();
        let index = serde_json::json!({ "zooms": { "12": { "tile": "sea/12.pbf", "rows": [[7, 5, 5]] } } });
        std::fs::write(listed.path.join("tiles-1").join(SEA_INDEX), index.to_string()).unwrap();
        let mut manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(listed.path.join("map.json")).unwrap()).unwrap();
        manifest["seaTiles"] = serde_json::json!(format!("tiles-1/{SEA_INDEX}"));
        std::fs::write(listed.path.join("map.json"), manifest.to_string()).unwrap();
        write_built_map(&written.path, "tiles-2", b"tile");
        std::fs::create_dir_all(written.path.join("tiles-2/12/5")).unwrap();
        std::fs::write(written.path.join("tiles-2/12/5/7.pbf"), &sea).unwrap();
        assert_eq!(differences(&listed.path, &written.path), Ok((Vec::new(), 2)));
        assert_eq!(differences(&written.path, &listed.path), Ok((Vec::new(), 2)));
        // 寫出的圖磚帶海岸線：與列出的海不同。
        std::fs::write(written.path.join("tiles-2/12/5/7.pbf"), &shore).unwrap();
        assert_eq!(differences(&listed.path, &written.path).unwrap().0, ["tiles/12/5/7.pbf: different"]);
    }

    #[test]
    fn a_map_compared_with_itself_has_no_differences() {
        let a = TempDir::new();
        write_built_map(&a.path, "tiles-100", b"tile");
        assert_eq!(differences(&a.path, &a.path), Ok((Vec::new(), 1)));
        // 缺少清單的資料夾是錯誤，並指出是哪個資料夾。
        let empty = TempDir::new();
        let error = differences(&empty.path, &a.path).unwrap_err();
        assert!(error.contains(&empty.path.display().to_string()), "{error}");
    }
}
