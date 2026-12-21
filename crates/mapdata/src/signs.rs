//! 道路編號牌的圖集：遊戲以地圖覆蓋物標示編號，牌面本身（形狀、配色、
//! 字樣如 A1(M)、AP-7）只存在於遊戲自帶的圖像裡，名稱本身看不出來。
//! 因此把地圖實際用到的牌面從玩家遊戲檔案讀出、裁切，拼成一張
//! MapLibre 格式的 sprite（PNG 加 JSON 索引）交給頁面；圖像不隨產品出貨。

use std::collections::BTreeSet;

use serde_json::{Map as JsonMap, Value, json};

use crate::files::GameFiles;
use crate::sector::ItemData;
use crate::texture::Texture;
use crate::token::token_to_string;
use crate::world::Map;

/// 與編號牌共用同一種覆蓋物、但並非編號牌的圖示：收費站、邊境、
// 地磅站與採石場，它們的圖是遮罩而非牌面。
const MASK_ICONS: [&str; 4] = ["toll_ico", "border_ico", "weigh_ico", "quarry"];

/// 圖集寬度（像素）；牌面逐行橫排，相鄰之間留一像素，縮放繪製時
/// 不會互相滲色。
const ATLAS_WIDTH: u32 = 1024;
const TILE_GAP: u32 = 1;
/// 畫面上以一半尺寸顯示（CSS 像素）：64 像素的牌顯示為 32，
/// 在駕駛室螢幕上依然銳利。
const DISPLAY_RATIO: u32 = 2;

/// 某覆蓋物若是道路編號牌，回傳牌名；否則 `None`。
pub fn road_sign(item: &ItemData) -> Option<String> {
    let ItemData::MapOverlay { flags, kind: 0, icon, .. } = item else { return None };
    if flags.hidden || flags.secret {
        return None;
    }
    let name = token_to_string(*icon)?;
    (!name.is_empty() && !MASK_ICONS.contains(&name.as_str())).then_some(name)
}

/// 整張地圖顯示的全部編號牌（已排序、去重）。
pub fn road_signs(map: &Map) -> BTreeSet<String> {
    map.items.iter().filter_map(|item| road_sign(&item.data)).collect()
}

/// 一張拼好的圖集：PNG、索引（MapLibre sprite JSON），以及成功
/// 讀入圖像的牌名集合。
pub struct Sprite {
    pub png: Vec<u8>,
    pub index: Value,
    pub signs: BTreeSet<String>,
}

/// 單張牌面在遊戲檔案中的路徑。
fn sign_texture_path(sign: &str) -> String {
    format!("/material/ui/map/road/road_{sign}.tobj")
}

/// 讀取並裁切一張牌面；讀不到或裁不出來都算缺失。
fn load_sign_image(files: &GameFiles, sign: &String) -> Option<(String, Texture)> {
    match files.read_texture(&sign_texture_path(sign)) {
        Ok(Some(texture)) => texture.cropped().map(|cropped| (sign.clone(), cropped)),
        _ => None,
    }
}

/// 為 `signs` 製作圖集：逐張從遊戲讀圖並裁切。讀不到的牌不入圖集，
/// 其名稱另外以 `missing` 回報（第二個回傳值）。
pub fn sprite(files: &GameFiles, signs: &BTreeSet<String>) -> (Sprite, Vec<String>) {
    // 讀圖與裁切交給建置執行緒並行做（逐張串行時表面工作閒置、
    // CPU 利用率明顯下跌），但結果仍按牌名順序回收，
    // 保證圖集逐位元組與串行版本相同。
    let names: Vec<&String> = signs.iter().collect();
    let loaded = crate::threads::in_order_telling(
        &names,
        1,
        |sign| load_sign_image(files, sign),
        &mut |_| {},
    );
    let mut images = Vec::new();
    let mut missing = Vec::new();
    for (sign, image) in names.iter().zip(loaded) {
        match image {
            Some(image) => images.push(image),
            None => missing.push((*sign).clone()),
        }
    }
    (assemble_sheet(images), missing)
}

/// 快取鍵：已排序牌名的雜湊，十六進位補零。
fn cache_key(signs: &BTreeSet<String>) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    for sign in signs {
        sign.hash(&mut hasher);
    }
    format!("signs-{:016x}", hasher.finish())
}

/// 快取三件套的路徑：圖、索引、缺失名單。
fn cache_paths(cache: &std::path::Path, key: &str) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    (
        cache.join(format!("{key}.png")),
        cache.join(format!("{key}.json")),
        cache.join(format!("{key}.missing.json")),
    )
}

/// 嘗試從快取還原圖集；三件套任一缺失或損壞便整組放棄。
fn restore_cached(
    signs: &BTreeSet<String>,
    png_path: &std::path::Path,
    index_path: &std::path::Path,
    missing_path: &std::path::Path,
) -> Option<(Sprite, Vec<String>)> {
    let (png, index, missing) = match (
        std::fs::read(png_path),
        std::fs::read(index_path)
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).map_err(std::io::Error::other)),
        std::fs::read(missing_path)
            .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).map_err(std::io::Error::other)),
    ) {
        (Ok(png), Ok(index), Ok(missing)) => (png, index, missing),
        _ => return None,
    };
    let present: BTreeSet<String> = signs.iter().filter(|sign| !missing.contains(sign)).cloned().collect();
    Some((Sprite { png, index, signs: present }, missing))
}

/// 把剛做好的圖集寫入快取；寫入失敗不影響本次結果。
fn store_cached(
    cache: &std::path::Path,
    png_path: &std::path::Path,
    index_path: &std::path::Path,
    missing_path: &std::path::Path,
    sheet: &Sprite,
    missing: &[String],
) {
    if std::fs::create_dir_all(cache).is_ok() {
        let _ = std::fs::write(png_path, &sheet.png);
        if let Ok(index) = serde_json::to_vec(&sheet.index) {
            let _ = std::fs::write(index_path, index);
        }
        if let Ok(missing_json) = serde_json::to_vec(&missing) {
            let _ = std::fs::write(missing_path, missing_json);
        }
    }
}

/// 跨玩家檔案共用的圖集：牌名集合完全相同的地圖（例如先建 ProMods、
/// 後建原版，集合須恰好一致才算相同）直接重用先前建好的圖集，
/// 不必重讀每張牌面。快取放在地圖旁的 `<maps>/shared-cache/`；
/// 遊戲更新改了牌面圖案後，刪掉快取即可重建。
pub fn sprite_shared(files: &GameFiles, signs: &BTreeSet<String>, cache: Option<&std::path::Path>) -> (Sprite, Vec<String>) {
    let Some(cache) = cache else { return sprite(files, signs) };
    let key = cache_key(signs);
    let (png_path, index_path, missing_path) = cache_paths(cache, &key);
    if let Some(restored) = restore_cached(signs, &png_path, &index_path, &missing_path) {
        return restored;
    }
    let (sheet, missing) = sprite(files, signs);
    store_cached(cache, &png_path, &index_path, &missing_path, &sheet, &missing);
    (sheet, missing)
}

/// 排版結果：每張圖的左上角位置，以及圖集的實際寬高。
struct SheetLayout {
    places: Vec<(u32, u32)>,
    width: u32,
    height: u32,
}

/// 逐行排版：由左至右放，放不下便換行；行高取該行最高的一張。
/// 圖集寬取 [`ATLAS_WIDTH`] 與最寬一張圖的較大者——比圖集還寬的圖
/// 若硬塞，會壓到下一行甚至超出圖集尾端。
fn lay_out_rows(images: &[(String, Texture)]) -> SheetLayout {
    let width = images.iter().map(|(_, image)| image.width).max().unwrap_or(0).max(ATLAS_WIDTH);
    let mut places = Vec::with_capacity(images.len());
    let (mut x, mut y, mut row_height) = (0, 0, 0);
    for (_, image) in images {
        if x + image.width > width {
            (x, y, row_height) = (0, y + row_height + TILE_GAP, 0);
        }
        places.push((x, y));
        x += image.width + TILE_GAP;
        row_height = row_height.max(image.height);
    }
    SheetLayout { places, width, height: (y + row_height).max(1) }
}

/// 把一張圖的像素逐行複製進圖集的指定位置。
fn blit(sheet: &mut Texture, sheet_width: u32, image: &Texture, at: (u32, u32)) {
    let (x, y) = at;
    for row in 0..image.height {
        let from = (row * image.width * 4) as usize;
        let to = (((y + row) * sheet_width + x) * 4) as usize;
        let length = (image.width * 4) as usize;
        sheet.rgba[to..to + length].copy_from_slice(&image.rgba[from..from + length]);
    }
}

/// 把牌面拼成圖集：先按高度由高至低排（同高按名稱，保證結果穩定），
/// 再逐行橫排。
fn assemble_sheet(mut images: Vec<(String, Texture)>) -> Sprite {
    images.sort_by(|a, b| b.1.height.cmp(&a.1.height).then_with(|| a.0.cmp(&b.0)));
    let layout = lay_out_rows(&images);
    let mut sheet = Texture {
        width: layout.width,
        height: layout.height,
        rgba: vec![0; (layout.width * layout.height * 4) as usize],
    };
    let mut index = JsonMap::new();
    for ((name, image), &place) in images.iter().zip(&layout.places) {
        blit(&mut sheet, layout.width, image, place);
        index.insert(
            name.clone(),
            json!({ "x": place.0, "y": place.1, "width": image.width, "height": image.height, "pixelRatio": DISPLAY_RATIO }),
        );
    }
    let signs = images.into_iter().map(|(name, _)| name).collect();
    Sprite { png: sheet.png(), index: Value::Object(index), signs }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_image(width: u32, height: u32) -> Texture {
        Texture { width, height, rgba: vec![255; (width * height * 4) as usize] }
    }

    /// 比圖集寬的圖會把圖集撐寬：整張完整放下，其餘照舊排版。
    #[test]
    fn an_image_wider_than_the_sheet_widens_it() {
        let mut wide = solid_image(ATLAS_WIDTH + 200, 3);
        wide.rgba.iter_mut().skip(3).step_by(4).for_each(|alpha| *alpha = 7);
        let sprite = assemble_sheet(vec![("wide".into(), wide), ("b".into(), solid_image(30, 2))]);
        assert_eq!(sprite.index["wide"]["x"], json!(0));
        assert_eq!(sprite.index["wide"]["width"], json!(ATLAS_WIDTH + 200));
        assert_eq!(sprite.index["b"]["y"], json!(4), "on the next row");
        let png = &sprite.png;
        let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
        assert_eq!(width, ATLAS_WIDTH + 200);
    }

    #[test]
    fn packs_images_in_rows_apart_and_indexes_them() {
        let wide = ATLAS_WIDTH - 10;
        let sprite = assemble_sheet(vec![
            ("a".into(), solid_image(wide, 20)),
            ("b".into(), solid_image(30, 10)),
            ("c".into(), solid_image(5, 30)),
        ]);
        // 最高先排：c，a 貼在其旁（5 + 1 + wide 恰好塞得下），b 換行。
        assert_eq!(sprite.index["c"]["x"], 0);
        assert_eq!(sprite.index["a"]["x"], 6);
        assert_eq!(sprite.index["b"]["y"], 31);
        assert_eq!(sprite.index["b"]["pixelRatio"], DISPLAY_RATIO);
        assert_eq!(sprite.signs.len(), 3);
    }

    #[test]
    fn an_empty_sheet_is_still_a_valid_image() {
        let sprite = assemble_sheet(Vec::new());
        assert!(sprite.signs.is_empty());
        assert_eq!(sprite.index, json!({}));
        assert!(!sprite.png.is_empty());
    }
}
