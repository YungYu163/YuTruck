//! 把本產品自遊戲移除，供 companion 的解除安裝用：刪其螢幕 mod
//! （自家資料夾一份，遊戲 `mod` 資料夾裡舊版留下的另一份），並把
//! 每個玩家檔案啟用清單裡的對應條目摘走，免得玩家檔案追索一個
//! 已不存在的 mod。安裝流程同樣做後兩步，清理舊版佈置過的遊戲：
//! mod 現在由插件掛載。插件本身歸 `plugin::uninstall`，自家資料
//! 歸應用程式刪除，都不在本檔範圍。
//!
//! 改玩家檔案只動其啟用清單（`save::without_mods`：二進位檔案除
//! 該清單外逐字節不變），寫入前先驗證（摘走條目後的檔案讀回來
//! 應與原檔只差該條目），再寫到旁邊的暫存檔並移覆原檔，玩家檔案
//! 不會留半截。寫出的是遊戲讀得懂的解密形態，下次遊戲存檔時
//! 自行再加密。

use std::io;
use std::path::{Path, PathBuf};

use yestplay_mapdata::save;
use yestplay_mapdata::sii::Unit;

use crate::game::Kind;
use crate::game_mod;
use crate::profiles;

/// 刪一個檔案；本來不存在不算錯。
fn delete_if_present(file: &Path) -> io::Result<()> {
    match std::fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// 自遊戲 Documents 的 `mod` 資料夾刪螢幕 mod（連寫到一半的殘檔），
/// 那是 1.2 版及以前放的位置；現在放自家資料夾（見 `game_mod`）。
/// 1.2 版只有 ETS2，檔名按 ETS2 的。
pub fn remove_mod(game_documents: &Path) -> io::Result<()> {
    remove_mod_from(&game_documents.join("mod"), Kind::Ets2)
}

/// 自 `dir` 刪遊戲 `kind` 的螢幕 mod，連寫到一半的殘檔一併。
pub fn remove_mod_from(dir: &Path, kind: Kind) -> io::Result<()> {
    let name = game_mod::file_name(kind);
    delete_if_present(&dir.join(name))?;
    delete_if_present(&dir.join(format!("{name}.partial")))
}

/// 玩家檔案裡本產品 mod 的套件名：檔名去 `.scs`（`yestplay|WestPlay`
/// 的前半；該條目源自 1.2 版，只有 ETS2 有）。
fn own_package() -> &'static str {
    game_mod::file_name(Kind::Ets2).trim_end_matches(".scs")
}

/// 啟用清單的條目是否本產品的 mod。
pub fn is_yestplay(entry: &str) -> bool {
    entry.split('|').next() == Some(own_package())
}

/// 自玩家檔案摘走條目的結果。
#[derive(Debug, Default, PartialEq)]
pub struct ProfilesReport {
    /// 原本列了、現已摘走的玩家檔案數。
    pub changed: usize,
    /// 摘不走的，連同原因。
    pub failed: Vec<(PathBuf, String)>,
}

/// 收集要處理的玩家檔案目錄：遊戲 Documents 的，加上這台 PC 上每個
/// Steam 帳戶的雲端目錄（`steam_users` 見 `places::steam_users`），
/// 不限目前登入那個。集合去重並排序，Documents 的只算一次。
fn profile_dirs(kind: Kind, game_documents: &Path, steam_users: &[PathBuf]) -> std::collections::BTreeSet<PathBuf> {
    let mut dirs = std::collections::BTreeSet::new();
    for user in std::iter::once(None).chain(steam_users.iter().map(|user| Some(user.as_path()))) {
        dirs.extend(profiles::find(kind, game_documents, user, None).into_iter().map(|profile| profile.dir));
    }
    dirs
}

/// 把本產品 mod 自遊戲 `kind` 的每個玩家檔案啟用清單摘走，涵蓋
/// Documents 與每個 Steam 帳戶的雲端目錄，不留任何玩家檔案追索
/// 已刪除的 mod。
pub fn remove_from_profiles(kind: Kind, game_documents: &Path, steam_users: &[PathBuf]) -> ProfilesReport {
    let mut report = ProfilesReport::default();
    for dir in profile_dirs(kind, game_documents, steam_users) {
        let file = dir.join("profile.sii");
        match remove_from_profile(&file) {
            Ok(true) => report.changed += 1,
            Ok(false) => {}
            Err(error) => report.failed.push((file, error)),
        }
    }
    report
}

/// 把新內容寫到玩家檔案旁的暫存檔，再移覆原檔；移覆失敗清走暫存檔。
fn write_over(file: &Path, contents: &[u8]) -> Result<(), String> {
    let partial = file.with_extension("sii.yestplay-partial");
    std::fs::write(&partial, contents).map_err(|e| e.to_string())?;
    if let Err(error) = std::fs::rename(&partial, file) {
        let _ = std::fs::remove_file(&partial);
        return Err(error.to_string());
    }
    Ok(())
}

/// 自單個玩家檔案摘走本產品條目；原本有列才回 `true`。
pub fn remove_from_profile(file: &Path) -> Result<bool, String> {
    let data = std::fs::read(file).map_err(|e| e.to_string())?;
    let Some(changed) = save::without_mods(&data, is_yestplay).map_err(|e| e.to_string())? else {
        return Ok(false);
    };
    verify_only_entry_removed(&data, &changed)?;
    write_over(file, &changed)?;
    Ok(true)
}

/// 驗證摘走條目後的檔案與原檔只差啟用清單，且清單只少了本產品條目。
fn verify_only_entry_removed(before: &[u8], after: &[u8]) -> Result<(), String> {
    let before = save::read(before).map_err(|e| e.to_string())?;
    let after = save::read(after).map_err(|e| e.to_string())?;
    let expected: Vec<String> = save::active_mods(&before).into_iter().filter(|entry| !is_yestplay(entry)).collect();
    let same = save::active_mods(&after) == expected && comparable_units(&before) == comparable_units(&after);
    if same {
        Ok(())
    } else {
        Err("the profile wouldn't read back the same: left as it was".into())
    }
}

/// 一個 unit 拿來比對的形態：類別、名稱、屬性。
type ComparableUnit<'a> = (&'a str, &'a str, Vec<&'a (String, String)>);

/// 屬性是否啟用清單的一部分（條目本身，或文字版玩家檔案的計數）。
fn is_active_mods_attribute(key: &str, value: &str) -> bool {
    key == "active_mods" && (value.contains('|') || value.parse::<u32>().is_ok())
}

/// 每個 unit 的類別、名稱與屬性，撇除啟用清單相關屬性後拿來比對。
fn comparable_units(units: &[Unit]) -> Vec<ComparableUnit<'_>> {
    units
        .iter()
        .map(|unit| {
            let kept =
                unit.attributes.iter().filter(|(key, value)| !is_active_mods_attribute(key, value)).collect();
            (unit.class.as_str(), unit.name.as_str(), kept)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yestplay-uninstall-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn knows_yestplay_by_its_package() {
        assert!(is_yestplay("yestplay|WestPlay"));
        assert!(!is_yestplay("yestplay_extras|Something"));
        assert!(!is_yestplay("promods|ProMods"));
    }

    /// 列了本產品的文字版玩家檔案失去該條目、其餘不動；沒列的完全不碰，
    /// 連寫都不寫。
    #[test]
    fn takes_yestplay_out_of_a_profile() {
        let dir = folder("profile");
        let file = dir.join("profile.sii");
        std::fs::write(
            &file,
            "SiiNunit\n{\nuser_profile : _nameless.1 {\n profile_name: Western\n active_mods: 2\n \
             active_mods[0]: \"yestplay|WestPlay\"\n active_mods[1]: \"promods|ProMods\"\n}\n}\n",
        )
        .unwrap();
        assert_eq!(remove_from_profile(&file), Ok(true));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains(" active_mods: 1\n active_mods[0]: \"promods|ProMods\"\n"));
        assert!(text.contains("profile_name: Western"));
        let written = std::fs::metadata(&file).unwrap().modified().unwrap();
        assert_eq!(remove_from_profile(&file), Ok(false));
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), written);
        assert!(!dir.join("profile.sii.yestplay-partial").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removes_the_mod_and_only_it() {
        let docs = folder("mod");
        let mods = docs.join("mod");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join(game_mod::file_name(Kind::Ets2)), b"mod").unwrap();
        std::fs::write(mods.join("promods.scs"), b"theirs").unwrap();
        remove_mod(&docs).unwrap();
        remove_mod(&docs).unwrap();
        assert!(!mods.join(game_mod::file_name(Kind::Ets2)).exists());
        assert!(mods.join("promods.scs").exists());
        // 自家資料夾，連寫到一半的殘檔。
        let ours = docs.join("YestPlay");
        std::fs::create_dir_all(&ours).unwrap();
        std::fs::write(ours.join(game_mod::file_name(Kind::Ets2)), b"mod").unwrap();
        std::fs::write(ours.join(format!("{}.partial", game_mod::file_name(Kind::Ets2))), b"half").unwrap();
        std::fs::write(ours.join("settings.json"), b"{}").unwrap();
        std::fs::write(ours.join(game_mod::file_name(Kind::Ats)), b"ats mod").unwrap();
        remove_mod_from(&ours, Kind::Ets2).unwrap();
        assert!(!ours.join(game_mod::file_name(Kind::Ets2)).exists());
        assert!(!ours.join(format!("{}.partial", game_mod::file_name(Kind::Ets2))).exists());
        assert!(ours.join("settings.json").exists());
        // 另一款遊戲的 mod 留下，待自該遊戲移除時才刪。
        assert!(ours.join(game_mod::file_name(Kind::Ats)).exists());
        remove_mod_from(&ours, Kind::Ats).unwrap();
        assert!(!ours.join(game_mod::file_name(Kind::Ats)).exists());
        let _ = std::fs::remove_dir_all(&docs);
    }

    #[test]
    fn entry_matching_is_exact_and_missing_profile_errors() {
        // 只有套件名、沒有分隔符，仍認得。
        assert!(is_yestplay("yestplay"));
        assert!(!is_yestplay(""));
        assert!(!is_yestplay("WestPlay|WestPlay"));
        assert!(!is_yestplay("|yestplay"));
        // 檔案不存在是錯誤，不是「沒列」。
        let missing = std::env::temp_dir().join(format!("yestplay-uninstall-missing-{}.sii", std::process::id()));
        let _ = std::fs::remove_file(&missing);
        assert!(remove_from_profile(&missing).is_err());
        // 資料夾不存在時刪 mod 不算錯。
        assert!(remove_mod_from(&missing, Kind::Ets2).is_ok());
    }
}
