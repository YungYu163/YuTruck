//! 安裝紀錄：跨次執行保留下來的只有「哪些遊戲已完成安裝」與「引導流程是否走完」。
//! 紀錄存放在設定資料夾的 `setup.json`；每款遊戲一筆（ETS2、ATS 各自獨立），並記下
//! 當時負責放入插件與模組的版本。玩家檔案、模組清單、帳戶資料一概不寫進來。

use std::io;
use std::path::{Path, PathBuf};

use crate::game::{Game, Kind};

/// 紀錄檔在設定資料夾中的檔名。
pub const FILE_NAME: &str = "setup.json";

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Record {
    /// 已完成安裝的遊戲（插件、模組與地圖都已就位者）。
    pub games: Vec<SetUp>,
    /// 引導流程已走至最後一步；之後主介面直接開啟自己的頁面。
    pub finished: bool,
    /// 支援第二款遊戲之前的舊格式：單一遊戲的資料夾。只讀入 `games`，寫出時不再出現。
    #[serde(rename = "game", skip_serializing)]
    legacy_dir: Option<PathBuf>,
    /// 舊格式中那款遊戲的安裝版本，同樣只供讀入遷移。
    #[serde(rename = "version", skip_serializing)]
    legacy_version: Option<String>,
}

/// 一款已完成安裝的遊戲。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetUp {
    /// 遊戲安裝資料夾。
    pub dir: PathBuf,
    /// 把插件與模組放入該遊戲的版本；版本不同（其後更新過）便重新放入。
    /// 早期未記錄版本者為 `None`。
    pub version: Option<String>,
}

/// 從磁碟讀回紀錄原文並解析；檔案不存在或內容無法解析時，一律視作全新紀錄。
fn read_stored(folder: &Path) -> Record {
    let Ok(text) = std::fs::read_to_string(folder.join(FILE_NAME)) else {
        return Record::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

/// 把舊格式的單一遊戲併入 `games`：僅在新格式尚無任何遊戲時才遷移，
/// 遷移與否，舊欄位讀完即清空，之後寫出的只會是新格式。
fn absorb_legacy(record: &mut Record) {
    let legacy_dir = record.legacy_dir.take();
    let legacy_version = record.legacy_version.take();
    if record.games.is_empty() {
        if let Some(dir) = legacy_dir {
            record.games.push(SetUp { dir, version: legacy_version });
        }
    }
}

/// 寫入途中的暫存檔路徑：先寫在正式檔旁邊，寫完再整檔搬過去取代。
fn staging_path(folder: &Path) -> PathBuf {
    folder.join(format!("{FILE_NAME}.partial"))
}

/// 重新安裝 `incoming` 時，舊紀錄 `existing` 是否應保留：
/// 同一資料夾的舊筆記由新筆記取代；同款遊戲的另一份安裝亦然；
/// 已不存在於磁碟的舊筆記（認不出是哪款遊戲）則保留不動。
fn survives_reinstall(existing: &SetUp, incoming: &Game) -> bool {
    if existing.dir == incoming.dir {
        return false;
    }
    match Game::recognise(&existing.dir) {
        None => true,
        Some(other) => other.kind != incoming.kind,
    }
}

impl Record {
    /// 讀取 `dir` 中的紀錄：尚未建立（首次執行）或讀不懂時，回傳一份全新紀錄。
    pub fn load(dir: &Path) -> Self {
        let mut record = read_stored(dir);
        absorb_legacy(&mut record);
        record
    }

    /// 把紀錄存入 `dir`：先寫入旁邊的暫存檔，再搬過去覆蓋正式檔，
    /// 避免寫到一半中斷時留下半份紀錄。
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let staging = staging_path(dir);
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        std::fs::write(&staging, text)?;
        std::fs::rename(&staging, dir.join(FILE_NAME))
    }

    /// 紀錄中至今仍存在於磁碟的遊戲，依紀錄順序重新辨認後回傳。
    pub fn games(&self) -> Vec<Game> {
        let mut present = Vec::new();
        for entry in &self.games {
            if let Some(game) = Game::recognise(&entry.dir) {
                present.push(game);
            }
        }
        present
    }

    /// 指定種類的遊戲若已安裝且仍在磁碟上，回傳該遊戲。
    pub fn game(&self, kind: Kind) -> Option<Game> {
        for game in self.games() {
            if game.kind == kind {
                return Some(game);
            }
        }
        None
    }

    /// 當初為 `game` 完成安裝的版本；未安裝、或安裝時尚未記錄版本者為 `None`。
    pub fn version_of(&self, game: &Game) -> Option<&str> {
        for entry in &self.games {
            if entry.dir == game.dir {
                return entry.version.as_deref();
            }
        }
        None
    }

    /// 記下 `game` 已由 `version` 完成安裝：取代同款遊戲先前的紀錄
    /// （不論是同一份安裝還是另一份），其餘遊戲的紀錄原樣保留，新紀錄排在最後。
    pub fn set_up(&mut self, game: &Game, version: &str) {
        self.games.retain(|entry| survives_reinstall(entry, game));
        self.games.push(SetUp { dir: game.dir.clone(), version: Some(version.to_owned()) });
    }

    /// 已安裝遊戲的資料夾清單，供地圖模組使用（`maps::SetUpGame`）。
    pub fn dirs(&self) -> Vec<PathBuf> {
        let mut folders = Vec::with_capacity(self.games.len());
        for entry in &self.games {
            folders.push(entry.dir.clone());
        }
        folders
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_setup_did() {
        let dir = std::env::temp_dir().join(format!("westplay-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Record::load(&dir), Record::default());

        let record = Record {
            games: vec![
                SetUp { dir: PathBuf::from(r"D:\SteamLibrary\steamapps\common\ETS2"), version: Some("1.0.0".into()) },
                SetUp { dir: PathBuf::from(r"D:\SteamLibrary\steamapps\common\ATS"), version: Some("2.2.0".into()) },
            ],
            finished: true,
            ..Record::default()
        };
        record.save(&dir).unwrap();
        assert_eq!(Record::load(&dir), record);

        // 讀不懂的紀錄重新開始。
        std::fs::write(dir.join(FILE_NAME), "{ not json").unwrap();
        assert_eq!(Record::load(&dir), Record::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_a_record_from_before_ats_as_its_one_game() {
        let dir = std::env::temp_dir().join(format!("westplay-record-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE_NAME), r#"{ "game": "D:\\Games\\ETS2", "version": "2.1.4", "finished": true }"#)
            .unwrap();
        let record = Record::load(&dir);
        assert_eq!(record.games, [SetUp { dir: PathBuf::from(r"D:\Games\ETS2"), version: Some("2.1.4".into()) }]);
        assert!(record.finished);
        // 再次寫出時只有新格式。
        record.save(&dir).unwrap();
        let text = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        assert!(text.contains("\"games\"") && !text.contains("\"game\""), "{text}");
        assert_eq!(Record::load(&dir), record);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_game_set_up_again_takes_the_place_of_its_own_only() {
        let root = std::env::temp_dir().join(format!("westplay-record-games-{}", std::process::id()));
        let install = |name: &str, exe: &str| {
            let dir = root.join(name);
            std::fs::create_dir_all(dir.join("bin").join("win_x64")).unwrap();
            std::fs::write(dir.join("base.scs"), b"").unwrap();
            std::fs::write(dir.join("bin").join("win_x64").join(exe), b"").unwrap();
            Game::recognise(&dir).unwrap()
        };
        let (ets2, ats, ets2_elsewhere) =
            (install("ets2", "eurotrucks2.exe"), install("ats", "amtrucks.exe"), install("ets2-b", "eurotrucks2.exe"));
        let mut record = Record::default();
        record.set_up(&ets2, "2.1.4");
        record.set_up(&ats, "2.2.0");
        assert_eq!(record.games().iter().map(|game| game.kind).collect::<Vec<_>>(), [Kind::Ets2, Kind::Ats]);
        assert_eq!(record.version_of(&ets2), Some("2.1.4"));
        // 重新安裝後，版本以最新一次為準。
        record.set_up(&ets2, "2.2.0");
        assert_eq!(record.version_of(&ets2), Some("2.2.0"));
        assert_eq!(record.games.len(), 2);
        // ETS2 的另一份安裝取代第一份，ATS 的紀錄保留。
        record.set_up(&ets2_elsewhere, "2.2.0");
        assert_eq!(record.game(Kind::Ets2).map(|game| game.dir), Some(ets2_elsewhere.dir.clone()));
        assert_eq!(record.game(Kind::Ats).map(|game| game.dir), Some(ats.dir.clone()));
        let _ = std::fs::remove_dir_all(&root);
    }

    // 新格式已有遊戲時，舊欄位直接丟棄，不會多出一筆；寫出亦不帶舊欄位。
    #[test]
    fn legacy_fields_are_dropped_when_games_already_exist() {
        let dir = std::env::temp_dir().join(format!("westplay-record-mixed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(FILE_NAME),
            r#"{ "games": [{ "dir": "D:\\Games\\ATS", "version": "2.2.0" }],
                 "game": "D:\\Games\\ETS2", "version": "2.1.4", "finished": false }"#,
        )
        .unwrap();
        let record = Record::load(&dir);
        assert_eq!(record.games, [SetUp { dir: PathBuf::from(r"D:\Games\ATS"), version: Some("2.2.0".into()) }]);
        assert_eq!(record.dirs(), [PathBuf::from(r"D:\Games\ATS")]);
        record.save(&dir).unwrap();
        let text = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        assert!(!text.contains("\"game\""), "{text}");
        // 存檔完成後不應留下暫存檔。
        assert!(!dir.join(format!("{FILE_NAME}.partial")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 存入尚不存在的巢狀資料夾時自動建立；空紀錄的查詢一律無結果。
    #[test]
    fn save_creates_missing_folders_and_empty_record_finds_nothing() {
        let dir = std::env::temp_dir()
            .join(format!("westplay-record-nested-{}", std::process::id()))
            .join("a")
            .join("b");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap().parent().unwrap());
        let record = Record::default();
        record.save(&dir).unwrap();
        assert_eq!(Record::load(&dir), record);
        assert!(record.games().is_empty());
        assert!(record.game(Kind::Ets2).is_none());
        assert!(record.dirs().is_empty());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap().parent().unwrap());
    }
}
