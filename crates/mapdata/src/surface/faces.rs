//! 模型真正畫出來的部件：每個部件的三角形、它所用材質的說法，以及雙層材質如何靠頂點塗色混合。
//! 材質檔只讀一次便共用；讀不到或格式不合的模型一律當作沒有部件，不讓壞檔拖垮整張地圖。

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::buildings::{unseen_material, visible_pieces};
use crate::files::GameFiles;
use crate::pmd::Pmd;
use crate::pmg::Pmg;
use crate::token::token_to_string;

use super::sort::Rules;

/// 一份材質檔對自己的描述，照檔案所寫，不作推測。
#[derive(Debug, Default)]
pub struct Material {
    /// 引擎效果名稱，例如以 `eut2.dif.spec.weight.weight` 開頭再接 `.rfx` 的那種。
    pub effect: String,
    /// 輪胎接觸面是甚麼物料（例如 `road`、`grass`）；檔案沒寫便是空字串。
    pub substance: String,
    /// 檔案點名的全部貼圖，依出現次序，路徑已對照材質所在資料夾補齊。
    pub textures: Vec<String>,
    /// 不畫出來的材質：碰撞網格、陰影之類。
    pub unseen: bool,
}

/// 模型的一個可見部件，連同它在模型空間的範圍。
pub struct Piece {
    pub part: String,
    pub material: Arc<Material>,
    /// 橫向（x）伸展到哪裡。
    pub box_x: (f32, f32),
    /// 高度（y）伸展到哪裡。
    pub box_y: (f32, f32),
    pub triangles: Vec<[[f32; 3]; 3]>,
    /// 每個三角形三個角的頂點塗色（顏色 alpha，0..1），雙層材質靠它決定混合比例。
    pub paint: Vec<[f32; 3]>,
}

impl Piece {
    /// 把部件的全部內容逐位元餵進 `hasher`（供 `SortedFrom::fingerprint` 用）：
    /// 部件名、材質的實質內容、範圍、三角形與塗色，次序固定。
    pub fn fingerprint_into(&self, hasher: &mut impl std::hash::Hasher) {
        self.part.hash(hasher);
        let material = &*self.material;
        (&material.effect, &material.substance, &material.textures, material.unseen).hash(hasher);
        [self.box_x.0, self.box_x.1, self.box_y.0, self.box_y.1].map(f32::to_bits).hash(hasher);
        self.triangles.len().hash(hasher);
        for triangle in &self.triangles {
            triangle.map(|corner| corner.map(f32::to_bits)).hash(hasher);
        }
        self.paint.len().hash(hasher);
        for painted in &self.paint {
            painted.map(f32::to_bits).hash(hasher);
        }
    }
}

/// 材質快取：同一路徑只讀一次，之後各模型共用同一份。
#[derive(Default)]
pub struct Materials {
    cache_by_path: Mutex<HashMap<String, Arc<Material>>>,
}

impl Materials {
    pub fn get(&self, files: &GameFiles, path: &str) -> Arc<Material> {
        if let Some(cached) = self.lock_cache().get(path) {
            return cached.clone();
        }
        // 讀檔不佔著鎖：兩個執行緒同時未命中便各讀一次，後寫入的留在快取，
        // 但各自拿回自己讀到的那份，內容相同。
        let loaded = Arc::new(load_material(files, path));
        self.lock_cache().insert(path.to_owned(), loaded.clone());
        loaded
    }

    fn lock_cache(&self) -> MutexGuard<'_, HashMap<String, Arc<Material>>> {
        // 曾有執行緒在持鎖時恐慌也不致令快取永久失效：照用裏面的資料。
        self.cache_by_path.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// 在材質文字裏找第一行以任一 `keys` 開頭的行，取它第一對引號裏的值。
fn first_quoted_value<'a>(text: &'a str, keys: &[&str]) -> Option<&'a str> {
    let matching_line = text
        .lines()
        .map(str::trim_start)
        .find(|line| keys.iter().any(|key| line.starts_with(key)))?;
    matching_line.split('"').nth(1)
}

/// 把貼圖路徑對照材質所在資料夾補齊；以 `/` 開頭的本來就是完整路徑。
fn resolve_texture_path(folder: &str, texture: &str) -> String {
    if texture.starts_with('/') {
        texture.to_owned()
    } else {
        format!("{folder}/{texture}")
    }
}

/// 材質文字點名的 `.tobj` 貼圖，依出現次序收集。
fn collect_texture_paths(text: &str, folder: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in text.lines().map(str::trim_start) {
        if !(line.starts_with("source") || line.starts_with("texture")) {
            continue;
        }
        let Some(named) = line.split('"').nth(1) else { continue };
        if named.ends_with(".tobj") {
            paths.push(resolve_texture_path(folder, named));
        }
    }
    paths
}

/// 把一份材質檔的文字拆成 [`Material`]；`folder` 是材質檔所在的資料夾。
fn parse_material_text(text: &str, folder: &str) -> Material {
    Material {
        effect: first_quoted_value(text, &["effect", "material"]).unwrap_or("").to_owned(),
        substance: first_quoted_value(text, &["substance"]).unwrap_or("").to_owned(),
        textures: collect_texture_paths(text, folder),
        unseen: unseen_material(text),
    }
}

fn load_material(files: &GameFiles, path: &str) -> Material {
    let Some(bytes) = files.read(path).ok().flatten() else { return Material::default() };
    let text = String::from_utf8_lossy(&bytes);
    let folder = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    parse_material_text(&text, folder)
}

/// `.pmd` 在名為 `look`（token）的外觀下所用的材質路徑；沒有這個外觀便用第一個。
fn material_paths_for_look(pmd: &[u8], look: u64) -> Vec<String> {
    match Pmd::read(pmd) {
        Some(parsed) => parsed.materials(Some(look)),
        None => Vec::new(),
    }
}

/// 一個外觀對面片排序而言是甚麼，壓成一個數字：看的是材質如何影響排序，不是好不好看。
/// 數字相同的兩個外觀，排序結果相同。
pub fn look_signature(files: &GameFiles, materials: &Materials, rules: &Rules, pmd: &[u8], look: u64) -> u64 {
    let mut digest = std::collections::hash_map::DefaultHasher::new();
    for path in material_paths_for_look(pmd, look) {
        let material = materials.get(files, &path);
        let texture_at = |index: usize| material.textures.get(index).map(String::as_str).unwrap_or("");
        material.effect.hash(&mut digest);
        material.substance.hash(&mut digest);
        material.unseen.hash(&mut digest);
        (material.textures.len() >= 2).hash(&mut digest);
        rules.is_ground(texture_at(0)).hash(&mut digest);
        rules.is_ground(texture_at(1)).hash(&mut digest);
        rules.sidewalk_textures.contains(texture_at(0)).hash(&mut digest);
    }
    digest.finish()
}

/// [`model_pieces_with`]，不額外開啟任何部件。
pub fn model_pieces(
    files: &GameFiles,
    materials: &Materials,
    pmd_path: &str,
    variant: Option<u64>,
    look: u64,
) -> Vec<Piece> {
    model_pieces_with(files, materials, pmd_path, variant, look, &[])
}

/// `.pmd` 旁邊那份 `.pmg` 的路徑：只換檔名結尾，不動路徑中間同名的部分。
fn sibling_geometry_path(pmd_path: &str) -> Option<String> {
    pmd_path.strip_suffix(".pmd").map(|stem| format!("{stem}.pmg"))
}

/// 每個部件屬於哪個 part、以及是否被額外開啟。檔案裏沒有 part 記錄的部件不屬任何 part，
/// 變體便把它們全部顯示。後來的 part 記錄覆蓋先前的指派。
fn assign_parts(model: &Pmg, piece_count: usize, extra: &[u64]) -> (Vec<String>, Vec<bool>) {
    let mut owner_name = vec![String::new(); piece_count];
    let mut forced_on = vec![false; piece_count];
    let part_total = model.part_count().unwrap_or(0);
    for part in (0..part_total).map_while(|index| model.part(index)) {
        let name = part.name.and_then(token_to_string).unwrap_or_default();
        let enabled = part.name.is_some_and(|token| extra.contains(&token));
        for piece in part.pieces.start..part.pieces.end.min(piece_count) {
            owner_name[piece].clone_from(&name);
            forced_on[piece] = enabled;
        }
    }
    (owner_name, forced_on)
}

/// 模型在 `pmd_path` 的可見部件：以 `variant` 顯示（`None` 即全部），或加上 `extra`
/// 額外開啟的 part（token），外觀為 `look`（token）。
pub fn model_pieces_with(
    files: &GameFiles,
    materials: &Materials,
    pmd_path: &str,
    variant: Option<u64>,
    look: u64,
    extra: &[u64],
) -> Vec<Piece> {
    let Some(pmg_path) = sibling_geometry_path(pmd_path) else { return Vec::new() };
    let (Some(pmd), Some(pmg)) = (files.read(pmd_path).ok().flatten(), files.read(&pmg_path).ok().flatten()) else {
        return Vec::new();
    };
    // 必須用它自己的格式讀（[`Pmg`]）：用別種格式讀，部件的計數可以是任何數字
    // （某地圖 mod 的舊模型，0x14：一件的索引讀成十億，三角形一次要求 13 GB，
    // 建置就此結束，某位玩家的個案，2026-11-11）。
    let Some(model) = Pmg::read(&pmg) else { return Vec::new() };
    let shown_by_variant = variant.and_then(|chosen| visible_pieces(&pmd, &pmg, chosen));
    let material_paths = material_paths_for_look(&pmd, look);
    let Some(piece_count) = model.piece_count() else { return Vec::new() };
    let (owner_name, forced_on) = assign_parts(&model, piece_count, extra);

    let mut pieces = Vec::new();
    for index in 0..piece_count {
        // 變體藏起、又沒有被額外開啟的部件不畫。變體清單以外的部件當作顯示。
        let hidden_by_variant =
            shown_by_variant.as_ref().is_some_and(|shown| !shown.get(index).copied().unwrap_or(true));
        if hidden_by_variant && !forced_on[index] {
            continue;
        }
        let Some(piece) = model.piece(index) else { continue };
        let Some(path) = material_paths.get(piece.material) else { continue };
        let material = materials.get(files, path);
        if material.unseen || piece.stride < 12 {
            continue;
        }
        let corner_position = |vertex: usize| model.position(&piece, vertex).unwrap_or([f32::NAN; 3]);
        let corner_alpha = |vertex: usize| model.alpha(&piece, vertex);
        // 索引數目不超過檔案在索引起點之後實際持有的量（損壞的計數可以要求任何數目）。
        let index_total = model.held_indices(&piece);
        let mut triangles = Vec::with_capacity(index_total / 3);
        let mut paint = Vec::with_capacity(index_total / 3);
        for first in (0..index_total).step_by(3) {
            let corner = |offset: usize| model.index(&piece, first + offset).unwrap_or(usize::MAX);
            let (a, b, c) = (corner(0), corner(1), corner(2));
            if a < piece.vertices && b < piece.vertices && c < piece.vertices {
                triangles.push([corner_position(a), corner_position(b), corner_position(c)]);
                paint.push([corner_alpha(a), corner_alpha(b), corner_alpha(c)]);
            }
        }
        let (low, high) = model.bounds(&piece);
        pieces.push(Piece {
            part: owner_name[index].clone(),
            material,
            box_x: (low[0], high[0]),
            box_y: (low[1], high[1]),
            triangles,
            paint,
        });
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_value_takes_first_matching_line_not_first_key() {
        // `material` 行排在 `effect` 行之前，便取它：比的是行出現的次序，不是鍵的次序。
        let text = "  material : \"first\"\n\teffect : \"second\"\n";
        assert_eq!(first_quoted_value(text, &["effect", "material"]), Some("first"));
        assert_eq!(first_quoted_value(text, &["substance"]), None);
    }

    #[test]
    fn quoted_value_needs_a_quote_on_the_matching_line() {
        assert_eq!(first_quoted_value("effect : none\n", &["effect"]), None);
        assert_eq!(first_quoted_value("", &["effect"]), None);
        // 前綴比對：以鍵開頭的行就算，後面接甚麼不理。
        assert_eq!(first_quoted_value("effectual : \"x\"\n", &["effect"]), Some("x"));
    }

    #[test]
    fn texture_paths_keep_order_and_resolve_relative_ones() {
        let text = "source : \"a.tobj\"\ntexture : \"/abs/b.tobj\"\nsource : \"c.dds\"\n\
                    other : \"d.tobj\"\n  texture : \"sub/e.tobj\"\n";
        assert_eq!(
            collect_texture_paths(text, "/mat/road"),
            ["/mat/road/a.tobj", "/abs/b.tobj", "/mat/road/sub/e.tobj"]
        );
        // 材質在根目錄時資料夾是空的，相對路徑仍照樣拼上斜線。
        assert_eq!(resolve_texture_path("", "a.tobj"), "/a.tobj");
    }

    #[test]
    fn parsed_material_defaults_missing_fields_to_empty() {
        let parsed = parse_material_text("substance : \"grass\"\n", "/mat");
        assert_eq!(parsed.effect, "");
        assert_eq!(parsed.substance, "grass");
        assert!(parsed.textures.is_empty());
    }

    #[test]
    fn sibling_geometry_path_only_swaps_the_suffix() {
        assert_eq!(sibling_geometry_path("/a.pmd/model.pmd").as_deref(), Some("/a.pmd/model.pmg"));
        assert_eq!(sibling_geometry_path("/a/model.PMD"), None);
        assert_eq!(sibling_geometry_path(".pmd").as_deref(), Some(".pmg"));
        assert_eq!(sibling_geometry_path("model.pmg"), None);
    }

    #[test]
    fn fingerprint_is_stable_and_sensitive_to_paint() {
        let make = |alpha: f32| Piece {
            part: "body".to_owned(),
            material: Arc::new(Material::default()),
            box_x: (0.0, 1.0),
            box_y: (0.0, 2.0),
            triangles: vec![[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]],
            paint: vec![[alpha, 0.5, 1.0]],
        };
        let digest_of = |piece: &Piece| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            piece.fingerprint_into(&mut hasher);
            hasher.finish()
        };
        assert_eq!(digest_of(&make(0.25)), digest_of(&make(0.25)));
        assert_ne!(digest_of(&make(0.25)), digest_of(&make(0.75)));
    }
}
