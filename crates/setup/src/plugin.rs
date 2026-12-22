//! 遊戲外掛程式的安裝與移除：外掛檔放在遊戲插件資料夾，
//! 探針程式隨它一同放在旁邊，供外掛在遊戲外尋找要掛鉤的 DirectX 函數。
//!
//! 安裝時先把新檔寫在舊檔旁邊、再整檔移過去，遊戲永遠不會讀到寫一半的檔案。
//! 兩種阻礙要分清：遊戲運行中握著已載入的外掛（先關遊戲），
//! 以及資料夾需要管理員權限（Steam 裝在 Program Files 之下）。
//! 後者會以管理員權限重啟自身、只做那一次複製，Windows 只詢問玩家一次，
//! 其餘工作不帶提升權限。

use std::io;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HSTRING, PCWSTR, w};

use crate::game::Game;

// ---------------------------------------------------------------------------
// 檔名、參數與錯誤碼
// ---------------------------------------------------------------------------

/// 外掛檔名，位於遊戲插件資料夾。
pub const FILE_NAME: &str = "yestplay.dll";
/// 以管理員權限重啟時、只複製外掛的啟動參數。
const INSTALL_FLAG: &str = "--yestplay-install-plugin";
/// 同上，只移除外掛（解除安裝時）。
const REMOVE_FLAG: &str = "--yestplay-remove-plugin";

/// Windows 表示檔案被另一程式握著的錯誤碼（遊戲已載入外掛）。
const SHARING_VIOLATION: i32 = 32;
const LOCK_VIOLATION: i32 = 33;
/// 管理員複製程序的結束碼。
const EXIT_DONE: u32 = 0;
const EXIT_HELD: u32 = 2;
const EXIT_ERROR: u32 = 1;

/// 探針檔名，與外掛檔並排。
const PROBE_NAME: &str = yestplay_shared::probe::FILE_NAME;

/// 無法共用貨車畫面的其他車機應用：以其外掛檔名（小寫）識別，
/// 連同 companion 顯示的名字。
const CONFLICTING_APPS: &[(&str, &str)] = &[
    // YMN One 的外掛會佔用貨車 GPS 畫面，其應用未運行時畫面呈粉紅色，
    // 本外掛的畫面永遠不會出現。
    ("yamandrivebridge.dll", "ymnOne"),
];

// ---------------------------------------------------------------------------
// 型別
// ---------------------------------------------------------------------------

/// 遊戲內已裝外掛與自家外掛的比較結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Missing,
    /// 與自家外掛相同。
    Current,
    /// 另一版本（較舊或較新）。
    Different,
}

/// 外掛無法安裝或移除的原因。
#[derive(Debug)]
pub enum InstallError {
    /// 遊戲運行中握著已載入的外掛；關閉遊戲後即可更換。
    InUse,
    /// 插件資料夾需要管理員權限。
    NeedsAdministrator,
    /// 玩家拒絕了 Windows 的管理員詢問。
    Declined,
    Io(io::Error),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InUse => write!(f, "the game is running: close it to install the plugin"),
            Self::NeedsAdministrator => write!(f, "the game's folder needs administrator rights"),
            Self::Declined => write!(f, "administrator rights weren't given"),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for InstallError {}

impl From<io::Error> for InstallError {
    fn from(error: io::Error) -> Self {
        match error.raw_os_error() {
            Some(SHARING_VIOLATION | LOCK_VIOLATION) => Self::InUse,
            _ if error.kind() == io::ErrorKind::PermissionDenied => Self::NeedsAdministrator,
            _ => Self::Io(error),
        }
    }
}

// ---------------------------------------------------------------------------
// 狀態檢查
// ---------------------------------------------------------------------------

/// 自家外掛旁邊的探針路徑。
fn probe_path_next_to(ours: &Path) -> PathBuf {
    ours.with_file_name(PROBE_NAME)
}

/// 遊戲內外掛與自家外掛（隨程式附帶的檔案）的比較；
/// 附帶探針時，探針亦一併比較（開發建置可能未建探針）。
pub fn state(game: &Game, ours: &Path) -> io::Result<State> {
    let installed = match std::fs::read(game.plugins_dir().join(FILE_NAME)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(State::Missing),
        Err(error) => return Err(error),
    };
    if installed != std::fs::read(ours)? {
        return Ok(State::Different);
    }
    // 舊版清理：改名前的外掛還在，須重裝一次順手移除，否則遊戲會同時載入兩份。 rename-legacy
    if game.plugins_dir().join("westplay.dll").is_file() { // rename-legacy
        return Ok(State::Different);
    }
    let shipped_probe = probe_path_next_to(ours);
    if shipped_probe.is_file()
        && std::fs::read(game.plugins_dir().join(PROBE_NAME)).ok() != Some(std::fs::read(&shipped_probe)?)
    {
        return Ok(State::Different);
    }
    Ok(State::Current)
}

/// 遊戲內已裝的其他衝突車機應用，每個只列一次。
pub fn other_apps(game: &Game) -> Vec<&'static str> {
    scan_other_apps(&game.plugins_dir())
}

/// 掃描插件資料夾，按檔名（不分大小寫）找出衝突應用。
fn scan_other_apps(plugins: &Path) -> Vec<&'static str> {
    let Ok(entries) = std::fs::read_dir(plugins) else { return Vec::new() };
    let present: Vec<String> =
        entries.flatten().map(|entry| entry.file_name().to_string_lossy().to_lowercase()).collect();
    let mut found: Vec<&'static str> = CONFLICTING_APPS
        .iter()
        .filter(|(file, _)| present.iter().any(|name| name == file))
        .map(|(_, app)| *app)
        .collect();
    found.dedup();
    found
}

// ---------------------------------------------------------------------------
// 安裝與移除（本機權限）
// ---------------------------------------------------------------------------

/// 確認目標檔沒有被遊戲握著：以寫入方式開啟探測，
/// 被載入的外掛不容任何人這樣開啟，開啟後立即原樣關閉。
/// 只用附加模式並不足夠，Windows 容許對已載入 DLL 附加寫入。
fn ensure_not_held(target: &Path) -> Result<(), InstallError> {
    if target.exists() {
        std::fs::OpenOptions::new().write(true).open(target)?;
    }
    Ok(())
}

/// 刪除檔案，不存在視同成功；其餘錯誤照常回報。
fn remove_if_present(file: &Path) -> Result<(), InstallError> {
    match std::fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// 把 `from` 整檔換到 `target`：先寫在旁邊的暫存檔、再移過去，
/// 任何時刻都不會出現寫一半的檔案；移動失敗時清走暫存檔。
fn atomic_replace(from: &Path, target: &Path) -> Result<(), InstallError> {
    let mut staging = target.as_os_str().to_owned();
    staging.push(".partial");
    let staging = PathBuf::from(staging);
    std::fs::copy(from, &staging)?;
    if let Err(error) = std::fs::rename(&staging, target) {
        let _ = std::fs::remove_file(&staging);
        return Err(error.into());
    }
    Ok(())
}

/// 把自家外掛裝進遊戲：先寫在旁邊、再移過去。
pub fn install(game: &Game, ours: &Path) -> Result<PathBuf, InstallError> {
    install_into_dir(ours, &game.plugins_dir())
}

/// 把外掛移出遊戲（只動自家檔案與寫一半的暫存檔）。
pub fn uninstall(game: &Game) -> Result<(), InstallError> {
    remove_plugin_files(&game.plugins_dir())
}

/// 從插件資料夾移除外掛、探針及兩者的暫存檔，次序固定。
fn remove_plugin_files(plugins: &Path) -> Result<(), InstallError> {
    let target = plugins.join(FILE_NAME);
    // 先分清「遊戲握著」與「資料夾需權限」，與安裝時同一探測。
    ensure_not_held(&target)?;
    for file in [
        target,
        plugins.join(format!("{FILE_NAME}.partial")),
        plugins.join(PROBE_NAME),
        plugins.join(format!("{PROBE_NAME}.partial")),
        plugins.join("westplay.dll"), // rename-legacy
        plugins.join("westplay-probe.exe"), // rename-legacy
    ] {
        remove_if_present(&file)?;
    }
    Ok(())
}

/// 把外掛（連同探針）裝進指定插件資料夾。
fn install_into_dir(ours: &Path, plugins: &Path) -> Result<PathBuf, InstallError> {
    let target = plugins.join(FILE_NAME);
    // 遊戲握著已載入外掛與資料夾需權限，兩者表面都是「拒絕存取」，
    // 先以寫入開啟探測分清。
    ensure_not_held(&target)?;
    std::fs::create_dir_all(plugins)?;
    // 先放探針，令會執行它的外掛一到步便找得到。
    let shipped_probe = probe_path_next_to(ours);
    if shipped_probe.is_file() {
        atomic_replace(&shipped_probe, &plugins.join(PROBE_NAME))?;
    }
    atomic_replace(ours, &target)?;
    // 舊版清理：改名前的外掛與探針，遊戲運行中握著舊檔時刪不掉，下次安裝再清。 rename-legacy
    for legacy in ["westplay.dll", "westplay-probe.exe"] { // rename-legacy
        let _ = std::fs::remove_file(plugins.join(legacy)); // rename-legacy
    }
    Ok(target)
}

// ---------------------------------------------------------------------------
// 管理員權限路徑
// ---------------------------------------------------------------------------

/// 以管理員權限安裝外掛：以提升權限重啟自身複製，等待完成。
pub fn install_as_administrator(game: &Game, ours: &Path) -> Result<(), InstallError> {
    elevate_and_wait(format!("{INSTALL_FLAG} {} {}", quote_path_arg(ours), quote_path_arg(&game.plugins_dir())))
}

/// 以管理員權限移除外掛，方式同上。
pub fn uninstall_as_administrator(game: &Game) -> Result<(), InstallError> {
    elevate_and_wait(format!("{REMOVE_FLAG} {}", quote_path_arg(&game.plugins_dir())))
}

/// 以管理員權限重啟自身並傳入參數（Windows 詢問玩家），等待其結束，
/// 再按結束碼翻譯結果。
fn elevate_and_wait(arguments: String) -> Result<(), InstallError> {
    let exe = std::env::current_exe()?;
    let (exe, arguments) = (HSTRING::from(exe.as_os_str()), HSTRING::from(arguments));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` 已填妥，字串在呼叫期間保持存活。
    if let Err(error) = unsafe { ShellExecuteExW(&mut info) } {
        return Err(if error.code() == ERROR_CANCELLED.to_hresult() {
            InstallError::Declined
        } else {
            InstallError::Io(io::Error::other(error))
        });
    }
    let mut code = EXIT_ERROR;
    // SAFETY: 程序句柄來自上一步呼叫，只關閉一次。
    unsafe {
        if WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0 {
            let _ = GetExitCodeProcess(info.hProcess, &mut code);
        }
        let _ = CloseHandle(info.hProcess);
    }
    match code {
        EXIT_DONE => Ok(()),
        EXIT_HELD => Err(InstallError::InUse),
        _ => Err(InstallError::Io(io::Error::other("the plugin couldn't be copied or removed"))),
    }
}

/// 供程式入口最先呼叫：若本次啟動是為以管理員權限複製或移除外掛，
/// 做完便回傳結束碼（程式隨即結束）；否則回傳 `None`，照常啟動。
pub fn run_as_administrator_copy(args: &[String]) -> Option<i32> {
    let outcome = match args {
        [_, argument, ours, plugins] if argument == INSTALL_FLAG => {
            install_into_dir(Path::new(ours), Path::new(plugins)).map(|_| ())
        }
        [_, argument, plugins] if argument == REMOVE_FLAG => remove_plugin_files(Path::new(plugins)),
        _ => return None,
    };
    Some(exit_code_for(outcome) as i32)
}

/// 把複製或移除的結果翻譯成結束碼。
fn exit_code_for(outcome: Result<(), InstallError>) -> u32 {
    match outcome {
        Ok(()) => EXIT_DONE,
        Err(InstallError::InUse) => EXIT_HELD,
        Err(_) => EXIT_ERROR,
    }
}

/// 把路徑包成單一命令列參數。
fn quote_path_arg(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{FoundBy, Kind};

    #[test]
    fn finds_other_carplay_apps_by_their_plugin() {
        let (game, _, root) = make_fixture("others");
        let plugins = game.plugins_dir();
        std::fs::create_dir_all(&plugins).unwrap();
        std::fs::write(plugins.join(FILE_NAME), b"ours").unwrap();
        assert!(other_apps(&game).is_empty());
        // 按其安裝程式的命名，不分大小寫。
        std::fs::write(plugins.join("YamanDriveBridge.dll"), b"theirs").unwrap();
        assert_eq!(other_apps(&game), ["ymnOne"]);
        // 沒有插件資料夾：一個都沒有。
        std::fs::remove_dir_all(&plugins).unwrap();
        assert!(other_apps(&game).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    /// 臨時遊戲資料夾，連同旁邊的自家外掛與探針。
    fn make_fixture(name: &str) -> (Game, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("yestplay-plugin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let ours = root.join("ours.dll");
        std::fs::write(&ours, b"the plugin, version 2").unwrap();
        std::fs::write(probe_path_next_to(&ours), b"the probe, version 2").unwrap();
        let game =
            Game { kind: Kind::Ets2, dir: root.join("game"), found_by: FoundBy::Chosen, version: None, dlcs: vec![] };
        (game, ours, root)
    }

    #[test]
    fn installs_replaces_and_takes_out_the_plugin() {
        let (game, ours, root) = make_fixture("cycle");
        assert_eq!(state(&game, &ours).unwrap(), State::Missing);
        let installed = install(&game, &ours).unwrap();
        assert_eq!(installed, game.plugins_dir().join(FILE_NAME));
        assert_eq!(state(&game, &ours).unwrap(), State::Current);
        // 舊版在場：整檔更換。
        std::fs::write(&installed, b"the plugin, version 1").unwrap();
        assert_eq!(state(&game, &ours).unwrap(), State::Different);
        install(&game, &ours).unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), b"the plugin, version 2");
        assert!(!game.plugins_dir().join(format!("{FILE_NAME}.partial")).exists());
        // 探針在旁邊；探針舊了或不見了，外掛便不算現行。
        let probe = game.plugins_dir().join(PROBE_NAME);
        assert_eq!(std::fs::read(&probe).unwrap(), b"the probe, version 2");
        std::fs::write(&probe, b"the probe, version 1").unwrap();
        assert_eq!(state(&game, &ours).unwrap(), State::Different);
        std::fs::remove_file(&probe).unwrap();
        assert_eq!(state(&game, &ours).unwrap(), State::Different);
        install(&game, &ours).unwrap();
        assert_eq!(state(&game, &ours).unwrap(), State::Current);
        uninstall(&game).unwrap();
        assert_eq!(state(&game, &ours).unwrap(), State::Missing);
        assert!(!probe.exists(), "taken out with the plugin");
        uninstall(&game).unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn says_so_while_the_game_holds_the_plugin() {
        use windows::Win32::Foundation::FreeLibrary;
        use windows::Win32::System::LibraryLoader::LoadLibraryW;
        let (game, ours, root) = make_fixture("in-use");
        // 如遊戲載入外掛般載入真 DLL（複製 Windows 自家的小型 version.dll，
        // 改用外掛檔名），檔案鎖代替不了：Windows 容許對已載入 DLL 附加寫入。
        let installed = game.plugins_dir().join(FILE_NAME);
        std::fs::create_dir_all(game.plugins_dir()).unwrap();
        std::fs::copy(r"C:\Windows\System32\version.dll", &installed).unwrap();
        // SAFETY: 系統 DLL 的副本，只為握著檔案而載入，稍後釋放。
        let module = unsafe { LoadLibraryW(&HSTRING::from(installed.as_os_str())) }.unwrap();
        assert!(matches!(install(&game, &ours), Err(InstallError::InUse)));
        assert!(matches!(uninstall(&game), Err(InstallError::InUse) | Err(InstallError::NeedsAdministrator)));
        // SAFETY: 上面載入的模組，只釋放一次。
        unsafe { FreeLibrary(module) }.unwrap();
        install(&game, &ours).unwrap();
        assert_eq!(state(&game, &ours).unwrap(), State::Current);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn copies_as_administrator_only_when_started_for_it() {
        let (game, ours, root) = make_fixture("admin");
        let plugins = game.plugins_dir();
        let args = |argument: &str| {
            vec!["yestplay.exe".into(), argument.into(), ours.display().to_string(), plugins.display().to_string()]
        };
        assert_eq!(run_as_administrator_copy(&["yestplay.exe".into()]), None);
        assert_eq!(run_as_administrator_copy(&args("--something-else")), None);
        assert_eq!(run_as_administrator_copy(&args(INSTALL_FLAG)), Some(0));
        assert_eq!(state(&game, &ours).unwrap(), State::Current);
        let _ = std::fs::remove_dir_all(root);
    }

    // --- 邊界補充 ---

    #[test]
    fn administrator_copy_ignores_wrong_argument_counts() {
        assert_eq!(run_as_administrator_copy(&[]), None);
        assert_eq!(run_as_administrator_copy(&["yestplay.exe".into(), INSTALL_FLAG.into()]), None);
        assert_eq!(
            run_as_administrator_copy(&[
                "yestplay.exe".into(),
                REMOVE_FLAG.into(),
                "plugins".into(),
                "extra".into(),
            ]),
            None
        );
    }

    #[test]
    fn exit_codes_and_quoting_are_stable() {
        assert_eq!(exit_code_for(Ok(())), EXIT_DONE);
        assert_eq!(exit_code_for(Err(InstallError::InUse)), EXIT_HELD);
        assert_eq!(exit_code_for(Err(InstallError::Declined)), EXIT_ERROR);
        assert_eq!(quote_path_arg(Path::new("a b")), "\"a b\"");
        assert_eq!(InstallError::Declined.to_string(), "administrator rights weren't given");
    }

    #[test]
    fn scanning_a_missing_plugins_folder_finds_nothing() {
        let missing = std::env::temp_dir().join(format!("yestplay-plugin-missing-{}", std::process::id()));
        assert!(scan_other_apps(&missing).is_empty());
        assert!(remove_if_present(&missing.join(FILE_NAME)).is_ok());
    }
}
