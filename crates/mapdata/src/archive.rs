//! 遊戲封存檔（`.scs`，即 HashFS）的唯讀解析。
//!
//! HashFS 不存路徑字串：每個檔案與目錄以其路徑的雜湊值（見 [`crate::cityhash`]）
//! 在索引中登記，查檔就是把路徑雜湊後查表；目錄條目的內容則列出子項名字。
//! 本模組讀三種封裝：
//!
//! - HashFS 第 2 版：遊戲 1.50 起的格式，索引與中繼資料都以 zlib 壓縮存放。
//! - HashFS 第 1 版：較舊模組的格式，索引未壓縮；帶鹽（salt）混淆路徑者亦在此版支援。
//! - zip：不少模組以 zip 打包卻冠上 `.scs` 之名（或直接用 `.zip`），
//!   條目同樣按路徑雜湊登記，目錄由路徑推導。
//!
//! 格式佈局的要點（欄位皆小端序）：
//!
//! - 鹽：封存帶鹽時，路徑雜湊前先把鹽的十進位文字接在路徑之前，
//!   例如 `"32529" + "def"`。此規律是在某地圖模組的第 1 版封存上驗證出來的
//!   （根目錄與各檔案皆如此找到）；第 2 版帶鹽者從未見過，無從驗證，故不支援。
//! - 檔頭：`SCS#`、版本（u16）、鹽（u16）、雜湊法（`CITY`）、條目數（u32）。
//!   其後第 1 版接索引表偏移（u32）；第 2 版接索引表壓縮大小（u32）、
//!   中繼資料字數與壓縮大小（各 u32）、兩者的偏移（各 u64）。
//! - 第 1 版索引條目（32 位元組）：雜湊、資料偏移（u64）、旗標（u32：1 為目錄、
//!   2 為 zlib 壓縮）、CRC、原大小與存放大小（各 u32）。
//! - 第 2 版索引條目（16 位元組）：雜湊、首個中繼資料字的位置（u32）與字數（u16）、
//!   旗標（u16：1 為目錄）。每個中繼資料字的高位元組是種類，其餘位元是該種類
//!   記錄的起始位置（以字計）。普通檔案與目錄的記錄佔四個字：
//!   存放大小（28 位元）連壓縮法（4 位元：0 無、1 zlib、3 GDeflate，
//!   見 [`crate::gdeflate`]）、原大小（28 位元）、一個未用字、偏移除以 16。
//!   紋理（`.tobj`）另有圖像記錄（種類 1：寬減一與高減一，各 u16；其後一字中
//!   位元 0..4 為 mip 層數減一、4..12 為 DXGI 格式、20..24 為列對齊位元組數的 log2），
//!   像素則放在與普通檔案同佈局的記錄裡：最高層（種類 0x82）、
//!   次層（0x83，如有）、其餘各層合併的尾段（0x84；單層紋理的全部像素都在尾段）。
//!   每列按對齊補齊，末列除外。
//! - 目錄內容：第 1 版是文字，一行一個名字，子目錄以 `*` 開頭；
//!   第 2 版先是子項數（u32），繼而每個名字的長度（u8），最後是名字本身，
//!   子目錄以 `/` 開頭。
//! - zip：中央目錄（由檔尾的目錄結束記錄定位）列出每個檔案及其本地檔頭位置，
//!   資料緊隨本地檔頭之後，存放方式為原樣或 deflate。
//!   加密條目與 ZIP64 封存不讀。
//!
//! 佈局知識源自 ts-map 的讀取器（MIT，見 THIRD_PARTY_NOTICES.md）。
//!
//! 效能約定：開啟時只讀索引，內容按需以定位讀取（不移動共用游標）逐條取出，
//! 故同一封存可被多條執行緒同時讀，配合上層流水線分層並行；
//! 解壓緩衝按實際輸出逐步擴大，索引宣稱的大小再誇張也不預先配置。

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::cityhash::city_hash64;
use crate::gdeflate;
use crate::reader::{OutOfBounds, Reader};
use crate::texture::Texture;

// ---------------------------------------------------------------------------
// 路徑雜湊
// ---------------------------------------------------------------------------

/// 路徑在索引中的位置：去掉首尾斜線後的路徑雜湊（根目錄是空字串）。
pub fn path_hash(path: &str) -> u64 {
    salted_path_hash(path, 0)
}

/// 帶鹽封存中的路徑雜湊（鹽為 0 即無鹽）：鹽的十進位文字接在路徑之前再雜湊。
pub fn salted_path_hash(path: &str, salt: u16) -> u64 {
    let trimmed = path.trim_start_matches('/').trim_end_matches('/');
    if salt == 0 {
        city_hash64(trimmed.as_bytes())
    } else {
        city_hash64(format!("{salt}{trimmed}").as_bytes())
    }
}

// ---------------------------------------------------------------------------
// 索引條目的內部表示
// ---------------------------------------------------------------------------

/// 一段存放在封存內的資料：位置、存放大小、解開後大小與壓縮法。
#[derive(Clone, Copy, Debug)]
struct Blob {
    offset: u64,
    size: u32,
    stored: u32,
    codec: Codec,
}

/// [`Blob`] 的壓縮法。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Codec {
    /// 原樣存放。
    Plain,
    /// zlib 串流（HashFS 兩版皆用）。
    Zlib,
    /// 第 2 版的另一種方法，多用於紋理。
    GDeflate,
    /// zip 原樣存放：`offset` 指向本地檔頭，資料在其後。
    ZipPlain,
    /// zip 的 deflate：同上，但資料是無 zlib 檔頭的裸串流。
    ZipDeflate,
    /// 不認識的方法編號（zip 的編號有 16 位元，完整保留不截斷）。
    Unknown(u16),
}

/// 一個索引條目實際裝的是甚麼。
#[derive(Clone, Copy, Debug)]
enum Payload {
    /// 普通檔案或目錄的內容。
    Bytes(Blob),
    /// 紋理：尺寸、mip 層數、DXGI 格式、列對齊（位元組），以及像素所在。
    Texture {
        width: u32,
        height: u32,
        mips: u32,
        format: u32,
        row_alignment: usize,
        pixels: Blob,
        /// 最高層若與尾段分開存放，記在此處。
        top: Option<Blob>,
    },
    /// 其他東西（音效取樣、未支援分段方式的紋理等）：記下其中繼資料種類。
    Other(u8),
}

#[derive(Clone, Copy, Debug)]
struct IndexEntry {
    directory: bool,
    payload: Payload,
}

/// 紋理最高層的原始資料（見 [`Archive::read_texture_top`]）：
/// 尺寸、DXGI 格式、列對齊（位元組；區塊壓縮紋理的「列」是區塊列）與位元組本身。
#[derive(Clone, Debug)]
pub struct RawTexture {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub row_alignment: usize,
    pub data: Vec<u8>,
}

/// 索引所宣稱的條目大小（見 [`Archive::entry_sizes`]）。
#[derive(Clone, Copy, Debug)]
pub struct EntrySize {
    pub hash: u64,
    /// 存放大小（壓縮後），與解開後大小。
    pub stored: u32,
    pub size: u32,
    pub texture: bool,
    /// 原樣存放、未經壓縮（此時兩個大小理應相等）。
    pub plain: bool,
}

/// 一個目錄的子項。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub files: Vec<String>,
    pub dirs: Vec<String>,
}

// ---------------------------------------------------------------------------
// 錯誤
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum ArchiveError {
    Io(io::Error),
    /// 不是 HashFS 封存（例如 zip 打包的模組也非此類時的兜底）。
    NotHashFs,
    UnsupportedVersion(u16),
    /// 帶鹽的第 2 版封存：從未見過，無從驗證其雜湊方式。
    Salted(u16),
    UnknownHashMethod([u8; 4]),
    /// 封存自身的表格對不上。
    Corrupt(&'static str),
    OutOfBounds(OutOfBounds),
    /// 本讀取器解不開的條目。
    Unsupported { hash: u64, what: String },
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::NotHashFs => write!(f, "neither a HashFS archive nor a zip"),
            Self::UnsupportedVersion(version) => write!(f, "HashFS version {version} (1 and 2 are read)"),
            Self::Salted(salt) => write!(f, "salted archive ({salt}), not supported"),
            Self::UnknownHashMethod(method) => {
                write!(f, "hash method {:?}", String::from_utf8_lossy(method))
            }
            Self::Corrupt(what) => write!(f, "corrupt archive: {what}"),
            Self::OutOfBounds(error) => write!(f, "corrupt archive: {error}"),
            Self::Unsupported { hash, what } => write!(f, "entry {hash:016x}: {what}"),
        }
    }
}

impl std::error::Error for ArchiveError {}

impl From<io::Error> for ArchiveError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<OutOfBounds> for ArchiveError {
    fn from(error: OutOfBounds) -> Self {
        Self::OutOfBounds(error)
    }
}

// ---------------------------------------------------------------------------
// 格式常數
// ---------------------------------------------------------------------------

const MAGIC: &[u8; 4] = b"SCS#";
const HASH_METHOD: &[u8; 4] = b"CITY";
const V1_ENTRY_SIZE: usize = 0x20;
const V2_ENTRY_SIZE: usize = 0x10;

/// 第 2 版中繼資料的種類（中繼資料字的高位元組）。
const IMAGE: u8 = 0x01;
const PLAIN: u8 = 0x80;
const DIRECTORY: u8 = 0x81;
const MIP_0: u8 = 0x82;
const MIP_TAIL: u8 = 0x84;

// ---------------------------------------------------------------------------
// 封存本體
// ---------------------------------------------------------------------------

pub struct Archive {
    path: PathBuf,
    file: File,
    /// 開啟當刻的檔案長度：條目讀取以此為界核對，
    /// 不必每次讀取都向作業系統查詢。
    length: u64,
    /// HashFS 版本（1 或 2）；zip 為 0。
    version: u16,
    salt: u16,
    entries: HashMap<u64, IndexEntry>,
    /// zip 的目錄清單（HashFS 把目錄本身存成條目，不需此表）。
    listings: HashMap<u64, Listing>,
}

impl Archive {
    /// 開啟封存並讀入索引；內容留待查詢時才讀。
    ///
    /// 判定次序：先看檔頭是否 zip 簽名，是則按 zip 解析；
    /// 否則按 HashFS 檔頭逐欄核對——魔數、雜湊法、帶鹽限制——
    /// 任一不合即報相應錯誤，不猜測。
    pub fn open(path: &Path) -> Result<Self, ArchiveError> {
        let file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut head = [0u8; 0x2C];
        let got = read_up_to(&file, 0, &mut head)?;
        let head = &head[..got];

        if head.starts_with(ZIP_LOCAL) || head.starts_with(ZIP_EMPTY) {
            let (entries, listings) = zip_entries(&file)?;
            return Ok(Self::assemble(path, file, length, 0, 0, entries, listings));
        }

        let mut r = Reader::new(head);
        if r.bytes(4)? != MAGIC {
            return Err(ArchiveError::NotHashFs);
        }
        let version = r.u16()?;
        let salt = r.u16()?;
        let method: [u8; 4] = r.bytes(4)?.try_into().unwrap();
        if &method != HASH_METHOD {
            return Err(ArchiveError::UnknownHashMethod(method));
        }
        if salt != 0 && version != 1 {
            return Err(ArchiveError::Salted(salt));
        }
        let count = r.u32()? as usize;
        let entries = match version {
            1 => {
                let table_offset = r.u32()?;
                let table = read_exact(&file, table_offset.into(), count * V1_ENTRY_SIZE)?;
                v1_entries(&table, count)?
            }
            2 => {
                let table_packed = r.u32()? as usize;
                let metadata_words = r.u32()? as usize;
                let metadata_packed = r.u32()? as usize;
                let table_offset = r.u64()?;
                let metadata_offset = r.u64()?;
                let table = inflate(&read_exact(&file, table_offset, table_packed)?, count * V2_ENTRY_SIZE)
                    .ok_or(ArchiveError::Corrupt("entry table doesn't unpack"))?;
                let metadata =
                    inflate(&read_exact(&file, metadata_offset, metadata_packed)?, metadata_words * 4)
                        .ok_or(ArchiveError::Corrupt("metadata doesn't unpack"))?;
                v2_entries(&table, count, &metadata)?
            }
            other => return Err(ArchiveError::UnsupportedVersion(other)),
        };
        Ok(Self::assemble(path, file, length, version, salt, entries, HashMap::new()))
    }

    fn assemble(
        path: &Path,
        file: File,
        length: u64,
        version: u16,
        salt: u16,
        entries: HashMap<u64, IndexEntry>,
        listings: HashMap<u64, Listing>,
    ) -> Self {
        Self { path: path.to_owned(), file, length, version, salt, entries, listings }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 每個普通條目在索引中宣稱的路徑雜湊、存放大小與解開後大小
    /// （紋理計其像素，最高層分開存放者計最高層），供量測之用
    /// （`examples/entry_sizes`）。目錄與無法歸類的條目不列入。
    pub fn entry_sizes(&self) -> Vec<EntrySize> {
        let mut sizes = Vec::new();
        for (&hash, entry) in &self.entries {
            if entry.directory {
                continue;
            }
            let (blob, texture) = match entry.payload {
                Payload::Bytes(blob) => (blob, false),
                Payload::Texture { pixels, top, .. } => (top.unwrap_or(pixels), true),
                Payload::Other(_) => continue,
            };
            sizes.push(EntrySize {
                hash,
                stored: blob.stored,
                size: blob.size,
                texture,
                plain: matches!(blob.codec, Codec::Plain | Codec::ZipPlain),
            });
        }
        sizes
    }

    /// 路徑在本封存中的雜湊（計入其鹽，如有）。
    fn hash(&self, path: &str) -> u64 {
        salted_path_hash(path, self.salt)
    }

    /// 按路徑找條目，連同其雜湊一併交回（錯誤訊息要用）。
    fn lookup(&self, path: &str) -> Option<(u64, &IndexEntry)> {
        let hash = self.hash(path);
        self.entries.get(&hash).map(|entry| (hash, entry))
    }

    /// 封存內是否有此路徑的條目（檔案或目錄皆算）。
    pub fn contains(&self, path: &str) -> bool {
        self.entries.contains_key(&self.hash(path))
    }

    /// 檔案內容；封存內沒有此路徑的檔案（或該路徑是目錄）則為 `None`。
    pub fn read(&self, path: &str) -> Result<Option<Vec<u8>>, ArchiveError> {
        match self.lookup(path) {
            Some((hash, entry)) if !entry.directory => self.contents(hash, entry).map(Some),
            _ => Ok(None),
        }
    }

    /// 紋理圖像（`.tobj` 路徑）；沒有此路徑的條目則為 `None`，
    /// 條目存在但不是單層紋理則報錯說明。
    pub fn read_texture(&self, path: &str) -> Result<Option<Texture>, ArchiveError> {
        let Some((hash, entry)) = self.lookup(path) else { return Ok(None) };
        let refuse = |what: String| ArchiveError::Unsupported { hash, what };
        match entry.payload {
            Payload::Texture { width, height, mips: 1, format, row_alignment, pixels, .. } => {
                let data = self.unpack(hash, pixels)?;
                let pitch = (width as usize * 4).next_multiple_of(row_alignment);
                Texture::from_pixels(width, height, format, &data, Some(pitch)).map(Some).map_err(refuse)
            }
            Payload::Texture { mips, .. } => Err(refuse(format!("a texture of {mips} mips"))),
            _ => Err(refuse("not a texture".into())),
        }
    }

    /// 紋理最高層的原始資料（`.tobj` 路徑），不論其格式：
    /// 供在別處檢視區塊壓縮紋理之用（`examples/cab_model` 把它寫成 `.dds`）。
    /// 沒有此路徑的條目則為 `None`。
    pub fn read_texture_top(&self, path: &str) -> Result<Option<RawTexture>, ArchiveError> {
        let Some((hash, entry)) = self.lookup(path) else { return Ok(None) };
        match entry.payload {
            Payload::Texture { width, height, format, row_alignment, pixels, top, .. } => {
                let data = self.unpack(hash, top.unwrap_or(pixels))?;
                Ok(Some(RawTexture { width, height, format, row_alignment, data }))
            }
            _ => Err(ArchiveError::Unsupported { hash, what: "not a texture".into() }),
        }
    }

    /// 目錄的子項；封存內沒有此路徑的目錄則為 `None`。
    pub fn list(&self, path: &str) -> Result<Option<Listing>, ArchiveError> {
        if self.version == 0 {
            return Ok(self.listings.get(&self.hash(path)).cloned());
        }
        match self.lookup(path) {
            Some((hash, entry)) if entry.directory => {
                let data = self.contents(hash, entry)?;
                let listing = if self.version == 1 { v1_listing(&data) } else { v2_listing(&data)? };
                Ok(Some(listing))
            }
            _ => Ok(None),
        }
    }

    /// 條目的普通內容：紋理與無法歸類者在此拒絕，並說明其種類。
    fn contents(&self, hash: u64, entry: &IndexEntry) -> Result<Vec<u8>, ArchiveError> {
        match entry.payload {
            Payload::Bytes(blob) => self.unpack(hash, blob),
            Payload::Texture { .. } => Err(ArchiveError::Unsupported { hash, what: "a texture".into() }),
            Payload::Other(kind) => Err(ArchiveError::Unsupported {
                hash,
                what: format!("not a plain file (kind {kind:#04x})"),
            }),
        }
    }

    /// 取出一段存放資料並按其壓縮法解開。
    ///
    /// 邊界約定：存放與宣稱大小同為零者即空內容，不論壓縮法如何標示
    /// （受保護模組把清空的目錄標成壓縮，`/` 與 `/def` 皆然；
    /// 空無一物不是串流，遊戲亦按空目錄讀）。原樣存放而兩種大小不符者拒絕：
    /// 無從得知哪個才是內容長度（壓縮串流自有結尾，宣稱大小說謊可不理；
    /// 原樣存放則不然。實測 155 個封存逾百萬條目無一如此）。
    fn unpack(&self, hash: u64, blob: Blob) -> Result<Vec<u8>, ArchiveError> {
        let start = self.data_start(blob)?;
        if blob.stored == 0 && blob.size == 0 {
            return Ok(Vec::new());
        }
        if blob.stored as usize > MOST_ENTRY {
            return Err(ArchiveError::Corrupt(TOO_BIG));
        }
        let raw = read_exact_within(&self.file, self.length, start, blob.stored as usize)?;
        self.decode(hash, blob, raw)
    }

    /// 資料真正開始的位置：zip 條目的 `offset` 指向本地檔頭，
    /// 須跳過其固定部分、檔名與附加欄位（兩者長度因檔而異）；
    /// 其餘壓縮法的 `offset` 即資料位置。
    fn data_start(&self, blob: Blob) -> Result<u64, ArchiveError> {
        if !matches!(blob.codec, Codec::ZipPlain | Codec::ZipDeflate) {
            return Ok(blob.offset);
        }
        let header = read_exact_within(&self.file, self.length, blob.offset, ZIP_LOCAL_SIZE)?;
        if !header.starts_with(ZIP_LOCAL) {
            return Err(ArchiveError::Corrupt("zip entry without its local header"));
        }
        let mut lengths = Reader::new(&header[26..]);
        Ok(blob.offset + ZIP_LOCAL_SIZE as u64 + u64::from(lengths.u16()?) + u64::from(lengths.u16()?))
    }

    /// 把已讀入的存放位元組按壓縮法還原成內容。
    fn decode(&self, hash: u64, blob: Blob, raw: Vec<u8>) -> Result<Vec<u8>, ArchiveError> {
        let claimed = blob.size as usize;
        let decoded = match blob.codec {
            Codec::Plain if blob.size == blob.stored => return Ok(raw),
            Codec::Plain => return Err(ArchiveError::Corrupt("unpacked entry's sizes differ")),
            Codec::Zlib => unpack_stream(&raw, true, claimed),
            Codec::GDeflate => gdeflate::decompress(&raw, claimed)
                .ok_or(if claimed > MOST_ENTRY { TOO_BIG } else { "entry doesn't unpack to its size" }),
            Codec::ZipPlain if blob.size == blob.stored => return Ok(raw),
            Codec::ZipPlain => return Err(ArchiveError::Corrupt("stored zip entry's sizes differ")),
            Codec::ZipDeflate => unpack_stream(&raw, false, claimed),
            Codec::Unknown(method) => {
                return Err(ArchiveError::Unsupported {
                    hash,
                    what: format!("compression method {method}"),
                });
            }
        };
        decoded.map_err(ArchiveError::Corrupt)
    }
}

// ---------------------------------------------------------------------------
// zip 封裝
// ---------------------------------------------------------------------------

const ZIP_LOCAL: &[u8] = b"PK\x03\x04";
/// 空 zip 以目錄結束記錄開頭。
const ZIP_EMPTY: &[u8] = b"PK\x05\x06";
const ZIP_CENTRAL: &[u8] = b"PK\x01\x02";
const ZIP_END: &[u8] = b"PK\x05\x06";
/// 本地檔頭的固定部分，其後才是檔名與附加欄位。
const ZIP_LOCAL_SIZE: usize = 30;
/// 目錄結束記錄的固定部分，以及其註解最多可再加的長度。
const ZIP_END_SIZE: usize = 22;
const ZIP_MAX_COMMENT: usize = 0xFFFF;

/// zip 的索引：檔案按路徑雜湊登記，目錄清單由路徑推導。
type ZipIndex = (HashMap<u64, IndexEntry>, HashMap<u64, Listing>);

/// 累積 zip 路徑所暗示的目錄結構：每個目錄路徑對其子目錄名與檔案名集合。
/// 用有序集合令清單輸出排序穩定、重複路徑自動去重。
#[derive(Default)]
struct ListingBuilder {
    by_dir: HashMap<String, (BTreeSet<String>, BTreeSet<String>)>,
}

impl ListingBuilder {
    fn new() -> Self {
        let mut builder = Self::default();
        builder.by_dir.entry(String::new()).or_default();
        builder
    }

    /// 登記一條已清理的路徑（無首尾斜線）；`is_dir` 表示它本身是目錄。
    /// 沿途每一層父目錄都記下子項名字，並確保該層清單存在。
    fn register(&mut self, path: &str, is_dir: bool) {
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        let mut parent = String::new();
        for (index, part) in parts.iter().enumerate() {
            let last = index + 1 == parts.len();
            let (dirs, files) = self.by_dir.entry(parent.clone()).or_default();
            if last && !is_dir {
                files.insert((*part).to_owned());
            } else {
                dirs.insert((*part).to_owned());
            }
            parent = if parent.is_empty() { (*part).to_owned() } else { format!("{parent}/{part}") };
            if !last || is_dir {
                self.by_dir.entry(parent.clone()).or_default();
            }
        }
    }

    /// 收尾：目錄路徑換成其雜湊，集合換成排序後的清單。
    fn finish(self) -> HashMap<u64, Listing> {
        self.by_dir
            .into_iter()
            .map(|(path, (dirs, files))| {
                let listing = Listing { dirs: dirs.into_iter().collect(), files: files.into_iter().collect() };
                (salted_path_hash(&path, 0), listing)
            })
            .collect()
    }
}

/// 由 zip 中央目錄建立索引。
///
/// 先在檔尾（結束記錄加最長註解的範圍內）由後往前找目錄結束記錄，
/// 讀出條目數與中央目錄的位置大小；ZIP64 的標記值在此拒絕。
/// 其後逐條讀中央目錄：方法編號、兩種大小、檔名與本地檔頭位置。
/// 「已加密」旗標（位元 0）照遊戲的做法不理：受保護模組在未加密條目上
/// 也設此旗標以阻礙解包工具；真正加密的條目解不出宣稱大小，屆時自會被拒。
fn zip_entries(file: &File) -> Result<ZipIndex, ArchiveError> {
    let length = file.metadata()?.len();
    let tail_len = (length as usize).min(ZIP_END_SIZE + ZIP_MAX_COMMENT);
    let tail = read_exact(file, length - tail_len as u64, tail_len)?;
    let end_at = (0..=tail_len.saturating_sub(ZIP_END_SIZE))
        .rev()
        .find(|&at| tail[at..].starts_with(ZIP_END))
        .ok_or(ArchiveError::Corrupt("zip without its end-of-directory record"))?;
    // 只有幾位元組的檔案可以以結束記錄開頭、卻在欄位之前截斷（下載未完成）。
    let fields = tail.get(end_at + 10..).ok_or(ArchiveError::Corrupt("zip's end-of-directory record cut short"))?;
    let mut r = Reader::new(fields);
    let count = r.u16()? as usize;
    let directory_size = r.u32()?;
    let directory_offset = r.u32()?;
    if count == 0xFFFF || directory_size == u32::MAX || directory_offset == u32::MAX {
        return Err(ArchiveError::Unsupported { hash: 0, what: "a ZIP64 archive".into() });
    }

    let directory = read_exact(file, directory_offset.into(), directory_size as usize)?;
    let mut r = Reader::new(&directory);
    let mut entries = HashMap::with_capacity(count);
    let mut listings = ListingBuilder::new();
    for _ in 0..count {
        if r.bytes(4)? != ZIP_CENTRAL {
            return Err(ArchiveError::Corrupt("zip directory entry without its signature"));
        }
        r.bytes(4)?;
        r.u16()?; // 旗標：連「已加密」位元一併讀過，理由見上。
        let method = r.u16()?;
        r.bytes(8)?;
        let stored = r.u32()?;
        let unpacked = r.u32()?;
        let name_len = r.u16()? as usize;
        let extra_len = r.u16()? as usize;
        let comment_len = r.u16()? as usize;
        r.bytes(8)?;
        let local = r.u32()?;
        let name = String::from_utf8_lossy(r.bytes(name_len)?).replace('\\', "/");
        r.bytes(extra_len + comment_len)?;

        let path = name.trim_start_matches('/');
        let is_dir = path.ends_with('/');
        let path = path.trim_end_matches('/');
        listings.register(path, is_dir);
        if is_dir || path.is_empty() {
            continue;
        }
        let codec = match method {
            0 => Codec::ZipPlain,
            8 => Codec::ZipDeflate,
            other => Codec::Unknown(other),
        };
        let blob = Blob { offset: local.into(), size: unpacked, stored, codec };
        entries.insert(salted_path_hash(path, 0), IndexEntry { directory: false, payload: Payload::Bytes(blob) });
    }
    Ok((entries, listings.finish()))
}

// ---------------------------------------------------------------------------
// 大小上限與串流解壓
// ---------------------------------------------------------------------------

/// 單一條目最多讀入或解出多少位元組：實測 156 個封存共 130 萬條目中
/// 最大者（某巴士模組的紋理，解開 244 MB；某音效庫存放 200 MB）的四倍，
/// 量測於 2026-11-12（`examples/entry_sizes`：遊戲與其 DLC、ProMods 與其附加包、
/// Oyuncuyusbis 地圖及另外 70 個模組）。索引宣稱超過此數即屬謊言或損壞：
/// 拒絕該條目，絕不按宣稱配置數 GB 記憶體——配置失敗會中止整幅地圖。
pub(crate) const MOST_ENTRY: usize = 1 << 30;

/// 宣稱大小超過 [`MOST_ENTRY`] 的錯誤說明。
const TOO_BIG: &str = "entry larger than any real one (over 1 GiB)";

/// 解壓一開始預留多少空間：`packed` 位元組壓縮資料宣稱解出 `claimed` 位元組時，
/// 先按壓縮資料本身的大小預留（那是真實位元組），
/// 但不超過宣稱大小、也不超過 [`MOST_ENTRY`]。
/// 其後只隨真實輸出增長，宣稱再大也不先付代價。
/// （宣稱不能以壓縮比設限：真實紋理的壓縮比可達 1016 比 1，接近 DEFLATE 上限。）
pub(crate) fn starting_room(packed: usize, claimed: usize) -> usize {
    claimed.min(packed.max(64)).min(MOST_ENTRY)
}

/// 解開一條 DEFLATE 串流（`zlib` 為真時是 zlib 格式，否則是 zip 的裸串流），
/// 宣稱解出 `claimed` 位元組。
///
/// 串流完整解到結尾者照單全收，不論宣稱大小如何：受保護模組故意給錯大小
/// 以阻礙解包工具，遊戲照樣讀。數據的憑據是串流本身——zlib 校驗和須吻合；
/// 串流中途斷掉、或會解出超過 DEFLATE 可能上限或 [`MOST_ENTRY`] 者拒絕，
/// 並以錯誤字串說明原因。
fn unpack_stream(data: &[u8], zlib: bool, claimed: usize) -> Result<Vec<u8>, &'static str> {
    unpack_stream_within(data, zlib, claimed, MOST_ENTRY)
}

/// [`unpack_stream`] 的上限參數版：解出超過 `ceiling` 位元組即拒絕
/// （正式路徑用 [`MOST_ENTRY`]，測試用較小的值）。
fn unpack_stream_within(
    data: &[u8],
    zlib: bool,
    claimed: usize,
    ceiling: usize,
) -> Result<Vec<u8>, &'static str> {
    use flate2::{Decompress, FlushDecompress, Status};
    const SHORT: &str = "packed entry doesn't unpack whole";
    // DEFLATE 壓縮比上限約 1032 比 1：輸出不可能超過此數，也不能超過上限。
    let most = data.len().saturating_mul(1032).saturating_add(64).min(ceiling);
    let mut out = Vec::with_capacity(starting_room(data.len(), claimed).min(ceiling));
    let mut stream = Decompress::new(zlib);
    loop {
        if out.len() == out.capacity() {
            if out.len() >= ceiling {
                return Err(TOO_BIG);
            }
            if out.len() >= most {
                return Err(SHORT);
            }
            // 容量翻倍擴充，每次至少 64 KiB，但不越過輸出可能達到的上限
            // （小串流剩餘空間可少於 64 KiB：下限大於上限的夾取會恐慌）。
            out.reserve(out.len().max(64 * 1024).min(most - out.len()));
        }
        let (before_in, before_out) = (stream.total_in(), stream.total_out());
        let consumed = usize::try_from(before_in).map_err(|_| SHORT)?;
        let rest = data.get(consumed..).ok_or(SHORT)?;
        // 分段解壓：要求一次完成的話，全部空間須預先備妥。
        match stream.decompress_vec(rest, &mut out, FlushDecompress::None).map_err(|_| SHORT)? {
            Status::StreamEnd => return Ok(out),
            // 尚有空間可寫、卻再無進展：串流中途斷掉。
            _ if stream.total_in() == before_in
                && stream.total_out() == before_out
                && out.len() < out.capacity() =>
            {
                return Err(SHORT);
            }
            _ => {}
        }
    }
}

/// 解開應恰好得到 `size` 位元組的 zlib 資料（索引自身的表格：
/// 大小由檔頭宣稱，預留空間隨真實輸出增長，見 [`starting_room`]）。
/// 解出長度不符或宣稱超過 [`MOST_ENTRY`] 者回傳 `None`。
fn inflate(data: &[u8], size: usize) -> Option<Vec<u8>> {
    if size > MOST_ENTRY {
        return None;
    }
    let mut out = Vec::with_capacity(starting_room(data.len(), size));
    flate2::read::ZlibDecoder::new(data).take(size as u64 + 1).read_to_end(&mut out).ok()?;
    (out.len() == size).then_some(out)
}

// ---------------------------------------------------------------------------
// HashFS 索引解析
// ---------------------------------------------------------------------------

/// 解析第 1 版索引表：每條 32 位元組，旗標位元 0 為目錄、位元 1 為 zlib 壓縮，
/// CRC 不核對（遊戲亦不靠它判定內容真偽，串流自身有校驗）。
fn v1_entries(table: &[u8], count: usize) -> Result<HashMap<u64, IndexEntry>, ArchiveError> {
    let mut r = Reader::new(table);
    let mut entries = HashMap::with_capacity(count);
    for _ in 0..count {
        let hash = r.u64()?;
        let offset = r.u64()?;
        let flags = r.u32()?;
        let _crc = r.u32()?;
        let size = r.u32()?;
        let stored = r.u32()?;
        let codec = if flags & 2 != 0 { Codec::Zlib } else { Codec::Plain };
        let blob = Blob { offset, size, stored, codec };
        entries.insert(hash, IndexEntry { directory: flags & 1 != 0, payload: Payload::Bytes(blob) });
    }
    Ok(entries)
}

/// 第 2 版中繼資料的查字工具：按字序號讀一個 u32，
/// 並把普通檔案佈局的四字記錄解成 [`Blob`]。
struct Metadata<'a> {
    bytes: &'a [u8],
}

impl Metadata<'_> {
    fn word(&self, index: usize) -> Result<u32, ArchiveError> {
        Ok(Reader::at(self.bytes, index * 4).u32()?)
    }

    /// 記錄首字：低 28 位元是存放大小、高 4 位元是壓縮法編號；
    /// 次字低 28 位元是原大小；第三字未用、不讀；第四字是偏移除以 16。
    fn blob_at(&self, record: usize) -> Result<Blob, ArchiveError> {
        let packed = self.word(record)?;
        let size = self.word(record + 1)?;
        let offset = self.word(record + 3)?;
        let codec = match packed >> 28 {
            0 => Codec::Plain,
            1 => Codec::Zlib,
            3 => Codec::GDeflate,
            other => Codec::Unknown(other as u16),
        };
        Ok(Blob {
            offset: u64::from(offset) * 16,
            size: size & 0x0FFF_FFFF,
            stored: packed & 0x0FFF_FFFF,
            codec,
        })
    }
}

/// 解析第 2 版索引表與中繼資料，逐條判定其內容種類。
///
/// 每條條目指向一串中繼資料字，逐字看其種類：
/// 普通檔案或目錄記錄一出現即定案，其後各字不再看；
/// 圖像、最高層、尾段記錄先收集，掃完後若圖像與尾段齊備，
/// 且未被普通記錄定案，才組裝成紋理；
/// 其他種類先記為 [`Payload::Other`] 兜底。
/// 一個中繼資料字都沒有的條目屬損壞。
fn v2_entries(
    table: &[u8],
    count: usize,
    metadata: &[u8],
) -> Result<HashMap<u64, IndexEntry>, ArchiveError> {
    let metadata = Metadata { bytes: metadata };
    let mut r = Reader::new(table);
    let mut entries = HashMap::with_capacity(count);
    for _ in 0..count {
        let hash = r.u64()?;
        let first = r.u32()? as usize;
        let words = r.u16()? as usize;
        let flags = r.u16()?;

        let mut payload: Option<Payload> = None;
        let mut image: Option<(u32, u32)> = None;
        let mut top: Option<Blob> = None;
        let mut tail: Option<Blob> = None;
        for index in first..first + words {
            let header = metadata.word(index)?;
            let kind = (header >> 24) as u8;
            let record = (header & 0x00FF_FFFF) as usize;
            match kind {
                PLAIN | DIRECTORY => {
                    payload = Some(Payload::Bytes(metadata.blob_at(record)?));
                    break;
                }
                IMAGE => image = Some((metadata.word(record)?, metadata.word(record + 1)?)),
                MIP_0 => top = Some(metadata.blob_at(record)?),
                MIP_TAIL => tail = Some(metadata.blob_at(record)?),
                _ => {}
            }
            payload.get_or_insert(Payload::Other(kind));
        }
        if let (Some((dimensions, layout)), Some(pixels), None | Some(Payload::Other(_))) =
            (image, tail, payload)
        {
            payload = Some(Payload::Texture {
                width: (dimensions & 0xFFFF) + 1,
                height: (dimensions >> 16) + 1,
                mips: (layout & 0xF) + 1,
                format: (layout >> 4) & 0xFF,
                row_alignment: 1 << ((layout >> 20) & 0xF),
                pixels,
                top,
            });
        }
        let payload = payload.ok_or(ArchiveError::Corrupt("entry without metadata"))?;
        entries.insert(hash, IndexEntry { directory: flags & 1 != 0, payload });
    }
    Ok(entries)
}

// ---------------------------------------------------------------------------
// 目錄內容解析
// ---------------------------------------------------------------------------

/// 第 1 版目錄內容：文字，一行一個名字，空行略過，`*` 開頭者為子目錄。
fn v1_listing(data: &[u8]) -> Listing {
    let mut listing = Listing::default();
    for line in String::from_utf8_lossy(data).lines().filter(|line| !line.is_empty()) {
        match line.strip_prefix('*') {
            Some(dir) => listing.dirs.push(dir.to_owned()),
            None => listing.files.push(line.to_owned()),
        }
    }
    listing
}

/// 第 2 版目錄內容：子項數（u32）、各名字長度（u8 逐個）、名字本身，
/// `/` 開頭者為子目錄。長度表或名字超出資料範圍即報錯。
fn v2_listing(data: &[u8]) -> Result<Listing, ArchiveError> {
    let mut r = Reader::new(data);
    let count = r.u32()? as usize;
    let lengths = r.bytes(count)?.to_vec();
    let mut listing = Listing::default();
    for length in lengths {
        let name = String::from_utf8_lossy(r.bytes(length.into())?).into_owned();
        match name.strip_prefix('/') {
            Some(dir) => listing.dirs.push(dir.to_owned()),
            None => listing.files.push(name),
        }
    }
    Ok(listing)
}

// ---------------------------------------------------------------------------
// 定位讀取
// ---------------------------------------------------------------------------

/// 在 `offset` 處恰好讀 `len` 位元組，以檔案當刻長度為界。
fn read_exact(file: &File, offset: u64, len: usize) -> io::Result<Vec<u8>> {
    read_exact_within(file, file.metadata()?.len(), offset, len)
}

/// [`read_exact`] 的已知長度版（條目讀取用開啟當刻記下的長度）。
///
/// 兩道防線：`len` 超過 [`MOST_ENTRY`] 直接拒絕——損壞索引的宣稱長度
/// 不可信，不能拿來配置記憶體（數 GB 的模組封存本身確有那麼大，
/// 但單條目不會）；範圍越過檔案結尾（含偏移加長度溢位）亦拒絕。
fn read_exact_within(file: &File, file_len: u64, offset: u64, len: usize) -> io::Result<Vec<u8>> {
    if len > MOST_ENTRY {
        return Err(io::Error::new(io::ErrorKind::InvalidData, TOO_BIG));
    }
    let within = offset.checked_add(len as u64).is_some_and(|end| end <= file_len);
    if !within {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "archive ends early"));
    }
    let mut buf = vec![0u8; len];
    if read_up_to(file, offset, &mut buf)? < len {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "archive ends early"));
    }
    Ok(buf)
}

/// 在 `offset` 處讀取而不移動共用游標（多條執行緒可同時讀同一封存），
/// 直至緩衝填滿或檔案結束，回傳實際讀到的位元組數。
fn read_up_to(file: &File, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        let read = read_at(file, offset + filled as u64, &mut buf[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}

#[cfg(windows)]
fn read_at(file: &File, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, offset)
}

#[cfg(unix)]
fn read_at(file: &File, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, offset)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::test_dir::TempDir;

    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn raw_deflate(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn an_entry_whose_size_lies_is_read_whole_if_its_stream_is() {
        // 受保護模組的手法：宣稱大小是假的，資料本身完整，遊戲照讀。
        let text: Vec<u8> = b"SiiNunit\n{\n city : city.calais {}\n}\n".repeat(200);
        for claimed in [0, 3, text.len() - 1, text.len(), text.len() + 1, 1 << 30] {
            assert_eq!(unpack_stream(&zlib(&text), true, claimed).as_deref(), Ok(&text[..]));
            assert_eq!(unpack_stream(&raw_deflate(&text), false, claimed).as_deref(), Ok(&text[..]));
        }
        // 串流截斷者拒絕，不論宣稱大小如何。
        let packed = zlib(&text);
        assert_eq!(
            unpack_stream(&packed[..packed.len() / 2], true, text.len()),
            Err("packed entry doesn't unpack whole")
        );
        let packed = raw_deflate(&text);
        assert_eq!(
            unpack_stream(&packed[..packed.len() / 2], false, text.len()),
            Err("packed entry doesn't unpack whole")
        );
        // zlib 校驗和不符者同樣拒絕：那是損壞，不只是標錯大小。
        let mut damaged = zlib(&text);
        let last = damaged.len() - 1;
        damaged[last] ^= 0xFF;
        assert_eq!(unpack_stream(&damaged, true, text.len()), Err("packed entry doesn't unpack whole"));
        // 根本不是 DEFLATE 的資料亦然。
        assert_eq!(unpack_stream(b"not packed at all", true, 17), Err("packed entry doesn't unpack whole"));
    }

    #[test]
    fn a_small_stream_that_unpacks_big_is_read_whole_whatever_its_size_says() {
        // 幾十位元組解出幾十 KB、宣稱又比實際小：距輸出上限的剩餘空間
        // 跌破 64 KiB 步幅，步幅夾取曾因此恐慌
        // （2.0.3，某玩家的地圖：「min > max. min = 65536, max = 42304」），
        // 令所有玩家檔案的地圖都停擺。
        let zeros = vec![0u8; 40_000];
        for claimed in [0, 3, 64, 1000, zeros.len() - 1] {
            assert_eq!(unpack_stream(&zlib(&zeros), true, claimed).as_deref(), Ok(&zeros[..]));
            assert_eq!(unpack_stream(&raw_deflate(&zeros), false, claimed).as_deref(), Ok(&zeros[..]));
        }
    }

    #[test]
    fn a_zip_cut_short_is_an_error_not_a_panic() {
        // 目錄結束記錄只有簽名、或短於其欄位（下載截斷）：
        // 曾在此切片恐慌，令整幅地圖失敗而非只排除該模組。
        let dir = TempDir::new();
        for length in 4..=30 {
            let path = dir.path.join(format!("cut{length}.zip"));
            let mut bytes = ZIP_END.to_vec();
            bytes.resize(length, 0);
            std::fs::write(&path, &bytes).unwrap();
            let opened = std::panic::catch_unwind(|| Archive::open(&path).map(|archive| archive.len()));
            assert!(opened.is_ok(), "{length} bytes: a panic");
        }
    }

    #[test]
    fn a_damaged_size_is_an_error_not_an_abort() {
        // 宣稱解出 1 TB：拒絕，且不先預留 1 TB。
        assert_eq!(inflate(&zlib(b"abc"), 1 << 40), None);
        assert_eq!(inflate(&zlib(b"abc"), 3), Some(b"abc".to_vec()));
        // 條目宣稱解出 1 TB，只有串流本身不完整時才拒絕。
        assert_eq!(unpack_stream(&zlib(b"abc"), true, 1 << 40), Ok(b"abc".to_vec()));
        // 受保護模組 4 MB 條目宣稱解出 4 GiB：解壓空間跟隨真實輸出、
        // 永不跟隨宣稱（按宣稱預留曾直接中止地圖製作）。
        let text: Vec<u8> = (0..4u32 << 20).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let packed = zlib(&text);
        let unpacked = unpack_stream(&packed, true, u32::MAX as usize).unwrap();
        assert_eq!(unpacked, text);
        assert!(unpacked.capacity() <= 2 * text.len(), "{} for {}", unpacked.capacity(), text.len());
        assert!(inflate(&packed, u32::MAX as usize).is_none());
        // 解出超過條目上限者拒絕（此處上限取 64 KiB，正式路徑為 MOST_ENTRY）。
        let zeros = vec![0u8; 100_000];
        assert_eq!(unpack_stream_within(&zlib(&zeros), true, zeros.len(), 64 << 10), Err(TOO_BIG));
        assert_eq!(unpack_stream_within(&zlib(&zeros), true, zeros.len(), 128 << 10).map(|out| out.len()), Ok(100_000));
        // 索引表宣稱的位置越過檔案結尾。
        let dir = TempDir::new();
        let path = dir.path.join("small.scs");
        std::fs::write(&path, [0u8; 16]).unwrap();
        let file = File::open(&path).unwrap();
        assert!(read_exact(&file, 8, 1 << 40).is_err());
        // 超過單條目上限者亦拒絕，不論檔案實際多大。
        assert_eq!(read_exact(&file, 0, MOST_ENTRY + 1).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(read_exact(&file, u64::MAX - 4, 16).is_err());
        assert_eq!(read_exact(&file, 8, 8).unwrap(), [0u8; 8]);
    }

    fn v2_dir(names: &[&str]) -> Vec<u8> {
        let mut out = (names.len() as u32).to_le_bytes().to_vec();
        out.extend(names.iter().map(|name| name.len() as u8));
        out.extend(names.iter().flat_map(|name| name.bytes()));
        out
    }

    /// 組裝第 2 版封存，條目為（路徑、內容、是否目錄、是否壓縮）。
    fn build_v2(entries: &[(&str, Vec<u8>, bool, bool)]) -> Vec<u8> {
        const HEADER: usize = 0x2C;
        let mut data = vec![0u8; HEADER];
        // 每條目一個中繼資料字；其四字記錄排在全部中繼資料字之後。
        let (mut table, mut words, mut records) = (Vec::new(), Vec::new(), Vec::new());
        for (index, (path, contents, directory, packed)) in entries.iter().enumerate() {
            data.resize(data.len().next_multiple_of(16), 0);
            let stored = if *packed { zlib(contents) } else { contents.clone() };
            records.extend(((u32::from(*packed) << 28) | stored.len() as u32).to_le_bytes());
            records.extend((contents.len() as u32).to_le_bytes());
            records.extend(0u32.to_le_bytes());
            records.extend(((data.len() / 16) as u32).to_le_bytes());
            data.extend(&stored);
            let kind = if *directory { DIRECTORY } else { PLAIN };
            words.extend(((u32::from(kind) << 24) | (entries.len() + index * 4) as u32).to_le_bytes());
            table.extend(path_hash(path).to_le_bytes());
            table.extend((index as u32).to_le_bytes());
            table.extend(1u16.to_le_bytes());
            table.extend(u16::from(*directory).to_le_bytes());
        }
        words.extend(records);
        let (table, metadata) = (zlib(&table), zlib(&words));
        let (table_offset, metadata_offset) = (data.len() as u64, (data.len() + table.len()) as u64);
        data.extend(&table);
        data.extend(&metadata);
        let mut header = Vec::new();
        header.extend(MAGIC);
        header.extend(2u16.to_le_bytes());
        header.extend(0u16.to_le_bytes());
        header.extend(HASH_METHOD);
        header.extend((entries.len() as u32).to_le_bytes());
        header.extend((table.len() as u32).to_le_bytes());
        header.extend(((words.len() / 4) as u32).to_le_bytes());
        header.extend((metadata.len() as u32).to_le_bytes());
        header.extend(table_offset.to_le_bytes());
        header.extend(metadata_offset.to_le_bytes());
        data[..HEADER].copy_from_slice(&header);
        data
    }

    fn open(bytes: &[u8]) -> (Archive, TempDir) {
        let dir = TempDir::new();
        let path = dir.path.join("test.scs");
        std::fs::write(&path, bytes).unwrap();
        (Archive::open(&path).unwrap(), dir)
    }

    #[test]
    fn reads_version_2_files_and_directories() {
        let def = b"SiiNunit\n{\n}\n".repeat(20);
        let (archive, _dir) = open(&build_v2(&[
            ("", v2_dir(&["/def", "readme.txt"]), true, false),
            ("def", v2_dir(&["city.sii"]), true, true),
            ("def/city.sii", def.clone(), false, true),
            ("readme.txt", b"hello".to_vec(), false, false),
        ]));
        assert_eq!(archive.len(), 4);
        let root = archive.list("/").unwrap().unwrap();
        assert_eq!((root.dirs, root.files), (vec!["def".to_owned()], vec!["readme.txt".to_owned()]));
        assert_eq!(archive.list("/def").unwrap().unwrap().files, ["city.sii"]);
        assert_eq!(archive.read("/def/city.sii").unwrap(), Some(def));
        assert_eq!(archive.read("readme.txt").unwrap(), Some(b"hello".to_vec()));
        // 缺失路徑、把目錄當檔案讀（或反之），都只是「沒有」。
        assert_eq!(archive.read("/def/missing.sii").unwrap(), None);
        assert_eq!(archive.read("/def").unwrap(), None);
        assert!(archive.list("/def/city.sii").unwrap().is_none());
    }

    #[test]
    fn reads_version_1() {
        let (archive, _dir) = open(&build_v1(0));
        assert_eq!(archive.read("/version.txt").unwrap(), Some(b"one\ntwo".to_vec()));
        let root = archive.list("").unwrap().unwrap();
        assert_eq!((root.dirs, root.files), (vec!["map".to_owned()], vec!["version.txt".to_owned()]));
    }

    #[test]
    fn an_emptied_directory_marked_packed_is_empty() {
        // 某模組的手法：`/` 與 `/def` 被清空卻標成壓縮
        // （空無一物不是串流）；更深的目錄按其自身路徑找到。
        let listing = b"curve_model.crni_kal_indi.sii".to_vec();
        let mut data = vec![0u8; 0x14];
        let dir_offset = data.len() as u64;
        data.extend(&listing);
        let table_offset = data.len() as u32;
        let entries = [("", 0, 0), ("def", 0, 0), ("def/world", dir_offset, listing.len())];
        for (path, offset, size) in entries {
            data.extend(salted_path_hash(path, 0).to_le_bytes());
            data.extend(offset.to_le_bytes());
            data.extend((if size == 0 { 3u32 } else { 1 }).to_le_bytes()); // 目錄；清空者另標壓縮
            data.extend(0u32.to_le_bytes());
            data.extend((size as u32).to_le_bytes());
            data.extend((size as u32).to_le_bytes());
        }
        let mut header = Vec::new();
        header.extend(MAGIC);
        header.extend(1u16.to_le_bytes());
        header.extend(0u16.to_le_bytes());
        header.extend(HASH_METHOD);
        header.extend((entries.len() as u32).to_le_bytes());
        header.extend(table_offset.to_le_bytes());
        data[..header.len()].copy_from_slice(&header);
        let (archive, _dir) = open(&data);
        for empty in ["", "def"] {
            let listing = archive.list(empty).unwrap().unwrap();
            assert!(listing.dirs.is_empty() && listing.files.is_empty(), "{empty:?}");
        }
        assert_eq!(archive.list("def/world").unwrap().unwrap().files, ["curve_model.crni_kal_indi.sii"]);
    }

    #[test]
    fn reads_a_salted_version_1_archive() {
        // 路徑雜湊前加鹽：照樣按名字找到。
        let (archive, _dir) = open(&build_v1(32529));
        assert_eq!(archive.read("/version.txt").unwrap(), Some(b"one\ntwo".to_vec()));
        assert!(archive.list("").unwrap().is_some());
        assert_ne!(salted_path_hash("def", 32529), path_hash("def"));
        assert_eq!(salted_path_hash("/def/", 32529), salted_path_hash("def", 32529));
    }

    /// 組裝第 1 版封存：一個壓縮檔案（`version.txt`）加列出它與 `map` 的根目錄，
    /// 路徑以 `salt` 雜湊。
    fn build_v1(salt: u16) -> Vec<u8> {
        let contents = b"one\ntwo".to_vec();
        let listing = b"*map\nversion.txt\n".to_vec();
        let mut data = vec![0u8; 0x14];
        let file_offset = data.len() as u64;
        let packed = zlib(&contents);
        data.extend(&packed);
        let dir_offset = data.len() as u64;
        data.extend(&listing);
        let table_offset = data.len() as u32;
        for (path, offset, flags, size, stored) in [
            ("version.txt", file_offset, 2u32, contents.len(), packed.len()),
            ("", dir_offset, 1, listing.len(), listing.len()),
        ] {
            data.extend(salted_path_hash(path, salt).to_le_bytes());
            data.extend(offset.to_le_bytes());
            data.extend(flags.to_le_bytes());
            data.extend(0u32.to_le_bytes());
            data.extend((size as u32).to_le_bytes());
            data.extend((stored as u32).to_le_bytes());
        }
        let mut header = Vec::new();
        header.extend(MAGIC);
        header.extend(1u16.to_le_bytes());
        header.extend(salt.to_le_bytes());
        header.extend(HASH_METHOD);
        header.extend(2u32.to_le_bytes());
        header.extend(table_offset.to_le_bytes());
        data[..header.len()].copy_from_slice(&header);
        data
    }

    /// 組裝 zip 封存，條目為（路徑、內容、是否 deflate）：
    /// 本地檔頭與資料在前，中央目錄與結束記錄在後，如模組封裝。
    fn build_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let (mut data, mut directory) = (Vec::new(), Vec::new());
        for (path, contents, deflated) in entries {
            let stored = if *deflated { raw_deflate(contents) } else { contents.to_vec() };
            let method: u16 = if *deflated { 8 } else { 0 };
            let local = data.len() as u32;
            data.extend(b"PK\x03\x04");
            data.extend([20u8, 0, 0, 0]);
            data.extend(method.to_le_bytes());
            data.extend([0u8; 8]);
            data.extend((stored.len() as u32).to_le_bytes());
            data.extend((contents.len() as u32).to_le_bytes());
            data.extend((path.len() as u16).to_le_bytes());
            data.extend(3u16.to_le_bytes());
            data.extend(path.as_bytes());
            data.extend(b"abc");
            data.extend(&stored);
            directory.extend(b"PK\x01\x02");
            directory.extend([20u8, 0, 20, 0, 0, 0]);
            directory.extend(method.to_le_bytes());
            directory.extend([0u8; 8]);
            directory.extend((stored.len() as u32).to_le_bytes());
            directory.extend((contents.len() as u32).to_le_bytes());
            directory.extend((path.len() as u16).to_le_bytes());
            directory.extend([0u8; 12]);
            directory.extend(local.to_le_bytes());
            directory.extend(path.as_bytes());
        }
        let offset = data.len() as u32;
        data.extend(&directory);
        data.extend(b"PK\x05\x06");
        data.extend([0u8; 4]);
        data.extend((entries.len() as u16).to_le_bytes());
        data.extend((entries.len() as u16).to_le_bytes());
        data.extend((directory.len() as u32).to_le_bytes());
        data.extend(offset.to_le_bytes());
        data.extend(0u16.to_le_bytes());
        data
    }

    #[test]
    fn reads_a_zip_mod() {
        let def = b"SiiNunit\n{\n}\n".repeat(20);
        let (archive, _dir) = open(&build_zip(&[
            ("manifest.sii", b"SiiNunit { }", false),
            ("def/world/road_look.mod.sii", &def, true),
            ("map/mymap/", b"", false),
            ("map/mymap/sec+0000+0000.base", b"sector", false),
        ]));
        assert_eq!(archive.read("/manifest.sii").unwrap().as_deref(), Some(&b"SiiNunit { }"[..]));
        assert_eq!(archive.read("def/world/road_look.mod.sii").unwrap(), Some(def));
        assert!(archive.contains("map/mymap/sec+0000+0000.base"));
        let root = archive.list("").unwrap().unwrap();
        assert_eq!(
            (root.dirs, root.files),
            (vec!["def".to_owned(), "map".to_owned()], vec!["manifest.sii".to_owned()])
        );
        assert_eq!(archive.list("map").unwrap().unwrap().dirs, ["mymap"]);
        assert_eq!(archive.list("/def/world/").unwrap().unwrap().files, ["road_look.mod.sii"]);
        assert_eq!(archive.read("missing.sii").unwrap(), None);
    }

    #[test]
    fn reads_a_protected_zip_mod_whose_entries_claim_to_be_encrypted() {
        let def = b"SiiNunit { company : acc {} }".repeat(10);
        let mut zip = build_zip(&[("def/company/acc.sui", &def, true), ("manifest.sii", b"SiiNunit { }", false)]);
        // 如受保護模組般，在每個條目的本地與中央檔頭都設「已加密」旗標。
        for signature in [&b"PK\x03\x04"[..], &b"PK\x01\x02"[..]] {
            let flag_at = if signature == b"PK\x03\x04" { 6 } else { 8 };
            let starts: Vec<usize> =
                zip.windows(4).enumerate().filter(|(_, w)| *w == signature).map(|(i, _)| i).collect();
            for start in starts {
                zip[start + flag_at] |= 1;
            }
        }
        let (archive, _dir) = open(&zip);
        assert_eq!(archive.read("def/company/acc.sui").unwrap(), Some(def));
        assert_eq!(archive.read("manifest.sii").unwrap().as_deref(), Some(&b"SiiNunit { }"[..]));
    }

    #[test]
    fn refuses_a_zip_entry_that_is_truly_encrypted() {
        let contents = b"SiiNunit { }".repeat(10);
        let mut zip = build_zip(&[("def/secret.sii", &contents, true)]);
        // 加密留下的亂碼資料：解不出條目宣稱的大小。
        let data_at = 30 + "def/secret.sii".len() + 3;
        for byte in &mut zip[data_at..data_at + 8] {
            *byte ^= 0x5A;
        }
        let (archive, _dir) = open(&zip);
        assert!(archive.read("def/secret.sii").is_err());
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        let dir = TempDir::new();
        let path = dir.path.join("mod.scs");
        std::fs::write(&path, b"PNG? not an archive").unwrap();
        assert!(matches!(Archive::open(&path), Err(ArchiveError::NotHashFs)));
        // 損壞的 zip：沒有目錄結束記錄。
        std::fs::write(&path, b"PK\x03\x04 a zip cut short").unwrap();
        assert!(matches!(Archive::open(&path), Err(ArchiveError::Corrupt(_))));
        let mut salted = build_v2(&[("", v2_dir(&[]), true, false)]);
        salted[6] = 7;
        std::fs::write(&path, &salted).unwrap();
        assert!(matches!(Archive::open(&path), Err(ArchiveError::Salted(7))));
    }

    // ----- 差分測試：同一內容經不同封裝應得到同一結果 -----

    /// 差分：同一份內容分別以第 2 版原樣、第 2 版 zlib、第 1 版 zlib、
    /// zip 原樣、zip deflate 封裝，讀回的位元組須逐一相同；
    /// 根目錄清單在第 2 版與 zip 之間亦須一致。
    #[test]
    fn same_payload_reads_the_same_across_packagings() {
        let payload: Vec<u8> = (0..5000u32).map(|i| (i.wrapping_mul(31) >> 7) as u8).collect();
        let (v2_plain, _a) = open(&build_v2(&[
            ("", v2_dir(&["/def", "readme.txt"]), true, false),
            ("def/data.bin", payload.clone(), false, false),
            ("readme.txt", b"hi".to_vec(), false, false),
        ]));
        let (v2_packed, _b) = open(&build_v2(&[("def/data.bin", payload.clone(), false, true)]));
        let (zip_plain, _c) = open(&build_zip(&[
            ("def/data.bin", &payload, false),
            ("readme.txt", b"hi", false),
        ]));
        let (zip_deflated, _d) = open(&build_zip(&[("def/data.bin", &payload, true)]));
        for archive in [&v2_plain, &v2_packed, &zip_plain, &zip_deflated] {
            assert_eq!(archive.read("/def/data.bin").unwrap().as_deref(), Some(&payload[..]));
            assert!(archive.contains("def/data.bin"));
            assert!(!archive.is_empty());
        }
        assert_eq!(v2_plain.list("").unwrap(), zip_plain.list("").unwrap());
        assert_eq!(v2_plain.read("readme.txt").unwrap(), zip_plain.read("readme.txt").unwrap());
    }

    /// 差分：兩版目錄內容的解析結果應一致（同一組子項、兩種編碼）；
    /// 路徑雜湊對首尾斜線不敏感、對鹽敏感；
    /// 預留空間公式逐格核對手算值。
    #[test]
    fn listings_hashes_and_starting_room_match_hand_computed_values() {
        let from_v1 = v1_listing(b"*map\n*def\nversion.txt\n\nreadme.txt\n");
        let from_v2 = v2_listing(&v2_dir(&["/map", "/def", "version.txt", "readme.txt"])).unwrap();
        assert_eq!(from_v1, from_v2);
        assert_eq!(from_v1.dirs, ["map", "def"]);
        assert_eq!(from_v1.files, ["version.txt", "readme.txt"]);
        assert!(v2_listing(&[9, 0, 0, 0, 3]).is_err());

        for spelling in ["def/world", "/def/world", "def/world/", "//def/world//"] {
            assert_eq!(path_hash(spelling), path_hash("def/world"), "{spelling}");
        }
        assert_eq!(path_hash(""), path_hash("/"));
        assert_eq!(salted_path_hash("def", 0), path_hash("def"));
        assert_ne!(salted_path_hash("def", 1), salted_path_hash("def", 2));

        assert_eq!(starting_room(0, 0), 0);
        assert_eq!(starting_room(10, 5), 5);
        assert_eq!(starting_room(10, 5000), 64);
        assert_eq!(starting_room(1000, 5000), 1000);
        assert_eq!(starting_room(usize::MAX, usize::MAX), MOST_ENTRY);
        assert_eq!(MOST_ENTRY, 1 << 30);
    }

    /// 差分：`entry_sizes` 應恰好列出非目錄條目，
    /// 宣稱大小與組裝時寫入的數字逐項吻合（次序不限，排序後比對）；
    /// 不認識的 zip 壓縮法在讀取時以方法編號拒絕，開啟時不拒絕。
    #[test]
    fn entry_sizes_and_unknown_zip_method() {
        let payload = b"SiiNunit { }".repeat(50);
        let (archive, _dir) = open(&build_v2(&[
            ("", v2_dir(&["/def"]), true, false),
            ("def/plain.bin", payload.clone(), false, false),
            ("def/packed.bin", payload.clone(), false, true),
        ]));
        let mut sizes = archive.entry_sizes();
        sizes.sort_by_key(|entry| entry.hash);
        assert_eq!(sizes.len(), 2);
        let plain = sizes.iter().find(|entry| entry.plain).unwrap();
        assert_eq!((plain.stored, plain.size, plain.texture), (payload.len() as u32, payload.len() as u32, false));
        let packed = sizes.iter().find(|entry| !entry.plain).unwrap();
        assert_eq!(packed.size, payload.len() as u32);
        assert_eq!(packed.stored, zlib(&payload).len() as u32);
        assert_eq!(packed.hash, path_hash("def/packed.bin"));

        let mut zip = build_zip(&[("def/x.bin", b"data", false)]);
        // 中央目錄的方法欄位改成不認識的 99：索引照建，讀取才拒絕。
        let central = zip.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        zip[central + 10] = 99;
        zip[central + 11] = 0;
        let (archive, _dir) = open(&zip);
        assert!(archive.contains("def/x.bin"));
        match archive.read("def/x.bin") {
            Err(ArchiveError::Unsupported { what, .. }) => assert_eq!(what, "compression method 99"),
            other => panic!("expected unsupported method, got {other:?}"),
        }
    }

    /// 差分：錯誤訊息逐字核對規格，含各變體的格式。
    #[test]
    fn error_wording_is_exact() {
        assert_eq!(ArchiveError::NotHashFs.to_string(), "neither a HashFS archive nor a zip");
        assert_eq!(
            ArchiveError::UnsupportedVersion(3).to_string(),
            "HashFS version 3 (1 and 2 are read)"
        );
        assert_eq!(ArchiveError::Salted(7).to_string(), "salted archive (7), not supported");
        assert_eq!(
            ArchiveError::UnknownHashMethod(*b"XXXX").to_string(),
            "hash method \"XXXX\""
        );
        assert_eq!(ArchiveError::Corrupt("broken").to_string(), "corrupt archive: broken");
        assert_eq!(
            ArchiveError::Unsupported { hash: 0xAB, what: "nope".into() }.to_string(),
            "entry 00000000000000ab: nope"
        );
        assert_eq!(TOO_BIG, "entry larger than any real one (over 1 GiB)");
    }
}
