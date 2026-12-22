//! 平板配件組裝：為沒有 YestPlay 畫面的貨車提供一台可購買的平板，
//! 放在懸掛物品位置或自成一組的儀表組合位置，螢幕顯示平板版面
//! 的紋理，貨車本身的畫面維持遊戲導航。
//!
//! 兩種位置都只定義車內模型，車外不繪製，與儀表畫面的可見性
//! 一致，宿主端才能以畫面是否繪製判斷鏡頭位置。儀表組合玩具點
//! 上的平板則以掛鉤配件定義，任何組合的玩具點都能放。
//!
//! 模型由來源模型改製：原點移到站立底座中央或懸掛點，朝駕駛員
//! 轉向，玻璃只顯示紋理中畫面本體的列；支架與夾具以盒體幾何
//! 生成，材質與顏色取自機身背面。特定車輛與模組會被排除，
//! 其標記寫給插件，使平板在那些車內保持空白。

// ===== 匯入 =====

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use westplay_mapdata::archive::Archive;
use westplay_mapdata::buildings;
use westplay_mapdata::cityhash::city_hash64;
use westplay_mapdata::files::{GameFiles, Mount};
use westplay_mapdata::save;
use westplay_mapdata::token::string_to_token;
use westplay_shared::SCREEN_HEIGHT;

// ===== 公開型別 =====

/// 平板在貨車上的安裝位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Slot {
    /// 懸掛物品位置，固定在懸掛點。
    Hanging,
    /// 儀表組合位置，自成一組站在組合的玩具點上。
    DashboardSet,
}

impl Slot {
    const EVERY_SLOT: [Self; 2] = [Self::Hanging, Self::DashboardSet];

    /// 此位置在貨車配件中的資料夾名，亦為單位名末段。
    pub fn folder(self) -> &'static str {
        match self {
            Self::Hanging => "toyhang",
            Self::DashboardSet => "set_dashbrd",
        }
    }
}

/// 某輛貨車的一個平板安裝位置。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Spot {
    /// 貨車 id。
    pub truck: String,
    /// 安裝位置種類。
    pub slot: Slot,
}

impl Spot {
    /// 建立一個安裝位置。
    pub fn new(truck: &str, slot: Slot) -> Self {
        Self { truck: truck.to_owned(), slot }
    }
}

// ===== 常數與尺寸 =====

/// 來源平板模型位元組。
const SOURCE_PMG: &[u8] = include_bytes!("../../../assets/tablet/ipad.pmg");

/// 來源模型描述檔，作為新描述檔的版式範本。
const SOURCE_PMD: &[u8] = include_bytes!("../../../assets/tablet/Kedi739.pmd");

/// 機身顏色紋理位元組。
const SOURCE_DDS: &[u8] = include_bytes!("../../../assets/tablet/ipad.dds");

/// 商店圖示來源圖。
const ICON_PNG: &[u8] = include_bytes!("../../../app/icons/128x128@2x.png");

/// 平板檔案在遊戲檔案系統中的目錄。
const DIR: &str = "vehicle/truck/upgrade/westplay_tablet";

/// 商店圖示所在目錄。
const ICON_DIR: &str = "material/ui/accessory";

/// 站立平板的模型與配件名。
const NAME: &str = "westplay_tablet";

/// 懸掛平板的模型名，俯仰不同時加後綴區分。
const HANGING: &str = "westplay_tablet_hang";

/// 放在儀表組合玩具點上的平板模型名。
const ON_SLOT: &str = "westplay_tablet_slot";

/// 掛鉤配件定義檔路徑，依遊戲慣例以模組名區分。
const HOOKUPS: &str = "def/vehicle/addon_hookup_storage.westplay.sii";

/// 配件單位名的首段，須符合遊戲 token 長度限制。
const UNIT: &str = "wp_tablet";

/// 平板朝駕駛員轉向的角度（度）。
const TOWARD_DRIVER: f32 = 20.0;

/// 自成儀表組合時先轉正對車廂、再朝駕駛員的總角度。
const ON_A_SET: f32 = 180.0 + TOWARD_DRIVER;

/// 站立時向後傾斜的角度（度）。
const LEAN_BACK: f32 = 15.0;

/// 站立時平板底邊高出支架底面的距離（米）。
const STAND_LIFT: f32 = 0.012;

/// 站立時平板底邊相對安裝點的前後偏移（米）。
const STAND_SEAT: f32 = -0.02;

/// 支架臂接觸平板背面的高度比例。
const ARM_UP: f32 = 0.38;

/// 懸掛時平板頂邊低於懸掛點的距離（米）。
const HANG_DROP: f32 = 0.018;

/// 懸掛臂向上伸入飾板內的高度（米）。
const BAR_UP: f32 = 0.03;

/// 懸掛臂寬度（米）。
const ARM_WIDTH: f32 = 0.024;

/// 懸掛臂深度（米）。
const ARM_DEPTH: f32 = 0.012;

/// 懸掛臂底座寬度（米）。
const FOOT_WIDTH: f32 = 0.04;

/// 懸掛臂底座高度（米）。
const FOOT_HEIGHT: f32 = 0.006;

/// 夾具沿平板頂邊的寬度（米）。
const CLAMP_WIDTH: f32 = 0.10;

/// 夾具壁厚（米）。
const CLAMP_WALL: f32 = 0.0025;

/// 夾具與平板表面之間的間隙（米）。
const CLAMP_GAP: f32 = 0.0003;

/// 夾具前唇覆蓋玻璃的深度（米）。
const CLAMP_FRONT: f32 = 0.005;

/// 夾具後唇沿背面下伸的深度（米）。
const CLAMP_BACK: f32 = 0.025;

/// 計算背面位置時排除相機凸起的範圍（米）。
const CAMERA_FROM: f32 = 0.007;

/// 來源模型中機身部件的序號。
const BODY: usize = 0;

/// 來源模型中玻璃部件的序號。
const SCREEN: usize = 1;

/// 來源模型檔的格式標記值。
const PMG_MAGIC: u32 = 0x506d_6715;

/// 模型標頭中部件數欄位的字序。
const PIECES: usize = 1;

/// 模型標頭中零件數欄位的字序。
const PARTS: usize = 2;

/// 模型標頭中邊界資料起始的字序。
const BOUNDS: usize = 8;

/// 模型標頭中零件表位置欄位的字序。
const PARTS_AT: usize = 19;

/// 模型標頭中定位點表位置欄位的字序。
const LOCATORS_AT: usize = 20;

/// 模型標頭中部件表位置欄位的字序。
const PIECES_AT: usize = 21;

/// 模型標頭中字串區位置欄位的字序。
const STRINGS_AT: usize = 22;

/// 模型標頭中頂點區位置欄位的字序。
const VERTICES_AT: usize = 24;

/// 模型標頭中索引區位置欄位的字序。
const INDICES_AT: usize = 26;

/// 模型標頭大小（位元組）。
const HEADER_SIZE: usize = 0x70;

/// 零件記錄大小（位元組）。
const PART_SIZE: usize = 24;

/// 部件記錄大小（位元組）。
const PIECE_SIZE: usize = 100;

/// 部件記錄中索引數欄位的字序。
const PIECE_INDICES: usize = 0;

/// 部件記錄中頂點數欄位的字序。
const PIECE_VERTICES: usize = 1;

/// 部件記錄中材質序號欄位的字序。
const PIECE_MATERIAL: usize = 4;

/// 部件記錄中邊界資料起始的字序。
const PIECE_BOUNDS: usize = 5;

/// 部件記錄中頂點步幅欄位的字序。
const PIECE_STRIDE: usize = 15;

/// 部件記錄中位置資料位置欄位的字序。
const PIECE_POSITIONS: usize = 16;

/// 部件記錄中法線資料位置欄位的字序。
const PIECE_NORMALS: usize = 17;

/// 部件記錄中紋理座標位置欄位的字序。
const PIECE_UVS: usize = 18;

/// 部件記錄中顏色資料位置欄位的字序。
const PIECE_COLOURS: usize = 19;

/// 部件記錄中索引資料位置欄位的字序。
const PIECE_INDEX_AT: usize = 24;

/// 排除模組的關鍵詞雜湊組：同組詞全出現即排除，
/// 比對模組檔名與清單的作者、顯示名。
const APART: &[&[u64]] =
    &[&[0xdd10_e007_18e3_ff30], &[0xc237_0cf4_6903_dd71, 0xa08c_a3fb_d82a_c129, 0x94ab_97db_93df_f806]];

/// 永不給平板的車輛 id 雜湊。
const APART_VEHICLES: &[u64] = &[0xb162_96d6_78c2_d0a8, 0x1cb7_e722_157f_00ff];

// ===== 公開入口 =====

/// 組裝平板的全部檔案：各位置的模型與描述檔、材質、紋理、
/// 圖示，以及每個安裝位置的配件定義。無任何位置時回報錯誤。
pub fn files(
    spots: &[Spot],
    pitches: &BTreeMap<String, f32>,
    screen_texture: &str,
    texture_height: u32,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    if spots.is_empty() {
        return Err("no truck with hanging items or dashboard sets".into());
    }
    let tenths = |truck: &str| pitches.get(truck).map_or(0, |pitch| pitch_tenths(*pitch));
    let hanging: BTreeSet<i32> =
        spots.iter().filter(|spot| spot.slot == Slot::Hanging).map(|spot| tenths(&spot.truck)).collect();
    let mut files = vec![
        (format!("{DIR}/{NAME}.pmg"), build_tablet_model(texture_height, Placement::Standing(ON_A_SET))?),
        (format!("{DIR}/{NAME}.pmd"), build_descriptor()?),
        (format!("{DIR}/{ON_SLOT}.pmg"), build_tablet_model(texture_height, Placement::Standing(TOWARD_DRIVER))?),
        (format!("{DIR}/{ON_SLOT}.pmd"), build_descriptor()?),
        (HOOKUPS.to_owned(), hookup_definition().into_bytes()),
        (format!("{DIR}/body.mat"), body_material_text().into_bytes()),
        (format!("{DIR}/screen.mat"), screen_material_text(screen_texture).into_bytes()),
        (format!("{DIR}/{NAME}.tobj"), crate::game_mod::tobj(&format!("/{DIR}/{NAME}.dds"))),
        (format!("{DIR}/{NAME}.dds"), SOURCE_DDS.to_vec()),
        (format!("{ICON_DIR}/{NAME}.mat"), crate::game_mod::material(NAME).into_bytes()),
        (format!("{ICON_DIR}/{NAME}.tobj"), crate::game_mod::tobj(&format!("/{ICON_DIR}/{NAME}.dds"))),
        (format!("{ICON_DIR}/{NAME}.dds"), build_shop_icon()?),
    ];
    for &pitch in &hanging {
        let name = suspended_model_name(pitch);
        files.push((format!("{DIR}/{name}.pmg"), build_tablet_model(texture_height, Placement::Suspended(pitch as f32 / 10.0))?));
        files.push((format!("{DIR}/{name}.pmd"), build_descriptor()?));
    }
    for spot in spots.iter().filter(|spot| !vehicle_is_set_apart(&spot.truck)) {
        let model = match spot.slot {
            Slot::Hanging => suspended_model_name(tenths(&spot.truck)),
            Slot::DashboardSet => NAME.to_owned(),
        };
        files.push((accessory_definition_path(spot), accessory_definition(spot, &model).into_bytes()));
    }
    Ok(files)
}

/// 讀取各懸掛位置所屬貨車的懸掛點俯仰角（度），
/// 取其內裝模型中最常見的值；讀不到的貨車不列入。
pub fn hanging_pitches(files: &GameFiles, spots: &[Spot]) -> BTreeMap<String, f32> {
    let mut pitches = BTreeMap::new();
    for spot in spots.iter().filter(|spot| spot.slot == Slot::Hanging) {
        let dir = format!("def/vehicle/truck/{}/interior", spot.truck);
        let models: BTreeSet<String> = files
            .list(&dir)
            .unwrap_or_default()
            .iter()
            .filter(|name| name.ends_with(".sii"))
            .filter_map(|name| files.read(&format!("{dir}/{name}")).ok().flatten())
            .flat_map(|bytes| {
                String::from_utf8_lossy(&bytes)
                    .lines()
                    .filter_map(|line| {
                        line.trim().strip_prefix("model:").map(|rest| rest.trim().trim_matches('"').to_owned())
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut counts: BTreeMap<i32, usize> = BTreeMap::new();
        for model in &models {
            let path = model.trim_start_matches('/').replace(".pmd", ".pmg");
            let Some(pmg) = files.read(&path).ok().flatten() else { continue };
            let Some(locators) = buildings::model_locators(&pmg) else { continue };
            if let Some(hang) = locators.iter().find(|locator| locator.name == Slot::Hanging.folder()) {
                *counts.entry(pitch_tenths(locator_pitch_degrees(hang.rotation))).or_default() += 1;
            }
        }
        if let Some((&tenths, _)) = counts.iter().max_by_key(|(_, count)| **count) {
            pitches.insert(spot.truck.clone(), tenths as f32 / 10.0);
        }
    }
    pitches
}

/// 列出遊戲檔案中可裝平板的貨車位置，
/// 名稱須能組成合法單位名的才列入。
pub fn trucks(files: &GameFiles) -> Result<Vec<Spot>, String> {
    let mut spots = Vec::new();
    for truck in files.dirs("def/vehicle/truck").map_err(|error| error.to_string())? {
        if !truck.split('.').all(|part| string_to_token(part).is_some()) {
            continue;
        }
        let slots = files.dirs(&format!("def/vehicle/truck/{truck}/accessory")).map_err(|error| error.to_string())?;
        for slot in Slot::EVERY_SLOT {
            if slots.iter().any(|folder| folder == slot.folder()) {
                spots.push(Spot::new(&truck, slot));
            }
        }
    }
    Ok(spots)
}

/// 列出所有模組中可裝平板的貨車位置，去重並排序。
pub fn mod_trucks(mods: &[PathBuf]) -> Vec<Spot> {
    mod_trucks_and_marks(mods).0
}

/// 同上，並一併回傳被排除車輛的標記，
/// 供插件在那些車內保持平板空白。
pub fn mod_trucks_and_marks(mods: &[PathBuf]) -> (Vec<Spot>, Vec<u64>) {
    let (mut found, mut apart) = (BTreeSet::new(), BTreeSet::new());
    for files in mods {
        let mount = if files.is_dir() {
            Mount::Folder(files.clone())
        } else {
            match Archive::open(files) {
                Ok(archive) => Mount::Archive(archive),
                Err(_) => continue,
            }
        };
        let mounted = GameFiles::new(vec![mount]);
        if mod_is_set_apart(files, &mounted) {

            apart.extend(mounted.dirs("def/vehicle/truck").unwrap_or_default());
        } else {
            found.extend(trucks(&mounted).unwrap_or_default());
        }
    }
    // 被排除模組的車輛，即使其他模組也列出，一律不給平板。
    let spots = found.into_iter().filter(|spot: &Spot| !apart.contains(&spot.truck)).collect();
    (spots, collect_apart_marks(&apart))
}

/// 把排除標記寫入 YestPlay 自家資料夾，
/// 先寫暫存檔再改名覆蓋，避免插件讀到半成品。
pub fn write_apart(marks: &[u64], dir: &Path, kind: crate::game::Kind) -> std::io::Result<()> {
    let file = westplay_shared::tablet_apart_file(kind.sdk_id());
    let path = dir.join(file);
    let partial = dir.join(format!("{file}.partial"));
    std::fs::write(&partial, westplay_shared::write_marks(marks))?;
    // 暫存檔寫好後才改名覆蓋，插件不會讀到半成品。
    std::fs::rename(&partial, &path)
}

/// 讀回已組裝模組中實際寫入平板定義的位置；
/// 讀不到時回傳空清單。
pub fn trucks_in_mod(path: &Path) -> Vec<Spot> {
    let Ok(archive) = Archive::open(path) else { return Vec::new() };
    let files = GameFiles::new(vec![Mount::Archive(archive)]);
    let truck_dirs = files.dirs("def/vehicle/truck").unwrap_or_default();
    truck_dirs
        .iter()
        .flat_map(|truck| Slot::EVERY_SLOT.map(|slot| Spot::new(truck, slot)))
        .filter(|spot| files.read(&accessory_definition_path(spot)).is_ok_and(|found| found.is_some()))
        .collect()
}

// ===== 車輛篩選與排除標記 =====

/// 依懸掛點俯仰（十分之一度）決定懸掛模型名，
/// 水平時用基本名，上仰與下俯以不同後綴區分。
fn suspended_model_name(tenths: i32) -> String {
    match tenths {
        0 => HANGING.to_owned(),
        up if up > 0 => format!("{HANGING}_p{up}"),
        down => format!("{HANGING}_m{}", -down),
    }
}

/// 把俯仰角換算為十分之一度的整數，作為模型區分鍵。
fn pitch_tenths(pitch: f32) -> i32 {
    (pitch * 10.0).round() as i32
}

/// 由定位點的四元數旋轉算出玩具正面朝上的俯仰角（度）。
fn locator_pitch_degrees([w, x, y, z]: [f32; 4]) -> f32 {

    let up = -(2.0 * (y * z - w * x));
    up.clamp(-1.0, 1.0).asin().to_degrees()
}

/// 某安裝位置的配件定義檔路徑。
fn accessory_definition_path(spot: &Spot) -> String {
    format!("def/vehicle/truck/{}/accessory/{}/{NAME}.sii", spot.truck, spot.slot.folder())
}

/// 彙整排除標記：固定車輛與被排除模組的車輛 id 雜湊，
/// 去重後排序。
fn collect_apart_marks(apart: &BTreeSet<String>) -> Vec<u64> {
    let mut marks: BTreeSet<u64> = APART_VEHICLES.iter().copied().collect();
    marks.extend(apart.iter().map(|id| city_hash64(id.as_bytes())));
    marks.into_iter().collect()
}

/// 判斷模組是否命中排除關鍵詞組，
/// 比對檔名與清單作者、顯示名的詞彙雜湊。
fn mod_is_set_apart(path: &Path, mounted: &GameFiles) -> bool {
    let words = hashed_words;
    let named = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();

    let manifest = mounted.read("manifest.sii").ok().flatten().and_then(|bytes| save::read(&bytes).ok());
    let mut all = words(&named);
    for unit in manifest.iter().flatten() {
        for said in ["author", "display_name"].into_iter().filter_map(|field| unit.get(field)) {
            all.extend(words(said));
        }
    }
    APART.iter().any(|group| group.iter().all(|word| all.contains(word)))
}

/// 把文字拆詞、轉小寫並逐詞雜湊成集合。
fn hashed_words(text: &str) -> BTreeSet<u64> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| city_hash64(word.as_bytes()))
        .collect()
}

/// 判斷車輛 id 是否在固定排除名單內。
fn vehicle_is_set_apart(truck: &str) -> bool {
    westplay_shared::vehicle_marked(truck, APART_VEHICLES)
}

// ===== 配件定義與材質文字 =====

/// 產生某位置的配件定義文字：只有車內模型，
/// 商店價格與圖示等欄位照遊戲配件慣例。
fn accessory_definition(spot: &Spot, model: &str) -> String {
    let (truck, slot) = (&spot.truck, spot.slot.folder());
    format!(
        "SiiNunit\n{{\naccessory_addon_data : {UNIT}.{truck}.{slot}\n{{\n\tname: \"WestPlay tablet\"\n\tprice: 1\n\tunlock: 0\n\ticon: \"{NAME}\"\n\tpart_type: aftermarket\n\n\tinterior_model: \"/{DIR}/{model}.pmd\"\n}}\n}}\n"
    )
}

/// 產生儀表組合玩具點的掛鉤配件定義文字。
fn hookup_definition() -> String {
    format!(
        "SiiNunit
{{
accessory_hookup_int_data : {UNIT}.addon_hookup
{{
	name: \"WestPlay tablet\"
	price: 1
	unlock: 0
	icon: \"{NAME}\"
	part_type: aftermarket

	model: \"/{DIR}/{ON_SLOT}.pmd\"

	suitable_for[]: \"{}\"
}}
}}
",
        Slot::DashboardSet.folder()
    )
}

/// 機身材質文字：以機身顏色紋理受光呈現。
fn body_material_text() -> String {
    format!(
        "effect : \"eut2.dif.spec.rfx\" {{\n\tadditional_ambient : 0.000000\n\tdiffuse : {{ 1.000000 , 1.000000 , 1.000000 }}\n\treflection : 0.000000\n\tshininess : 80.000000\n\tspecular : {{ 1.000000 , 1.000000 , 1.000000 }}\n\ttexture : \"texture_base\" {{\n\t\tsource : \"/{DIR}/{NAME}.tobj\"\n\t\tsampler : default\n\t}}\n}}\n"
    )
}

/// 螢幕材質文字：引用平板畫面紋理，
/// 日間亮度低於貨車原廠畫面、夜間相同。
fn screen_material_text(texture: &str) -> String {
    format!(
        "effect : \"eut2.dif.lum.rfx\" {{\n\tadditional_ambient : 0.000000\n\tdiffuse : {{ 0.132868 , 0.132868 , 0.132868 }}\n\tluminance_night : 10.000000\n\tluminance_output : 1500.000000\n\treflection : 0.000000\n\tshininess : 40.000000\n\tspecular : {{ 0.010023 , 0.010023 , 0.010023 }}\n\ttexture : \"texture_base\" {{\n\t\tsource : \"{texture}\"\n\t\tsampler : default\n\t}}\n}}\n"
    )
}

// ===== 模型幾何 =====

/// 模型原點的放法：站立於底座，或懸掛於懸掛點下方，
/// 內含轉向角或需抵消的懸掛點俯仰。
#[derive(Clone, Copy)]
enum Placement {
    /// 站立：原點在底座中央，內含朝駕駛員的轉向角。
    Standing(f32),
    /// 懸掛：原點在懸掛點，內含需抵消的俯仰角。
    Suspended(f32),
}

/// 懸掛平板的轉向：先朝駕駛員轉，再抵消懸掛點俯仰使頂邊水平。
fn suspended_turn(p: [f32; 3], level: f32) -> [f32; 3] {
    turn_about_x(turn_about_upright(p, TOWARD_DRIVER), -level)
}

/// 繞模型 x 軸旋轉一點，角度以度計。
fn turn_about_x(p: [f32; 3], degrees: f32) -> [f32; 3] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [p[0], p[1] * cos - p[2] * sin, p[1] * sin + p[2] * cos]
}

/// 繞模型直立軸旋轉一點，正面朝向駕駛員一側。
fn turn_about_upright(p: [f32; 3], degrees: f32) -> [f32; 3] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [p[0] * cos - p[2] * sin, p[1], p[0] * sin + p[2] * cos]
}

/// 兩向量的外積。
fn cross_product(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// 盒體規格：中心、三個軸向與各軸半尺寸。
type BoxSpec = ([f32; 3], [[f32; 3]; 3], [f32; 3]);

/// 由最小與最大角點建立軸對齊盒體規格。
fn span_box(low: [f32; 3], high: [f32; 3]) -> BoxSpec {
    let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    ([0, 1, 2].map(|k| (low[k] + high[k]) / 2.0), axes, [0, 1, 2].map(|k| (high[k] - low[k]) / 2.0))
}

/// 生成站立支架部件：底板、前唇與支撐臂，
/// 材質與顏色取自機身背面。
fn build_stand_piece(body: &ModelPiece, turn: f32, height: f32, thickness: f32) -> Result<ModelPiece, String> {

    let x = [1.0, 0.0, 0.0];
    let mut boxes = vec![
        ([0.0, 0.004, 0.02], [x, [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.075, 0.004, 0.055]),
        ([0.0, 0.015, -0.030], [x, [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.075, 0.007, 0.004]),
    ];

    let from = [0.0, 0.008, 0.07];
    let tablet_back = turn_about_x([0.0, height * ARM_UP, thickness / 2.0], LEAN_BACK);
    let to = [0.0, tablet_back[1] + STAND_LIFT, tablet_back[2] + STAND_SEAT];
    let along = [0, 1, 2].map(|k| to[k] - from[k]);
    let length = (0..3).map(|k| along[k] * along[k]).sum::<f32>().sqrt();
    let along = along.map(|v| v / length);
    boxes.push(([0, 1, 2].map(|k| (from[k] + to[k]) / 2.0), [x, along, cross_product(x, along)], [0.02, length / 2.0, 0.004]));
    build_box_piece(body, &boxes, |v| turn_about_upright(v, turn))
}

/// 生成懸掛夾具部件：頂邊夾板、前後唇、底座與上伸臂，
/// 材質與顏色取自機身背面。
fn build_mount_piece(body: &ModelPiece, front: f32, back: f32, level: f32) -> Result<ModelPiece, String> {
    let span = span_box;
    let top = -HANG_DROP;
    let (inside_front, inside_back) = (front - CLAMP_GAP, back + CLAMP_GAP);
    let (outside_front, outside_back) = (inside_front - CLAMP_WALL, inside_back + CLAMP_WALL);
    let plate_top = top + CLAMP_GAP + CLAMP_WALL;
    let x = CLAMP_WIDTH / 2.0;
    let middle = (outside_front + outside_back) / 2.0;
    let boxes = [

        span([-x, top + CLAMP_GAP, outside_front], [x, plate_top, outside_back]),
        span([-x, top - CLAMP_FRONT, outside_front], [x, top + CLAMP_GAP, inside_front]),
        span([-x, top - CLAMP_BACK, inside_back], [x, top + CLAMP_GAP, outside_back]),

        span(
            [-FOOT_WIDTH / 2.0, plate_top, middle - ARM_DEPTH / 2.0],
            [FOOT_WIDTH / 2.0, plate_top + FOOT_HEIGHT, middle + ARM_DEPTH / 2.0],
        ),
        span(
            [-ARM_WIDTH / 2.0, plate_top + FOOT_HEIGHT, middle - ARM_DEPTH / 2.0],
            [ARM_WIDTH / 2.0, BAR_UP, middle + ARM_DEPTH / 2.0],
        ),
    ];
    build_box_piece(body, &boxes, |v| suspended_turn(v, level))
}

/// 把一組盒體生成為模型部件，角點與法線經指定轉向，
/// 三角形繞向與來源模型一致。
fn build_box_piece(body: &ModelPiece, boxes: &[BoxSpec], turn: impl Fn([f32; 3]) -> [f32; 3]) -> Result<ModelPiece, String> {
    let source = load_source_piece(BODY)?;
    let back = back_look(&source)?;

    let counter_clockwise = source_winding(&source)?;

    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for &(centre, axes, half) in boxes {
        for (k, sign) in [0, 1, 2].into_iter().flat_map(|k| [(k, 1.0f32), (k, -1.0)]) {
            let n = axes[k].map(|v| v * sign);

            let (a, b, ha, hb) = if sign > 0.0 {
                (axes[(k + 1) % 3], axes[(k + 2) % 3], half[(k + 1) % 3], half[(k + 2) % 3])
            } else {
                (axes[(k + 2) % 3], axes[(k + 1) % 3], half[(k + 2) % 3], half[(k + 1) % 3])
            };
            let first = (vertices.len() / 36) as u16;
            for (sa, sb) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let p: [f32; 3] = [0, 1, 2].map(|i| centre[i] + n[i] * half[k] + a[i] * ha * sa + b[i] * hb * sb);
                for value in turn(p).into_iter().chain(turn(n)) {
                    vertices.extend(value.to_le_bytes());
                }
                vertices.extend(back);
            }
            let order: [u16; 6] = if counter_clockwise { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
            for corner in order {
                indices.extend((first + corner).to_le_bytes());
            }
        }
    }
    let mut record = body.header_record.clone();
    write_u32_at(&mut record, PIECE_INDICES * 4, (indices.len() / 2) as u32);
    write_u32_at(&mut record, PIECE_VERTICES * 4, (vertices.len() / 36) as u32);
    write_u32_at(&mut record, PIECE_MATERIAL * 4, 0);
    Ok(ModelPiece { header_record: record, vertex_bytes: vertices, index_bytes: indices })
}

/// 找出機身背面最常見的顏色與紋理座標，
/// 供支架與夾具沿用。
fn back_look<'a>(source: &'a ModelPiece) -> Result<&'a [u8], String> {
    let mut looks: BTreeMap<&[u8], usize> = BTreeMap::new();
    for vertex in source.vertex_bytes.chunks_exact(36).filter(|vertex| read_f32_at(vertex, 20).is_ok_and(|z| z > 0.9)) {
        *looks.entry(&vertex[24..36]).or_default() += 1;
    }
    looks.into_iter().max_by_key(|(_, count)| *count).map(|(look, _)| look).ok_or_else(|| "the tablet has no back".to_owned())
}

/// 判斷來源模型三角形相對法線的繞向。
fn source_winding(source: &ModelPiece) -> Result<bool, String> {
    let index = |i: usize| u16::from_le_bytes([source.index_bytes[i * 2], source.index_bytes[i * 2 + 1]]) as usize * 36;
    let corner = |i: usize| -> Result<[f32; 3], String> {
        let at = index(i);
        Ok([
            read_f32_at(&source.vertex_bytes, at)?,
            read_f32_at(&source.vertex_bytes, at + 4)?,
            read_f32_at(&source.vertex_bytes, at + 8)?,
        ])
    };
    let (a, b, c) = (corner(0)?, corner(1)?, corner(2)?);
    let facing = cross_product([0, 1, 2].map(|k| b[k] - a[k]), [0, 1, 2].map(|k| c[k] - a[k]));
    let normal = [
        read_f32_at(&source.vertex_bytes, index(0) + 12)?,
        read_f32_at(&source.vertex_bytes, index(0) + 16)?,
        read_f32_at(&source.vertex_bytes, index(0) + 20)?,
    ];
    Ok((0..3).map(|k| facing[k] * normal[k]).sum::<f32>() > 0.0)
}

// ===== 模型組裝 =====

/// 模型部件：記錄、頂點位元組與索引位元組。
struct ModelPiece {
    header_record: Vec<u8>,
    vertex_bytes: Vec<u8>,
    index_bytes: Vec<u8>,
}

/// 以字序讀取小端 u32，超出範圍時回報錯誤。
fn read_u32_word(data: &[u8], index: usize) -> Result<u32, String> {
    data.get(index * 4..index * 4 + 4)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
        .ok_or_else(|| format!("no word {index}"))
}

/// 以位元組位置讀取小端 f32，超出範圍時回報錯誤。
fn read_f32_at(data: &[u8], at: usize) -> Result<f32, String> {
    data.get(at..at + 4)
        .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
        .ok_or_else(|| format!("no float at {at}"))
}

/// 以位元組位置寫入小端 u32。
fn write_u32_at(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// 以位元組位置寫入小端 f32。
fn write_f32_at(data: &mut [u8], at: usize, value: f32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// 載入來源模型的指定部件，並驗證其頂點排列與預期一致。
fn load_source_piece(index: usize) -> Result<ModelPiece, String> {
    let table = read_u32_word(SOURCE_PMG, PIECES_AT)? as usize;
    let record = SOURCE_PMG.get(table + index * PIECE_SIZE..table + (index + 1) * PIECE_SIZE).ok_or("no piece")?;
    let field = |field: usize| read_u32_word(record, field).map(|value| value as usize);
    let (count, stride, positions) = (field(PIECE_VERTICES)?, field(PIECE_STRIDE)?, field(PIECE_POSITIONS)?);

    let interleaved = (field(PIECE_NORMALS)?, field(PIECE_COLOURS)?, field(PIECE_UVS)?)
        == (positions + 12, positions + 24, positions + 28)
        && stride == 36
        && (20..24).all(|field| read_u32_word(record, field) == Ok(u32::MAX));
    if !interleaved {
        return Err(format!("piece {index} isn't laid out as read"));
    }
    let vertices = SOURCE_PMG.get(positions..positions + count * stride).ok_or("vertices past the end")?;
    let at = field(PIECE_INDEX_AT)?;
    let indices = SOURCE_PMG.get(at..at + field(PIECE_INDICES)? * 2).ok_or("indices past the end")?;
    Ok(ModelPiece { header_record: record.to_vec(), vertex_bytes: vertices.to_vec(), index_bytes: indices.to_vec() })
}

/// 讀取部件記錄中的邊界盒最小與最大角點。
fn piece_bounds_box(piece: &ModelPiece) -> Result<([f32; 3], [f32; 3]), String> {
    let at = |i: usize| read_f32_at(&piece.header_record, (PIECE_BOUNDS + 4 + i) * 4);
    Ok(([at(0)?, at(1)?, at(2)?], [at(3)?, at(4)?, at(5)?]))
}

/// 依部件目前頂點重算邊界盒與包圍球並寫回記錄。
fn refresh_piece_bounds(piece: &mut ModelPiece) -> Result<(), String> {
    let (mut least, mut most) = ([f32::MAX; 3], [f32::MIN; 3]);
    for vertex in piece.vertex_bytes.chunks_exact(36) {
        for axis in 0..3 {
            let value = read_f32_at(vertex, axis * 4)?;
            least[axis] = least[axis].min(value);
            most[axis] = most[axis].max(value);
        }
    }
    write_bounds(&mut piece.header_record, PIECE_BOUNDS, least, most);
    Ok(())
}

/// 把邊界盒與其包圍球寫入指定位置，
/// 中心與半徑的運算次序固定。
fn write_bounds(target: &mut [u8], base_word: usize, least: [f32; 3], most: [f32; 3]) {
    let centre = [0, 1, 2].map(|axis| (least[axis] + most[axis]) / 2.0);
    let radius = (0..3).map(|axis| (most[axis] - centre[axis]).powi(2)).sum::<f32>().sqrt();
    for (i, value) in centre.into_iter().chain([radius]).chain(least).chain(most).enumerate() {
        write_f32_at(target, (base_word + i) * 4, value);
    }
}

/// 組裝平板模型：搬移機身與玻璃至原點、轉向、
/// 重設玻璃紋理座標，加入支架或夾具後重算全部邊界。
fn build_tablet_model(texture_height: u32, origin: Placement) -> Result<Vec<u8>, String> {
    let counts = (read_u32_word(SOURCE_PMG, 0)?, read_u32_word(SOURCE_PMG, PIECES)?, read_u32_word(SOURCE_PMG, PARTS)?);
    let empty = (3..8).all(|index| read_u32_word(SOURCE_PMG, index) == Ok(0)) && read_u32_word(SOURCE_PMG, STRINGS_AT + 1)? == 0;
    if counts != (PMG_MAGIC, 2, 1) || !empty || read_u32_word(SOURCE_PMG, PARTS_AT)? as usize != HEADER_SIZE {
        return Err("the tablet's model isn't laid out as read".into());
    }
    let mut pieces = vec![load_source_piece(BODY)?, load_source_piece(SCREEN)?];
    let (low, high) = piece_bounds_box(&pieces[0])?;
    let height = match origin {
        Placement::Standing(_) => low[1],
        Placement::Suspended(_) => high[1] + HANG_DROP,
    };
    let centre = [(low[0] + high[0]) / 2.0, height, (low[2] + high[2]) / 2.0];

    let mut back = low[2];
    for vertex in pieces[0].vertex_bytes.chunks_exact(36) {
        let z = read_f32_at(vertex, 8)?;
        if z < low[2] + CAMERA_FROM {
            back = back.max(z);
        }
    }

    let place = |p: [f32; 3], direction: bool| match origin {
        Placement::Standing(turn) => {
            let p = turn_about_x(p, LEAN_BACK);
            let p = if direction { p } else { [p[0], p[1] + STAND_LIFT, p[2] + STAND_SEAT] };
            turn_about_upright(p, turn)
        }
        Placement::Suspended(level) => suspended_turn(p, level),
    };

    let frame_bottom = SCREEN_HEIGHT as f32 / texture_height as f32;
    let (glass_low, glass_high) = piece_bounds_box(&pieces[1])?;

    let across =
        |position: [f32; 3], axis: usize| (glass_high[axis] - position[axis]) / (glass_high[axis] - glass_low[axis]);
    for (index, piece) in pieces.iter_mut().enumerate() {
        for vertex in piece.vertex_bytes.chunks_exact_mut(36) {
            let position = [read_f32_at(vertex, 0)?, read_f32_at(vertex, 4)?, read_f32_at(vertex, 8)?];
            let normal = [read_f32_at(vertex, 12)?, read_f32_at(vertex, 16)?, read_f32_at(vertex, 20)?];
            let moved = place([0, 1, 2].map(|axis| position[axis] - centre[axis]), false);
            let turned = place(normal, true);
            for axis in 0..3 {
                write_f32_at(vertex, axis * 4, moved[axis]);
                write_f32_at(vertex, 12 + axis * 4, turned[axis]);
            }
            if index == 1 {

                write_f32_at(vertex, 28, across(position, 0));
                write_f32_at(vertex, 32, across(position, 1) * frame_bottom);
            }
        }
        write_u32_at(&mut piece.header_record, PIECE_MATERIAL * 4, index as u32);
    }
    let added = match origin {
        Placement::Standing(turn) => build_stand_piece(&pieces[0], turn, high[1] - low[1], high[2] - low[2])?,
        Placement::Suspended(level) => build_mount_piece(&pieces[0], low[2] - centre[2], back - centre[2], level)?,
    };
    pieces.push(added);
    for piece in &mut pieces {
        refresh_piece_bounds(piece)?;
    }

    let table = HEADER_SIZE + PART_SIZE;
    let vertices_at = table + pieces.len() * PIECE_SIZE;
    let vertices_size: usize = pieces.iter().map(|piece| piece.vertex_bytes.len()).sum();
    let indices_at = vertices_at + vertices_size;
    let indices_size: usize = pieces.iter().map(|piece| piece.index_bytes.len()).sum();
    let mut out = SOURCE_PMG[..table].to_vec();
    write_u32_at(&mut out, PIECES * 4, pieces.len() as u32);
    write_u32_at(&mut out, HEADER_SIZE + 8, pieces.len() as u32);
    for index in [LOCATORS_AT, PIECES_AT] {
        write_u32_at(&mut out, index * 4, table as u32);
    }
    for (index, value) in [
        (STRINGS_AT, vertices_at),
        (VERTICES_AT, vertices_at),
        (VERTICES_AT + 1, vertices_size),
        (INDICES_AT, indices_at),
        (INDICES_AT + 1, indices_size),
    ] {
        write_u32_at(&mut out, index * 4, value as u32);
    }

    let (mut least, mut most) = ([f32::MAX; 3], [f32::MIN; 3]);
    for piece in &pieces {
        let (low, high) = piece_bounds_box(piece)?;
        for axis in 0..3 {
            least[axis] = least[axis].min(low[axis]);
            most[axis] = most[axis].max(high[axis]);
        }
    }
    write_bounds(&mut out, BOUNDS, least, most);
    let (mut vertex_at, mut index_at) = (vertices_at, indices_at);
    for piece in &mut pieces {
        for (field, offset) in [(PIECE_POSITIONS, 0), (PIECE_NORMALS, 12), (PIECE_COLOURS, 24), (PIECE_UVS, 28)] {
            write_u32_at(&mut piece.header_record, field * 4, (vertex_at + offset) as u32);
        }
        write_u32_at(&mut piece.header_record, PIECE_INDEX_AT * 4, index_at as u32);
        vertex_at += piece.vertex_bytes.len();
        index_at += piece.index_bytes.len();
        out.extend(&piece.header_record);
    }
    for piece in &pieces {
        out.extend(&piece.vertex_bytes);
    }
    for piece in &pieces {
        out.extend(&piece.index_bytes);
    }
    Ok(out)
}

/// 產生模型描述檔：沿用範本版式，
/// 外觀與變體設為預設並指向機身、螢幕兩種材質。
fn build_descriptor() -> Result<Vec<u8>, String> {

    let header: Vec<u32> = (0..16).map(|index| read_u32_word(SOURCE_PMD, index)).collect::<Result<_, _>>()?;
    if header[..8] != [4, 4, 1, 0, 1, 1, 1, 4] || header[14] != 0x6c {
        return Err("the tablet's descriptor isn't laid out as read".into());
    }
    let default = string_to_token("default").ok_or("no token")?;
    let materials = [format!("/{DIR}/body.mat"), format!("/{DIR}/screen.mat")];
    let strings_at = 0x6c + 4 * materials.len();
    let mut out = SOURCE_PMD[..0x6c].to_vec();
    for at in [header[9] as usize, header[10] as usize] {
        out[at..at + 8].copy_from_slice(&default.to_le_bytes());
    }
    let mut strings = Vec::new();
    for material in &materials {
        out.extend(((strings_at + strings.len()) as u32).to_le_bytes());
        strings.extend(material.as_bytes());
        strings.push(0);
    }
    write_u32_at(&mut out, 4, materials.len() as u32);
    write_u32_at(&mut out, 8 * 4, strings.len() as u32);
    write_u32_at(&mut out, 15 * 4, strings_at as u32);
    out.extend(strings);
    Ok(out)
}

/// 把商店圖示轉為畫面紋理格式的 DDS，
/// 像素通道順序與畫面紋理一致。
fn build_shop_icon() -> Result<Vec<u8>, String> {
    let mut reader =
        png::Decoder::new(std::io::Cursor::new(ICON_PNG)).read_info().map_err(|error| error.to_string())?;
    let mut pixels = vec![0; reader.output_buffer_size().ok_or("no size")?];
    let info = reader.next_frame(&mut pixels).map_err(|error| error.to_string())?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err("the icon isn't 8-bit RGBA".into());
    }
    let mut bgra = pixels[..info.buffer_size()].to_vec();
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok(crate::game_mod::screen_dds(info.width, info.height, &bgra))
}

// ===== 測試 =====

#[cfg(test)]
mod tests {
    use super::*;
    use westplay_mapdata::buildings;
    use westplay_mapdata::files::Mount;

    const HEIGHT: u32 = SCREEN_HEIGHT + 7;

    fn fixture_tablet_height() -> f32 {
        let (low, high) = piece_bounds_box(&load_source_piece(BODY).unwrap()).unwrap();
        high[1] - low[1]
    }

    fn fixture_triangle_count(index: usize) -> usize {
        read_u32_word(&load_source_piece(index).unwrap().header_record, PIECE_INDICES).unwrap() as usize / 3
    }

    fn fixture_model_extent(pmg: &[u8]) -> ([f32; 3], [f32; 3]) {
        let triangles = buildings::model_triangles(pmg).unwrap();
        triangles.iter().flatten().fold(([f32::MAX; 3], [f32::MIN; 3]), |(mut l, mut m), p| {
            for axis in 0..3 {
                l[axis] = l[axis].min(p[axis]);
                m[axis] = m[axis].max(p[axis]);
            }
            (l, m)
        })
    }

    #[test]
    fn the_hanging_tablet_hangs_on_its_bar() {
        let pmg = build_tablet_model(HEIGHT, Placement::Suspended(0.0)).unwrap();
        let (least, most) = fixture_model_extent(&pmg);

        assert!((fixture_tablet_height() - 0.1793).abs() < 0.001, "{}", fixture_tablet_height());
        let bottom = least[1] + HANG_DROP + fixture_tablet_height();
        assert!((most[1] - BAR_UP).abs() < 1e-4 && bottom.abs() < 0.002, "{least:?} {most:?}");
        assert!((least[0] + most[0]).abs() < 1e-3);

        assert_eq!(read_u32_word(&pmg, PIECES).unwrap(), 3);
        let at = read_u32_word(&pmg, PIECES_AT).unwrap() as usize + PIECE_SIZE;
        let normals = read_u32_word(&pmg[at..], PIECE_NORMALS).unwrap() as usize;
        let normal = [0, 1, 2].map(|k| read_f32_at(&pmg, normals + k * 4).unwrap());
        assert!((normal[0].atan2(-normal[2]).to_degrees() - TOWARD_DRIVER).abs() < 3.0, "{normal:?}");
    }

    #[test]
    fn the_hanging_tablet_is_held_by_its_clamp() {

        let pmg = build_tablet_model(HEIGHT, Placement::Suspended(0.0)).unwrap();
        let points = |piece: usize| -> Vec<[f32; 3]> {
            let at = read_u32_word(&pmg, PIECES_AT).unwrap() as usize + piece * PIECE_SIZE;
            let (positions, count) = (
                read_u32_word(&pmg[at..], PIECE_POSITIONS).unwrap() as usize,
                read_u32_word(&pmg[at..], PIECE_VERTICES).unwrap() as usize,
            );
            (0..count)
                .map(|v| [0, 1, 2].map(|k| read_f32_at(&pmg, positions + v * 36 + k * 4).unwrap()))
                .map(|p| turn_about_upright(p, -TOWARD_DRIVER))
                .collect()
        };
        let (tablet, mount) = (points(BODY), points(2));
        let low = tablet.iter().fold([f32::MAX; 3], |l, p| [0, 1, 2].map(|k| l[k].min(p[k])));
        let high = tablet.iter().fold([f32::MIN; 3], |m, p| [0, 1, 2].map(|k| m[k].max(p[k])));

        assert!((high[1] + HANG_DROP).abs() < 1e-5, "{high:?}");
        let front = low[2];
        let back = tablet.iter().filter(|p| p[2] < front + CAMERA_FROM).map(|p| p[2]).fold(f32::MIN, f32::max);
        let inside =
            |p: &[f32; 3]| p[1] < high[1] && p[2] > front && p[2] < back && p[0].abs() < (high[0] - low[0]) / 2.0;
        assert!(!mount.iter().any(inside), "a part of the mount inside the tablet");
        let over_front = mount.iter().filter(|p| p[2] < front).map(|p| p[1]).fold(f32::MAX, f32::min);
        let down_back = mount.iter().filter(|p| p[2] > back).map(|p| p[1]).fold(f32::MAX, f32::min);
        assert!((over_front - (high[1] - CLAMP_FRONT)).abs() < 1e-5, "{over_front}");
        assert!((down_back - (high[1] - CLAMP_BACK)).abs() < 1e-5, "{down_back}");

        let (_, glass_high) = piece_bounds_box(&load_source_piece(SCREEN).unwrap()).unwrap();
        let (_, body_high) = piece_bounds_box(&load_source_piece(BODY).unwrap()).unwrap();
        assert!(CLAMP_FRONT < body_high[1] - glass_high[1], "the lip reaches the screen");

        let top = mount.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
        assert!((top - BAR_UP).abs() < 1e-5);
    }

    fn fixture_locator_turn([w, x, y, z]: [f32; 4], v: [f32; 3]) -> [f32; 3] {
        let u = [x, y, z];
        let t = cross_product(u, v).map(|c| 2.0 * c);
        let c = cross_product(u, t);
        [0, 1, 2].map(|i| v[i] + w * t[i] + c[i])
    }

    #[test]
    fn the_hanging_tablet_hangs_level_under_a_pitched_hanging_point() {

        let in_cab = |rotation: [f32; 4], level: f32| -> Vec<[f32; 3]> {
            let pmg = build_tablet_model(HEIGHT, Placement::Suspended(level)).unwrap();
            let pmg = &pmg;
            (0..3)
                .flat_map(|index| {
                    let at = read_u32_word(pmg, PIECES_AT).unwrap() as usize + index * PIECE_SIZE;
                    let (positions, count) = (
                        read_u32_word(&pmg[at..], PIECE_POSITIONS).unwrap() as usize,
                        read_u32_word(&pmg[at..], PIECE_VERTICES).unwrap() as usize,
                    );
                    (0..count)
                        .map(move |v| [0, 1, 2].map(|k| read_f32_at(pmg, positions + v * 36 + k * 4).unwrap()))
                        .collect::<Vec<_>>()
                })
                .map(|p| fixture_locator_turn(rotation, p))
                .collect()
        };
        let upright = in_cab([0.0, 0.0, 1.0, 0.0], 0.0);

        for (rotation, pitch) in [
            ([4.32e-7, 3.02e-8, -0.997_564_1, 0.069_756_43], 8.0),
            ([1.82e-18, 6.12e-17, 0.999_558_1, 0.029_725_03], -3.4),
            ([2.50e-18, 6.12e-17, 0.999_167_9, 0.040_785_76], -4.7),
        ] {
            let level = locator_pitch_degrees(rotation);
            assert!((level - pitch).abs() < 0.05, "{level}");
            let hung = in_cab(rotation, level);
            assert_eq!(hung.len(), upright.len());
            for (p, q) in hung.iter().zip(&upright) {
                assert!((0..3).all(|k| (p[k] - q[k]).abs() < 0.001), "{pitch}: {p:?} against {q:?}");
            }

            let tipped = in_cab(rotation, 0.0);
            assert!(tipped.iter().zip(&upright).any(|(p, q)| (0..3).any(|k| (p[k] - q[k]).abs() > 0.01)), "{pitch}");
        }
    }

    #[test]
    fn on_a_sets_toy_spot_the_tablet_faces_as_the_spot_does() {

        let pmg = build_tablet_model(HEIGHT, Placement::Standing(TOWARD_DRIVER)).unwrap();
        assert_eq!(read_u32_word(&pmg, PIECES).unwrap(), 3);
        let at = read_u32_word(&pmg, PIECES_AT).unwrap() as usize + PIECE_SIZE;
        let normals = read_u32_word(&pmg[at..], PIECE_NORMALS).unwrap() as usize;
        let normal = [0, 1, 2].map(|k| read_f32_at(&pmg, normals + k * 4).unwrap());
        let turned = normal[0].atan2(-normal[2]).to_degrees();
        assert!(normal[2] < -0.5 && (turned - TOWARD_DRIVER).abs() < 3.0 && normal[1] > 0.2, "{normal:?}");
    }

    #[test]
    fn the_tablet_stands_on_its_stand_its_screen_showing_the_frame() {
        let pmg = build_tablet_model(HEIGHT, Placement::Standing(ON_A_SET)).unwrap();
        assert_eq!(read_u32_word(&pmg, PIECES).unwrap(), 3);

        assert_eq!(buildings::model_triangles(&pmg).unwrap().len(), fixture_triangle_count(BODY) + fixture_triangle_count(SCREEN) + 3 * 12);
        let (least, most) = fixture_model_extent(&pmg);

        let top = STAND_LIFT + fixture_tablet_height() * LEAN_BACK.to_radians().cos();
        assert!(least[1].abs() < 1e-4 && (most[1] - top).abs() < 0.003, "{least:?} {most:?}");
        let bounds = buildings::model_box(&pmg).unwrap();
        assert!((bounds.min[1] - least[1]).abs() < 1e-4 && (bounds.max[0] - most[0]).abs() < 1e-4);

        let screen = &load_source_piece(SCREEN).unwrap();
        let at = read_u32_word(&pmg, PIECES_AT).unwrap() as usize + PIECE_SIZE;
        assert_eq!(read_u32_word(&pmg[at..], PIECE_MATERIAL).unwrap(), 1);
        let uvs = read_u32_word(&pmg[at..], PIECE_UVS).unwrap() as usize;
        let count = read_u32_word(&pmg[at..], PIECE_VERTICES).unwrap() as usize;
        assert_eq!(count as u32, read_u32_word(&screen.header_record, PIECE_VERTICES).unwrap());
        let glass: Vec<([f32; 3], f32, f32)> = (0..count)
            .map(|v| {
                let position = read_u32_word(&pmg[at..], PIECE_POSITIONS).unwrap() as usize + v * 36;
                let point = [0, 1, 2].map(|k| read_f32_at(&pmg, position + k * 4).unwrap());
                (point, read_f32_at(&pmg, uvs + v * 36).unwrap(), read_f32_at(&pmg, uvs + v * 36 + 4).unwrap())
            })
            .collect();
        let bottom = 720.0 / 727.0;
        let (us, vs): (Vec<f32>, Vec<f32>) = glass.iter().map(|&(_, u, v)| (u, v)).unzip();
        let extremes = |values: &[f32]| values.iter().fold((f32::MAX, f32::MIN), |(l, m), &v| (l.min(v), m.max(v)));
        assert_eq!(extremes(&us), (0.0, 1.0));
        assert!(extremes(&vs).0 == 0.0 && (extremes(&vs).1 - bottom).abs() < 1e-6, "{:?}", extremes(&vs));

        let leftmost = glass.iter().min_by(|a, b| a.0[0].total_cmp(&b.0[0])).unwrap();
        let highest = glass.iter().max_by(|a, b| a.0[1].total_cmp(&b.0[1])).unwrap();
        assert!(leftmost.1 < 0.01 && highest.2 < 0.01, "{leftmost:?} {highest:?}");

        let normals = read_u32_word(&pmg[at..], PIECE_NORMALS).unwrap() as usize;
        let normal = [0, 1, 2].map(|k| read_f32_at(&pmg, normals + k * 4).unwrap());
        let turned = (-normal[0]).atan2(normal[2]).to_degrees();
        assert!(normal[2] > 0.5 && (turned - TOWARD_DRIVER).abs() < 3.0 && normal[1] > 0.2, "{normal:?}");

        let winding = |piece: usize| -> Vec<bool> {
            let record = read_u32_word(&pmg, PIECES_AT).unwrap() as usize + piece * PIECE_SIZE;
            let (positions, indices) = (
                read_u32_word(&pmg[record..], PIECE_POSITIONS).unwrap() as usize,
                read_u32_word(&pmg[record..], PIECE_INDEX_AT).unwrap() as usize,
            );
            let point = |i: usize, offset: usize| {
                let vertex = u16::from_le_bytes([pmg[indices + i * 2], pmg[indices + i * 2 + 1]]) as usize;
                [0, 1, 2].map(|k| read_f32_at(&pmg, positions + vertex * 36 + offset + k * 4).unwrap())
            };
            (0..word(&pmg[record..], PIECE_INDICES).unwrap() as usize / 3)
                .map(|t| {
                    let (a, b, c) = (point(t * 3, 0), point(t * 3 + 1, 0), point(t * 3 + 2, 0));
                    let facing = cross_product([0, 1, 2].map(|k| b[k] - a[k]), [0, 1, 2].map(|k| c[k] - a[k]));
                    let n = point(t * 3, 12);
                    (0..3).map(|k| facing[k] * n[k]).sum::<f32>() > 0.0
                })
                .collect()
        };
        let tablet = winding(0)[0];
        assert!(winding(2).iter().all(|&ccw| ccw == tablet));

        let width = 1280.0 / westplay_shared::page_height(westplay_shared::tablet_layout()) as f32;
        let (low, high) = piece_bounds_box(screen).unwrap();
        assert!(((high[0] - low[0]) / (high[1] - low[1]) - width).abs() < 0.01);
    }

    #[test]
    fn its_descriptor_names_its_two_materials_as_a_toys_look() {
        let pmd = build_descriptor().unwrap();
        assert_eq!(read_u32_word(&pmd, 1).unwrap(), 2);
        let default = string_to_token("default").unwrap().to_le_bytes();
        assert_eq!(&pmd[0x40..0x48], default);
        assert_eq!(&pmd[0x48..0x50], default);
        let material = |index: usize| {
            let at = read_u32_word(&pmd, 0x6c / 4 + index).unwrap() as usize;
            let end = pmd[at..].iter().position(|&b| b == 0).unwrap();
            String::from_utf8(pmd[at..at + end].to_vec()).unwrap()
        };
        assert_eq!(material(0), "/vehicle/truck/upgrade/westplay_tablet/body.mat");
        assert_eq!(material(1), "/vehicle/truck/upgrade/westplay_tablet/screen.mat");
        assert_eq!(pmd.len(), 0x6c + 8 + read_u32_word(&pmd, 8).unwrap() as usize);
    }

    #[test]
    fn every_truck_gets_one_at_its_hanging_items_and_one_as_its_own_dashboard_set() {
        let root = std::env::temp_dir().join(format!("westplay-tablet-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for slot in [
            "daf.xf/accessory/toyhang",
            "daf.xf/accessory/set_dashbrd",
            "mercedes.actros2014/accessory/toyhang",
            "scania.s_2016/accessory/set_glass",
            "odd.truck/accessory/toystand",

            "setradt531/accessory/toyhang",
            "setradt531/accessory/set_dashbrd",
        ] {
            std::fs::create_dir_all(root.join("def/vehicle/truck").join(slot)).unwrap();
        }
        let game = GameFiles::new(vec![Mount::Folder(root.clone())]);
        let spots = trucks(&game).unwrap();
        assert_eq!(
            spots,
            [
                Spot::new("daf.xf", Slot::Hanging),
                Spot::new("daf.xf", Slot::DashboardSet),
                Spot::new("mercedes.actros2014", Slot::Hanging),
                Spot::new("setradt531", Slot::Hanging),
                Spot::new("setradt531", Slot::DashboardSet)
            ]
        );
        let pitches = BTreeMap::from([("daf.xf".to_owned(), -5.0)]);
        let files = files(&spots, &pitches, "/material/ui/westplay/screen_tablet.tobj", HEIGHT).unwrap();
        let defs: Vec<&str> =
            files.iter().map(|(path, _)| path.as_str()).filter(|path| path.starts_with("def/")).collect();
        assert_eq!(
            defs,
            [
                "def/vehicle/addon_hookup_storage.westplay.sii",
                "def/vehicle/truck/daf.xf/accessory/toyhang/westplay_tablet.sii",
                "def/vehicle/truck/daf.xf/accessory/set_dashbrd/westplay_tablet.sii",
                "def/vehicle/truck/mercedes.actros2014/accessory/toyhang/westplay_tablet.sii",
                "def/vehicle/truck/setradt531/accessory/toyhang/westplay_tablet.sii",
                "def/vehicle/truck/setradt531/accessory/set_dashbrd/westplay_tablet.sii"
            ]
        );
        let text =
            |name: &str| String::from_utf8(files.iter().find(|(path, _)| path.contains(name)).unwrap().1.clone());

        let hanging = text("daf.xf/accessory/toyhang").unwrap();
        assert!(hanging.contains("accessory_addon_data : wp_tablet.daf.xf.toyhang"));
        assert!(
            hanging.contains("interior_model: \"/vehicle/truck/upgrade/westplay_tablet/westplay_tablet_hang_m50.pmd\"")
        );
        let set = text("daf.xf/accessory/set_dashbrd").unwrap();
        assert!(set.contains("accessory_addon_data : wp_tablet.daf.xf.set_dashbrd"));
        assert!(set.contains("interior_model: \"/vehicle/truck/upgrade/westplay_tablet/westplay_tablet.pmd\""));
        for def in [&hanging, &set] {
            assert!(!def.contains("exterior_model") && !def.contains("accessory_addon_int_data"), "{def}");
        }

        let hookup = text("addon_hookup_storage.westplay.sii").unwrap();
        assert!(hookup.contains("accessory_hookup_int_data : wp_tablet.addon_hookup"));
        assert!(hookup.contains("suitable_for[]: \"set_dashbrd\""));
        assert!(hookup.contains("model: \"/vehicle/truck/upgrade/westplay_tablet/westplay_tablet_slot.pmd\""));

        for (path, text) in files.iter().filter(|(path, _)| path.starts_with("def/")) {
            let text = String::from_utf8_lossy(text);
            let unit = text.lines().find_map(|line| line.split_once(" : ").map(|(_, unit)| unit)).unwrap();
            assert!(unit.split('.').all(|part| string_to_token(part).is_some()), "{path}: {unit}");
        }

        for model in ["westplay_tablet", "westplay_tablet_slot", "westplay_tablet_hang", "westplay_tablet_hang_m50"] {
            for kind in ["pmg", "pmd"] {
                let path = format!("vehicle/truck/upgrade/westplay_tablet/{model}.{kind}");
                assert!(files.iter().any(|(file, _)| *file == path), "{path}");
            }
        }
        let screen = files.iter().find(|(path, _)| path.ends_with("screen.mat")).unwrap();
        assert!(String::from_utf8_lossy(&screen.1).contains("source : \"/material/ui/westplay/screen_tablet.tobj\""));

        let lit = String::from_utf8_lossy(&screen.1);
        assert!(lit.contains("luminance_output : 1500.000000") && lit.contains("luminance_night : 10.000000"), "{lit}");

        let icon =
            &files.iter().find(|(path, _)| path.ends_with("westplay_tablet.dds") && path.contains("ui")).unwrap().1;
        assert_eq!((read_u32_word(icon, 3).unwrap(), read_u32_word(icon, 4).unwrap()), (256, 256));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_mods_trucks_with_hanging_items_get_it_too_and_a_built_mod_says_which_it_has() {
        let root = std::env::temp_dir().join(format!("westplay-tablet-mods-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = |name: &str, slots: &[&str]| {
            for slot in slots {
                std::fs::create_dir_all(root.join(name).join("def/vehicle/truck").join(slot)).unwrap();
            }
            root.join(name)
        };

        let game = folder("game", &["daf.xf/accessory/toyhang"]);
        let jasper = folder("jasper", &["jasper.daf_2021/accessory/toyhang", "daf.xf/accessory/toyhang"]);
        let without = folder("without", &["odd.truck/accessory/toystand", "Not A Truck/accessory/toyhang"]);
        let archive = root.join("actros.scs");
        let def = ("def/vehicle/truck/hw.actros_l/accessory/toyhang/cup.sii".to_owned(), b"SiiNunit\n{\n}\n".to_vec());
        std::fs::write(&archive, crate::game_mod::zip(&[def])).unwrap();

        let veiled = |bytes: &[u8]| -> String { bytes.iter().map(|byte| (byte ^ 0x5a) as char).collect() };
        let (word, author) = (
            veiled(&[0x32, 0x2c, 0x2e]),
            veiled(&[
                0x12, 0x3f, 0x3b, 0x2c, 0x23, 0x7a, 0x0c, 0x3f, 0x32, 0x33, 0x39, 0x36, 0x3f, 0x29, 0x7a, 0x0e, 0x2f,
                0x28, 0x31, 0x3f, 0x23,
            ]),
        );
        let (first, second) =
            (veiled(&[0x2e, 0x28, 0x2c, 0x3d, 0x35, 0x6b, 0x6c, 0x34]), veiled(&[0x2e, 0x28, 0x29, 0x37, 0x35]));
        let pack = folder(
            &format!("ets-2-{word}-paket"),
            &[&format!("{first}/accessory/toyhang"), &format!("{second}/accessory/seat")],
        );
        let authored = folder("coach", &["man.coach/accessory/toyhang"]);
        std::fs::write(
            authored.join("manifest.sii"),
            format!("SiiNunit\n{{\nmod_package : .package_name\n{{\n\tauthor: \"{author}\"\n}}\n}}\n"),
        )
        .unwrap();

        let renamed = folder("pack_2", &["new.coach/accessory/toyhang"]);
        let text = format!("SiiNunit\n{{\nmod_package : .package_name\n{{\n\tauthor: \"{author}\"\n}}\n}}\n");
        let mut scrambled = b"3nK\x01\x00\x33".to_vec();
        scrambled.extend(text.bytes().enumerate().map(|(place, byte)| {
            let x = 0x33u8.wrapping_add(place as u8);
            byte ^ ((((x << 2) ^ !x) << 3) ^ x)
        }));
        std::fs::write(renamed.join("manifest.sii"), scrambled).unwrap();
        let copier = folder("toys", &[&format!("{first}/accessory/toyhang"), &format!("{second}/accessory/toyhang")]);
        let mods = [jasper, without, archive, root.join("gone.scs"), pack, authored, renamed, copier];
        let (mod_trucks, marks) = mod_trucks_and_marks(&mods);

        for id in [first.as_str(), second.as_str(), "man.coach", "new.coach"] {
            assert!(westplay_shared::vehicle_marked(id, &marks), "{id}");
        }
        assert!(APART_VEHICLES.iter().all(|mark| marks.contains(mark)));

        assert!(!westplay_shared::vehicle_marked(&veiled(&[0x2e, 0x6b, 0x6c, 0x29, 0x32, 0x3e]), &marks));
        assert!(!westplay_shared::vehicle_marked("vehicle.daf.xf", &marks));

        for id in [
            "vehicle.scania.touring_23",
            "man.lions_24",
            "vehicle.volvo.9700_23",
            "vehicle.scania.s_2016",
            "vehicle.man.tgx_2020",
            "vehicle.volvo.fh_2021",
        ] {
            assert!(!westplay_shared::vehicle_marked(id, &marks), "{id}");
        }
        let hanging = |trucks: &[&str]| trucks.iter().map(|truck| Spot::new(truck, Slot::Hanging)).collect::<Vec<_>>();
        assert_eq!(mod_trucks, hanging(&["daf.xf", "hw.actros_l", "jasper.daf_2021"]));

        let given =
            files(&hanging(&[&first, &second, "daf.xf", "setradt531"]), &BTreeMap::new(), "/s.tobj", HEIGHT).unwrap();
        let written: Vec<&String> =
            given.iter().map(|(path, _)| path).filter(|path| path.starts_with("def/vehicle/truck/")).collect();
        assert_eq!(
            written,
            [
                "def/vehicle/truck/daf.xf/accessory/toyhang/westplay_tablet.sii",
                "def/vehicle/truck/setradt531/accessory/toyhang/westplay_tablet.sii"
            ]
        );

        let files = GameFiles::new(vec![Mount::Folder(game)]);
        let (bytes, built) = crate::game_mod::build(&files, &mod_trucks, &crate::cab_mark::Marks::default()).unwrap();
        assert!(built.patched.contains(&westplay_shared::TABLET));
        let built_at = root.join("westplay.scs");
        std::fs::write(&built_at, bytes).unwrap();
        assert_eq!(trucks_in_mod(&built_at), hanging(&["daf.xf", "hw.actros_l", "jasper.daf_2021"]));
        assert!(trucks_in_mod(&root.join("none.scs")).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn boundary_slot_spot_and_model_names() {
        assert_eq!(Slot::Hanging.folder(), "toyhang");
        assert_eq!(Slot::DashboardSet.folder(), "set_dashbrd");
        assert!(Spot::new("daf.xf", Slot::Hanging) < Spot::new("daf.xf", Slot::DashboardSet));
        assert_eq!(suspended_model_name(0), "westplay_tablet_hang");
        assert_eq!(suspended_model_name(80), "westplay_tablet_hang_p80");
        assert_eq!(suspended_model_name(-34), "westplay_tablet_hang_m34");
        assert_eq!(pitch_tenths(8.04), 80);
        assert_eq!(pitch_tenths(-3.44), -34);
        assert_eq!(pitch_tenths(0.0), 0);
        assert_eq!(
            accessory_definition_path(&Spot::new("daf.xf", Slot::Hanging)),
            "def/vehicle/truck/daf.xf/accessory/toyhang/westplay_tablet.sii"
        );
    }

    #[test]
    fn boundary_geometry_primitives() {
        assert_eq!(locator_pitch_degrees([1.0, 0.0, 0.0, 0.0]), 0.0);
        assert_eq!(turn_about_x([1.0, 2.0, 3.0], 0.0), [1.0, 2.0, 3.0]);
        assert_eq!(turn_about_upright([1.0, 2.0, 3.0], 0.0), [1.0, 2.0, 3.0]);
        let turned = turn_about_upright([0.0, 0.0, -1.0], 90.0);
        assert!((turned[0] - 1.0).abs() < 1e-6 && turned[1] == 0.0 && turned[2].abs() < 1e-6, "{turned:?}");
        assert_eq!(cross_product([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]);
        let (centre, _axes, half) = span_box([0.0, 0.0, 0.0], [2.0, 4.0, 6.0]);
        assert_eq!(centre, [1.0, 2.0, 3.0]);
        assert_eq!(half, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn boundary_binary_read_write_and_bounds() {
        let mut data = vec![0u8; 8];
        write_u32_at(&mut data, 4, 0x1122_3344);
        assert_eq!(read_u32_word(&data, 1), Ok(0x1122_3344));
        assert_eq!(read_u32_word(&data, 2), Err("no word 2".into()));
        assert_eq!(read_f32_at(&data, 5), Err("no float at 5".into()));
        write_f32_at(&mut data, 0, 1.5);
        assert_eq!(read_f32_at(&data, 0), Ok(1.5));
        let mut target = vec![0u8; (BOUNDS + 10) * 4];
        write_bounds(&mut target, BOUNDS, [0.0, 0.0, 0.0], [2.0, 2.0, 2.0]);
        assert_eq!(read_f32_at(&target, BOUNDS * 4), Ok(1.0));
        let radius = read_f32_at(&target, (BOUNDS + 3) * 4).unwrap();
        assert!((radius - 3.0f32.sqrt()).abs() < 1e-6, "{radius}");
    }

    #[test]
    fn boundary_empty_inputs_and_apart_marks() {
        assert_eq!(
            files(&[], &BTreeMap::new(), "/s.tobj", HEIGHT),
            Err("no truck with hanging items or dashboard sets".into())
        );
        assert!(mod_trucks(&[]).is_empty());
        let (spots, marks) = mod_trucks_and_marks(&[]);
        assert!(spots.is_empty());
        let mut expected = APART_VEHICLES.to_vec();
        expected.sort_unstable();
        assert_eq!(marks, expected);
        assert_eq!(collect_apart_marks(&BTreeSet::new()), expected);
        assert!(!vehicle_is_set_apart("daf.xf"));
        let words = hashed_words("Hello, HELLO world!");
        assert_eq!(words.len(), 2);
        assert!(words.contains(&city_hash64(b"hello")));
    }
}
