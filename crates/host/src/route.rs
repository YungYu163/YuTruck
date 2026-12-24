//! 遊戲的導航路線（不論由任務、地圖上放的點或任何規劃模式設定），自遊戲記憶體讀取：
//! 只讀、由遊戲外部讀取（如除錯器），在獨立執行緒進行。SDK 只提供剩餘距離與時間，
//! 路線本身屬遊戲所有：
//!
//! - 其 `truck.navigation.distance` 遙測 getter 讀取一個全域指標，指向物件中某偏移處的
//!   導航器。兩者都在啟動時於遊戲執行檔內尋找，不寫死：getter 就註冊在頻道名稱旁
//!   （見 [`layout_from_sections`]）；
//! - 導航器的路線編號在 `+0x10`；其 `+0x28` 指標通往路線持有者，路線在
//!   `holder + 0x78`：節點陣列在 `+0x08`、數量在 `+0x10`，每節點 0x30 字節
//!   （ATS 1.62 為 0x38，由導航器自身遍歷節點的程式碼讀出），貨車前方節點在導航器
//!   `+0x198`、其路線編號在 `+0x190`（ETS2 1.61 的位置；ATS 1.62 這些及 `+0x118`
//!   以上每個導航器欄位都後移 0x10：`+0x118` 以上的欄位由遊戲自身使用它們的指令
//!   讀出，見 yestplay_shared::navigator，途經點清單亦然；路線物件 `+0x08` 內的
//!   路線編號與持有者位置不變）；
//! - 節點是地圖節點（類型 0，`+0x08` 指向它）或路口內的一點（類型 1）；地圖節點
//!   佈局與地圖本身相同：位置（三個 1/256 米整數）、旋轉（`+0x10` 的 w、x、y、z
//!   浮點數）、編號在 `+0x30`。
//!
//! 兩個同屬一個路口兩端的地圖節點之間，走向由路口自身車道決定：遊戲檔案有所記載
//! （yestplay_mapdata::junctions），由運行中遊戲的安裝資料夾讀取，並疊加已玩檔案的
//! 地圖模組（與其地圖建置方式一致：地圖模組的路口屬其自身），在獨立執行緒進行，
//! 找到後送出（[`RouteUpdate::Paths`]）。
//!
//! 以 1.61.1.1 版摸索得出；讀到的數據會核查（數量合理、節點在應在之處），
//! 遊戲更新後對不上的佈局會讀作無路線。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use crate::maps::PlayedMap;

use yestplay_mapdata::junctions::{self, Junctions, LaneGuide, Maneuver};
use yestplay_setup::map;
use yestplay_shared::BridgeMapping;
use yestplay_shared::navigator::{
    NEXT_NODE, NextNode, ROUTE_WALK, SET_TARGETS, find_unique, read_next_node, read_route_walk, read_set_targets,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, TH32CS_SNAPMODULE,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ};

/// 讀取路線的間隔。
const POLL_GAP: Duration = Duration::from_millis(500);
/// 有路線時，把轉向距離來源寫入記錄的間隔。
const DIST_LOG_GAP: Duration = Duration::from_secs(30);
/// 讀不到的遊戲程序隔多久重試。
const RETRY_GAP: Duration = Duration::from_secs(30);

const NAV_ID_OFF: usize = 0x10;
const NAV_HOLDER_OFF: usize = 0x28;
const HOLDER_ROUTE_OFF: usize = 0x78;
/// 導航器途經點依放入次序排列（陣列，其在導航器內的偏移由遊戲程式碼讀出：
/// 項目在 `+0x08`、數量在 `+0x10`）；每項 0x18 字節，其地圖節點指標在 `+0x08`
/// （目的地不在其中）。
const WP_ENTRY_BYTES: usize = 0x18;
const WP_NODE_OFF: usize = 0x08;
/// 超過遊戲可接受的途經點數：數量高於此即佈局誤讀。
const WP_CAP: usize = 64;
/// 路線節點到目的地的剩餘距離（浮點數）偏移。
const NODE_LEFT_OFF: usize = 0x24;
const MAP_NODE_BYTES: usize = 0x38;
/// 超過任何跨地圖路線的節點數：數量高於此即佈局誤讀。
const NODE_CAP: usize = 200_000;

/// 遊戲保存導航器之處：全域變數（在執行檔內的偏移）指向的物件、導航器在其中的
/// 偏移，以及導航器內前方節點與途經點清單的位置（由遊戲程式碼讀出）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub global_rva: usize,
    pub navigator: usize,
    pub next: NextNode,
    pub waypoints: usize,
    /// 路線節點的大小。
    pub node_size: usize,
}

/// 路線的一個地圖節點：位置、指向（通過它的道路方向，x 與 z）及其編號（地圖自身的）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RouteNode {
    pub position: [f32; 2],
    /// 在遊戲中的高度（米）。
    pub height: f32,
    pub forward: [f32; 2],
    pub uid: u64,
    /// 節點到目的地的剩餘距離，按遊戲計算距離的方式（其地圖比例，同 SDK 的
    /// `navigation.distance`），單位米。
    pub distance_left: f32,
}

/// 路線變化時送出的內容：新路線（地圖節點依序，由起點起）、通過其路口的走向
/// （每段的起始節點序號及其點位 x z）與該處轉向（同一序號）、貨車進度
/// （前方地圖節點序號），或無路線。路線 `id` 為主機編號（遞增，兩條路線永不相同），
/// 其路口走向亦帶同一編號。
#[derive(Clone, Debug, PartialEq)]
pub enum RouteUpdate {
    Route {
        id: u32,
        nodes: Vec<RouteNode>,
        /// 遊戲的途經點（其地圖節點編號，依放入次序），包括玩家停靠點與為固定
        /// 交出路線而放入的途經點；讀不到時為空。
        waypoints: Vec<u64>,
    },
    /// 通過路線路口的走向與該處轉向（按每段起始節點序號），以及路線在道路節點處
    /// 偏向其走向右側的距離（在其行駛的行車道上：yestplay_mapdata::junctions::Ways）。
    Paths {
        id: u32,
        paths: Vec<(usize, Vec<[f32; 2]>)>,
        maneuvers: Vec<(usize, Maneuver)>,
        shifts: Vec<(usize, f32)>,
        /// 行車線高亮：可用車道集合（未證明路段不給，頁面以箭頭接手）。
        lane_guides: Vec<LaneGuide>,
    },
    /// 頁面請求 `id` 所提供路線中第 `index` 條的走向，逐條讀好逐條送出：
    /// 跨地圖路線需時數秒。
    Offered {
        id: u32,
        index: usize,
        route: OfferedWays,
    },
    Next(usize),
    None,
}

/// 出發前提供的路線，按遊戲路線方式繪製：其地圖節點位置與走向。
#[derive(Clone, Debug, PartialEq)]
pub struct OfferedWays {
    pub nodes: Vec<[f32; 2]>,
    pub ways: junctions::Ways,
}

/// 須由遊戲檔案讀取的工作。
enum FileTask {
    /// 須解析路口的路線，來自該資料夾安裝的遊戲。
    GameRoute(u32, Vec<RouteNode>, PathBuf),
    /// 一份請求所提供各路線的地圖節點。
    OfferedRoutes(u32, Vec<Vec<junctions::RouteNode>>),
}

/// 路線監察：由背景執行緒跟隨遊戲路線，更新經 `updates` 送出。
pub struct RouteWatch {
    pub updates: Receiver<RouteUpdate>,
    tasks: Sender<FileTask>,
    _shutdown: crate::worker::Ending,
}

impl RouteWatch {
    /// 跟隨外掛所在遊戲的路線（`bridge`），其路口以已玩檔案 `played` 的地圖模組讀取。
    pub fn start(bridge: Arc<BridgeMapping>, played: PlayedMap) -> Self {
        let (sender, updates) = mpsc::channel();
        let (tasks, pending) = mpsc::channel();
        let offered_tasks = tasks.clone();
        let paths_sender = sender.clone();
        let (ending, ended) = crate::worker::ending();
        let _ = std::thread::Builder::new()
            .name("yestplay-junctions".into())
            .spawn(move || junction_worker(pending, paths_sender, played));
        let _ = std::thread::Builder::new().name("yestplay-route".into()).spawn(move || {
            let mut game: Option<RunningGame> = None;
            // 讀不到的遊戲程序（更新後找不到導航器，或無權限）：只在換了程序或隔一段時間後重試。
            let mut failed: Option<(u32, Instant)> = None;
            let mut follower = RouteFollower::default();
            let mut distances_said: Option<Instant> = None;
            while !ended.now() {
                let pid = bridge.bridge().plugin.pid.load(Ordering::Acquire);
                if game.as_ref().map(|game| game.proc.pid) != Some(pid) {
                    game = None;
                    let retry = failed.is_none_or(|(failed_pid, at)| failed_pid != pid || at.elapsed() >= RETRY_GAP);
                    if pid != 0 && retry {
                        game = RunningGame::attach(pid);
                        failed = game.is_none().then(|| (pid, Instant::now()));
                    }
                }
                let batch = match &game {
                    Some(game) => follower.advance(&game.proc, game.proc.base + game.layout.global_rva, &game.layout),
                    None => follower.clear_route(),
                };
                for update in batch {
                    if !dispatch_update(update, &game, &sender, &tasks, &mut distances_said) {
                        return;
                    }
                }
                // 有路線時每隔一段時間記錄轉向距離的兩個來源（SDK 的剩餘距離減轉向節點自身距離），
                // 供玩家回報「永遠顯示現在」時分辨哪一個出錯。
                if distances_said.is_none_or(|at| at.elapsed() >= DIST_LOG_GAP)
                    && let Some(line) = describe_distances(&follower, bridge.bridge().plugin.telemetry.read())
                {
                    log!("{line}");
                    distances_said = Some(Instant::now());
                }
                std::thread::sleep(POLL_GAP);
            }
        });
        Self { updates, tasks: offered_tasks, _shutdown: ending }
    }

    /// 安排讀取請求 `id` 所提供各路線的路口走向（每條的地圖節點及其位置）：
    /// 結果以 [`RouteUpdate::Offered`] 逐條送回。
    pub fn offer(&self, id: u32, routes: &[Vec<u64>], positions: &[Vec<[f32; 2]>]) {
        let mut offered: Vec<Vec<junctions::RouteNode>> = Vec::with_capacity(routes.len().min(positions.len()));
        for (uids, places) in routes.iter().zip(positions) {
            let mut nodes = Vec::with_capacity(uids.len().min(places.len()));
            for (&uid, &position) in uids.iter().zip(places) {
                nodes.push(junctions::RouteNode { uid, position });
            }
            offered.push(nodes);
        }
        let _ = self.tasks.send(FileTask::OfferedRoutes(id, offered));
    }
}

/// 送出一項路線更新；新路線先送出、再排路口解析，路口結果不會搶先抵達。
/// 回傳 `false` 表示接收端已消失，執行緒應結束。
fn dispatch_update(
    update: RouteUpdate,
    game: &Option<RunningGame>,
    sender: &Sender<RouteUpdate>,
    tasks: &Sender<FileTask>,
    distances_said: &mut Option<Instant>,
) -> bool {
    if let RouteUpdate::Route { nodes, waypoints, .. } = &update {
        log!("{}", describe_route(nodes, waypoints));
        *distances_said = None;
    }
    if let RouteUpdate::Route { id, nodes, .. } = &update
        && let Some(install) = game.as_ref().and_then(|game| game.install_dir.clone())
    {
        let task = FileTask::GameRoute(*id, nodes.clone(), install);
        if sender.send(update).is_err() {
            return false;
        }
        let _ = tasks.send(task);
        return true;
    }
    sender.send(update).is_ok()
}

/// 記錄遊戲已規劃路線被讀到的文字：節點與途經點數、途經點在路線上的位置，
/// 以及節點自身剩餘距離不跌反升之處（轉向距離以遊戲剩餘距離減節點距離計算，
/// 須全程下跌才成立；渡輪兩端曾出現上升，令每個轉向都顯示「現在」）。
fn describe_route(nodes: &[RouteNode], waypoints: &[u64]) -> String {
    let mut places: Vec<String> = Vec::with_capacity(waypoints.len());
    for uid in waypoints {
        match nodes.iter().position(|node| node.uid == *uid) {
            Some(at) => places.push(format!("node {at}")),
            None => places.push("not on it".to_owned()),
        }
    }
    let mut rises: Vec<usize> = Vec::new();
    for at in 1..nodes.len() {
        if nodes[at].distance_left > nodes[at - 1].distance_left + 1.0 {
            rises.push(at);
        }
    }
    let mut line = format!("route: the game's route read, {} nodes, {} waypoints", nodes.len(), waypoints.len());
    if !places.is_empty() {
        line += &format!(" (at {})", places.join(", "));
    }
    if let Some(&first) = rises.first() {
        line += &format!(
            "; its own distances left rise {} times, first from node {} to {}: {:.0} m to {:.0} m",
            rises.len(),
            first - 1,
            first,
            nodes[first - 1].distance_left,
            nodes[first].distance_left
        );
    }
    line
}

/// SDK 的目的地剩餘距離，與路線自身在前方節點、首節點、末節點的距離（遊戲比例，米）；
/// 無路線或無遙測時為 `None`。
fn describe_distances(follower: &RouteFollower, telemetry: Option<yestplay_shared::Telemetry>) -> Option<String> {
    let telemetry = telemetry?;
    let (_, nodes, _) = follower.followed.as_ref()?;
    let next = follower.last_next.unwrap_or(0).min(nodes.len().saturating_sub(1));
    let first = nodes.first()?;
    let last = nodes.last()?;
    Some(format!(
        "route: distance left {:.0} m (the game's telemetry); the route's own at the node ahead {:.0} m (node {} of {}), \
         at its first {:.0} m, its last {:.0} m; scale {:.1}",
        telemetry.navigation_distance,
        nodes.get(next)?.distance_left,
        next,
        nodes.len(),
        first.distance_left,
        last.distance_left,
        telemetry.local_scale,
    ))
}

/// 逐次輪詢跟隨遊戲路線：只在新路線時整條讀取（且讀兩次相同才取，
/// 以免取到遊戲仍在寫入的路線），其後只讀導航器進度。路線由主機編號，
/// 稍後找到的路口走向不會被誤認為另一條的（遊戲自身編號可能重用）。
#[derive(Default)]
struct RouteFollower {
    /// 跟隨中的路線：其在遊戲記憶體中的識別、地圖節點，及記憶體中每個節點
    /// 對應的地圖節點序號。
    followed: Option<(FollowKey, Vec<RouteNode>, Vec<usize>)>,
    /// 上次送出路線的主機編號。
    issued: u32,
    last_next: Option<usize>,
}

type FollowKey = (u32, usize, usize);

impl RouteFollower {
    /// 自上次輪詢以來的變化，由導航器讀取（位於全域指標所指物件內 `layout.navigator` 處）。
    fn advance(&mut self, memory: &impl Memory, global: usize, layout: &Layout) -> Vec<RouteUpdate> {
        let Some(head) = fetch_head(memory, global, layout) else { return self.clear_route() };
        let key = (head.game_id, head.nodes_at, head.node_total);
        let mut updates = Vec::new();
        if self.followed.as_ref().map(|(seen, _, _)| *seen) != Some(key) {
            // 新路線讀不通（數據對不上）：視為無路線。兩次讀法不同（遊戲仍在寫入）：下次再看。
            let first = fetch_nodes(memory, &head);
            let again = fetch_nodes(memory, &head);
            let (Some(first), Some(again)) = (first, again) else {
                return self.clear_route();
            };
            if first != again {
                return updates;
            }
            let (nodes, after) = first;
            self.issued = self.issued.wrapping_add(1);
            self.last_next = None;
            // 途經點隨路線一併讀取：途經點改變時遊戲會重新規劃。
            let waypoints = fetch_waypoint_uids(memory, global, layout).unwrap_or_default();
            updates.push(RouteUpdate::Route { id: self.issued, nodes: nodes.clone(), waypoints });
            self.followed = Some((key, nodes, after));
        }
        let Some((_, nodes, after)) = &self.followed else { return updates };
        let next = after.get(head.ahead_index).copied().unwrap_or(nodes.len() - 1);
        if self.last_next != Some(next) {
            self.last_next = Some(next);
            updates.push(RouteUpdate::Next(next));
        }
        updates
    }

    /// 無路線（或無遊戲）：只通報一次。
    fn clear_route(&mut self) -> Vec<RouteUpdate> {
        self.last_next = None;
        if self.followed.take().is_some() { vec![RouteUpdate::None] } else { Vec::new() }
    }
}

/// 讀取另一程序（遊戲）的記憶體；測試時以替身代替。
pub(crate) trait Memory {
    fn read(&self, address: usize, buffer: &mut [u8]) -> bool;

    fn u64_at(&self, address: usize) -> Option<u64> {
        let mut word = [0u8; 8];
        if self.read(address, &mut word) { Some(u64::from_le_bytes(word)) } else { None }
    }
}

/// 位址加偏移，溢位時為 `None`（佈局誤讀時不繞回）。
fn offset_at(base: usize, offset: usize) -> Option<usize> {
    base.checked_add(offset)
}

fn le_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn le_u64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn le_f32(bytes: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// 導航器路線的現況：編號、節點位置與數量、貨車前方節點序號
/// （導航器指標不屬此路線時為 0），及節點大小。
#[derive(Clone, Copy, Debug, PartialEq)]
struct RouteHead {
    game_id: u32,
    nodes_at: usize,
    node_total: usize,
    ahead_index: usize,
    stride: usize,
}

/// 讀取導航器路線的現況（見 [`RouteHead`]）。
fn fetch_head(memory: &impl Memory, global: usize, layout: &Layout) -> Option<RouteHead> {
    let owner = memory.u64_at(global)? as usize;
    if owner == 0 {
        return None;
    }
    let navigator = offset_at(owner, layout.navigator)?;
    let game_id = memory.u64_at(offset_at(navigator, NAV_ID_OFF)?)? as u32;
    let holder = memory.u64_at(offset_at(navigator, NAV_HOLDER_OFF)?)? as usize;
    if holder == 0 {
        return None;
    }
    let route = offset_at(holder, HOLDER_ROUTE_OFF)?;
    let nodes_at = memory.u64_at(offset_at(route, 8)?)? as usize;
    let node_total = memory.u64_at(offset_at(route, 0x10)?)? as usize;
    if nodes_at == 0 || node_total == 0 || node_total > NODE_CAP {
        return None;
    }
    let stride = layout.node_size;
    let end = nodes_at.checked_add(node_total.checked_mul(stride)?)?;
    let next_id = memory.u64_at(offset_at(navigator, layout.next.id)?)? as u32;
    let next = memory.u64_at(offset_at(navigator, layout.next.node)?)? as usize;
    // 前方節點須屬於這條路線（指標可能仍指舊路線），且對齊節點邊界。
    let in_route = next >= nodes_at && next < end && (next - nodes_at).is_multiple_of(stride);
    let ahead_index = if next_id == game_id && in_route { (next - nodes_at) / stride } else { 0 };
    Some(RouteHead { game_id, nodes_at, node_total, ahead_index, stride })
}

/// 導航器的途經點：其地圖節點編號，依放入次序；數據對不上時為 `None`。
fn fetch_waypoint_uids(memory: &impl Memory, global: usize, layout: &Layout) -> Option<Vec<u64>> {
    let owner = memory.u64_at(global)? as usize;
    let list = offset_at(offset_at(owner, layout.navigator)?, layout.waypoints)?;
    let count = memory.u64_at(offset_at(list, 0x10)?)? as usize;
    if count == 0 {
        return Some(Vec::new());
    }
    let array = memory.u64_at(offset_at(list, 8)?)? as usize;
    if array == 0 || count > WP_CAP {
        return None;
    }
    let mut raw = vec![0u8; count * WP_ENTRY_BYTES];
    if !memory.read(array, &mut raw) {
        return None;
    }
    let mut uids = Vec::with_capacity(count);
    for entry in raw.chunks_exact(WP_ENTRY_BYTES) {
        let pointer = le_u64(entry, WP_NODE_OFF) as usize;
        let mut map_node = [0u8; MAP_NODE_BYTES];
        if !memory.read(pointer, &mut map_node) {
            return None;
        }
        uids.push(decode_map_node(&map_node).uid);
    }
    Some(uids)
}

/// 路線的地圖節點，以及記憶體中每個節點對應的地圖節點序號（該節點或其後第一個）；
/// 無地圖節點或數據對不上時為 `None`。
fn fetch_nodes(memory: &impl Memory, head: &RouteHead) -> Option<(Vec<RouteNode>, Vec<usize>)> {
    let mut raw = vec![0u8; head.node_total * head.stride];
    if !memory.read(head.nodes_at, &mut raw) {
        return None;
    }
    let mut nodes: Vec<RouteNode> = Vec::new();
    let mut before: Vec<usize> = Vec::with_capacity(head.node_total);
    for node in raw.chunks_exact(head.stride) {
        before.push(nodes.len());
        match le_u32(node, 0) {
            0 => {
                let pointer = le_u64(node, 8) as usize;
                let mut map_node = [0u8; MAP_NODE_BYTES];
                if !memory.read(pointer, &mut map_node) {
                    return None;
                }
                let distance_left = le_f32(node, NODE_LEFT_OFF);
                nodes.push(RouteNode { distance_left, ..decode_map_node(&map_node) });
            }
            1 => {}
            _ => return None,
        }
    }
    if nodes.is_empty() {
        return None;
    }
    let last = nodes.len() - 1;
    let after = before.into_iter().map(|index| index.min(last)).collect();
    Some((nodes, after))
}

/// 逐一解析路線的路口走向：等待中的同類工作只留最新一份，遊戲路線先於提供路線；
/// 遊戲檔案只開一次（已玩檔案的地圖模組改變時重開）。新工作抵達時，
/// 尚未讀完的提供路線留待下一輪。
fn junction_worker(pending: Receiver<FileTask>, sender: Sender<RouteUpdate>, played: PlayedMap) {
    let mut opened: Option<(JunctionSource, Junctions)> = None;
    let mut install: Option<PathBuf> = None;
    let mut newer: Vec<FileTask> = Vec::new();
    loop {
        let first = if newer.is_empty() { pending.recv().ok() } else { Some(newer.remove(0)) };
        let Some(first) = first else { return };
        let mut route_task: Option<FileTask> = None;
        let mut offered_task: Option<FileTask> = None;
        for task in std::iter::once(first).chain(newer.drain(..)).chain(pending.try_iter()) {
            if matches!(task, FileTask::GameRoute(..)) {
                route_task = Some(task);
            } else {
                offered_task = Some(task);
            }
        }
        for task in route_task.into_iter().chain(offered_task) {
            if let FileTask::GameRoute(_, _, folder) = &task {
                install = Some(folder.clone());
            }
            let source = {
                let played = played.lock().unwrap_or_else(|e| e.into_inner());
                let folder = install.clone().or_else(|| played.as_ref().map(|(game, _)| game.dir.clone()));
                folder.map(|folder| JunctionSource::assemble(&folder, played.as_ref()))
            };
            let Some(source) = source else { continue };
            if opened.as_ref().map(|(known, _)| known) != Some(&source) {
                opened = source.load().map(|junctions| (source, junctions));
            }
            let Some((_, junctions)) = &opened else { continue };
            let alive = match task {
                FileTask::GameRoute(id, nodes, _) => send_game_paths(id, &nodes, junctions, &sender),
                FileTask::OfferedRoutes(id, routes) => {
                    send_offered_ways(id, &routes, junctions, &sender, &pending, &mut newer)
                }
            };
            if !alive {
                return;
            }
        }
    }
}

/// 送出遊戲路線的路口走向與轉向；回傳接收端是否仍在。
fn send_game_paths(
    id: u32,
    nodes: &[RouteNode],
    junctions: &Junctions,
    sender: &Sender<RouteUpdate>,
) -> bool {
    let route: Vec<junctions::RouteNode> =
        nodes.iter().map(|node| junctions::RouteNode { uid: node.uid, position: node.position }).collect();
    match junctions.junctions(&route) {
        Ok(found) => {
            let mut maneuvers = Vec::new();
            for junction in &found.junctions {
                if let Some(maneuver) = junction.maneuver {
                    maneuvers.push((junction.span, maneuver));
                }
            }
            let paths = found.junctions.into_iter().map(|junction| (junction.span, junction.path)).collect();
            sender
                .send(RouteUpdate::Paths { id, paths, maneuvers, shifts: found.shifts, lane_guides: found.lane_guides })
                .is_ok()
        }
        Err(error) => {
            log!("route: the route's junctions couldn't be read: {error}");
            true
        }
    }
}

/// 逐條送出提供路線的走向（跨地圖路線需時數秒）；有新工作抵達便停下。
/// 回傳接收端是否仍在。
fn send_offered_ways(
    id: u32,
    routes: &[Vec<junctions::RouteNode>],
    junctions: &Junctions,
    sender: &Sender<RouteUpdate>,
    pending: &Receiver<FileTask>,
    newer: &mut Vec<FileTask>,
) -> bool {
    for (index, route) in routes.iter().enumerate() {
        newer.extend(pending.try_iter());
        if !newer.is_empty() {
            break;
        }
        // 候選路線不顯示行車線高亮，跳過綠帶生成。
        match junctions.junctions_with_guides(route, false) {
            Ok(ways) => {
                let route = OfferedWays { nodes: route.iter().map(|node| node.position).collect(), ways };
                if sender.send(RouteUpdate::Offered { id, index, route }).is_err() {
                    return false;
                }
            }
            Err(error) => log!("routes: a route's ways couldn't be read: {error}"),
        }
    }
    true
}

/// 路線路口的讀取來源：運行中遊戲的安裝資料夾、已玩檔案的地圖及其上的地圖模組
/// （依載入次序；只有這些能區分兩者，檔案的存檔不計）。
#[derive(Clone, Debug)]
struct JunctionSource {
    install_dir: PathBuf,
    /// 運行中遊戲的基本地圖（`europe`、`usa`）：遊戲自身路口按此讀取。
    base_map_name: &'static str,
    map_name: String,
    mod_files: Vec<PathBuf>,
    /// 已玩檔案，用以掛載其地圖模組（`None`：尚未摸清，用基本遊戲的地圖）。
    profile_pair: Option<(yestplay_setup::game::Game, yestplay_setup::profiles::Profile)>,
}

impl PartialEq for JunctionSource {
    fn eq(&self, other: &Self) -> bool {
        (&self.install_dir, &self.map_name, &self.mod_files) == (&other.install_dir, &other.map_name, &other.mod_files)
    }
}

impl JunctionSource {
    /// 由安裝資料夾與已玩檔案組出來源：只認運行中遊戲自身的檔案。
    fn assemble(install: &Path, played: Option<&(yestplay_setup::game::Game, yestplay_setup::profiles::Profile)>) -> Self {
        use yestplay_setup::game::{FoundBy, Game, Kind};
        let running = Game::at(install, FoundBy::Chosen).map(|game| game.kind);
        let played = played.filter(|(game, _)| running.is_none_or(|kind| kind == game.kind));
        let base_map_name = running.or(played.map(|(game, _)| game.kind)).unwrap_or(Kind::Ets2).base_map();
        let played = played.map(|(game, profile)| (Game { dir: install.to_owned(), ..game.clone() }, profile.clone()));
        let (map_name, mod_files) = match &played {
            Some((_, profile)) => (profile.map.clone(), profile.map_mods().filter_map(|m| m.files.clone()).collect()),
            None => (base_map_name.to_owned(), Vec::new()),
        };
        Self { install_dir: install.to_owned(), base_map_name, map_name, mod_files, profile_pair: played }
    }

    /// 這些檔案所載的路口。讀不到的地圖模組只令其退回基本遊戲的路口，
    /// 其道路仍有走向。
    fn load(&self) -> Option<Junctions> {
        if let Some((game, profile)) = &self.profile_pair
            && !self.mod_files.is_empty()
        {
            match map::mount(game, profile)
                .map_err(|error| error.to_string())
                .and_then(|files| Junctions::new(files, &self.map_name).map_err(|error| error.to_string()))
            {
                Ok(junctions) => return Some(junctions),
                Err(error) => log!(
                    "route: the map mods of {:?} couldn't be read, so only the game's own junctions are: {error}",
                    profile.name
                ),
            }
        }
        match Junctions::open(&self.install_dir, self.base_map_name) {
            Ok(junctions) => Some(junctions),
            Err(error) => {
                log!("route: the game's files in {} couldn't be read: {error}", self.install_dir.display());
                None
            }
        }
    }
}

/// 運行中遊戲的程序，已開啟以讀取其記憶體：執行檔載入位址與檔案。
pub(crate) struct Process {
    pub pid: u32,
    handle: HANDLE,
    pub base: usize,
    pub exe: PathBuf,
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: 程序控制代碼屬本讀取者所有，隨其消亡只關閉一次。
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

impl Process {
    /// `who` 為記錄中稱呼此讀取者的名稱。
    pub fn open(pid: u32, who: &str) -> Option<Self> {
        // 遊戲以管理員身分運行而本程式不是時，Windows 會拒絕。
        let (base, exe) = match primary_module(pid) {
            Ok(module) => module,
            Err(error) => {
                log!("{who}: the game's process can't be looked into: {error}");
                return None;
            }
        };
        // SAFETY: 一般呼叫：以程序編號取得遊戲程序的讀取權限。
        match unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid) } {
            Ok(handle) => Some(Self { pid, handle, base, exe }),
            Err(error) => {
                log!("{who}: the game's memory can't be read: {error}");
                None
            }
        }
    }
}

impl Memory for Process {
    fn read(&self, address: usize, buffer: &mut [u8]) -> bool {
        let mut read = 0;
        // SAFETY: 控制代碼以讀取權限開啟；緩衝區屬本程式，呼叫最多寫入其長度。
        let ok = unsafe {
            ReadProcessMemory(
                self.handle,
                address as *const _,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                Some(&mut read),
            )
        };
        ok.is_ok() && read == buffer.len()
    }
}

/// 運行中的遊戲：程序、導航器佈局，及其安裝資料夾（含 `base.scs`）。
struct RunningGame {
    proc: Process,
    layout: Layout,
    install_dir: Option<PathBuf>,
}

impl RunningGame {
    fn attach(pid: u32) -> Option<Self> {
        let process = Process::open(pid, "route")?;
        let layout = std::fs::read(&process.exe).ok().and_then(|image| layout_from_image(&image));
        let Some(layout) = layout else {
            log!("route: the game's navigator wasn't found in {} (a new game version?)", process.exe.display());
            return None;
        };
        // 執行檔位於安裝資料夾的 `bin/win_x64` 內。
        let install_dir =
            process.exe.ancestors().nth(3).filter(|dir| dir.join("base.scs").is_file()).map(|dir| dir.to_owned());
        Some(Self { proc: process, layout, install_dir })
    }
}

/// 解碼遊戲保存的地圖節點：位置（1/256 米整數：x、高度、z）、旋轉（w、x、y、z）、編號。
fn decode_map_node(bytes: &[u8; MAP_NODE_BYTES]) -> RouteNode {
    let scaled = |at: usize| le_u32(bytes, at) as i32 as f32 / 256.0;
    // 遊戲前方 (0, 0, -1) 按旋轉的偏航角轉向（與地圖節點的讀法一致）。
    let (w, y) = (le_f32(bytes, 0x10), le_f32(bytes, 0x18));
    let yaw = 2.0 * y.atan2(w);
    RouteNode {
        position: [scaled(0), scaled(8)],
        height: scaled(4),
        forward: [-yaw.sin(), -yaw.cos()],
        uid: le_u64(bytes, 0x30),
        distance_left: 0.0,
    }
}

/// 遊戲的執行檔：載入位址與檔案路徑。
fn primary_module(pid: u32) -> windows::core::Result<(usize, PathBuf)> {
    // SAFETY: 快照用後只關閉一次；`entry` 為本地變數且已設定其大小，符合呼叫要求。
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid)?;
        let mut entry = MODULEENTRY32W { dwSize: size_of::<MODULEENTRY32W>() as u32, ..Default::default() };
        let found = Module32FirstW(snapshot, &mut entry);
        let _ = CloseHandle(snapshot);
        found?;
        let length = entry.szExePath.iter().position(|&c| c == 0).unwrap_or(entry.szExePath.len());
        Ok((entry.modBaseAddr as usize, PathBuf::from(String::from_utf16_lossy(&entry.szExePath[..length]))))
    }
}

/// 執行檔的一個區段：映射位置（rva）及其在檔案中的字節。
pub(crate) struct Section<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
}

/// 由遊戲執行檔得出導航器佈局：其程式碼（`.text`）與常數數據（`.rdata`）。
fn layout_from_image(image: &[u8]) -> Option<Layout> {
    layout_from_sections(&section(image, b".text\0")?, &section(image, b".rdata\0")?)
}

/// 執行檔（`image`）中以名稱（NUL 結尾、至多八字節）指定的區段。
pub(crate) fn section<'a>(image: &'a [u8], name: &[u8]) -> Option<Section<'a>> {
    let u16_at = |at: usize| image.get(at..at + 2).map(|b| u16::from_le_bytes(b.try_into().unwrap()));
    let u32_at = |at: usize| image.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let header = u32_at(0x3c)?;
    let sections = u16_at(header + 6)? as usize;
    let optional = u16_at(header + 20)? as usize;
    for i in 0..sections {
        let at = header + 24 + optional + i * 40;
        let Some(named) = image.get(at..at + 8).map(|bytes| bytes.starts_with(name)) else {
            continue;
        };
        if !named {
            continue;
        }
        let (Some(rva), Some(size), Some(raw)) = (u32_at(at + 12), u32_at(at + 16), u32_at(at + 20)) else {
            continue;
        };
        let Some(bytes) = image.get(raw..raw + size) else { continue };
        return Some(Section { rva, bytes });
    }
    None
}

/// 由程式碼得出導航器佈局：註冊在 `truck.navigation.distance` 名稱旁的 getter
/// （`lea rax, [getter]` 在 `lea …, [name]` 前不遠）以 `sub rsp, 28h; mov rax, [global]`
/// 開頭，不久有 `lea rcx, [rax + navigator]`；前方節點、途經點清單與路線節點大小
/// 則在導航器自身程式碼使用之處讀取（yestplay_shared::navigator），每段以形狀唯一尋找。
fn layout_from_sections(text: &Section, rdata: &Section) -> Option<Layout> {
    let (global_rva, navigator) = getter_location(text, rdata)?;
    let code = text.bytes;
    let next = read_next_node(&code[find_unique(code, &NEXT_NODE)?..])?;
    let waypoints = read_set_targets(&code[find_unique(code, &SET_TARGETS)?..])?.waypoints;
    let node_size = read_route_walk(&code[find_unique(code, &ROUTE_WALK)?..])?;
    Some(Layout { global_rva, navigator, next, waypoints, node_size })
}

/// 全域變數與導航器在其物件內的偏移，來自距離 getter（見 [`layout_from_sections`]）。
fn getter_location(text: &Section, rdata: &Section) -> Option<(usize, usize)> {
    let name = b"truck.navigation.distance\0";
    let name_rva = rdata.rva + rdata.bytes.windows(name.len()).position(|w| w == name)?;
    let code = text.bytes;
    for site in 0..code.len().saturating_sub(7) {
        if lea_target(code, text.rva, site) != Some(name_rva) {
            continue;
        }
        for back in 1..=64 {
            let Some(getter) = site.checked_sub(back).and_then(|at| lea_target(code, text.rva, at)) else {
                continue;
            };
            let Some(start) = getter.checked_sub(text.rva) else { continue };
            if let Some(found) = parse_getter(code, start, getter) {
                return Some(found);
            }
        }
    }
    None
}

/// `at` 處 RIP 相對 lea（48 或 4C、8D、暫存器加 [rip + disp32]）指向的位址。
fn lea_target(code: &[u8], text_rva: usize, at: usize) -> Option<usize> {
    let b = code.get(at..at + 7)?;
    let rip_relative = (b[0] == 0x48 || b[0] == 0x4c) && b[1] == 0x8d && b[2] & 0xc7 == 0x05;
    if !rip_relative {
        return None;
    }
    let disp = i32::from_le_bytes(b[3..7].try_into().unwrap()) as isize;
    Some((text_rva + at + 7).wrapping_add_signed(disp))
}

/// 程式碼 `start` 處（rva 為 `rva`）距離 getter 讀取的全域變數與導航器：
/// `48 83 EC 28`（sub rsp, 28h）、`48 8B 05 disp32`（mov rax, [rip + disp32]，即全域變數），
/// 其後數道指令內有 `48 8D 88 imm32`（lea rcx, [rax + imm32]，即導航器）。
fn parse_getter(code: &[u8], start: usize, rva: usize) -> Option<(usize, usize)> {
    let b = code.get(start..start + 48)?;
    if b[..4] != [0x48, 0x83, 0xec, 0x28] || b[4..7] != [0x48, 0x8b, 0x05] {
        return None;
    }
    let disp = i32::from_le_bytes(b[7..11].try_into().unwrap()) as isize;
    let global_rva = (rva + 11).wrapping_add_signed(disp);
    let mut at = None;
    for i in 11..b.len() - 7 {
        if b[i..i + 3] == [0x48, 0x8d, 0x88] {
            at = Some(i);
            break;
        }
    }
    let at = at?;
    let navigator = u32::from_le_bytes(b[at + 3..at + 7].try_into().unwrap()) as usize;
    Some((global_rva, navigator))
}

#[cfg(test)]
mod tests {
    #[test]
    fn says_the_distances_a_turns_is_worked_out_from() {
        let node = |distance_left: f32| RouteNode {
            position: [0.0; 2],
            height: 0.0,
            forward: [1.0, 0.0],
            uid: 1,
            distance_left,
        };
        let mut reader = RouteFollower::default();
        assert_eq!(describe_distances(&reader, Some(yestplay_shared::Telemetry::default())), None, "no route");
        reader.followed = Some(((1, 0, 3), vec![node(9000.0), node(5000.0), node(0.0)], vec![0, 1, 2]));
        reader.last_next = Some(1);
        let telemetry =
            yestplay_shared::Telemetry { navigation_distance: 6200.0, local_scale: 19.0, ..Default::default() };
        assert_eq!(
            describe_distances(&reader, Some(telemetry)).unwrap(),
            concat!(
                "route: distance left 6200 m (the game's telemetry); the route's own at the node ahead 5000 m (node 1 of 3), ",
                "at its first 9000 m, its last 0 m; scale 19.0"
            )
        );
        assert_eq!(describe_distances(&reader, None), None, "no telemetry");
    }

    #[test]
    fn a_route_read_says_its_waypoints_and_where_its_distances_rise() {
        let node = |uid: u64, distance_left: f32| RouteNode {
            position: [0.0, 0.0],
            height: 0.0,
            forward: [1.0, 0.0],
            uid,
            distance_left,
        };
        let falling = [node(1, 900.0), node(2, 500.0), node(3, 0.0)];
        assert_eq!(describe_route(&falling, &[]), "route: the game's route read, 3 nodes, 0 waypoints");
        let rising = [node(1, 900.0), node(2, 500.0), node(3, 7000.0), node(4, 6000.0), node(5, 0.0)];
        assert_eq!(
            describe_route(&rising, &[3, 9]),
            concat!(
                "route: the game's route read, 5 nodes, 2 waypoints (at node 2, not on it); ",
                "its own distances left rise 1 times, first from node 1 to 2: 500 m to 7000 m"
            )
        );
    }

    use super::*;
    use std::cell::Cell;

    #[test]
    #[ignore = "needs game executables: YESTPLAY_GAME_EXES"]
    fn finds_the_route_in_each_game_build() {
        let exes = std::env::var("YESTPLAY_GAME_EXES").expect("YESTPLAY_GAME_EXES");
        for exe in exes.split(';').filter(|exe| !exe.is_empty()) {
            let layout = layout_from_image(&std::fs::read(exe).unwrap());
            println!("{exe}: {layout:x?}");
            assert!(layout.is_some(), "{exe}: the route isn't found");
        }
    }
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct FakeMemory {
        blocks: BTreeMap<usize, Vec<u8>>,
        shaky: Option<usize>,
        reads: Cell<u32>,
    }

    impl Memory for FakeMemory {
        fn read(&self, address: usize, buffer: &mut [u8]) -> bool {
            let Some((&start, block)) = self.blocks.range(..=address).next_back() else { return false };
            let at = address - start;
            let Some(bytes) = block.get(at..at + buffer.len()) else { return false };
            buffer.copy_from_slice(bytes);
            if self.shaky == Some(address) {
                let read = self.reads.get() + 1;
                self.reads.set(read);
                buffer[0..4].copy_from_slice(&(read as i32 * 256).to_le_bytes());
            }
            true
        }
    }

    const GLOBAL: usize = 0x1000;
    const OWNER: usize = 0x10_000;
    const NAVIGATOR: usize = 0x40;
    const LAYOUT: Layout = Layout {
        global_rva: 0,
        navigator: NAVIGATOR,
        next: NextNode { id: 0x190, node: 0x198 },
        waypoints: 0x248,
        node_size: 0x30,
    };
    const NODE_SIZE: usize = LAYOUT.node_size;
    const HOLDER: usize = 0x20_000;
    const ARRAY: usize = 0x30_000;
    const MAP_NODES: usize = 0x40_000;

    fn navigator(id: u32, kinds: &[u32], next: usize, next_id: u32) -> FakeMemory {
        let mut memory = FakeMemory::default();
        memory.blocks.insert(GLOBAL, (OWNER as u64).to_le_bytes().to_vec());
        let mut owner = vec![0u8; NAVIGATOR + LAYOUT.next.node + 8];
        let put = |bytes: &mut Vec<u8>, at: usize, value: u64| bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
        put(&mut owner, NAVIGATOR + NAV_ID_OFF, u64::from(id));
        put(&mut owner, NAVIGATOR + NAV_HOLDER_OFF, HOLDER as u64);
        put(&mut owner, NAVIGATOR + LAYOUT.next.id, u64::from(next_id));
        put(&mut owner, NAVIGATOR + LAYOUT.next.node, (ARRAY + next * NODE_SIZE) as u64);
        memory.blocks.insert(OWNER, owner);
        let mut holder = vec![0u8; HOLDER_ROUTE_OFF + 0x18];
        put(&mut holder, HOLDER_ROUTE_OFF + 8, ARRAY as u64);
        put(&mut holder, HOLDER_ROUTE_OFF + 0x10, kinds.len() as u64);
        memory.blocks.insert(HOLDER, holder);
        let mut array = vec![0u8; kinds.len() * NODE_SIZE];
        for (index, &kind) in kinds.iter().enumerate() {
            let node = &mut array[index * NODE_SIZE..(index + 1) * NODE_SIZE];
            node[0..4].copy_from_slice(&kind.to_le_bytes());
            node[8..16].copy_from_slice(&((MAP_NODES + index * 0x100) as u64).to_le_bytes());
            let mut map_node = vec![0u8; MAP_NODE_BYTES];
            map_node[0..4].copy_from_slice(&((index as i32) * 256 * 10).to_le_bytes());
            map_node[0x10..0x14].copy_from_slice(&1.0f32.to_le_bytes());
            map_node[0x30..0x38].copy_from_slice(&(index as u64 + 1).to_le_bytes());
            memory.blocks.insert(MAP_NODES + index * 0x100, map_node);
        }
        memory.blocks.insert(ARRAY, array);
        memory
    }

    fn advance(reader: &mut RouteFollower, memory: &FakeMemory) -> Vec<RouteUpdate> {
        reader.advance(memory, GLOBAL, &LAYOUT)
    }

    fn summary(updates: &[RouteUpdate]) -> Vec<String> {
        updates
            .iter()
            .map(|update| match update {
                RouteUpdate::Route { id, nodes, .. } => format!("route {id}: {} nodes", nodes.len()),
                RouteUpdate::Next(next) => format!("next {next}"),
                RouteUpdate::None => "none".into(),
                RouteUpdate::Paths { .. } => "paths".into(),
                RouteUpdate::Offered { .. } => "offered".into(),
            })
            .collect()
    }

    #[test]
    fn reads_the_navigators_waypoints_with_a_new_route() {
        let mut memory = navigator(77, &[0, 0, 0], 0, 77);
        const WAYPOINTS: usize = 0x50_000;
        let owner = memory.blocks.get_mut(&OWNER).unwrap();
        owner.resize(NAVIGATOR + LAYOUT.waypoints + 0x18, 0);
        let list = NAVIGATOR + LAYOUT.waypoints;
        owner[list + 8..list + 16].copy_from_slice(&(WAYPOINTS as u64).to_le_bytes());
        owner[list + 0x10..list + 0x18].copy_from_slice(&2u64.to_le_bytes());
        let mut entries = vec![0u8; 2 * WP_ENTRY_BYTES];
        for (entry, node) in [1usize, 0].into_iter().enumerate() {
            let at = entry * WP_ENTRY_BYTES + WP_NODE_OFF;
            entries[at..at + 8].copy_from_slice(&((MAP_NODES + node * 0x100) as u64).to_le_bytes());
        }
        memory.blocks.insert(WAYPOINTS, entries);
        let mut reader = RouteFollower::default();
        let updates = advance(&mut reader, &memory);
        assert!(matches!(&updates[0], RouteUpdate::Route { waypoints, .. } if waypoints == &[2, 1]), "{updates:?}");
        assert_eq!(fetch_waypoint_uids(&navigator(77, &[0], 0, 77), GLOBAL, &LAYOUT), None);
        let mut empty = navigator(77, &[0], 0, 77);
        empty.blocks.get_mut(&OWNER).unwrap().resize(NAVIGATOR + LAYOUT.waypoints + 0x18, 0);
        assert_eq!(fetch_waypoint_uids(&empty, GLOBAL, &LAYOUT), Some(Vec::new()));
    }

    #[test]
    fn reads_a_route_once_then_only_the_progress_along_it() {
        let mut reader = RouteFollower::default();
        let memory = navigator(77, &[0, 1, 0, 0], 1, 77);
        assert_eq!(summary(&advance(&mut reader, &memory)), ["route 1: 3 nodes", "next 1"]);
        assert!(advance(&mut reader, &memory).is_empty());
        let memory = navigator(77, &[0, 1, 0, 0], 3, 77);
        assert_eq!(summary(&advance(&mut reader, &memory)), ["next 2"]);
        let memory = navigator(77, &[0, 1, 0, 0], 3, 76);
        assert_eq!(summary(&advance(&mut reader, &memory)), ["next 0"]);
    }

    #[test]
    fn a_new_route_gets_a_new_number_even_under_the_same_game_id() {
        let mut reader = RouteFollower::default();
        assert_eq!(summary(&advance(&mut reader, &navigator(5, &[0, 0], 0, 5))), ["route 1: 2 nodes", "next 0"]);
        assert_eq!(summary(&advance(&mut reader, &navigator(5, &[0, 0, 0], 0, 5))), ["route 2: 3 nodes", "next 0"]);
        assert_eq!(summary(&advance(&mut reader, &navigator(6, &[0, 0, 0], 0, 6))), ["route 3: 3 nodes", "next 0"]);
    }

    #[test]
    fn a_route_still_being_written_is_left_until_it_reads_the_same_twice() {
        let mut reader = RouteFollower::default();
        let mut memory = navigator(9, &[0, 0], 0, 9);
        memory.shaky = Some(MAP_NODES);
        assert!(advance(&mut reader, &memory).is_empty());
        memory.shaky = None;
        assert_eq!(summary(&advance(&mut reader, &memory)), ["route 1: 2 nodes", "next 0"]);
    }

    #[test]
    fn what_does_not_add_up_reads_as_no_route() {
        let mut reader = RouteFollower::default();
        assert_eq!(summary(&advance(&mut reader, &navigator(3, &[0, 0], 0, 3))), ["route 1: 2 nodes", "next 0"]);
        assert_eq!(summary(&advance(&mut reader, &navigator(4, &[0, 7], 0, 4))), ["none"]);
        assert!(advance(&mut reader, &navigator(4, &[0, 7], 0, 4)).is_empty());
        assert!(advance(&mut reader, &navigator(4, &[1, 1], 0, 4)).is_empty());
        let mut memory = navigator(4, &[0], 0, 4);
        memory.blocks.insert(GLOBAL, 0u64.to_le_bytes().to_vec());
        assert!(fetch_head(&memory, GLOBAL, &LAYOUT).is_none());
        let mut memory = navigator(4, &[0], 0, 4);
        let holder = memory.blocks.get_mut(&HOLDER).unwrap();
        holder[HOLDER_ROUTE_OFF + 0x10..HOLDER_ROUTE_OFF + 0x18].copy_from_slice(&((NODE_CAP + 1) as u64).to_le_bytes());
        assert!(fetch_head(&memory, GLOBAL, &LAYOUT).is_none());
    }

    fn hex(bytes: &str) -> Vec<u8> {
        bytes.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    #[test]
    fn locates_the_navigator_from_the_getter_registered_beside_its_name() {
        let mut rdata = vec![0u8; 0x40];
        rdata[0x10..0x10 + 26].copy_from_slice(b"truck.navigation.distance\0");
        let mut code = vec![0x90u8; 0x200];
        let getter = [
            0x48, 0x83, 0xec, 0x28, 0x48, 0x8b, 0x05, 0, 0, 0, 0, 0x48, 0x85, 0xc0, 0x75, 0x08, 0x0f, 0x57, 0xc0, 0x48,
            0x83, 0xc4, 0x28, 0xc3, 0x48, 0x8d, 0x88, 0x28, 0x41, 0x00, 0x00,
        ];
        code[0x40..0x40 + getter.len()].copy_from_slice(&getter);
        let global_disp = (0x9000i64 - (0x1040 + 11)) as i32;
        code[0x47..0x4b].copy_from_slice(&global_disp.to_le_bytes());
        let lea = |code: &mut Vec<u8>, at: usize, target: usize| {
            code[at..at + 3].copy_from_slice(&[0x48, 0x8d, 0x05]);
            let disp = (target as i64 - (0x1000 + at as i64 + 7)) as i32;
            code[at + 3..at + 7].copy_from_slice(&disp.to_le_bytes());
        };
        lea(&mut code, 0x100, 0x1040);
        lea(&mut code, 0x10d, 0x2010);
        assert_eq!(layout_from_sections(&Section { rva: 0x1000, bytes: &code }, &Section { rva: 0x2000, bytes: &rdata }), None);
        let set_targets =
            hex("48 89 5c 24 08 48 89 74 24 10 57 48 83 ec 20 48 8b f9 89 91 d8 01 00 00 48 81 c1 e0 01 \
            00 00 33 f6 49 8b d9 4c 3b c1 74 0c 49 8b d0 48 89 71 10 e8 2b 3c 00 00 48 8d 8f 08 02 00 00 48 3b d9 74 \
            0c 48 8b d3 48 89 71 10 e8 13 3c 00 00 48 8b 54 24 50 48 8d 8f 30 02 00 00 48 3b d1 74 09 48 89 71 10 e8 \
            f9 3b 00 00 48 8b 54 24 58 48 8d 8f 58 02 00 00");
        let next = hex("40 53 48 83 ec 20 48 8b 41 08 48 8b d9 48 83 c1 08 ff 50 30 3b 83 a0 01 00 00 75 0d 48 8b \
            83 a8 01 00 00 48 83 c4 20 5b c3");
        let walk = hex("4d 8b 6b 08 49 8d 5d c8 4c 3b e3 74 41 49 83 fa 02 73 3b 44 8b 0a 45 85 c9 74 0c 41 83 f9 \
            01 75 16 48 39 7a 08 eb 0e 48 8b 42 08 48 39 78 28 74 4a 48 39 78 20 74 44 48 83 ea 38");
        code.extend(&set_targets);
        code.extend([0xcc; 13]);
        code.extend(&next);
        code.extend([0xcc; 7]);
        code.extend(&walk);
        let layout = layout_from_sections(&Section { rva: 0x1000, bytes: &code }, &Section { rva: 0x2000, bytes: &rdata });
        assert_eq!(
            layout,
            Some(Layout {
                global_rva: 0x9000,
                navigator: 0x4128,
                next: NextNode { id: 0x1a0, node: 0x1a8 },
                waypoints: 0x258,
                node_size: 0x38
            })
        );
        let other = vec![0u8; 0x40];
        assert_eq!(layout_from_sections(&Section { rva: 0x1000, bytes: &code }, &Section { rva: 0x2000, bytes: &other }), None);
    }

    #[test]
    fn reads_a_map_node_as_the_game_keeps_it() {
        let mut bytes = [0u8; MAP_NODE_BYTES];
        let x = (24150.95f32 * 256.0).round() as i32;
        let z = (54962.53f32 * 256.0).round() as i32;
        bytes[0..4].copy_from_slice(&x.to_le_bytes());
        bytes[4..8].copy_from_slice(&(312 * 256i32).to_le_bytes());
        bytes[8..12].copy_from_slice(&z.to_le_bytes());
        bytes[0x10..0x14].copy_from_slice(&(-0.8668967f32).to_le_bytes());
        bytes[0x18..0x1c].copy_from_slice(&0.4984878f32.to_le_bytes());
        bytes[0x30..0x38].copy_from_slice(&0x075ffeb53b4b09e5u64.to_le_bytes());
        let node = decode_map_node(&bytes);
        assert!((node.position[0] - 24150.95).abs() < 0.01 && (node.position[1] - 54962.53).abs() < 0.01);
        assert_eq!(node.height, 312.0);
        assert!((node.forward[0] - 0.864275).abs() < 1e-3 && (node.forward[1] + 0.5030197).abs() < 1e-3);
        assert_eq!(node.uid, 0x075ffeb53b4b09e5);
    }

    #[test]
    fn reads_the_junctions_with_the_played_profiles_map_mods() {
        use yestplay_setup::game::{FoundBy, Game, Kind};
        use yestplay_setup::profiles::{MapContent, Mod, Profile};

        let a_mod = |package: &str, sectors: &[&str], files: bool| Mod {
            package: package.into(),
            name: package.into(),
            files: files.then(|| PathBuf::from(format!("mods/{package}.scs"))),
            categories: vec![],
            author: None,
            map: MapContent {
                sectors: sectors.iter().map(|s| (*s).to_owned()).collect(),
                definitions: false,
                hidden: false,
            },
            problem: None,
        };
        let mut profile = Profile::new_player(Kind::Ets2);
        profile.mods =
            vec![a_mod("promods", &["europe"], true), a_mod("truck", &[], true), a_mod("gone", &["europe"], false)];
        let set_up =
            Game { kind: Kind::Ets2, dir: "set-up".into(), found_by: FoundBy::Steam, version: None, dlcs: vec![] };
        let running = Path::new("running");

        let files = JunctionSource::assemble(running, Some(&(set_up.clone(), profile.clone())));
        assert_eq!(files.install_dir, running);
        assert_eq!(files.profile_pair.as_ref().map(|(game, _)| game.dir.as_path()), Some(running));
        assert_eq!((files.map_name.as_str(), files.mod_files.clone()), ("europe", vec![PathBuf::from("mods/promods.scs")]));

        let base = JunctionSource::assemble(running, None);
        assert_eq!((base.map_name.as_str(), base.mod_files.len()), ("europe", 0));
        assert_ne!(base, files);

        let mut saved = profile.clone();
        saved.last_saved = Some(std::time::SystemTime::now());
        assert_eq!(JunctionSource::assemble(running, Some(&(set_up.clone(), saved))), files);
        let profile_again = profile.clone();
        let mut other = profile;
        other.mod_files.push(a_mod("turkey", &["europe"], true));
        assert_ne!(JunctionSource::assemble(running, Some(&(set_up.clone(), other))), files);

        let ats = std::env::temp_dir().join(format!("yestplay-junctions-ats-{}", std::process::id()));
        std::fs::create_dir_all(ats.join("bin").join("win_x64")).unwrap();
        std::fs::write(ats.join("base.scs"), b"").unwrap();
        std::fs::write(ats.join("bin").join("win_x64").join("amtrucks.exe"), b"").unwrap();
        let in_ats = JunctionSource::assemble(&ats, Some(&(set_up, profile_again)));
        assert_eq!(
            (in_ats.base_map_name, in_ats.map_name.as_str(), in_ats.mod_files.len(), in_ats.profile_pair.is_none()),
            ("usa", "usa", 0, true)
        );
        let _ = std::fs::remove_dir_all(&ats);
    }
    #[test]
    fn empty_route_describes_as_zero_nodes() {
        assert_eq!(describe_route(&[], &[]), "route: the game's route read, 0 nodes, 0 waypoints");
    }

    #[test]
    fn zeroed_map_node_decodes_to_origin() {
        let node = decode_map_node(&[0u8; MAP_NODE_BYTES]);
        assert_eq!(node.position, [0.0, 0.0]);
        assert_eq!(node.height, 0.0);
        assert_eq!(node.uid, 0);
        assert_eq!(node.distance_left, 0.0);
    }

    #[test]
    fn getter_and_section_reject_garbage() {
        assert_eq!(parse_getter(&[0u8; 64], 0, 0x1000), None);
        assert_eq!(parse_getter(&[0u8; 8], 0, 0x1000), None);
        assert!(section(&[], b".text\0").is_none());
        assert!(section(&[0u8; 64], b".text\0").is_none());
    }

}
