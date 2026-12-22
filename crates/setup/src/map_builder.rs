//! 地圖在獨立程序 `westplay-maps.exe` 裡建置：主程式把要建甚麼
//! （[`Request`]，標準輸入一行 JSON）交給它，進度逐行 JSON 自其
//! 標準輸出回報（[`Said`]）。建置崩潰（讀錯某個 mod 一類）只結束
//! 該程序，不拖垮主程式；該程序亦可用自家的記憶體配置器 mimalloc，
//! 建置明顯較快（Windows 自家 heap 每條執行緒搶同一把鎖：建築模型
//! 用它 50 秒、不用 6 秒，原版地圖 217 秒對 133 秒），主程式則
//! 維持 Windows 的配置器。
//!
//! [`build`] 是建置本身：獨立程序跑它；程序不在場時（未建置它的
//! 開發版），主程式在自家程序裡跑同一份。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use westplay_mapdata::export::{MapSize, Progress, Stage};

use crate::game::Game;
use crate::map::{self, BuildError, LeftOut};
use crate::profiles::Profile;

/// 地圖建置程序的檔名，與主程式並排。
pub const FILE_NAME: &str = "westplay-maps.exe";

/// 告訴地圖建置程序用哪個記憶體配置器的環境變數（[`MIMALLOC`] 表示
/// mimalloc，否則 Windows 的）；在首次配置前讀取，一個程序一生一個。
pub const ALLOCATOR_VARIABLE: &str = "WESTPLAY_MAP_ALLOCATOR";
pub const MIMALLOC: &str = "mimalloc";

/// 要建甚麼。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub game: Game,
    pub profile: Profile,
    /// 地名所用的語言（`tr_tr` 一類）。
    pub language: Option<String>,
    /// 本產品的地圖資料夾：地圖建進其下的專屬子資料夾。
    pub maps: PathBuf,
    /// 加速建置：用盡執行緒，記憶體容許時同時多畫。
    pub fast: bool,
}

/// 建置進展如何。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Said {
    /// 進度（`stage`：`reading`、`drawing`、`tiles`、`done`），連同
    /// 建置已佔的記憶體（位元組；`None` 表示未知）。
    Progress {
        stage: String,
        done: f32,
        size: Option<Size>,
        memory: Option<u64>,
    },
    Built(Outcome),
    Failed(Failure),
}

/// 待畫地圖的規模（對應 `export::MapSize`）。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Size {
    pub items: usize,
    pub extent: [f32; 4],
    pub sea_cells: u64,
    pub sea_cell: f32,
}

/// 建置完成後除地圖外回報的事項（主程式逐項記入日誌）。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    /// 檔案讀不到而被撇除的地圖 mod。
    pub left_out: Vec<LeftOut>,
    /// 國家時區讀不到的原因，讀到則 `None`。
    pub time_zones_unread: Option<String>,
    /// 未擁有的地圖 DLC 撇除了多少：按其守衛撇的，與按其所在州撇的
    /// （`None` 表示地圖完整畫出）。
    pub not_owned: Option<(usize, usize)>,
    /// 遊戲世界圖與道路的貼合程度，及有沒有採用。
    pub world: Option<(f32, bool)>,
    /// 讀不到或看不懂的定義與 prefab 描述檔數目（其定義的內容被撇除），
    /// 連同頭幾個（各自所屬 mod 與原因）。
    #[serde(default)]
    pub unread: (usize, Vec<String>),
}

/// 建置為何沒做出地圖。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "camelCase")]
pub enum Failure {
    /// 遊戲正在運行：待其關閉後再建。
    GameRunning,
    Error {
        error: String,
    },
}

/// 階段與其線路名稱的對照，兩個方向共用一張表。
const STAGE_NAMES: [(Stage, &str); 4] = [
    (Stage::Reading, "reading"),
    (Stage::Drawing, "drawing"),
    (Stage::Tiles, "tiles"),
    (Stage::Done, "done"),
];

/// 規模轉成線路形態。
fn size_out(size: MapSize) -> Size {
    Size { items: size.items, extent: size.extent, sea_cells: size.sea_cells, sea_cell: size.sea_cell }
}

/// 規模自線路形態轉回。
fn size_in(size: Size) -> MapSize {
    MapSize { items: size.items, extent: size.extent, sea_cells: size.sea_cells, sea_cell: size.sea_cell }
}

/// 建置成果整理成回報形態。
fn outcome_of(built: map::Built) -> Outcome {
    let summary = built.summary;
    Outcome {
        left_out: built.left_out,
        time_zones_unread: summary.time_zones_unread,
        not_owned: summary.not_owned.map(|dropped| (dropped.guarded, dropped.elsewhere)),
        world: summary.world,
        unread: (summary.unread.count, summary.unread.first),
    }
}

/// 在本程序建 `request` 的地圖，進度經 `said` 回報，最後回傳結局；
/// `stop` 被另一執行緒置起時，在下一步結束。
pub fn build(
    request: &Request,
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    said: &mut dyn FnMut(Said),
    memory: &dyn Fn() -> Option<u64>,
) -> Said {
    let mut relay = |progress: Progress| {
        said(Said::Progress {
            stage: stage_name(progress.stage).to_owned(),
            done: progress.done,
            size: progress.size.map(size_out),
            memory: memory(),
        })
    };
    let result =
        map::build(&request.game, &request.profile, request.language.as_deref(), &request.maps, stop, &mut relay);
    match result {
        Ok(built) => Said::Built(outcome_of(built)),
        Err(BuildError::GameRunning) => Said::Failed(Failure::GameRunning),
        Err(error) => Said::Failed(Failure::Error { error: error.to_string() }),
    }
}

/// 階段的線路名稱，如 [`Said::Progress`] 所載。
pub fn stage_name(stage: Stage) -> &'static str {
    STAGE_NAMES.iter().find(|(known, _)| *known == stage).map(|(_, name)| *name).unwrap_or("done")
}

/// [`Said::Progress`] 轉回 export 的進度形態（不認得的階段回 `None`）。
pub fn progress_of(stage: &str, done: f32, size: Option<Size>) -> Option<Progress> {
    let stage = STAGE_NAMES.iter().find(|(_, name)| *name == stage).map(|(known, _)| *known)?;
    Some(Progress { stage, done, size: size.map(size_in) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Kind;

    #[test]
    fn a_request_and_what_is_said_go_through_json_as_they_are() {
        let request = Request {
            game: Game {
                kind: Kind::Ets2,
                dir: PathBuf::from("C:/Games/ETS2"),
                found_by: crate::game::FoundBy::Steam,
                version: Some(crate::game::Version([1, 61, 1, 9])),
                dlcs: vec!["dlc_balkan_e".into()],
            },
            profile: Profile::new_player(Kind::Ets2),
            language: Some("tr_tr".into()),
            maps: PathBuf::from("C:/maps"),
            fast: true,
        };
        let json = serde_json::to_string(&request).unwrap();
        assert!(!json.contains('\n'), "one line");
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), request);
        for said in [
            Said::Progress {
                stage: "drawing".into(),
                done: 0.4,
                size: Some(Size { items: 3, extent: [0.0, 1.0, 2.0, 3.0], sea_cells: 9, sea_cell: 20.0 }),
                memory: Some(1 << 30),
            },
            Said::Built(Outcome { not_owned: Some((1, 2)), world: Some((0.9, true)), ..Outcome::default() }),
            Said::Failed(Failure::GameRunning),
            Said::Failed(Failure::Error { error: "a mod".into() }),
        ] {
            let json = serde_json::to_string(&said).unwrap();
            assert_eq!(serde_json::from_str::<Said>(&json).unwrap(), said, "{json}");
        }
    }

    #[test]
    fn each_stage_by_its_name_and_back() {
        for stage in [Stage::Reading, Stage::Drawing, Stage::Tiles, Stage::Done] {
            assert_eq!(progress_of(stage_name(stage), 0.5, None).map(|progress| progress.stage), Some(stage));
        }
        assert_eq!(progress_of("cooking", 0.5, None), None);
    }

    #[test]
    fn stage_names_are_case_sensitive_and_size_round_trips() {
        assert_eq!(progress_of("Reading", 0.5, None), None);
        assert_eq!(progress_of("", 0.5, None), None);
        let size = Size { items: 7, extent: [1.5, -2.5, 3.5, 4.5], sea_cells: 11, sea_cell: 20.0 };
        let progress = progress_of("tiles", 0.25, Some(size)).unwrap();
        assert_eq!(progress.stage, Stage::Tiles);
        assert_eq!(progress.done, 0.25);
        let back = progress.size.unwrap();
        assert_eq!((back.items, back.extent, back.sea_cells, back.sea_cell), (7, [1.5, -2.5, 3.5, 4.5], 11, 20.0));
        // 舊版 Outcome JSON 沒有 unread 欄，仍讀得回來並補預設值。
        let old = r#"{"leftOut":[],"timeZonesUnread":null,"notOwned":null,"world":null}"#;
        assert_eq!(serde_json::from_str::<Outcome>(old).unwrap(), Outcome::default());
    }
}
