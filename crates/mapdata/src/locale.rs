//! 遊戲設定語言的文字：`/locale/<language>/local.sii` 與其擴充檔
//! （`locale.scs` 內、以及 DLC 與 MOD 加的），`localization_db` unit
//! 以 key/val 成對存放。定義檔以 `@@key@@` 引用這些字串
//! （例如城市的 `city_name_localized: "@@varna@@"`）。

use std::collections::HashMap;

use crate::files::{FileError, GameFiles};
use crate::sii;

/// 一種語言的全部字串，key 對文字。
#[derive(Debug, Default)]
pub struct Strings {
    by_key: HashMap<String, String>,
}

impl Strings {
    /// 讀 `language`（例如 `tr_tr`、`en_us`）的字串；遊戲沒有這種語言時回空集合。
    /// 後讀的檔案（覆蓋檔、DLC、MOD）同 key 覆蓋先讀的。
    pub fn load(files: &GameFiles, language: &str) -> Result<Self, FileError> {
        let mut by_key = HashMap::new();
        for unit in sii::read_family(files, &format!("/locale/{language}"), "local")? {
            for (key, value) in unit.all("key").zip(unit.all("val")) {
                by_key.insert(key.to_owned(), value.to_owned());
            }
        }
        Ok(Self { by_key })
    }

    pub fn len(&self) -> usize {
        self.by_key.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    /// 文字 as 顯示：`@@key@@` 引用查表，查不到回 `None`
    /// （呼叫方據此退回未本地化名稱）；其餘文字照原文回傳。
    pub fn resolve<'a>(&'a self, text: &'a str) -> Option<&'a str> {
        let referenced = text.strip_prefix("@@").and_then(|rest| rest.strip_suffix("@@"));
        match referenced {
            Some(key) => self.by_key.get(key).map(String::as_str),
            None => Some(text),
        }
    }
}

impl FromIterator<(String, String)> for Strings {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(pairs: I) -> Self {
        Self { by_key: pairs.into_iter().collect() }
    }
}

/// 遊戲設定的語言，由玩家文件夾的 `config.cfg` 讀：
/// `uset g_lang_init "tr_tr"` 那一行。沒有或為空回 `None`。
pub fn game_language(config: &str) -> Option<String> {
    for line in config.lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("uset") || words.next() != Some("g_lang_init") {
            continue;
        }
        // 這一行沒給值或給空值不算數，繼續找下一行同名設定。
        if let Some(value) = words.next() {
            let language = value.trim_matches('"');
            if !language.is_empty() {
                return Some(language.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Mount;
    use crate::test_dir::TempDir;

    #[test]
    fn looks_names_up_in_the_language_and_its_extensions() {
        let dir = TempDir::new();
        let locale = dir.path.join("locale/tr_tr");
        std::fs::create_dir_all(&locale).unwrap();
        std::fs::write(
            locale.join("local.sii"),
            "\u{feff}SiiNunit\n{\nlocalization_db : .localization\n{\n@include \"localization.sui\"\n}\n}\n",
        )
        .unwrap();
        std::fs::write(
            locale.join("localization.sui"),
            "\tkey[]: \"athens\"\n\tval[]: \"Atina\"\n\tkey[]: \"wien\"\n\tval[]: \"Wien\"\n",
        )
        .unwrap();
        std::fs::write(
            locale.join("local.override.sii"),
            "SiiNunit\n{\nlocalization_db : .localization\n{\n\tkey[]: \"wien\"\n\tval[]: \"Viyana\"\n}\n}\n",
        )
        .unwrap();
        let files = GameFiles::new(vec![Mount::Folder(dir.path.clone())]);

        let strings = Strings::load(&files, "tr_tr").unwrap();
        assert_eq!(strings.resolve("@@athens@@"), Some("Atina"));
        assert_eq!(strings.resolve("@@wien@@"), Some("Viyana"));
        assert_eq!(strings.resolve("@@calais@@"), None);
        assert_eq!(strings.resolve("Calais"), Some("Calais"));
        assert!(Strings::load(&files, "xx_xx").unwrap().is_empty());
    }

    #[test]
    fn reads_the_language_from_the_config() {
        let config = "uset g_fps_limit \"60\"\nuset g_lang_init \"tr_tr\"\nuset g_other \"1\"\n";
        assert_eq!(game_language(config), Some("tr_tr".to_owned()));
        assert_eq!(game_language("uset g_lang_init \"\"\n"), None);
        assert_eq!(game_language(""), None);
    }

    #[test]
    fn resolve_keeps_its_three_states() {
        // 差分補強：引用查不到是 None、非引用照原文、半截引用照原文。
        let strings: Strings = [("wien".to_owned(), "Wien".to_owned())].into_iter().collect();
        assert_eq!(strings.len(), 1);
        assert_eq!(strings.resolve("@@wien@@"), Some("Wien"));
        assert_eq!(strings.resolve("@@nowhere@@"), None);
        assert_eq!(strings.resolve("@@wien"), Some("@@wien"));
        assert_eq!(strings.resolve("wien@@"), Some("wien@@"));
        assert_eq!(game_language("uset g_lang_init\n"), None);
    }
}
