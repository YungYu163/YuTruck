//! 由插件親手掛載畫面模組。
//!
//! 畫面模組封存檔不經遊戲內的 Mod Manager，而是由插件在載入時用
//! 遊戲自己的掛載函數掛進 mod 池，排在最前，因此每個模式都生效、
//! 也不會在 Mod Manager 中出現。遊戲函數不是按某個版本的固定地址
//! 尋找，而是按其程式碼特徵辨認（見 `locate_mount`），所以不同
//! 建置版本也能用；特徵對不上的遊戲一律不碰。
//!
//! 每個遊戲程序只掛載一次（`sdk reload` 不會重掛）。封存檔取自
//! `Documents\YestPlay\yestplay.scs`（由設定程式按玩家自己的遊戲
//! 檔案寫在那裡），在插件載入、遊戲掛載玩家檔案的模組之前掛上，
//! 之後一直留著，換玩家檔案也不消失。若舊版的副本還留在遊戲的
//! `mod` 資料夾，兩個副本會令畫面腳本出現兩份、畫面一啟動遊戲便
//! 停下，所以那種情況下不掛載（安裝時應用程式會把舊副本移走）。
//!
//! 遊戲按池的索引找檔案，而掛載本身不更新索引；遊戲在自己掛載後
//! 會重建索引。單人模式下，玩家檔案的模組在插件之後掛載，重建時
//! 會把我們的封存檔一併納入；但在 TruckersMP 之下，mod 池在插件
//! 載入前已建好索引，之後再無重建，只存在於我們封存檔的檔案
//! （例如畫面的材質）便打不開，畫面一片白。因此掛載後立即按
//! 遊戲自己的做法重建 mod 池索引。

use std::ffi::{CString, c_char, c_void};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
use windows::core::PCWSTR;

use crate::log;
use crate::navigation::Image;

// 遊戲的掛載函數開頭特徵。各已知建置中，函數讀取請求欄位的偏移
// （+0x8、+0x10、+0x0）都相同，所以把這些讀取保留在特徵裡，版面
// 不同的請求便不會誤認；被遮罩的是呼叫目標與全域變數的地址、
// 以及一個跳躍的長度。
const MOUNT_SIGNATURE: &str = "48 89 54 24 10 53 48 81 ec 90 01 00 00 4c 8b 0d ?? ?? ?? ?? 48 8b d9 41 80 39 00 74 ?? 48 8b 41 08 \
                     4c 8d 05 ?? ?? ?? ?? 48 8d 4c 24 50 48 89 44 24 20 33 d2 e8 ?? ?? ?? ?? 48 8b 43 10 48 8d 15 \
                     ?? ?? ?? ?? 8b 0b 4c 8d 8c 24 a8 01 00 00 48 85 c0 c7 44 24 40 ff ff ff ff 4c 8d 44 24 58";
// 按編號取池的函數特徵：其邊界檢查與之後的斷言（行號被遮罩）。
const POOL_SIGNATURE: &str = "48 83 ec 48 48 63 d1 48 3b 15 ?? ?? ?? ?? 73 10 48 8b 05 ?? ?? ?? ?? 48 8b 04 d0 48 83 c4 48 c3 \
                    48 8d 0d ?? ?? ?? ?? e8 ?? ?? ?? ?? 48 89 44 24 30 4c 8d 0d ?? ?? ?? ?? 48 89 54 24 28 48 8d 05 \
                    ?? ?? ?? ?? ba ?? ?? 00 00 48 89 44 24 20";
// 重建池索引的函數在各建置中編譯方式不同，改以它記錄的那行文字
// 定位：持有該文字唯一一次載入的函數，並核對它開頭讀取池內三處
// 偏移（各建置相同）才算認出。
const INDEX_LOG_TEXT: &[u8] = b"[ufs] %s pool: %Iu packs, %Iu files, %Iu dirs\0";
const INDEX_OFFSET_READS: [[u8; 4]; 3] =
    [[0xe8, 0x00, 0x00, 0x00], [0x38, 0x01, 0x00, 0x00], [0x60, 0x01, 0x00, 0x00]];

// 有池索引的遊戲會留下這兩種文字痕跡；兩者皆無的遊戲（例如舊版）
// 沒有池索引，逐個裝置查檔案，掛載後無索引可重建。
const INDEX_MARKERS: [&[u8]; 2] = [INDEX_LOG_TEXT, b"[ufs] disabling pool lookup"];

/// 把特徵文字解析成逐位元組的比對表，`??` 代表任意位元組。
fn parse_signature(text: &str) -> Vec<Option<u8>> {
    let mut bytes: Vec<Option<u8>> = Vec::new();
    for token in text.split_whitespace() {
        bytes.push(u8::from_str_radix(token, 16).ok());
    }
    bytes
}

/// 在遊戲映像中認出的掛載所需函數地址：掛載本身，以及（在有池
/// 索引的遊戲中）按編號取池與重建索引兩個函數。
struct LocatedMount {
    mount_at: usize,
    pool_index: Option<(usize, usize)>,
}

/// 遊戲是否有池索引：兩種文字痕跡有其一即是。
fn has_pool_index(image: &Image) -> bool {
    INDEX_MARKERS.iter().any(|marker| image.constant(marker).is_some())
}

/// 索引重建函數開頭是否讀取池內三處預期偏移。
fn reads_expected_offsets(image: &Image, function_at: usize) -> bool {
    let Some(opening) = image.code_at(function_at, 0x60) else { return false };
    INDEX_OFFSET_READS
        .iter()
        .all(|read| opening.windows(4).any(|window| window == read))
}

/// 在 `image` 中找出掛載所需的一切；每樣都必須恰好認出一處，否則
/// 返回 `None`，該遊戲不碰（包括有池索引卻認不出重建函數的情況）。
fn locate_mount(image: &Image) -> Option<LocatedMount> {
    let mount_at: usize = image.unique_masked(&parse_signature(MOUNT_SIGNATURE))?;
    if !has_pool_index(image) {
        return Some(LocatedMount { mount_at, pool_index: None });
    }
    let pool_at: usize = image.unique_masked(&parse_signature(POOL_SIGNATURE))?;
    let log_text_at: usize = image.constant(INDEX_LOG_TEXT)?;
    let index_at: usize = image.function_start(image.unique_load(log_text_at)?)?;
    reads_expected_offsets(image, index_at)
        .then_some(LocatedMount { mount_at, pool_index: Some((pool_at, index_at)) })
}

// 封存裝置種類（HashFS，否則 zip）、mod 池編號，以及 mod 在池中
// 可有的最高優先級（遊戲把 mod 的優先級限制在 -100000..=99999）。
const DEVICE_KIND_ARCHIVE: u32 = 3;
const MOD_POOL_ID: u32 = 2;
const PRIORITY: i32 = 99_999;

/// 交給遊戲掛載函數的請求，按它讀取的版面排列。
#[repr(C)]
struct MountRequest {
    device_kind: u32,
    pool_id: u32,
    archive_path: *const c_char,
    /// 裝置名稱（無：用遊戲自己的空名稱）。
    device_name: *const c_char,
    first_flag: u8,
    priority: i32,
    second_flag: u8,
    /// 封存裝置必須小於 3，否則遊戲拒絕。
    extra: u32,
}

type GameMountFn = unsafe extern "system" fn(*const MountRequest) -> *mut c_void;
type GamePoolFn = unsafe extern "system" fn(i32) -> *mut c_void;
type GameIndexFn = unsafe extern "system" fn(*mut c_void);

/// 按 SDK 給的遊戲識別碼，返回它在 Documents 中的資料夾名稱。
fn documents_folder_name(game_id: &str) -> Option<&'static str> {
    match game_id {
        "eut2" => Some("Euro Truck Simulator 2"),
        "ats" => Some("American Truck Simulator"),
        _ => None,
    }
}

/// 本遊戲專屬封存檔的候選路徑（由玩家自己的遊戲檔案建置，放在
/// 日誌資料夾的上一層）。
fn archive_candidate(game_id: &str) -> Option<PathBuf> {
    crate::log::log_dir()
        .parent()
        .map(|parent| parent.join(yestplay_shared::mod_file(game_id)))
}

/// 舊版副本在遊戲 `mod` 資料夾中的路徑；遊戲識別碼不明時無從判斷。
fn legacy_copy_path(game_id: &str) -> Option<PathBuf> {
    documents_folder_name(game_id)
        .map(|folder| crate::log::documents_dir().join(folder).join("mod").join("yestplay.scs"))
}

/// 封存檔不存在時，把找過的完整路徑與同層檔案一併寫進日誌，
/// 玩家說「明明在那裡」時便可對照日誌核實。
fn report_missing_archive(candidate: &Option<PathBuf>) {
    let looked: String = candidate
        .as_deref()
        .map_or("no Documents folder".into(), |path| path.display().to_string());
    let beside: Vec<String> = candidate
        .as_deref()
        .and_then(Path::parent)
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    log!("mod mount: no {looked}: nothing mounted (beside it: {beside:?})");
}

/// 本程序是否已掛載過：以程序編號命名的互斥鎖作記號，鎖保持開啟，
/// 記號便與程序同壽。返回 true 代表應就此停手（已掛載或建鎖失敗）。
///
/// # Safety
/// 在遊戲程序內呼叫。
unsafe fn already_mounted_this_process() -> bool {
    // SAFETY: 名稱字串在呼叫期間有效，鎖按設計保持開啟（見上）。
    unsafe {
        let name: Vec<u16> =
            format!("Local\\YestPlay.ModMounted.{}", GetCurrentProcessId())
                .encode_utf16()
                .chain([0])
                .collect();
        CreateMutexW(None, false, PCWSTR(name.as_ptr())).is_err()
            || GetLastError() == ERROR_ALREADY_EXISTS
    }
}

/// 把封存檔掛進 mod 池，返回遊戲交回的裝置指標（空代表被拒）。
/// 路徑改用正斜線（遊戲的寫法），並洩漏保存至程序結束，
/// 因為裝置可能一直持有它。
///
/// # Safety
/// `mount_at` 是在遊戲映像中認出的掛載函數地址，在遊戲主執行緒上呼叫。
unsafe fn mount_archive(
    mount_at: usize,
    archive: &Path,
) -> Option<(*mut c_void, &'static CString)> {
    let text: String = archive.to_string_lossy().replace('\\', "/");
    let Ok(text) = CString::new(text) else { return None };
    let text: &'static CString = Box::leak(Box::new(text));
    let request = MountRequest {
        device_kind: DEVICE_KIND_ARCHIVE,
        pool_id: MOD_POOL_ID,
        archive_path: text.as_ptr(),
        device_name: std::ptr::null(),
        first_flag: 0,
        priority: PRIORITY,
        second_flag: 0,
        extra: 0,
    };
    // SAFETY: 地址由特徵辨認得出，請求按遊戲讀取的版面排列（見上）。
    let device: *mut c_void = unsafe {
        let mount_fn: GameMountFn = std::mem::transmute(mount_at);
        mount_fn(&request)
    };
    Some((device, text))
}

/// 掛載後重建 mod 池索引，做法與遊戲自己掛載後相同。
///
/// # Safety
/// 兩個地址是在遊戲映像中認出的函數，在遊戲主執行緒上呼叫；
/// 剛掛載成功，池必然存在。
unsafe fn rebuild_mod_pool_index(pool_at: usize, index_at: usize) {
    // SAFETY: 地址由特徵辨認得出（見上）。
    unsafe {
        let pool_fn: GamePoolFn = std::mem::transmute(pool_at);
        let index_fn: GameIndexFn = std::mem::transmute(index_at);
        let pool: *mut c_void = pool_fn(MOD_POOL_ID as i32);
        if pool.is_null() {
            log!("mod mount: no mod pool to index");
            return;
        }
        index_fn(pool);
        log!("mod mount: the mod pool's index rebuilt");
    }
}

/// 把畫面模組掛進 `game_id`（SDK 的識別碼）所指的遊戲，每個遊戲
/// 程序只掛一次。
///
/// # Safety
/// 在遊戲主執行緒上，由插件初始化時呼叫。
pub unsafe fn mount(game_id: &str) {
    let candidate: Option<PathBuf> = archive_candidate(game_id);
    let Some(archive) = candidate.clone().filter(|path| path.is_file()) else {
        report_missing_archive(&candidate);
        return;
    };
    if let Some(old) = legacy_copy_path(game_id).filter(|old| old.is_file()) {
        log!("mod mount: WestPlay 1.2's mod is still in {} (two would stop the game): nothing mounted", old.display());
        return;
    }
    // SAFETY: 遊戲自己的模組在程序生命期內一直映射著；認出的地址
    // 都在其中，之後只按其原意呼叫。
    unsafe {
        if already_mounted_this_process() {
            log!("mod mount: already mounted in this game process");
            return;
        }
        let Ok(module) = GetModuleHandleW(None) else { return };
        let base: usize = module.0 as usize;
        let Some(found) = Image::of(base).as_ref().and_then(locate_mount) else {
            log!("mod mount: the game's mount isn't as read (another game version?): nothing mounted");
            return;
        };
        match found.pool_index {
            Some((pool_at, index_at)) => log!(
                "mod mount: the game's mount at +{:#x}, its pools at +{:#x}, their index at +{:#x}",
                found.mount_at - base,
                pool_at - base,
                index_at - base
            ),
            None => log!(
                "mod mount: the game's mount at +{:#x} (its pools have no index)",
                found.mount_at - base
            ),
        }
        // 路徑含 NUL 時無法交給遊戲，直接放棄。
        let Some((device, text)) = mount_archive(found.mount_at, &archive) else { return };
        log!(
            "mod mount: {} into the mod pool at priority {PRIORITY}: {}",
            text.to_string_lossy(),
            if device.is_null() {
                "the game refused it".to_string()
            } else {
                format!("device {:#x}", device as usize)
            }
        );
        if device.is_null() {
            return;
        }
        // 沒有池索引的遊戲無索引可重建。
        let Some((pool_at, index_at)) = found.pool_index else { return };
        rebuild_mod_pool_index(pool_at, index_at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_games_folder_is_known_by_its_id() {
        assert_eq!(documents_folder_name("eut2"), Some("Euro Truck Simulator 2"));
        assert_eq!(documents_folder_name("ats"), Some("American Truck Simulator"));
        assert_eq!(documents_folder_name("other"), None);
        assert_eq!(documents_folder_name(""), None);
    }

    #[test]
    fn signatures_parse_with_wildcards() {
        assert_eq!(parse_signature("48 ?? ec"), vec![Some(0x48), None, Some(0xec)]);
        assert!(parse_signature("").is_empty());
    }

    /// 在 `YESTPLAY_GAME_EXES` 列出的每個遊戲建置（`eurotrucks2.exe`
    /// 路徑，以 `;` 分隔）中認出掛載、池與索引，位置須與已知建置
    /// 讀到的相同：1.61.1.9、1.60.1.7、VR 分支 1.61.1.1009
    /// （同一批函數，地址不同），以及 1.58.1.4（只有掛載，其池
    /// 沒有索引）。
    #[test]
    #[ignore = "needs game executables: YESTPLAY_GAME_EXES"]
    fn finds_the_mount_in_each_game_build() {
        const KNOWN: [(usize, Option<(usize, usize)>); 4] = [
            (0xF17E0, Some((0x153780, 0x158BC0))),
            (0xECB20, Some((0x14F2A0, 0x1546E0))),
            (0xF1A30, Some((0x1539D0, 0x158E10))),
            (0x21BB30, None),
        ];
        let exes = std::env::var("YESTPLAY_GAME_EXES").expect("YESTPLAY_GAME_EXES");
        for exe in exes.split(';').filter(|exe| !exe.is_empty()) {
            let image = crate::navigation::mapped(&std::fs::read(exe).unwrap());
            let base = image.as_ptr() as usize;
            // SAFETY: `image` 按映射好的 PE 映像排布，在搜尋期間有效。
            let found = unsafe { Image::of(base) }
                .as_ref()
                .and_then(locate_mount)
                .map(|found| {
                    (found.mount_at - base, found.pool_index.map(|(pool, index)| (pool - base, index - base)))
                });
            println!("{exe}: {found:x?}");
            let found = found.expect("the mount isn't found");
            if let Some(known) = KNOWN.iter().find(|known| known.0 == found.0) {
                assert_eq!(found, *known);
            }
        }
    }

    #[test]
    fn the_request_is_laid_out_as_the_games_mount_reads_it() {
        assert_eq!(std::mem::offset_of!(MountRequest, device_kind), 0x0);
        assert_eq!(std::mem::offset_of!(MountRequest, pool_id), 0x4);
        assert_eq!(std::mem::offset_of!(MountRequest, archive_path), 0x8);
        assert_eq!(std::mem::offset_of!(MountRequest, device_name), 0x10);
        assert_eq!(std::mem::offset_of!(MountRequest, first_flag), 0x18);
        assert_eq!(std::mem::offset_of!(MountRequest, priority), 0x1C);
        assert_eq!(std::mem::offset_of!(MountRequest, second_flag), 0x20);
        assert_eq!(std::mem::offset_of!(MountRequest, extra), 0x24);
    }
}
