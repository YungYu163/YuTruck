//! 從玩家的遊戲檔案取資料，並在運行期間持續監察：由遊戲已選玩家檔案的
//! 最新存檔（或遊戲最後寫入的存檔）取其擁有的車庫；由該存檔的玩家檔案取
//! 所用模組（不允許的地圖）與時區選項（玩家檔案的 `config.cfg`）；
//! 由遊戲設定取語言。遊戲經常存檔（行駛中自動存檔），新買的車庫很快便會
//! 在地圖上顯示為已擁有。讀取在主機自己的執行緒以外進行（解密與讀存檔需時），
//! 且只在有較新存檔或玩家檔案選項被儲存時才讀。喇叭隨部件而來的貨車，
//! 其部件喇叭亦在此找，貨車或部件改變時重新找。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

use yestplay_mapdata::locale;
use yestplay_mapdata::save::{self, Garages};
use yestplay_setup::game::Kind;
use yestplay_setup::profiles::{self, find_mod, is_hvt_map};
use yestplay_setup::{game, places};
use yestplay_shared::{BridgeMapping, TruckInfo};

use crate::fitted::{self, SavedTruck};
use crate::speakers::{self, Speaker};

/// 每隔多久查看有否較新的存檔。
const POLL_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default, PartialEq)]
/// 每個較新存檔所說的資料。
pub struct Player {
    pub garages: Garages,
    /// 玩家檔案在玩 HVT（Heavy Vehicles Turkey）的地圖，本程式不允許。
    pub hvt_map: bool,
    /// 遊戲語言（`tr_tr` 等），來自遊戲設定。
    pub language: Option<String>,
    /// 玩家檔案開啟了遊戲時區：遊戲時鐘顯示貨車所在國家的時間。
    pub time_zones: bool,
    /// 玩家檔案的單位：英里與 mph（`true`）或公里與 km/h；選項未寫明時為 `None`。
    pub mph: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
/// SDK 所指貨車的部件喇叭（`None`：存檔找不到，或沒有部件帶喇叭）。
pub struct PartSpeakers {
    pub truck: TruckInfo,
    pub speakers: Option<Vec<Speaker>>,
}

pub struct PlayerWatch {
    pub updates: Receiver<Player>,
    pub speakers: Receiver<PartSpeakers>,
    trucks: Sender<TruckInfo>,
}

impl PlayerWatch {
    /// 玩家現在所駕貨車（SDK 的），供找其部件喇叭。
    pub fn truck(&self, truck: TruckInfo) {
        let _ = self.trucks.send(truck);
    }

    /// 監察插件所指遊戲的檔案；未有遊戲運行前看 ETS2 的，遊戲關閉後看最後那款的。
    pub fn start(bridge: Arc<BridgeMapping>) -> Self {
        let (sender, updates) = mpsc::channel();
        let (speakers_sender, speakers) = mpsc::channel();
        let (trucks, truck_updates) = mpsc::channel::<TruckInfo>();
        let _ = std::thread::Builder::new().name("yestplay-player".into()).spawn(move || {
            let mut kind = Kind::Ets2;
            let mut documents = places::game_documents(kind);
            let mut game = game::find(kind).into_iter().next();
            let mut last: Option<(PathBuf, SystemTime, Option<SystemTime>)> = None;
            let mut truck: Option<TruckInfo> = None;
            let mut saved: Vec<SavedTruck> = Vec::new();
            let mut mod_files: Vec<PathBuf> = Vec::new();
            let mut found_from: Option<(TruckInfo, Option<SavedTruck>, Vec<PathBuf>)> = None;
            loop {
                if let Some(played) = Kind::of_bridge(bridge.bridge().plugin.game.load(Ordering::Acquire))
                    && played != kind
                {
                    kind = played;
                    documents = places::game_documents(kind);
                    game = game::find(kind).into_iter().next();
                    (last, saved, mod_files, found_from) = (None, Vec::new(), Vec::new(), None);
                    log!("player: {} ({:?})", kind.name(), documents.as_deref().map(Path::display));
                }
                let userdata = places::steam_user();
                let latest = documents.as_deref().and_then(|dir| {
                    let selected = profiles::selected(dir);
                    let of_selected = selected.as_deref().and_then(|name| {
                        save::latest_of(dir, userdata.as_deref(), kind.steam_app(), |folder| {
                            profiles::name_from_folder(folder).as_deref() == Some(name)
                        })
                    });
                    of_selected.or_else(|| save::latest(dir, userdata.as_deref(), kind.steam_app()))
                });
                let stamped = latest.and_then(|path| Some((modified_at(&path)?, path)));
                let options = stamped.as_ref().and_then(|(_, path)| options_path_for(path));
                let options_written = options.as_deref().and_then(modified_at);
                if let Some((modified, path)) = stamped
                    && last.as_ref() != Some(&(path.clone(), modified, options_written))
                {
                    match load_units(&path) {
                        Ok(units) => {
                            let mods = save::profile_of(&path)
                                .and_then(|profile| load_units(&profile).ok())
                                .map(|units| save::active_mods(&units))
                                .unwrap_or_default();
                            let mod_dir = documents.as_deref().map(|dir| dir.join("mod")).unwrap_or_default();
                            let found: Vec<_> =
                                mods.iter().map(|listed| find_mod(kind, listed, game.as_ref(), &mod_dir)).collect();
                            let hvt_map =
                                mods.iter().zip(&found).any(|(listed, m)| is_hvt_map(listed) || m.is_hvt_map());
                            saved = fitted::saved_trucks(&units);
                            mod_files = found.into_iter().filter_map(|m| m.files).collect();
                            let config = options.as_deref().and_then(|file| std::fs::read_to_string(file).ok());
                            let player = Player {
                                garages: save::garages(&units),
                                hvt_map,
                                language: documents.as_deref().and_then(read_game_language),
                                time_zones: config.as_deref().is_some_and(time_zones_enabled),
                                mph: config.as_deref().and_then(uses_mph),
                            };
                            if sender.send(player).is_err() {
                                return;
                            }
                        }
                        Err(error) => log!("save {}: {error}", path.display()),
                    }
                    last = Some((path, modified, options_written));
                }
                if let (Some(truck), Some(game)) = (truck, game.as_ref())
                    && speakers::by_parts(truck.id.as_str())
                {
                    let saved_truck = fitted::find(&saved, &truck).cloned();
                    let from = (truck, saved_truck, mod_files.clone());
                    if found_from.as_ref() != Some(&from) {
                        let speakers = resolve_part_speakers(&truck, from.1.as_ref(), &game.dir, &mod_files);
                        found_from = Some(from);
                        if speakers_sender.send(PartSpeakers { truck, speakers }).is_err() {
                            return;
                        }
                    }
                }
                match truck_updates.recv_timeout(POLL_INTERVAL) {
                    Ok(first) => truck = Some(truck_updates.try_iter().last().unwrap_or(first)),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Self { updates, speakers, trucks }
    }
}

/// `truck` 的部件喇叭，按存檔中該車的部件，由遊戲與模組檔案讀取；
/// 不在存檔或沒有部件帶喇叭時為 `None`（並寫入日誌）。
fn resolve_part_speakers(
    truck: &TruckInfo,
    saved: Option<&SavedTruck>,
    game_dir: &Path,
    mod_files: &[PathBuf],
) -> Option<Vec<Speaker>> {
    let name = format!("{} ({})", truck.id.as_str(), truck.plate.as_str());
    let Some(saved) = saved else {
        log!("speakers: {name} isn't in the save yet");
        return None;
    };
    let started = Instant::now();
    let found =
        fitted::mount(game_dir, mod_files, &saved.model).and_then(|files| fitted::speakers(&files, saved, truck.head));
    let took = started.elapsed().as_secs_f32();
    match found {
        Ok(Some(fitted)) => {
            log!(
                "speakers: {name}, {} from its parts in {took:.1} s: {}",
                fitted.speakers.len(),
                fitted.parts.join(", ")
            );
            Some(fitted.speakers)
        }
        Ok(None) => {
            log!("speakers: {name}: none of its parts has speakers known ({took:.1} s)");
            None
        }
        Err(error) => {
            log!("speakers: {name}: its parts couldn't be read: {error}");
            None
        }
    }
}


/// 檔案的最後修改時間；讀不到時為 `None`。
fn modified_at(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// 讀取一個 SII 檔案的全部單位。
fn load_units(path: &Path) -> Result<Vec<yestplay_mapdata::sii::Unit>, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    save::read(&data).map_err(|e| e.to_string())
}

/// 遊戲語言，來自其設定（`uset g_lang_init "tr_tr"`）。
fn read_game_language(game_documents: &Path) -> Option<String> {
    locale::game_language(&std::fs::read_to_string(game_documents.join("config.cfg")).ok()?)
}

/// 一個存檔所屬玩家檔案的選項檔（`profiles/<profile>/config.cfg`）。
fn options_path_for(save: &Path) -> Option<PathBuf> {
    Some(save::profile_of(save)?.parent()?.join("config.cfg"))
}

/// 玩家檔案選項是否使用英里：`uset g_mph "1"` 為英里與 mph，`"0"` 為公里；
/// 未有寫明時為 `None`。
fn uses_mph(config: &str) -> Option<bool> {
    setting_values(config, "g_mph").next().map(|value| value.trim_matches('"') == "1")
}

/// 設定檔中 `uset <key> "<值>"` 各行的值，依出現次序；沒有值的行不算。
fn setting_values<'a>(config: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> {
    config.lines().filter_map(move |line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("uset") && words.next() == Some(key)).then(|| words.next()).flatten()
    })
}

/// 玩家檔案選項是否開啟遊戲時區：`uset g_time_zones "1"`（只顯示時間）
/// 或 `"2"`（完整資訊）；`"0"` 或未寫明即關閉。
fn time_zones_enabled(config: &str) -> bool {
    setting_values(config, "g_time_zones").any(|value| !matches!(value.trim_matches('"'), "" | "0"))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    #[test]
    fn reads_whether_the_profile_is_in_miles() {
        assert_eq!(super::uses_mph("uset g_hud_speed_limit \"1\"
uset g_mph \"1\"
"), Some(true));
        assert_eq!(super::uses_mph("uset g_mph \"0\"
"), Some(false));
        assert_eq!(super::uses_mph("uset g_mpg \"2\"
uset g_lang_init \"tr_tr\"
"), None);
    }

    #[test]
    fn reads_whether_the_profile_has_time_zones_on() {
        assert!(!super::time_zones_enabled("uset g_hud_speed_limit \"1\"\nuset g_time_zones \"0\"\n"));
        assert!(super::time_zones_enabled("uset g_time_zones \"1\"\r\n"));
        assert!(super::time_zones_enabled("uset g_heavy_cargo_popup \"1\"\nuset g_time_zones \"2\"\n"));
        assert!(!super::time_zones_enabled("uset g_lang_init \"tr_tr\"\n"));
    }

    #[test]
    fn finds_the_options_of_a_saves_profile() {
        assert_eq!(
            super::options_path_for(Path::new("profiles/57/save/autosave/game.sii")),
            Some(PathBuf::from("profiles/57/config.cfg"))
        );
    }

    #[test]
    fn setting_values_skip_lines_without_a_value() {
        assert_eq!(super::uses_mph("uset g_mph\nuset g_mph \"1\"\n"), Some(true));
        assert!(!super::time_zones_enabled("uset g_time_zones \"\"\n"));
        assert!(super::time_zones_enabled("uset g_time_zones \"0\"\nuset g_time_zones \"2\"\n"));
    }

}
