//! 玩家貨車上實際安裝的部件及其喇叭，適用於喇叭隨部件而來的貨車
//!（改裝貨車的門板、A 柱、頂部控制台、後牆，各在貨車商店選配；
//! Renault T 的內裝，舊款沒有門喇叭）。
//!
//! 部件資料來自存檔：遊戲把玩家每輛車連同部件定義一併寫入，商店改裝後
//! 待遊戲存檔（行駛中會自動存檔）才生效。先按型號、再按車牌、最後按
//! 「正在駕駛的那輛」在存檔車輛中找出目標貨車；部件定義由遊戲本體與
//! 玩家檔案的模組讀取。內裝模型的原點即 SDK 預設的司機頭部位置，
//! 故喇叭在駕駛室座標中等於頭部加定位點，再加其在部件中的位置，
//! 並按定位點的旋轉轉向。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use yestplay_mapdata::archive::Archive;
use yestplay_mapdata::buildings::{self, Locator};
use yestplay_mapdata::files::{GameFiles, Mount};
use yestplay_mapdata::sii::{self, Unit};
use yestplay_shared::TruckInfo;

use crate::speakers::{self, Placed, Speaker};

#[derive(Clone, Debug, PartialEq)]
/// 存檔中一輛玩家貨車的資料。
pub struct SavedTruck {
    /// 型號，即其定義資料夾名（`scania.5s`）。
    pub model: String,
    /// 存檔所寫的車牌，不含國家（`CA 324KD`）。
    pub plate: String,
    /// 車牌所屬國家（`italy`）。
    pub country: String,
    /// 是否玩家正在駕駛的那輛（存檔的 `assigned_truck`）。
    pub assigned: bool,
    /// 部件定義路徑（`/def/vehicle/truck/scania.5s/interior/topline_6gp.sii` 等）。
    pub parts: Vec<String>,
}

/// 存檔單位中玩家的每一輛貨車（帶有貨車 `data.sii` 的車輛）。
pub fn saved_trucks(units: &[Unit]) -> Vec<SavedTruck> {
    let paths: HashMap<&str, &str> =
        units.iter().filter_map(|unit| Some((unit.name.as_str(), unit.get("data_path")?))).collect();
    let player = units.iter().find(|unit| unit.class == "player");
    let assigned = player.and_then(|player| player.get("assigned_truck")).filter(|name| *name != "null");
    units
        .iter()
        .filter(|unit| unit.class == "vehicle")
        .filter_map(|vehicle| {
            let parts: Vec<String> =
                vehicle.all("accessories").filter_map(|part| paths.get(part)).map(|path| (*path).to_owned()).collect();
            let model = parts.iter().find_map(|path| truck_model_of(path))?;
            let (plate, country) = split_plate(vehicle.get("license_plate").unwrap_or_default());
            Some(SavedTruck {
                model: model.to_owned(),
                plate: plate.trim().to_owned(),
                country: country.trim().to_owned(),
                assigned: assigned == Some(vehicle.name.as_str()),
                parts,
            })
        })
        .collect()
}

/// SDK 所指玩家正在駕駛的那輛存檔貨車：同型號中車牌相符者（多輛相符時取正在駕駛的）。
/// 存檔尚未有的貨車（剛買或改裝後未存檔、快速任務的車）一律視為找不到，
/// 絕不拿同型號另一輛的部件充數。SDK 沒有車牌時：同型號只有一輛便取它，否則取正在駕駛的。
pub fn find<'a>(trucks: &'a [SavedTruck], truck: &TruckInfo) -> Option<&'a SavedTruck> {
    let model = truck.id.as_str().strip_prefix("vehicle.").unwrap_or(truck.id.as_str());
    let of_model: Vec<&SavedTruck> = trucks.iter().filter(|saved| saved.model == model).collect();
    let pick = |candidates: Vec<&'a SavedTruck>| match candidates.as_slice() {
        [only] => Some(*only),
        _ => candidates.into_iter().find(|saved| saved.assigned),
    };
    if truck.plate.as_str().trim().is_empty() {
        return pick(of_model);
    }
    pick(
        of_model
            .into_iter()
            .filter(|saved| {
                plates_match(&saved.plate, truck.plate.as_str()) && saved.country == truck.plate_country.as_str()
            })
            .collect(),
    )
}

/// 兩塊車牌是否讀作相同：忽略遊戲的標記（`<offset …>`、`<img …>`）與空白。
fn plates_match(a: &str, b: &str) -> bool {
    fn strip_markup(plate: &str) -> String {
        let mut text = String::new();
        let mut in_tag = false;
        for c in plate.chars() {
            match c {
                '<' => in_tag = true,
                '>' => in_tag = false,
                c if !in_tag && !c.is_whitespace() => text.extend(c.to_lowercase()),
                _ => {}
            }
        }
        text
    }
    let a = strip_markup(a);
    !a.is_empty() && a == strip_markup(b)
}

/// 遊戲本體加上 `mods` 中對該型號有定義的模組（按玩家檔案的載入次序，後者覆蓋前者），
/// 部件定義在此找。
pub fn mount(game_dir: &Path, mods: &[PathBuf], model: &str) -> Result<GameFiles, String> {
    let mut files = GameFiles::install(game_dir).map_err(|e| e.to_string())?;
    let defs = format!("def/vehicle/truck/{model}");
    for path in mods {
        if path.is_dir() {
            if path.join(&defs).is_dir() {
                files.mount(Mount::Folder(path.clone()));
            }
            continue;
        }
        let Ok(archive) = Archive::open(path) else { continue };
        let listed = archive.list(&defs).ok().flatten().is_some();
        if listed || archive.contains(&format!("{defs}/data.sii")) {
            files.mount(Mount::Archive(archive));
        }
    }
    Ok(files)
}

#[derive(Clone, Debug, PartialEq)]
/// 一輛存檔貨車的部件所帶的東西：駕駛室內的喇叭，以及供日誌用的部件清單
///（插槽、模型檔名、喇叭數目）。
pub struct Fitted {
    pub speakers: Vec<Speaker>,
    /// 部件定義路徑（`/def/vehicle/truck/scania.5s/interior/topline_6gp.sii` 等）。
    pub parts: Vec<String>,
}

/// `truck` 部件的喇叭，按 `head`（SDK 預設頭部，即內裝模型原點）定位，
/// 由 `files` 讀取；沒有任何部件帶已知喇叭時為 `None`。
pub fn speakers(files: &GameFiles, truck: &SavedTruck, head: [f32; 3]) -> Result<Option<Fitted>, String> {
    let interior = truck
        .parts
        .iter()
        .find(|path| path.starts_with(&format!("/def/vehicle/truck/{}/interior/", truck.model)))
        .ok_or("no interior among its parts")?;
    let interior_model =
        read_definition(files, interior)?.get("model").map(str::to_owned).ok_or("the interior has no model")?;
    let pmg = files
        .read(&interior_model.replace(".pmd", ".pmg"))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("{interior_model} not found"))?;
    let locators = buildings::model_locators(&pmg).ok_or_else(|| format!("{interior_model}'s locators don't read"))?;
    let mut placed: Vec<Placed> = Vec::new();
    let mut parts = Vec::new();
    let identity_locator = Locator { name: String::new(), position: [0.0; 3], rotation: [1.0, 0.0, 0.0, 0.0] };
    let mut fit = |slot: &str, model: &str, locator: &Locator| {
        let Some(units) = speakers::of_model(model) else { return };
        let part = parts.len();
        placed.extend(units.iter().map(|unit| Placed {
            role: unit.role,
            size: unit.size,
            part,
            at: sum3(head, locate_point(locator, unit.at)),
        }));
        let file = model.rsplit('/').next().unwrap_or(model);
        parts.push(format!("{slot} {file} ({})", units.len()));
    };
    let interior_key = if speakers::of_model(interior).is_some() { interior.as_str() } else { interior_model.as_str() };
    fit("interior", interior_key, &identity_locator);
    for path in truck.parts.iter().filter(|path| path.contains("/accessory/")) {
        let Ok(part) = read_definition(files, path) else { continue };
        let Some(model) = part.get("interior_model") else { continue };
        let slot = part.name.rsplit('.').next().unwrap_or_default();
        let Some(locator) = locators.iter().find(|locator| locator.name == slot) else { continue };
        fit(slot, model, locator);
    }
    if placed.is_empty() {
        return Ok(None);
    }
    Ok(Some(Fitted { speakers: speakers::assemble(&placed), parts }))
}

/// 一個定義檔的單位。
fn read_definition(files: &GameFiles, path: &str) -> Result<Unit, String> {
    sii::read_units(files, path)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|unit| !unit.class.is_empty())
        .ok_or_else(|| format!("{path} has no definition"))
}

/// 把部件內的一點換算到定位點所在的模型座標：先按定位點旋轉，再平移到定位點。
fn locate_point(locator: &Locator, at: [f32; 3]) -> [f32; 3] {
    let [w, x, y, z] = locator.rotation;
    let u = [x, y, z];
    let cross =
        |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let t = cross(u, at).map(|v| 2.0 * v);
    let turned = sum3(sum3(at, t.map(|v| w * v)), cross(u, t));
    sum3(turned, locator.position)
}

/// 由貨車 `data.sii` 的路徑取出型號（資料夾名）；不是貨車定義路徑時為 `None`。
fn truck_model_of(path: &str) -> Option<&str> {
    path.strip_prefix("/def/vehicle/truck/")?.strip_suffix("/data.sii").filter(|model| !model.contains('/'))
}

/// 把存檔的車牌欄位拆成車牌與國家（以最後一個 `|` 分隔；沒有分隔符時兩者皆空）。
fn split_plate(field: &str) -> (&str, &str) {
    field.rsplit_once('|').unwrap_or_default()
}

/// 三維向量相加。
fn sum3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[cfg(test)]
mod tests {
    use yestplay_shared::FixedStr;

    use super::*;

    fn unit(class: &str, name: &str, attributes: &[(&str, &str)]) -> Unit {
        Unit {
            class: class.into(),
            name: name.into(),
            attributes: attributes.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(),
        }
    }

    fn save() -> Vec<Unit> {
        let vehicle = |name: &str, plate: &str, parts: &[&str]| {
            let mut attributes: Vec<(&str, &str)> = parts.iter().map(|part| ("accessories", *part)).collect();
            attributes.push(("license_plate", plate));
            unit("vehicle", name, &attributes)
        };
        let part = |name: &str, path: &str| unit("vehicle_accessory", name, &[("data_path", path)]);
        vec![
            unit("player", "player", &[("assigned_truck", "_nameless.2"), ("my_truck", "null")]),
            vehicle("_nameless.1", "CA 324KD   |italy", &["_p.1", "_p.2", "_p.3"]),
            vehicle("_nameless.2", "AB 111CD|italy", &["_p.4", "_p.5"]),
            vehicle("_nameless.3", "<offset hshift=-4>W 123<offset hshift=4>|germany", &["_p.6"]),
            part("_p.1", "/def/vehicle/truck/scania.5s/data.sii"),
            part("_p.2", "/def/vehicle/truck/scania.5s/interior/topline_6gp.sii"),
            part("_p.3", "/def/vehicle/truck/scania.5s/accessory/int_rearwall/sp8.sii"),
            part("_p.4", "/def/vehicle/truck/scania.5s/data.sii"),
            part("_p.5", "/def/vehicle/truck/scania.5s/interior/day_6.sii"),
            part("_p.6", "/def/vehicle/truck/scania.s_2016/data.sii"),
        ]
    }

    fn sdk_truck(id: &str, plate: &str, country: &str) -> TruckInfo {
        TruckInfo {
            id: FixedStr::new(id),
            plate: FixedStr::new(plate),
            plate_country: FixedStr::new(country),
            ..TruckInfo::default()
        }
    }

    #[test]
    fn reads_each_truck_of_the_save_with_its_parts() {
        let trucks = saved_trucks(&save());
        assert_eq!(trucks.len(), 3);
        assert_eq!(trucks[0].model, "scania.5s");
        assert_eq!((trucks[0].plate.as_str(), trucks[0].country.as_str()), ("CA 324KD", "italy"));
        assert_eq!(trucks[0].parts.len(), 3);
        assert!(!trucks[0].assigned && trucks[1].assigned);
        assert_eq!(trucks[2].model, "scania.s_2016");
    }

    #[test]
    fn finds_the_truck_by_its_model_and_plate() {
        let trucks = saved_trucks(&save());
        let by_plate = find(&trucks, &sdk_truck("vehicle.scania.5s", "CA 324KD", "italy"));
        assert_eq!(by_plate.map(|t| t.plate.as_str()), Some("CA 324KD"));
        let marked = find(&trucks, &sdk_truck("vehicle.scania.s_2016", "W 123", "germany"));
        assert_eq!(marked.map(|t| t.model.as_str()), Some("scania.s_2016"));
        assert_eq!(find(&trucks, &sdk_truck("vehicle.scania.5s", "CA 324KD", "france")), None);
        assert_eq!(find(&trucks, &sdk_truck("vehicle.scania.s_2016", "DB 798XK", "italy")), None);
        assert_eq!(find(&trucks, &sdk_truck("vehicle.daf.2021", "CA 324KD", "italy")), None);
        assert_eq!(
            find(&trucks, &sdk_truck("vehicle.scania.s_2016", "", "")).map(|t| t.model.as_str()),
            Some("scania.s_2016")
        );
        assert_eq!(find(&trucks, &sdk_truck("vehicle.scania.5s", "", "")).map(|t| t.plate.as_str()), Some("AB 111CD"));
    }

    #[test]
    fn reads_plates_the_same_whatever_the_markup_and_spacing() {
        assert!(plates_match("CA 324KD   ", "CA 324KD"));
        assert!(plates_match("<offset hshift=-4>W 123<offset hshift=4>", "W123"));
        assert!(!plates_match("CA 324KD", "CA 324KE"));
        assert!(!plates_match("", ""));
    }

    #[test]
    fn places_a_part_at_its_locator_turned_as_it_turns() {
        let straight =
            Locator { name: "int_rearwall".into(), position: [0.681, -0.025, 1.115], rotation: [1.0, 0.0, 0.0, 0.0] };
        let at = locate_point(&straight, [-0.857, 0.124, -0.060]);
        assert!(at.iter().zip([-0.176, 0.099, 1.055]).all(|(a, b)| (a - b).abs() < 1e-5), "{at:?}");
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let turned = Locator { rotation: [s, 0.0, s, 0.0], position: [0.0; 3], ..straight };
        let at = locate_point(&turned, [1.0, 0.0, 0.0]);
        assert!(at.iter().zip([0.0, 0.0, -1.0]).all(|(a, b)| (a - b).abs() < 1e-5), "{at:?}");
    }

    #[test]
    fn plate_and_model_helpers_handle_missing_pieces() {
        assert_eq!(split_plate("AB 111CD|italy"), ("AB 111CD", "italy"));
        assert_eq!(split_plate("no separator"), ("", ""));
        assert_eq!(truck_model_of("/def/vehicle/truck/scania.5s/data.sii"), Some("scania.5s"));
        assert_eq!(truck_model_of("/def/vehicle/truck/scania.5s/interior/x.sii"), None);
        assert!(!plates_match("<offset hshift=-4>", ""));
    }

}
