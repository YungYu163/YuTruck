//! SCS Telemetry SDK 1.15 的最小 FFI 宣告。
//!
//! 這裡只宣告外掛程式實際用到的部分；各結構的佈局依照 SDK 標頭檔中
//! `scs_check_size` 的斷言，並在下方以編譯期大小檢查逐一守住。

use std::ffi::{c_char, c_void};

// ---------------------------------------------------------------------------
// 版本號：主版本佔高 16 位，次版本佔低 16 位。
// ---------------------------------------------------------------------------

/// 把主、次版本號併成 SDK 的單一整數表示。
pub const fn make_version(major: u32, minor: u32) -> u32 {
    (major << 16) | minor
}

/// 取出併合版本號中的主版本。
pub const fn major_version(version: u32) -> u32 {
    (version >> 16) & 0xffff
}

/// 取出併合版本號中的次版本。
pub const fn minor_version(version: u32) -> u32 {
    version & 0xffff
}

pub const SCS_TELEMETRY_VERSION_1_00: u32 = make_version(1, 0);
pub const SCS_TELEMETRY_VERSION_1_01: u32 = make_version(1, 1);

// ---------------------------------------------------------------------------
// 結果碼與日誌通道。
// ---------------------------------------------------------------------------

pub type ScsResult = i32;
pub const SCS_RESULT_OK: ScsResult = 0;
pub const SCS_RESULT_UNSUPPORTED: ScsResult = -1;

pub type LogType = i32;
pub const SCS_LOG_TYPE_MESSAGE: LogType = 0;

/// 遊戲提供的日誌回呼。
pub type LogFn = unsafe extern "system" fn(LogType, *const c_char);

// ---------------------------------------------------------------------------
// 初始化參數：遊戲在啟用遙測 API 時交給外掛程式的結構。
// ---------------------------------------------------------------------------

/// `scs_sdk_init_params_v100_t`（x64 上 32 位元組）。
#[repr(C)]
pub struct SdkInitParamsV100 {
    pub game_name: *const c_char,
    pub game_id: *const c_char,
    pub game_version: u32,
    _reserved: u32,
    pub log: Option<LogFn>,
}

/// `scs_telemetry_init_params_v100_t`／`_v101_t`（x64 上 64 位元組）。
/// 四個註冊函數指標由呼叫端按 SDK 簽名轉型後使用。
#[repr(C)]
pub struct TelemetryInitParamsV100 {
    pub common: SdkInitParamsV100,
    pub register_for_event: *const c_void,
    pub unregister_from_event: *const c_void,
    pub register_for_channel: *const c_void,
    pub unregister_from_channel: *const c_void,
}

const _: () = assert!(size_of::<SdkInitParamsV100>() == 32);
const _: () = assert!(size_of::<TelemetryInitParamsV100>() == 64);

// ---------------------------------------------------------------------------
// 事件編號、值型別標籤與回呼簽名。
// ---------------------------------------------------------------------------

/// SDK 用來表示「無索引」的哨兵值。
pub const SCS_U32_NIL: u32 = u32::MAX;

pub const SCS_TELEMETRY_EVENT_FRAME_END: u32 = 2;
pub const SCS_TELEMETRY_EVENT_PAUSED: u32 = 3;
pub const SCS_TELEMETRY_EVENT_STARTED: u32 = 4;
pub const SCS_TELEMETRY_EVENT_CONFIGURATION: u32 = 5;

pub const SCS_VALUE_TYPE_BOOL: u32 = 1;
pub const SCS_VALUE_TYPE_S32: u32 = 2;
pub const SCS_VALUE_TYPE_U32: u32 = 3;
pub const SCS_VALUE_TYPE_FLOAT: u32 = 5;
pub const SCS_VALUE_TYPE_FVECTOR: u32 = 7;
pub const SCS_VALUE_TYPE_FPLACEMENT: u32 = 10;
pub const SCS_VALUE_TYPE_DPLACEMENT: u32 = 11;
pub const SCS_VALUE_TYPE_STRING: u32 = 12;

/// 事件回呼：事件編號、事件資料（可為空指標）與註冊時交回的內容指標。
pub type EventCallback = unsafe extern "system" fn(event: u32, event_info: *const c_void, context: *mut c_void);

/// 通道回呼：通道名稱、索引、目前的值（無值時為空指標）與註冊內容指標。
pub type ChannelCallback =
    unsafe extern "system" fn(name: *const c_char, index: u32, value: *const ScsValue, context: *mut c_void);

// ---------------------------------------------------------------------------
// 帶型別標籤的值：標籤之後是一個 40 位元組的聯集載荷。
// ---------------------------------------------------------------------------

/// `scs_value_dplacement_t`：雙精度位置加上以「圈」為單位的歐拉角姿態。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DPlacement {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub heading: f32,
    pub pitch: f32,
    pub roll: f32,
    _reserved: u32,
}

/// `scs_value_fplacement_t`：單精度位置加上以「圈」為單位的歐拉角姿態。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FPlacement {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub heading: f32,
    pub pitch: f32,
    pub roll: f32,
}

/// `scs_value_t`：型別標籤加 40 位元組聯集，共 48 位元組。
/// 載荷以五個 `u64` 佔位，保證 8 位元組對齊，足夠容納任何一種值型別。
#[repr(C)]
pub struct ScsValue {
    pub value_type: u32,
    _reserved: u32,
    payload: [u64; 5],
}

const _: () = assert!(size_of::<ScsValue>() == 48);

impl ScsValue {
    /// 載荷的起始位址；所有讀取方法都由這裡出發。
    fn payload_ptr(&self) -> *const u8 {
        self.payload.as_ptr() as *const u8
    }

    /// 從載荷開頭讀出一份純資料值。
    ///
    /// # Safety
    /// `T` 必須是呼叫端依通道／屬性型別確認過的實際載荷型別，大小不超過
    /// 40 位元組、對齊不超過 8，且任何位元組合都是有效值。
    unsafe fn read_payload<T: Copy>(&self) -> T {
        // SAFETY: 聯集共 40 位元組、8 位元組對齊（`[u64; 5]`）；呼叫端已確認
        // `T` 放得下且任何位元組合都有效。
        unsafe { (self.payload_ptr() as *const T).read() }
    }

    pub fn bool(&self) -> bool {
        // SAFETY: 聯集的第一個位元組，必然存在。
        unsafe { *self.payload_ptr() != 0 }
    }

    pub fn s32(&self) -> i32 {
        // SAFETY: 見 `read_payload` 的約定；i32 符合其要求。
        unsafe { self.read_payload() }
    }

    pub fn u32(&self) -> u32 {
        // SAFETY: 見 `read_payload` 的約定；u32 符合其要求。
        unsafe { self.read_payload() }
    }

    pub fn u64(&self) -> u64 {
        // SAFETY: 見 `read_payload` 的約定；u64 符合其要求。
        unsafe { self.read_payload() }
    }

    pub fn float(&self) -> f32 {
        // SAFETY: 見 `read_payload` 的約定；f32 符合其要求。
        unsafe { self.read_payload() }
    }

    pub fn dplacement(&self) -> DPlacement {
        // SAFETY: 聯集恰好容納一份 `DPlacement`，任何位元組合都有效。
        unsafe { self.read_payload() }
    }

    pub fn fplacement(&self) -> FPlacement {
        // SAFETY: 見 `read_payload` 的約定；`FPlacement` 符合其要求。
        unsafe { self.read_payload() }
    }

    /// 若此值是向量（`scs_value_fvector_t`），回傳其三個分量。
    pub fn fvector(&self) -> Option<[f32; 3]> {
        // SAFETY: 型別已核對為向量：三個浮點數，落在聯集範圍內。
        (self.value_type == SCS_VALUE_TYPE_FVECTOR).then(|| unsafe { self.read_payload() })
    }

    /// 若此值是字串，回傳其內容副本；只在交付它的回呼期間有效。
    pub fn string(&self) -> Option<String> {
        if self.value_type != SCS_VALUE_TYPE_STRING {
            return None;
        }
        // SAFETY: 型別已核對為字串：聯集內存的是字串指標。
        let text_ptr = unsafe { self.read_payload::<*const c_char>() };
        if text_ptr.is_null() {
            return None;
        }
        // SAFETY: SDK 的字串以 nul 結尾，且在回呼執行期間存活；值只會在
        // 回呼的引數中被借用，正是這段期間。
        Some(unsafe { std::ffi::CStr::from_ptr(text_ptr) }.to_string_lossy().into_owned())
    }
}

// ---------------------------------------------------------------------------
// 配置事件：具名屬性陣列，以空名稱的項目作結尾。
// ---------------------------------------------------------------------------

/// `scs_named_value_t`（x64 上 64 位元組）。
#[repr(C)]
pub struct ScsNamedValue {
    pub name: *const c_char,
    pub index: u32,
    _reserved: u32,
    pub value: ScsValue,
}

const _: () = assert!(size_of::<ScsNamedValue>() == 64);

/// `scs_telemetry_configuration_t`：配置編號與其屬性陣列，
/// 陣列以名稱為空指標的項目終結。
#[repr(C)]
pub struct ConfigurationEvent {
    pub id: *const c_char,
    pub attributes: *const ScsNamedValue,
}

impl ConfigurationEvent {
    /// 逐一走訪屬性，直到終結項目為止。
    ///
    /// # Safety
    /// 只能在交付此配置的回呼執行期間呼叫（SDK 之後會釋放它）。
    pub unsafe fn attributes(&self) -> impl Iterator<Item = &ScsNamedValue> {
        let mut cursor = self.attributes;
        std::iter::from_fn(move || {
            if cursor.is_null() {
                return None;
            }
            // SAFETY: `cursor` 位於屬性陣列之內；陣列以空名稱項目終結，
            // 在往下走之前先檢查這一點（SDK 的約定）。
            let entry = unsafe { &*cursor };
            if entry.name.is_null() {
                return None;
            }
            // SAFETY: 此項目不是終結項目，陣列在其後仍有內容。
            cursor = unsafe { cursor.add(1) };
            Some(entry)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一個載荷首字為 `first_word` 的值，供讀取方法的測試使用。
    fn value_with(value_type: u32, first_word: u64) -> ScsValue {
        ScsValue {
            value_type,
            _reserved: 0,
            payload: [first_word, 0, 0, 0, 0],
        }
    }

    #[test]
    fn version_parts_round_trip() {
        assert_eq!(make_version(1, 0), 0x0001_0000);
        assert_eq!(make_version(1, 1), 0x0001_0001);
        assert_eq!(major_version(SCS_TELEMETRY_VERSION_1_01), 1);
        assert_eq!(minor_version(SCS_TELEMETRY_VERSION_1_01), 1);
        assert_eq!(major_version(make_version(0xffff, 0xffff)), 0xffff);
        assert_eq!(minor_version(make_version(0xffff, 0xffff)), 0xffff);
        assert_eq!(major_version(0), 0);
        assert_eq!(minor_version(0), 0);
    }

    #[test]
    fn sdk_constants_keep_their_values() {
        assert_eq!(SCS_RESULT_OK, 0);
        assert_eq!(SCS_RESULT_UNSUPPORTED, -1);
        assert_eq!(SCS_LOG_TYPE_MESSAGE, 0);
        assert_eq!(SCS_U32_NIL, u32::MAX);
        assert_eq!(SCS_TELEMETRY_EVENT_FRAME_END, 2);
        assert_eq!(SCS_TELEMETRY_EVENT_PAUSED, 3);
        assert_eq!(SCS_TELEMETRY_EVENT_STARTED, 4);
        assert_eq!(SCS_TELEMETRY_EVENT_CONFIGURATION, 5);
        assert_eq!(SCS_VALUE_TYPE_BOOL, 1);
        assert_eq!(SCS_VALUE_TYPE_S32, 2);
        assert_eq!(SCS_VALUE_TYPE_U32, 3);
        assert_eq!(SCS_VALUE_TYPE_FLOAT, 5);
        assert_eq!(SCS_VALUE_TYPE_FVECTOR, 7);
        assert_eq!(SCS_VALUE_TYPE_FPLACEMENT, 10);
        assert_eq!(SCS_VALUE_TYPE_DPLACEMENT, 11);
        assert_eq!(SCS_VALUE_TYPE_STRING, 12);
    }

    #[test]
    fn layout_sizes_match_the_sdk() {
        assert_eq!(size_of::<SdkInitParamsV100>(), 32);
        assert_eq!(size_of::<TelemetryInitParamsV100>(), 64);
        assert_eq!(size_of::<ScsValue>(), 48);
        assert_eq!(size_of::<ScsNamedValue>(), 64);
        assert_eq!(size_of::<DPlacement>(), 40);
        assert_eq!(size_of::<FPlacement>(), 24);
    }

    #[test]
    fn scalar_payloads_read_back() {
        assert!(!value_with(SCS_VALUE_TYPE_BOOL, 0).bool());
        assert!(value_with(SCS_VALUE_TYPE_BOOL, 1).bool());
        assert!(value_with(SCS_VALUE_TYPE_BOOL, 0xff).bool());
        assert_eq!(value_with(SCS_VALUE_TYPE_S32, (-7i32) as u32 as u64).s32(), -7);
        assert_eq!(value_with(SCS_VALUE_TYPE_U32, 0xdead_beef).u32(), 0xdead_beef);
        assert_eq!(value_with(SCS_VALUE_TYPE_U32, u64::MAX).u64(), u64::MAX);
        assert_eq!(value_with(SCS_VALUE_TYPE_FLOAT, 1.5f32.to_bits() as u64).float(), 1.5);
        assert_eq!(value_with(SCS_VALUE_TYPE_FLOAT, (-0.25f32).to_bits() as u64).float(), -0.25);
    }

    #[test]
    fn fvector_requires_the_vector_tag() {
        let mut packed = value_with(SCS_VALUE_TYPE_FVECTOR, 0);
        // SAFETY: 測試自備的載荷，寫入三個浮點數不超出 40 位元組。
        unsafe {
            (packed.payload.as_mut_ptr() as *mut [f32; 3]).write([1.0, -2.0, 3.5]);
        }
        assert_eq!(packed.fvector(), Some([1.0, -2.0, 3.5]));

        let mistagged = value_with(SCS_VALUE_TYPE_FLOAT, 0);
        assert_eq!(mistagged.fvector(), None);
    }

    #[test]
    fn string_requires_the_string_tag_and_a_pointer() {
        let mistagged = value_with(SCS_VALUE_TYPE_FLOAT, 0);
        assert_eq!(mistagged.string(), None);

        let null_text = value_with(SCS_VALUE_TYPE_STRING, 0);
        assert_eq!(null_text.string(), None);

        let text = std::ffi::CString::new("cargo").unwrap();
        let held = value_with(SCS_VALUE_TYPE_STRING, text.as_ptr() as usize as u64);
        assert_eq!(held.string().as_deref(), Some("cargo"));
    }

    #[test]
    fn attributes_stop_at_the_terminator() {
        let first_name = std::ffi::CString::new("brand").unwrap();
        let second_name = std::ffi::CString::new("name").unwrap();
        let entries = [
            ScsNamedValue {
                name: first_name.as_ptr(),
                index: 0,
                _reserved: 0,
                value: value_with(SCS_VALUE_TYPE_STRING, 0),
            },
            ScsNamedValue {
                name: second_name.as_ptr(),
                index: 0,
                _reserved: 0,
                value: value_with(SCS_VALUE_TYPE_STRING, 0),
            },
            ScsNamedValue {
                name: std::ptr::null(),
                index: 0,
                _reserved: 0,
                value: value_with(0, 0),
            },
        ];
        let event = ConfigurationEvent {
            id: std::ptr::null(),
            attributes: entries.as_ptr(),
        };
        // SAFETY: 陣列在本測試期間存活，且以空名稱項目終結，符合 SDK 約定。
        let names: Vec<&'static [u8]> = unsafe { event.attributes() }
            .map(|entry| unsafe { std::ffi::CStr::from_ptr(entry.name) }.to_bytes())
            .collect();
        assert_eq!(names, [&b"brand"[..], &b"name"[..]]);
    }

    #[test]
    fn attributes_tolerate_a_null_array() {
        let event = ConfigurationEvent {
            id: std::ptr::null(),
            attributes: std::ptr::null(),
        };
        // SAFETY: 空指標是迭代器明文處理的情況。
        assert_eq!(unsafe { event.attributes() }.count(), 0);
    }
}
