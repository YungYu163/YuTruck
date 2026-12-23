//! 導航路線改寫：應用程式經橋接區塊（[`yestplay_shared::RouteBlock`]）提出要求（前往某地、加一站、
//! 結束路線），外掛程式在遊戲主執行緒（每幀結束時）把新的途經點交給遊戲的導航器，做法與遊戲
//! 自己的地圖畫面相同——呼叫遊戲本身的函數。之後由遊戲自行規劃路線，途經點是它自己的、
//! 顯示在它自己的地圖上，改法與玩家在地圖上改的一樣。
//!
//! 途經點存放在導航器裏（尋找方式與主機端 crates/host/src/route.rs 相同）：一組清單
//! （`array_t`：資料在 `+0x08`、數量在 `+0x10`），元素是 0x18 位元組的目標
//! `{0, -1, 地圖節點, 2}`，位置即「設定目標」函數寫入之處（由該函數本身的指令讀出：
//! yestplay_shared::navigator；此處為 ETS2 1.61 的偏移，ATS 1.62 再往後 0x10）：
//! - `+0x1F8`：依路線次序的途經點，跑任務時最後是任務目的地；
//! - `+0x248`：途經點，依加入次序；
//! - `+0x1D0`：傳入空清單（遊戲規劃時自行填），`+0x220`：避開地點，原樣保留；
//! - 路線模式在 `+0x1C8`：任務的模式（1-4、6、7）保留；否則只有途經點是模式 5，
//!   完全沒有路線是模式 0。沒有任務時，最後一個途經點就是路線終點。
//!
//! 「設定目標」函數（`導航器, 模式, 四組清單`）把清單複製進去再重新規劃；傳入導航器
//! 自己那組清單等於不改它。地圖節點由 uid 經遊戲的節點表查得（即主控台 `goto` 指令
//! 用的函數）。遊戲最多容許十個途經點。
//!
//! 於 ETS2 1.61.1.1 逆向得出。每一件零件都在執行中的遊戲程式碼裏按形狀尋找、不靠位址，
//! 偏移由指令讀出並逐項核對；任何一件找不到、或路線與上述描述不符，便甚麼都不做。

use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use yestplay_shared::navigator::{SET_TARGETS, Targets, read_set_targets};
use yestplay_shared::{RouteAction, RouteAnswer};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;

use crate::{bridge, log};

/// 遊戲容許的途經點上限。
const WAYPOINT_CAP: u64 = 10;
/// 超過任何路線能容納的目標數量：讀到比這更大的數量必是誤讀。
const TARGET_SANITY_CAP: u64 = 64;

/// 一個目標：`{u32 0, i32 -1, 地圖節點, u32 2（地圖節點）, 填充}`。
type NavTarget = [u8; 0x18];

/// 遊戲的 `array_t`，按其函數讀取的佈局。
#[repr(C)]
struct GameArray {
    alloc_tag: usize,
    items: *const NavTarget,
    total: u64,
    room: u64,
}

type SetTargetsFn = unsafe extern "system" fn(
    *mut u8,
    u32,
    *const GameArray,
    *const GameArray,
    *const GameArray,
    *const GameArray,
);
type LookupNodeFn = unsafe extern "system" fn(*mut u8, u64) -> *mut u8;

/// 已在遊戲程式碼中定位到的各件零件。
struct Located {
    /// 持有遊戲核心物件的全域變數（導航器與節點表都掛在該物件上）。
    core_slot: *const *mut u8,
    nav_offset: usize,
    /// 「設定目標」在導航器裏存放模式與各清單的位置。
    layout: Targets,
    apply: SetTargetsFn,
    lookup: LookupNodeFn,
}

// SAFETY: 指標指向遊戲自己的執行檔，整個程序存續期間固定，且只在遊戲主執行緒使用（`serve`）。
unsafe impl Send for Located {}
// SAFETY: 與 `Send` 相同：永遠不會兩個執行緒同時使用。
unsafe impl Sync for Located {}

static LOCATED: OnceLock<Option<Located>> = OnceLock::new();

/// 若應用程式有新的路線要求，在此回應。
///
/// # Safety
/// 只可在遊戲主執行緒呼叫（每幀結束時，遊戲本身也在那時改路線）。
pub unsafe fn serve() {
    let Some(bridge) = bridge::get() else { return };
    let block = &bridge.route;
    let request = block.request.load(Ordering::Acquire);
    if request == block.answered.load(Ordering::Relaxed) {
        return;
    }
    let action = RouteAction::from_code(block.action.load(Ordering::Acquire));
    let node = block.node.load(Ordering::Acquire);
    let count = (block.via_count.load(Ordering::Acquire) as usize).min(block.vias.len());
    let mut vias: Vec<u64> = Vec::with_capacity(count);
    for slot in &block.vias[..count] {
        vias.push(slot.load(Ordering::Acquire));
    }
    // SAFETY: 在遊戲主執行緒（`serve` 的約定），零件由 `locate_pieces` 找到並核對過。
    let answer = match (LOCATED.get_or_init(|| unsafe { locate_pieces() }), action) {
        // SAFETY: 同上：在遊戲主執行緒，`located` 即 `locate_pieces` 找到的樣子。
        (Some(located), Some(action)) => unsafe { apply_request(located, action, node, &vias) },
        (None, _) => RouteAnswer::Unsupported,
        (_, None) => RouteAnswer::Unexpected,
    };
    log!("route: {action:?} node {node:#x} via {vias:x?}: {answer:?}");
    block.answer.store(answer as i32, Ordering::Relaxed);
    block.answered.store(request, Ordering::Release);
}

/// 讀出導航器現時的路線、規劃改動（[`draft_route`]），再把結果交回去。
///
/// # Safety
/// 在遊戲主執行緒，`located` 即 `locate_pieces` 找到的樣子。
unsafe fn apply_request(located: &Located, action: RouteAction, uid: u64, vias: &[u64]) -> RouteAnswer {
    // SAFETY: 全域變數、導航器偏移與兩個函數都在遊戲自己的程式碼裏按確切形狀找到
    // （`locate_pieces`）；核心物件只在已設定時讀取，其清單只按 `layout` 核對後讀取。
    // 交給遊戲的清單在呼叫期間存活，遊戲會自行複製。
    unsafe {
        let core = *located.core_slot;
        if core.is_null() {
            return RouteAnswer::Unexpected;
        }
        let navigator = core.add(located.nav_offset);
        let node = match action {
            RouteAction::End => None,
            RouteAction::AddStop | RouteAction::Go | RouteAction::Follow | RouteAction::RemoveStop => match (located.lookup)(core, uid) {
                found if found.is_null() => return RouteAnswer::NoSuchNode,
                found => Some(make_target(found as usize)),
            },
        };
        let mut via_targets: Vec<NavTarget> = Vec::with_capacity(vias.len());
        for &via in vias {
            match (located.lookup)(core, via) {
                found if found.is_null() => return RouteAnswer::NoSuchNode,
                found => via_targets.push(make_target(found as usize)),
            }
        }
        let layout = located.layout;
        let (Some(route), Some(waypoints)) =
            (read_targets(navigator.add(layout.route)), read_targets(navigator.add(layout.waypoints)))
        else {
            return RouteAnswer::Unexpected;
        };
        let mode = (navigator.add(layout.mode) as *const u32).read();
        let drafted = match action {
            RouteAction::Follow => draft_follow(mode, &via_targets, node),
            _ => {
                let truck = current_truck_xz();
                draft_route(action, mode, &route, &waypoints, node, &|stop: &NavTarget| node_xz(stop), truck)
            }
        };
        let RouteDraft { mode_code, ordered, added_order } = match drafted {
            Ok(draft) => draft,
            Err(answer) => return answer,
        };
        let alloc_tag = (navigator.add(layout.waypoints) as *const GameArray).read().alloc_tag;
        (located.apply)(
            navigator,
            mode_code,
            &array_view(alloc_tag, &[]),
            &array_view(alloc_tag, &ordered),
            navigator.add(layout.avoid) as *const GameArray,
            &array_view(alloc_tag, &added_order),
        );
    }
    RouteAnswer::Done
}

/// 把一組目標包成遊戲 `array_t` 的樣子（空清單的資料指標為空）。
fn array_view(alloc_tag: usize, stops: &[NavTarget]) -> GameArray {
    GameArray {
        alloc_tag,
        items: if stops.is_empty() { std::ptr::null() } else { stops.as_ptr() },
        total: stops.len() as u64,
        room: stops.len() as u64,
    }
}

/// 地圖節點的位置（x, z，單位 1/256 米，遊戲即如此存放：route.rs）。每個目標的節點
/// 都是遊戲自己的，來自導航器的清單或節點表（讀取時已核對）。
fn node_xz(stop: &NavTarget) -> [f32; 2] {
    let at = node_addr(stop) as *const i32;
    // SAFETY: 節點是遊戲自己的（見上），位置欄位即在其開頭。
    unsafe { [at.read_unaligned() as f32 / 256.0, at.add(2).read_unaligned() as f32 / 256.0] }
}

/// 貨車現時位置（x, z）；遙測未就緒時當作原點。
fn current_truck_xz() -> [f32; 2] {
    bridge::get()
        .and_then(|bridge| bridge.plugin.telemetry.read())
        .map_or([0.0; 2], |telemetry| [telemetry.x as f32, telemetry.z as f32])
}

/// 一條待交給導航器的路線：模式、依路線次序的途經點（跑任務時最後是任務目的地）、
/// 以及依加入次序的途經點。
#[derive(Debug, PartialEq)]
struct RouteDraft {
    mode_code: u32,
    ordered: Vec<NavTarget>,
    added_order: Vec<NavTarget>,
}

/// 模式是否屬於任務（任務目的地由遊戲保留）。
fn is_job_mode(mode: u32) -> bool {
    matches!(mode, 1..=4 | 6 | 7)
}

/// 收尾一份草稿：任務保留原模式；否則有途經點是模式 5、沒有是模式 0。
fn finish_draft(on_job: bool, mode: u32, ordered: Vec<NavTarget>, added_order: Vec<NavTarget>) -> RouteDraft {
    let mode_code = if on_job {
        mode
    } else if added_order.is_empty() {
        0
    } else {
        5
    };
    RouteDraft { mode_code, ordered, added_order }
}

/// 途經點之後接上任務目的地（有的話）。
fn with_destination(stops: &[NavTarget], destination: Option<NavTarget>) -> Vec<NavTarget> {
    let mut route: Vec<NavTarget> = stops.to_vec();
    if let Some(destination) = destination {
        route.push(destination);
    }
    route
}

/// `action` 之後的路線，由導航器現時的 `mode`、`route`、`waypoints`（見 [`RouteDraft`]）
/// 與所求地點（`node`，前往或加站時）推得。遊戲不容許時回傳拒絕原因。一站加在繞路
/// 最少之處（[`cheapest_gap`]），按各點位置（`place`，x z）與貨車位置（`truck`）衡量。
fn draft_route(
    action: RouteAction,
    mode: u32,
    route: &[NavTarget],
    waypoints: &[NavTarget],
    node: Option<NavTarget>,
    place: &dyn Fn(&NavTarget) -> [f32; 2],
    truck: [f32; 2],
) -> Result<RouteDraft, RouteAnswer> {
    let on_job = is_job_mode(mode);
    // 跑任務時路線是途經點加任務目的地；不是這個形狀便是誤讀。
    let destination: Option<NavTarget> = match (on_job, route.split_last()) {
        (true, Some((destination, before))) if before.len() == waypoints.len() => Some(*destination),
        (true, _) => return Err(RouteAnswer::Unexpected),
        (false, _) => None,
    };
    let ordered: &[NavTarget] = &route[..route.len() - usize::from(destination.is_some())];
    match (action, node) {
        (RouteAction::End, _) => Ok(finish_draft(on_job, mode, with_destination(&[], destination), Vec::new())),
        (RouteAction::Go, _) if on_job => Err(RouteAnswer::OnJob),
        (RouteAction::Go, Some(node)) => Ok(finish_draft(on_job, mode, vec![node], vec![node])),
        (RouteAction::AddStop, Some(node)) => {
            if waypoints.iter().any(|stop| node_addr(stop) == node_addr(&node)) {
                return Err(RouteAnswer::AlreadyThere);
            }
            if waypoints.len() as u64 >= WAYPOINT_CAP {
                return Err(RouteAnswer::Full);
            }
            // 加在繞路最少之處，與遊戲地圖加站相同（owner 2026-10-21：由 A 到 F，
            // 先加 D 再加 B，得 A B D F）。而且要在路線終點之前：任務目的地，
            // 或沒有任務時的最後一個途經點（曾加在其後，路線便在該站結束）。
            let (stops, end) = match (on_job, ordered.split_last()) {
                (false, Some((end, stops))) => (stops, Some(end)),
                _ => (ordered, destination.as_ref()),
            };
            let gap = cheapest_gap(stops, end, &node, place, truck);
            let tail: &[NavTarget] = end.map(std::slice::from_ref).unwrap_or_default();
            let mut new_ordered: Vec<NavTarget> = Vec::with_capacity(stops.len() + 1 + tail.len());
            new_ordered.extend_from_slice(&stops[..gap]);
            new_ordered.push(node);
            new_ordered.extend_from_slice(&stops[gap..]);
            new_ordered.extend_from_slice(tail);
            let mut new_added: Vec<NavTarget> = waypoints.to_vec();
            new_added.push(node);
            Ok(finish_draft(on_job, mode, new_ordered, new_added))
        }
        (RouteAction::RemoveStop, Some(node)) => {
            // 只移除該節點一個途經點：路線次序與加入次序同步剔除，
            // 其餘停靠與任務目的地原樣保留；剔空且無任務即無路線（模式 0）。
            if destination.is_some_and(|end| node_addr(&end) == node_addr(&node)) {
                // 任務目的地歸遊戲保留，不可由取消停靠移除。
                return Err(RouteAnswer::Unexpected);
            }
            if !waypoints.iter().any(|stop| node_addr(stop) == node_addr(&node)) {
                // 本來就不是途經點：已是想要的狀態，據實回報。
                return Err(RouteAnswer::AlreadyThere);
            }
            let kept_ordered: Vec<NavTarget> = ordered
                .iter()
                .copied()
                .filter(|stop| node_addr(stop) != node_addr(&node))
                .collect();
            let kept_added: Vec<NavTarget> = waypoints
                .iter()
                .copied()
                .filter(|stop| node_addr(stop) != node_addr(&node))
                .collect();
            Ok(finish_draft(on_job, mode, with_destination(&kept_ordered, destination), kept_added))
        }
        (RouteAction::Go | RouteAction::AddStop | RouteAction::RemoveStop, None) => Err(RouteAnswer::Unexpected),
        // 經途經點跟隨路線：`draft_follow`。
        (RouteAction::Follow, _) => Err(RouteAnswer::Unexpected),
    }
}

/// `new` 插進 `stops`（依路線次序，在路線終點 `end` 之前）哪個位置繞路最少：回傳插入
/// 索引。每個空隙的路程——由貨車到第一站、站與站之間、再到終點——以直線衡量，
/// 與插入 `new` 後的同一段比較；取最少者中的第一個。
fn cheapest_gap(
    stops: &[NavTarget],
    end: Option<&NavTarget>,
    new: &NavTarget,
    place: &dyn Fn(&NavTarget) -> [f32; 2],
    truck: [f32; 2],
) -> usize {
    let straight = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let at = place(new);
    let mut best_gap: usize = stops.len();
    let mut best_added: f32 = f32::INFINITY;
    for gap in 0..=stops.len() {
        let from = if gap == 0 { truck } else { place(&stops[gap - 1]) };
        let to = stops.get(gap).or(end).map(place);
        let added = straight(from, at) + to.map_or(0.0, |to| straight(at, to) - straight(from, to));
        if added < best_added {
            best_added = added;
            best_gap = gap;
        }
    }
    best_gap
}

/// 經 `vias`（依序）到 `node` 的路線，每個都是遊戲地圖上看得見的途經點，即玩家在
/// YestPlay 挑的那條路線：不在任務中（任務目的地由遊戲保留）。
fn draft_follow(mode: u32, vias: &[NavTarget], node: Option<NavTarget>) -> Result<RouteDraft, RouteAnswer> {
    if is_job_mode(mode) {
        return Err(RouteAnswer::OnJob);
    }
    let Some(node) = node else { return Err(RouteAnswer::Unexpected) };
    if vias.len() as u64 >= WAYPOINT_CAP {
        return Err(RouteAnswer::Full);
    }
    let mut route: Vec<NavTarget> = vias.to_vec();
    route.push(node);
    Ok(RouteDraft { mode_code: 5, ordered: route.clone(), added_order: route })
}

/// 一組清單裏的目標，若它讀起來確是一組清單。
///
/// # Safety
/// `list` 指向一組遊戲的目標 `array_t`（導航器的）。
unsafe fn read_targets(list: *const u8) -> Option<Vec<NavTarget>> {
    // SAFETY: `list` 是 `array_t`（呼叫者的約定）；只在其數量合理且資料已設定時讀取。
    let stops: Vec<NavTarget> = unsafe {
        let array = &*(list as *const GameArray);
        if array.total > TARGET_SANITY_CAP || (array.total > 0 && array.items.is_null()) {
            return None;
        }
        std::slice::from_raw_parts(array.items, array.total as usize).to_vec()
    };
    let plausible = stops.iter().all(|stop| stop[16..20] == [2, 0, 0, 0] && node_addr(stop) != 0);
    plausible.then_some(stops)
}

fn node_addr(stop: &NavTarget) -> usize {
    usize::from_le_bytes(stop[8..16].try_into().unwrap())
}

fn make_target(node: usize) -> NavTarget {
    let mut stop: NavTarget = [0u8; 0x18];
    stop[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    stop[8..16].copy_from_slice(&node.to_le_bytes());
    stop[16..20].copy_from_slice(&2u32.to_le_bytes());
    stop
}

/// 在執行中的遊戲程式碼裏找齊各件零件；任何一件不是恰好一處便回傳 `None`（並記錄）。
///
/// # Safety
/// 在遊戲程序內（外掛程式載入其中）。
unsafe fn locate_pieces() -> Option<Located> {
    // SAFETY: 在遊戲程序內（本函數的約定）。
    let found = unsafe { search_pieces() };
    if found.is_none() {
        log!("waypoint: the game's waypoint code isn't the version YestPlay knows; waypoints can't be added");
    }
    found
}

/// [`locate_pieces`] 的實際搜尋；找不到時回傳 `None`，由呼叫者記錄。
///
/// # Safety
/// 在遊戲程序內（外掛程式載入其中）。
unsafe fn search_pieces() -> Option<Located> {
    // SAFETY: 不給名稱即遊戲自己的執行檔，整個程序存續期間都映射着。
    let base = unsafe { GetModuleHandleW(None) }.ok()?.0 as usize;
    // SAFETY: `base` 是遊戲執行檔，如其映射的樣子。
    let image = unsafe { Image::of(base) }?;
    let (core_addr, navigator, apply_addr, lookup_addr, layout) = find_pieces(&image)?;
    log!(
        "waypoint: game code found: core {:#x}, navigator +{navigator:#x}, set targets {:#x}, find node {:#x};              in the navigator: mode +{:#x}, route +{:#x}, avoid +{:#x}, waypoints +{:#x}",
        core_addr - base,
        apply_addr - base,
        lookup_addr - base,
        layout.mode,
        layout.route,
        layout.avoid,
        layout.waypoints
    );
    // SAFETY: 每個位址都是其模式所指函數的開頭，在遊戲程式碼裏恰好找到一處；
    // 模式亦釘死了呼叫約定（`SetTargetsFn`、`LookupNodeFn`）。
    let (apply, lookup) = unsafe {
        (std::mem::transmute::<usize, SetTargetsFn>(apply_addr), std::mem::transmute::<usize, LookupNodeFn>(lookup_addr))
    };
    Some(Located { core_slot: core_addr as *const *mut u8, nav_offset: navigator, layout, apply, lookup })
}

/// 遊戲程式碼（`image`，其執行檔如映射的樣子）裏的各件零件：核心物件的全域變數、
/// 導航器在該物件中的偏移、「設定目標」、按 uid 查節點的函數，以及「設定目標」存放
/// 模式與各清單之處（由其指令讀出）；任何一件不是恰好一處、或對不上，便回傳 `None`。
fn find_pieces(image: &Image) -> Option<(usize, usize, usize, usize, Targets)> {
    let (core_addr, navigator) = image.core_and_nav_offset()?;
    let apply_addr = image.unique_masked(&SET_TARGETS)?;
    let layout = read_set_targets(image.code_at(apply_addr, 0xb0)?)?;
    let lookup_addr = image.lookup_node_fn()?;
    Some((core_addr, navigator, apply_addr, lookup_addr, layout))
}

/// 一個按 uid 在物件 `+0x38` 的表裏查找的函數開頭（`lea rbx, [rcx+38h]`）。
const TABLE38_LOOKUP_HEAD: &[u8] = &[
    0x48, 0x89, 0x54, 0x24, 0x10, 0x53, 0x48, 0x83, 0xec, 0x40, 0x48, 0x8d, 0x59, 0x38, 0x48, 0x8b, 0xcb, 0x48, 0x8d,
    0x54, 0x24, 0x58, 0xe8,
];

/// 遊戲執行檔，如映射在它程序裏的樣子。
pub(crate) struct Image {
    origin: usize,
    /// 整個映像映射後的大小（其 `SizeOfImage`）：不讀它以外的任何東西。
    mapped_len: usize,
    code_range: (usize, usize),
    const_range: (usize, usize),
    /// 其 unwind 表（`.pdata`）：每個函數的起訖之處。
    unwind_range: Option<(usize, usize)>,
}

/// 讀映射映像標頭裏的一個 u16。
///
/// # Safety
/// `base` 是映射映像的開頭，`at` 在其標頭之內。
unsafe fn header_u16(base: usize, at: usize) -> usize {
    // SAFETY: PE 標頭就在映射映像開頭（呼叫者的約定），按其原樣讀取。
    (unsafe { (base as *const u8).add(at).cast::<u16>().read_unaligned() }) as usize
}

/// 讀映射映像標頭裏的一個 u32。
///
/// # Safety
/// `base` 是映射映像的開頭，`at` 在其標頭之內。
unsafe fn header_u32(base: usize, at: usize) -> usize {
    // SAFETY: 同 `header_u16`。
    (unsafe { (base as *const u8).add(at).cast::<u32>().read_unaligned() }) as usize
}

/// 名稱為 `name` 的區段的（位址，大小），若映像有這個區段。
///
/// # Safety
/// `base` 是映射映像的開頭，`header`／`count`／`optional` 由其標頭讀出。
unsafe fn section_range(base: usize, header: usize, count: usize, optional: usize, name: &[u8]) -> Option<(usize, usize)> {
    for index in 0..count {
        let at = header + 24 + optional + index * 40;
        // SAFETY: 一個區段標頭的名稱，在映像映射的標頭之內。
        let bytes: &[u8] = unsafe { std::slice::from_raw_parts((base + at) as *const u8, 8) };
        if bytes.starts_with(name) {
            // SAFETY: 同上，區段標頭的欄位。
            return Some((base + unsafe { header_u32(base, at + 12) }, unsafe { header_u32(base, at + 8) }));
        }
    }
    None
}

impl Image {
    /// 映射在 `base` 的映像：其程式碼、常數與 unwind 表。
    ///
    /// # Safety
    /// `base` 是映射在本程序的一個模組（PE 映像）的開頭，且在 `Image` 存活期間一直映射着。
    pub(crate) unsafe fn of(base: usize) -> Option<Self> {
        // SAFETY: `base` 是映射映像的開頭（本函數的約定）。
        let header = unsafe { header_u32(base, 0x3c) };
        // SAFETY: 同上。
        let count = unsafe { header_u16(base, header + 6) };
        // SAFETY: 同上。
        let optional = unsafe { header_u16(base, header + 20) };
        Some(Image {
            origin: base,
            // optional header 的 SizeOfImage。
            // SAFETY: 同上。
            mapped_len: unsafe { header_u32(base, header + 24 + 56) },
            // SAFETY: 同上。
            code_range: unsafe { section_range(base, header, count, optional, b".text\0") }?,
            // SAFETY: 同上。
            const_range: unsafe { section_range(base, header, count, optional, b".rdata\0") }?,
            // SAFETY: 同上。
            unwind_range: unsafe { section_range(base, header, count, optional, b".pdata\0") },
        })
    }

    /// 映像在位址 `at` 的 `len` 個位元組，若它們落在映像之內。
    pub(crate) fn code_at(&self, at: usize, len: usize) -> Option<&[u8]> {
        self.slice_at_rva(at.checked_sub(self.origin)?, len)
    }

    /// 映像在 `rva` 的 `len` 個位元組，若它們落在映像之內。
    fn slice_at_rva(&self, rva: usize, len: usize) -> Option<&[u8]> {
        // SAFETY: 在映射映像之內（已按其大小核對），整個程序存續期間都映射着。
        (rva.checked_add(len)? <= self.mapped_len)
            .then(|| unsafe { std::slice::from_raw_parts((self.origin + rva) as *const u8, len) })
    }

    /// 容納位址 `at` 處程式碼的函數由何處開始，由 unwind 表得出：分幾部分寫的函數
    /// （後面部分的 unwind 資訊鏈到前一部分）由其第一部分開始之處算起。
    pub(crate) fn function_start(&self, at: usize) -> Option<usize> {
        let (table, len) = self.unwind_range?;
        let rva = at.checked_sub(self.origin)?;
        let entry = |i: usize| {
            // SAFETY: unwind 表的一項，在該區段之內（`i` 小於其項數）。
            let field = |which: usize| (unsafe { ((table + i * 12 + which * 4) as *const u32).read_unaligned() }) as usize;
            (field(0), field(1), field(2))
        };
        // 各項按程式碼起始位置排序：取在 `rva` 或之前開始的最後一項。
        let (mut low, mut high) = (0, len / 12);
        while low < high {
            let middle = (low + high) / 2;
            if entry(middle).0 <= rva {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let (mut start, end, mut unwind) = entry(low.checked_sub(1)?);
        if rva >= end {
            return None;
        }
        let mut hops = 0;
        while hops < 16 {
            // UNWIND_INFO：旗標在第一個位元組的高五位，unwind code 的數量在第三個位元組；
            // 若是鏈接的（UNW_FLAG_CHAININFO），前一部分的那一項就跟在 codes 之後
            // （codes 數量湊成偶數）。
            let info = self.slice_at_rva(unwind, 4)?;
            if (info[0] >> 3) & 0x4 == 0 {
                return Some(self.origin + start);
            }
            let parent = self.slice_at_rva(unwind + 4 + (usize::from(info[2]).next_multiple_of(2)) * 2, 12)?;
            let field = |i: usize| u32::from_le_bytes(parent[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
            (start, unwind) = (field(0), field(2));
            hops += 1;
        }
        None
    }

    fn code_bytes(&self) -> &[u8] {
        // SAFETY: 映像的程式碼區段，整個程序存續期間都映射着（`Image::of`）。
        unsafe { std::slice::from_raw_parts(self.code_range.0 as *const u8, self.code_range.1) }
    }

    fn const_bytes(&self) -> &[u8] {
        // SAFETY: 映像的常數區段，整個程序存續期間都映射着（`Image::of`）。
        unsafe { std::slice::from_raw_parts(self.const_range.0 as *const u8, self.const_range.1) }
    }

    /// `pattern` 在程式碼裏由何處開始，若恰好一處（其中的 `None`：任何位元組）。
    pub(crate) fn unique_masked(&self, pattern: &[Option<u8>]) -> Option<usize> {
        let mut hit: Option<usize> = None;
        for (offset, window) in self.code_bytes().windows(pattern.len()).enumerate() {
            if !masked_window_matches(window, pattern) {
                continue;
            }
            if hit.is_some() {
                return None;
            }
            hit = Some(offset);
        }
        hit.map(|offset| self.code_range.0 + offset)
    }

    /// 位址 `at`（程式碼裏的一個位址）處 RIP 相對 lea 指向何處。
    fn lea_destination(&self, at: usize) -> Option<usize> {
        let offset = at.checked_sub(self.code_range.0)?;
        let bytes = self.code_bytes().get(offset..offset + 7)?;
        let rip_relative = (bytes[0] == 0x48 || bytes[0] == 0x4c) && bytes[1] == 0x8d && bytes[2] & 0xc7 == 0x05;
        if !rip_relative {
            return None;
        }
        let displacement = i32::from_le_bytes(bytes[3..7].try_into().unwrap()) as isize;
        Some((at + 7).wrapping_add_signed(displacement))
    }

    pub(crate) fn constant(&self, text: &[u8]) -> Option<usize> {
        for (offset, window) in self.const_bytes().windows(text.len()).enumerate() {
            if window == text {
                return Some(self.const_range.0 + offset);
            }
        }
        None
    }

    /// 載入位址 `target` 的程式碼（RIP 相對 lea），若恰好一處如此。
    pub(crate) fn unique_load(&self, target: usize) -> Option<usize> {
        let mut hit: Option<usize> = None;
        for index in 0..self.code_bytes().len().saturating_sub(7) {
            let at = self.code_range.0 + index;
            if self.lea_destination(at) != Some(target) {
                continue;
            }
            if hit.is_some() {
                return None;
            }
            hit = Some(at);
        }
        hit
    }

    /// 遊戲的節點查找：在形狀相同的查找函數之中，邊界檢查裏點名了節點表
    /// （`array_t<node_item_t*>`）的那一個。
    fn lookup_node_fn(&self) -> Option<usize> {
        let name = self.constant(b"??A?$array_t@PEAVnode_item_t@prism@@@prism@@QEAAAEAPEAVnode_item_t@1@_K@Z\0")?;
        let code = self.code_bytes();
        let mut hit: Option<usize> = None;
        for (offset, window) in code.windows(TABLE38_LOOKUP_HEAD.len()).enumerate() {
            if window != TABLE38_LOOKUP_HEAD {
                continue;
            }
            let names_table = (offset..(offset + 0x80).min(code.len() - 7))
                .any(|i| self.lea_destination(self.code_range.0 + i) == Some(name));
            if !names_table {
                continue;
            }
            if hit.is_some() {
                return None;
            }
            hit = Some(offset);
        }
        hit.map(|offset| self.code_range.0 + offset)
    }

    /// 持有核心物件的全域變數與導航器在其中的偏移，由 `truck.navigation.distance`
    /// 的遙測 getter（就註冊在其名稱旁邊）得出：`sub rsp, 28h; mov rax, [global]`，
    /// 然後 `lea rcx, [rax + navigator]`（與 crates/host/src/route.rs 的找法相同）。
    fn core_and_nav_offset(&self) -> Option<(usize, usize)> {
        let name = self.constant(b"truck.navigation.distance\0")?;
        let code = self.code_bytes();
        let sites = (0..code.len() - 7).map(|i| self.code_range.0 + i).filter(|&at| self.lea_destination(at) == Some(name));
        for site in sites {
            for back in 1..=64 {
                let Some(getter) = self.lea_destination(site - back) else { continue };
                let Some(bytes) = getter.checked_sub(self.code_range.0).and_then(|start| code.get(start..start + 48))
                else {
                    continue;
                };
                if bytes[..4] != [0x48, 0x83, 0xec, 0x28] || bytes[4..7] != [0x48, 0x8b, 0x05] {
                    continue;
                }
                let global =
                    (getter + 11).wrapping_add_signed(i32::from_le_bytes(bytes[7..11].try_into().unwrap()) as isize);
                let at = (11..41).find(|&i| bytes[i..i + 3] == [0x48, 0x8d, 0x88])?;
                return Some((global, u32::from_le_bytes(bytes[at + 3..at + 7].try_into().unwrap()) as usize));
            }
        }
        None
    }
}

/// 一個視窗是否符合帶遮罩的模式（`None`：任何位元組）。
fn masked_window_matches(window: &[u8], pattern: &[Option<u8>]) -> bool {
    window.iter().zip(pattern).all(|(byte, wanted)| wanted.is_none_or(|w| *byte == w))
}

/// 遊戲執行檔檔案按 Windows 映射方式排好的樣子：先標頭，然後每個區段放在其位址
/// （好讓在檔案裏找遊戲程式碼與在遊戲裏找一樣：`YESTPLAY_GAME_EXES`）。
#[cfg(test)]
pub(crate) fn mapped(file: &[u8]) -> Vec<u8> {
    let read16 = |at: usize| u16::from_le_bytes([file[at], file[at + 1]]) as usize;
    let read32 = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let header = read32(0x3c);
    let count = read16(header + 6);
    let optional = read16(header + 20);
    let mut image: Vec<u8> = vec![0u8; read32(header + 24 + 56)];
    let headers = read32(header + 24 + 60);
    image[..headers].copy_from_slice(&file[..headers]);
    for index in 0..count {
        let at = header + 24 + optional + index * 40;
        let address = read32(at + 12);
        let raw_size = read32(at + 16);
        let raw = read32(at + 20);
        let size = raw_size.min(image.len() - address).min(file.len() - raw);
        image[address..address + size].copy_from_slice(&file[raw..raw + size]);
    }
    image
}

/// `YESTPLAY_GAME_EXES` 點名的每個遊戲版本執行檔（路徑以 `;` 分隔），按 Windows 映射的樣子。
#[cfg(test)]
pub(crate) fn game_exes() -> Vec<(String, Vec<u8>)> {
    let listed = std::env::var("YESTPLAY_GAME_EXES").expect("YESTPLAY_GAME_EXES");
    let mut exes: Vec<(String, Vec<u8>)> = Vec::new();
    for exe in listed.split(';') {
        if exe.is_empty() {
            continue;
        }
        exes.push((exe.to_owned(), mapped(&std::fs::read(exe).unwrap())));
    }
    exes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 在 `YESTPLAY_GAME_EXES` 點名的每個遊戲版本（ETS2 的、ATS 的）裏找到的途經點
    /// 程式碼，每件恰好一處，印出來。
    #[test]
    #[ignore = "needs game executables: YESTPLAY_GAME_EXES"]
    fn waypoint_code_found_in_each_game_build() {
        for (exe, image) in game_exes() {
            let base = image.as_ptr() as usize;
            // SAFETY: `image` 按映射的 PE 映像排好，搜尋期間一直存活。
            let found = unsafe { Image::of(base) }.as_ref().and_then(find_pieces);
            let found = found.map(|(core_addr, navigator, apply_addr, lookup_addr, layout)| {
                (core_addr - base, navigator, apply_addr - base, lookup_addr - base, layout)
            });
            println!("{exe}: core, navigator, set targets, find node, its lists {found:x?}");
            assert!(found.is_some(), "{exe}: the waypoint code isn't found");
        }
    }

    fn node_list(stops: &[NavTarget]) -> Vec<usize> {
        stops.iter().map(node_addr).collect()
    }

    /// 測試目標所在之處：每個節點的編號，當作沿一條路向東的米數（0x10 即 16 米外）。
    fn east_only(stop: &NavTarget) -> [f32; 2] {
        [node_addr(stop) as f32, 0.0]
    }

    /// 在一條直路上、貨車在路的起點時呼叫 `draft_route`。
    fn draft_on_line(
        action: RouteAction,
        mode: u32,
        route: &[NavTarget],
        waypoints: &[NavTarget],
        node: Option<NavTarget>,
    ) -> Result<RouteDraft, RouteAnswer> {
        super::draft_route(action, mode, route, waypoints, node, &east_only, [0.0, 0.0])
    }

    #[test]
    fn stop_added_before_job_destination_keeping_job_mode() {
        let (a, b, destination, new) = (make_target(0xa0), make_target(0xb0), make_target(0xd0), make_target(0xe0));
        let planned = draft_on_line(RouteAction::AddStop, 1, &[a, b, destination], &[b, a], Some(new)).unwrap();
        assert_eq!(planned.mode_code, 1);
        assert_eq!(node_list(&planned.ordered), [0xa0, 0xb0, 0xe0, 0xd0]);
        // 加入次序，新的一站排最後。
        assert_eq!(node_list(&planned.added_order), [0xb0, 0xa0, 0xe0]);
        // 任務尚無途經點。
        let planned = draft_on_line(RouteAction::AddStop, 1, &[destination], &[], Some(new)).unwrap();
        assert_eq!(node_list(&planned.ordered), [0xe0, 0xd0]);
    }

    #[test]
    fn without_job_stop_goes_before_route_end() {
        let (a, new) = (make_target(0xa0), make_target(0xe0));
        // 沒有路線：這一站就是路線（模式 5，遊戲給只有途經點的路線）。
        let planned = draft_on_line(RouteAction::AddStop, 0, &[], &[], Some(new)).unwrap();
        assert_eq!((planned.mode_code, node_list(&planned.ordered)), (5, vec![0xe0]));
        // 路線在最後一個途經點結束：新站加在其前，不論它在哪裏（此處在其後）。
        let planned = draft_on_line(RouteAction::AddStop, 5, &[a], &[a], Some(new)).unwrap();
        assert_eq!(node_list(&planned.ordered), [0xe0, 0xa0]);
        // 前往：只有那個地點。
        let planned = draft_on_line(RouteAction::Go, 5, &[a], &[a], Some(new)).unwrap();
        assert_eq!(
            (planned.mode_code, node_list(&planned.ordered), node_list(&planned.added_order)),
            (5, vec![0xe0], vec![0xe0])
        );
    }

    #[test]
    fn stop_inserted_where_it_adds_least_way() {
        // 由 A（貨車，在 0）到 0x60 的 F，0x20 的 B 與 0x40 的 D 在路上
        // （owner 2026-10-21）：先加 D 再加 B，得 A B D F，不是 A D B F。
        let (b, d, f) = (make_target(0x20), make_target(0x40), make_target(0x60));
        let with_d = draft_on_line(RouteAction::AddStop, 5, &[f], &[f], Some(d)).unwrap();
        assert_eq!(node_list(&with_d.ordered), [0x40, 0x60]);
        let with_b = draft_on_line(RouteAction::AddStop, 5, &with_d.ordered, &with_d.added_order, Some(b)).unwrap();
        assert_eq!(node_list(&with_b.ordered), [0x20, 0x40, 0x60]);
        // 加入次序維持原樣。
        assert_eq!(node_list(&with_b.added_order), [0x60, 0x40, 0x20]);
        // 任務中亦然：目的地排最後。
        let with_d = draft_on_line(RouteAction::AddStop, 1, &[f], &[], Some(d)).unwrap();
        let with_b = draft_on_line(RouteAction::AddStop, 1, &with_d.ordered, &with_d.added_order, Some(b)).unwrap();
        assert_eq!(node_list(&with_b.ordered), [0x20, 0x40, 0x60]);
        // 一站偏離路線：加在它離得最近的那一段之間。
        let off = |x: f32, z: f32| {
            move |stop: &NavTarget| match node_addr(stop) {
                0x99 => [x, z],
                node => [node as f32, 0.0],
            }
        };
        let side = make_target(0x99);
        let planned = super::draft_route(
            RouteAction::AddStop,
            5,
            &with_b.ordered,
            &[],
            Some(side),
            &off(0x30 as f32, 10.0),
            [0.0; 2],
        );
        assert_eq!(node_list(&planned.unwrap().ordered), [0x20, 0x99, 0x40, 0x60]);
    }

    #[test]
    fn ending_route_or_job_stops() {
        let (a, destination) = (make_target(0xa0), make_target(0xd0));
        let planned = draft_on_line(RouteAction::End, 5, &[a], &[a], None).unwrap();
        assert_eq!(planned, RouteDraft { mode_code: 0, ordered: vec![], added_order: vec![] });
        // 任務中：前往目的地的路保留。
        let planned = draft_on_line(RouteAction::End, 2, &[a, destination], &[a], None).unwrap();
        assert_eq!((planned.mode_code, node_list(&planned.ordered), planned.added_order.len()), (2, vec![0xd0], 0));
    }

    #[test]
    fn removing_one_stop_keeps_the_rest_and_destination() {
        let (a, b, destination) = (make_target(0xa0), make_target(0xb0), make_target(0xd0));
        // 任務中移除中間一站：其餘停靠與目的地保留，模式不變。
        let planned = draft_on_line(RouteAction::RemoveStop, 1, &[a, b, destination], &[b, a], Some(a)).unwrap();
        assert_eq!(planned.mode_code, 1);
        assert_eq!(node_list(&planned.ordered), [0xb0, 0xd0]);
        assert_eq!(node_list(&planned.added_order), [0xb0]);
        // 無任務移除唯一一站：路線結束（模式 0）。
        let planned = draft_on_line(RouteAction::RemoveStop, 5, &[a], &[a], Some(a)).unwrap();
        assert_eq!(planned, RouteDraft { mode_code: 0, ordered: vec![], added_order: vec![] });
        // 本來不是途經點：據實回報，不假裝已移除。
        assert_eq!(
            draft_on_line(RouteAction::RemoveStop, 5, &[a], &[a], Some(b)),
            Err(RouteAnswer::AlreadyThere)
        );
        // 任務目的地不可移除。
        assert_eq!(
            draft_on_line(RouteAction::RemoveStop, 1, &[a, destination], &[a], Some(destination)),
            Err(RouteAnswer::Unexpected)
        );
    }

    #[test]
    fn following_route_through_waypoints_to_end() {
        let ([a, b, end], job) = ([make_target(0x10), make_target(0x20), make_target(0x30)], 1);
        let planned = draft_follow(5, &[a, b], Some(end)).unwrap();
        assert_eq!(
            (planned.mode_code, node_list(&planned.ordered), node_list(&planned.added_order)),
            (5, vec![0x10, 0x20, 0x30], vec![0x10, 0x20, 0x30])
        );
        assert_eq!(node_list(&draft_follow(0, &[], Some(end)).unwrap().ordered), vec![0x30]);
        assert_eq!(draft_follow(job, &[a], Some(end)), Err(RouteAnswer::OnJob));
    }

    #[test]
    fn refusing_what_game_would_not_allow() {
        let (a, destination, new) = (make_target(0xa0), make_target(0xd0), make_target(0xe0));
        // 任務目的地仍歸任務所有。
        assert_eq!(draft_on_line(RouteAction::Go, 1, &[destination], &[], Some(new)), Err(RouteAnswer::OnJob));
        assert_eq!(draft_on_line(RouteAction::AddStop, 5, &[a], &[a], Some(a)), Err(RouteAnswer::AlreadyThere));
        let ten: Vec<NavTarget> = (1..=10).map(|i| make_target(i * 0x10)).collect();
        assert_eq!(draft_on_line(RouteAction::AddStop, 5, &ten, &ten, Some(new)), Err(RouteAnswer::Full));
        // 任務路線不是途經點加目的地：誤讀，所以甚麼都不做。
        assert_eq!(draft_on_line(RouteAction::AddStop, 1, &[a], &[a], Some(new)), Err(RouteAnswer::Unexpected));
    }

    #[test]
    fn target_is_map_node_as_game_writes_it() {
        // 如在遊戲裏讀到的：地圖節點 0x2432d8e4660 的途經點（最後四個位元組是填充）。
        let mut seen = make_target(0x2432d8e4660);
        seen[20..24].copy_from_slice(&0xd4u32.to_le_bytes());
        assert_eq!(&seen[..20], &from_hex("00000000ffffffff60468e2d4302000002000000")[..]);
        assert_eq!(node_addr(&seen), 0x2432d8e4660);
    }

    #[test]
    fn follow_refuses_when_waypoints_already_at_cap() {
        let ten: Vec<NavTarget> = (1..=10).map(|i| make_target(i * 0x10)).collect();
        assert_eq!(draft_follow(5, &ten, Some(make_target(0xb0))), Err(RouteAnswer::Full));
        assert_eq!(draft_follow(5, &[], None), Err(RouteAnswer::Unexpected));
    }

    #[test]
    fn cheapest_gap_tie_takes_first_gap() {
        // 新站與既有站重合在同一點時，兩個空隙繞路相同，取第一個。
        let (a, same) = (make_target(0x20), make_target(0x20));
        assert_eq!(cheapest_gap(&[a], None, &same, &east_only, [0.0, 0.0]), 0);
    }

    #[test]
    fn masked_pattern_wildcards_match_any_byte() {
        assert!(masked_window_matches(&[0x48, 0xff, 0x8d], &[Some(0x48), None, Some(0x8d)]));
        assert!(!masked_window_matches(&[0x48, 0xff, 0x8c], &[Some(0x48), None, Some(0x8d)]));
    }

    fn from_hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }
}
