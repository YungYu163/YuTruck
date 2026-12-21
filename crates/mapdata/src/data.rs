//! 分區附屬資料檔（副檔名 `.data`）的讀取。
//!
//! 道路與預製件本體記錄在同分區的 `.base` 檔，體積較大的地形、植被與覆寫資料則
//! 另外存放在 `.data` 檔，逐筆以所屬項目的 uid 對應。本模組只取地圖繪製需要的
//! 部分：道路兩側的地形（水體沿道路塗布的位置由此得知），以及預製件各節點
//! 擠出的地形與角落模型。其餘欄位一律按固定長度跳過，不作解讀。

use std::collections::HashMap;

use crate::reader::Reader;
use crate::sector::{
    ROAD_VEGETATION_SIZE, SUPPORTED_VERSION, SectorError, TerrainSide, VEGETATION_SPHERE_SIZE, skip_counted,
};
use crate::terrain::read_quad_grid;

/// 條目串列的終止標記：讀到這個 uid 即表示後面再無條目。
const ENTRY_TERMINATOR: u64 = u64::MAX;

/// 預製件固定保留的角落槽位數目，與它實際擁有的節點數無關。
const PREFAB_CORNER_SLOTS: usize = 6;

/// 一筆 `.data` 條目屬於哪一類項目，決定它的欄位排布。
#[derive(Clone, Copy, Debug)]
pub enum DataOwner {
    Road,
    Prefab,
}

/// 一條道路兩側的地形。次序依行車方向：先右側，後左側。
#[derive(Debug, Default)]
pub struct RoadTerrain {
    pub right: TerrainSide,
    pub left: TerrainSide,
}

/// 預製件某個節點的附屬資料：由該邊擠出的地形，以及安置在該處的角落模型。
#[derive(Debug, Default)]
pub struct PrefabCorner {
    pub terrain: TerrainSide,
    /// 角落模型的模型、變體與外觀三個 token；0 表示沒有。
    /// 模型定義見 `/def/world/prefab_corner.sii`。
    pub model: [u64; 3],
}

/// 一個預製件的附屬資料：它本身的外觀，加上每個角落槽位的資料。
#[derive(Debug, Default)]
pub struct PrefabData {
    pub look: u64,
    pub corners: Vec<PrefabCorner>,
}

/// 整個分區的 `.data` 內容：以 uid 索引的道路地形與預製件資料。
#[derive(Debug, Default)]
pub struct SectorData {
    pub roads: HashMap<u64, RoadTerrain>,
    pub prefabs: HashMap<u64, PrefabData>,
}

/// 讀取一整份 `.data` 檔。`owners` 由同分區的 `.base` 得出，說明每個 uid 是道路
/// 還是預製件；遇到不認識的 uid 便停止並報錯，因為無從得知該筆條目的長度，
/// 後面的內容也就無法定位。
pub fn parse(data: &[u8], owners: &HashMap<u64, DataOwner>) -> Result<SectorData, SectorError> {
    crate::reader::guarded(|| read_entries(data, owners), SectorError::Panicked)
}

/// 版本判定三態：比支援版本舊的（舊地圖模組的檔案）整份略過、回傳空結果，
/// 寧可少畫道路旁的水體也不誤讀格式不明的記錄；比支援版本新的直接拒絕；
/// 恰好等於支援版本才逐筆讀取。
fn read_entries(data: &[u8], owners: &HashMap<u64, DataOwner>) -> Result<SectorData, SectorError> {
    let mut cursor = Reader::new(data);
    let version = cursor.u32()?;
    if version < SUPPORTED_VERSION {
        return Ok(SectorData::default());
    }
    if version != SUPPORTED_VERSION {
        return Err(SectorError::UnsupportedVersion(version));
    }
    cursor.skip(8 + 4)?; // 遊戲識別與其地圖版本，本模組不需要
    let mut collected = SectorData::default();
    loop {
        // 先記下條目起點，報錯時要指出出問題的位置。
        let entry_offset = cursor.pos();
        let uid = cursor.u64()?;
        if uid == ENTRY_TERMINATOR {
            break;
        }
        match owners.get(&uid) {
            Some(DataOwner::Road) => {
                collected.roads.insert(uid, read_road_entry(&mut cursor)?);
            }
            Some(DataOwner::Prefab) => {
                collected.prefabs.insert(uid, read_prefab_entry(&mut cursor)?);
            }
            None => return Err(SectorError::UnknownDataOwner { uid, offset: entry_offset }),
        }
    }
    // 終止標記之後若還有位元組，代表某筆條目的長度判斷有誤，整份拒絕。
    if !cursor.is_at_end() {
        return Err(SectorError::TrailingBytes { read: cursor.pos(), len: data.len() });
    }
    Ok(collected)
}

/// 讀取目前位置的地形網格；網格本身的錯誤換算成分區錯誤時，附上網格的起點。
fn read_grid_here(cursor: &mut Reader) -> Result<crate::terrain::QuadGrid, SectorError> {
    let grid_offset = cursor.pos();
    read_quad_grid(cursor).map_err(|error| SectorError::of_grid(error, grid_offset))
}

/// 道路的其中一側：跳過模型與植被等不繪製的欄位，只留下寬度與地形網格。
/// 寬度以十分之一米為單位儲存，換算回米。
fn read_road_side(cursor: &mut Reader) -> Result<TerrainSide, SectorError> {
    cursor.skip(2 * (8 + 2 + 2))?; // 兩個模型：名稱、偏移、距離
    let width = cursor.u16()? as f32 / 10.0;
    cursor.skip(3 * ROAD_VEGETATION_SIZE)?;
    cursor.skip(8)?; // 行人道材質
    let grid = read_grid_here(cursor)?;
    Ok(TerrainSide { size: width, grid })
}

/// 道路條目尾段：中央材質、植被球體與各類覆寫清單，全部按長度跳過。
/// 清單的次序是檔案格式的一部分，左右兩側各一份，不可調換。
fn skip_road_tail(cursor: &mut Reader) -> Result<(), SectorError> {
    cursor.skip(8 + 4 + 2)?; // 中央材質、其顏色與旋轉
    cursor.skip(4 + 4)?; // 隨機種子、上一條道路的長度
    cursor.skip(8 + 2 + 1 + 1)?; // 中央植被
    cursor.skip(4 * 2)?; // 兩側「無細節植被」的起訖
    skip_counted(cursor, 0, VEGETATION_SPHERE_SIZE, 0)?;
    skip_counted(cursor, 0, 8, 0)?; // 附加部件（左）
    skip_counted(cursor, 0, 8, 0)?; // 附加部件（右）
    skip_counted(cursor, 0, 2 + 2 + 8 + 8, 0)?; // 邊緣覆寫（左）
    skip_counted(cursor, 0, 2 + 2 + 8 + 8, 0)?; // 邊緣覆寫（右）
    skip_counted(cursor, 0, 2 + 2 + 8, 0)?; // 變體覆寫（左）
    skip_counted(cursor, 0, 2 + 2 + 8, 0)?; // 變體覆寫（右）
    cursor.skip(4 * 8)?; // 四個邊緣外觀
    Ok(())
}

fn read_road_entry(cursor: &mut Reader) -> Result<RoadTerrain, SectorError> {
    cursor.skip(8)?; // 疊加圖案
    // 檔案中先右後左，讀完再拆開填入對應欄位。
    let right = read_road_side(cursor)?;
    let left = read_road_side(cursor)?;
    skip_road_tail(cursor)?;
    Ok(RoadTerrain { right, left })
}

fn read_prefab_entry(cursor: &mut Reader) -> Result<PrefabData, SectorError> {
    let look = cursor.u64()?;
    let mut corners: Vec<PrefabCorner> = (0..PREFAB_CORNER_SLOTS).map(|_| PrefabCorner::default()).collect();
    // 三個階段各自走遍全部角落槽位：先寬度與植被，次角落模型，最後地形網格。
    // 階段次序是檔案排布，不可合併成單一迴圈。
    for corner in &mut corners {
        corner.terrain.size = cursor.u16()? as f32 / 10.0;
        cursor.skip(2 + 2)?; // 細節植被的起訖
        cursor.skip(2 * ROAD_VEGETATION_SIZE)?;
    }
    skip_counted(cursor, 0, 8 + 2 * (8 + 2 + 2), 0)?; // 植被部件
    cursor.skip(4)?; // 隨機種子
    skip_counted(cursor, 0, VEGETATION_SPHERE_SIZE, 0)?;
    for corner in &mut corners {
        corner.model = [cursor.u64()?, cursor.u64()?, cursor.u64()?];
    }
    for corner in &mut corners {
        corner.terrain.grid = read_grid_here(cursor)?;
    }
    Ok(PrefabData { look, corners })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 空地形網格的位元組：標頭與三組計數皆為零。
    fn empty_grid() -> Vec<u8> {
        vec![0u8; 2 + 2 + 2 + 2 + 3 * 4]
    }

    /// 檔案標頭：版本，之後是遊戲識別與地圖版本共十二位元組。
    fn header(version: u32) -> Vec<u8> {
        let mut bytes = version.to_le_bytes().to_vec();
        bytes.extend([0u8; 12]);
        bytes
    }

    /// 一筆道路條目的位元組，兩側寬度以十分之一米給定，其餘欄位填零、
    /// 各清單計數為零。
    fn road_entry(right_raw: u16, left_raw: u16) -> Vec<u8> {
        let mut bytes = vec![0u8; 8];
        for raw in [right_raw, left_raw] {
            bytes.extend([0u8; 2 * (8 + 2 + 2)]);
            bytes.extend(raw.to_le_bytes());
            bytes.extend(vec![0u8; 3 * ROAD_VEGETATION_SIZE]);
            bytes.extend([0u8; 8]);
            bytes.extend(empty_grid());
        }
        bytes.extend([0u8; 8 + 4 + 2]);
        bytes.extend([0u8; 4 + 4]);
        bytes.extend([0u8; 8 + 2 + 1 + 1]);
        bytes.extend([0u8; 4 * 2]);
        bytes.extend([0u8; 7 * 4]); // 七份清單的計數，皆為零
        bytes.extend([0u8; 4 * 8]);
        bytes
    }

    /// 一筆預製件條目的位元組：外觀、六個角落的寬度、模型與空網格。
    fn prefab_entry(look: u64) -> Vec<u8> {
        let mut bytes = look.to_le_bytes().to_vec();
        for slot in 0..PREFAB_CORNER_SLOTS {
            bytes.extend((slot as u16 * 10).to_le_bytes());
            bytes.extend([0u8; 2 + 2]);
            bytes.extend(vec![0u8; 2 * ROAD_VEGETATION_SIZE]);
        }
        bytes.extend(0u32.to_le_bytes()); // 植被部件
        bytes.extend([0u8; 4]); // 隨機種子
        bytes.extend(0u32.to_le_bytes()); // 植被球體
        for slot in 0..PREFAB_CORNER_SLOTS as u64 {
            for part in 0..3u64 {
                bytes.extend((slot * 10 + part).to_le_bytes());
            }
        }
        for _ in 0..PREFAB_CORNER_SLOTS {
            bytes.extend(empty_grid());
        }
        bytes
    }

    #[test]
    fn 版本三態_舊版略過_新版拒絕_截斷報錯() {
        let nobody = HashMap::new();
        // 舊版：只讀版本便回傳空結果，後面的內容不理會。
        assert!(parse(&header(SUPPORTED_VERSION - 1), &nobody).unwrap().roads.is_empty());
        assert_eq!(
            parse(&header(SUPPORTED_VERSION + 1), &nobody).unwrap_err(),
            SectorError::UnsupportedVersion(SUPPORTED_VERSION + 1)
        );
        // 連版本都讀不完。
        assert!(matches!(parse(&[0x8b, 0x03], &nobody), Err(SectorError::OutOfBounds(_))));
        // 版本正確但標頭未完。
        assert!(matches!(
            parse(&SUPPORTED_VERSION.to_le_bytes(), &nobody),
            Err(SectorError::OutOfBounds(_))
        ));
    }

    #[test]
    fn 只有終止標記時回傳空結果() {
        let mut bytes = header(SUPPORTED_VERSION);
        bytes.extend(ENTRY_TERMINATOR.to_le_bytes());
        let parsed = parse(&bytes, &HashMap::new()).unwrap();
        assert!(parsed.roads.is_empty() && parsed.prefabs.is_empty());
    }

    #[test]
    fn 不認識的_uid_指出條目位置() {
        let mut bytes = header(SUPPORTED_VERSION);
        bytes.extend(42u64.to_le_bytes());
        assert_eq!(
            parse(&bytes, &HashMap::new()).unwrap_err(),
            SectorError::UnknownDataOwner { uid: 42, offset: 16 }
        );
    }

    #[test]
    fn 終止標記之後的位元組被拒絕() {
        let mut bytes = header(SUPPORTED_VERSION);
        bytes.extend(ENTRY_TERMINATOR.to_le_bytes());
        bytes.push(0);
        assert!(matches!(
            parse(&bytes, &HashMap::new()),
            Err(SectorError::TrailingBytes { read: 24, len: 25 })
        ));
    }

    #[test]
    fn 道路與預製件條目按_uid_讀入() {
        let owners = HashMap::from([(11, DataOwner::Road), (22, DataOwner::Prefab)]);
        let mut bytes = header(SUPPORTED_VERSION);
        bytes.extend(11u64.to_le_bytes());
        bytes.extend(road_entry(255, 30));
        bytes.extend(22u64.to_le_bytes());
        bytes.extend(prefab_entry(0xAB));
        bytes.extend(ENTRY_TERMINATOR.to_le_bytes());
        let parsed = parse(&bytes, &owners).unwrap();
        // 寬度以十分之一米儲存：255 換算為 25.5 米，先右後左不可互換。
        assert_eq!(parsed.roads[&11].right.size, 25.5);
        assert_eq!(parsed.roads[&11].left.size, 3.0);
        let prefab = &parsed.prefabs[&22];
        assert_eq!(prefab.look, 0xAB);
        assert_eq!(prefab.corners.len(), PREFAB_CORNER_SLOTS);
        assert_eq!(prefab.corners[3].terrain.size, 3.0);
        assert_eq!(prefab.corners[3].model, [30, 31, 32]);
    }
}
