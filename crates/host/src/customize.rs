//! 玩家自訂桌布與圖示集：存於資料夾內的 `customize` 目錄。
//!
//! - `wallpapers/`：任意圖片；同主名的 `.dark`／`.light` 檔案組成深淺一對，
//!   挑選其中一個會連同另一邊一起帶入，挑選資料夾則帶入其中全部桌布。
//! - `icons/<set>/`：以角色命名的圖示（見 [`ICON_ROLES`]），可再分深淺兩邊；
//!   未提供的角色保留程式內建圖示。
//!
//! 加入前逐檔檢查：只收圖片（實際解碼，SVG 檢查標記）、大小有上限、
//! 圖示名稱必須完全符合角色。未加入者逐一回報檔名與原因；檔案只在確認
//! 名稱、類型與位置都合用後才讀取，且永遠不讀超過上限，避免封包內其他
//! 大檔案佔滿記憶體。

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// 自訂內容在資料夾內的目錄名。
pub const FOLDER: &str = "customize";
const WALLPAPER_DIR: &str = "wallpapers";
const ICON_DIR: &str = "icons";

/// 圖示檔名主名與駕駛室頁面所用角色的對照。
pub const ICON_ROLES: [(&str, &str); 8] = [
    ("maps", "maps"),
    ("music", "music"),
    ("spotify", "spotify"),
    ("podcasts", "podcasts"),
    ("settings", "settings"),
    ("reefer", "reefer"),
    ("youtube", "youtube"),
    ("youtube-music", "youtubeMusic"),
];

const WALLPAPER_EXTS: [&str; 7] = ["jpg", "jpeg", "png", "webp", "gif", "bmp", "svg"];
const ICON_EXTS: [&str; 5] = ["png", "webp", "jpg", "jpeg", "svg"];
const WALLPAPER_LIMIT: u64 = 50 * 1024 * 1024;
const ICON_LIMIT: u64 = 5 * 1024 * 1024;
const ZIP_SCAN_LIMIT: usize = 500;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
/// 玩家加入的全部自訂內容；路徑相對 `customize` 目錄，以 `/` 分隔。
pub struct Customizations {
    pub wallpapers: Vec<Wallpaper>,
    pub icon_sets: Vec<IconSet>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
/// 一張桌布：識別碼、顯示名與深淺兩邊的相對路徑。
pub struct Wallpaper {
    pub id: String,
    pub name: String,
    pub dark: Option<String>,
    pub light: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
/// 一組圖示：名稱與各角色的圖示。
pub struct IconSet {
    pub name: String,
    pub icons: BTreeMap<&'static str, Icon>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
/// 單一角色的圖示，深淺兩邊可為同一檔。
pub struct Icon {
    pub light: Option<String>,
    pub dark: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// 檔案對應的明暗邊：共用、淺色或深色。
enum Appearance {
    Shared,
    LightSide,
    DarkSide,
}

impl Appearance {
    /// 在三格檔案陣列中的位置：共用、淺色、深色。
    fn slot(self) -> usize {
        match self {
            Self::Shared => 0,
            Self::LightSide => 1,
            Self::DarkSide => 2,
        }
    }

    /// 落盤檔名在副檔名前的後綴。
    fn suffix(self) -> &'static str {
        match self {
            Self::Shared => "",
            Self::LightSide => ".light",
            Self::DarkSide => ".dark",
        }
    }

    fn covers_light(self) -> bool {
        self != Self::DarkSide
    }

    fn covers_dark(self) -> bool {
        self != Self::LightSide
    }
}

/// 未能加入的檔案回報。
fn rejected(file: String, reason: &'static str) -> Problem {
    Problem { file, reason }
}

/// 副檔名是否在允許清單內（副檔名已轉小寫）。
fn extension_allowed(allowed: &[&str], extension: &str) -> bool {
    allowed.contains(&extension)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
/// 未能加入的檔案與原因代碼（`notAnImage`、`tooLarge`、`unknownName`、`twice`、`unreadable`）。
pub struct Problem {
    pub file: String,
    pub reason: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
/// 加入操作的結果：成功名稱與逐檔問題清單。
pub struct Added {
    pub added: Vec<String>,
    pub problems: Vec<Problem>,
}

/// 列出目錄內的桌布與圖示集；目錄不存在時回傳空清單。
pub fn list(dir: &Path) -> Customizations {
    Customizations { wallpapers: scan_wallpapers(&dir.join(WALLPAPER_DIR)), icon_sets: scan_icon_sets(&dir.join(ICON_DIR)) }
}

/// 由桌布主名判斷其名稱與明暗邊。
fn classify_wallpaper_stem(stem: &str) -> (&str, Appearance) {
    match appearance_suffix(stem) {
        Some((base, true)) => (base, Appearance::DarkSide),
        Some((base, false)) => (base, Appearance::LightSide),
        None => (stem, Appearance::Shared),
    }
}

/// 同一桌布的三格檔案：共用、淺色、深色。
type AppearanceFiles = [Option<(PathBuf, String)>; 3];

/// 掃描桌布目錄並配對深淺版本。
fn scan_wallpapers(dir: &Path) -> Vec<Wallpaper> {
    let mut found: BTreeMap<String, (String, AppearanceFiles)> = BTreeMap::new();
    for (file, name) in direct_files(dir) {
        let Some((stem, extension)) = split_extension(&name) else { continue };
        if !extension_allowed(&WALLPAPER_EXTS, &extension) {
            continue;
        }
        let (base, appearance) = classify_wallpaper_stem(stem);
        let slot = appearance.slot();
        let mut key = base.to_lowercase();
        if found.get(&key).is_some_and(|(_, appearance_files)| appearance_files[slot].is_some()) {
            key = name.to_lowercase();
        }
        let entry = found.entry(key).or_insert_with(|| (base.to_owned(), Default::default()));
        entry.1[slot] = Some((file, name));
    }
    let mut all: Vec<Wallpaper> =
        found.into_values().filter_map(|(base, files)| build_wallpaper(base, files)).collect();
    all.sort_by_key(|wallpaper| wallpaper.name.to_lowercase());
    all
}

/// 把同一桌布的三格檔案組成對外形狀；只有共用圖時深淺兩邊用同一檔。
fn build_wallpaper(base: String, files: AppearanceFiles) -> Option<Wallpaper> {
    let [both, light, dark] = files;
    let relative = |file: &(PathBuf, String)| format!("{WALLPAPER_DIR}/{}", file.1);
    if light.is_none() && dark.is_none() {
        let (_, name) = both?;
        let path = format!("{WALLPAPER_DIR}/{name}");
        return Some(Wallpaper { id: format!("custom:{name}"), name: base, dark: Some(path.clone()), light: Some(path) });
    }
    Some(Wallpaper {
        id: format!("custom:{base}"),
        light: light.as_ref().or(both.as_ref()).map(relative),
        dark: dark.as_ref().or(both.as_ref()).map(relative),
        name: base,
    })
}

/// 掃描圖示集目錄，只收以角色命名的圖示。
fn scan_icon_sets(dir: &Path) -> Vec<IconSet> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut sets: Vec<IconSet> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            let found: Vec<(&'static str, Appearance, String)> = direct_files(&entry.path())
                .into_iter()
                .filter_map(|(_, file)| {
                    let (stem, extension) = split_extension(&file)?;
                    let (role, appearance) = classify_icon_stem(stem)?;
                    extension_allowed(&ICON_EXTS, &extension).then(|| (role, appearance, format!("{ICON_DIR}/{name}/{file}")))
                })
                .collect();
            let icons = merge_icon_files(found);
            (!icons.is_empty()).then_some(IconSet { name, icons })
        })
        .collect();
    sets.sort_by_key(|set| set.name.to_lowercase());
    sets
}

/// 合併同一圖示集的檔案：共用圖先放，明／暗專用圖再覆蓋自己那一邊；
/// 同邊多檔時以路徑小寫排序後的後者為準（與原排序一致）。
fn merge_icon_files(mut found: Vec<(&'static str, Appearance, String)>) -> BTreeMap<&'static str, Icon> {
    found.sort_by_key(|(_, appearance, path)| (*appearance != Appearance::Shared, path.to_lowercase()));
    let mut icons: BTreeMap<&'static str, Icon> = BTreeMap::new();
    for (role, appearance, path) in found {
        let icon = icons.entry(role).or_default();
        if appearance.covers_light() {
            icon.light = Some(path.clone());
        }
        if appearance.covers_dark() {
            icon.dark = Some(path);
        }
    }
    icons
}

/// 加入挑選的桌布圖片，連同同組的另一明暗版本一起複製進來。
pub fn add_wallpapers(dir: &Path, picked: &[PathBuf]) -> std::io::Result<Added> {
    let folder = dir.join(WALLPAPER_DIR);
    std::fs::create_dir_all(&folder)?;
    let mut report = Added::default();
    let groups = group_picked_wallpapers(picked, &mut report);
    for members in groups.into_values() {
        // 名稱以玩家寫法為準，取第一個檔案的主名。
        let first = members.first().map(|file| display_name(file)).unwrap_or_default();
        let base = split_extension(&first).map(|(stem, _)| classify_wallpaper_stem(stem).0.to_owned()).unwrap_or_default();
        let checked = validate_wallpaper_members(members, &mut report);
        if checked.is_empty() {
            continue;
        }
        // 整組共用一個名稱，深淺兩邊才不會散開。
        let name = available_wallpaper_name(&folder, &sanitize_name(&base));
        for (appearance, extension, bytes) in &checked {
            let suffix = appearance.suffix();
            write_via_partial(&folder.join(format!("{name}{suffix}.{extension}")), bytes)?;
        }
        report.added.push(name);
    }
    Ok(report)
}

/// 把挑選的檔案按來源資料夾與桌布主名分組，並帶入同組的另一明暗版本；
/// 非桌布圖片在此即回報，不進入分組。
fn group_picked_wallpapers(
    picked: &[PathBuf],
    report: &mut Added,
) -> BTreeMap<(PathBuf, String), Vec<PathBuf>> {
    let mut groups: BTreeMap<(PathBuf, String), Vec<PathBuf>> = BTreeMap::new();
    for file in picked {
        let name = display_name(file);
        let Some((stem, extension)) = split_extension(&name) else {
            report.problems.push(rejected(name, "notAnImage"));
            continue;
        };
        if !extension_allowed(&WALLPAPER_EXTS, &extension) {
            report.problems.push(rejected(name, "notAnImage"));
            continue;
        }
        let base = classify_wallpaper_stem(stem).0.to_lowercase();
        let source = file.parent().map(Path::to_path_buf).unwrap_or_default();
        if groups.contains_key(&(source.clone(), base.clone())) {
            continue;
        }
        let mut members = vec![file.clone()];
        for (sibling, sibling_name) in direct_files(&source) {
            let Some((sibling_stem, sibling_extension)) = split_extension(&sibling_name) else { continue };
            let same = sibling != *file && classify_wallpaper_stem(sibling_stem).0.eq_ignore_ascii_case(&base);
            if same && extension_allowed(&WALLPAPER_EXTS, &sibling_extension) {
                members.push(sibling);
            }
        }
        groups.insert((source, base), members);
    }
    groups
}

/// 逐一驗證一組桌布檔案：同一明暗邊只收第一個，其餘回報重複；
/// 通過者回傳其明暗邊、副檔名與內容。
fn validate_wallpaper_members(
    members: Vec<PathBuf>,
    report: &mut Added,
) -> Vec<(Appearance, String, Vec<u8>)> {
    let mut checked: Vec<(Appearance, String, Vec<u8>)> = Vec::new();
    for member in members {
        let name = display_name(&member);
        let Some((stem, extension)) = split_extension(&name) else { continue };
        let appearance = classify_wallpaper_stem(stem).1;
        if checked.iter().any(|(taken, ..)| *taken == appearance) {
            report.problems.push(rejected(name, "twice"));
            continue;
        }
        let read = read_capped(&member, WALLPAPER_LIMIT);
        match read.and_then(|bytes| validate_image_bytes(&name, bytes, &WALLPAPER_EXTS, WALLPAPER_LIMIT)) {
            Ok(bytes) => checked.push((appearance, extension, bytes)),
            Err(reason) => report.problems.push(rejected(name, reason)),
        }
    }
    checked
}

/// 加入資料夾內的全部桌布。
pub fn add_wallpapers_from_folder(dir: &Path, source: &Path) -> std::io::Result<Added> {
    let pictures: Vec<PathBuf> = direct_files(source)
        .into_iter()
        .filter(|(_, name)| {
            split_extension(name).is_some_and(|(_, extension)| extension_allowed(&WALLPAPER_EXTS, &extension))
        })
        .map(|(path, _)| path)
        .collect();
    add_wallpapers(dir, &pictures)
}

/// 由資料夾加入圖示集，以資料夾名命名。
pub fn add_icon_set_from_folder(dir: &Path, source: &Path) -> std::io::Result<Added> {
    let files = direct_files(source);
    let names = files.iter().enumerate().map(|(at, (_, name))| (name.clone(), at)).collect();
    import_icon_set(dir, &display_name(source), names, &mut |at| read_capped(&files[at].0, ICON_LIMIT))
}

/// 由 zip 加入圖示集，以壓縮檔主名命名；只看檔名，不看其在包內的位置。
pub fn add_icon_set_from_zip(dir: &Path, source: &Path) -> std::io::Result<Added> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(source)?).map_err(std::io::Error::other)?;
    let mut candidates = Vec::new();
    for index in 0..zip.len().min(ZIP_SCAN_LIMIT) {
        let Ok(entry) = zip.by_index_raw(index) else { continue };
        let path = entry.name().replace('\\', "/");
        let name = path.rsplit('/').next().unwrap_or_default().to_owned();
        if entry.is_dir() || name.is_empty() || name.starts_with('.') || path.starts_with("__MACOSX/") {
            continue;
        }
        candidates.push((name, index));
    }
    let stem = source.file_stem().and_then(|stem| stem.to_str()).unwrap_or("Icons").to_owned();
    import_icon_set(dir, &stem, candidates, &mut |index| {
        let mut entry = zip.by_index(index).map_err(|_| "unreadable")?;
        read_at_most(&mut entry, ICON_LIMIT)
    })
}

/// 匯入圖示集核心：候選檔案只在確認合用後才透過 `read` 讀取。
fn import_icon_set(
    dir: &Path,
    name: &str,
    mut candidates: Vec<(String, usize)>,
    read: &mut dyn FnMut(usize) -> Result<Vec<u8>, &'static str>,
) -> std::io::Result<Added> {
    let mut report = Added::default();
    let mut icons: Vec<(&str, Appearance, String, Vec<u8>)> = Vec::new();
    candidates.sort_by_key(|candidate| candidate.0.to_lowercase());
    for (file, at) in candidates {
        let Some((role, appearance)) = split_extension(&file).and_then(|(stem, _)| classify_icon_stem(stem)) else {
            report.problems.push(rejected(file, "unknownName"));
            continue;
        };
        if icons.iter().any(|(taken, taken_look, ..)| *taken == role && *taken_look == appearance) {
            report.problems.push(rejected(file, "twice"));
            continue;
        }
        if !split_extension(&file).is_some_and(|(_, extension)| extension_allowed(&ICON_EXTS, &extension)) {
            report.problems.push(rejected(file, "notAnImage"));
            continue;
        }
        match read(at).and_then(|bytes| validate_image_bytes(&file, bytes, &ICON_EXTS, ICON_LIMIT)) {
            Ok(bytes) => {
                let extension = split_extension(&file).map(|(_, extension)| extension).unwrap_or_default();
                icons.push((role, appearance, stored_icon_name(role, appearance, &extension), bytes));
            }
            Err(reason) => report.problems.push(rejected(file, reason)),
        }
    }
    if icons.is_empty() {
        return Ok(report);
    }
    let sets = dir.join(ICON_DIR);
    std::fs::create_dir_all(&sets)?;
    let kept = available_name(&sets, &sanitize_name(name));
    let folder = sets.join(&kept);
    std::fs::create_dir(&folder)?;
    for (_, _, file, bytes) in icons {
        write_via_partial(&folder.join(file), &bytes)?;
    }
    report.added.push(kept);
    Ok(report)
}

/// 圖示落盤檔名：角色對應的主名、明暗後綴與副檔名。
fn stored_icon_name(role: &str, appearance: Appearance, extension: &str) -> String {
    format!("{}{}.{extension}", stem_for_role(role), appearance.suffix())
}

/// 移除桌布（深淺兩檔一併）；不存在時回傳 `false`。
pub fn remove_wallpaper(dir: &Path, id: &str) -> std::io::Result<bool> {
    let Some(wallpaper) = scan_wallpapers(&dir.join(WALLPAPER_DIR)).into_iter().find(|wallpaper| wallpaper.id == id) else {
        return Ok(false);
    };
    let mut paths: Vec<String> = [wallpaper.dark, wallpaper.light].into_iter().flatten().collect();
    paths.dedup();
    for path in paths {
        std::fs::remove_file(dir.join(path))?;
    }
    Ok(true)
}

/// 移除圖示集；不存在時回傳 `false`。
pub fn remove_icon_set(dir: &Path, name: &str) -> std::io::Result<bool> {
    if !scan_icon_sets(&dir.join(ICON_DIR)).iter().any(|set| set.name == name) {
        return Ok(false);
    }
    std::fs::remove_dir_all(dir.join(ICON_DIR).join(name))?;
    Ok(true)
}

/// 目錄第一層的檔案與其檔名，不深入子資料夾。
fn direct_files(dir: &Path) -> Vec<(PathBuf, String)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| Some((entry.path(), entry.file_name().to_str()?.to_owned())))
        .collect()
}

/// 讀取檔案且不超過上限；超限回報 `tooLarge`，讀不到回報 `unreadable`。
fn read_capped(path: &Path, max: u64) -> Result<Vec<u8>, &'static str> {
    let file = std::fs::File::open(path).map_err(|_| "unreadable")?;
    if file.metadata().map_err(|_| "unreadable")?.len() > max {
        return Err("tooLarge");
    }
    read_at_most(file, max)
}

/// 最多讀到上限後一位元組：宣稱很小但實際解壓更大的內容也會被抓到，
/// 且永遠不會把超限內容整份讀進記憶體。
fn read_at_most<R: Read>(reader: R, max: u64) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    reader.take(max + 1).read_to_end(&mut bytes).map_err(|_| "unreadable")?;
    if bytes.len() as u64 > max { Err("tooLarge") } else { Ok(bytes) }
}

/// 拆出主名與小寫副檔名；主名為空時不成立。
fn split_extension(name: &str) -> Option<(&str, String)> {
    let (stem, extension) = name.rsplit_once('.')?;
    (!stem.is_empty()).then(|| (stem, extension.to_lowercase()))
}

/// 辨識 `.dark`／`.light` 後綴，回傳主名與是否為深色邊。
fn appearance_suffix(stem: &str) -> Option<(&str, bool)> {
    let (base, which) = stem.rsplit_once('.')?;
    if base.is_empty() {
        return None;
    }
    match which.to_lowercase().as_str() {
        "dark" => Some((base, true)),
        "light" => Some((base, false)),
        _ => None,
    }
}

/// 由圖示主名判斷角色與明暗邊。
fn classify_icon_stem(stem: &str) -> Option<(&'static str, Appearance)> {
    if let Some(role) = role_for_stem(stem) {
        return Some((role, Appearance::Shared));
    }
    let (base, dark) = appearance_suffix(stem)?;
    let appearance = if dark { Appearance::DarkSide } else { Appearance::LightSide };
    role_for_stem(base).map(|role| (role, appearance))
}

/// 圖示主名對應的角色，不分大小寫但須完全符合。
fn role_for_stem(stem: &str) -> Option<&'static str> {
    ICON_ROLES.iter().find(|(file, _)| file.eq_ignore_ascii_case(stem)).map(|(_, role)| *role)
}

/// 角色對應的落盤檔名主名。
fn stem_for_role(role: &str) -> &'static str {
    ICON_ROLES.iter().find(|(_, known)| *known == role).map(|(file, _)| *file).unwrap_or("icon")
}

/// 驗證內容確為允許類型且不超限的圖片。
fn validate_image_bytes(name: &str, bytes: Vec<u8>, types: &[&str], max: u64) -> Result<Vec<u8>, &'static str> {
    let extension = split_extension(name).map(|(_, extension)| extension).ok_or("notAnImage")?;
    if !extension_allowed(types, &extension) {
        return Err("notAnImage");
    }
    if bytes.len() as u64 > max {
        return Err("tooLarge");
    }
    let decodable = match extension.as_str() {
        "svg" => std::str::from_utf8(&bytes).is_ok_and(|text| text.contains("<svg")),
        _ => image::load_from_memory(&bytes).is_ok(),
    };
    if decodable { Ok(bytes) } else { Err("notAnImage") }
}

/// 玩家所見的檔名。
fn display_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// 把名稱整理成可安全用作單一檔案或資料夾名的形狀。
fn sanitize_name(name: &str) -> String {
    let mut cleaned = String::with_capacity(name.len());
    for c in name.chars() {
        let refused = c.is_control() || r#"<>:"/\|?*"#.contains(c);
        cleaned.push(if refused { '_' } else { c });
    }
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() { "Icons".into() } else { trimmed.into() }
}

/// 在資料夾內找未被佔用的名稱，必要時加編號。
fn available_name(folder: &Path, name: &str) -> String {
    let name = sanitize_name(name);
    if !folder.join(&name).exists() {
        return name;
    }
    let (base, rest) = match name.split_once('.') {
        Some((base, rest)) if !base.is_empty() => (base.to_owned(), format!(".{rest}")),
        _ => (name.clone(), String::new()),
    };
    for n in 2.. {
        let candidate = format!("{base} ({n}){rest}");
        if !folder.join(&candidate).exists() {
            return candidate;
        }
    }
    name
}

/// 找未被現有桌布佔用的名稱，必要時加編號。
fn available_wallpaper_name(folder: &Path, name: &str) -> String {
    let taken: Vec<String> = direct_files(folder)
        .iter()
        .filter_map(|(_, file)| split_extension(file).map(|(stem, _)| classify_wallpaper_stem(stem).0.to_lowercase()))
        .collect();
    if !taken.contains(&name.to_lowercase()) {
        return name.to_owned();
    }
    for n in 2.. {
        let candidate = format!("{name} ({n})");
        if !taken.contains(&candidate.to_lowercase()) {
            return candidate;
        }
    }
    name.to_owned()
}

/// 先寫暫存檔再改名就位，避免讀到寫一半的內容。
fn write_via_partial(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let partial = path.with_extension("partial");
    std::fs::write(&partial, bytes)?;
    std::fs::rename(&partial, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("westplay-customize-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn grey_png(level: u8) -> Vec<u8> {
        let image = image::GrayImage::from_pixel(8, 8, image::Luma([level]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn wallpapers_pair_by_name_and_single_ones_serve_both_looks() {
        let source = scratch_dir("wallpapers-source");
        for (name, level) in [("Dusk.png", 230), ("Dusk.dark.png", 20), ("Night.png", 15), ("Snow.png", 240)] {
            std::fs::write(source.join(name), grey_png(level)).unwrap();
        }
        std::fs::write(source.join("notes.txt"), "hello").unwrap();
        std::fs::write(source.join("fake.jpg"), "not a jpeg").unwrap();
        let dir = scratch_dir("wallpapers");

        let picked: Vec<PathBuf> = ["Dusk.png", "Night.png", "Snow.png", "notes.txt", "fake.jpg"]
            .iter()
            .map(|name| source.join(name))
            .collect();
        let report = add_wallpapers(&dir, &picked).unwrap();
        assert_eq!(report.added, vec!["Dusk".to_owned(), "Night".to_owned(), "Snow".to_owned()]);
        assert_eq!(
            report.problems,
            vec![
                Problem { file: "notes.txt".into(), reason: "notAnImage" },
                Problem { file: "fake.jpg".into(), reason: "notAnImage" },
            ]
        );

        let listed = list(&dir).wallpapers;
        let by_name = |name: &str| listed.iter().find(|w| w.name == name).unwrap().clone();
        let dusk = by_name("Dusk");
        assert_eq!(dusk.id, "custom:Dusk");
        assert_eq!(dusk.light.as_deref(), Some("wallpapers/Dusk.png"));
        assert_eq!(dusk.dark.as_deref(), Some("wallpapers/Dusk.dark.png"));
        for (name, file) in [("Night", "wallpapers/Night.png"), ("Snow", "wallpapers/Snow.png")] {
            assert_eq!(by_name(name).dark.as_deref(), Some(file));
            assert_eq!(by_name(name).light.as_deref(), Some(file));
        }
        assert!(remove_wallpaper(&dir, "custom:Night.png").unwrap());
        assert!(!dir.join("wallpapers/Night.png").exists());

        let again = add_wallpapers(&dir, &[source.join("Dusk.dark.png")]).unwrap();
        assert_eq!(again.added, vec!["Dusk (2)".to_owned()]);
        assert!(dir.join("wallpapers/Dusk (2).png").exists() && dir.join("wallpapers/Dusk (2).dark.png").exists());
        assert!(remove_wallpaper(&dir, "custom:Dusk").unwrap());
        assert!(!dir.join("wallpapers/Dusk.png").exists() && !dir.join("wallpapers/Dusk.dark.png").exists());
        assert!(!remove_wallpaper(&dir, "custom:Dusk").unwrap());
        let _ = std::fs::remove_dir_all(&source);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_gives_all_its_wallpapers_each_with_its_looks() {
        let source = scratch_dir("wallpaper-folder").join("Plain");
        std::fs::create_dir_all(&source).unwrap();
        for (name, level) in [("plain.jpg", 220), ("plain.dark.jpg", 25), ("Waves.png", 200), ("old.light.png", 240)] {
            let bytes = if name.ends_with(".jpg") {
                let mut out = std::io::Cursor::new(Vec::new());
                image::GrayImage::from_pixel(8, 8, image::Luma([level]))
                    .write_to(&mut out, image::ImageFormat::Jpeg)
                    .unwrap();
                out.into_inner()
            } else {
                grey_png(level)
            };
            std::fs::write(source.join(name), bytes).unwrap();
        }
        std::fs::write(source.join("Thumbs.db"), "x").unwrap();
        let dir = scratch_dir("wallpaper-folder-out");

        let report = add_wallpapers_from_folder(&dir, &source).unwrap();
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        let listed = list(&dir).wallpapers;
        let names: Vec<_> = listed.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, vec!["old", "plain", "Waves"]);
        let plain = &listed[1];
        assert_eq!(
            (plain.light.as_deref(), plain.dark.as_deref()),
            (Some("wallpapers/plain.jpg"), Some("wallpapers/plain.dark.jpg"))
        );
        assert_eq!((listed[0].light.as_deref(), listed[0].dark.as_deref()), (Some("wallpapers/old.light.png"), None));
        let _ = std::fs::remove_dir_all(source.parent().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn icon_sets_take_only_icons_named_by_role() {
        let source = scratch_dir("icons-source").join("Retro Icons");
        std::fs::create_dir_all(&source).unwrap();
        for name in ["Maps.png", "youtube-music.png", "Spotify Logo.png", "youtubemusic.png", "music.gif"] {
            std::fs::write(source.join(name), grey_png(100)).unwrap();
        }
        let dir = scratch_dir("icons");

        let report = add_icon_set_from_folder(&dir, &source).unwrap();
        assert_eq!(report.added, vec!["Retro Icons".to_owned()]);
        let reasons: Vec<_> = report.problems.iter().map(|p| (p.file.as_str(), p.reason)).collect();
        assert_eq!(
            reasons,
            vec![("music.gif", "notAnImage"), ("Spotify Logo.png", "unknownName"), ("youtubemusic.png", "unknownName")]
        );
        let sets = list(&dir).icon_sets;
        assert_eq!(sets.len(), 1);
        let both = |path: &str| Icon { light: Some(path.into()), dark: Some(path.into()) };
        let icons: Vec<_> = sets[0].icons.iter().map(|(role, icon)| (*role, icon.clone())).collect();
        assert_eq!(
            icons,
            vec![
                ("maps", both("icons/Retro Icons/maps.png")),
                ("youtubeMusic", both("icons/Retro Icons/youtube-music.png"))
            ]
        );

        assert!(remove_icon_set(&dir, "Retro Icons").unwrap());
        assert!(list(&dir).icon_sets.is_empty());
        assert!(!remove_icon_set(&dir, "../outside").unwrap());
        let _ = std::fs::remove_dir_all(source.parent().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn icons_follow_light_and_dark_by_their_names() {
        let source = scratch_dir("looks-source").join("Night");
        std::fs::create_dir_all(&source).unwrap();
        for name in
            ["phone.png", "phone.DARK.png", "music.light.png", "music.dark.png", "maps.dark.png", "maps.dark.webp"]
        {
            std::fs::write(source.join(name), grey_png(80)).unwrap();
        }
        let dir = scratch_dir("looks");

        let report = add_icon_set_from_folder(&dir, &source).unwrap();
        let reasons: Vec<_> = report.problems.iter().map(|p| (p.file.as_str(), p.reason)).collect();
        assert_eq!(reasons, vec![("maps.dark.webp", "twice")]);
        let icons = &list(&dir).icon_sets[0].icons;
        let icon = |role: &str| icons.get(role).cloned().unwrap_or_default();
        let path = |file: &str| Some(format!("icons/Night/{file}"));
        assert_eq!(icon("phone"), Icon { light: path("phone.png"), dark: path("phone.dark.png") });
        assert_eq!(icon("music"), Icon { light: path("music.light.png"), dark: path("music.dark.png") });
        assert_eq!(icon("maps"), Icon { light: None, dark: path("maps.dark.png") });
        let _ = std::fs::remove_dir_all(source.parent().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_zip_gives_its_icons_by_their_names_never_by_where_they_sit() {
        let source = scratch_dir("zip-source");
        let zip_path = source.join("Neon.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in [
            ("Neon/maps.png", grey_png(50)),
            ("../../escape/settings.png", grey_png(60)),
            ("__MACOSX/Neon/._maps.png", b"junk".to_vec()),
            ("Neon/readme.txt", b"hi".to_vec()),
            ("Neon/other/maps.png", grey_png(70)),
        ] {
            zip.start_file(name, options).unwrap();
            std::io::Write::write_all(&mut zip, &bytes).unwrap();
        }
        zip.finish().unwrap();
        let dir = scratch_dir("zip");

        let report = add_icon_set_from_zip(&dir, &zip_path).unwrap();
        assert_eq!(report.added, vec!["Neon".to_owned()]);
        let reasons: Vec<_> = report.problems.iter().map(|p| (p.file.as_str(), p.reason)).collect();
        assert_eq!(reasons, vec![("maps.png", "twice"), ("readme.txt", "unknownName")]);
        let icons: Vec<_> = list(&dir).icon_sets[0].icons.keys().copied().collect();
        assert_eq!(icons, vec!["maps", "settings"]);
        assert!(!dir.join("escape").exists() && !source.join("escape").exists());
        let _ = std::fs::remove_dir_all(&source);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_icon_set_with_no_icons_adds_nothing() {
        let source = scratch_dir("empty-source").join("Nothing");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("logo.png"), grey_png(10)).unwrap();
        let dir = scratch_dir("empty");
        let report = add_icon_set_from_folder(&dir, &source).unwrap();
        assert!(report.added.is_empty());
        assert!(list(&dir).icon_sets.is_empty());
        let _ = std::fs::remove_dir_all(source.parent().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_icon_set_reads_only_the_files_it_takes() {
        let dir = scratch_dir("reads");
        let names = ["movie.mp4", "phone.png", "phone.PNG", "Phone Logo.png", "maps.gif", "maps.webp"];
        let candidates = names.iter().enumerate().map(|(at, name)| (name.to_string(), at)).collect();
        let mut read = Vec::new();
        let report = import_icon_set(&dir, "Reads", candidates, &mut |at| {
            read.push(names[at]);
            Ok(grey_png(40))
        })
        .unwrap();
        assert_eq!(report.added, vec!["Reads".to_owned()]);
        read.sort_unstable();
        assert_eq!(read, vec!["maps.webp", "phone.png"], "only the two icons kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_past_its_limit_is_too_large() {
        let source = scratch_dir("limits").join("Big");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("maps.png"), vec![0u8; ICON_LIMIT as usize + 1]).unwrap();
        std::fs::write(source.join("phone.png"), grey_png(30)).unwrap();
        assert_eq!(read_capped(&source.join("maps.png"), ICON_LIMIT), Err("tooLarge"));
        let dir = scratch_dir("limits-dir");
        let report = add_icon_set_from_folder(&dir, &source).unwrap();
        let reasons: Vec<_> = report.problems.iter().map(|p| (p.file.as_str(), p.reason)).collect();
        assert_eq!(reasons, vec![("maps.png", "tooLarge")]);
        let zip_path = source.parent().unwrap().join("Bomb.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("maps.png", options).unwrap();
        std::io::Write::write_all(&mut zip, &vec![0u8; ICON_LIMIT as usize * 2]).unwrap();
        zip.finish().unwrap();
        assert!(std::fs::metadata(&zip_path).unwrap().len() < ICON_LIMIT, "small packed");
        let report = add_icon_set_from_zip(&scratch_dir("limits-zip"), &zip_path).unwrap();
        let reasons: Vec<_> = report.problems.iter().map(|p| (p.file.as_str(), p.reason)).collect();
        assert_eq!(reasons, vec![("maps.png", "tooLarge")]);
        let _ = std::fs::remove_dir_all(source.parent().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(scratch_dir("limits-zip"));
    }

    #[test]
    fn names_are_kept_plain() {
        assert_eq!(sanitize_name("My: Set?"), "My_ Set_");
        assert_eq!(sanitize_name("  .. "), "Icons");
        assert_eq!(sanitize_name("..\\up"), ".._up");
    }

    #[test]
    fn name_classification_boundaries() {
        assert_eq!(split_extension("a.PNG"), Some(("a", "png".to_owned())));
        assert_eq!(split_extension(".png"), None);
        assert_eq!(split_extension("noext"), None);
        assert_eq!(classify_wallpaper_stem("plain.dark"), ("plain", Appearance::DarkSide));
        assert_eq!(classify_wallpaper_stem("plain.LIGHT"), ("plain", Appearance::LightSide));
        assert_eq!(classify_wallpaper_stem("plain"), ("plain", Appearance::Shared));
        assert_eq!(classify_icon_stem("youtube-music.dark"), Some(("youtubeMusic", Appearance::DarkSide)));
        assert_eq!(classify_icon_stem("unknown"), None);
        assert_eq!(Appearance::Shared.suffix(), "");
        assert_eq!(Appearance::LightSide.slot(), 1);
        assert!(extension_allowed(&ICON_EXTS, "png"));
        assert!(!extension_allowed(&ICON_EXTS, "gif"));
    }
}
