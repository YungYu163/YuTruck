//! 插件各個函數 hook 的共用底層（`d3d`、`input` 等都經這裏安裝），
//! 以及兩道防護：保證插件程式碼裏的 panic 永遠傳不到遊戲那邊
//! （hook 內用 [`guarded`]，遊戲直接呼叫進來的地方用 [`contained`]）。
//!
//! 這裏有三種掛法。第一種用 MinHook 改寫系統 DLL 裏的函數本體，所以同類
//! 物件在遊戲裏全部受影響，遊戲自己的也不例外；這類 hook 建立時是停用的，
//! 之後由 [`enable_all`] 一次過全部啟用。第二種是改寫 vtable 的其中一格
//! （[`hook_vtable`]）：不動任何程式碼，只換掉類別共用函數表裏的一個入口，
//! 所以排在其他 hook（包裝層、覆蓋層改寫函數首幾字節之類）前面而不碰它們。
//! 第三種是別人已經在我們的 hook 之上再掛了一層時，重新掛到它前面
//! （[`hook_over_jump`]）。
//!
//! 三種掛法各自有一張登記表，卸載時按登記逐一還原（[`remove_all`]）；
//! 若還原時發現又被別人掛在上面，便寧可讓插件常駐記憶體，也不冒險卸載。

use std::cell::Cell;
use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use minhook::MinHook;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW,
};
use windows::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};
use windows::core::PCWSTR;

use crate::log;

// ---------------------------------------------------------------------------
// 登記表：掛過甚麼，卸載時便要還原甚麼
// ---------------------------------------------------------------------------

/// 以 MinHook 改寫過本體的函數地址。
static PATCHED_FUNCTIONS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// 換掉過的 vtable 格子：格子地址、我們的攔截函數、以及原本裝着的入口。
static SWAPPED_ENTRIES: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(Vec::new());

/// 在別人的跳轉之上重新掛過的函數：函數地址、我們寫下的首八字節、
/// 以及寫之前的那八字節（即別人的跳轉）。
type RehookedJump = (usize, [u8; 8], [u8; 8]);

static REHOOKED_JUMPS: Mutex<Vec<RehookedJump>> = Mutex::new(Vec::new());

/// 會換掉 vtable 格子並全部還原（[`remove_all`]）的測試要逐個來跑，
/// 靠這把鎖排隊。
#[cfg(test)]
pub(crate) static VTABLE_TESTS: Mutex<()> = Mutex::new(());

/// 鎖住一張登記表。持鎖期間有人 panic 令鎖中毒也照樣取回裏面的資料，
/// 登記表本身不會因此損壞。
fn lock_registry<T>(registry: &Mutex<T>) -> MutexGuard<'_, T> {
    registry.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ---------------------------------------------------------------------------
// 模組查詢與頁面保護：幾種掛法共用的小工具
// ---------------------------------------------------------------------------

/// 查出某地址屬於哪個模組。`pin` 為真時同時把該模組釘在記憶體裏，
/// 之後永不卸載；為假時不改變其引用計數。地址不屬於任何模組時回傳 `None`。
fn module_containing(address: usize, pin: bool) -> Option<HMODULE> {
    let mut module = HMODULE::default();
    let extra = if pin {
        GET_MODULE_HANDLE_EX_FLAG_PIN
    } else {
        GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT
    };
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | extra;
    // SAFETY: 地址只是拿來查表，永不跟隨它讀取任何東西；`module` 是本地變數。
    unsafe { GetModuleHandleExW(flags, PCWSTR(address as *const u16), &mut module) }.ok()?;
    Some(module)
}

/// 某地址所在模組的檔案路徑（寫日誌用：看 hook 掛在誰的函數上，是系統的，
/// 還是疊在它上面的一層，例如升頻器）。查不到時回傳 `"?"`。
pub fn module_of(address: usize) -> String {
    let Some(module) = module_containing(address, false) else {
        return "?".into();
    };
    let mut path = [0u16; 260];
    // SAFETY: `module` 是剛查到的有效模組；`path` 是本地緩衝區。
    let length = (unsafe { GetModuleFileNameW(Some(module), &mut path) }) as usize;
    String::from_utf16_lossy(&path[..length])
}

/// 某地址是否落在一個模組的映像裏（DLL 或遊戲執行檔）。落在那裏的 vtable
/// 是整個類別共用的；落在堆積記憶體裏的，則可能只是那個物件自己的一份。
pub fn in_a_module(address: usize) -> bool {
    module_containing(address, false).is_some()
}

/// 把某地址所在的模組釘在記憶體裏，永不卸載。
fn pin_module_at(address: usize) {
    let _ = module_containing(address, true);
}

/// 把插件自己的程式碼常駐記憶體（別人的 hook 會呼叫進來，卸載了便會崩潰）。
fn keep_plugin_resident() {
    pin_module_at(keep_plugin_resident as *const () as usize);
}

/// 改一頁記憶體的保護級別，回傳改之前的級別，方便事後還原。
///
/// # Safety
/// `address` 起的 `length` 字節必須是本程序裏有效的記憶體。
unsafe fn set_page_protection(
    address: usize,
    length: usize,
    protection: PAGE_PROTECTION_FLAGS,
) -> Result<PAGE_PROTECTION_FLAGS, windows::core::Error> {
    let mut previous = PAGE_PROTECTION_FLAGS(0);
    // SAFETY: 呼叫方保證這段記憶體有效；`previous` 是本地變數。
    unsafe { VirtualProtect(address as *const c_void, length, protection, &mut previous)? };
    Ok(previous)
}

// ---------------------------------------------------------------------------
// 安裝：改寫函數本體、換 vtable 格子、一次過啟用
// ---------------------------------------------------------------------------

/// Hook 住 `target` 處的函數；`original` 會收到用來呼叫原函數的跳板。
/// 建立時是停用的，要等 [`enable_all`] 才生效。
///
/// # Safety
/// `target` 是本程序裏某個函數的起點，`detour` 是簽名相同的攔截函數，
/// 而且會經 `original` 呼叫下去。
pub unsafe fn hook(target: usize, detour: *mut c_void, original: &AtomicUsize, name: &str) -> Result<(), String> {
    // SAFETY: 函數與其簽名相同的攔截函數（呼叫方的約定）。
    let trampoline = unsafe { MinHook::create_hook(target as *mut c_void, detour) }
        .map_err(|e| format!("create_hook {name}: {e:?}"))?;
    original.store(trampoline as usize, Ordering::Release);
    lock_registry(&PATCHED_FUNCTIONS).push(target);
    log!("hooked {name} at {target:#x} in {}", module_of(target));
    Ok(())
}

/// 換掉 `vtable` 的第 `slot` 格（全類別物件共用，所以 vtable 必須落在模組
/// 映像裏，見 [`in_a_module`]），換完立即生效；`original` 收到格子原本的
/// 入口，攔截函數經它呼叫下去。
///
/// 為甚麼要用換格子而不是改函數本體：OptiScaler 之下（2026-11-07）交換鏈的
/// `Present` 是它的包裝函數，首幾字節已被 Steam 覆蓋層改寫；我們再改一次，
/// 三層串起來把包裝物件當成交換鏈交給 Windows，遊戲第一幀便崩潰。
/// 換格子完全不碰它們任何一層。
///
/// # Safety
/// `vtable` 是仍然有效的 vtable，格子數多於 `slot`；`detour` 是該格簽名的
/// 函數，會經 `original` 呼叫下去，而且從換入一刻起便要能在任何執行緒上運行。
pub unsafe fn hook_vtable(
    vtable: usize,
    slot: usize,
    detour: *mut c_void,
    original: &AtomicUsize,
    name: &str,
) -> Result<(), String> {
    let entry = vtable + slot * size_of::<usize>();
    // SAFETY: vtable 的格子（呼叫方的約定），寫之前先讀出來。
    let before = unsafe { std::ptr::read_volatile(entry as *const usize) };
    if before == detour as usize {
        return Ok(());
    }
    original.store(before, Ordering::Release);
    // SAFETY: 那一格，寫的時候暫時改為可寫，寫完還原保護級別。
    unsafe { write_swapped_entry(entry, detour as usize) }?;
    lock_registry(&SWAPPED_ENTRIES).push((entry, detour as usize, before));
    log!(
        "hooked {name} in its vtable at {entry:#x} in {}, before it {before:#x} in {}",
        module_of(vtable),
        module_of(before)
    );
    Ok(())
}

/// 把 `value` 寫進 `entry` 處的 vtable 格子（格子在唯讀區段裏，
/// 寫的時候要暫時改為可寫）。
///
/// # Safety
/// `entry` 是仍然有效的 vtable 格子。
unsafe fn write_swapped_entry(entry: usize, value: usize) -> Result<(), String> {
    // SAFETY: 格子所在的那一頁；一次對齊寫入之後還原保護級別。
    unsafe {
        let previous =
            set_page_protection(entry, size_of::<usize>(), PAGE_READWRITE).map_err(|e| format!("VirtualProtect: {e}"))?;
        std::ptr::write_volatile(entry as *mut usize, value);
        let _ = set_page_protection(entry, size_of::<usize>(), previous);
    }
    Ok(())
}

/// 一次過啟用所有已建立的 hook。
///
/// # Safety
/// 每個已建立的 hook 都按 [`hook`] 的要求造好，攔截函數隨時能在
/// 任何執行緒上運行。
pub unsafe fn enable_all() -> Result<(), String> {
    // SAFETY: hook 都按 `hook` 的要求造好（呼叫方的約定）。
    unsafe { MinHook::enable_all_hooks() }.map_err(|e| format!("enable_all_hooks: {e:?}"))
}

// ---------------------------------------------------------------------------
// 拆除：按安裝的相反層次逐一還原，還原不了便常駐
// ---------------------------------------------------------------------------

/// 停用並移除所有 hook，函數回復原狀。
///
/// # Safety
/// 拆除期間不能有攔截函數在另一執行緒上運行，之後也不能再運行
/// （呼叫方會等它們全部返回才讓插件卸載，見 `scs_telemetry_shutdown`）。
pub unsafe fn remove_all() {
    // SAFETY: 呼叫方保證沒有攔截函數在運行（本函數的約定）。
    let rehooked = unsafe { undo_rehooked_jumps() };
    // 在別人跳轉之上重掛過的函數，其 MinHook hook 已由還原跳轉處理，
    // 不要再去動它，否則會把函數首幾字節寫回別人的跳轉之上。
    lock_registry(&PATCHED_FUNCTIONS).retain(|target| !rehooked.iter().any(|&(t, _, _)| t == *target));
    // SAFETY: 同上。
    unsafe {
        undo_swapped_entries();
        undo_patched_functions();
    }
}

/// 還原在別人跳轉之上重掛過的函數，交回那批登記（供 [`remove_all`]
/// 從 MinHook 登記表裏剔除）。若我們的跳轉已被別人再掛一層蓋住，
/// 便不能抽走，插件常駐記憶體。
///
/// # Safety
/// 與 [`remove_all`] 相同。
unsafe fn undo_rehooked_jumps() -> Vec<RehookedJump> {
    let rehooked: Vec<_> = lock_registry(&REHOOKED_JUMPS).drain(..).collect();
    for &(target, ours, before) in &rehooked {
        // SAFETY: 插件改寫過的函數，與改寫時條件相同。
        if !unsafe { exchange_first_eight_bytes(target, ours, before) } {
            log!("a function at {target:#x} hooked over since ours: the plugin stays loaded");
            keep_plugin_resident();
        }
    }
    rehooked
}

/// 把換掉過的 vtable 格子逐一還原。若某格已被別人再換一層（它會呼叫進
/// 我們的攔截函數），便不能從它下面抽走，插件常駐記憶體。
///
/// # Safety
/// 與 [`remove_all`] 相同。
unsafe fn undo_swapped_entries() {
    for (entry, detour, before) in lock_registry(&SWAPPED_ENTRIES).drain(..) {
        // SAFETY: 插件換過的格子，先讀出來看是否還是我們的。
        let current = unsafe { std::ptr::read_volatile(entry as *const usize) };
        // SAFETY: 與換入時條件相同。
        if current == detour && unsafe { write_swapped_entry(entry, before) }.is_ok() {
            continue;
        }
        log!("a vtable entry at {entry:#x} hooked over since ours: the plugin stays loaded");
        pin_module_at(detour);
    }
}

/// 停用並移除以 MinHook 改寫過本體的函數。
///
/// # Safety
/// 與 [`remove_all`] 相同。
unsafe fn undo_patched_functions() {
    for target in lock_registry(&PATCHED_FUNCTIONS).drain(..) {
        // SAFETY: 插件建立的 hook，只移除一次（已從登記表取走）。
        unsafe {
            let _ = MinHook::disable_hook(target as *mut c_void);
            let _ = MinHook::remove_hook(target as *mut c_void);
        }
    }
}

// ---------------------------------------------------------------------------
// 跳轉判讀與重掛：在別人的 hook 之上再掛一層
// ---------------------------------------------------------------------------

/// 一個函數的首八字節。
///
/// # Safety
/// `target` 是本程序裏某個函數的起點（至少有八字節程式碼）。
pub unsafe fn first_bytes(target: usize) -> [u8; 8] {
    // SAFETY: 可讀的程式碼（呼叫方的約定）。
    unsafe { std::ptr::read_unaligned(target as *const [u8; 8]) }
}

/// 若函數首條指令是普通跳轉（`jmp rel32`，hook 工具寫的那種，例如 RTSS），
/// 回傳它跳去哪裏；其他情況回傳 `None`。
pub fn jump_of(target: usize, bytes: [u8; 8]) -> Option<usize> {
    (bytes[0] == 0xE9).then(|| {
        let rel = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        (target as isize + 5 + rel as isize) as usize
    })
}

/// 若函數首六字節是經地址跳轉（`jmp [rip+n]`），回傳存放目標地址的那個
/// 位置；不是的話回傳 `None`。純計算，不讀記憶體。
fn indirect_pointer_address(at: usize, head: [u8; 6]) -> Option<usize> {
    (head[0] == 0xFF && head[1] == 0x25).then(|| {
        let rel = i32::from_le_bytes([head[2], head[3], head[4], head[5]]);
        (at as isize + 6 + rel as isize) as usize
    })
}

/// 一個跳轉最終落在哪裏：若它是經地址跳轉的中繼（hook 工具常在函數與
/// 自己的程式碼之間放一個），便跟到它指向的程式碼。寫日誌用，
/// 看那是誰的 hook。
pub(crate) fn jump_end(at: usize) -> usize {
    // SAFETY: 只讀取；中繼的話，目標地址就在它後面八字節的位置裏。
    unsafe {
        let head = std::ptr::read_unaligned(at as *const [u8; 6]);
        if let Some(pointer) = indirect_pointer_address(at, head) {
            return std::ptr::read_unaligned(pointer as *const usize);
        }
    }
    at
}

/// 若 `target` 處的函數已被別人的 hook 佔住，回傳那個 hook 最終落在哪裏：
/// 首條指令是跳轉，普通跳轉（`jmp rel32`）或經地址跳轉（`jmp [rip+n]`）
/// 都算，並會跟過中繼。函數保持模組原貌時回傳 `None`。
///
/// # Safety
/// `target` 是本程序裏某個函數的起點。
pub unsafe fn another_hook_at(target: usize) -> Option<usize> {
    // SAFETY: 函數的程式碼（呼叫方的約定），只讀取。
    let bytes = unsafe { first_bytes(target) };
    if let Some(jump) = jump_of(target, bytes) {
        return Some(jump_end(jump));
    }
    if bytes[0] == 0xFF && bytes[1] == 0x25 {
        return Some(jump_end(target));
    }
    None
}

/// 在別人已掛上的 hook 之上，重新 hook 住 `target` 處的函數，排到它前面：
/// 函數首條指令是那個 hook 的普通跳轉（RTSS 會在遊戲第一幀時，於任何
/// 已存在的 hook 之上寫一個，2026-11-08），`original` 改為經那個跳轉
/// 呼叫下去，跟函數原本一樣；函數本身先跳到 `detour`。首八字節一次過
/// 換掉，另一執行緒不會執行到換了一半的指令；卸載時若仍是我們的，
/// 便還原原狀（[`remove_all`]）。
///
/// # Safety
/// `target` 是本程序裏某個函數的起點，`detour` 是簽名相同的攔截函數，
/// 而且會經 `original` 呼叫下去。
pub unsafe fn hook_over_jump(target: usize, detour: usize, original: &AtomicUsize, name: &str) -> Result<(), String> {
    // SAFETY: 函數的程式碼（呼叫方的約定）。
    let before = unsafe { first_bytes(target) };
    let jump = jump_of(target, before).ok_or_else(|| format!("{name}: its first instruction isn't a plain jump"))?;
    // 先造一個屬於我們的跳轉中繼，放在 32 位跳轉夠得着的範圍內：
    // `jmp [rip+0]` 之後緊跟目標地址。
    // SAFETY: 我們自己的記憶體，專為這個中繼而設為可執行。
    let relay = unsafe { relay_near(target, detour) }.ok_or_else(|| format!("{name}: no memory near it"))?;
    let rel = i32::try_from(relay as isize - (target as isize + 5)).map_err(|_| format!("{name}: too far"))?;
    let ours = plain_jump_bytes(before, rel);
    // 經別人的 hook 呼叫下去，跟函數原本一樣。
    original.store(jump, Ordering::Release);
    // SAFETY: 函數的程式碼，首八字節一次過換掉。
    if !unsafe { exchange_first_eight_bytes(target, before, ours) } {
        return Err(format!("{name}: changed while hooking it"));
    }
    lock_registry(&REHOOKED_JUMPS).push((target, ours, before));
    log!("hooked {name} again at {target:#x}, in front of the hook in {} over ours", module_of(jump_end(jump)));
    Ok(())
}

/// 把首八字節改成一條普通跳轉（`jmp rel32`），尾三字節保持原樣：
/// 跳轉指令只佔五字節，餘下的不會被執行，但還原時要原封不動。
fn plain_jump_bytes(before: [u8; 8], rel: i32) -> [u8; 8] {
    let mut ours = before;
    ours[0] = 0xE9;
    ours[1..5].copy_from_slice(&rel.to_le_bytes());
    ours
}

/// 跳轉中繼的十四字節：`jmp [rip+0]` 之後緊跟 `detour` 的完整地址。
fn relay_bytes(detour: usize) -> [u8; 14] {
    let mut relay = [0u8; 14];
    relay[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    relay[6..].copy_from_slice(&(detour as u64).to_le_bytes());
    relay
}

/// 把函數首八字節由 `from` 一次過換成 `to`（八字節對齊：函數起點本來
/// 就是）；若現時不是 `from`，回傳 `false` 並且甚麼都不改。
///
/// # Safety
/// `target` 是本程序裏某個函數的起點。
unsafe fn exchange_first_eight_bytes(target: usize, from: [u8; 8], to: [u8; 8]) -> bool {
    use windows::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows::Win32::System::Memory::PAGE_EXECUTE_READWRITE;
    use windows::Win32::System::Threading::GetCurrentProcess;
    if !target.is_multiple_of(8) {
        return false;
    }
    // SAFETY: 函數所在的那一頁，交換期間暫時改為可寫，之後還原；
    // 交換本身是一次原子比較交換。
    unsafe {
        let Ok(previous) = set_page_protection(target, 8, PAGE_EXECUTE_READWRITE) else {
            return false;
        };
        let head = &*(target as *const AtomicU64);
        let exchanged = head
            .compare_exchange(u64::from_le_bytes(from), u64::from_le_bytes(to), Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        let _ = set_page_protection(target, 8, previous);
        let _ = FlushInstructionCache(GetCurrentProcess(), Some(target as *const c_void), 8);
        exchanged
    }
}

/// 在我們自己的記憶體裏造一個跳去 `detour` 的中繼（`jmp [rip+0]` 加地址），
/// 位置要在 `near` 的 32 位跳轉夠得着的範圍內；造不出來回傳 `None`。
///
/// # Safety
/// 只是普通分配；記憶體屬於我們，寫好之後才改為可執行。
pub(crate) unsafe fn relay_near(near: usize, detour: usize) -> Option<usize> {
    use windows::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, VirtualAlloc};
    const STEP: usize = 0x1_0000;
    const REACH: usize = 0x7000_0000;
    let first_candidate = (near & !(STEP - 1)).saturating_sub(REACH);
    for offset in (0..2 * REACH).step_by(STEP) {
        let candidate = first_candidate + offset;
        // SAFETY: 在我們選定的地址要求記憶體；已被佔用便甚麼都拿不到。
        let page = unsafe { VirtualAlloc(Some(candidate as *const c_void), STEP, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) };
        if page.is_null() {
            continue;
        }
        let page = page as usize;
        if page.abs_diff(near) > REACH {
            continue;
        }
        let relay = relay_bytes(detour);
        // SAFETY: 剛造好的那一頁，屬於我們；寫好之後改為可執行、不可寫。
        unsafe {
            std::ptr::copy_nonoverlapping(relay.as_ptr(), page as *mut u8, relay.len());
            let _ = set_page_protection(page, STEP, PAGE_EXECUTE_READ);
        }
        return Some(page);
    }
    None
}

/// 一個 vtable 格子指向的函數。
///
/// # Safety
/// `object` 是仍然有效的 COM 物件，其 vtable 格子數多於 `slot`。
pub unsafe fn vtable_entry(object: *mut c_void, slot: usize) -> usize {
    // SAFETY: COM 物件開頭就是其 vtable 的地址，而 `slot` 在範圍內
    // （呼叫方的約定）。
    unsafe { *(*(object as *const *const usize)).add(slot) }
}

// ---------------------------------------------------------------------------
// Panic 防護：插件的錯誤止於插件
// ---------------------------------------------------------------------------

thread_local! {
    /// 本執行緒是否已經身處插件程式碼裏（防重入）。
    static PLUGIN_CALL_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

/// 從 hook 裏運行插件程式碼。重入的呼叫會被跳過（我們自己的呼叫可能
/// 落進被 hook 的函數），panic 會被攔下，永不 unwind 進遊戲或令它中止。
pub fn guarded(f: impl FnOnce()) {
    if PLUGIN_CALL_ACTIVE.with(|flag| flag.replace(true)) {
        return;
    }
    if std::panic::catch_unwind(AssertUnwindSafe(f)).is_err() {
        log!("panic inside a hook was contained");
    }
    PLUGIN_CALL_ACTIVE.with(|flag| flag.set(false));
}

/// 運行遊戲直接呼叫進來的插件程式碼（SDK 的初始化與關閉、遙測回呼）：
/// panic 會被攔下並改為回傳 `failed`，永不 unwind 進遊戲或令它中止。
pub fn contained<T>(what: &str, failed: T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        log!("panic in {what} was contained");
        failed
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 換掉一格 vtable：經它呼叫會先到攔截函數，再呼叫下去原本那個；
    /// 還原之後，格子回復原狀。
    #[test]
    fn swaps_a_vtable_entry_and_puts_it_back() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
        extern "system" fn first(x: u32) -> u32 {
            x + 1
        }
        extern "system" fn second(x: u32) -> u32 {
            x + 2
        }
        extern "system" fn detour(x: u32) -> u32 {
            CALLS.fetch_add(1, Ordering::Relaxed);
            // SAFETY: 格子原本裝着的入口，簽名相同的函數。
            let original: extern "system" fn(u32) -> u32 =
                unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
            original(x) * 10
        }
        let _one_at_a_time = VTABLE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        // 一張放在本測試映像裏的函數表，正如類別的 vtable 放在它的 DLL 裏。
        static mut TABLE: [usize; 2] = [0, 0];
        // SAFETY: 測試自己的表，只由本測試使用。
        unsafe {
            let table = &raw mut TABLE;
            (*table)[0] = first as *const () as usize;
            (*table)[1] = second as *const () as usize;
            let vtable = table as usize;
            assert!(in_a_module(vtable));
            hook_vtable(vtable, 1, detour as *mut c_void, &ORIGINAL, "a test's second").unwrap();
            let call: extern "system" fn(u32) -> u32 = std::mem::transmute((*table)[1]);
            assert_eq!(call(1), 30);
            assert_eq!(CALLS.load(Ordering::Relaxed), 1);
            assert_eq!((*table)[0], first as *const () as usize, "the other entry untouched");
            remove_all();
            assert_eq!((*table)[1], second as *const () as usize);
        }
    }

    #[test]
    fn a_panic_the_game_called_into_comes_back_as_failed() {
        assert_eq!(contained("a test", -1, || 0), 0);
        assert_eq!(contained("a test", -1, || panic!("a bug in the plugin")), -1);
    }

    #[test]
    fn a_panic_in_a_hook_stops_there_and_the_next_call_still_runs() {
        guarded(|| panic!("a bug in a hook"));
        let mut ran = false;
        guarded(|| ran = true);
        assert!(ran);
    }

    #[test]
    fn a_reentrant_guarded_call_is_skipped() {
        let inner_ran = std::cell::Cell::new(false);
        guarded(|| guarded(|| inner_ran.set(true)));
        assert!(!inner_ran.get());
        // 外層返回之後防護解除，之後的呼叫照常運行。
        let mut ran = false;
        guarded(|| ran = true);
        assert!(ran);
    }

    #[test]
    fn jump_of_reads_only_plain_jumps() {
        // 向前跳：指令佔五字節，再加相對距離。
        assert_eq!(jump_of(0x1000, [0xE9, 0x05, 0, 0, 0, 0, 0, 0]), Some(0x100A));
        // 向後跳回自己起點。
        assert_eq!(jump_of(0x1000, [0xE9, 0xFB, 0xFF, 0xFF, 0xFF, 0, 0, 0]), Some(0x1000));
        // 經地址跳轉不是普通跳轉，普通指令也不是。
        assert_eq!(jump_of(0x1000, [0xFF, 0x25, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(jump_of(0x1000, [0x48, 0x89, 0x5C, 0x24, 0x08, 0, 0, 0]), None);
    }

    #[test]
    fn jump_and_relay_bytes_keep_their_patterns() {
        let ours = plain_jump_bytes([0x48, 0x89, 0x5C, 0x24, 0x08, 0xAA, 0xBB, 0xCC], 0x1234);
        assert_eq!(ours, [0xE9, 0x34, 0x12, 0, 0, 0xAA, 0xBB, 0xCC]);
        let relay = relay_bytes(0x1122_3344_5566_7788);
        assert_eq!(&relay[..6], &[0xFF, 0x25, 0, 0, 0, 0]);
        assert_eq!(&relay[6..], &0x1122_3344_5566_7788u64.to_le_bytes());
    }

    #[test]
    fn indirect_pointer_address_reads_only_indirect_jumps() {
        assert_eq!(indirect_pointer_address(0x2000, [0xFF, 0x25, 0, 0, 0, 0]), Some(0x2006));
        assert_eq!(indirect_pointer_address(0x2000, [0xFF, 0x25, 0xFA, 0xFF, 0xFF, 0xFF]), Some(0x2000));
        assert_eq!(indirect_pointer_address(0x2000, [0xE9, 0, 0, 0, 0, 0]), None);
    }
}
