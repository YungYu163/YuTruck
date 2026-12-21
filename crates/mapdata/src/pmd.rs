//! 模型描述檔 `.pmd`（版本 4）：各 look 的材質、變體、部件屬性
//! （每個變體顯示哪些部件）。
//!
//! 讀入時先逐表檢查是否完整落在檔案範圍內：表長計數是檔案自己說的，
//! 損壞檔的計數可以大到令逐筆走表的讀取器空轉數十億步，必須先擋下。
//!
//! 標頭逐字（u32）依序是：版本、材質數、look 數、pieces、變體數、部件數、
//! 屬性數、單一變體屬性值區的位元組數、（保留一字），其後是各表的位置：
//! look 名稱（token）、變體名稱（token）、部件屬性範圍（首、尾+1）、
//! 變體屬性值、屬性表（名稱、型別、值區偏移，每筆 16 位元組）、
//! 材質表（每筆是材質路徑在檔內的位置，look 逐個排列）。

use crate::reader::word;

/// 讀得懂的描述檔版本。
pub const VERSION: u32 = 4;

/// 一份各表都落在檔案範圍內的描述檔（借用原始位元組，不複製）。
pub struct Pmd<'a> {
    data: &'a [u8],
    materials: usize,
    looks: usize,
    variants: usize,
    parts: usize,
    attributes: usize,
    values_size: usize,
    look_names_at: usize,
    variants_at: usize,
    links_at: usize,
    values_at: usize,
    attributes_at: usize,
    table_at: usize,
}

impl<'a> Pmd<'a> {
    /// 把 `data` 當描述檔讀：版本須為 4 且每張表都在檔內，否則 `None`。
    pub fn read(data: &'a [u8]) -> Option<Self> {
        if word(data, 0)? != VERSION {
            return None;
        }
        let field = |index: usize| word(data, 4 * index).map(|value| value as usize);
        let pmd = Self {
            data,
            materials: field(1)?,
            looks: field(2)?,
            variants: field(4)?,
            parts: field(5)?,
            attributes: field(6)?,
            values_size: field(7)?,
            look_names_at: field(9)?,
            variants_at: field(10)?,
            links_at: field(11)?,
            values_at: field(12)?,
            attributes_at: field(13)?,
            table_at: field(14)?,
        };
        // 每張表：起點 + 筆數 × 筆寬不得越過檔尾；空表不佔位，起點任意。
        let tables = [
            (pmd.look_names_at, pmd.looks, 8),
            (pmd.table_at, pmd.looks.checked_mul(pmd.materials)?, 4),
            (pmd.variants_at, pmd.variants, 8),
            (pmd.links_at, pmd.parts, 8),
            (pmd.values_at, pmd.variants, pmd.values_size),
            (pmd.attributes_at, pmd.attributes, 16),
        ];
        for (at, count, size) in tables {
            if count == 0 {
                continue;
            }
            let end = count.checked_mul(size).and_then(|bytes| at.checked_add(bytes))?;
            if end > data.len() {
                return None;
            }
        }
        Some(pmd)
    }

    /// `at` 處的小端序 u64（兩個 u32 拼成）。
    fn long(&self, at: usize) -> Option<u64> {
        let low = u64::from(word(self.data, at)?);
        let high = u64::from(word(self.data, at.checked_add(4)?)?);
        Some(low | high << 32)
    }

    pub fn parts(&self) -> usize {
        self.parts
    }

    pub fn looks(&self) -> usize {
        self.looks
    }

    /// 指定 look（token）的材質路徑清單；找不到該 look、或未指定時用第一個 look。
    /// 個別路徑讀不到（檔內無結尾）以空字串佔位，清單位置不移位。
    pub fn materials(&self, look: Option<u64>) -> Vec<String> {
        let chosen = look.and_then(|wanted| {
            (0..self.looks).find(|&at| self.long(self.look_names_at + 8 * at) == Some(wanted))
        });
        self.look_materials(chosen.unwrap_or(0))
    }

    /// 第 `look` 個 look 的材質路徑清單（同 [`Self::materials`] 的佔位規則）；
    /// 超出 look 數回空清單。
    pub fn look_materials(&self, look: usize) -> Vec<String> {
        if look >= self.looks {
            return Vec::new();
        }
        let mut paths = Vec::with_capacity(self.materials);
        for material in 0..self.materials {
            let entry_at = self.table_at + 4 * (look * self.materials + material);
            let path = word(self.data, entry_at)
                .and_then(|place| self.data.get(place as usize..))
                .and_then(|rest| {
                    let end = rest.iter().position(|&byte| byte == 0)?;
                    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
                })
                .unwrap_or_default();
            paths.push(path);
        }
        paths
    }

    /// 第 `index` 個變體的名稱 token；超出變體數回 `None`。
    pub fn variant_name(&self, index: usize) -> Option<u64> {
        if index >= self.variants {
            return None;
        }
        self.long(self.variants_at + 8 * index)
    }

    /// 名稱 token 是第幾個變體；沒有回 `None`。
    pub fn variant(&self, variant: u64) -> Option<usize> {
        (0..self.variants).find(|&at| self.long(self.variants_at + 8 * at) == Some(variant))
    }

    /// 部件 `part` 在變體 `variant`（序號）中是否顯示，依其 `visible` 屬性；
    /// 無此屬性（預設顯示）或讀不到時回 `None`，由呼叫方決定。
    pub fn part_visible(&self, part: usize, variant: usize, visible: u64) -> Option<bool> {
        if part >= self.parts || variant >= self.variants {
            return None;
        }
        let first = word(self.data, self.links_at + 8 * part)? as usize;
        let end = (word(self.data, self.links_at + 8 * part + 4)? as usize).min(self.attributes);
        let attribute = (first.min(end)..end)
            .find(|&at| self.long(self.attributes_at + 16 * at) == Some(visible))?;
        let offset = word(self.data, self.attributes_at + 16 * attribute + 12)? as usize;
        if offset.checked_add(4)? > self.values_size {
            return None;
        }
        let value_at = self.values_at + variant * self.values_size + offset;
        Some(word(self.data, value_at)? != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 合成一份最小描述檔：1 材質、2 looks、1 變體、1 部件、1 屬性（visible）。
    fn sample() -> Vec<u8> {
        let mut data = vec![0u8; 256];
        let put = |data: &mut Vec<u8>, at: usize, value: u32| {
            data[at..at + 4].copy_from_slice(&value.to_le_bytes());
        };
        // 標頭：版本、材質、looks、pieces、變體、部件、屬性、值區大小、保留，
        // 之後各表位置。
        let header = [VERSION, 1, 2, 0, 1, 1, 1, 4, 0, 60, 76, 84, 92, 96, 112];
        for (index, value) in header.iter().enumerate() {
            put(&mut data, 4 * index, *value);
        }
        // look 名稱 token：111、222（60 起，每筆 8 位元組）
        put(&mut data, 60, 111);
        put(&mut data, 68, 222);
        // 變體名稱 token：333（76）
        put(&mut data, 76, 333);
        // 部件屬性範圍 0..1（84）
        put(&mut data, 84, 0);
        put(&mut data, 88, 1);
        // 變體值區：visible = 1（92）
        put(&mut data, 92, 1);
        // 屬性表（96）：名稱 token 444、型別 0、保留、值區偏移 0
        put(&mut data, 96, 444);
        // 材質表（112）：look0 路徑在 120、look1 路徑在 132
        put(&mut data, 112, 120);
        put(&mut data, 116, 132);
        data[120..129].copy_from_slice(b"a/b.mat\0x");
        data[132..141].copy_from_slice(b"c/d.mat\0y");
        data
    }

    #[test]
    fn reads_looks_variants_and_visibility() {
        let data = sample();
        let pmd = Pmd::read(&data).unwrap();
        assert_eq!((pmd.looks(), pmd.parts()), (2, 1));
        assert_eq!(pmd.materials(Some(222)), vec!["c/d.mat".to_owned()]);
        assert_eq!(pmd.materials(Some(999)), vec!["a/b.mat".to_owned()], "unknown look falls back to first");
        assert_eq!(pmd.materials(None), vec!["a/b.mat".to_owned()]);
        assert!(pmd.look_materials(2).is_empty());
        assert_eq!(pmd.variant_name(0), Some(333));
        assert_eq!(pmd.variant_name(1), None);
        assert_eq!(pmd.variant(333), Some(0));
        assert_eq!(pmd.variant(999), None);
        assert_eq!(pmd.part_visible(0, 0, 444), Some(true));
        assert_eq!(pmd.part_visible(0, 0, 555), None, "no such attribute");
        assert_eq!(pmd.part_visible(1, 0, 444), None, "past the parts");
    }

    #[test]
    fn refuses_wrong_version_and_tables_past_the_end() {
        let mut data = sample();
        data[0..4].copy_from_slice(&3u32.to_le_bytes());
        assert!(Pmd::read(&data).is_none(), "version 3 is not read");

        let mut data = sample();
        data[8..12].copy_from_slice(&u32::MAX.to_le_bytes()); // looks 計數爆表
        assert!(Pmd::read(&data).is_none(), "a table past the end is refused, not walked");

        assert!(Pmd::read(&[]).is_none());
        assert!(Pmd::read(&sample()[..40]).is_none(), "short header");
    }
}
