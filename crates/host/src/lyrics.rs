//! 歌曲歌詞，依 Apple Music 與 Spotify 的回應格式（apple_music.js、spotify.js），
//! 供應用程式在「現正播放」中顯示：逐行歌詞、每行演唱時刻（同步或不同步）、
//! 歌詞來源（Spotify 的供應者、Apple Music 的詞曲作者），以及 Spotify 提供的配色。
//! 只有這些欄位會往下傳，且先經檢查：行數與每行長度合理、
//! 時刻確實是時刻、顏色符合單一格式。

/// 一行歌詞：演唱時刻（秒；`end` 為 0 表示持續到下一行）、文字，
/// 以及是否為新段落的開頭。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Line {
    #[serde(default)]
    pub start: f64,
    #[serde(default)]
    pub end: f64,
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stanza: bool,
}

/// Spotify 為歌詞提供的配色：背景、未唱文字、已唱文字（`#rrggbb`）。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Colors {
    pub background: String,
    pub text: String,
    pub highlight: String,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Lyrics {
    /// 每行是否附演唱時刻（否則只有文字，依序排列）。
    #[serde(default)]
    pub synced: bool,
    #[serde(default)]
    pub lines: Vec<Line>,
    /// 歌詞來源（例如 "Musixmatch"）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    /// 詞曲作者（Apple Music 會提供）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<Colors>,
    /// 是否由右至左書寫（阿拉伯文、希伯來文）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rtl: bool,
}

/// 一首歌在此容許的最多歌詞行數（長歌也不過數百行）。
const 最多行數: usize = 600;
/// 每行文字的最多字元數。
const 最多文字: usize = 300;
/// 來源名稱與作者姓名的長度上限。
const 最多來源: usize = 60;
const 最多作者: usize = 20;
const 最多作者名: usize = 100;
/// 合理時刻的上限（秒）。
const 最晚時刻: f64 = 36_000.0;

/// 是否為 `#rrggbb` 形狀的顏色字串。
fn 是顏色(顏色: &str) -> bool {
    顏色.len() == 7 && 顏色.starts_with('#') && 顏色[1..].bytes().all(|位元組| 位元組.is_ascii_hexdigit())
}

/// 把文字截到最多指定字元數（以字元計，非位元組）。
fn 截斷(文字: &str, 上限: usize) -> String {
    文字.chars().take(上限).collect()
}

/// 時刻是否合理：有限，且落在 0 至上限之間（含兩端）。
fn 是合理時刻(時刻: f64) -> bool {
    時刻.is_finite() && (0.0..=最晚時刻).contains(&時刻)
}

impl Lyrics {
    /// 只保留合理內容：行數與長度受限；時刻不合理時改為不同步並清零時刻；
    /// 配色必須符合單一格式，否則整組丟棄。
    pub fn checked(mut self) -> Self {
        self.lines.truncate(最多行數);
        for 行 in &mut self.lines {
            行.text = 截斷(&行.text, 最多文字);
        }
        if !self.lines.iter().all(|行| 是合理時刻(行.start) && 是合理時刻(行.end)) {
            self.synced = false;
            for 行 in &mut self.lines {
                行.start = 0.0;
                行.end = 0.0;
            }
        }
        self.provider = 截斷(&self.provider, 最多來源);
        self.writers.truncate(最多作者);
        self.writers = self.writers.iter().map(|作者| 截斷(作者, 最多作者名)).collect();
        self.colors = self
            .colors
            .filter(|配色| 是顏色(&配色.background) && 是顏色(&配色.text) && 是顏色(&配色.highlight));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 只保留合理內容() {
        let 歌詞: Lyrics = serde_json::from_str(
            r##"{"synced":true,"lines":[{"start":22.87,"end":0,"text":"one","stanza":true},{"start":25.1,"text":"two"}],
            "provider":"Musixmatch","colors":{"background":"#10c2a0","text":"#000000","highlight":"#ffffff"},"extra":"x"}"##,
        )
        .unwrap();
        let 已檢查 = 歌詞.clone().checked();
        assert_eq!(已檢查, 歌詞);
        assert!(!serde_json::to_string(&已檢查).unwrap().contains("extra"));
        // 顏色形狀不符時整組丟棄；時刻不合理時改為不同步。
        let 異常: Lyrics = serde_json::from_str(
            r##"{"synced":true,"lines":[{"start":-1,"text":"x"}],"colors":{"background":"red","text":"#000000","highlight":"#ffffff"}}"##,
        )
        .unwrap();
        let 異常 = 異常.checked();
        assert!(!異常.synced && 異常.lines[0].start == 0.0 && 異常.colors.is_none());
        // 行數與每行長度受限。
        let 長歌 = Lyrics {
            lines: vec![Line { start: 0.0, end: 0.0, text: "a".repeat(1000), stanza: false }; 900],
            ..Default::default()
        }
        .checked();
        assert_eq!(長歌.lines.len(), 最多行數);
        assert_eq!(長歌.lines[0].text.chars().count(), 最多文字);
    }

    #[test]
    fn 時刻邊界與作者截斷() {
        let 邊界 = Lyrics {
            synced: true,
            lines: vec![Line { start: 36_000.0, end: 36_000.0, text: "x".into(), stanza: false }],
            writers: vec!["w".repeat(150); 30],
            ..Default::default()
        }
        .checked();
        assert!(邊界.synced);
        assert_eq!(邊界.writers.len(), 最多作者);
        assert_eq!(邊界.writers[0].chars().count(), 最多作者名);
    }
}
