//! 設定儲存層：駕駛室與伴隨視窗共用同一份設定，host 即時套用。
//!
//! 設定以帶版本號的 JSON 存於設定資料夾的 `settings.json`。讀取採寬容策略，
//! 未知欄位忽略、單一欄位不合格式時退回該欄位預設，整檔無法解析時改名
//! `settings.json.bad` 隔離，確保程式永遠能啟動；舊版本檔案先經遷移再讀取。

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use yestplay_shared::{KEYBIND_COUNT, Keybind, keybind_value};

/// 可用處理器執行緒數；查詢失敗時保守地當作單執行緒。
fn processor_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |count| count.get())
}

/// 八執行緒或以下視為低配，影響地圖與畫面幀率的起始預設。
fn few_threads() -> bool {
    processor_threads() <= 8
}

/// 設定檔格式版本；欄位意義或形狀改變時遞增並補遷移步驟，新增欄位不需遞增。
pub const SETTINGS_VERSION: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
/// 全部設定的根結構；欄位順序即序列化順序。
pub struct Settings {
    #[serde(deserialize_with = "tolerant_field")]
    pub interaction: InteractionSettings,
    #[serde(deserialize_with = "tolerant_field")]
    pub keybinds: Keybinds,
    #[serde(deserialize_with = "tolerant_field")]
    pub screen: ScreenSettings,
    #[serde(deserialize_with = "tolerant_field")]
    pub look: LookSettings,
    #[serde(deserialize_with = "tolerant_field")]
    pub graphics: GraphicsSettings,
    #[serde(deserialize_with = "tolerant_field")]
    pub sound: SoundSettings,
    #[serde(deserialize_with = "tolerant_field")]
    pub map: MapSettings,
    #[serde(deserialize_with = "tolerant_field")]
    pub language: Option<LanguageCode>,
    #[serde(deserialize_with = "tolerant_field")]
    pub apps: AppShowSettings,
    #[serde(deserialize_with = "tolerant_field")]
    pub input_method: InputMethod,
}

/// 玩家在 companion 預先選定的打字輸入法；進遊戲選定文字欄位時
/// 外掛程式切換到該 Windows 輸入法（見橋上的 `ime_choice`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputMethod {
    /// 跟隨 Windows 目前輸入法。
    #[default]
    System,
    Pinyin,
    Cangjie,
    Quick,
    Zhuyin,
    Cantonese,
    English,
}

impl InputMethod {
    /// 橋上攜帶的代碼（`yestplay_shared::InputMethodChoice`）。
    pub fn bridge_code(self) -> u32 {
        use yestplay_shared::InputMethodChoice as Choice;
        (match self {
            Self::System => Choice::System,
            Self::Pinyin => Choice::Pinyin,
            Self::Cangjie => Choice::Cangjie,
            Self::Quick => Choice::Quick,
            Self::Zhuyin => Choice::Zhuyin,
            Self::Cantonese => Choice::Cantonese,
            Self::English => Choice::English,
        }) as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
/// 主畫面重疊音樂／影片應用的顯示開關；地圖、冷藏與設定永遠顯示。
pub struct AppShowSettings {
    pub music: bool,
    pub spotify: bool,
    pub youtube: bool,
    pub youtube_music: bool,
}

impl Default for AppShowSettings {
    fn default() -> Self {
        Self { music: true, spotify: true, youtube: true, youtube_music: true }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
/// 遊戲語言代碼，形如 `tr_tr`：兩小寫字母、底線、兩小寫字母。
pub struct LanguageCode(String);

impl LanguageCode {
    pub fn new(code: &str) -> Option<Self> {
        let bytes = code.as_bytes();
        if bytes.len() != 5 || bytes[2] != b'_' {
            return None;
        }
        let pair_is_lower = |part: &[u8]| part.iter().all(u8::is_ascii_lowercase);
        (pair_is_lower(&bytes[..2]) && pair_is_lower(&bytes[3..])).then(|| Self(code.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for LanguageCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        Self::new(&code).ok_or_else(|| serde::de::Error::custom(format!("not a language: {code}")))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
/// 駕駛室地圖設定：建築、道路、地圖準備速度與效能檔位。
pub struct MapSettings {
    pub buildings: bool,
    pub roads: bool,
    pub fast: bool,
    #[serde(deserialize_with = "tolerant_field")]
    pub perf_mode: PerfMode,
}

impl Default for MapSettings {
    fn default() -> Self {
        let low_spec = few_threads();
        let perf_mode = if low_spec { PerfMode::Low } else { PerfMode::Balanced };
        Self { buildings: !low_spec, roads: true, fast: false, perf_mode }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
/// 地圖效能檔位：低配、平衡、高配。
pub enum PerfMode {
    Low,
    #[default]
    Balanced,
    High,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
/// 播放音色與揚聲器選擇；自訂曲線在未啟用時仍保留。
pub struct SoundSettings {
    #[serde(deserialize_with = "tolerant_field")]
    pub equalizer: crate::speakers::Equalizer,
    #[serde(deserialize_with = "tolerant_field")]
    pub custom: bool,
    #[serde(deserialize_with = "tolerant_field")]
    pub coach: CoachSpeakers,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
/// 客車揚聲器選擇：駕駛座周邊或乘客區上方單元。
pub enum CoachSpeakers {
    #[default]
    Driver,
    Passengers,
}

impl SoundSettings {
    pub fn playing(&self) -> crate::speakers::Equalizer {
        match self.custom {
            true => self.equalizer.clamped(),
            false => crate::speakers::Equalizer::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
/// 繪製駕駛室畫面的 GPU 選擇；未指定時由程式自行挑選。
pub struct GraphicsSettings {
    #[serde(deserialize_with = "tolerant_field")]
    pub gpu: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
/// 畫面外觀：桌布、圖示集與圖示明暗風格。
pub struct LookSettings {
    #[serde(deserialize_with = "tolerant_field")]
    pub wallpaper: Option<String>,
    #[serde(deserialize_with = "tolerant_field")]
    pub icon_set: Option<String>,
    #[serde(deserialize_with = "tolerant_field")]
    pub icon_style: IconStyle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
/// 圖示明暗風格：跟隨畫面、固定淺色或固定深色。
pub enum IconStyle {
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
/// 與車機畫面互動的方式：互動鍵、按壓模式與游標靈敏度。
pub struct InteractionSettings {
    #[serde(deserialize_with = "tolerant_field")]
    pub key: KeyCode,
    #[serde(deserialize_with = "tolerant_field")]
    pub mode: InteractionMode,
    #[serde(deserialize_with = "tolerant_field")]
    pub sensitivity: Sensitivity,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
/// 互動鍵用法：按住使用，或按一次開始、再按一次結束。
pub enum InteractionMode {
    #[default]
    Hold,
    Toggle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(into = "u32")]
/// 鍵盤鍵或滑鼠按鈕，以 Windows 虛擬鍵碼表示。
pub struct KeyCode(u32);

impl KeyCode {
    pub const LEFT_ALT: Self = Self(0xa4);

    pub fn new(code: u32) -> Option<Self> {
        (1..=0xfe).contains(&code).then_some(Self(code))
    }

    pub fn virtual_key(self) -> u32 {
        self.0
    }

    pub fn name(code: u32) -> Option<String> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyNameTextW, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW};
        unsafe {
            let scan_code = MapVirtualKeyW(code, MAPVK_VK_TO_VSC_EX);
            if scan_code == 0 {
                return None;
            }
            let extended_flag = i32::from(scan_code & 0xff00 == 0xe000);
            let name_query = ((scan_code & 0xff) as i32) << 16 | extended_flag << 24;
            let mut utf16_name = [0u16; 64];
            let name_len =
                usize::try_from(GetKeyNameTextW(name_query, &mut utf16_name)).ok().filter(|&n| n > 0)?;
            Some(String::from_utf16_lossy(&utf16_name[..name_len]))
        }
    }

    fn legacy_named(name: &str) -> Option<Self> {
        Some(Self(match name {
            "leftAlt" => 0xa4,
            "rightCtrl" => 0xa3,
            "mouseBack" => 0x05,
            "mouseForward" => 0x06,
            _ => return None,
        }))
    }
}

impl Default for KeyCode {
    fn default() -> Self {
        Self::LEFT_ALT
    }
}

impl From<KeyCode> for u32 {
    fn from(key: KeyCode) -> Self {
        key.0
    }
}

impl<'de> Deserialize<'de> for KeyCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let key = match &value {
            serde_json::Value::Number(code) => code.as_u64().and_then(|code| Self::new(u32::try_from(code).ok()?)),
            serde_json::Value::String(name) => Self::legacy_named(name),
            _ => None,
        };
        key.ok_or_else(|| serde::de::Error::custom(format!("not a key: {value}")))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
/// 遊戲中可用的快捷鍵綁定。
pub struct Keybinds {
    pub volume_up: Binding,
    pub volume_down: Binding,
    pub play_pause: Binding,
    pub brightness_down: Binding,
    pub brightness_up: Binding,
}

impl<'de> Deserialize<'de> for Keybinds {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let file = serde_json::Value::deserialize(deserializer)?;
        let defaults = Self::default();
        Ok(Self {
            volume_up: binding_or_default(&file, "volumeUp", defaults.volume_up),
            volume_down: binding_or_default(&file, "volumeDown", defaults.volume_down),
            play_pause: binding_or_default(&file, "playPause", defaults.play_pause),
            brightness_down: binding_or_default(&file, "brightnessDown", defaults.brightness_down),
            brightness_up: binding_or_default(&file, "brightnessUp", defaults.brightness_up),
        })
    }
}

/// 單一綁定獨立讀取：缺失或格式不合時，只退回該綁定自己的預設。
fn binding_or_default(file: &serde_json::Value, key: &str, fallback: Binding) -> Binding {
    file.get(key).and_then(|value| Binding::deserialize(value).ok()).unwrap_or(fallback)
}

impl Default for Keybinds {
    fn default() -> Self {
        let with_key = |code| Binding { key: KeyCode(code), with_interaction_key: true };
        Self {
            volume_down: with_key(0x31),
            play_pause: with_key(0x32),
            volume_up: with_key(0x33),
            brightness_down: with_key(0x34),
            brightness_up: with_key(0x35),
        }
    }
}

impl Keybinds {
    pub fn bridge_values(&self) -> [u32; KEYBIND_COUNT] {
        let ordered = Keybind::ALL.map(|keybind| {
            let binding = self.binding_for(keybind);
            keybind_value(binding.key.virtual_key(), binding.with_interaction_key)
        });
        // 後出現的重複值清零，先出現者保留，避免一次按鍵觸發兩件事。
        let mut result = [0; KEYBIND_COUNT];
        for (index, value) in ordered.into_iter().enumerate() {
            if !ordered[..index].contains(&value) {
                result[index] = value;
            }
        }
        result
    }

    fn binding_for(&self, keybind: Keybind) -> Binding {
        match keybind {
            Keybind::VolumeUp => self.volume_up,
            Keybind::VolumeDown => self.volume_down,
            Keybind::PlayPause => self.play_pause,
            Keybind::BrightnessDown => self.brightness_down,
            Keybind::BrightnessUp => self.brightness_up,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
/// 單一快捷鍵：按鍵本身，以及是否需同時按住互動鍵。
pub struct Binding {
    pub key: KeyCode,
    pub with_interaction_key: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
/// 車機畫面呈現：原廠資訊條與畫面幀率。
pub struct ScreenSettings {
    #[serde(deserialize_with = "tolerant_field")]
    pub truck_strip: TruckStrip,
    #[serde(deserialize_with = "tolerant_field")]
    pub frame_rate: FrameRate,
}

impl Default for ScreenSettings {
    fn default() -> Self {
        let frame_rate = if few_threads() { FrameRate::Fps30 } else { FrameRate::Fps60 };
        Self { truck_strip: TruckStrip::default(), frame_rate }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
/// 駕駛室畫面發布幀率，只提供 30 與 60 兩檔。
pub enum FrameRate {
    Fps30,
    #[default]
    Fps60,
}

impl FrameRate {
    pub fn fps(self) -> u32 {
        match self {
            Self::Fps30 => 30,
            Self::Fps60 => 60,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
/// 貨車原廠資訊條：保留或由車機佔滿畫面。
pub enum TruckStrip {
    #[default]
    Auto,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "f32", into = "f32")]
/// 游標速度倍率，永遠夾在 `MIN` 與 `MAX` 之間。
pub struct Sensitivity(f32);

impl Sensitivity {
    pub const MIN: f32 = 0.5;
    pub const MAX: f32 = 3.0;

    pub fn new(value: f32) -> Self {
        match value.is_finite() {
            true => Self(value.clamp(Self::MIN, Self::MAX)),
            false => Self::default(),
        }
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

impl From<f32> for Sensitivity {
    fn from(value: f32) -> Self {
        Self::new(value)
    }
}

impl From<Sensitivity> for f32 {
    fn from(sensitivity: Sensitivity) -> Self {
        sensitivity.0
    }
}

impl Default for Sensitivity {
    fn default() -> Self {
        Self(1.0)
    }
}

/// 寬容讀取單一欄位：格式不合時退回預設，不拖垮整份檔案。
fn tolerant_field<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(deserializer: D) -> Result<T, D::Error> {
    let stored = serde_json::Value::deserialize(deserializer)?;
    Ok(T::deserialize(stored).unwrap_or_default())
}

#[derive(Serialize)]
/// 落盤形狀：版本號加上攤平的設定欄位。
struct StoredEnvelope<'a> {
    version: u32,
    #[serde(flatten)]
    settings: &'a Settings,
}

/// 把舊版本設定檔內容升級到目前格式。
fn upgrade_stored(mut file: serde_json::Value, version: u32) -> serde_json::Value {
    if version >= 2 {
        return file;
    }
    // 版本 2 起互動鍵改存虛擬鍵碼；舊檔的四個名稱在此換算。
    if let Some(key) = file.pointer_mut("/interaction/key")
        && let Some(legacy) = key.as_str().and_then(KeyCode::legacy_named)
    {
        *key = serde_json::Value::from(legacy.virtual_key());
    }
    file
}

/// 解析設定檔 JSON 文字。
pub fn parse(json: &str) -> Result<Settings, serde_json::Error> {
    let file: serde_json::Value = serde_json::from_str(json)?;
    let version = stored_version(&file);
    serde_json::from_value(upgrade_stored(file, version))
}

/// 檔案宣告的格式版本；缺失或非數字時當作最舊版本處理。
fn stored_version(file: &serde_json::Value) -> u32 {
    file.get("version").and_then(serde_json::Value::as_u64).unwrap_or(0) as u32
}

/// 把設定序列化為落盤 JSON 文字。
pub fn to_json(settings: &Settings) -> String {
    let content = StoredEnvelope { version: SETTINGS_VERSION, settings };
    serde_json::to_string_pretty(&content).expect("settings always serialize")
}

/// 磁碟上的設定檔位置。
pub struct SettingsFile {
    location: PathBuf,
}

impl SettingsFile {
    pub fn in_dir(dir: &Path) -> Self {
        Self { location: dir.join("settings.json") }
    }

    pub fn load(&self) -> Settings {
        let json = match std::fs::read_to_string(&self.location) {
            Ok(json) => json,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Settings::default(),
            Err(e) => {
                log!("cannot read {}: {e}", self.location.display());
                return Settings::default();
            }
        };
        parse(&json).unwrap_or_else(|e| {
            let aside = self.quarantine_path();
            log!("{} is not valid ({e}); moved to {}", self.location.display(), aside.display());
            let _ = std::fs::rename(&self.location, aside);
            Settings::default()
        })
    }

    fn quarantine_path(&self) -> PathBuf {
        self.location.with_extension("json.bad")
    }

    fn partial_path(&self) -> PathBuf {
        self.location.with_extension("json.partial")
    }

    pub fn save(&self, settings: &Settings) -> io::Result<()> {
        if let Some(dir) = self.location.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let partial = self.partial_path();
        std::fs::write(&partial, to_json(settings))?;
        std::fs::rename(partial, &self.location)
    }
}

#[derive(Default)]
/// 跨執行緒共享的目前設定，附變更計數供 host 偵測。
pub struct SharedSettings {
    snapshot: RwLock<Settings>,
    revision: AtomicU64,
}

impl SharedSettings {
    pub fn new(settings: Settings) -> Self {
        Self { snapshot: RwLock::new(settings), revision: AtomicU64::new(1) }
    }

    pub fn get(&self) -> Settings {
        self.read_guard().clone()
    }

    pub fn set(&self, settings: Settings) {
        *self.write_guard() = settings;
        self.revision.fetch_add(1, Ordering::AcqRel);
    }

    // 鎖中毒只代表先前有執行緒在持鎖時 panic；設定本身仍可安全讀寫。
    fn read_guard(&self) -> RwLockReadGuard<'_, Settings> {
        self.snapshot.read().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write_guard(&self) -> RwLockWriteGuard<'_, Settings> {
        self.snapshot.write().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn generation(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_windows_names_and_mouse_buttons_none() {
        assert!(KeyCode::name(0x31).is_some_and(|name| !name.is_empty()));
        assert!(KeyCode::name(0xa3).is_some());
        assert_eq!(KeyCode::name(0x05), None);
    }

    #[test]
    fn round_trips_through_the_file_format() {
        let settings = Settings {
            interaction: InteractionSettings {
                key: KeyCode::new(0x05).unwrap(),
                mode: InteractionMode::Toggle,
                sensitivity: Sensitivity::new(1.6),
            },
            keybinds: Keybinds {
                volume_up: Binding { key: KeyCode::new(0x6b).unwrap(), with_interaction_key: false },
                ..Keybinds::default()
            },
            screen: ScreenSettings { truck_strip: TruckStrip::Off, ..ScreenSettings::default() },
            look: LookSettings {
                wallpaper: Some("custom:Dusk".into()),
                icon_set: Some("Retro".into()),
                icon_style: IconStyle::Dark,
            },
            graphics: GraphicsSettings { gpu: Some("10de:2702:00000000:161".into()) },
            sound: SoundSettings {
                equalizer: crate::speakers::Equalizer { bass: -3, mid: 1, treble: 2 },
                custom: true,
                coach: CoachSpeakers::Passengers,
            },
            map: MapSettings { buildings: false, roads: false, fast: true, perf_mode: PerfMode::High },
            language: LanguageCode::new("pt_br"),
            apps: AppShowSettings { music: false, ..AppShowSettings::default() },
            input_method: InputMethod::Cantonese,
        };
        let json = to_json(&settings);
        assert!(json.contains("\"coach\": \"passengers\""), "{json}");
        assert!(json.contains("\"version\": 2"), "{json}");
        assert!(json.contains("\"key\": 5"), "{json}");
        assert!(json.contains("\"mode\": \"toggle\""), "{json}");
        assert!(json.contains("\"truckStrip\": \"off\""), "{json}");
        assert!(json.contains("\"language\": \"pt_br\""), "{json}");
        assert!(json.contains("\"inputMethod\": \"cantonese\""), "{json}");
        assert_eq!(parse(&json).unwrap(), settings);
    }

    #[test]
    fn missing_settings_take_their_defaults() {
        assert_eq!(parse(r#"{"version": 1}"#).unwrap(), Settings::default());
        let partial = parse(r#"{"version": 1, "interaction": {"sensitivity": 2.0}}"#).unwrap();
        assert_eq!(partial.interaction.key, KeyCode::LEFT_ALT);
        assert_eq!(partial.interaction.mode, InteractionMode::Hold);
        assert_eq!(partial.interaction.sensitivity.get(), 2.0);
        assert_eq!(partial.keybinds, Keybinds::default());
        let with_key = |code| Binding { key: KeyCode::new(code).unwrap(), with_interaction_key: true };
        assert_eq!(
            [partial.keybinds.volume_down, partial.keybinds.play_pause, partial.keybinds.volume_up],
            [with_key(0x31), with_key(0x32), with_key(0x33)]
        );
        assert_eq!(
            [partial.keybinds.brightness_down, partial.keybinds.brightness_up],
            [with_key(0x34), with_key(0x35)]
        );
        assert_eq!(partial.screen.truck_strip, TruckStrip::Auto);
        assert_eq!(partial.screen.frame_rate, ScreenSettings::default().frame_rate);
        assert_eq!(FrameRate::Fps30.fps(), 30);
        assert_eq!(partial.graphics.gpu, None);
        assert!(partial.map.buildings && partial.map.roads);
        assert_eq!(partial.language, None);
    }

    #[test]
    fn a_language_is_one_of_the_games_codes_or_the_games_own() {
        assert_eq!(parse(r#"{"language": "de_de"}"#).unwrap().language, LanguageCode::new("de_de"));
        for bad in [r#""de""#, r#""DE_DE""#, r#""de-de""#, r#""de_de&x""#, "7", "null"] {
            let settings = parse(&format!(r#"{{"language": {bad}, "map": {{"roads": false}}}}"#)).unwrap();
            assert_eq!(settings.language, None, "{bad}");
            assert!(!settings.map.roads, "{bad}");
        }
    }

    #[test]
    fn a_bad_value_falls_back_to_its_default_without_losing_the_others() {
        let settings = parse(r#"{"version": 1, "interaction": {"key": "capsLock", "sensitivity": 2.0}}"#).unwrap();
        assert_eq!(settings.interaction.key, KeyCode::LEFT_ALT);
        assert_eq!(settings.interaction.sensitivity.get(), 2.0);
        let settings = parse(r#"{"interaction": {"key": "rightCtrl", "sensitivity": "fast"}}"#).unwrap();
        assert_eq!(settings.interaction.key.virtual_key(), 0xa3);
        assert_eq!(settings.interaction.sensitivity, Sensitivity::default());
        let settings =
            parse(r#"{"screen": {"truckStrip": "sideways", "frameRate": "fps144"}, "interaction": {"key": "rightCtrl"}}"#)
                .unwrap();
        assert_eq!(settings.screen.truck_strip, TruckStrip::Auto);
        assert_eq!(settings.screen.frame_rate, ScreenSettings::default().frame_rate);
        assert_eq!(settings.interaction.key.virtual_key(), 0xa3);
        let settings =
            parse(r#"{"version": 2, "interaction": {"key": 999}, "keybinds": {"volumeUp": {"key": 300}}}"#).unwrap();
        assert_eq!(settings.interaction.key, KeyCode::LEFT_ALT);
        assert_eq!(settings.keybinds.volume_up, Keybinds::default().volume_up);
        let settings = parse(
            r#"{"version": 2, "keybinds": {"volumeDown": {"key": 300}, "playPause": "f9", "volumeUp": {"key": 107, "withInteractionKey": false}}}"#,
        )
        .unwrap();
        let defaults = Keybinds::default();
        assert_eq!(settings.keybinds.volume_down, defaults.volume_down);
        assert_eq!(settings.keybinds.play_pause, defaults.play_pause);
        assert_eq!(
            settings.keybinds.volume_up,
            Binding { key: KeyCode::new(107).unwrap(), with_interaction_key: false }
        );
        assert_eq!(parse(r#"{"version": 2, "keybinds": 4}"#).unwrap().keybinds, defaults);
    }

    #[test]
    fn a_keybind_pressed_as_one_before_it_is_left_unbound() {
        let with_key = |code| keybind_value(code, true);
        let defaults = Keybinds::default();
        assert_eq!(
            defaults.bridge_values(),
            [with_key(0x33), with_key(0x31), with_key(0x32), with_key(0x34), with_key(0x35)]
        );
        let own = Binding { key: KeyCode::new(0x34).unwrap(), with_interaction_key: true };
        let keybinds = Keybinds { volume_up: own, ..defaults };
        assert_eq!(keybinds.bridge_values(), [with_key(0x34), with_key(0x31), with_key(0x32), 0, with_key(0x35)]);
        let alone = Binding { key: KeyCode::new(0x34).unwrap(), with_interaction_key: false };
        let keybinds = Keybinds { volume_up: alone, ..defaults };
        assert_eq!(keybinds.bridge_values()[3], with_key(0x34));
    }

    #[test]
    fn the_first_versions_keys_by_name_become_their_codes() {
        for (name, code) in [("leftAlt", 0xa4), ("rightCtrl", 0xa3), ("mouseBack", 0x05), ("mouseForward", 0x06)] {
            let json = format!(r#"{{"version": 1, "interaction": {{"key": "{name}"}}}}"#);
            assert_eq!(parse(&json).unwrap().interaction.key.virtual_key(), code, "{name}");
        }
        let settings = parse(r#"{"version": 2, "interaction": {"key": 192, "mode": "toggle"}}"#).unwrap();
        assert_eq!(settings.interaction.key.virtual_key(), 192);
        assert_eq!(settings.interaction.mode, InteractionMode::Toggle);
    }

    #[test]
    fn sensitivity_stays_in_range() {
        assert_eq!(Sensitivity::new(10.0).get(), Sensitivity::MAX);
        assert_eq!(Sensitivity::new(0.0).get(), Sensitivity::MIN);
        assert_eq!(Sensitivity::new(f32::NAN), Sensitivity::default());
        let stored = parse(r#"{"interaction": {"sensitivity": 99}}"#).unwrap();
        assert_eq!(stored.interaction.sensitivity.get(), Sensitivity::MAX);
    }

    #[test]
    fn unknown_fields_are_ignored() {
        assert_eq!(parse(r#"{"version": 9, "futureThing": [1, 2]}"#).unwrap(), Settings::default());
    }

    #[test]
    fn an_unreadable_file_is_set_aside() {
        let dir = std::env::temp_dir().join(format!("yestplay-settings-test-{}", std::process::id()));
        let file = SettingsFile::in_dir(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), "{ not json").unwrap();
        assert_eq!(file.load(), Settings::default());
        assert!(dir.join("settings.json.bad").exists());

        let settings = Settings {
            interaction: InteractionSettings {
                key: KeyCode::new(0xa3).unwrap(),
                sensitivity: Sensitivity::new(2.0),
                ..InteractionSettings::default()
            },
            ..Settings::default()
        };
        file.save(&settings).unwrap();
        assert_eq!(file.load(), settings);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shared_settings_count_changes() {
        let shared = SharedSettings::new(Settings::default());
        let before = shared.generation();
        let mut changed = Settings::default();
        changed.interaction.key = KeyCode::new(0x06).unwrap();
        shared.set(changed.clone());
        assert_ne!(shared.generation(), before);
        assert_eq!(shared.get(), changed);
    }

    #[test]
    fn boundary_values_are_checked_exactly() {
        assert!(LanguageCode::new("en_us").is_some());
        assert!(LanguageCode::new("en_US").is_none());
        assert!(LanguageCode::new("enu_s").is_none());
        assert!(KeyCode::new(0).is_none());
        assert!(KeyCode::new(1).is_some());
        assert!(KeyCode::new(0xfe).is_some());
        assert!(KeyCode::new(0xff).is_none());
        assert_eq!(Sensitivity::new(f32::INFINITY), Sensitivity::default());
        assert_eq!(Sensitivity::new(f32::NEG_INFINITY), Sensitivity::default());
        assert_eq!(Sensitivity::new(Sensitivity::MIN).get(), Sensitivity::MIN);
        assert_eq!(Sensitivity::new(Sensitivity::MAX).get(), Sensitivity::MAX);
    }

    #[test]
    fn shared_revision_starts_at_one_and_counts_each_set() {
        let shared = SharedSettings::new(Settings::default());
        assert_eq!(shared.generation(), 1);
        shared.set(Settings::default());
        assert_eq!(shared.generation(), 2);
        let shown = AppShowSettings::default();
        assert!(shown.music && shown.spotify && shown.youtube && shown.youtube_music);
    }
}
