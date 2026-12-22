//! 遊戲 GPS 導航器的欄位佈局，由使用它們的指令本身讀出：某版本把欄位搬了
//! （ATS 1.62 把 `+0x118` 起全部上移 0x10，相對 1.61），就照那一版的實際
//! 佈局讀，不寫死偏移。導航器有兩個函數跨版本形狀不變、只有偏移不同；
//! 各自以「形狀固定、偏移留空」的樣板找到，再從指令裏讀出偏移：
//!
//! - 「設定目標」(`navigator, mode, four lists`)：`mov [rcx+mode], edx`、
//!   `add rcx, first list`，其後逐個 `lea rcx, [rdi+list]` 載入其餘三個
//!   清單，次序依次是規劃用清單、路線目標、避開地點、途徑點
//!   （1.61：`+0x1C8`；`+0x1D0`、`+0x1F8`、`+0x220`、`+0x248`）；
//! - 「下一個節點」getter：`cmp eax, [rbx+id]` 後 `mov rax, [rbx+next]`，
//!   即貨車前方路線節點與它所屬的路線 id（1.61：`+0x198`、`+0x190`）；
//! - 沿路線節點向後走的迴圈，以節點大小為步距（1.61：0x30；ATS 1.62：
//!   0x38，運行中的遊戲裏實測亦然：節點種類在 `+0`、地圖節點在 `+0x08`、
//!   剩餘距離在 `+0x24`，與舊版相同）。
//!
//! 插件在遊戲內（crates/plugin navigation.rs）與主程式讀遊戲檔案
//! （crates/host route.rs）共用這一份讀法。

/// 樣板裏一個固定位元組。
const fn fixed(byte: u8) -> Option<u8> {
    Some(byte)
}

/// 樣板裏留空的位置：偏移或暫存器編碼，讀取時才定。
const OPEN: Option<u8> = None;

/// 「設定目標」的開頭：`mov [rsp+8], rbx; mov [rsp+10h], rsi; push rdi;
/// sub rsp, 20h; mov rdi, rcx; mov [rcx+mode], edx; add rcx, first`
/// （留空處是偏移，由指令讀出）。
#[rustfmt::skip]
pub const SET_TARGETS: [Option<u8>; 31] = [
    fixed(0x48), fixed(0x89), fixed(0x5c), fixed(0x24), fixed(0x08), // mov [rsp+8], rbx
    fixed(0x48), fixed(0x89), fixed(0x74), fixed(0x24), fixed(0x10), // mov [rsp+10h], rsi
    fixed(0x57), // push rdi
    fixed(0x48), fixed(0x83), fixed(0xec), fixed(0x20), // sub rsp, 20h
    fixed(0x48), fixed(0x8b), fixed(0xf9), // mov rdi, rcx
    fixed(0x89), fixed(0x91), OPEN, OPEN, fixed(0x00), fixed(0x00), // mov [rcx+mode], edx
    fixed(0x48), fixed(0x81), fixed(0xc1), OPEN, OPEN, fixed(0x00), fixed(0x00), // add rcx, first
];

/// 「下一個節點」getter：`push rbx; sub rsp, 20h; mov rax, [rcx+8];
/// mov rbx, rcx; add rcx, 8; call [rax+30h]`（取路線 id），
/// `cmp eax, [rbx+id]; jne …; mov rax, [rbx+next]`。
#[rustfmt::skip]
pub const NEXT_NODE: [Option<u8>; 35] = [
    fixed(0x40), fixed(0x53), // push rbx
    fixed(0x48), fixed(0x83), fixed(0xec), fixed(0x20), // sub rsp, 20h
    fixed(0x48), fixed(0x8b), fixed(0x41), fixed(0x08), // mov rax, [rcx+8]
    fixed(0x48), fixed(0x8b), fixed(0xd9), // mov rbx, rcx
    fixed(0x48), fixed(0x83), fixed(0xc1), fixed(0x08), // add rcx, 8
    fixed(0xff), fixed(0x50), fixed(0x30), // call [rax+30h]
    fixed(0x3b), fixed(0x83), OPEN, OPEN, fixed(0x00), fixed(0x00), // cmp eax, [rbx+id]
    fixed(0x75), OPEN, // jne short
    fixed(0x48), fixed(0x8b), fixed(0x83), OPEN, OPEN, fixed(0x00), fixed(0x00), // mov rax, [rbx+next]
];

/// 沿路線節點由尾向後走的一段（導航器的，逐個檢查節點種類 0 或 1 及其
/// 指向）：`mov r13, [r11+8]`（節點陣列）、`lea rbx, [r13-size]`、…
/// `sub reg, size`，節點大小出現兩次（1.61：0x30；ATS 1.62：0x38）。
/// 暫存器編碼與大小都留空。
#[rustfmt::skip]
pub const ROUTE_WALK: [Option<u8>; 59] = [
    fixed(0x4d), fixed(0x8b), fixed(0x6b), fixed(0x08), // mov r13, [r11+8]
    fixed(0x49), fixed(0x8d), fixed(0x5d), OPEN, // lea rbx, [r13-size]
    fixed(0x4c), fixed(0x3b), fixed(0xe3), // cmp r12, rbx
    fixed(0x74), OPEN, // je short
    fixed(0x49), fixed(0x83), fixed(0xfa), fixed(0x02), // cmp r10, 2
    fixed(0x73), OPEN, // jae short
    fixed(0x44), fixed(0x8b), OPEN, // mov r9d, [node]
    fixed(0x45), fixed(0x85), fixed(0xc9), // test r9d, r9d
    fixed(0x74), OPEN, // je short
    fixed(0x41), fixed(0x83), fixed(0xf9), fixed(0x01), // cmp r9d, 1
    fixed(0x75), OPEN, // jne short
    fixed(0x48), fixed(0x39), OPEN, fixed(0x08), // cmp [node+8], rdi
    fixed(0xeb), OPEN, // jmp short
    fixed(0x48), fixed(0x8b), OPEN, fixed(0x08), // mov rax, [node+8]
    fixed(0x48), fixed(0x39), fixed(0x78), fixed(0x28), // cmp [rax+28h], rdi
    fixed(0x74), OPEN, // je short
    fixed(0x48), fixed(0x39), fixed(0x78), fixed(0x20), // cmp [rax+20h], rdi
    fixed(0x74), OPEN, // je short
    fixed(0x48), fixed(0x83), OPEN, OPEN, // sub node, size
];

/// `code` 開頭是否符合 `pattern` 的形狀（留空處任何位元組皆可）；
/// `code` 比樣板短則不符合。
fn shape_matches(code: &[u8], pattern: &[Option<u8>]) -> bool {
    code.len() >= pattern.len()
        && code
            .iter()
            .zip(pattern)
            .all(|(byte, wanted)| wanted.is_none_or(|expected| *byte == expected))
}

/// 由 `at` 起讀一個小端序 32 位元偏移；越界回傳 `None`。
fn disp32_at(code: &[u8], at: usize) -> Option<usize> {
    let bytes: [u8; 4] = code.get(at..at + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes) as usize)
}

/// 路線節點的大小，由沿節點向後走的那段讀出（[`ROUTE_WALK`]，`code` 以它
/// 開頭）；形狀不符、兩處大小不一致、或大小不是 8 的倍數且至少 0x20，
/// 一律回傳 `None`。
pub fn read_route_walk(code: &[u8]) -> Option<usize> {
    if !shape_matches(code, &ROUTE_WALK) {
        return None;
    }
    // lea 的負偏移與 sub 的立即數，兩處都應等於節點大小。
    let lea_size = usize::from(code[7].wrapping_neg());
    let sub_size = usize::from(code[58]);
    let sub_is_sub = (code[57] & 0xf8) == 0xe8;
    let plausible = sub_size >= 0x20 && sub_size.is_multiple_of(8);
    (sub_is_sub && lea_size == sub_size && plausible).then_some(sub_size)
}

/// 「設定目標」所設的導航器欄位偏移（相對導航器起點），由其指令讀出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Targets {
    /// 規劃模式（u32）。
    pub mode: usize,
    /// 遊戲規劃進去的清單（傳入時為空）。
    pub planned: usize,
    /// 路線目標，按路線次序（接了任務時其後是目的地）。
    pub route: usize,
    /// 要避開的地點。
    pub avoid: usize,
    /// 途徑點，按加入次序。
    pub waypoints: usize,
}

/// 「下一個節點」getter 所讀的欄位偏移：所屬路線 id（u32）與節點指標，
/// 兩者相對導航器起點。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NextNode {
    pub id: usize,
    pub node: usize,
}

/// `pattern` 在 `code` 中唯一出現的起點（留空處任何位元組皆可）；
/// 出現零次或多於一次都回傳 `None`。
pub fn find_unique(code: &[u8], pattern: &[Option<u8>]) -> Option<usize> {
    let mut only: Option<usize> = None;
    for (at, window) in code.windows(pattern.len()).enumerate() {
        if shape_matches(window, pattern) {
            if only.is_some() {
                return None;
            }
            only = Some(at);
        }
    }
    only
}

/// 由「設定目標」的指令讀出它所設的欄位（`code` 以函數開頭起）：模式與
/// 第一個清單在頭幾條指令，其餘清單按它載入的次序（`lea rcx, [rdi+list]`，
/// `48 8D 8F disp32`）在函數體前段逐個找。形狀不符或數字對不上
/// （模式應緊貼第一個清單之前、四個清單等距排列）則回傳 `None`。
pub fn read_set_targets(code: &[u8]) -> Option<Targets> {
    if !shape_matches(code, &SET_TARGETS) {
        return None;
    }
    let mode = disp32_at(code, 20)?;
    let planned = disp32_at(code, 27)?;
    let (route, avoid, waypoints) = following_lists(code)?;
    let list_size = route.checked_sub(planned)?;
    let adds_up = mode + 8 == planned
        && (8..=0x100).contains(&list_size)
        && avoid.checked_sub(route) == Some(list_size)
        && waypoints.checked_sub(avoid) == Some(list_size);
    adds_up.then_some(Targets { mode, planned, route, avoid, waypoints })
}

/// 「設定目標」開頭之後，函數體前 0x80 位元組內頭三個
/// `lea rcx, [rdi+list]` 的偏移，按出現次序；不足三個回傳 `None`。
fn following_lists(code: &[u8]) -> Option<(usize, usize, usize)> {
    let head = SET_TARGETS.len();
    let body = code.get(head..(head + 0x80).min(code.len()))?;
    let mut found = body
        .windows(7)
        .enumerate()
        .filter(|(_, window)| window[..3] == [0x48, 0x8d, 0x8f])
        .filter_map(|(at, _)| disp32_at(body, at + 3));
    Some((found.next()?, found.next()?, found.next()?))
}

/// 由「下一個節點」getter 的指令讀出欄位（`code` 以函數開頭起）；
/// 形狀不符或指標不在 id 之後緊貼的位置，回傳 `None`。
pub fn read_next_node(code: &[u8]) -> Option<NextNode> {
    if !shape_matches(code, &NEXT_NODE) {
        return None;
    }
    let id = disp32_at(code, 22)?;
    let node = disp32_at(code, 31)?;
    (id + 8 == node).then_some(NextNode { id, node })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ETS2 1.61.1.9 的「設定目標」（頭 0x73 位元組，取自遊戲執行檔）。
    const SET_TARGETS_1_61: &str = "48 89 5c 24 08 48 89 74 24 10 57 48 83 ec 20 48 8b f9 89 91 c8 01 00 00 48 81 c1 \
        d0 01 00 00 33 f6 49 8b d9 4c 3b c1 74 0c 49 8b d0 48 89 71 10 e8 db 3a 00 00 48 8d 8f f8 01 00 00 48 3b d9 \
        74 0c 48 8b d3 48 89 71 10 e8 c3 3a 00 00 48 8b 54 24 50 48 8d 8f 20 02 00 00 48 3b d1 74 09 48 89 71 10 e8 \
        a9 3a 00 00 48 8b 54 24 58 48 8d 8f 48 02 00 00";
    /// ATS 1.62.1.1 的同一函數。
    const SET_TARGETS_1_62: &str = "48 89 5c 24 08 48 89 74 24 10 57 48 83 ec 20 48 8b f9 89 91 d8 01 00 00 48 81 c1 \
        e0 01 00 00 33 f6 49 8b d9 4c 3b c1 74 0c 49 8b d0 48 89 71 10 e8 2b 3c 00 00 48 8d 8f 08 02 00 00 48 3b d9 \
        74 0c 48 8b d3 48 89 71 10 e8 13 3c 00 00 48 8b 54 24 50 48 8d 8f 30 02 00 00 48 3b d1 74 09 48 89 71 10 e8 \
        f9 3b 00 00 48 8b 54 24 58 48 8d 8f 58 02 00 00";
    /// ETS2 1.61.1.9 與 ATS 1.62.1.1 的「下一個節點」getter。
    const NEXT_NODE_1_61: &str = "40 53 48 83 ec 20 48 8b 41 08 48 8b d9 48 83 c1 08 ff 50 30 3b 83 90 01 00 00 75 \
        0d 48 8b 83 98 01 00 00 48 83 c4 20 5b c3";
    const NEXT_NODE_1_62: &str = "40 53 48 83 ec 20 48 8b 41 08 48 8b d9 48 83 c1 08 ff 50 30 3b 83 a0 01 00 00 75 \
        0d 48 8b 83 a8 01 00 00 48 83 c4 20 5b c3";

    /// ETS2 1.61.1.9 與 ATS 1.62.1.1 沿路線節點向後走的一段。
    const ROUTE_WALK_1_61: &str = "4d 8b 6b 08 49 8d 5d d0 4c 3b e3 74 41 49 83 fa 02 73 3b 44 8b 09 45 85 c9 74 0c \
        41 83 f9 01 75 16 48 39 79 08 eb 0e 48 8b 41 08 48 39 78 28 74 51 48 39 78 20 74 4b 48 83 e9 30";
    const ROUTE_WALK_1_62: &str = "4d 8b 6b 08 49 8d 5d c8 4c 3b e3 74 41 49 83 fa 02 73 3b 44 8b 0a 45 85 c9 74 0c \
        41 83 f9 01 75 16 48 39 7a 08 eb 0e 48 8b 42 08 48 39 78 28 74 4a 48 39 78 20 74 44 48 83 ea 38";

    #[test]
    fn reads_a_route_nodes_size_in_each_version() {
        assert_eq!(read_route_walk(&bytes(ROUTE_WALK_1_61)), Some(0x30));
        assert_eq!(read_route_walk(&bytes(ROUTE_WALK_1_62)), Some(0x38));
        // 兩處大小不一致：不取。
        let mut apart = bytes(ROUTE_WALK_1_62);
        apart[58] = 0x40;
        assert_eq!(read_route_walk(&apart), None);
    }

    fn bytes(hex: &str) -> Vec<u8> {
        hex.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    #[test]
    fn reads_set_targets_lists_in_each_version() {
        assert_eq!(
            read_set_targets(&bytes(SET_TARGETS_1_61)),
            Some(Targets { mode: 0x1c8, planned: 0x1d0, route: 0x1f8, avoid: 0x220, waypoints: 0x248 })
        );
        assert_eq!(
            read_set_targets(&bytes(SET_TARGETS_1_62)),
            Some(Targets { mode: 0x1d8, planned: 0x1e0, route: 0x208, avoid: 0x230, waypoints: 0x258 })
        );
    }

    #[test]
    fn reads_the_next_node_in_each_version() {
        assert_eq!(read_next_node(&bytes(NEXT_NODE_1_61)), Some(NextNode { id: 0x190, node: 0x198 }));
        assert_eq!(read_next_node(&bytes(NEXT_NODE_1_62)), Some(NextNode { id: 0x1a0, node: 0x1a8 }));
    }

    #[test]
    fn reads_nothing_that_does_not_add_up() {
        // 一個清單偏了一個大小：不取。
        let mut skewed = bytes(SET_TARGETS_1_62);
        let at = skewed.len() - 4;
        skewed[at] = 0x60;
        assert_eq!(read_set_targets(&skewed), None);
        // 別的函數的開頭。
        assert_eq!(read_set_targets(&bytes(NEXT_NODE_1_62)), None);
        let mut node_apart = bytes(NEXT_NODE_1_62);
        node_apart[31] = 0xb0;
        assert_eq!(read_next_node(&node_apart), None);
    }

    #[test]
    fn finds_a_shape_once_with_its_offsets_left_open() {
        let mut code = vec![0xcc; 16];
        code.extend(bytes(NEXT_NODE_1_62));
        assert_eq!(find_unique(&code, &NEXT_NODE), Some(16));
        code.extend(bytes(NEXT_NODE_1_61));
        assert_eq!(find_unique(&code, &NEXT_NODE), None);
    }

    /// 邊界：空輸入、截短輸入、樣板比程式碼長，都只回傳 `None`，不慌。
    #[test]
    fn truncated_code_reads_as_nothing() {
        assert_eq!(read_route_walk(&[]), None);
        assert_eq!(read_set_targets(&[]), None);
        assert_eq!(read_next_node(&bytes(NEXT_NODE_1_62)[..20]), None);
        assert_eq!(find_unique(&[0x40, 0x53], &NEXT_NODE), None);
        assert_eq!(find_unique(&[], &NEXT_NODE), None);
    }
}
