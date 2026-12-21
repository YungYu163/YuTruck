//! 有邊界檢查的小端序位元組游標：所有二進位格式讀取的地基。
//!
//! 合約（呼叫方依賴，改實現不可改語意）：
//! - 讀取失敗不移動游標；錯誤帶起始位置、想要的位元組數與資料總長。
//! - 起點可以落在資料結尾之後（[`Reader::at`]），此時剩餘為 0、不會溢位繞回。
//! - 計數類溢位有固定回報形狀：`skip_records` 乘法溢位回 `wanted = usize::MAX`，
//!   `u64s` 用飽和乘法後由邊界檢查拒絕。

use std::fmt;

/// 讀過了資料結尾（檔案截斷，或佈局讀錯了）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutOfBounds {
    /// 讀取的起始位置。
    pub offset: usize,
    /// 想要多少位元組。
    pub wanted: usize,
    /// 資料總長。
    pub len: usize,
}

impl fmt::Display for OutOfBounds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "read of {} bytes at 0x{:x} is past the end (0x{:x})", self.wanted, self.offset, self.len)
    }
}

impl std::error::Error for OutOfBounds {}

pub type Result<T> = std::result::Result<T, OutOfBounds>;

/// `data` 在 `at` 處的小端序 u32；位元組不齊回 `None`。
pub(crate) fn word(data: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    let slice = data.get(at..end)?;
    Some(u32::from_le_bytes(slice.try_into().ok()?))
}

/// 執行單一檔案的解析 `read`，把 panic 轉成該檔的錯誤（`panicked` 帶 panic 訊息）。
///
/// 壞資料令解析器 panic 時，建圖應略過那個 MOD 並點名，而不是整張圖失敗。
/// 只包住單一檔案自身的解析；繪圖階段的 panic 是程式錯誤，不在此攔截。
pub(crate) fn guarded<T, E>(
    read: impl FnOnce() -> std::result::Result<T, E>,
    panicked: impl FnOnce(String) -> E,
) -> std::result::Result<T, E> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)) {
        Ok(outcome) => outcome,
        Err(payload) => {
            let message = if let Some(text) = payload.downcast_ref::<&str>() {
                (*text).to_owned()
            } else if let Some(text) = payload.downcast_ref::<String>() {
                text.clone()
            } else {
                "a fault with no message".to_owned()
            };
            Err(panicked(message))
        }
    }
}

/// 在一段位元組上前進的游標。複製游標即複製位置，互不影響。
#[derive(Clone)]
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// 由指定位置開始；位置可以在結尾或結尾之後。
    pub fn at(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    /// 還剩多少位元組；起點在結尾之後時為 0。
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    /// 是否恰好在結尾（起點在結尾之後不算在結尾）。
    pub fn is_at_end(&self) -> bool {
        self.pos == self.data.len()
    }

    /// 取接下來 `count` 個位元組並前進；不夠時回錯誤且不移動。
    pub fn bytes(&mut self, count: usize) -> Result<&'a [u8]> {
        let failure = OutOfBounds { offset: self.pos, wanted: count, len: self.data.len() };
        let end = self.pos.checked_add(count).ok_or(failure)?;
        let slice = self.data.get(self.pos..end).ok_or(failure)?;
        self.pos = end;
        Ok(slice)
    }

    pub fn skip(&mut self, count: usize) -> Result<()> {
        self.bytes(count).map(|_| ())
    }

    /// 跳過 `count` 筆、每筆 `size` 位元組的記錄（計數來自檔案內容，不可信）。
    pub fn skip_records(&mut self, count: u32, size: usize) -> Result<()> {
        let total = (count as usize).checked_mul(size).ok_or(OutOfBounds {
            offset: self.pos,
            wanted: usize::MAX,
            len: self.data.len(),
        })?;
        self.skip(total)
    }

    fn fixed<const N: usize>(&mut self) -> Result<[u8; N]> {
        let slice = self.bytes(N)?;
        Ok(slice.try_into().expect("bytes() returns exactly N bytes"))
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.fixed::<1>()?[0])
    }

    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.fixed()?))
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.fixed()?))
    }

    pub fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.fixed()?))
    }

    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.fixed()?))
    }

    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.fixed()?))
    }

    /// 後續記錄的筆數。遊戲結構裡以有號 32 位元儲存；讀到負數的位元型代表
    /// 位置讀錯，之後的邊界檢查會把問題報出來，這裡照原樣回傳。
    pub fn count(&mut self) -> Result<u32> {
        self.u32()
    }

    /// `count` 個 64 位元 id（item uid、token）。
    pub fn u64s(&mut self, count: u32) -> Result<Vec<u64>> {
        let raw = self.bytes((count as usize).saturating_mul(8))?;
        let mut ids = Vec::with_capacity(raw.len() / 8);
        for chunk in raw.chunks_exact(8) {
            ids.push(u64::from_le_bytes(chunk.try_into().unwrap()));
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_that_panics_gives_its_files_error_with_what_it_said() {
        let read = |bytes: &[u8]| guarded(|| Ok::<u8, String>(bytes[7]), |said| format!("panicked: {said}"));
        assert_eq!(read(&[0, 1, 2, 3, 4, 5, 6, 7]), Ok(7));
        let error = read(&[0, 1]).unwrap_err();
        assert!(error.starts_with("panicked: index out of bounds"), "{error}");
        // And with a message of its own.
        let own = guarded(|| -> std::result::Result<(), String> { panic!("record 3 lies") }, |said| said);
        assert_eq!(own, Err("record 3 lies".into()));
    }

    #[test]
    fn a_reader_made_past_the_end_has_nothing_left() {
        assert_eq!(Reader::at(&[1, 2, 3], 10).remaining(), 0);
        assert_eq!(Reader::at(&[1, 2, 3], 1).remaining(), 2);
    }

    #[test]
    fn reads_little_endian_and_tracks_position() {
        let data = [1, 0, 0, 0, 0x34, 0x12, 0, 0, 0x80, 0x3f, 7];
        let mut r = Reader::new(&data);
        assert_eq!(r.u32(), Ok(1));
        assert_eq!(r.u16(), Ok(0x1234));
        assert_eq!(r.f32(), Ok(f32::from_le_bytes([0, 0, 0x80, 0x3f])));
        assert_eq!(r.pos(), 10);
        assert_eq!(r.u8(), Ok(7));
        assert!(r.is_at_end());
    }

    #[test]
    fn refuses_to_read_past_the_end() {
        let data = [0; 6];
        let mut r = Reader::at(&data, 4);
        assert_eq!(r.u32(), Err(OutOfBounds { offset: 4, wanted: 4, len: 6 }));
        assert_eq!(r.pos(), 4, "a failed read moves nothing");
        assert!(r.skip_records(u32::MAX, 0x40).is_err());
        assert!(r.u64s(u32::MAX).is_err());
    }

    #[test]
    fn boundary_positions_and_overflow_shapes_are_kept() {
        // 差分補強：恰在結尾、結尾之後、溢位錯誤欄位形狀。
        let data = [9, 8, 7];
        let mut at_end = Reader::at(&data, 3);
        assert!(at_end.is_at_end());
        assert_eq!(at_end.remaining(), 0);
        assert_eq!(at_end.bytes(0), Ok(&[][..]));
        let past = Reader::at(&data, 4);
        assert!(!past.is_at_end(), "past the end is not at the end");
        let mut r = Reader::new(&data);
        assert_eq!(
            r.skip_records(u32::MAX, usize::MAX),
            Err(OutOfBounds { offset: 0, wanted: usize::MAX, len: 3 })
        );
        assert_eq!(r.pos(), 0);
        assert_eq!(word(&data, 0), None, "three bytes hold no word");
        assert_eq!(word(&[1, 0, 0, 0], 0), Some(1));
        assert_eq!(word(&[1, 0, 0, 0], usize::MAX), None);
    }
}
