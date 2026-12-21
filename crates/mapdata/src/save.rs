//! 存檔與定義檔的讀取層。
//!
//! 遊戲把同一份 SII 內容以幾種外殼寫出，本模組負責拆殼，最後一律交回
//! [`crate::sii::Unit`] 列表（或在呼叫端只要文字時交回文字位元組）：
//!
//! | 外殼 | 檔頭 | 內容 |
//! |---|---|---|
//! | 加密 | `ScsC` | HMAC（32 位元組，本模組不驗）＋ IV（16 位元組）＋
//!   解包後大小（u32，小端），其後是 AES-256-CBC 加密的 zlib 資料；
//!   解開後可能是下面任何一種 |
//! | 二進位 | `BSII` | 版本 1 至 3 的區塊流，見下方「二進位格式」一節 |
//! | 文字 | `SiiNunit` | 設定 `g_save_format 2` 時遊戲寫出的純文字 |
//! | 擾碼文字 | `3nK\x01` | 逐位元組 XOR 擾碼，見 [`unscramble`] |
//!
//! 二進位格式的版面是參照 SII_Decrypt（TheLazyTomcat）的解碼器所理解的
//! 規格而重新實現，並非抄錄其程式碼。區塊以 u32 開頭分流：
//! 零代表「結構定義」——先讀一個有效位元組（零即全檔結束），再讀結構
//! 編號、名稱，之後逐欄讀「型別 u32 ＋ 名稱」，型別為零時欄位表結束；
//! 序數（ordinal）欄位在名稱之後多帶一張「數值 → 字串」對照表。
//! 非零代表「單位」——該數即所屬結構編號，之後是單位識別碼，再依欄位表
//! 順序逐欄讀值。字串一律是「u32 長度 ＋ 位元組」；陣列是「u32 個數 ＋
//! 逐個元素」；識別碼的編碼見 [`BsiiCursor::read_id`]。

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockDecryptMut, KeyIvInit};

use crate::reader::{OutOfBounds, Reader};
use crate::sii::{self, Unit};
use crate::token::token_to_string;

// ---------------------------------------------------------------------------
// 常數
// ---------------------------------------------------------------------------

/// 遊戲加密存檔（及其他 SII 檔）所用的固定 AES-256 金鑰。
const KEY: [u8; 32] = [
    0x2a, 0x5f, 0xcb, 0x17, 0x91, 0xd2, 0x2f, 0xb6, 0x02, 0x45, 0xb3, 0xd8, 0x36, 0x9e, 0xd0, 0xb2, 0xc2, 0x73, 0x71,
    0x56, 0x3f, 0xbf, 0x1f, 0x3c, 0x9e, 0xdf, 0x6b, 0x11, 0x82, 0x5a, 0x5d, 0x0a,
];

/// 序數型別的型別碼：值本身是 u32，顯示時查欄位自帶的對照表。
const ORDINAL: u32 = 0x37;

/// 加密外殼中 IV 的起訖位置（檔頭 4 ＋ HMAC 32 之後）。
const IV_RANGE: std::ops::Range<usize> = 36..52;
/// 加密外殼中「解包後大小」欄位的起訖位置。
const SIZE_RANGE: std::ops::Range<usize> = 52..56;
/// 加密外殼的總長度，密文由此開始。
const SEALED_HEADER_LEN: usize = 56;

// ---------------------------------------------------------------------------
// 錯誤
// ---------------------------------------------------------------------------

/// 讀存檔或定義檔時可能遇到的失敗。訊息文字是介面的一部分，不可隨意改。
#[derive(Debug)]
pub enum SaveError {
    /// 檔頭對不上任何已知外殼（既非加密、二進位，亦非文字）。
    UnknownFormat,
    /// 解密或解壓失敗。
    Undecryptable,
    /// 二進位 SII 版本超出支援範圍（1 至 3）。
    UnsupportedVersion(u32),
    /// 不認識的值型別；不知道長度便無法跳過，只能整檔放棄。
    UnknownValueType(u32),
    /// 單位引用了尚未定義的結構編號。
    UnknownStructure(u32),
    /// 檔案在讀完之前就結束了。
    Truncated,
    /// 解包後大於任何檔案應有的上限（[`crate::archive::MOST_ENTRY`]）。
    TooLarge,
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::UnknownFormat => f.write_str("not a save game"),
            Self::Undecryptable => f.write_str("doesn't decrypt"),
            Self::UnsupportedVersion(version) => {
                write!(f, "binary SII version {version} isn't read")
            }
            Self::UnknownValueType(kind) => write!(f, "unknown value type {kind:#x}"),
            Self::UnknownStructure(id) => write!(f, "a unit of undefined structure {id}"),
            Self::Truncated => f.write_str("ends early"),
            Self::TooLarge => f.write_str("unpacks to more than 1 GiB"),
        }
    }
}

impl std::error::Error for SaveError {}

/// 底層游標讀出界，一律視作檔案被截斷。
impl From<OutOfBounds> for SaveError {
    fn from(_: OutOfBounds) -> Self {
        Self::Truncated
    }
}

// ---------------------------------------------------------------------------
// 外殼分派
// ---------------------------------------------------------------------------

/// 依檔頭四位元組判定的外殼種類。不足四位元組者歸入 `Other`。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shell {
    Sealed,
    Scrambled,
    Binary,
    PlainText,
    Other,
}

fn shell_of(data: &[u8]) -> Shell {
    match data.get(..4) {
        Some(b"ScsC") => Shell::Sealed,
        Some(b"3nK\x01") => Shell::Scrambled,
        Some(b"BSII") => Shell::Binary,
        Some(b"SiiN") => Shell::PlainText,
        _ => Shell::Other,
    }
}

/// 讀一份存檔（`game.sii`），不論它以哪種外殼寫出，回傳其中的單位。
/// 認不出的檔頭回 [`SaveError::UnknownFormat`]。
pub fn read(data: &[u8]) -> Result<Vec<Unit>, SaveError> {
    match shell_of(data) {
        // 加密與擾碼只是外殼，拆開後重新分派（內層可以是任何一種）。
        Shell::Sealed => read(&decrypt(data)?),
        Shell::Scrambled => read(&unscramble(data)?),
        Shell::Binary => read_binary(data),
        Shell::PlainText => Ok(sii::parse(&String::from_utf8_lossy(data))),
        Shell::Other => Err(SaveError::UnknownFormat),
    }
}

/// 取一份文字檔的內容：擾碼的先解擾，其餘原封不動借出（不複製）。
/// 注意加密檔在此不拆殼——呼叫端要的是「文字檔」，加密檔視作一般位元組。
pub fn text(data: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>, SaveError> {
    if shell_of(data) == Shell::Scrambled {
        Ok(Cow::Owned(unscramble(data)?))
    } else {
        Ok(Cow::Borrowed(data))
    }
}

/// 定義檔拆殼後的兩種形態：仍是文字（交給 [`crate::sii`] 解析），
/// 或已是二進位解出的單位。
pub(crate) enum Sii<'a> {
    Text(std::borrow::Cow<'a, [u8]>),
    Units(Vec<Unit>),
}

/// 讀一份定義檔的 SII：加密、擾碼、二進位都拆；其餘一律當文字看待
/// （定義檔的檔頭未必以 `SiiN` 開頭，不能像存檔那樣拒收）。
pub(crate) fn definitions(data: &[u8]) -> Result<Sii<'_>, SaveError> {
    match shell_of(data) {
        Shell::Sealed => {
            // 解密後遞迴分派；文字結果要轉成自有，因為借用的來源
            // （解密緩衝區）在本函式返回後即不存在。
            let inner = decrypt(data)?;
            match definitions(&inner)? {
                Sii::Text(text) => Ok(Sii::Text(Cow::Owned(text.into_owned()))),
                Sii::Units(units) => Ok(Sii::Units(units)),
            }
        }
        Shell::Scrambled => Ok(Sii::Text(Cow::Owned(unscramble(data)?))),
        Shell::Binary => Ok(Sii::Units(read_binary(data)?)),
        Shell::PlainText | Shell::Other => Ok(Sii::Text(Cow::Borrowed(data))),
    }
}

// ---------------------------------------------------------------------------
// 拆殼：擾碼與加密
// ---------------------------------------------------------------------------

/// 解開 `3nK` 擾碼文字（部分模組的清單檔如此寫，遊戲讀它如讀文字）。
///
/// 版面：檔頭四位元組、一個未用位元組、一個種子位元組，其後每位元組
/// 與「由種子及其位置推導的鑰匙位元組」XOR。鑰匙公式為
/// `((((x << 2) ^ !x) << 3) ^ x)`，其中 `x` 是種子加位置（以位元組
/// 溢位回繞計算）。公式是量測模組清單檔得來的：解出後開頭正是
/// `SiiNunit`。XOR 是對合，同一運算亦可把文字擾回去。
fn unscramble(data: &[u8]) -> Result<Vec<u8>, SaveError> {
    let seed = *data.get(5).ok_or(SaveError::Truncated)?;
    let payload = &data[6..];
    let mut out = Vec::with_capacity(payload.len());
    for (place, &byte) in payload.iter().enumerate() {
        let x = seed.wrapping_add(place as u8);
        let key = (((x << 2) ^ !x) << 3) ^ x;
        out.push(byte ^ key);
    }
    Ok(out)
}

/// 拆開 `ScsC` 加密外殼：AES-256-CBC 解密後再 zlib 解壓。
///
/// 檔頭宣告的解包大小只作預留容量的參考（見
/// [`crate::archive::starting_room`]），實際輸出以解壓結果為準，
/// 但絕不超過 [`crate::archive::MOST_ENTRY`]：解壓時多讀一位元組，
/// 超限即回 [`SaveError::TooLarge`]，避免惡意檔案撐爆記憶體。
/// HMAC 不驗證——遊戲自己寫的檔不需要，本模組亦無從驗起。
fn decrypt(data: &[u8]) -> Result<Vec<u8>, SaveError> {
    let iv: [u8; 16] = data
        .get(IV_RANGE)
        .ok_or(SaveError::Truncated)?
        .try_into()
        .unwrap();
    let claimed_size = u32::from_le_bytes(
        data.get(SIZE_RANGE)
            .ok_or(SaveError::Truncated)?
            .try_into()
            .unwrap(),
    ) as usize;
    // 上面的範圍檢查保證長度至少到檔頭末尾，切片安全。
    let mut body = data[SEALED_HEADER_LEN..].to_vec();
    let packed = cbc::Decryptor::<aes::Aes256>::new(&KEY.into(), &iv.into())
        .decrypt_padded_mut::<Pkcs7>(&mut body)
        .map_err(|_| SaveError::Undecryptable)?;

    let limit = crate::archive::MOST_ENTRY;
    let mut unpacked = Vec::with_capacity(crate::archive::starting_room(packed.len(), claimed_size));
    flate2::read::ZlibDecoder::new(packed)
        .take(limit as u64 + 1)
        .read_to_end(&mut unpacked)
        .map_err(|_| SaveError::Undecryptable)?;
    if unpacked.len() > limit {
        return Err(SaveError::TooLarge);
    }
    Ok(unpacked)
}

// ---------------------------------------------------------------------------
// 二進位（BSII）
// ---------------------------------------------------------------------------

/// 一個欄位的定義：型別碼、名稱，以及序數型別專用的對照表
/// （非序數欄位的對照表為空）。
#[derive(Clone)]
struct FieldDef {
    kind: u32,
    name: String,
    ordinals: HashMap<u32, String>,
}

/// 一個結構的定義：類別名稱與依序排列的欄位表。
#[derive(Clone)]
struct StructDef {
    name: String,
    fields: Vec<FieldDef>,
}

/// 二進位串流的讀取游標，連同串流版本（個別型別的版面隨版本而異）。
struct BsiiCursor<'a> {
    reader: Reader<'a>,
    version: u32,
}

impl<'a> BsiiCursor<'a> {
    /// 開啟串流：跳過 `BSII` 檔頭，讀版本並檢查支援範圍。
    fn open(data: &'a [u8]) -> Result<Self, SaveError> {
        let mut reader = Reader::new(data);
        reader.skip(4)?;
        let version = reader.u32()?;
        if !(1..=3).contains(&version) {
            return Err(SaveError::UnsupportedVersion(version));
        }
        Ok(Self { reader, version })
    }

    fn pos(&self) -> usize {
        self.reader.pos()
    }

    /// 讀「u32 長度 ＋ 位元組」的字串；非 UTF-8 部分以替代字元呈現，
    /// 與文字格式的寬容讀法一致。
    fn read_string(&mut self) -> Result<String, SaveError> {
        let length = self.reader.u32()? as usize;
        Ok(String::from_utf8_lossy(self.reader.bytes(length)?).into_owned())
    }

    /// 讀一個單位識別碼，並寫成文字格式的樣子：
    /// 首位元組為零是 `null`；`0xFF` 是無名單位，其後 u64 地址寫成
    /// `_nameless.xxxx.xxxx.xxxx.xxxx`（四組十六進位，由高位到低位）；
    /// 其餘數值是 token 個數，其後逐個 u64 token 以點連接
    /// （解不出的 token 以空字串佔位，保留點的位置）。
    fn read_id(&mut self) -> Result<String, SaveError> {
        match self.reader.u8()? {
            0 => Ok("null".to_owned()),
            0xFF => {
                let address = self.reader.u64()?;
                let mut out = String::from("_nameless");
                for shift in [48, 32, 16, 0] {
                    out.push_str(&format!(".{:04x}", (address >> shift) & 0xFFFF));
                }
                Ok(out)
            }
            count => {
                let mut parts = Vec::with_capacity(count as usize);
                for _ in 0..count {
                    parts.push(token_to_string(self.reader.u64()?).unwrap_or_default());
                }
                Ok(parts.join("."))
            }
        }
    }

    /// 讀一組括號包住的浮點數，如 `(1, 2.5, -3)`。
    fn read_float_tuple(&mut self, count: usize) -> Result<String, SaveError> {
        let mut parts = Vec::with_capacity(count);
        for _ in 0..count {
            parts.push(self.reader.f32()?.to_string());
        }
        Ok(format!("({})", parts.join(", ")))
    }

    /// 依型別碼讀單一值，寫成文字格式的樣子。
    /// 不認識的型別回 [`SaveError::UnknownValueType`]——長度不明，
    /// 無法跳過繼續讀。
    fn read_one(&mut self, kind: u32, ordinals: &HashMap<u32, String>) -> Result<String, SaveError> {
        Ok(match kind {
            0x01 => self.read_string()?,
            0x03 => token_to_string(self.reader.u64()?).unwrap_or_default(),
            0x05 => self.reader.f32()?.to_string(),
            0x07 => self.read_float_tuple(2)?,
            0x09 => self.read_float_tuple(3)?,
            0x11 => format!("({}, {}, {})", self.reader.i32()?, self.reader.i32()?, self.reader.i32()?),
            0x17 => self.read_float_tuple(4)?,
            // 位置加旋轉：版本 2 起八個浮點（多出的一個擴展位置範圍），
            // 版本 1 只有七個。
            0x19 => self.read_float_tuple(if self.version >= 2 { 8 } else { 7 })?,
            0x25 => self.reader.i32()?.to_string(),
            0x27 | 0x2F => self.reader.u32()?.to_string(),
            0x2B => self.reader.u16()?.to_string(),
            0x31 => (self.reader.u64()? as i64).to_string(),
            0x33 => self.reader.u64()?.to_string(),
            0x35 => (self.reader.u8()? != 0).to_string(),
            ORDINAL => {
                let value = self.reader.u32()?;
                match ordinals.get(&value) {
                    Some(label) => label.clone(),
                    None => value.to_string(),
                }
            }
            0x39 | 0x3B | 0x3D => self.read_id()?,
            other => return Err(SaveError::UnknownValueType(other)),
        })
    }

    /// 讀一個欄位的全部值：陣列型別回每個元素一項，純量回一項。
    /// 陣列型別碼是其元素型別碼加一，但並非每個型別都有陣列版
    /// （例如序數與 `0x2F` 沒有），故以白名單判定。
    fn read_field_values(
        &mut self,
        kind: u32,
        ordinals: &HashMap<u32, String>,
    ) -> Result<Vec<String>, SaveError> {
        match array_element_kind(kind) {
            Some(element) => {
                let count = self.reader.u32()?;
                let mut values = Vec::new();
                for _ in 0..count {
                    values.push(self.read_one(element, ordinals)?);
                }
                Ok(values)
            }
            None => Ok(vec![self.read_one(kind, ordinals)?]),
        }
    }

    /// 讀一個結構定義區塊的主體（呼叫前已確認區塊標記為零且有效位元組
    /// 非零）。回傳結構編號與定義；同一編號重複定義時後者覆蓋前者，
    /// 由呼叫端插入對照表時自然達成。
    fn read_struct_def(&mut self) -> Result<(u32, StructDef), SaveError> {
        let id = self.reader.u32()?;
        let name = self.read_string()?;
        let mut fields = Vec::new();
        loop {
            let kind = self.reader.u32()?;
            if kind == 0 {
                break;
            }
            let field_name = self.read_string()?;
            let mut ordinals = HashMap::new();
            if kind == ORDINAL {
                let entries = self.reader.u32()?;
                for _ in 0..entries {
                    let value = self.reader.u32()?;
                    let label = self.read_string()?;
                    ordinals.insert(value, label);
                }
            }
            fields.push(FieldDef { kind, name: field_name, ordinals });
        }
        Ok((id, StructDef { name, fields }))
    }
}

/// 陣列型別碼對應的元素型別碼；非陣列型別回 `None`。
fn array_element_kind(kind: u32) -> Option<u32> {
    match kind {
        0x02 | 0x04 | 0x06 | 0x08 | 0x0A | 0x12 | 0x18 | 0x1A | 0x26 | 0x28 | 0x2C | 0x32 | 0x34
        | 0x36 | 0x3A | 0x3C => Some(kind - 1),
        _ => None,
    }
}

/// 區塊流的下一步：全檔結束、新結構定義，或某結構的一個單位
/// （只給編號，單位主體由呼叫端依其需要讀取或跳過）。
enum Block {
    End,
    Defined(u32, StructDef),
    UnitOf(u32),
}

fn next_block(cursor: &mut BsiiCursor) -> Result<Block, SaveError> {
    let marker = cursor.reader.u32()?;
    if marker != 0 {
        return Ok(Block::UnitOf(marker));
    }
    if cursor.reader.u8()? == 0 {
        return Ok(Block::End);
    }
    let (id, def) = cursor.read_struct_def()?;
    Ok(Block::Defined(id, def))
}

/// 把二進位串流讀成單位列表。單位的屬性依欄位表順序攤平：
/// 陣列欄位的每個元素各成一條同名屬性，與文字格式的讀法一致。
fn read_binary(data: &[u8]) -> Result<Vec<Unit>, SaveError> {
    let mut cursor = BsiiCursor::open(data)?;
    let mut structures: HashMap<u32, StructDef> = HashMap::new();
    let mut units = Vec::new();
    loop {
        match next_block(&mut cursor)? {
            Block::End => return Ok(units),
            Block::Defined(id, def) => {
                structures.insert(id, def);
            }
            Block::UnitOf(struct_id) => {
                let def = structures
                    .get(&struct_id)
                    .ok_or(SaveError::UnknownStructure(struct_id))?;
                // 先把類別名與欄位表借出再讀值：游標與對照表互不相干，
                // 但欄位表要在讀值期間保持借用，故以索引逐欄取用。
                let class = def.name.clone();
                let name = cursor.read_id()?;
                let mut attributes = Vec::new();
                for index in 0..def.fields.len() {
                    let field = &def.fields[index];
                    for value in cursor.read_field_values(field.kind, &field.ordinals)? {
                        attributes.push((field.name.clone(), value));
                    }
                }
                units.push(Unit { class, name, attributes });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 存檔內容查詢：車庫與啟用模組
// ---------------------------------------------------------------------------

/// 存檔所說的玩家車庫：已擁有的城市集合，以及總部所在城市。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Garages {
    pub owned: BTreeSet<String>,
    pub headquarters: Option<String>,
}

/// 從單位列表抽出車庫資訊：`garage : garage.<城市>` 單位中
/// `status` 非零者為已擁有（零是未購買，其後數字代表規模）；
/// 總部取 `player` 單位的 `hq_city`，空值與 `null` 視作未設定。
pub fn garages(units: &[Unit]) -> Garages {
    let mut result = Garages::default();
    let mut headquarters_found = false;
    for unit in units {
        match unit.class.as_str() {
            "garage" => {
                let bought = unit.get("status").is_some_and(|status| status != "0");
                if bought {
                    if let Some(city) = unit.name.strip_prefix("garage.") {
                        result.owned.insert(city.to_owned());
                    }
                }
            }
            // 只認第一個 player 單位，與逐一搜尋的語意相同。
            "player" if !headquarters_found => {
                headquarters_found = true;
                result.headquarters = unit
                    .get("hq_city")
                    .filter(|city| !city.is_empty() && *city != "null")
                    .map(str::to_owned);
            }
            _ => {}
        }
    }
    result
}

/// 個人檔案啟用的模組列表，依遊戲列法：`<套件>|<顯示名稱>`
/// （Steam 工作坊模組的套件寫作 `mod_workshop_package.<編號>`）。
/// 文字檔案會把列表長度寫成一條同名項目（`active_mods: 50`），
/// 那不是模組，以有無 `|` 分隔符排除。
pub fn active_mods(units: &[Unit]) -> Vec<String> {
    let mut mods = Vec::new();
    for unit in units.iter().filter(|unit| unit.class == "user_profile") {
        for entry in unit.all("active_mods") {
            if entry.contains('|') {
                mods.push(entry.to_owned());
            }
        }
    }
    mods
}

// ---------------------------------------------------------------------------
// 從個人檔案移除模組
// ---------------------------------------------------------------------------

/// 把 `drop` 挑中的啟用模組（依檔案內的列法 `<套件>|<名稱>` 判定）
/// 從個人檔案（`profile.sii`）中移除，其餘一字不改。
///
/// 回傳的是遊戲讀得懂的檔案內容：加密的先解密（內層是二進位或文字
/// 照舊，遊戲兩種都讀，下次存檔會自行再加密）。檔案根本沒列出要移除
/// 的模組時回 `None`，呼叫端應原封不動保留原檔。
///
/// 二進位檔案只動列表本身：個數與保留項目逐位元組照抄原檔
/// （解碼再寫回會令浮點數四捨五入）。文字檔案只刪被移除項目的行，
/// 其餘重新編號，總數行亦改寫。
pub fn without_mods(data: &[u8], drop: impl Fn(&str) -> bool) -> Result<Option<Vec<u8>>, SaveError> {
    match shell_of(data) {
        Shell::Sealed => without_mods(&decrypt(data)?, drop),
        Shell::Binary => binary_without_mods(data, &drop),
        Shell::PlainText => Ok(
            text_without_mods(&String::from_utf8_lossy(data), &drop).map(String::into_bytes),
        ),
        // 擾碼或其他檔頭不是個人檔案的寫法，拒收。
        Shell::Scrambled | Shell::Other => Err(SaveError::UnknownFormat),
    }
}

/// 二進位個人檔案的移除：沿區塊流走到 `user_profile` 單位的
/// `active_mods` 字串陣列，在原位元組上拼接。
/// 找到列表但無一項要移除時即回 `None`（不必再往後走）。
fn binary_without_mods(data: &[u8], drop: &dyn Fn(&str) -> bool) -> Result<Option<Vec<u8>>, SaveError> {
    let mut cursor = BsiiCursor::open(data)?;
    let mut structures: HashMap<u32, StructDef> = HashMap::new();
    loop {
        match next_block(&mut cursor)? {
            Block::End => return Ok(None),
            Block::Defined(id, def) => {
                structures.insert(id, def);
            }
            Block::UnitOf(struct_id) => {
                let def = structures
                    .get(&struct_id)
                    .ok_or(SaveError::UnknownStructure(struct_id))?;
                cursor.read_id()?;
                let is_profile = def.name == "user_profile";
                for index in 0..def.fields.len() {
                    let field = &def.fields[index];
                    // 字串陣列的型別碼是 0x02；其他寫法不視作模組列表，
                    // 照常跳過其值。
                    if is_profile && field.name == "active_mods" && field.kind == 0x02 {
                        return splice_mods(data, &mut cursor, drop);
                    }
                    cursor.read_field_values(field.kind, &field.ordinals)?;
                }
            }
        }
    }
}

/// 在游標正指著 `active_mods` 陣列（u32 個數開頭）時，讀完整個陣列，
/// 把保留項目的原始位元組與修正後的個數拼回全檔。
fn splice_mods(
    data: &[u8],
    cursor: &mut BsiiCursor,
    drop: &dyn Fn(&str) -> bool,
) -> Result<Option<Vec<u8>>, SaveError> {
    let list_start = cursor.pos();
    let total = cursor.reader.u32()?;
    let mut kept_bytes = Vec::new();
    let mut dropped = 0u32;
    for _ in 0..total {
        let entry_start = cursor.pos();
        let entry = cursor.read_string()?;
        if drop(&entry) {
            dropped += 1;
        } else {
            kept_bytes.extend_from_slice(&data[entry_start..cursor.pos()]);
        }
    }
    if dropped == 0 {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(data.len());
    out.extend_from_slice(&data[..list_start]);
    out.extend_from_slice(&(total - dropped).to_le_bytes());
    out.extend_from_slice(&kept_bytes);
    out.extend_from_slice(&data[cursor.pos()..]);
    Ok(Some(out))
}

/// 若一行是 `active_mods[<編號>]: "<值>"`（編號可空，即 `[]` 寫法），
/// 回傳其值（去空白與兩端引號）；否則回 `None`。
fn mods_entry_value(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("active_mods[")?;
    let (index, value) = rest.split_once("]:")?;
    if index.is_empty() || index.bytes().all(|b| b.is_ascii_digit()) {
        Some(value.trim().trim_matches('"').to_owned())
    } else {
        None
    }
}

/// 一行的前導空白（縮排），改寫行時原樣保留。
fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// 文字個人檔案的移除：刪去被挑中項目的行，其餘項目由零重新編號，
/// `active_mods: <總數>` 行改寫為保留數；換行風格（CRLF 或 LF）
/// 依原檔判定並沿用。無一項被挑中時回 `None`。
fn text_without_mods(text: &str, drop: &dyn Fn(&str) -> bool) -> Option<String> {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = text.split(newline).collect();

    let mut kept_count = 0usize;
    let mut any_dropped = false;
    for line in &lines {
        if let Some(value) = mods_entry_value(line) {
            if drop(&value) {
                any_dropped = true;
            } else {
                kept_count += 1;
            }
        }
    }
    if !any_dropped {
        return None;
    }

    let mut next_index = 0usize;
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    for line in lines {
        match mods_entry_value(line) {
            Some(value) if drop(&value) => {
                // 被移除的行整行消失。
            }
            Some(value) => {
                out.push(format!("{}active_mods[{next_index}]: \"{value}\"", indent_of(line)));
                next_index += 1;
            }
            None if line.trim_start().starts_with("active_mods:") => {
                out.push(format!("{}active_mods: {kept_count}", indent_of(line)));
            }
            None => out.push(line.to_owned()),
        }
    }
    Some(out.join(newline))
}

// ---------------------------------------------------------------------------
// 路徑：個人檔案位置與最新存檔
// ---------------------------------------------------------------------------

/// 存檔所屬個人檔案的檔案路徑：
/// `profiles/<個人檔案>/save/<欄位>/game.sii` 對應
/// `profiles/<個人檔案>/profile.sii`。路徑太淺時回 `None`。
pub fn profile_of(save: &Path) -> Option<PathBuf> {
    let slot_dir = save.parent()?;
    let save_dir = slot_dir.parent()?;
    let profile_dir = save_dir.parent()?;
    Some(profile_dir.join("profile.sii"))
}

/// 遊戲最後寫入的存檔（任何個人檔案）：在遊戲文件資料夾，
/// 或已登入 Steam 帳戶的雲端資料夾（`steam_user` 是其在 Steam
/// `userdata` 下的資料夾，遊戲自己的子資料夾以 Steam app id
/// `steam_app` 命名）之中找最新的一個。
/// 這通常是正在玩的那份——除非遊戲載入了某個個人檔案後未再存檔
/// （該情況見 [`latest_of`]）。
pub fn latest(documents: &Path, steam_user: Option<&Path>, steam_app: &str) -> Option<PathBuf> {
    latest_of(documents, steam_user, steam_app, |_| true)
}

/// 同 [`latest`]，但只考慮資料夾名稱（個人檔案名的十六進位寫法）
/// 被 `profile` 接受的個人檔案。
pub fn latest_of(
    documents: &Path,
    steam_user: Option<&Path>,
    steam_app: &str,
    profile: impl Fn(&str) -> bool,
) -> Option<PathBuf> {
    // 搜尋根目錄的次序固定：本機兩處在前，Steam 雲端在後；
    // 修改時間相同時以較後找到者為準（max_by_key 取最後的最大值）。
    let mut roots = vec![documents.join("profiles"), documents.join("steam_profiles")];
    if let Some(user) = steam_user {
        roots.push(user.join(steam_app).join("remote").join("profiles"));
    }

    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for root in &roots {
        let Ok(profile_folders) = std::fs::read_dir(root) else {
            continue;
        };
        for folder in profile_folders.flatten() {
            let accepted = folder.file_name().to_str().is_some_and(&profile);
            if !accepted {
                continue;
            }
            let Ok(slots) = std::fs::read_dir(folder.path().join("save")) else {
                continue;
            };
            for slot in slots.flatten() {
                let candidate = slot.path().join("game.sii");
                let Ok(modified) = std::fs::metadata(&candidate).and_then(|meta| meta.modified())
                else {
                    continue;
                };
                // 用 >= 令同時間者後到居上，與 max_by_key 語意一致。
                if newest.as_ref().map_or(true, |(best, _)| modified >= *best) {
                    newest = Some((modified, candidate));
                }
            }
        }
    }
    newest.map(|(_, path)| path)
}

// ---------------------------------------------------------------------------
// 測試
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::string_to_token;

    /// 測試用的二進位串流組裝器：逐段 append，省去手算偏移。
    struct Builder(Vec<u8>);

    impl Builder {
        fn binary(version: u32) -> Self {
            let mut b = Builder(b"BSII".to_vec());
            b.u32(version);
            b
        }
        fn u32(&mut self, v: u32) -> &mut Self {
            self.0.extend(v.to_le_bytes());
            self
        }
        fn u16(&mut self, v: u16) -> &mut Self {
            self.0.extend(v.to_le_bytes());
            self
        }
        fn u64(&mut self, v: u64) -> &mut Self {
            self.0.extend(v.to_le_bytes());
            self
        }
        fn f32(&mut self, v: f32) -> &mut Self {
            self.0.extend(v.to_le_bytes());
            self
        }
        fn byte(&mut self, v: u8) -> &mut Self {
            self.0.push(v);
            self
        }
        fn text(&mut self, s: &str) -> &mut Self {
            self.u32(s.len() as u32);
            self.0.extend(s.as_bytes());
            self
        }
        /// 結構定義區塊：編號、名稱、欄位表（型別、名稱、序數表）。
        fn define(&mut self, id: u32, name: &str, fields: &[(u32, &str, &[(u32, &str)])]) -> &mut Self {
            self.u32(0).byte(1).u32(id).text(name);
            for (kind, field, ordinals) in fields {
                self.u32(*kind).text(field);
                if *kind == ORDINAL {
                    self.u32(ordinals.len() as u32);
                    for (value, label) in *ordinals {
                        self.u32(*value).text(label);
                    }
                }
            }
            self.u32(0)
        }
        fn end(&mut self) -> Vec<u8> {
            self.u32(0).byte(0);
            std::mem::take(&mut self.0)
        }
    }

    /// 以遊戲同樣的 XOR 把文字擾碼（種子 0x50），供解擾測試。
    fn scrambled(text: &[u8]) -> Vec<u8> {
        let mut data = b"3nK\x01\x00\x50".to_vec();
        data.extend(text.iter().enumerate().map(|(place, &byte)| {
            let x = 0x50u8.wrapping_add(place as u8);
            byte ^ ((((x << 2) ^ !x) << 3) ^ x)
        }));
        data
    }

    #[test]
    fn reads_scrambled_text() {
        // 鑰匙首兩位元組是實測值 0x28、0x01（對應明文的 `Si`）。
        let text = b"SiiNunit\n{\nmod_package : .package_name\n{\n\tauthor: \"Someone\"\n}\n}\n";
        let data = scrambled(text);
        assert_eq!((data[6] ^ b'S', data[7] ^ b'i'), (0x28, 0x01));
        let units = read(&data).unwrap();
        assert_eq!(units[0].get("author"), Some("Someone"));
        assert!(matches!(read(b"3nK\x01\x00"), Err(SaveError::Truncated)));
        // 當文字取：擾碼的解擾，純文字的原樣。
        assert_eq!(&*super::text(&data).unwrap(), &text[..]);
        assert_eq!(&*super::text(text).unwrap(), &text[..]);
    }

    #[test]
    fn finds_the_newest_save_of_the_profile_asked_for() {
        // 兩個個人檔案的存檔：W 的比 Eren 的新（Eren 載入後未再存檔）。
        let root = std::env::temp_dir().join(format!("westplay-latest-of-{}", std::process::id()));
        let documents = root.join("documents");
        let save = |folder: &str, slot: &str| {
            let dir = documents.join("profiles").join(folder).join("save").join(slot);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("game.sii"), "x").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(30));
            dir.join("game.sii")
        };
        let eren = save("4572656E", "autosave");
        let w = save("57", "autosave");
        assert_eq!(latest(&documents, None, "227300"), Some(w.clone()));
        // Steam 雲端（已登入帳戶、遊戲自己的 app id 下）：ATS（270880）的更新，
        // 不算 ETS2 的。
        let user = root.join("userdata").join("1");
        let cloud = user.join("270880").join("remote").join("profiles").join("41").join("save").join("1");
        std::fs::create_dir_all(&cloud).unwrap();
        std::fs::write(cloud.join("game.sii"), "x").unwrap();
        assert_eq!(latest(&documents, Some(&user), "270880"), Some(cloud.join("game.sii")));
        assert_eq!(latest(&documents, Some(&user), "227300"), Some(w.clone()));
        // 另一帳戶的更新，但不是已登入者的，不取。
        let other = root.join("userdata").join("2").join("227300").join("remote").join("profiles").join("42");
        std::fs::create_dir_all(other.join("save").join("1")).unwrap();
        std::fs::write(other.join("save").join("1").join("game.sii"), "x").unwrap();
        assert_eq!(latest(&documents, Some(&user), "227300"), Some(w));
        assert_eq!(latest_of(&documents, None, "227300", |folder| folder == "4572656E"), Some(eren));
        assert_eq!(latest_of(&documents, None, "227300", |folder| folder == "00"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 二進位個人檔案：`user_profile { profile_name, active_mods[], cached_experience }`，
    /// 照遊戲寫法組裝。
    fn binary_profile(mods: &[&str]) -> Vec<u8> {
        let mut b = Builder::binary(3);
        b.define(
            4,
            "user_profile",
            &[(0x01, "profile_name", &[]), (0x02, "active_mods", &[]), (0x05, "cached_experience", &[])],
        );
        b.u32(4).byte(0xFF).u64(0x1234_5678_9abc_def0);
        b.text("Western");
        b.u32(mods.len() as u32);
        for m in mods {
            b.text(m);
        }
        b.f32(1234.567);
        b.end()
    }

    fn westplay(entry: &str) -> bool {
        entry.split('|').next() == Some("westplay")
    }

    /// 移除模組後其餘逐位元組不變；沒列出的檔案原封不動（回 None）。
    #[test]
    fn takes_a_mod_out_of_a_binary_profile_and_nothing_else() {
        let before = binary_profile(&["promods|ProMods", "westplay|WestPlay", "rta|Real Traffic"]);
        let after = without_mods(&before, westplay).unwrap().expect("changed");
        assert_eq!(after, binary_profile(&["promods|ProMods", "rta|Real Traffic"]));
        let units = read(&after).unwrap();
        assert_eq!(active_mods(&units), ["promods|ProMods", "rta|Real Traffic"]);
        assert_eq!(units[0].get("cached_experience"), read(&before).unwrap()[0].get("cached_experience"));
        assert_eq!(without_mods(&after, westplay).unwrap(), None);
        assert_eq!(without_mods(&binary_profile(&[]), westplay).unwrap(), None);
        assert_eq!(without_mods(&binary_profile(&["westplay|WestPlay"]), westplay).unwrap(), Some(binary_profile(&[])));
    }

    #[test]
    fn takes_a_mod_out_of_a_text_profile_numbering_the_rest_again() {
        let before = "SiiNunit\r\n{\r\nuser_profile : _nameless.1 {\r\n profile_name: Western\r\n active_mods: 3\r\n \
             active_mods[0]: \"promods|ProMods\"\r\n active_mods[1]: \"westplay|WestPlay\"\r\n \
             active_mods[2]: \"rta|Real Traffic\"\r\n cached_experience: 12\r\n}\r\n\r\n}\r\n";
        let after = String::from_utf8(without_mods(before.as_bytes(), westplay).unwrap().unwrap()).unwrap();
        assert_eq!(
            after,
            "SiiNunit\r\n{\r\nuser_profile : _nameless.1 {\r\n profile_name: Western\r\n active_mods: 2\r\n \
             active_mods[0]: \"promods|ProMods\"\r\n active_mods[1]: \"rta|Real Traffic\"\r\n cached_experience: 12\r\n}\r\n\r\n}\r\n"
        );
        assert_eq!(without_mods(after.as_bytes(), westplay).unwrap(), None);
    }

    /// 二進位存檔：garage 結構（status、vehicles 陣列、size 序數）加 player，
    /// 照遊戲寫法組裝。
    fn binary_save() -> Vec<u8> {
        let mut b = Builder::binary(3);
        b.define(
            7,
            "garage",
            &[(0x27, "status", &[]), (0x3A, "vehicles", &[]), (ORDINAL, "size", &[(0, "tiny"), (2, "big")])],
        );
        // 兩個車庫：garage.calais（已買、兩輛車）、garage.dover（未買）。
        for (city, status, trucks) in [("calais", 2u32, 2u32), ("dover", 0, 0)] {
            b.u32(7).byte(2);
            b.u64(string_to_token("garage").unwrap());
            b.u64(string_to_token(city).unwrap());
            b.u32(status).u32(trucks);
            for i in 0..trucks {
                b.byte(0xFF).u64(0x1234_0000 + u64::from(i));
            }
            b.u32(if status == 0 { 0 } else { 2 });
        }
        b.define(8, "player", &[(0x03, "hq_city", &[])]);
        b.u32(8).byte(0xFF).u64(1);
        b.u64(string_to_token("calais").unwrap());
        b.end()
    }

    /// 把 `inner` 照遊戲方式加密（`ScsC`）：zlib 打包、AES-256-CBC，
    /// 前置 HMAC（不驗證，此處填零）、IV 與解包大小。
    pub(crate) fn encrypted(inner: &[u8]) -> Vec<u8> {
        use aes::cipher::BlockEncryptMut;
        use std::io::Write;
        let mut packer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        packer.write_all(inner).unwrap();
        let packed = packer.finish().unwrap();
        let iv = [7u8; 16];
        let mut body = packed.clone();
        body.resize(packed.len() + 16, 0);
        let sealed = cbc::Encryptor::<aes::Aes256>::new(&KEY.into(), &iv.into())
            .encrypt_padded_mut::<Pkcs7>(&mut body, packed.len())
            .unwrap()
            .to_vec();
        let mut data = b"ScsC".to_vec();
        data.extend([0u8; 32]);
        data.extend(iv);
        data.extend((inner.len() as u32).to_le_bytes());
        data.extend(sealed);
        data
    }

    /// 定義檔不論哪種寫法都讀得懂：文字、擾碼、二進位、加密（包文字或二進位）；
    /// 壞掉的回錯誤，不當文字矇混。
    #[test]
    fn reads_definitions_however_theyre_written() {
        let text = b"SiiNunit\n{\nroad_look : road.a\n{\n\tname: \"A\"\n}\n}\n";
        let as_text = |sii: Sii| match sii {
            Sii::Text(text) => text.into_owned(),
            Sii::Units(_) => panic!("units"),
        };
        assert_eq!(as_text(definitions(text).unwrap()), text);
        assert_eq!(as_text(definitions(&encrypted(text)).unwrap()), text);
        assert_eq!(as_text(definitions(&scrambled(text)).unwrap()), text);
        for binary in [binary_save(), encrypted(&binary_save())] {
            let Sii::Units(units) = definitions(&binary).unwrap() else { panic!("text") };
            assert_eq!(units[0].name, "garage.calais");
        }
        let mut broken = encrypted(text);
        broken.truncate(70);
        assert!(definitions(&broken).is_err());
        assert!(definitions(b"BSII\x09\x00\x00\x00").is_err());
    }

    #[test]
    fn reads_a_binary_save_into_units() {
        let units = read(&binary_save()).unwrap();
        assert_eq!(units.len(), 3);
        assert_eq!((units[0].class.as_str(), units[0].name.as_str()), ("garage", "garage.calais"));
        assert_eq!(units[0].get("status"), Some("2"));
        assert_eq!(
            units[0].all("vehicles").collect::<Vec<_>>(),
            ["_nameless.0000.0000.1234.0000", "_nameless.0000.0000.1234.0001"]
        );
        assert_eq!(units[0].get("size"), Some("big"));
        assert_eq!(units[2].name, "_nameless.0000.0000.0000.0001");
    }

    #[test]
    fn finds_the_garages_the_player_owns() {
        let garages = garages(&read(&binary_save()).unwrap());
        assert_eq!(garages.owned.into_iter().collect::<Vec<_>>(), ["calais"]);
        assert_eq!(garages.headquarters.as_deref(), Some("calais"));
        // 文字存檔同樣讀法。
        let text =
            "SiiNunit\n{\ngarage : garage.berlin {\n status: 1\n}\nplayer : _nameless.1 {\n hq_city: berlin\n}\n}\n";
        let garages = super::garages(&read(text.as_bytes()).unwrap());
        assert_eq!((garages.owned.len(), garages.headquarters.as_deref()), (1, Some("berlin")));
    }

    #[test]
    fn lists_a_profiles_mods_and_finds_it_from_a_save() {
        let text = "SiiNunit\n{\nuser_profile : _nameless.1 {\n active_mods: 2\n active_mods[0]: \"a|Mod A\"\n active_mods[1]: \"b|Mod B\"\n}\n}\n";
        let mods = active_mods(&read(text.as_bytes()).unwrap());
        // 文字檔案先列總數，那不是模組。
        assert_eq!(mods, ["a|Mod A", "b|Mod B"]);
        let save = Path::new("profiles/57/save/autosave/game.sii");
        assert_eq!(profile_of(save), Some(PathBuf::from("profiles/57/profile.sii")));
    }

    #[test]
    fn refuses_what_isnt_a_save() {
        assert!(matches!(read(b"PNG?"), Err(SaveError::UnknownFormat)));
        let mut truncated = binary_save();
        truncated.truncate(40);
        assert!(matches!(read(&truncated), Err(SaveError::Truncated)));
    }

    // -----------------------------------------------------------------------
    // 差分測試：以獨立組裝的輸入釘住重寫前後的行為邊界
    // -----------------------------------------------------------------------

    #[test]
    fn error_messages_stay_exact() {
        assert_eq!(SaveError::UnknownFormat.to_string(), "not a save game");
        assert_eq!(SaveError::Undecryptable.to_string(), "doesn't decrypt");
        assert_eq!(SaveError::UnsupportedVersion(9).to_string(), "binary SII version 9 isn't read");
        assert_eq!(SaveError::UnknownValueType(0x3f).to_string(), "unknown value type 0x3f");
        assert_eq!(SaveError::UnknownStructure(12).to_string(), "a unit of undefined structure 12");
        assert_eq!(SaveError::Truncated.to_string(), "ends early");
        assert_eq!(SaveError::TooLarge.to_string(), "unpacks to more than 1 GiB");
    }

    #[test]
    fn shell_dispatch_edges() {
        // 不足四位元組、空檔：存檔拒收，定義檔當文字，文字原樣借出。
        for data in [&b""[..], b"BS", b"Scs"] {
            assert!(matches!(read(data), Err(SaveError::UnknownFormat)));
            assert!(matches!(definitions(data), Ok(Sii::Text(_))));
            assert!(matches!(super::text(data), Ok(Cow::Borrowed(_))));
            assert!(matches!(without_mods(data, |_| true), Err(SaveError::UnknownFormat)));
        }
        // text() 不拆加密殼；without_mods() 不收擾碼殼。
        let sealed = encrypted(b"SiiNunit\n{}\n");
        assert!(matches!(super::text(&sealed), Ok(Cow::Borrowed(_))));
        assert!(matches!(without_mods(&scrambled(b"SiiNunit\n"), |_| true), Err(SaveError::UnknownFormat)));
        // 加密殼截斷在檔頭內：Truncated；密文損壞：Undecryptable。
        assert!(matches!(read(b"ScsC"), Err(SaveError::Truncated)));
        let mut corrupt = sealed.clone();
        corrupt.truncate(64); // 密文不足一整個區塊，必定解不開
        assert!(matches!(read(&corrupt), Err(SaveError::Undecryptable)));
        // 擾碼缺種子位元組：Truncated（三種入口一致）。
        assert!(matches!(super::text(b"3nK\x01\x00"), Err(SaveError::Truncated)));
        assert!(matches!(definitions(b"3nK\x01"), Err(SaveError::Truncated)));
    }

    #[test]
    fn binary_rejects_bad_version_structure_and_type() {
        for version in [0u32, 4, 99] {
            let data = Builder::binary(version).end();
            assert!(matches!(read(&data), Err(SaveError::UnsupportedVersion(v)) if v == version));
            assert!(matches!(without_mods(&data, |_| true), Err(SaveError::UnsupportedVersion(_))));
        }
        // 引用未定義結構。
        let mut b = Builder::binary(3);
        b.u32(42);
        assert!(matches!(read(&b.end()), Err(SaveError::UnknownStructure(42))));
        // 不認識的值型別（含序數的假陣列版 0x38、0x2F 的假陣列版 0x30）。
        for kind in [0x38u32, 0x30, 0x7F] {
            let mut b = Builder::binary(3);
            b.define(1, "thing", &[(kind, "field", &[])]);
            b.u32(1).byte(0);
            assert!(
                matches!(read(&b.end()), Err(SaveError::UnknownValueType(k)) if k == kind),
                "kind {kind:#x}"
            );
        }
        // 空串流（只有結束標記）讀出零單位；結構重定義以後者為準。
        assert_eq!(read(&Builder::binary(1).end()).unwrap().len(), 0);
        let mut b = Builder::binary(2);
        b.define(5, "old_name", &[]);
        b.define(5, "new_name", &[]);
        b.u32(5).byte(0);
        let units = read(&b.end()).unwrap();
        assert_eq!((units[0].class.as_str(), units[0].name.as_str()), ("new_name", "null"));
    }

    /// 一次覆蓋全部純量型別、陣列、序數回退與三種識別碼寫法；
    /// 位置型別 0x19 依版本讀七或八個浮點，兩版各驗一次。
    #[test]
    fn binary_decodes_every_value_kind() {
        for (version, placement_floats) in [(1u32, 7usize), (2, 8), (3, 8)] {
            let mut b = Builder::binary(version);
            b.define(
                9,
                "kitchen_sink",
                &[
                    (0x01, "s", &[]),
                    (0x03, "tok", &[]),
                    (0x05, "f", &[]),
                    (0x07, "f2", &[]),
                    (0x09, "f3", &[]),
                    (0x11, "i3", &[]),
                    (0x17, "f4", &[]),
                    (0x19, "placement", &[]),
                    (0x25, "i32v", &[]),
                    (0x27, "u32v", &[]),
                    (0x2B, "u16v", &[]),
                    (0x2F, "u32w", &[]),
                    (0x31, "i64v", &[]),
                    (0x33, "u64v", &[]),
                    (0x35, "flag", &[]),
                    (ORDINAL, "ord", &[(1, "one")]),
                    (0x39, "link_a", &[]),
                    (0x3B, "link_b", &[]),
                    (0x3D, "link_c", &[]),
                    (0x06, "floats", &[]),
                    (0x26, "ints", &[]),
                    (0x36, "flags", &[]),
                ],
            );
            b.u32(9).byte(0); // 單位名 null
            b.text("hello");
            b.u64(string_to_token("calais").unwrap());
            b.f32(1.5);
            b.f32(1.5).f32(2.0);
            b.f32(1.0).f32(2.0).f32(3.0);
            b.u32((-1i32) as u32).u32(0).u32(7);
            b.f32(0.5).f32(0.25).f32(0.125).f32(1.0);
            for i in 0..placement_floats {
                b.f32(i as f32);
            }
            b.u32((-42i32) as u32).u32(42).u16(513).u32(43);
            b.u64((-9i64) as u64).u64(9);
            b.byte(2); // 非零即 true
            b.u32(7); // 序數表沒有 7，回退數字
            b.byte(0); // link_a: null
            b.byte(0xFF).u64(0x0001_0002_0003_0004); // link_b: 無名
            b.byte(1).u64(string_to_token("dover").unwrap()); // link_c: 單 token
            b.u32(2).f32(0.5).f32(0.25);
            b.u32(0); // 空陣列
            b.u32(3).byte(1).byte(0).byte(9);
            let units = read(&b.end()).unwrap();
            let unit = &units[0];
            assert_eq!(unit.name, "null");
            assert_eq!(unit.get("s"), Some("hello"));
            assert_eq!(unit.get("tok"), Some("calais"));
            assert_eq!(unit.get("f"), Some("1.5"));
            assert_eq!(unit.get("f2"), Some("(1.5, 2)"));
            assert_eq!(unit.get("f3"), Some("(1, 2, 3)"));
            assert_eq!(unit.get("i3"), Some("(-1, 0, 7)"));
            assert_eq!(unit.get("f4"), Some("(0.5, 0.25, 0.125, 1)"));
            let placement = if placement_floats == 7 {
                "(0, 1, 2, 3, 4, 5, 6)"
            } else {
                "(0, 1, 2, 3, 4, 5, 6, 7)"
            };
            assert_eq!(unit.get("placement"), Some(placement), "version {version}");
            assert_eq!(unit.get("i32v"), Some("-42"));
            assert_eq!(unit.get("u32v"), Some("42"));
            assert_eq!(unit.get("u16v"), Some("513"));
            assert_eq!(unit.get("u32w"), Some("43"));
            assert_eq!(unit.get("i64v"), Some("-9"));
            assert_eq!(unit.get("u64v"), Some("9"));
            assert_eq!(unit.get("flag"), Some("true"));
            assert_eq!(unit.get("ord"), Some("7"));
            assert_eq!(unit.get("link_a"), Some("null"));
            assert_eq!(unit.get("link_b"), Some("_nameless.0001.0002.0003.0004"));
            assert_eq!(unit.get("link_c"), Some("dover"));
            assert_eq!(unit.all("floats").collect::<Vec<_>>(), ["0.5", "0.25"]);
            assert_eq!(unit.all("ints").count(), 0);
            assert_eq!(unit.all("flags").collect::<Vec<_>>(), ["true", "false", "true"]);
        }
    }

    #[test]
    fn garages_and_mods_edges() {
        let unit = |class: &str, name: &str, attrs: &[(&str, &str)]| Unit {
            class: class.to_owned(),
            name: name.to_owned(),
            attributes: attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        };
        let units = vec![
            unit("garage", "garage.calais", &[("status", "2")]),
            unit("garage", "garage.calais", &[("status", "1")]), // 重複城市只計一次
            unit("garage", "garage.dover", &[("status", "0")]),  // 未買
            unit("garage", "garage.ram", &[]),                   // 無 status
            unit("garage", "other.place", &[("status", "3")]),   // 名稱不合前綴
            unit("player", "_nameless.1", &[("hq_city", "null")]),
            unit("player", "_nameless.2", &[("hq_city", "calais")]), // 只認第一個 player
            unit("user_profile", "_nameless.3", &[("active_mods", "2"), ("active_mods", "a|A")]),
            unit("user_profile", "_nameless.4", &[("active_mods", "b|B")]),
            unit("other", "_nameless.5", &[("active_mods", "c|C")]),
        ];
        let result = garages(&units);
        assert_eq!(result.owned.into_iter().collect::<Vec<_>>(), ["calais"]);
        assert_eq!(result.headquarters, None);
        assert_eq!(active_mods(&units), ["a|A", "b|B"]);
        assert_eq!(garages(&[]), Garages::default());
        assert!(active_mods(&[]).is_empty());
    }

    #[test]
    fn without_mods_edges() {
        // 文字版 LF 換行、[] 寫法與縮排保留；總數行跟著改。
        let text = "SiiNunit\n{\nuser_profile : _nameless.1 {\n\tactive_mods: 2\n\tactive_mods[]: \"westplay|W\"\n\tactive_mods[]: \"a|A\"\n}\n}\n";
        let after = String::from_utf8(without_mods(text.as_bytes(), westplay).unwrap().unwrap()).unwrap();
        assert_eq!(
            after,
            "SiiNunit\n{\nuser_profile : _nameless.1 {\n\tactive_mods: 1\n\tactive_mods[0]: \"a|A\"\n}\n}\n"
        );
        // 加密包文字、二進位皆可移除；加密包二進位結果與直接二進位相同。
        let sealed_text = encrypted(text.as_bytes());
        assert_eq!(
            without_mods(&sealed_text, westplay).unwrap(),
            without_mods(text.as_bytes(), westplay).unwrap()
        );
        let profile = binary_profile(&["westplay|W", "a|A"]);
        assert_eq!(
            without_mods(&encrypted(&profile), westplay).unwrap(),
            without_mods(&profile, westplay).unwrap()
        );
        // 二進位：active_mods 不是字串陣列型別時不視作列表（回 None 而非錯誤）；
        // 非 user_profile 的同名欄位亦然。
        let mut b = Builder::binary(3);
        b.define(1, "user_profile", &[(0x01, "active_mods", &[])]);
        b.u32(1).byte(0).text("westplay|W");
        assert_eq!(without_mods(&b.end(), westplay).unwrap(), None);
        let mut b = Builder::binary(3);
        b.define(1, "something_else", &[(0x02, "active_mods", &[])]);
        b.u32(1).byte(0).u32(1).text("westplay|W");
        assert_eq!(without_mods(&b.end(), westplay).unwrap(), None);
        // 全部移除後個數歸零且檔案仍讀得懂。
        let emptied = without_mods(&binary_profile(&["westplay|W"]), |_| true).unwrap().unwrap();
        assert!(active_mods(&read(&emptied).unwrap()).is_empty());
    }

    #[test]
    fn profile_of_shallow_paths() {
        assert_eq!(profile_of(Path::new("game.sii")), None);
        // 三層 parent 恰好走到空路徑時，join 出相對的 profile.sii（與原行為一致）。
        assert_eq!(
            profile_of(Path::new("save/autosave/game.sii")),
            Some(PathBuf::from("profile.sii"))
        );
        assert_eq!(
            profile_of(Path::new("57/save/autosave/game.sii")),
            Some(PathBuf::from("57/profile.sii"))
        );
        // 不存在的文件資料夾：latest 回 None，不慌。
        let nowhere = std::env::temp_dir().join("westplay-no-such-documents-xyz");
        assert_eq!(latest(&nowhere, None, "227300"), None);
        assert_eq!(latest_of(&nowhere, Some(&nowhere), "227300", |_| false), None);
    }
}
