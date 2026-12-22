//! 遊戲模組組裝：以玩家本機遊戲內的畫面腳本為素材，逐個版面補上
//! YestPlay 的畫面圖層、紋理與材質，再打包成插件掛載的 `.scs` 檔。
//!
//! 每種版面的紋理高度以版面序號區分，插件憑尺寸辨認畫面種類；紋理
//! 起始為全透明，未填入畫面時遊戲原有畫面會透出。遊戲未安裝的
//! DLC 版面直接略過，不寫入半成品。
//!
//! 產物寫入 YestPlay 自家資料夾，由插件以最高優先掛入遊戲，不進
//! 遊戲的 mod 資料夾與 Mod Manager；駕駛室標記與停車鏡頭標記亦
//! 隨此模組一併交付。打包格式為一般 zip，副檔名沿用 `.scs`。

// ===== 匯入 =====

use std::io::Write;
use std::path::{Path, PathBuf};

use yestplay_mapdata::archive::Archive;
use yestplay_mapdata::files::{GameFiles, Mount};
use yestplay_shared::{
    CAB_MARK_HEIGHT, CAB_MARK_WIDTH, PARKING_MARK_HEIGHT, PARKING_MARK_WIDTH, SCREEN_HEIGHT, SCREEN_WIDTH,
    ScreenLayout, TABLET, screen_layouts,
};

use crate::cab_mark;
use crate::game::Kind;

// ===== 公開型別 =====

/// 顯示器實際露出的畫面範圍，以群組寬高比例表示（左、右、上、下）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShownPart {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
}

/// 一次組裝的結果：已補圖層的版面、遊戲缺少的版面、
/// 清晰尺寸未套用的原因，以及駕駛室標記的腳本數。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Built {
    pub patched: Vec<&'static str>,
    pub missing: Vec<&'static str>,
    pub not_sharp: Option<String>,
    pub cab_marks: usize,
}

/// 模組組裝失敗的原因：讀不到遊戲檔案，或腳本版面與預期不符。
#[derive(Debug)]
pub enum BuildError {
    /// 讀取遊戲檔案失敗，內含原始錯誤文字。
    Read(String),
    /// 腳本版面與預期不符，標明腳本與問題。
    Script { script: &'static str, problem: String },
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(error) => write!(f, "{error}"),
            Self::Script { script, problem } => write!(f, "{script}: {problem}"),
        }
    }
}

impl std::error::Error for BuildError {}

// ===== 常數與規格表 =====

/// 模組內畫面材質與紋理在遊戲檔案系統中的目錄。
const SCREEN_DIR: &str = "material/ui/yestplay";

/// YestPlay 畫面的繪製層級，壓在遊戲元素之上、停車鏡頭之下。
const SCREEN_LAYER: u32 = 100;

/// GPS 腳本中「畫面開啟」群組的 id。
const SCREEN_ON_GROUP: &str = "100";

/// GPS 腳本中停車鏡頭群組的 id。
const PARKING_CAMERA_GROUP: &str = "910";

/// 停車鏡頭群組內的標記紋理名，隨鏡頭顯示而繪製。
const PARKING_MARK: &str = "parking_mark";

/// 自家專屬畫面的規格：共用同一腳本的大小螢幕，
/// 以複製腳本與內裝定義的方式拆開，整組成功才寫入。
struct DedicatedScreenSpec {
    layout_id: &'static str,
    source_script: &'static str,
    screens_file: &'static str,
    dedicated_screens_file: &'static str,
    interior_dirs: &'static [&'static str],
    name_marker: &'static str,
}

/// 專屬畫面規格表。
const OWN_SCREENS: &[DedicatedScreenSpec] = &[DedicatedScreenSpec {
    layout_id: "scania-2025-advanced",
    source_script: "ui/dashboard/scania_2025_gps.sii",
    screens_file: "computers_2025.sui",
    dedicated_screens_file: "yestplay_computers_2025_advanced.sui",
    interior_dirs: &["def/vehicle/truck/scania.s_2016/interior", "def/vehicle/truck/scania.r_2016/interior"],
    name_marker: "smartdash_advanced",
}];

/// 各版面顯示器露出的範圍，依版面 id 查表。
const SHOWN_PARTS: &[(&str, ShownPart)] = &[
    ("generic", ShownPart { left: 0.005, right: 0.995, top: 0.122, bottom: 0.735 }),
    ("daf-2021", ShownPart { left: 0.0025, right: 0.9975, top: 0.0, bottom: 1.0 }),
    ("iveco-sway", ShownPart { left: 0.0025, right: 0.9975, top: 0.0, bottom: 1.0 }),
    ("renault-t-2024", ShownPart { left: 0.005, right: 0.995, top: 0.005, bottom: 0.995 }),
    ("volvo-fh", ShownPart { left: 0.0054, right: 0.9946, top: 0.0055, bottom: 0.9945 }),
];

/// 裸視窗畫面的規格：腳本沒有「畫面開啟」群組，
/// 圖層直接貼在視窗被玻璃露出的範圍上。
struct BareWindowSpec {
    layout_id: &'static str,
    shown_part: ShownPart,
}

/// 裸視窗畫面規格表。
const WINDOW_SCREENS: &[BareWindowSpec] =
    &[BareWindowSpec { layout_id: "ob-gps", shown_part: ShownPart { left: 0.0, right: 1.0, top: 0.0, bottom: 1.0 } }];

/// 需要提高 GPS 繪製尺寸的內裝目錄。
const SHARP_INTERIORS: &[&str] =
    &["def/vehicle/truck/scania.s_2016/interior", "def/vehicle/truck/scania.r_2016/interior"];

/// 內裝檔名含此字串者已有專屬畫面，不調整尺寸。
const SHARP_SKIP: &str = "smartdash";

/// 自行宣告 GPS 尺寸、需改為清晰尺寸的 screens 檔。
const SHARP_SCREENS: &[&str] = &["def/vehicle/truck/scania.s_2024e/interior/computers.sui"];

/// 清晰尺寸的宣告行。
const SHARP_SIZE: &str = "gps_drawable_size: (1024, 1024)";

/// 客車 DLC 的 screens 檔與其 GPS 腳本配對表。
const BUS_SCREENS: &[(&str, &str)] = &[
    ("def/vehicle/bus/scania.touring_23/interior/computers.sui", "ui/dashboard/scania_touring_23_gps.sii"),
    ("def/vehicle/bus/man.lions_24/interior/computers.sui", "ui/dashboard/man_lions_24_gps.sii"),
];

/// 客車畫面改用的繪製尺寸宣告行。
const BUS_SIZE: &str = "gps_drawable_size: (1024, 512)";

/// 遊戲原廠 GPS 畫面腳本路徑。
const STOCK_GPS: &str = "ui/gps.sii";

/// 標記佔所在區塊的比例分母：每邊取六十四分之一，至少一單位。
const MARK_SHARE: f64 = 64.0;

// ===== 公開入口 =====

/// 指定遊戲種類的模組檔名，寫入 YestPlay 自家資料夾。
pub fn file_name(kind: Kind) -> &'static str {
    yestplay_shared::mod_file(kind.sdk_id())
}

/// 由已掛載的遊戲檔案組裝完整模組，回傳 `.scs` 位元組與組裝結果。
/// 平板位置與駕駛室標記由呼叫端提供；任一版面缺腳本只略過該版面。
pub fn build(
    game: &GameFiles,
    mod_trucks: &[crate::tablet::Spot],
    cab_marks: &cab_mark::Marks,
) -> Result<(Vec<u8>, Built), BuildError> {
    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("manifest.sii".into(), mod_manifest_text().into_bytes()),
        ("description.txt".into(), b"YestPlay screens. Requires the YestPlay app and plugin.\n".to_vec()),
    ];
    let mut built = Built::default();
    for (index, layout) in screen_layouts().iter().enumerate() {
        let texture = texture_name(layout);
        let rows = ScreenLayout::texture_height(index);
        files.push((format!("{SCREEN_DIR}/{texture}.mat"), material(&texture).into_bytes()));
        files.push((format!("{SCREEN_DIR}/{texture}.tobj"), tobj(&format!("/{SCREEN_DIR}/{texture}.dds"))));
        files.push((format!("{SCREEN_DIR}/{texture}.dds"), blank_screen_dds(SCREEN_WIDTH, rows)));

        if layout.id == TABLET {
            let screen = format!("/{SCREEN_DIR}/{texture}.tobj");
            let trucks = crate::tablet::trucks(game).map(|own| {
                let all: std::collections::BTreeSet<crate::tablet::Spot> =
                    own.into_iter().chain(mod_trucks.iter().cloned()).collect();
                all.into_iter().collect::<Vec<_>>()
            });

            let made = trucks.and_then(|trucks| {
                let pitches = crate::tablet::hanging_pitches(game, &trucks);
                crate::tablet::files(&trucks, &pitches, &screen, ScreenLayout::texture_height(index))
            });
            match made {
                Ok(tablet) => {
                    files.extend(tablet);
                    built.patched.push(layout.id);
                }
                Err(_) => built.missing.push(layout.id),
            }
            continue;
        }

        if let Some(own) = OWN_SCREENS.iter().find(|own| own.layout_id == layout.id) {
            match layout.gps_scripts {
                [script] => match collect_dedicated_screen_files(game, own, script, &texture, rows) {
                    Ok(own_files) => {
                        files.extend(own_files);
                        built.patched.push(layout.id);
                    }
                    Err(_) => built.missing.push(layout.id),
                },
                _ => built.missing.push(layout.id),
            }
            continue;
        }

        let scripts = collect_layout_scripts(game, index)?;
        if scripts.is_empty() {
            built.missing.push(layout.id);
        } else {
            files.extend(scripts);
            built.patched.push(layout.id);
        }
    }

    let mark = cab_mark::TEXTURE;
    files.push((format!("{SCREEN_DIR}/{mark}.mat"), material(mark).into_bytes()));
    files.push((format!("{SCREEN_DIR}/{mark}.tobj"), tobj(&format!("/{SCREEN_DIR}/{mark}.dds"))));
    files.push((format!("{SCREEN_DIR}/{mark}.dds"), blank_screen_dds(CAB_MARK_WIDTH, CAB_MARK_HEIGHT)));

    let parking = PARKING_MARK;
    files.push((format!("{SCREEN_DIR}/{parking}.mat"), material(parking).into_bytes()));
    files.push((format!("{SCREEN_DIR}/{parking}.tobj"), tobj(&format!("/{SCREEN_DIR}/{parking}.dds"))));
    files.push((format!("{SCREEN_DIR}/{parking}.dds"), blank_screen_dds(PARKING_MARK_WIDTH, PARKING_MARK_HEIGHT)));
    files.push((cab_mark::LIST.to_owned(), cab_marks.list().into_bytes()));
    files.extend(cab_marks.scripts.iter().cloned());
    built.cab_marks = cab_marks.scripts.len();

    match collect_sharp_interior_files(game) {
        Ok(sharp) => files.extend(sharp),
        Err(why) => built.not_sharp = Some(why),
    }
    for path in SHARP_SCREENS {
        match sharp_stock_screens_file(game, path) {
            Ok(Some(sharp)) => files.push(((*path).to_owned(), sharp)),
            Ok(None) => {}
            Err(why) => {
                built.not_sharp.get_or_insert(why);
            }
        }
    }

    let (sized, why) = collect_coach_screens_files(game, &built.patched);
    files.extend(sized);
    if let Some(why) = why {
        built.not_sharp.get_or_insert(why);
    }
    // 寫入 zip 前依路徑排序，產物順序固定。
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((zip(&files), built))
}

/// 檢查已組裝模組內的遊戲畫面腳本，是否仍與目前遊戲檔案
/// 重新改寫的結果一致；DLC 新增或遊戲更新後會回傳否。
pub fn game_screens_current(game: &GameFiles, built: &Path) -> bool {
    let Ok(archive) = Archive::open(built) else { return false };
    let ours = GameFiles::new(vec![Mount::Archive(archive)]);
    let same = |path: &str, bytes: Option<&Vec<u8>>| ours.read(path).ok().flatten().as_ref() == bytes;
    let mut patched = Vec::new();
    for index in (0..screen_layouts().len()).filter(|&index| is_game_drawn_layout(index)) {
        let layout = &screen_layouts()[index];
        let Ok(files) = collect_layout_scripts(game, index) else { return false };
        let made = |script: &str| files.iter().find(|(path, _)| path == script).map(|(_, bytes)| bytes);
        if !layout.gps_scripts.iter().all(|&script| same(script, made(script))) {
            return false;
        }
        if !files.is_empty() {
            patched.push(layout.id);
        }
    }
    let (sized, _) = collect_coach_screens_files(game, &patched);
    BUS_SCREENS.iter().all(|&(path, _)| same(path, sized.iter().find(|(at, _)| at == path).map(|(_, bytes)| bytes)))
}

/// 把模組寫入指定資料夾：先寫暫存檔再改名覆蓋，
/// 避免插件讀到寫一半的檔案；錯誤訊息標明失敗步驟與路徑。
pub fn install(bytes: &[u8], mod_dir: &Path, kind: Kind) -> std::io::Result<PathBuf> {
    let step = |what: &str, path: &Path| {
        let what = format!("{what} {}", path.display());
        move |error: std::io::Error| std::io::Error::new(error.kind(), format!("{what}: {error}"))
    };
    std::fs::create_dir_all(mod_dir).map_err(step("making the folder", mod_dir))?;
    let path = mod_dir.join(file_name(kind));
    let partial = mod_dir.join(format!("{}.partial", file_name(kind)));
    std::fs::write(&partial, bytes).map_err(step("writing", &partial))?;
    // 暫存檔完整寫好後才改名覆蓋，插件不會讀到半成品。
    std::fs::rename(&partial, &path).map_err(step("moving it over", &path))?;
    // 舊版清理：改名前的模組檔留著會與新模組同時載入，順手移除。 rename-legacy
    for legacy in ["westplay.scs", "westplay_ats.scs"] { // rename-legacy
        let _ = std::fs::remove_file(mod_dir.join(legacy)); // rename-legacy
    }
    Ok(path)
}

/// 版面的畫面紋理名，連字號改為底線。
pub fn texture_name(layout: &ScreenLayout) -> String {
    format!("screen_{}", layout.id.replace('-', "_"))
}

/// 在 GPS 腳本「畫面開啟」群組的最上層加入 YestPlay 畫面圖層。
/// 圖層只覆蓋顯示器露出的範圍，紋理多出的列落在範圍下方。
pub fn patch_gps_script(text: &str, texture: &str, shown: Option<&ShownPart>, rows: u32) -> Result<String, String> {
    let lifted = raise_parking_camera_layers(text)?;
    let text = lifted.as_str();
    let newline = newline_of(text);
    let lines: Vec<&str> = text.split(newline).collect();
    let scanned_blocks = scan_ui_blocks(&lines);
    let group = scanned_blocks
        .iter()
        .find(|block| block.class_name == "ui::group" && block_field(&lines, block, "id") == Some(SCREEN_ON_GROUP))
        .ok_or("no group with id 100")?;
    let count: usize =
        block_field(&lines, group, "my_children").unwrap_or("0").parse().map_err(|_| "my_children isn't a count")?;
    let coord = |name| block_field(&lines, group, name).ok_or_else(|| format!("the group has no {name}"));
    let number = |text: &str| text.parse::<f64>().map_err(|_| format!("the group's coordinate {text}"));
    let (l, r, t, b) =
        (number(coord("coords_l")?)?, number(coord("coords_r")?)?, number(coord("coords_t")?)?, number(coord("coords_b")?)?);
    let whole = ShownPart { left: 0.0, right: 1.0, top: 0.0, bottom: 1.0 };
    let part = shown.unwrap_or(&whole);

    let (top, bottom) = (t - (t - b) * part.top, t - (t - b) * part.bottom);
    let bottom = top - (top - bottom) * f64::from(rows) / f64::from(SCREEN_HEIGHT);
    let at = |value: f64| format!("{}", value.round() as i64);
    let (left, right, top, bottom) = (at(l + (r - l) * part.left), at(l + (r - l) * part.right), at(top), at(bottom));
    let element = "_nameless.yestplay.screen";

    let body = child_list_body(&lines, group, count, element);
    let screen = [
        String::new(),
        format!("ui::text : {element} {{"),
        format!(" text: \"<img src=/{SCREEN_DIR}/{texture}.mat xscale=stretch yscale=stretch>\""),
        format!(" coords_l: {left}"),
        format!(" coords_r: {right}"),
        format!(" coords_t: {top}"),
        format!(" coords_b: {bottom}"),
        " area_l: 1".into(),
        " area_r: 0".into(),
        " area_t: 0".into(),
        " area_b: 1".into(),
        " id: 0".into(),
        format!(" layer: {SCREEN_LAYER}"),
        " tab: -1".into(),
        " pointer: -1".into(),
        format!(" my_parent: {}", group.unit_name),
        "}".into(),
    ];
    let patched = splice_with_image(&lines, &scanned_blocks, group, body, screen.into(), newline)?;

    match find_parking_camera(&lines, &scanned_blocks) {
        Some(camera) => append_image_to_block(&patched, camera.unit_name, "_nameless.yestplay.parking", PARKING_MARK, corner_mark_rect),
        None => Ok(patched),
    }
}

/// 在儀表腳本的視窗與全幅顯示群組角落加入駕駛室標記。
/// 已有標記的腳本會被拒絕，避免重複加入。
pub fn patch_dashboard_script(text: &str, texture: &str) -> Result<String, String> {
    if text.contains("_nameless.yestplay.cab") {
        return Err("has the mark already".into());
    }
    let mut patched = append_image_to_window(text, "_nameless.yestplay.cab", texture, corner_mark_rect)?;
    for (index, group) in full_cover_groups(text)?.into_iter().enumerate() {
        patched = append_image_to_block(&patched, &group, &format!("_nameless.yestplay.cab{index}"), texture, corner_mark_rect)?;
    }
    Ok(patched)
}

/// 在裸視窗腳本上加入 YestPlay 畫面圖層，
/// 邊界向外取整並多留一單位，避免露出底層畫面。
pub fn patch_window_script(text: &str, texture: &str, shown: &ShownPart, rows: u32) -> Result<String, String> {
    if text.contains("_nameless.yestplay.screen") {
        return Err("has the screen already".into());
    }

    append_image_to_window(text, "_nameless.yestplay.screen", texture, |[l, r, t, b]| {
        let outward = |inside: f64, outside: f64, value: f64| {
            if outside >= inside { value.ceil() + 1.0 } else { value.floor() - 1.0 }
        };
        let (left, right) = (l + (r - l) * shown.left, l + (r - l) * shown.right);
        let (top, bottom) = (t - (t - b) * shown.top, t - (t - b) * shown.bottom);

        let bottom = top - (top - bottom) * f64::from(rows) / f64::from(SCREEN_HEIGHT);
        [
            outward(right, left, left),
            outward(left, right, right),
            outward(bottom, top, top),
            outward(top, bottom, bottom),
        ]
    })
}

// ===== 清單、材質與紋理 =====

/// 模組清單文字；在車隊中標示為可選，
/// 有無此模組的玩家仍可互相加入。
fn mod_manifest_text() -> String {
    format!(
        "SiiNunit\n{{\nmod_package : .package_name\n{{\n\tpackage_version: \"{}\"\n\tdisplay_name: \"YestPlay\"\n\tauthor: \"YUX2004\"\n\tcategory[]: \"ui\"\n\tdescription_file: \"description.txt\"\n\tmp_mod_optional: true\n}}\n}}\n",
        env!("CARGO_PKG_VERSION")
    )
}

/// 產生引用同目錄紋理物件的 UI 材質文字。
pub(crate) fn material(texture: &str) -> String {
    format!(
        "effect : \"ui.rfx\" {{\n\ttexture : \"texture\" {{\n\t\tsource : \"{texture}.tobj\"\n\t\tu_address : clamp\n\t\tv_address : clamp\n\t\tmip_filter : none\n\t}}\n}}\n"
    )
}

/// 產生指向指定 DDS 路徑的紋理物件位元組。
pub(crate) fn tobj(dds_path: &str) -> Vec<u8> {
    const HEADER: [u8; 40] = [
        0x01, 0x0a, 0xb1, 0x70, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x01, 0, 0, 0, 0x02, 0, 0x01, 0x01,
        0x02, 0, 0x02, 0x02, 0, 0, 0, 0, 0, 0x01, 0, 0,
    ];
    let mut bytes = HEADER.to_vec();
    bytes.extend((dds_path.len() as u32).to_le_bytes());
    bytes.extend(0u32.to_le_bytes());
    bytes.extend(dds_path.as_bytes());
    bytes
}

/// 產生全透明的畫面紋理。
fn blank_screen_dds(width: u32, height: u32) -> Vec<u8> {
    screen_dds(width, height, &vec![0; (width * height * 4) as usize])
}

/// 把 BGRA 像素包成 DX10 DDS 紋理，格式與插件填入的畫面一致。
pub(crate) fn screen_dds(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let mut header = [0u8; 148];
    header[0..4].copy_from_slice(b"DDS ");
    for (at, value) in [(4, 124u32), (8, 0x1007), (12, height), (16, width), (76, 32), (80, 0x4), (108, 0x1000)] {
        header[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    header[84..88].copy_from_slice(b"DX10");
    for (at, value) in [(128, 91u32), (132, 3), (136, 0), (140, 1), (144, 0)] {
        header[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    let mut bytes = header.to_vec();
    bytes.extend(pixels);
    bytes
}

/// 把檔案清單壓成遊戲可讀的 zip 位元組，順序照傳入清單。
pub(crate) fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let (mut data, mut directory) = (Vec::new(), Vec::new());
    for (path, contents) in files {
        let (packed, crc_sum) = deflate_entry(contents);
        let local = data.len() as u32;

        let common = |out: &mut Vec<u8>| {
            out.extend(20u16.to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(8u16.to_le_bytes());
            out.extend([0u8; 4]);
            out.extend(crc_sum.to_le_bytes());
            out.extend((packed.len() as u32).to_le_bytes());
            out.extend((contents.len() as u32).to_le_bytes());
            out.extend((path.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes());
        };
        data.extend(b"PK\x03\x04");
        common(&mut data);
        data.extend(path.as_bytes());
        data.extend(&packed);
        directory.extend(b"PK\x01\x02");
        directory.extend(20u16.to_le_bytes());
        common(&mut directory);

        directory.extend([0u8; 10]);
        directory.extend(local.to_le_bytes());
        directory.extend(path.as_bytes());
    }
    let offset = data.len() as u32;
    let size = directory.len() as u32;
    data.extend(directory);
    data.extend(b"PK\x05\x06");
    data.extend([0u8; 4]);
    data.extend((files.len() as u16).to_le_bytes());
    data.extend((files.len() as u16).to_le_bytes());
    data.extend(size.to_le_bytes());
    data.extend(offset.to_le_bytes());
    data.extend(0u16.to_le_bytes());
    data
}

/// 壓縮單一檔案內容並計算其 CRC，回傳兩者。
fn deflate_entry(contents: &[u8]) -> (Vec<u8>, u32) {
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(contents).expect("deflating to memory");
    let packed = encoder.finish().expect("deflating to memory");
    let mut crc = flate2::Crc::new();
    crc.update(contents);
    (packed, crc.sum())
}

// ===== 腳本解析與改寫引擎 =====

/// UI 腳本的一個頂層區塊：類別、單位名與起訖行號。
struct UiBlock<'a> {
    class_name: &'a str,
    unit_name: &'a str,
    first_line: usize,
    last_line: usize,
}

/// 掃描腳本行，收集所有頂層區塊。
fn scan_ui_blocks<'a>(lines: &[&'a str]) -> Vec<UiBlock<'a>> {
    let mut scanned_blocks = Vec::new();
    let mut current: Option<(&str, &str, usize)> = None;
    for (index, line) in lines.iter().enumerate() {
        if current.is_none() {
            current = parse_block_header(line).map(|(kind, name)| (kind, name, index));
        } else if line.trim() == "}" {
            let (kind, name, start) = current.take().unwrap();
            scanned_blocks.push(UiBlock { class_name: kind, unit_name: name, first_line: start, last_line: index });
        }
    }
    scanned_blocks
}

/// 解析區塊標題行，格式不符時回傳無。
fn parse_block_header(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_end().strip_suffix('{')?.trim_end();
    let (kind, name) = rest.split_once(" : ")?;
    let kind_ok = kind
        .strip_prefix("ui::")
        .is_some_and(|word| !word.is_empty() && word.chars().all(|c| c.is_alphanumeric() || c == '_'));
    (kind_ok && !name.is_empty() && !name.contains(char::is_whitespace)).then_some((kind, name))
}

/// 讀取區塊內指定欄位的值，找不到時回傳無。
fn block_field<'a>(lines: &[&'a str], block: &UiBlock, name: &str) -> Option<&'a str> {
    lines[block.first_line + 1..block.last_line].iter().find_map(|line| {
        let (key, value) = line.trim().split_once(':').unwrap_or((line.trim(), ""));
        (key == name).then(|| value.trim())
    })
}

/// 偵測腳本使用的換行符，改寫時原樣保留。
fn newline_of(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// 取一行開頭的縮排部分。
fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// 把檔案位元組解碼為 UTF-8 文字，失敗時錯誤訊息含路徑。
fn decode_utf8_text(bytes: Vec<u8>, path: &str) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|_| format!("{path}: not UTF-8 text"))
}

/// 重寫父區塊的子元素清單：計數加一，新元素接在清單末端。
fn child_list_body(lines: &[&str], parent: &UiBlock, count: usize, element: &str) -> Vec<String> {
    let mut body = Vec::new();
    for line in &lines[parent.first_line + 1..parent.last_line] {
        let trimmed = line.trim();
        let rewritten = if trimmed.starts_with("my_children:") {
            format!(" my_children: {}", count + 1)
        } else {
            (*line).to_owned()
        };
        let anchor = if count == 0 {
            trimmed.starts_with("my_children:")
        } else {
            trimmed.starts_with(&format!("my_children[{}]:", count - 1))
        };
        body.push(rewritten);
        if anchor {
            body.push(format!(" my_children[{count}]: {element}"));
        }
    }
    body
}

/// 把改寫後的父區塊與新圖層元素拼回完整腳本。
fn splice_with_image(
    lines: &[&str],
    scanned_blocks: &[UiBlock],
    parent: &UiBlock,
    body: Vec<String>,
    image: Vec<String>,
    newline: &str,
) -> Result<String, String> {
    let last_end = scanned_blocks.last().map(|block| block.last_line).ok_or("no blocks")?;
    let mut patched: Vec<String> = lines[..=parent.first_line].iter().map(|line| (*line).to_owned()).collect();
    patched.extend(body);
    patched.extend(lines[parent.last_line..=last_end].iter().map(|line| (*line).to_owned()));
    patched.extend(image);
    patched.extend(lines[last_end + 1..].iter().map(|line| (*line).to_owned()));
    Ok(patched.join(newline))
}

/// 找出腳本中唯一無父層的區塊，數量不為一時回報錯誤。
fn sole_root_block<'a, 'b>(lines: &[&'a str], scanned_blocks: &'b [UiBlock<'a>]) -> Result<&'b UiBlock<'a>, String> {
    let roots: Vec<&UiBlock> =
        scanned_blocks.iter().filter(|block| block_field(lines, block, "my_parent") == Some("null")).collect();
    let [window] = roots[..] else { return Err(format!("{} blocks without a parent, not one", roots.len())) };
    Ok(window)
}

/// 找出停車鏡頭群組，沒有時回傳無。
fn find_parking_camera<'a, 'b>(lines: &[&'a str], scanned_blocks: &'b [UiBlock<'a>]) -> Option<&'b UiBlock<'a>> {
    scanned_blocks.iter().find(|block| block.class_name == "ui::group" && block_field(lines, block, "id") == Some(PARKING_CAMERA_GROUP))
}

/// 計算標記在區塊左下角的位置，座標方向上下皆可。
fn corner_mark_rect([left, right, top, bottom]: [f64; 4]) -> [f64; 4] {
    let side = |span: f64| (span.abs() / MARK_SHARE).ceil().max(1.0);
    let inward = if top >= bottom { 1.0 } else { -1.0 };
    [left, left + side(right - left), bottom + inward * side(top - bottom), bottom]
}

/// 把停車鏡頭及其子元素整體抬到 YestPlay 畫面之上，
/// 各元素原有相對層級次序不變；無鏡頭的腳本原樣回傳。
fn raise_parking_camera_layers(text: &str) -> Result<String, String> {
    let newline = newline_of(text);
    let lines: Vec<&str> = text.split(newline).collect();
    let scanned_blocks = scan_ui_blocks(&lines);
    let Some(camera) = find_parking_camera(&lines, &scanned_blocks) else {
        return Ok(text.to_owned());
    };

    let mut inside = vec![camera.unit_name];
    loop {
        let before = inside.len();
        for block in &scanned_blocks {
            if !inside.contains(&block.unit_name)
                && block_field(&lines, block, "my_parent").is_some_and(|parent| inside.contains(&parent))
            {
                inside.push(block.unit_name);
            }
        }
        if inside.len() == before {
            break;
        }
    }
    let mut lifted: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
    for block in scanned_blocks.iter().filter(|block| inside.contains(&block.unit_name)) {
        let at = (block.first_line + 1..block.last_line)
            .find(|&index| lines[index].trim().split_once(':').is_some_and(|(key, _)| key == "layer"))
            .ok_or_else(|| format!("the parking camera's {} has no layer", block.unit_name))?;
        let value = lines[at].trim().split_once(':').map_or("", |(_, value)| value.trim());
        let layer: u32 =
            value.parse().map_err(|_| format!("the parking camera's {} has the layer {value}", block.unit_name))?;
        let indent = indent_of(lines[at]);
        lifted[at] = format!("{indent}layer: {}", SCREEN_LAYER + 1 + layer);
    }
    Ok(lifted.join(newline))
}

/// 列出直接位於視窗下、且完全覆蓋視窗的群組名。
fn full_cover_groups(text: &str) -> Result<Vec<String>, String> {
    let newline = newline_of(text);
    let lines: Vec<&str> = text.split(newline).collect();
    let scanned_blocks = scan_ui_blocks(&lines);
    let window = sole_root_block(&lines, &scanned_blocks)?;
    let coords =
        |block: &UiBlock| ["coords_l", "coords_r", "coords_t", "coords_b"].map(|name| block_field(&lines, block, name));
    Ok(scanned_blocks
        .iter()
        .filter(|block| {
            block.class_name == "ui::group"
                && block_field(&lines, block, "my_parent") == Some(window.unit_name)
                && coords(block) == coords(window)
        })
        .map(|block| block.unit_name.to_owned())
        .collect())
}

/// 遊戲缺少裸視窗腳本時，產生一個空白視窗腳本代替。
fn bare_window_script() -> String {
    [
        "SiiNunit",
        "{",
        "ui::window : _nameless.yestplay.window {",
        " window_handler: null",
        " clip_children: true",
        " keep_aspect: none",
        " user_string_data: \"\"",
        " first_direction_focus_id: 0",
        " fitting: false",
        " my_children: 0",
        " coords_l: 0",
        " coords_r: 1000",
        " coords_t: 1000",
        " coords_b: 0",
        " area_l: 0",
        " area_r: 1000",
        " area_t: 1000",
        " area_b: 0",
        " id: 0",
        " layer: 0",
        " tab: -1",
        " pointer: -1",
        " my_parent: null",
        "}",
        "",
        "}",
        "",
    ]
    .join("\n")
}

/// 把圖層元素加為腳本視窗的最後一個子元素。
fn append_image_to_window(
    text: &str,
    element: &str,
    texture: &str,
    place: impl Fn([f64; 4]) -> [f64; 4],
) -> Result<String, String> {
    let newline = newline_of(text);
    let lines: Vec<&str> = text.split(newline).collect();
    let scanned_blocks = scan_ui_blocks(&lines);
    let window = sole_root_block(&lines, &scanned_blocks)?;
    append_image_to_block(text, window.unit_name, element, texture, place)
}

/// 把圖層元素加為指定區塊的最後一個子元素，
/// 位置由呼叫端依區塊座標計算。
fn append_image_to_block(
    text: &str,
    parent: &str,
    element: &str,
    texture: &str,
    place: impl Fn([f64; 4]) -> [f64; 4],
) -> Result<String, String> {
    let newline = newline_of(text);
    let lines: Vec<&str> = text.split(newline).collect();
    let scanned_blocks = scan_ui_blocks(&lines);
    let window = scanned_blocks.iter().find(|block| block.unit_name == parent).ok_or_else(|| format!("no block {parent}"))?;
    let count: usize =
        block_field(&lines, window, "my_children").unwrap_or("0").parse().map_err(|_| "my_children isn't a count")?;
    let coord = |name| -> Result<f64, String> {
        let text = block_field(&lines, window, name).ok_or_else(|| format!("the window has no {name}"))?;
        text.parse().map_err(|_| format!("the window's {name} {text}"))
    };
    let [left, right, top, bottom] =
        place([coord("coords_l")?, coord("coords_r")?, coord("coords_t")?, coord("coords_b")?]);
    let at = |value: f64| format!("{}", value.round() as i64);

    let body = child_list_body(&lines, window, count, element);
    let image = [
        String::new(),
        format!("ui::text : {element} {{"),
        format!(" text: \"<img src=/{SCREEN_DIR}/{texture}.mat xscale=stretch yscale=stretch>\""),
        format!(" coords_l: {}", at(left)),
        format!(" coords_r: {}", at(right)),
        format!(" coords_t: {}", at(top)),
        format!(" coords_b: {}", at(bottom)),
        " area_l: 1".into(),
        " area_r: 0".into(),
        " area_t: 0".into(),
        " area_b: 1".into(),
        " id: 0".into(),
        format!(" layer: {SCREEN_LAYER}"),
        " tab: -1".into(),
        " pointer: -1".into(),
        format!(" my_parent: {}", window.unit_name),
        "}".into(),
    ];
    splice_with_image(&lines, &scanned_blocks, window, body, image.into(), newline)
}

// ===== 版面檔案收集 =====

/// 收集提高 GPS 尺寸後的內裝定義檔；
/// 任一內裝與預期不符時整組放棄，維持遊戲原尺寸。
fn collect_sharp_interior_files(game: &GameFiles) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut files = Vec::new();
    for dir in SHARP_INTERIORS {
        let names = game.list(dir).map_err(|error| error.to_string())?;
        for name in names.iter().filter(|name| name.ends_with(".sii") && !name.contains(SHARP_SKIP)) {
            let path = format!("{dir}/{name}");
            let bytes = game.read(&path).map_err(|error| error.to_string())?.ok_or(format!("no {path}"))?;
            let text = decode_utf8_text(bytes, &path)?;

            let other_screen = text.lines().any(|line| {
                let line = line.trim_start();
                line.starts_with("gps_path") && !line.contains(&format!("\"/{STOCK_GPS}\""))
            });
            if other_screen || text.contains("gps_drawable_size") {
                return Err(format!("{path}: names a GPS screen of its own, or its size"));
            }
            let newline = newline_of(&text);
            let mut lines: Vec<String> = text.split(newline).map(str::to_owned).collect();
            let found: Vec<usize> =
                (0..lines.len()).filter(|&at| lines[at].trim_start().starts_with("dashboard_path")).collect();
            let [at] = found[..] else {
                return Err(format!("{path}: {} dashboard_path lines, not one", found.len()));
            };
            let indent = indent_of(&lines[at]).to_owned();
            lines.insert(at + 1, format!("{indent}{SHARP_SIZE}"));
            files.push((path, lines.join(newline).into_bytes()));
        }
    }
    if files.is_empty() {
        return Err("no 7\" interiors".into());
    }
    Ok(files)
}

/// 把原廠畫面的 screens 檔改為清晰尺寸。
fn sharp_stock_screens_file(game: &GameFiles, path: &str) -> Result<Option<Vec<u8>>, String> {
    resize_screens_file(game, path, STOCK_GPS, SHARP_SIZE)
}

/// 把 screens 檔中唯一 GPS 畫面的尺寸改為指定值；
/// 檔案不存在回傳無，內容與預期不符回報錯誤。
fn resize_screens_file(game: &GameFiles, path: &str, script: &str, size: &str) -> Result<Option<Vec<u8>>, String> {
    let Some(bytes) = game.read(path).map_err(|error| error.to_string())? else { return Ok(None) };
    let text = decode_utf8_text(bytes, &path)?;
    let newline = newline_of(&text);
    let mut lines: Vec<String> = text.split(newline).map(str::to_owned).collect();
    let starting = |name: &str| -> Vec<usize> {
        (0..lines.len()).filter(|&at| lines[at].trim_start().starts_with(name)).collect()
    };
    let (screens, sizes) = (starting("gps_path"), starting("gps_drawable_size"));
    let ([screen], [size_at]) = (&screens[..], &sizes[..]) else {
        return Err(format!(
            "{path}: {} gps_path and {} gps_drawable_size lines, not one each",
            screens.len(),
            sizes.len()
        ));
    };
    if !lines[*screen].contains(&format!("\"/{script}\"")) {
        return Err(format!("{path}: names another GPS screen than {script}"));
    }
    let indent = indent_of(&lines[*size_at]).to_owned();
    lines[*size_at] = format!("{indent}{size}");
    Ok(Some(lines.join(newline).into_bytes()))
}

/// 收集專屬畫面的全部檔案：複製腳本、screens 檔與內裝定義，
/// 整組成功才回傳。
fn collect_dedicated_screen_files(
    game: &GameFiles,
    own: &DedicatedScreenSpec,
    script: &str,
    texture: &str,
    rows: u32,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let read = |path: &str| -> Result<String, String> {
        let bytes = game.read(path).map_err(|error| error.to_string())?.ok_or(format!("no {path}"))?;
        decode_utf8_text(bytes, path)
    };
    let mut files = vec![(script.to_owned(), patch_gps_script(&read(own.source_script)?, texture, None, rows)?.into_bytes())];
    let replace_once = |text: &str, from: &str, to: &str, path: &str| -> Result<String, String> {
        match text.matches(from).count() {
            1 => Ok(text.replacen(from, to, 1)),
            count => Err(format!("{path}: {count} times {from}, not once")),
        }
    };
    let mut interiors = 0;
    for dir in own.interior_dirs {
        let screens_path = format!("{dir}/{}", own.screens_file);
        let screens = replace_once(
            &read(&screens_path)?,
            &format!("\"/{}\"", own.source_script),
            &format!("\"/{script}\""),
            &screens_path,
        )?;
        files.push((format!("{dir}/{}", own.dedicated_screens_file), screens.into_bytes()));
        let names = game.list(dir).map_err(|error| error.to_string())?;
        for name in names.iter().filter(|name| name.contains(own.name_marker) && name.ends_with(".sii")) {
            let path = format!("{dir}/{name}");
            let include = |file: &str| format!("@include \"{file}\"");
            let text = replace_once(&read(&path)?, &include(own.screens_file), &include(own.dedicated_screens_file), &path)?;
            files.push((path, text.into_bytes()));
            interiors += 1;
        }
    }
    if interiors == 0 {
        return Err(format!("no interiors named {}", own.name_marker));
    }
    Ok(files)
}

/// 收集某版面由遊戲繪製的 GPS 腳本並逐一補上圖層；
/// 遊戲缺少的腳本略過，裸視窗版面則以自家視窗代替。
fn collect_layout_scripts(game: &GameFiles, index: usize) -> Result<Vec<(String, Vec<u8>)>, BuildError> {
    let layout = &screen_layouts()[index];
    let (texture, rows) = (texture_name(layout), ScreenLayout::texture_height(index));
    let window = WINDOW_SCREENS.iter().find(|screen| screen.layout_id == layout.id);
    let mut files = Vec::new();
    for &script in layout.gps_scripts {
        let original = game.read(script).map_err(|error| BuildError::Read(error.to_string()))?;
        let text = match (original, window) {
            (Some(original), _) => String::from_utf8(original)
                .map_err(|_| BuildError::Script { script, problem: "not UTF-8 text".into() })?,
            (None, Some(_)) => bare_window_script(),
            (None, None) => continue,
        };
        let shown = SHOWN_PARTS.iter().find(|(id, _)| *id == layout.id).map(|(_, part)| part);
        let patched = match window {
            Some(window) => patch_window_script(&text, &texture, &window.shown_part, rows),
            None => patch_gps_script(&text, &texture, shown, rows),
        }
        .map_err(|problem| BuildError::Script { script, problem })?;
        files.push((script.to_owned(), patched.into_bytes()));
    }
    Ok(files)
}

/// 判斷版面是否由遊戲自行繪製（非平板、非專屬畫面）。
fn is_game_drawn_layout(index: usize) -> bool {
    let id = screen_layouts()[index].id;
    id != TABLET && !OWN_SCREENS.iter().any(|own| own.layout_id == id)
}

/// 收集客車 screens 檔的清晰尺寸版本，
/// 只處理畫面已在模組內的客車，並回報首個失敗原因。
fn collect_coach_screens_files(game: &GameFiles, patched: &[&str]) -> (Vec<(String, Vec<u8>)>, Option<String>) {
    let (mut files, mut why) = (Vec::new(), None);
    for &(path, script) in BUS_SCREENS {
        let ours =
            screen_layouts().iter().any(|layout| layout.gps_scripts.contains(&script) && patched.contains(&layout.id));
        match resize_screens_file(game, path, script, BUS_SIZE) {
            Ok(Some(sized)) if ours => files.push((path.to_owned(), sized)),
            Ok(_) => {}
            Err(problem) => {
                why.get_or_insert(problem);
            }
        }
    }
    (files, why)
}

// ===== 測試 =====

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_the_mod_whole_and_says_which_step_failed_where() {
        let root = std::env::temp_dir().join(format!("yestplay-install-{}", std::process::id()));
        let mod_dir = root.join("Euro Truck Simulator 2").join("mod");
        let path = install(b"mod", &mod_dir, Kind::Ets2).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"mod");
        assert_eq!(path.file_name().unwrap(), "yestplay.scs");
        assert!(!mod_dir.join("yestplay.scs.partial").exists());

        let ats = install(b"ats mod", &mod_dir, Kind::Ats).unwrap();
        assert_eq!(ats.file_name().unwrap(), "yestplay_ats.scs");
        assert_eq!(std::fs::read(&path).unwrap(), b"mod");

        let blocked = root.join("blocked");
        std::fs::write(&blocked, b"").unwrap();
        let error = install(b"mod", &blocked.join("mod"), Kind::Ets2).unwrap_err().to_string();
        assert!(error.starts_with("making the folder ") && error.contains("blocked"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_mod_is_optional_in_convoys() {
        let units = yestplay_mapdata::sii::parse(&mod_manifest_text());
        let package = units.iter().find(|unit| unit.class == "mod_package").expect("a mod_package");
        assert_eq!(package.get("mp_mod_optional"), Some("true"));
    }

    const SCRIPT: &str = "SiiNunit\n{\nui::window : _nameless.1 {\n my_children: 1\n my_children[0]: _nameless.2\n}\n\nui::group : _nameless.2 {\n coords_l: 0\n coords_r: 1279\n coords_t: 719\n coords_b: 0\n id: 100\n my_children: 2\n my_children[0]: _nameless.3\n my_children[1]: _nameless.4\n my_parent: _nameless.1\n}\n\nui::text : _nameless.3 {\n my_parent: _nameless.2\n}\n\nui::text : _nameless.4 {\n my_parent: _nameless.2\n}\n\n}\n";

    #[test]
    fn adds_the_screen_on_top_of_the_screen_on_group() {
        let patched = patch_gps_script(SCRIPT, "screen_generic", None, SCREEN_HEIGHT).unwrap();
        assert!(patched.contains(" my_children: 3\n my_children[0]: _nameless.3\n my_children[1]: _nameless.4\n my_children[2]: _nameless.yestplay.screen\n"));
        assert!(patched.contains("ui::text : _nameless.yestplay.screen {\n text: \"<img src=/material/ui/yestplay/screen_generic.mat xscale=stretch yscale=stretch>\"\n coords_l: 0\n coords_r: 1279\n coords_t: 719\n coords_b: 0\n"));
        assert!(patched.contains(" layer: 100\n tab: -1\n pointer: -1\n my_parent: _nameless.2\n}\n\n}\n"));

        assert!(patched.starts_with("SiiNunit\n{\nui::window : _nameless.1 {\n my_children: 1\n"));
    }

    const CAMERA_SCRIPT: &str = "SiiNunit\n{\nui::window : _nameless.1 {\n my_children: 2\n my_children[0]: _nameless.on\n my_children[1]: _nameless.cam\n layer: 0\n}\n\nui::group : _nameless.on {\n coords_l: 0\n coords_r: 800\n coords_t: 480\n coords_b: 0\n id: 100\n my_children: 1\n my_children[0]: _nameless.map\n layer: 1\n my_parent: _nameless.1\n}\n\nui::text : _nameless.map {\n layer: 2\n my_parent: _nameless.on\n}\n\nui::group : _nameless.cam {\n coords_l: 0\n coords_r: 800\n coords_t: 480\n coords_b: 0\n id: 910\n my_children: 3\n my_children[0]: _nameless.bg\n my_children[1]: _nameless.pic\n my_children[2]: _nameless.marks\n layer: 1\n my_parent: _nameless.1\n}\n\nui::text : _nameless.bg {\n layer: 3\n my_parent: _nameless.cam\n}\n\nui::text : _nameless.pic {\n layer: 4\n my_parent: _nameless.cam\n}\n\nui::group : _nameless.marks {\n my_children: 1\n my_children[0]: _nameless.arrows\n layer: 0\n my_parent: _nameless.cam\n}\n\nui::text : _nameless.arrows {\n layer: 5\n my_parent: _nameless.marks\n}\n\n}\n";

    #[test]
    fn the_parking_camera_is_drawn_over_the_screen_and_the_screen_over_the_rest() {
        let patched = patch_gps_script(CAMERA_SCRIPT, "screen_man_lions_24", None, SCREEN_HEIGHT).unwrap();
        let layer = |name: &str| {
            let block = patched.split(&format!(" : {name} {{")).nth(1).unwrap_or_else(|| panic!("{name}"));
            let line = block.lines().find(|line| line.trim().starts_with("layer:")).unwrap();
            line.trim()["layer:".len()..].trim().parse::<u32>().unwrap()
        };
        let screen = layer("_nameless.yestplay.screen");
        assert_eq!(screen, SCREEN_LAYER);

        assert_eq!((layer("_nameless.on"), layer("_nameless.map"), layer("_nameless.1")), (1, 2, 0));

        let camera =
            ["_nameless.cam", "_nameless.bg", "_nameless.pic", "_nameless.marks", "_nameless.arrows"].map(layer);
        assert!(camera.iter().all(|&layer| layer > screen), "{camera:?}");
        assert!(layer("_nameless.bg") < layer("_nameless.pic") && layer("_nameless.pic") < layer("_nameless.arrows"));

        assert!(patched.contains(" my_children[1]: _nameless.yestplay.screen\n"));

        assert!(patched.contains(" my_children: 4\n my_children[0]: _nameless.bg\n"), "{patched}");
        assert!(patched.contains(" my_children[3]: _nameless.yestplay.parking\n"));
        let mark = patched.split("ui::text : _nameless.yestplay.parking {").nth(1).unwrap();
        assert!(mark.contains("<img src=/material/ui/yestplay/parking_mark.mat"));
        assert!(mark.contains(" my_parent: _nameless.cam\n"));

        let plain = patch_gps_script(SCRIPT, "screen_generic", None, SCREEN_HEIGHT).unwrap();
        assert!(!plain.contains("yestplay.parking"));

        let lifted = raise_parking_camera_layers(CAMERA_SCRIPT).unwrap();
        let changed: Vec<(&str, &str)> =
            CAMERA_SCRIPT.lines().zip(lifted.lines()).filter(|(before, after)| before != after).collect();
        assert_eq!(CAMERA_SCRIPT.lines().count(), lifted.lines().count());
        assert_eq!(changed.len(), 5, "{changed:?}");
        assert!(changed.iter().all(|(before, after)| before.starts_with(" layer:") && after.starts_with(" layer:")));
    }

    #[test]
    fn a_script_without_a_parking_camera_keeps_its_layers() {
        assert_eq!(raise_parking_camera_layers(SCRIPT).unwrap(), SCRIPT);
        let crlf = CAMERA_SCRIPT.replace('\n', "\r\n");
        let lifted = raise_parking_camera_layers(&crlf).unwrap();
        assert!(lifted.contains("ui::text : _nameless.pic {\r\n layer: 105\r\n"), "{lifted}");

        assert!(raise_parking_camera_layers(&CAMERA_SCRIPT.replace(" layer: 4\n", "")).is_err());
        assert!(raise_parking_camera_layers(&CAMERA_SCRIPT.replace(" layer: 4\n", " layer: top\n")).is_err());
    }

    #[test]
    fn puts_the_screen_on_the_part_the_display_shows() {

        let square = SCRIPT.replace("coords_r: 1279", "coords_r: 256").replace("coords_t: 719", "coords_t: 256");
        let shown = SHOWN_PARTS.iter().find(|(id, _)| *id == "generic").map(|(_, part)| part);
        let patched = patch_gps_script(&square, "screen_generic", shown, SCREEN_HEIGHT).unwrap();
        let placed = "screen_generic.mat xscale=stretch yscale=stretch>\"\n coords_l: 1\n coords_r: 255\n coords_t: 225\n coords_b: 68\n";
        assert!(patched.contains(placed), "{patched}");

        assert!(patched.contains(" coords_r: 256\n coords_t: 256\n coords_b: 0\n id: 100\n"));
    }

    #[test]
    fn puts_the_frames_rows_on_the_screen_and_the_textures_extra_rows_below_it() {

        let script = SCRIPT.replace("coords_r: 1279", "coords_r: 1280").replace("coords_t: 719", "coords_t: 720");
        let shown = SHOWN_PARTS.iter().find(|(id, _)| *id == "volvo-fh").map(|(_, part)| part);
        let patched = patch_gps_script(&script, "screen_volvo_fh", shown, 726).unwrap();

        let placed = "coords_l: 7\n coords_r: 1273\n coords_t: 716\n coords_b: -2\n";
        assert!(patched.contains(placed), "{patched}");

        let patched = patch_gps_script(&script, "screen_volvo_fh", shown, SCREEN_HEIGHT).unwrap();
        assert!(patched.contains("coords_l: 7\n coords_r: 1273\n coords_t: 716\n coords_b: 4\n"), "{patched}");
    }

    #[test]
    fn the_s_bevs_screens_file_gets_the_sharp_size() {
        let root = std::env::temp_dir().join(format!("yestplay-sharp-bev-{}", std::process::id()));
        let dir = root.join("def/vehicle/truck/scania.s_2024e/interior");
        std::fs::create_dir_all(&dir).unwrap();
        let files = GameFiles::new(vec![yestplay_mapdata::files::Mount::Folder(root.clone())]);
        let path = SHARP_SCREENS[0];

        assert_eq!(sharp_stock_screens_file(&files, path), Ok(None));

        let stock = "\tdashboard_path: \"/ui/dashboard/scania_s_2024e.sii\"\r\n\r\n\tgps_path: \"/ui/gps.sii\"\r\n\tgps_drawable_size: (256, 256)\r\n";
        std::fs::write(root.join(path), stock).unwrap();
        let sharp = String::from_utf8(sharp_stock_screens_file(&files, path).unwrap().unwrap()).unwrap();
        assert_eq!(sharp, stock.replace("(256, 256)", "(1024, 1024)"));

        std::fs::write(root.join(path), stock.replace("/ui/gps.sii", "/ui/dashboard/other_gps.sii")).unwrap();
        assert!(sharp_stock_screens_file(&files, path).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_coaches_screens_files_draw_their_screens_at_the_volvo_fhs_size() {
        let root = std::env::temp_dir().join(format!("yestplay-sharp-coaches-{}", std::process::id()));
        let files = GameFiles::new(vec![yestplay_mapdata::files::Mount::Folder(root.clone())]);

        let scania = "	gps_path: \"/ui/dashboard/scania_touring_23_gps.sii\"
	gps_drawable_size: (512, 256)
                      	dashboard_path: \"/ui/dashboard/scania_touring_23.sii\"
	dashboard_drawable_size: (512, 512)
";
        let man = "	dashboard_path: \"/ui/dashboard/man_lions_24.sii\"
	dashboard_drawable_size: (1024, 512)
                   	gps_path: \"/ui/dashboard/man_lions_24_gps.sii\"
	gps_drawable_size: (512, 256)
";
        for (&(path, script), text) in BUS_SCREENS.iter().zip([scania, man]) {

            assert_eq!(resize_screens_file(&files, path, script, BUS_SIZE), Ok(None));
            std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            std::fs::write(root.join(path), text).unwrap();

            let sized = resize_screens_file(&files, path, script, BUS_SIZE).unwrap().unwrap();
            let sized = String::from_utf8(sized).unwrap();
            let gps = format!("gps_path: \"/{script}\"");
            assert_eq!(sized, text.replace("gps_drawable_size: (512, 256)", "gps_drawable_size: (1024, 512)"));
            assert!(sized.contains(&gps));

            std::fs::write(root.join(path), text.replace(script, "ui/dashboard/other_gps.sii")).unwrap();
            assert!(resize_screens_file(&files, path, script, BUS_SIZE).is_err());
        }

        for (_, script) in BUS_SCREENS {
            assert!(screen_layouts().iter().any(|layout| layout.gps_scripts.contains(script)), "{script}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_7_inch_interiors_get_a_sharp_screen() {
        let root = make_smart_dash_fixture("sharp", "/ui/dashboard/scania_2025_gps.sii");
        for truck in ["s", "r"] {
            let unit = format!("{truck}_high_black_dark");
            let path = root.join(format!("def/vehicle/truck/scania.{truck}_2016/interior/cab_{unit}.sii"));
            let text = format!(
                "SiiNunit\r\n{{\r\naccessory_interior_data: {unit}\r\n{{\r\n\tdashboard_path: \"/ui/dashboard/scania_2016_std.sii\"\r\n\r\n\tglass_panes[]: x\r\n}}\r\n}}\r\n"
            );
            std::fs::write(path, text).unwrap();

            let exclusive =
                root.join(format!("def/vehicle/truck/scania.{truck}_2016/interior/cab_{truck}_high_v8.sii"));
            let text = "SiiNunit\r\n{\r\naccessory_interior_data: v8\r\n{\r\n\tdashboard_path: \"/ui/dashboard/scania_2016_exc.sii\"\r\n\tgps_path: \"/ui/gps.sii\"\r\n}\r\n}\r\n";
            std::fs::write(exclusive, text).unwrap();
        }
        let files = GameFiles::new(vec![yestplay_mapdata::files::Mount::Folder(root.clone())]);
        let (bytes, built) = build(&files, &[], &cab_mark::Marks::default()).unwrap();
        assert_eq!(built.not_sharp, None);
        let out = root.join("yestplay.scs");
        std::fs::write(&out, bytes).unwrap();
        let archive = yestplay_mapdata::archive::Archive::open(&out).unwrap();
        let text = |path: &str| archive.read(path).unwrap().map(|bytes| String::from_utf8(bytes).unwrap());
        for truck in ["s", "r"] {
            let dir = format!("def/vehicle/truck/scania.{truck}_2016/interior");
            let interior = text(&format!("{dir}/cab_{truck}_high_black_dark.sii")).unwrap();
            let sized = "\tdashboard_path: \"/ui/dashboard/scania_2016_std.sii\"\r\n\tgps_drawable_size: (1024, 1024)\r\n\r\n\tglass_panes[]: x\r\n";
            assert!(interior.contains(sized), "{interior}");
            let v8 = text(&format!("{dir}/cab_{truck}_high_v8.sii")).unwrap();
            let sized = "exc.sii\"\r\n\tgps_drawable_size: (1024, 1024)\r\n\tgps_path: \"/ui/gps.sii\"\r\n";
            assert!(v8.contains(sized), "{v8}");

            assert_eq!(text(&format!("{dir}/cab_{truck}_high_smartdash_dark.sii")), None);
        }
        drop(archive);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn marks_a_dashboard_in_its_windows_corner_once() {
        let script = "SiiNunit\r\n{\r\nui::window : _nameless.w {\r\n my_children: 0\r\n coords_l: 10\r\n coords_r: 500\r\n coords_t: 0\r\n coords_b: 300\r\n my_parent: null\r\n}\r\n\r\n}\r\n";
        let patched = patch_dashboard_script(script, "cab_mark").unwrap();
        assert!(patched.contains(" my_children: 1\r\n my_children[0]: _nameless.yestplay.cab\r\n"), "{patched}");

        assert!(
            patched.contains(" coords_l: 10\r\n coords_r: 18\r\n coords_t: 295\r\n coords_b: 300\r\n"),
            "{patched}"
        );
        assert!(
            patched.ends_with("my_parent: _nameless.w\r\n}\r\n\r\n}\r\n") && !patched.contains("\r\r"),
            "{patched}"
        );
        assert!(patch_dashboard_script(&patched, "cab_mark").is_err());

        let two = script.replace("\r\n\r\n}", "\r\nui::window : _nameless.v {\r\n my_parent: null\r\n}\r\n}");
        assert!(patch_dashboard_script(&two, "cab_mark").is_err());
    }

    #[test]
    fn marks_each_display_of_a_dashboard_that_has_them() {
        let script = "SiiNunit\n{\nui::window : _nameless.wnd {\n my_children: 2\n my_children[0]: _nameless.d1\n my_children[1]: _nameless.small\n coords_l: 0\n coords_r: 1440\n coords_t: 540\n coords_b: 0\n my_parent: null\n}\n\nui::group : _nameless.d1 {\n my_children: 0\n coords_l: 0\n coords_r: 1440\n coords_t: 540\n coords_b: 0\n my_parent: _nameless.wnd\n}\n\nui::group : _nameless.small {\n my_children: 0\n coords_l: 0\n coords_r: 100\n coords_t: 540\n coords_b: 0\n my_parent: _nameless.wnd\n}\n\n}\n";
        let patched = patch_dashboard_script(script, "cab_mark").unwrap();
        assert!(patched.contains("ui::group : _nameless.d1 {\n my_children: 1\n my_children[0]: _nameless.yestplay.cab0\n"), "{patched}");
        assert!(patched.contains("my_parent: _nameless.d1\n"), "{patched}");

        assert!(!patched.contains("my_parent: _nameless.small\n}\n\nui::text"), "{patched}");
        assert_eq!(patched.matches("<img src=/material/ui/yestplay/cab_mark.mat").count(), 2, "{patched}");

        assert!(patched.contains(" coords_l: 0\n coords_r: 23\n coords_t: 9\n coords_b: 0\n"), "{patched}");
    }

    #[test]
    fn keeps_a_scripts_windows_line_endings() {
        let patched = patch_gps_script(&SCRIPT.replace('\n', "\r\n"), "screen_generic", None, SCREEN_HEIGHT).unwrap();
        assert!(patched.contains(" my_children[2]: _nameless.yestplay.screen\r\n") && !patched.contains("\r\r"));
    }

    #[test]
    fn refuses_a_script_without_a_screen_on_group() {
        assert_eq!(
            patch_gps_script(&SCRIPT.replace("id: 100", "id: 7"), "x", None, SCREEN_HEIGHT),
            Err("no group with id 100".into())
        );
    }

    #[test]
    fn makes_a_transparent_texture_of_each_layouts_size() {
        let dds = blank_screen_dds(1280, 721);
        assert_eq!(&dds[..4], b"DDS ");
        assert_eq!(u32::from_le_bytes(dds[12..16].try_into().unwrap()), 721);
        assert_eq!(u32::from_le_bytes(dds[128..132].try_into().unwrap()), 91);
        assert_eq!(dds.len(), 148 + 1280 * 721 * 4);
        assert!(dds[148..].iter().all(|&byte| byte == 0));
    }

    #[test]
    #[ignore = "reads the PC's game"]
    fn builds_the_mod_from_the_installed_game() {
        let game = crate::game::find(crate::game::Kind::Ets2).into_iter().next().expect("the game installed");
        let files = GameFiles::install(&game.dir).unwrap();
        let (bytes, built) = build(&files, &[], &cab_mark::Marks::default()).unwrap();
        let out = std::env::temp_dir().join(file_name(game.kind));
        std::fs::write(&out, &bytes).unwrap();
        println!("{} bytes, patched {:?}, missing {:?}: {}", bytes.len(), built.patched, built.missing, out.display());
        let archive = yestplay_mapdata::archive::Archive::open(&out).unwrap();
        for layout in screen_layouts().iter().filter(|layout| built.patched.contains(&layout.id)) {
            for script in layout.gps_scripts.iter().filter_map(|script| archive.read(script).unwrap()) {
                let script = String::from_utf8(script).unwrap();
                assert!(script.contains("_nameless.yestplay.screen"), "{}", layout.id);
            }
        }

        assert!(built.patched.contains(&TABLET));
        let actros = "def/vehicle/truck/mercedes.actros2014/accessory/toyhang/yestplay_tablet.sii";
        assert!(archive.read(actros).unwrap().is_some());
        assert!(archive.read("vehicle/truck/upgrade/yestplay_tablet/yestplay_tablet_hang.pmg").unwrap().is_some());
    }

    fn make_smart_dash_fixture(name: &str, gps_path: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("yestplay-own-screen-{name}-{}", std::process::id()));
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("ui/dashboard/scania_2025_gps.sii", SCRIPT);
        for truck in ["s", "r"] {
            let dir = format!("def/vehicle/truck/scania.{truck}_2016/interior");
            write(
                &format!("{dir}/computers_2025.sui"),
                &format!("\tgps_path:\"{gps_path}\"\r\n\tgps_drawable_size: (1024, 512)\r\n"),
            );
            let interior = |unit: &str| {
                format!(
                    "SiiNunit\r\n{{\r\naccessory_interior_data: {unit}\r\n{{\r\n@include \"computers_2025.sui\"\r\n}}\r\n}}\r\n"
                )
            };
            write(&format!("{dir}/cab_{truck}_high_smartdash_advanced_dark.sii"), &interior("a_sda_drk"));
            write(&format!("{dir}/cab_{truck}_high_smartdash_dark.sii"), &interior("a_sd_drk"));
        }
        root
    }

    #[test]
    fn a_dlc_installed_after_the_mod_was_made_has_it_made_again() {
        let root = make_smart_dash_fixture("dlc-later", "/ui/dashboard/scania_2025_gps.sii");
        let files = GameFiles::new(vec![yestplay_mapdata::files::Mount::Folder(root.clone())]);
        let out = root.join("yestplay.scs");
        let make = || {
            let (bytes, built) = build(&files, &[], &cab_mark::Marks::default()).unwrap();
            std::fs::write(&out, bytes).unwrap();
            built
        };

        assert!(!make().patched.contains(&"man-lions-24"));
        assert!(game_screens_current(&files, &out));

        let write = |path: &str, text: &str| {
            std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            std::fs::write(root.join(path), text).unwrap();
        };
        write("ui/dashboard/man_lions_24_gps.sii", CAMERA_SCRIPT);
        let (screens, _) = BUS_SCREENS[1];
        write(
            screens,
            "\tdashboard_path: \"/ui/dashboard/man_lions_24.sii\"\n\tgps_path: \"/ui/dashboard/man_lions_24_gps.sii\"\n\
             \tgps_drawable_size: (512, 256)\n",
        );
        assert!(!game_screens_current(&files, &out));

        assert!(make().patched.contains(&"man-lions-24"));
        assert!(game_screens_current(&files, &out));
        let archive = yestplay_mapdata::archive::Archive::open(&out).unwrap();
        let sized = String::from_utf8(archive.read(screens).unwrap().unwrap()).unwrap();
        assert!(sized.contains(BUS_SIZE), "{sized}");

        write("ui/dashboard/man_lions_24_gps.sii", &CAMERA_SCRIPT.replace("layer: 5", "layer: 6"));
        assert!(!game_screens_current(&files, &out));

        std::fs::remove_file(root.join("ui/dashboard/man_lions_24_gps.sii")).unwrap();
        std::fs::remove_file(root.join(screens)).unwrap();
        assert!(!game_screens_current(&files, &out));
        make();
        assert!(game_screens_current(&files, &out));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_smart_dash_advanced_gets_a_screen_of_its_own() {
        let root = make_smart_dash_fixture("whole", "/ui/dashboard/scania_2025_gps.sii");
        let files = GameFiles::new(vec![yestplay_mapdata::files::Mount::Folder(root.clone())]);
        let (bytes, built) = build(&files, &[], &cab_mark::Marks::default()).unwrap();
        assert!(built.patched.contains(&"scania-2025") && built.patched.contains(&"scania-2025-advanced"));

        assert_eq!(built.not_sharp.as_deref(), Some("no 7\" interiors"));
        let out = root.join("yestplay.scs");
        std::fs::write(&out, bytes).unwrap();
        let archive = yestplay_mapdata::archive::Archive::open(&out).unwrap();
        let text = |path: &str| archive.read(path).unwrap().map(|bytes| String::from_utf8(bytes).unwrap());

        let script = text("ui/dashboard/yestplay_scania_2025_advanced_gps.sii").unwrap();
        assert!(script.contains("/material/ui/yestplay/screen_scania_2025_advanced.mat"), "{script}");
        for truck in ["s", "r"] {
            let dir = format!("def/vehicle/truck/scania.{truck}_2016/interior");
            let screens = text(&format!("{dir}/yestplay_computers_2025_advanced.sui")).unwrap();
            assert_eq!(
                screens,
                "\tgps_path:\"/ui/dashboard/yestplay_scania_2025_advanced_gps.sii\"\r\n\tgps_drawable_size: (1024, 512)\r\n"
            );
            let advanced = text(&format!("{dir}/cab_{truck}_high_smartdash_advanced_dark.sii")).unwrap();
            assert!(advanced.contains("@include \"yestplay_computers_2025_advanced.sui\"\r\n"), "{advanced}");
            assert!(advanced.contains("accessory_interior_data: a_sda_drk\r\n"));

            assert_eq!(text(&format!("{dir}/cab_{truck}_high_smartdash_dark.sii")), None);
        }
        drop(archive);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_own_screen_not_as_read_is_left_out_whole() {

        let root = make_smart_dash_fixture("unlike", "/ui/dashboard/scania_2026_gps.sii");
        let files = GameFiles::new(vec![yestplay_mapdata::files::Mount::Folder(root.clone())]);
        let (bytes, built) = build(&files, &[], &cab_mark::Marks::default()).unwrap();
        assert!(built.patched.contains(&"scania-2025") && built.missing.contains(&"scania-2025-advanced"));
        let out = root.join("yestplay.scs");
        std::fs::write(&out, bytes).unwrap();
        let archive = yestplay_mapdata::archive::Archive::open(&out).unwrap();
        assert_eq!(archive.read("ui/dashboard/yestplay_scania_2025_advanced_gps.sii").unwrap(), None);
        let interior = "def/vehicle/truck/scania.s_2016/interior/cab_s_high_smartdash_advanced_dark.sii";
        assert_eq!(archive.read(interior).unwrap(), None);
        drop(archive);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_coaches_gps_parts_screen_is_the_games_toy_gps_the_bus_mods_untouched() {
        let root = std::env::temp_dir().join(format!("yestplay-mod-ob-gps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let game = root.join("game");
        std::fs::create_dir_all(game.join("ui/dashboard")).unwrap();
        let toy = "SiiNunit
{
ui::window : _nameless.wnd {
 my_children: 1
 my_children[0]: _nameless._.map
 coords_l: 0
 coords_r: 300
 coords_t: 168
 coords_b: 0
 my_parent: null
}

ui::text : _nameless._.map {
 my_parent: _nameless.wnd
}

}
";
        std::fs::write(game.join("ui/dashboard/gps.dlc_toys.sii"), toy).unwrap();
        let with_toy = GameFiles::new(vec![yestplay_mapdata::files::Mount::Folder(game.clone())]);
        let script = "ui/dashboard/gps.dlc_toys.sii";
        let built_script = |game: &GameFiles| {
            let (bytes, built) = build(game, &[], &cab_mark::Marks::default()).unwrap();
            assert!(built.patched.contains(&"ob-gps"), "{built:?}");
            let out = root.join("yestplay.scs");
            std::fs::write(&out, bytes).unwrap();
            let archive = yestplay_mapdata::archive::Archive::open(&out).unwrap();

            for truck in ["setra516hd", "t16shd", "setradt531", "manlions"] {
                let dir = format!("def/vehicle/truck/{truck}");
                assert_eq!(archive.list(&dir).unwrap(), None, "{truck}");
            }
            for own in ["t16_gps.sii", "actros_gps.sii"] {
                assert_eq!(archive.read(&format!("ui/dashboard/{own}")).unwrap(), None);
            }
            assert_eq!(archive.read("ui/gps/man_e6_gps.sii").unwrap(), None);
            String::from_utf8(archive.read(script).unwrap().unwrap()).unwrap()
        };

        let patched = built_script(&with_toy);
        assert!(
            patched.contains(
                " my_children: 2
 my_children[0]: _nameless._.map
 my_children[1]: _nameless.yestplay.screen
"
            ),
            "{patched}"
        );
        assert!(patched.contains("screen_ob_gps.mat"), "{patched}");
        assert!(patched.contains(" coords_l: -1
 coords_r: 301
 coords_t: 169
 coords_b: -3
"), "{patched}");

        let own = built_script(&GameFiles::new(Vec::new()));
        assert!(own.contains(" coords_l: -1
 coords_r: 1001
 coords_t: 1001
 coords_b: -13
"), "{own}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn its_zip_reads_back() {
        let files = vec![("a/b.txt".to_owned(), b"hello".to_vec()), ("c.txt".to_owned(), vec![7u8; 5000])];
        let path = std::env::temp_dir().join(format!("yestplay-mod-zip-{}.scs", std::process::id()));
        std::fs::write(&path, zip(&files)).unwrap();
        let archive = yestplay_mapdata::archive::Archive::open(&path).unwrap();
        assert_eq!(archive.read("a/b.txt").unwrap().as_deref(), Some(&b"hello"[..]));
        assert_eq!(archive.read("c.txt").unwrap(), Some(vec![7u8; 5000]));
        drop(archive);
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn boundary_material_tobj_and_dds_sizes() {
        assert!(material("screen_x").contains("source : \"screen_x.tobj\""));
        let object = tobj("/a/b.dds");
        assert_eq!(object.len(), 40 + 4 + 4 + 8);
        assert_eq!(u32::from_le_bytes(object[40..44].try_into().unwrap()), 8);
        assert_eq!(&object[48..], b"/a/b.dds");
        assert_eq!(screen_dds(2, 3, &[0; 24]).len(), 148 + 24);
        assert_eq!(screen_dds(0, 0, &[]).len(), 148);
        let blank = blank_screen_dds(1, 1);
        assert_eq!(blank.len(), 152);
        assert!(blank[148..].iter().all(|&byte| byte == 0));
        assert_eq!(file_name(Kind::Ets2), "yestplay.scs");
        assert_eq!(file_name(Kind::Ats), "yestplay_ats.scs");
    }

    #[test]
    fn boundary_corner_rect_and_block_parsing() {
        assert_eq!(corner_mark_rect([0.0, 64.0, 64.0, 0.0]), [0.0, 1.0, 1.0, 0.0]);
        assert_eq!(corner_mark_rect([10.0, 74.0, 0.0, 64.0]), [10.0, 11.0, 63.0, 64.0]);
        assert_eq!(corner_mark_rect([5.0, 5.0, 5.0, 5.0]), [5.0, 6.0, 6.0, 5.0]);
        assert_eq!(parse_block_header("ui::group : _nameless.1 {"), Some(("ui::group", "_nameless.1")));
        assert_eq!(parse_block_header("ui::group : a b {"), None);
        assert_eq!(parse_block_header("group : x {"), None);
        assert_eq!(parse_block_header("ui:: : x {"), None);
        let lines: Vec<&str> = SCRIPT.lines().collect();
        let scanned = scan_ui_blocks(&lines);
        assert_eq!(block_field(&lines, &scanned[1], "id"), Some("100"));
        assert_eq!(block_field(&lines, &scanned[1], "no_such_field"), None);
        assert_eq!(newline_of("a\r\nb"), "\r\n");
        assert_eq!(newline_of("a\nb"), "\n");
        assert_eq!(indent_of("\t  x"), "\t  ");
        assert_eq!(decode_utf8_text(vec![0xff], "x.sii"), Err("x.sii: not UTF-8 text".into()));
    }

    #[test]
    fn boundary_build_error_text_and_empty_zip() {
        assert_eq!(format!("{}", BuildError::Read("boom".into())), "boom");
        assert_eq!(
            format!("{}", BuildError::Script { script: "a.sii", problem: "bad".into() }),
            "a.sii: bad"
        );
        let empty = zip(&[]);
        assert_eq!(empty.len(), 22);
        assert_eq!(&empty[..4], b"PK\x05\x06");
        let one = zip(&[("a.txt".to_owned(), Vec::new())]);
        assert_eq!(&one[..4], b"PK\x03\x04");
    }

    #[test]
    fn boundary_patch_refusals() {
        let shown = ShownPart { left: 0.0, right: 1.0, top: 0.0, bottom: 1.0 };
        assert_eq!(
            patch_window_script("_nameless.yestplay.screen", "x", &shown, SCREEN_HEIGHT),
            Err("has the screen already".into())
        );
        assert_eq!(
            patch_gps_script(&SCRIPT.replace("my_children: 2", "my_children: many"), "x", None, SCREEN_HEIGHT),
            Err("my_children isn't a count".into())
        );
        assert_eq!(
            patch_gps_script(&SCRIPT.replace(" coords_l: 0\n", ""), "x", None, SCREEN_HEIGHT),
            Err("the group has no coords_l".into())
        );
    }
}
