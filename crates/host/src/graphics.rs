//! 駕駛室畫面要在哪一張顯示卡上繪製。
//!
//! WebView2 預設使用 Windows 排在最前的顯示卡，筆電上多半是內顯；遊戲卻通常跑在獨顯上，
//! 結果每一幀先在弱卡畫好、再跨卡複製過去。因此主程式自己挑卡，並以 Chromium 的
//! `--use-adapter-luid` 參數（LUID 高低兩半以十進位寫）告訴 WebView2 要用哪一張——
//! 這是拿同引擎的 Edge 實測確認過的切換方式。挑選次序：玩家在 companion 選定的卡
//! （仍在機上時）優先；其次是遊戲正在用的卡；遊戲未開或已關閉時維持現用卡不變；
//! 都沒有才用 Windows 排名最前的高效能卡。若結論與 WebView2 啟動時用的卡不同，
//! 必須重啟 WebView2，lib.rs 會以 [`GpuChanged`] 結束本輪執行、再重新拉起。

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1, IDXGIFactory1,
    IDXGIFactory6,
};
use windows::core::Interface;

/// 一張顯示卡：`id` 是保存玩家選擇用的穩定識別（PCI 編號組合，跨開機不變，LUID 則不然），
/// `name` 是顯示名稱，`luid` 只代表本次開機內的這張卡。
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Adapter {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    pub luid: LUID,
}

/// 列出本機所有實體顯示卡（略過 Windows 軟體卡），高效能卡排在前面，次序依 Windows 排名。
pub fn adapters() -> Vec<Adapter> {
    let mut collected: Vec<Adapter> = Vec::new();
    for raw in enumerate_raw_adapters() {
        // SAFETY: raw 在列舉期間持有參照、仍然有效；描述寫入本機變數。
        let Ok(description) = (unsafe { raw.GetDesc1() }) else { continue };
        if description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let identity = pci_identity(
            description.VendorId,
            description.DeviceId,
            description.SubSysId,
            description.Revision,
        );
        collected.push(Adapter {
            id: disambiguated_id(identity, &collected),
            name: cleaned_name(&description.Description),
            luid: description.AdapterLuid,
        });
    }
    collected
}

/// 向 DXGI 取得原始 adapter 清單：優先用 IDXGIFactory6 按高效能偏好排名，
/// 舊系統不支援時退回 IDXGIFactory1 的一般列舉。工廠建立失敗就回空清單。
fn enumerate_raw_adapters() -> Vec<IDXGIAdapter1> {
    // SAFETY: 純 DXGI 列舉呼叫，只用本機變數；工廠與各 adapter 離開作用域時自動釋放。
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return Vec::new() };
        match factory.cast::<IDXGIFactory6>() {
            Ok(ranked_factory) => (0..)
                .map_while(|index| {
                    ranked_factory.EnumAdapterByGpuPreference(index, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE).ok()
                })
                .collect(),
            Err(_) => (0..).map_while(|index| factory.EnumAdapters1(index).ok()).collect(),
        }
    }
}

/// PCI 身份字串：廠商、裝置、子系統、修訂號，補零到固定寬度，令同一張卡每次開機都得到同一串。
fn pci_identity(vendor_id: u32, device_id: u32, subsystem_id: u32, revision: u32) -> String {
    format!("{:04x}:{:04x}:{:08x}:{}", vendor_id, device_id, subsystem_id, revision)
}

/// 兩張同型號卡的 PCI 身份相同，第二張起在尾巴加序號分辨（`#2`、`#3`……）。
fn disambiguated_id(identity: String, already_listed: &[Adapter]) -> String {
    let twins_seen = already_listed
        .iter()
        .filter(|listed| listed.id.split('#').next() == Some(identity.as_str()))
        .count();
    if twins_seen == 0 { identity } else { format!("{identity}#{}", twins_seen + 1) }
}

/// DXGI 描述裏的名稱是定長 UTF-16 陣列：先去掉尾部補的 NUL，再修掉兩邊空白。
fn cleaned_name(units: &[u16]) -> String {
    String::from_utf16_lossy(units).trim_end_matches('\0').trim().to_string()
}

/// 兩個 LUID 是否指同一張卡（高低兩半都要相同）。
pub fn same(a: LUID, b: LUID) -> bool {
    (a.HighPart, a.LowPart) == (b.HighPart, b.LowPart)
}

/// 決定駕駛室畫在哪張卡上：玩家選定的 `chosen` 若仍在清單內就用它；否則用遊戲所在的
/// `game`；再否則維持目前的 `current`（遊戲關掉也不搬家）；最後用清單第一張
/// （Windows 的高效能卡）。清單為空時回 `None`，`game`／`current` 不在清單內視同未提供。
pub fn choose(chosen: Option<&str>, game: Option<LUID>, current: Option<LUID>, adapters: &[Adapter]) -> Option<LUID> {
    if let Some(picked) = chosen.and_then(|wanted_id| adapters.iter().find(|card| card.id == wanted_id)) {
        return Some(picked.luid);
    }
    for candidate in [game, current].into_iter().flatten() {
        if let Some(confirmed) = listed_luid(candidate, adapters) {
            return Some(confirmed);
        }
    }
    adapters.first().map(|card| card.luid)
}

/// `candidate` 若確實在清單內就原樣回傳，否則視為過期資料回 `None`。
fn listed_luid(candidate: LUID, adapters: &[Adapter]) -> Option<LUID> {
    adapters.iter().any(|card| same(card.luid, candidate)).then_some(candidate)
}

/// 令 WebView2 在 `luid` 這張卡上繪製的瀏覽器參數。
pub fn browser_argument(luid: LUID) -> String {
    format!("--use-adapter-luid={},{}", luid.HighPart, luid.LowPart)
}

/// 在清單中查 `luid` 對應顯示卡的名稱。
pub fn name_of(luid: LUID, adapters: &[Adapter]) -> Option<String> {
    adapters.iter().find(|card| same(card.luid, luid)).map(|card| card.name.clone())
}

/// 本輪執行因換卡而結束：等 WebView2 的瀏覽器全部退出（`webview::wait_for_browsers`）後重新啟動。
#[derive(Debug)]
pub struct GpuChanged;

impl std::fmt::Display for GpuChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the cab moves to another GPU")
    }
}

impl std::error::Error for GpuChanged {}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_luid(low: u32) -> LUID {
        LUID { LowPart: low, HighPart: 0 }
    }

    fn sample_adapters() -> Vec<Adapter> {
        vec![
            Adapter {
                id: "10de:2702:00000000:161".into(),
                name: "NVIDIA GeForce RTX 4080 SUPER".into(),
                luid: make_luid(0x10e61),
            },
            Adapter {
                id: "1002:164e:00000000:197".into(),
                name: "AMD Radeon(TM) Graphics".into(),
                luid: make_luid(0x11deb),
            },
        ]
    }

    #[test]
    fn picks_the_players_choice_then_the_games_then_keeps_its_own() {
        let cards = sample_adapters();
        let (nvidia, radeon) = (Some(make_luid(0x10e61)), Some(make_luid(0x11deb)));
        let pick = |chosen, game, current| choose(chosen, game, current, &cards).map(|luid| luid.LowPart);
        // 遊戲未開：Windows 的高效能卡。
        assert_eq!(pick(None, None, None), Some(0x10e61));
        // 遊戲在 Radeon 上：跟過去。
        assert_eq!(pick(None, radeon, nvidia), Some(0x11deb));
        // 遊戲關掉：留在原地。
        assert_eq!(pick(None, None, radeon), Some(0x11deb));
        // 玩家選擇優先，連遊戲的卡也要讓路。
        assert_eq!(pick(Some("1002:164e:00000000:197"), nvidia, nvidia), Some(0x11deb));
        // 選定的卡已不在（拔掉），或 LUID 不在清單內（過期）：由我們挑。
        assert_eq!(pick(Some("10de:0000:00000000:1"), radeon, None), Some(0x11deb));
        assert_eq!(pick(None, Some(make_luid(0x99)), Some(make_luid(0x98))), Some(0x10e61));
        assert_eq!(choose(None, None, None, &[]), None);
    }

    #[test]
    fn tells_webview2_the_gpu_in_decimal_halves() {
        // 以 Edge 實測：`0,73195` 在 Radeon（LUID 0x0:0x11deb）上繪製。
        assert_eq!(browser_argument(make_luid(0x11deb)), "--use-adapter-luid=0,73195");
    }

    #[test]
    fn lists_this_pcs_gpus_with_ids_that_tell_them_apart() {
        let listed = adapters();
        let mut ids: Vec<&str> = listed.iter().map(|card| card.id.as_str()).collect();
        ids.dedup();
        assert_eq!(ids.len(), listed.len());
        assert!(listed.iter().all(|card| !card.name.is_empty() && !card.name.contains("Basic Render")));
    }

    #[test]
    fn same_needs_both_halves_to_match() {
        let base = LUID { LowPart: 7, HighPart: 3 };
        assert!(same(base, LUID { LowPart: 7, HighPart: 3 }));
        assert!(!same(base, LUID { LowPart: 7, HighPart: 4 }));
        assert!(!same(base, LUID { LowPart: 8, HighPart: 3 }));
    }

    #[test]
    fn browser_argument_keeps_a_negative_high_part_as_is() {
        assert_eq!(browser_argument(LUID { LowPart: 5, HighPart: -1 }), "--use-adapter-luid=-1,5");
    }

    #[test]
    fn name_of_finds_only_listed_cards() {
        let cards = sample_adapters();
        assert_eq!(name_of(make_luid(0x11deb), &cards).as_deref(), Some("AMD Radeon(TM) Graphics"));
        assert_eq!(name_of(make_luid(0x42), &cards), None);
        assert_eq!(name_of(make_luid(0x11deb), &[]), None);
    }

    #[test]
    fn an_unmatched_choice_falls_through_to_the_game() {
        let cards = sample_adapters();
        // 空字串與不存在的 id 都不算選定，之後照常看遊戲的卡。
        assert_eq!(choose(Some(""), Some(make_luid(0x11deb)), None, &cards).map(|luid| luid.LowPart), Some(0x11deb));
        assert_eq!(choose(Some("nope"), None, None, &cards).map(|luid| luid.LowPart), Some(0x10e61));
    }

    #[test]
    fn pci_identity_pads_each_field_to_its_width() {
        assert_eq!(pci_identity(0x10de, 0x2702, 0, 161), "10de:2702:00000000:161");
        assert_eq!(pci_identity(0x1, 0x2, 0x3, 0), "0001:0002:00000003:0");
    }

    #[test]
    fn twin_cards_get_numbered_ids() {
        let mut listed = sample_adapters();
        assert_eq!(disambiguated_id("10de:2702:00000000:161".into(), &listed), "10de:2702:00000000:161#2");
        listed.push(Adapter {
            id: "10de:2702:00000000:161#2".into(),
            name: "twin".into(),
            luid: make_luid(0x77),
        });
        assert_eq!(disambiguated_id("10de:2702:00000000:161".into(), &listed), "10de:2702:00000000:161#3");
        assert_eq!(disambiguated_id("8086:1234:00000000:1".into(), &listed), "8086:1234:00000000:1");
        assert_eq!(disambiguated_id("8086:1234:00000000:1".into(), &[]), "8086:1234:00000000:1");
    }

    #[test]
    fn cleaned_name_strips_padding_and_surrounding_space() {
        let padded: Vec<u16> = "  Card X  ".encode_utf16().chain([0, 0, 0]).collect();
        assert_eq!(cleaned_name(&padded), "Card X");
        assert_eq!(cleaned_name(&[]), "");
        assert_eq!(cleaned_name(&[0, 0]), "");
    }
}
