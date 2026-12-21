//! 遊戲檔案的疊加層：多個掛載點依序疊放，後掛者同路徑的檔案遮蓋先掛者。
//!
//! 疊放次序即優先次序：本體封存最先，其後是各個 DLC，最後才是玩家模組。
//! 每個掛載點不是遊戲原生的 `.scs` 封存（見 [`crate::archive`]），
//! 就是開發時把封存解開成的資料夾，兩者在這一層的讀法一致：
//! 查詢一律由最上層往下找，第一個有該路徑的掛載點作準。
//!
//! 這一層不解析內容，只負責「去哪裡拿」與「拿不到時怎樣交代」：
//! 讀取失敗即停並指出路徑與出處；讀得懂與否由上層判斷，
//! 判斷為不可用者經 [`GameFiles::note_unread`] 記下，
//! 之後彙總成 [`Unread`] 讓地圖的缺漏有據可查，不再無聲消失。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use crate::archive::{Archive, ArchiveError};
use crate::texture::Texture;

// ---------------------------------------------------------------------------
// 掛載點與錯誤
// ---------------------------------------------------------------------------

/// 一個掛載點：封存檔，或解開封存所得的資料夾。
pub enum Mount {
    Archive(Archive),
    Folder(PathBuf),
}

impl Mount {
    /// 這個掛載點在錯誤訊息與出處查詢中顯示的路徑。
    fn name(&self) -> &Path {
        match self {
            Mount::Archive(archive) => archive.path(),
            Mount::Folder(root) => root,
        }
    }
}

/// 某條遊戲路徑在某個掛載點讀不出來；路徑為空字串時，
/// 代表連掛載點本身也開不了。
#[derive(Debug)]
pub struct FileError {
    pub path: String,
    pub mount: PathBuf,
    pub error: ArchiveError,
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            write!(f, "{}: {}", self.mount.display(), self.error)
        } else {
            write!(f, "{} in {}: {}", self.path, self.mount.display(), self.error)
        }
    }
}

impl std::error::Error for FileError {}

/// 把封存層的錯誤補上路徑與出處，變成這一層對外的錯誤。
fn attribute(path: &str, mount: &Mount, error: ArchiveError) -> FileError {
    FileError { path: path.to_owned(), mount: mount.name().to_owned(), error }
}

// ---------------------------------------------------------------------------
// 遊戲本體的封存清單
// ---------------------------------------------------------------------------

/// 本體封存的掛載次序，DLC 排在其後（見 [`GameFiles::install`]）。
/// 車廂內裝與儀表畫面（`base_vehicle`）、預設設定（`base_cfg`）都在其中。
pub const BASE_ARCHIVES: [&str; 8] =
    ["base", "base_map", "base_share", "base_vehicle", "base_cfg", "core", "def", "locale"];

// ---------------------------------------------------------------------------
// 疊加後的遊戲檔案
// ---------------------------------------------------------------------------

pub struct GameFiles {
    /// 由先至後排列：越後越優先。
    mounts: Vec<Mount>,
    /// 讀不出或看不懂、因而被略過的檔案：路徑對原因說明。
    /// 讀取在多條執行緒並行進行，故以互斥鎖保護；
    /// 用有序映射令彙總輸出按路徑排序、每次一致。
    unread: Mutex<BTreeMap<String, String>>,
}

/// 一幅地圖製作時被迫略過的檔案彙總（見 [`GameFiles::note_unread`]）：
/// 總數，以及按路徑排序最先的幾項（每項含出處與原因）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Unread {
    pub count: usize,
    pub first: Vec<String>,
}

/// [`Unread::first`] 最多列出多少項。
const UNREAD_NAMED: usize = 10;

// ----- 建立 -----

impl GameFiles {
    /// 以現成的掛載點清單建立，次序即優先次序：後者遮蓋前者同路徑的檔案。
    pub fn new(mounts: Vec<Mount>) -> Self {
        Self { mounts, unread: Mutex::default() }
    }

    /// 讀取安裝目錄 `dir`（內含 `base.scs` 的資料夾）：先掛本體封存，
    /// 再按字母次序掛上所有 DLC 封存（`dlc_*.scs`）。
    /// 玩家實際擁有哪幾個 DLC 尚未核對：Steam 只保留已擁有的，
    /// 其他商店未必如此。
    pub fn install(dir: &Path) -> Result<Self, FileError> {
        Self::assemble(dir, ".scs", |path| {
            Archive::open(path).map(Mount::Archive).map_err(|error| FileError {
                path: String::new(),
                mount: path.to_owned(),
                error,
            })
        })
    }

    /// 讀取 `dir` 的遊戲檔案：有封存（安裝目錄，內含 `base.scs`）就用封存，
    /// 否則當作解開後的資料夾處理（見 [`Self::extracted`]）。
    pub fn open(dir: &Path) -> Result<Self, FileError> {
        if dir.join("base.scs").is_file() { Self::install(dir) } else { Self::extracted(dir) }
    }

    /// 讀取解開後的資料夾：每個封存對應一個同名資料夾
    /// （`base/`、`dlc_fr/`……），供開發使用。缺失的本體資料夾直接跳過。
    pub fn extracted(dir: &Path) -> Result<Self, FileError> {
        Self::assemble(dir, "", |path| Ok(Mount::Folder(path.to_owned())))
    }

    /// [`Self::install`] 與 [`Self::extracted`] 共用的組裝步驟：
    /// 本體按 [`BASE_ARCHIVES`] 的次序（不存在的跳過），
    /// DLC 從目錄掃描、按路徑排序後接在其後；
    /// `extension` 為 `.scs` 時找檔案、為空字串時找資料夾，
    /// 每個候選交 `mount` 變成掛載點，任何一個失敗即整體失敗。
    fn assemble(
        dir: &Path,
        extension: &str,
        mount: impl Fn(&Path) -> Result<Mount, FileError>,
    ) -> Result<Self, FileError> {
        let scan_error =
            |error| FileError { path: String::new(), mount: dir.to_owned(), error: ArchiveError::Io(error) };
        let want_dirs = extension.is_empty();
        let mut dlcs: Vec<PathBuf> = std::fs::read_dir(dir)
            .map_err(scan_error)?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else { return false };
                let right_kind = if want_dirs { path.is_dir() } else { path.is_file() };
                name.starts_with("dlc_") && name.ends_with(extension) && right_kind
            })
            .collect();
        dlcs.sort();
        let base = BASE_ARCHIVES
            .iter()
            .map(|name| dir.join(format!("{name}{extension}")))
            .filter(|path| path.exists());
        let mounts = base.chain(dlcs).map(|path| mount(&path)).collect::<Result<Vec<_>, _>>()?;
        Ok(Self::new(mounts))
    }

    /// 在所有掛載點之上再疊一個（玩家模組）：其檔案遮蓋下方同路徑者。
    pub fn mount(&mut self, mount: Mount) {
        self.mounts.push(mount);
    }

    /// 全部掛載點，由先至後。
    pub fn mounts(&self) -> &[Mount] {
        &self.mounts
    }
}

// ----- 略過記錄 -----

impl GameFiles {
    /// 記下 `path` 讀不出或看不懂（原因 `why`），其內容將被略過：
    /// 例如一份定義、一個 prefab 的描述檔。從前這類檔案被無聲跳過，
    /// 模組的道路外觀或路口消失也無從得知。
    /// 同一路徑只記第一次的原因。
    pub fn note_unread(&self, path: &str, why: &dyn fmt::Display) {
        let from = self.source(path).map_or_else(|| "?".to_owned(), |mount| mount.display().to_string());
        self.lock_unread().entry(path.to_owned()).or_insert_with(|| format!("{path} in {from}: {why}"));
    }

    /// 至今記下的略過彙總（見 [`Self::note_unread`]）。
    pub fn unread(&self) -> Unread {
        let unread = self.lock_unread();
        Unread { count: unread.len(), first: unread.values().take(UNREAD_NAMED).cloned().collect() }
    }

    /// 鎖定略過記錄；鎖若因其他執行緒恐慌而中毒，仍取回內容繼續，
    /// 記錄本身不值得令整幅地圖失敗。
    fn lock_unread(&self) -> MutexGuard<'_, BTreeMap<String, String>> {
        self.unread.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

// ----- 出處查詢 -----

impl GameFiles {
    /// `path` 實際由哪個掛載點供應（有此路徑的最上層者：
    /// 封存的路徑或資料夾的路徑），令看不懂的檔案能指出它來自哪個模組。
    pub fn source(&self, path: &str) -> Option<&Path> {
        self.topmost_index(path).map(|index| self.mounts[index].name())
    }

    /// `paths` 一組之中，最高一條由哪個掛載點供應
    /// （有其中任何一條的最上層者）：即遮蓋其餘各條的那一個。
    /// 例如模組只帶來 sector 的 `.base`、遊戲留有 `.data`，
    /// 配對出錯時應歸咎模組而非遊戲的 `.data`。
    pub fn topmost_source(&self, paths: &[&str]) -> Option<&Path> {
        paths
            .iter()
            .filter_map(|path| self.topmost_index(path))
            .max()
            .map(|index| self.mounts[index].name())
    }

    /// 有 `path` 的最上層掛載點在清單中的位置。
    fn topmost_index(&self, path: &str) -> Option<usize> {
        self.mounts.iter().rposition(|mount| match mount {
            Mount::Archive(archive) => archive.contains(path),
            Mount::Folder(root) => folder_join(root, path).is_file(),
        })
    }
}

// ----- 讀取 -----

/// 遊戲路徑在資料夾掛載點內的實際位置：開頭的斜線不算路徑的一部分。
fn folder_join(root: &Path, path: &str) -> PathBuf {
    root.join(path.trim_start_matches('/'))
}

impl GameFiles {
    /// 讀取遊戲路徑，例如 `/def/world/road_look.sii`（開頭斜線可有可無）：
    /// 由有此路徑的最上層掛載點供應；哪裡都沒有則為 `None`。
    /// 上層讀取失敗即報錯，不會退而求其次讀下層的舊檔。
    pub fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        self.read_topmost(path, read_from_mount)
    }

    /// 紋理的最高層原始資料（見 [`crate::archive::Archive::read_texture_top`]），
    /// 由有此路徑的最上層封存供應。資料夾掛載點不參與：
    /// 在解開的資料夾裡，`.tobj` 旁邊的 `.dds` 才是圖像本身。
    pub fn read_texture_top(&self, path: &str) -> Result<Option<crate::archive::RawTexture>, FileError> {
        for mount in self.mounts.iter().rev() {
            if let Mount::Archive(archive) = mount
                && archive.contains(path)
            {
                return archive.read_texture_top(path).map_err(|error| attribute(path, mount, error));
            }
        }
        Ok(None)
    }

    /// 讀取紋理（`.tobj` 路徑），由有此路徑的最上層掛載點供應：
    /// 封存取其紋理條目，資料夾則取 `.tobj` 旁邊同名的 `.dds`。
    pub fn read_texture(&self, path: &str) -> Result<Option<Texture>, FileError> {
        self.read_topmost(path, texture_from_mount)
    }

    /// 由最上層往下逐個掛載點嘗試 `fetch`：
    /// 第一個交出內容者作準，全部沒有則為 `None`，任何一個出錯即停。
    fn read_topmost<T>(
        &self,
        path: &str,
        fetch: impl Fn(&Mount, &str) -> Result<Option<T>, ArchiveError>,
    ) -> Result<Option<T>, FileError> {
        for mount in self.mounts.iter().rev() {
            match fetch(mount, path) {
                Ok(Some(found)) => return Ok(Some(found)),
                Ok(None) => {}
                Err(error) => return Err(attribute(path, mount, error)),
            }
        }
        Ok(None)
    }
}

/// 從單一掛載點讀普通檔案：封存按路徑查條目；
/// 資料夾直接讀檔，檔案不存在、或該位置是個資料夾，都視為「這裡沒有」。
fn read_from_mount(mount: &Mount, path: &str) -> Result<Option<Vec<u8>>, ArchiveError> {
    match mount {
        Mount::Archive(archive) => archive.read(path),
        Mount::Folder(root) => {
            let target = folder_join(root, path);
            match std::fs::read(&target) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(_) if target.is_dir() => Ok(None),
                Err(error) => Err(ArchiveError::Io(error)),
            }
        }
    }
}

/// 從單一掛載點讀紋理：封存須先確認有此路徑才讀其紋理條目，
/// 沒有就交回 `None` 讓下層供應；資料夾讀 `.tobj` 旁的 `.dds` 並解碼。
fn texture_from_mount(mount: &Mount, path: &str) -> Result<Option<Texture>, ArchiveError> {
    match mount {
        Mount::Archive(archive) if archive.contains(path) => archive.read_texture(path),
        Mount::Archive(_) => Ok(None),
        Mount::Folder(root) => {
            let dds = folder_join(root, path).with_extension("dds");
            match std::fs::read(&dds) {
                Ok(bytes) => Texture::from_dds(&bytes)
                    .map(Some)
                    .map_err(|what| ArchiveError::Unsupported { hash: 0, what }),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(ArchiveError::Io(error)),
            }
        }
    }
}

// ----- 目錄清單 -----

impl GameFiles {
    /// 遊戲目錄正下方檔案的名字，跨所有掛載點合併、去重、排序。
    pub fn list(&self, dir: &str) -> Result<Vec<String>, FileError> {
        self.child_names(dir, false)
    }

    /// 遊戲目錄正下方子目錄的名字，跨所有掛載點合併、去重、排序。
    pub fn dirs(&self, dir: &str) -> Result<Vec<String>, FileError> {
        self.child_names(dir, true)
    }

    /// [`Self::list`] 與 [`Self::dirs`] 共用：逐個掛載點收集名字入有序集合。
    /// 封存的清單讀不出即報錯；資料夾不存在或讀不了則當作沒有貢獻。
    fn child_names(&self, dir: &str, want_dirs: bool) -> Result<Vec<String>, FileError> {
        let mut names = BTreeSet::new();
        for mount in &self.mounts {
            match mount {
                Mount::Archive(archive) => {
                    let listing = archive.list(dir).map_err(|error| attribute(dir, mount, error))?;
                    if let Some(listing) = listing {
                        names.extend(if want_dirs { listing.dirs } else { listing.files });
                    }
                }
                Mount::Folder(root) => {
                    let Ok(entries) = std::fs::read_dir(folder_join(root, dir)) else { continue };
                    for entry in entries.flatten() {
                        let matches = entry
                            .file_type()
                            .is_ok_and(|kind| if want_dirs { kind.is_dir() } else { kind.is_file() });
                        if matches {
                            names.insert(entry.file_name().to_string_lossy().into_owned());
                        }
                    }
                }
            }
        }
        Ok(names.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TempDir;

    #[test]
    fn names_the_mount_a_path_is_read_from() {
        let (game, a_mod) = (TempDir::new(), TempDir::new());
        for (root, file) in
            [(&game.path, "map/europe/sec+0011+0001.base"), (&a_mod.path, "map/europe/sec+0011+0001.base")]
        {
            std::fs::create_dir_all(root.join("map/europe")).unwrap();
            std::fs::write(root.join(file), b"sector").unwrap();
        }
        std::fs::write(game.path.join("map/europe/sec+0000+0000.base"), b"sector").unwrap();
        let files = GameFiles::new(vec![Mount::Folder(game.path.clone()), Mount::Folder(a_mod.path.clone())]);
        // 模組自帶的 sector 來自模組；模組沒碰的，來自遊戲本體。
        assert_eq!(files.source("/map/europe/sec+0011+0001.base"), Some(a_mod.path.as_path()));
        assert_eq!(files.source("map/europe/sec+0000+0000.base"), Some(game.path.as_path()));
        assert_eq!(files.source("map/europe/sec+0099+0099.base"), None);
    }

    #[test]
    fn names_the_mount_that_overrides_the_others_of_a_pair() {
        // 遊戲同時有 sector 的 .base 與 .data，模組只帶來自己的 .base：
        // 配對的錯誤曾被歸咎於 .data 的出處（遊戲本體），
        // 結果沒有模組被排除、地圖整幅失敗。
        let (game, a_mod) = (TempDir::new(), TempDir::new());
        for root in [&game.path, &a_mod.path] {
            std::fs::create_dir_all(root.join("map/europe")).unwrap();
        }
        for file in ["map/europe/sec+0001+0001.base", "map/europe/sec+0001+0001.data"] {
            std::fs::write(game.path.join(file), b"game").unwrap();
        }
        std::fs::write(a_mod.path.join("map/europe/sec+0001+0001.base"), b"mod").unwrap();
        let files = GameFiles::new(vec![Mount::Folder(game.path.clone()), Mount::Folder(a_mod.path.clone())]);
        let pair = ["map/europe/sec+0001+0001.base", "map/europe/sec+0001+0001.data"];
        assert_eq!(files.source(pair[1]), Some(game.path.as_path()), "the .data alone: the game's");
        assert_eq!(files.topmost_source(&pair), Some(a_mod.path.as_path()), "the pair: the mod's, over it");
        // 反過來模組只帶來 .data，以及兩者都只有遊戲本體有。
        std::fs::remove_file(a_mod.path.join(pair[0])).unwrap();
        std::fs::write(a_mod.path.join(pair[1]), b"mod").unwrap();
        assert_eq!(files.topmost_source(&pair), Some(a_mod.path.as_path()));
        std::fs::remove_file(a_mod.path.join(pair[1])).unwrap();
        assert_eq!(files.topmost_source(&pair), Some(game.path.as_path()));
        assert_eq!(files.topmost_source(&["map/europe/none.base"]), None);
    }

    // ----- 差分測試：以獨立寫法核對疊加語意 -----

    /// 差分：讀取結果應與「由上而下第一個有檔者」的手算答案一致，
    /// 且開頭斜線有無不影響結果；目錄路徑與缺失路徑同為 `None`。
    #[test]
    fn overlay_read_matches_topmost_first_expectation() {
        let (lower, upper) = (TempDir::new(), TempDir::new());
        for (root, body) in [(&lower.path, &b"lower"[..]), (&upper.path, &b"upper"[..])] {
            std::fs::create_dir_all(root.join("def")).unwrap();
            std::fs::write(root.join("def/shared.sii"), body).unwrap();
        }
        std::fs::write(lower.path.join("def/only_lower.sii"), b"base").unwrap();
        let files = GameFiles::new(vec![Mount::Folder(lower.path.clone()), Mount::Folder(upper.path.clone())]);
        for spelling in ["def/shared.sii", "/def/shared.sii", "//def/shared.sii"] {
            assert_eq!(files.read(spelling).unwrap().as_deref(), Some(&b"upper"[..]), "{spelling}");
        }
        assert_eq!(files.read("def/only_lower.sii").unwrap().as_deref(), Some(&b"base"[..]));
        assert_eq!(files.read("def").unwrap(), None);
        assert_eq!(files.read("def/missing.sii").unwrap(), None);
        // 再疊一層空資料夾不改變任何結果；疊上新檔則即時遮蓋。
        let mut files = files;
        let top = TempDir::new();
        files.mount(Mount::Folder(top.path.clone()));
        assert_eq!(files.read("def/shared.sii").unwrap().as_deref(), Some(&b"upper"[..]));
        std::fs::create_dir_all(top.path.join("def")).unwrap();
        std::fs::write(top.path.join("def/shared.sii"), b"top").unwrap();
        assert_eq!(files.read("def/shared.sii").unwrap().as_deref(), Some(&b"top"[..]));
        assert_eq!(files.mounts().len(), 3);
    }

    /// 差分：`list` 與 `dirs` 應恰好把子項分成檔案與目錄兩堆，
    /// 跨層同名只出現一次，輸出排序與手算集合一致。
    #[test]
    fn listing_partitions_children_across_mounts() {
        let (lower, upper) = (TempDir::new(), TempDir::new());
        std::fs::create_dir_all(lower.path.join("map/europe")).unwrap();
        std::fs::create_dir_all(lower.path.join("map/asia")).unwrap();
        std::fs::write(lower.path.join("map/a.base"), b"x").unwrap();
        std::fs::write(lower.path.join("map/shared.base"), b"x").unwrap();
        std::fs::create_dir_all(upper.path.join("map/europe")).unwrap();
        std::fs::create_dir_all(upper.path.join("map/africa")).unwrap();
        std::fs::write(upper.path.join("map/shared.base"), b"y").unwrap();
        std::fs::write(upper.path.join("map/z.base"), b"y").unwrap();
        let files = GameFiles::new(vec![Mount::Folder(lower.path.clone()), Mount::Folder(upper.path.clone())]);
        assert_eq!(files.list("map").unwrap(), ["a.base", "shared.base", "z.base"]);
        assert_eq!(files.dirs("/map").unwrap(), ["africa", "asia", "europe"]);
        assert_eq!(files.list("nowhere").unwrap(), Vec::<String>::new());
        assert_eq!(files.dirs("nowhere").unwrap(), Vec::<String>::new());
    }

    /// 差分：略過記錄按路徑排序、同一路徑只留首個原因、
    /// 彙總只列最先十項但總數照計；無出處者以問號標示。
    #[test]
    fn unread_summary_is_sorted_capped_and_first_wins() {
        let root = TempDir::new();
        std::fs::create_dir_all(root.path.join("def")).unwrap();
        std::fs::write(root.path.join("def/known.sii"), b"x").unwrap();
        let files = GameFiles::new(vec![Mount::Folder(root.path.clone())]);
        files.note_unread("def/known.sii", &"first reason");
        files.note_unread("def/known.sii", &"second reason");
        for index in (0..12).rev() {
            files.note_unread(&format!("def/p{index:02}.sii"), &"broken");
        }
        let summary = files.unread();
        assert_eq!(summary.count, 13);
        assert_eq!(summary.first.len(), UNREAD_NAMED);
        let mut sorted = summary.first.clone();
        sorted.sort();
        assert_eq!(summary.first, sorted);
        assert!(summary.first[0].contains("def/known.sii"));
        assert!(summary.first[0].contains("first reason"));
        assert!(summary.first[1].contains("in ?: broken"), "{}", summary.first[1]);
    }

    /// 差分：本體清單次序與內容逐項核對；空目錄以三種入口開啟
    /// 都得到零掛載點，錯誤訊息格式與規格一致。
    #[test]
    fn base_order_empty_install_and_error_wording() {
        assert_eq!(
            BASE_ARCHIVES,
            ["base", "base_map", "base_share", "base_vehicle", "base_cfg", "core", "def", "locale"]
        );
        let empty = TempDir::new();
        assert_eq!(GameFiles::install(&empty.path).unwrap().mounts().len(), 0);
        assert_eq!(GameFiles::extracted(&empty.path).unwrap().mounts().len(), 0);
        assert_eq!(GameFiles::open(&empty.path).unwrap().mounts().len(), 0);
        let missing = empty.path.join("no-such-dir");
        assert!(GameFiles::install(&missing).is_err());
        let opened = FileError { path: String::new(), mount: PathBuf::from("base.scs"), error: ArchiveError::NotHashFs };
        assert_eq!(opened.to_string(), "base.scs: neither a HashFS archive nor a zip");
        let inside =
            FileError { path: "def/x.sii".into(), mount: PathBuf::from("mod.scs"), error: ArchiveError::NotHashFs };
        assert_eq!(inside.to_string(), "def/x.sii in mod.scs: neither a HashFS archive nor a zip");
    }
}
