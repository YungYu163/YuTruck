//! 地圖建置的程序管理：每張地圖交給獨立的建置程序 `westplay-maps.exe`
//! （westplay_setup::map_builder）去做——為該張地圖啟動它、經標準輸入告訴它建甚麼、
//! 經標準輸出聽它回報進度與結果。建置程序被綁進一個 Windows job 物件：本程式最後
//! 一個 job 控制代碼消失（正常結束或崩潰）時，job 內的一切一併結束，建置程序不會
//! 獨自留下繼續跑。它在標準錯誤說的話（panic、原生崩潰）寫入本程式日誌；建置程序
//! 沒交代結果就結束，只算該張地圖失敗，其餘地圖照常建置。
//!
//! 沒有建置程序可用時（尚未建置它的開發版本），地圖改在本程式自己的程序內建置，
//! 如 2.2.2 之前一樣；兩條路徑都用 Windows 的配置器（快速模式的 mimalloc 除外，
//! 見下）。

use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use westplay_setup::map_builder::{self, ALLOCATOR_VARIABLE, Failure, MIMALLOC, Request, Said};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::Threading::TerminateProcess;

/// 建置程序不開主控台視窗（Windows 的 `CREATE_NO_WINDOW`）。
const HIDDEN_CONSOLE_FLAG: u32 = 0x0800_0000;
/// 建置程序讓路給伴隨視窗、WebView 與遊戲（Windows 的 `BELOW_NORMAL_PRIORITY_CLASS`）：
/// 閒置的運算週期它仍可全用，此旗標只決定爭奪時誰先行。
const YIELDING_PRIORITY_FLAG: u32 = 0x0000_4000;

/// 保留建置程序標準錯誤的最後多少行，用來說明它為何結束。
const KEPT_STDERR_LINES: usize = 40;

/// 一個監看（`maps::MapWatch`）的全部建置，一併停止：正在跑的建置程序被結束，
/// 之後不再啟動新的。
#[derive(Default)]
pub struct Builds {
    /// 是否已全面停止（之後的建置一律拒絕）。
    halted: AtomicBool,
    /// 正在跑的建置要結束的訊號（[`Builds::interrupt`] 或全面停止時置位）：
    /// 在本程序內建置的地圖靠它在下一步停下（`map::build` 的停止檢查）。
    cut: Arc<AtomicBool>,
    /// 正在跑的建置程序控制代碼（其 `Child` 存在期間保持開啟）。
    live_handle: Mutex<Option<isize>>,
}

impl Builds {
    /// 全面停止：結束正在跑的建置程序（該地圖算失敗，但不保留為失敗記錄，
    /// 見 `maps::carry_out`），之後不再啟動。
    pub fn stop(&self) {
        self.halted.store(true, Ordering::Release);
        self.end_live();
    }

    pub fn stopped(&self) -> bool {
        self.halted.load(Ordering::Acquire)
    }

    /// 只結束現在正在跑的建置，不影響之後的（例如遊戲中途啟動，見 `maps::carry_out`）。
    pub fn interrupt(&self) {
        self.end_live();
    }

    /// 正在跑的建置是否曾被結束（[`Builds::interrupt`]）；讀取後清除，不沿用到下一張。
    /// 建置前問一次（清掉無對象的中斷），建置後再問一次。
    pub fn take_interrupted(&self) -> bool {
        self.cut.swap(false, Ordering::AcqRel)
    }

    /// 置位結束訊號，並終止正在跑的建置程序（如有）。
    fn end_live(&self) {
        self.cut.store(true, Ordering::Release);
        let live = lock(&self.live_handle);
        if let Some(handle) = *live {
            // SAFETY: 建置程序的控制代碼，在 `live_handle` 內期間保持開啟
            // （其 `Child` 消失前先在此鎖下取出）。
            let _ = unsafe { TerminateProcess(HANDLE(handle as *mut _), 1) };
        }
    }
}

/// 鎖定互斥量；持有者 panic 過（毒化）也照樣取用內容，不讓停止路徑跟著 panic。
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// 把失敗原因包裝成建置結果。
fn failed(error: String) -> Said {
    Said::Failed(Failure::Error { error })
}

/// 建置 `request` 指定的地圖：有建置程序 `builder` 就用它，沒有就在本程序內建置；
/// 進度經 `said` 回報。回傳結局：[`Said::Built`] 或 [`Said::Failed`]。
/// 已停止（`builds`）時直接失敗，不啟動任何東西。
pub fn build(builder: Option<&Path>, request: &Request, builds: &Builds, said: &mut dyn FnMut(Said)) -> Said {
    if builds.stopped() {
        return Said::Failed(Failure::Error { error: "stopped".into() });
    }
    match builder {
        Some(builder) => build_via_child(builder, request, builds, said),
        None => build_in_process(request, builds, said),
    }
}

/// 在本程式自己的程序內建置：panic 只算這張地圖失敗；被結束
/// （[`Builds::interrupt`] 或全面停止）時在下一步停下。
fn build_in_process(request: &Request, builds: &Builds, said: &mut dyn FnMut(Said)) -> Said {
    // 快速模式才爭取全力執行緒額度，額度按總記憶體與可用記憶體計算。
    let _effort = request.fast.then(crate::maps::total_memory).flatten().map(|total| {
        westplay_mapdata::threads::Effort::full(westplay_mapdata::threads::room_on(total, crate::maps::free_memory))
    });
    let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        map_builder::build(request, Some(builds.cut.clone()), said, &crate::maps::process_memory)
    }));
    built.unwrap_or_else(|panic| {
        let what = crate::maps::panic_message(&*panic);
        Said::Failed(Failure::Error { error: format!("YestPlay couldn't make it ({what})") })
    })
}

/// 組裝建置程序的命令：三條標準串流全接管、隱藏主控台、降低優先級；
/// 快速模式以環境變數指定 mimalloc 配置器以加快建置，否則明確移除該變數
/// （不繼承外來設定）。
fn builder_command(builder: &Path, fast: bool) -> Command {
    let mut command = Command::new(builder);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(HIDDEN_CONSOLE_FLAG | YIELDING_PRIORITY_FLAG);
    if fast {
        command.env(ALLOCATOR_VARIABLE, MIMALLOC);
    } else {
        command.env_remove(ALLOCATOR_VARIABLE);
    }
    command
}

/// 把建置要求以一行 JSON 寫入建置程序的標準輸入，寫完即關閉該端。
fn send_request(child: &mut Child, request: &Request) -> std::io::Result<()> {
    let line = serde_json::to_string(request).map_err(std::io::Error::other)?;
    let mut stdin = child.stdin.take().ok_or_else(|| std::io::Error::other("no standard input"))?;
    stdin.write_all(line.as_bytes())?;
    stdin.write_all(b"\n")
}

/// 在旁邊的執行緒讀建置程序的標準錯誤（管道無人讀會令它堵住），
/// 只保留最後 [`KEPT_STDERR_LINES`] 行。
fn drain_stderr(child: &mut Child) -> Option<std::thread::JoinHandle<Vec<String>>> {
    child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut kept: Vec<String> = Vec::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if kept.len() == KEPT_STDERR_LINES {
                    kept.remove(0);
                }
                kept.push(line);
            }
            kept
        })
    })
}

/// 逐行讀建置程序的標準輸出：進度即時轉交 `said`，結局（建成或失敗）記下回傳；
/// 看不懂的行寫入日誌後略過。
fn hear_child(child: &mut Child, said: &mut dyn FnMut(Said)) -> Option<Said> {
    let mut ended = None;
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            match serde_json::from_str::<Said>(&line) {
                Ok(progress @ Said::Progress { .. }) => said(progress),
                Ok(end) => ended = Some(end),
                Err(error) => log!("map builder: a line it said isn't understood ({error}): {line}"),
            }
        }
    }
    ended
}

/// 在建置程序自己的程序裡建置一張地圖。
fn build_via_child(builder: &Path, request: &Request, builds: &Builds, said: &mut dyn FnMut(Said)) -> Said {
    let mut child = match builder_command(builder, request.fast).spawn() {
        Ok(child) => child,
        Err(error) => return failed(format!("the map builder couldn't start: {error}")),
    };
    bind_to_job(child.as_raw_handle());
    // 登記到 `builds`，停止或中斷時才結束得到它；若登記前已被要求結束，立即結束。
    *lock(&builds.live_handle) = Some(child.as_raw_handle() as isize);
    if builds.cut.load(Ordering::Acquire) {
        builds.end_live();
    }
    if let Err(error) = send_request(&mut child, request) {
        let _ = child.kill();
        let _ = child.wait();
        return failed(format!("the map builder couldn't be asked: {error}"));
    }
    let errors = drain_stderr(&mut child);
    let ended = hear_child(&mut child, said);
    let status = child.wait();
    *lock(&builds.live_handle) = None;
    let errors = errors.and_then(|thread| thread.join().ok()).unwrap_or_default();
    for line in &errors {
        log!("map builder: {line}");
    }
    ended.unwrap_or_else(|| {
        let code =
            status.ok().and_then(|status| status.code()).map_or("?".into(), |code| format!("{:#X}", code as u32));
        let last = failure_reason(&errors).map_or(String::new(), |line| format!(": {line}"));
        failed(format!("the map builder ended without finishing it (exit code {code}){last}"))
    })
}

/// 一行標準錯誤是否值得作為失敗原因（非空、且不是 Rust 的附註）。
fn worthwhile(line: &&String) -> bool {
    let line = line.trim_start();
    !line.is_empty()
        && !line.starts_with("note: run with `RUST_BACKTRACE")
        && !line.starts_with("skipping backtrace printing")
}

/// 建置程序最後交代的結束原因，從其標準錯誤中挑出：拿不到記憶體（Rust 的
/// "memory allocation of N bytes failed"，其後中止；N 能分辨是電腦記憶體耗盡，
/// 還是損壞檔案要求不可能的大小：2026-11-11 有玩家的 0xC0000409 只剩 Rust 附註，
/// 或兩條執行緒同時缺記憶體時附註下還有 "skipping backtrace printing to avoid
/// potential recursion"）；panic 本身的訊息（"panicked at …" 的下一行，或該行本身），
/// 絕不取其下的 Rust 附註（"note: run with `RUST_BACKTRACE=1`…"：
/// 2026-11-10 玩家只看到這一句）；再沒有就取最後一行有內容的。
fn failure_reason(errors: &[String]) -> Option<String> {
    if let Some(line) = errors.iter().find(|line| line.trim_start().starts_with("memory allocation of ")) {
        return Some(format!("it couldn't get the memory it needed ({})", line.trim()));
    }
    // 第一個 panic 才是出事處：建置執行緒 panic 後，等它的執行緒也會 panic
    // （"a scoped thread panicked"），那句甚麼都沒說。
    if let Some(at) = errors.iter().position(|line| line.contains(" panicked at ")) {
        let place = errors[at].trim();
        let message = errors.get(at + 1).filter(worthwhile).map(|line| line.trim());
        return Some(match message {
            Some(message) => format!("{message} ({place})"),
            None => place.to_owned(),
        });
    }
    errors.iter().rev().find(worthwhile).map(|line| line.trim().to_owned())
}

/// 建立（只建一次）本程式建置程序所屬的 job：本程式的 job 控制代碼消失時
/// job 內程序全被結束。建不出來時回傳空，呼叫者記錄警告。
fn builder_job() -> Option<isize> {
    static JOB: OnceLock<Option<isize>> = OnceLock::new();
    *JOB.get_or_init(|| {
        // SAFETY: 新建屬於本程式的 job，限制以本地結構設定、大小已表明；
        // 控制代碼保留不關，活到本程式結束。
        unsafe {
            let job = CreateJobObjectW(None, None).ok()?;
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .ok()?;
            Some(job.0 as isize)
        }
    })
}

/// 把程序 `child` 放進建置程序的 job：本程式的 job 控制代碼消失（結束或崩潰）時
/// 它一併結束，建置程序永不獨自留下。
fn bind_to_job(child: std::os::windows::io::RawHandle) {
    match builder_job() {
        // SAFETY: job 控制代碼一直開著；子程序控制代碼在 `child` 存在期間有效。
        Some(job) => unsafe {
            if let Err(error) = AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(child)) {
                log!("map builder: not put in YestPlay's job ({error}): it would outlive YestPlay");
            }
        },
        None => log!("map builder: YestPlay's job couldn't be made: a builder would outlive YestPlay"),
    }
}

#[cfg(test)]
mod failure_reason_tests {
    use super::failure_reason;

    #[test]
    fn says_the_panic_not_rusts_note_under_it() {
        let errors: Vec<String> = [
            "thread 'main' (4242) panicked at crates\\mapdata\\src\\sector.rs:120:9:",
            "index out of bounds: the len is 3 but the index is 7",
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            failure_reason(&errors).unwrap(),
            "index out of bounds: the len is 3 but the index is 7 (thread 'main' (4242) panicked at \
             crates\\mapdata\\src\\sector.rs:120:9:)"
        );
        // 建置執行緒先 panic，等它的執行緒隨後也 panic：取第一個，出事的那個。
        let scoped: Vec<String> = [
            r"thread '<unnamed>' (17) panicked at crates\mapdata\src\surface\raised.rs:400:5:",
            "attempt to subtract with overflow",
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
            r"thread 'main' (3) panicked at library\std\src\thread\scoped.rs:167:17:",
            "a scoped thread panicked",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            failure_reason(&scoped).unwrap(),
            r"attempt to subtract with overflow (thread '<unnamed>' (17) panicked at crates\mapdata\src\surface\raised.rs:400:5:)"
        );
        // 原生崩潰：它自己的那一行，即最後一行。
        let crashed = vec!["westplay-maps crashed: access violation in westplay-maps.exe+0x1234".to_owned()];
        assert_eq!(failure_reason(&crashed).unwrap(), crashed[0]);
        // 只剩附註：無話可說。
        let note = vec!["note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace".to_owned()];
        assert_eq!(failure_reason(&note), None);
    }

    #[test]
    fn says_it_couldnt_get_memory() {
        // 兩條執行緒同時缺記憶體（2026-11-11 一位玩家的），以及只有一條（下有 Rust 附註）。
        let both: Vec<String> = [
            "memory allocation of 268435456 bytes failed",
            "memory allocation of 4194304 bytes failed",
            "skipping backtrace printing to avoid potential recursion",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            failure_reason(&both).unwrap(),
            "it couldn't get the memory it needed (memory allocation of 268435456 bytes failed)"
        );
        let one: Vec<String> = [
            "memory allocation of 1048576 bytes failed",
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            failure_reason(&one).unwrap(),
            "it couldn't get the memory it needed (memory allocation of 1048576 bytes failed)"
        );
        // 絕不取 Rust 跳過回溯的那一行。
        let skipped = vec!["skipping backtrace printing to avoid potential recursion".to_owned()];
        assert_eq!(failure_reason(&skipped), None);
    }

    // 以下為邊界補測。

    #[test]
    fn nothing_said_means_no_reason() {
        assert_eq!(failure_reason(&[]), None);
        assert_eq!(failure_reason(&["".to_owned(), "   ".to_owned()]), None);
    }

    #[test]
    fn panic_without_a_message_line_says_the_place() {
        // panic 行是最後一行，或下一行只是附註：只報出事處。
        let alone = vec!["thread 'main' (1) panicked at src\\main.rs:1:1:".to_owned()];
        assert_eq!(failure_reason(&alone).unwrap(), alone[0]);
        let noted: Vec<String> = [
            "thread 'main' (1) panicked at src\\main.rs:1:1:",
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(failure_reason(&noted).unwrap(), noted[0]);
    }

    #[test]
    fn memory_failure_outranks_a_later_panic() {
        let errors: Vec<String> = [
            "  memory allocation of 8 bytes failed",
            "thread 'main' (1) panicked at src\\main.rs:1:1:",
            "boom",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            failure_reason(&errors).unwrap(),
            "it couldn't get the memory it needed (memory allocation of 8 bytes failed)"
        );
    }

    #[test]
    fn last_worthwhile_line_is_trimmed() {
        let errors = vec!["first".to_owned(), "  last word  ".to_owned(), "".to_owned()];
        assert_eq!(failure_reason(&errors).unwrap(), "last word");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use westplay_setup::game::{self, Kind};
    use westplay_setup::profiles::Profile;

    fn request(game: game::Game, maps: PathBuf, fast: bool) -> Request {
        Request { game, profile: Profile::new_player(Kind::Ets2), language: None, maps, fast }
    }

    fn any_game() -> game::Game {
        game::Game {
            kind: Kind::Ets2,
            dir: PathBuf::from("nowhere"),
            found_by: game::FoundBy::Chosen,
            version: None,
            dlcs: Vec::new(),
        }
    }

    /// 一個甚麼都不交代就結束的建置程序：這張地圖失敗並說明原因，本程式不乾等。
    #[test]
    fn a_builder_that_ends_without_finishing_fails_the_map_saying_so() {
        let not_a_builder = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("whoami.exe");
        let mut progress = 0;
        let builds = Builds::default();
        let ended =
            build(Some(&not_a_builder), &request(any_game(), std::env::temp_dir(), false), &builds, &mut |_| {
                progress += 1
            });
        assert_eq!(progress, 0);
        let Said::Failed(Failure::Error { error }) = ended else { panic!("{ended:?}") };
        assert!(error.starts_with("the map builder ended without finishing it (exit code 0x0)"), "{error}");
        // 建置程序根本不存在。
        let ended = build(
            Some(Path::new("no-such-builder.exe")),
            &request(any_game(), std::env::temp_dir(), false),
            &builds,
            &mut |_| {},
        );
        let Said::Failed(Failure::Error { error }) = ended else { panic!("{ended:?}") };
        assert!(error.starts_with("the map builder couldn't start: "), "{error}");
    }

    /// 監看停止時正在建置的建置程序立即被結束，不會留下繼續跑；停止後不再啟動新的。
    #[test]
    fn stopping_ends_the_builder_building() {
        // 一個甚麼都不說、永不結束的建置程序：批次檔裡的迴圈，單一程序。
        let dir = std::env::temp_dir().join(format!("westplay-stop-builder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let builder = dir.join("builds-forever.bat");
        std::fs::write(&builder, "@echo off\r\n:again\r\ngoto again\r\n").unwrap();
        let builds = std::sync::Arc::new(Builds::default());
        let stopper = builds.clone();
        let started = std::time::Instant::now();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(500));
            stopper.stop();
        });
        let ended = build(Some(&builder), &request(any_game(), dir.clone(), false), &builds, &mut |_| {});
        thread.join().unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
        assert!(matches!(ended, Said::Failed(_)), "{ended:?}");
        assert!(builds.live_handle.lock().unwrap().is_none());
        // 已停止：下一張不啟動。
        let ended = build(Some(&builder), &request(any_game(), dir.clone(), false), &builds, &mut |_| {});
        let Said::Failed(Failure::Error { error }) = ended else { panic!("{ended:?}") };
        assert_eq!(error, "stopped");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 被中斷（遊戲啟動）的建置程序立即被結束，中斷只報一次；下一張仍可建置。
    #[test]
    fn interrupting_ends_only_the_builder_building() {
        let dir = std::env::temp_dir().join(format!("westplay-interrupt-builder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let builder = dir.join("builds-forever.bat");
        std::fs::write(&builder, "@echo off\r\n:again\r\ngoto again\r\n").unwrap();
        let builds = std::sync::Arc::new(Builds::default());
        for _ in 0..2 {
            assert!(!builds.take_interrupted());
            let interrupter = builds.clone();
            let started = std::time::Instant::now();
            let thread = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(500));
                interrupter.interrupt();
            });
            let ended = build(Some(&builder), &request(any_game(), dir.clone(), false), &builds, &mut |_| {});
            thread.join().unwrap();
            assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
            assert!(started.elapsed() >= std::time::Duration::from_millis(500), "it was started, not refused");
            assert!(matches!(ended, Said::Failed(_)), "{ended:?}");
            assert!(builds.live_handle.lock().unwrap().is_none());
            assert!(builds.take_interrupted(), "said once");
            assert!(!builds.stopped());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 用真正的建置程序建置基礎遊戲的地圖（`WESTPLAY_MAP_BUILDER`：其檔案，
    /// 例如正式建置的那份），輸出到 `WESTPLAY_MAP_OUT`，有 `WESTPLAY_MAP_FAST`
    /// 則用快速模式：進度聽得到，地圖建得成。
    #[test]
    #[ignore = "builds a whole map with the installed game: minutes"]
    fn the_builder_builds_the_base_games_map() {
        let builder = PathBuf::from(std::env::var_os("WESTPLAY_MAP_BUILDER").expect("WESTPLAY_MAP_BUILDER"));
        let out = PathBuf::from(std::env::var_os("WESTPLAY_MAP_OUT").expect("WESTPLAY_MAP_OUT"));
        let fast = std::env::var_os("WESTPLAY_MAP_FAST").is_some();
        let game = game::find(Kind::Ets2).into_iter().next().expect("ETS2 installed");
        // 用遊戲的語言，如本程式平時所要求。
        let documents = westplay_setup::places::game_documents(Kind::Ets2).expect("the game's documents");
        let language = std::fs::read_to_string(documents.join("config.cfg"))
            .ok()
            .and_then(|config| westplay_mapdata::locale::game_language(&config));
        let started = std::time::Instant::now();
        let (mut said, mut most) = (0, 0u64);
        let builds = Builds::default();
        let request = Request { language, ..request(game, out, fast) };
        let ended = build(Some(&builder), &request, &builds, &mut |progress| {
            if let Said::Progress { memory, .. } = progress {
                said += 1;
                most = most.max(memory.unwrap_or(0));
            }
        });
        println!(
            "{ended:?} in {:.1?}, {said} progress lines, the builder's memory at most {:.2} GB",
            started.elapsed(),
            most as f64 / (1u64 << 30) as f64
        );
        assert!(matches!(ended, Said::Built(_)), "{ended:?}");
        assert!(said > 50);
    }
}
