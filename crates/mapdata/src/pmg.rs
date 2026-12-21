//! 模型幾何檔案（`.pmg`）的唯讀解析。
//!
//! 本模組同時支援現行版式與地圖模組仍常見的舊版式。四種版式保存的資料相同，
//! 差別只在表頭、零件紀錄與頂點陣列的位置及排列方式，因此解析時先依首個
//! 版本字選定一組偏移表，其餘讀取共用同一套邏輯。
//!
//! 舊版式中有一種不保存頂點步距：同一區塊內的陣列交錯排列，步距要由區塊
//! 的實際跨度與頂點數推算。推算時以其他零件的陣列及索引起點為邊界，
//! 並要求跨度能被頂點數整除、每個陣列都落在第一個頂點之內。
//!
//! 檔案內的計數一律視為不可信輸入：表格超出檔案範圍時不予採用，
//! 頂點與索引的實際可讀數量亦以檔案長度封頂，避免損壞檔案令建置
//! 嘗試配置或走訪天文數字般的數量。

use std::ops::Range;

use crate::reader::word as read_u32_at;

/// 現行版式的版本字。
pub const CURRENT: u32 = 0x506d_6715;
const EARLIEST_SUPPORTED: u32 = 0x506d_6712;

const PIECE_TOTAL_AT: usize = 4;
const PART_TOTAL_AT: usize = 8;
const PART_RECORD_LEN: usize = 24;
/// 每筆定位點紀錄的長度（位元組）。
pub const LOCATOR_SIZE: usize = 44;
const ABSENT_ARRAY: u32 = u32::MAX;
/// 判斷儲存邊界盒是否包住頂點時容許的餘量（米，另按盒尺寸比例放大）。
pub const BOX_SLACK: f32 = 0.01;

/// 一個已辨識版式的模型幾何，借用原始檔案內容。
pub struct Pmg<'a> {
    data: &'a [u8],
    offsets: &'static FormatOffsets,
    pub version: u32,
}

/// 模型的一個零件：單一材質的網格及其頂點、索引位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub indices: usize,
    pub vertices: usize,
    pub material: usize,
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub positions: usize,
    pub stride: usize,
    pub colours: Option<usize>,
    pub colour_stride: usize,
    pub coordinates: Option<usize>,
    pub coordinate_stride: usize,
    pub index_at: usize,
}

/// 模型的一個定位點：名稱代碼、位置與旋轉（四元數，w 在前）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Locator {
    pub name: u64,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
}

/// 模型的一個部件：具名的一組零件與定位點範圍。
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: Option<u64>,
    pub pieces: Range<usize>,
    pub locators: Range<usize>,
}

/// 各版式保存頂點屬性的方式。
#[derive(Clone, Copy, Debug, PartialEq)]
enum VertexPacking {
    StrideInRecord(usize),
    InterleavedBlocks,
    PerAttribute,
}

/// 某版式中各欄位與表格的偏移位置。
#[derive(Debug)]
struct FormatOffsets {
    model_box_at: usize,
    parts_table_at: usize,
    locators_table_at: usize,
    pieces_table_at: usize,
    piece_record_len: usize,
    material_at: usize,
    piece_box_at: usize,
    packing: VertexPacking,
    positions_at: usize,
    normals_at: usize,
    uv_at: usize,
    colours_at: usize,
    extra_arrays: &'static [usize],
    indices_at: usize,
}

const OFFSETS_V15: FormatOffsets = FormatOffsets {
    model_box_at: 48,
    parts_table_at: 76,
    locators_table_at: 80,
    pieces_table_at: 84,
    piece_record_len: 100,
    material_at: 16,
    piece_box_at: 36,
    packing: VertexPacking::StrideInRecord(60),
    positions_at: 64,
    normals_at: 68,
    uv_at: 72,
    colours_at: 76,
    extra_arrays: &[],
    indices_at: 96,
};
const OFFSETS_V14: FormatOffsets = FormatOffsets { model_box_at: 40, parts_table_at: 68, locators_table_at: 72, pieces_table_at: 76, ..OFFSETS_V15 };
const OFFSETS_V13: FormatOffsets = FormatOffsets {
    model_box_at: 36,
    parts_table_at: 64,
    locators_table_at: 68,
    pieces_table_at: 72,
    piece_record_len: 104,
    material_at: 20,
    piece_box_at: 40,
    packing: VertexPacking::InterleavedBlocks,
    positions_at: 64,
    normals_at: 68,
    uv_at: 72,
    colours_at: 76,
    extra_arrays: &[80, 84],
    indices_at: 88,
};
const OFFSETS_V12: FormatOffsets = FormatOffsets { packing: VertexPacking::PerAttribute, ..OFFSETS_V13 };

/// 找出涵蓋位置 `at` 的交錯區塊並回傳其步距；區塊以起點與步距表示。
fn stride_covering(blocks: &[(usize, usize)], at: usize) -> Option<usize> {
    blocks.iter().find(|&&(start, stride)| (start..start + stride).contains(&at)).map(|block| block.1)
}

/// 把紀錄中的陣列位置轉成可選偏移；全為 1 的哨兵值代表沒有該陣列。
fn present_offset(value: u32) -> Option<usize> {
    (value != ABSENT_ARRAY).then_some(value as usize)
}

impl<'a> Pmg<'a> {
    /// 依版本字辨識版式；不支援的版本回傳 `None`。
    pub fn read(data: &'a [u8]) -> Option<Self> {
        let version = read_u32_at(data, 0)?;
        let offsets = match version {
            0x506d_6715 => &OFFSETS_V15,
            0x506d_6714 => &OFFSETS_V14,
            0x506d_6713 => &OFFSETS_V13,
            0x506d_6712 => &OFFSETS_V12,
            _ => return None,
        };
        debug_assert!((EARLIEST_SUPPORTED..=CURRENT).contains(&version));
        Some(Self { data, offsets, version })
    }

    fn table_fits(&self, table_at: usize, count: usize, size: usize) -> bool {
        count == 0
            || self
                .offset_at(table_at)
                .and_then(|start| start.checked_add(count.checked_mul(size)?))
                .is_some_and(|end| end <= self.data.len())
    }

    fn u32_at(&self, at: usize) -> Option<u32> {
        read_u32_at(self.data, at)
    }

    fn offset_at(&self, at: usize) -> Option<usize> {
        self.u32_at(at).map(|value| value as usize)
    }

    fn f32_at(&self, at: usize) -> Option<f32> {
        self.u32_at(at).map(f32::from_bits)
    }

    fn vec3_at(&self, at: usize) -> Option<[f32; 3]> {
        Some([self.f32_at(at)?, self.f32_at(at + 4)?, self.f32_at(at + 8)?])
    }

    /// 讀取八個位元組組成的名稱代碼，低位在前。
    fn token_at(&self, at: usize) -> Option<u64> {
        Some(u64::from(self.u32_at(at)?) | u64::from(self.u32_at(at + 4)?) << 32)
    }

    /// 表格中第 `index` 筆紀錄的起點；表格位置或乘加溢位時回傳 `None`。
    fn nth_record(&self, table_field: usize, index: usize, record_len: usize) -> Option<usize> {
        self.offset_at(table_field)?.checked_add(index.checked_mul(record_len)?)
    }

    /// 零件總數；其紀錄表超出檔案時回傳 `None`。
    pub fn piece_count(&self) -> Option<usize> {
        let count = self.offset_at(PIECE_TOTAL_AT)?;
        self.table_fits(self.offsets.pieces_table_at, count, self.offsets.piece_record_len).then_some(count)
    }

    /// 部件總數；其紀錄表超出檔案時回傳 `None`。
    pub fn part_count(&self) -> Option<usize> {
        let count = self.offset_at(PART_TOTAL_AT)?;
        self.table_fits(self.offsets.parts_table_at, count, PART_RECORD_LEN).then_some(count)
    }

    /// 模型整體邊界盒的最小角與最大角。
    pub fn model_box(&self) -> Option<([f32; 3], [f32; 3])> {
        Some((self.vec3_at(self.offsets.model_box_at)?, self.vec3_at(self.offsets.model_box_at + 12)?))
    }

    /// 定位點紀錄表的起點。
    pub fn locators_at(&self) -> Option<usize> {
        self.offset_at(self.offsets.locators_table_at)
    }

    /// 讀取第 `part` 個部件的名稱與範圍。
    pub fn part(&self, part: usize) -> Option<Part> {
        let record = self.nth_record(self.offsets.parts_table_at, part, PART_RECORD_LEN)?;
        let name = Some(self.token_at(record)?).filter(|&name| name != 0);
        let range = |count: usize, first: usize| first..first.saturating_add(count);
        Some(Part {
            name,
            pieces: range(self.offset_at(record + 8)?, self.offset_at(record + 12)?),
            locators: range(self.offset_at(record + 16)?, self.offset_at(record + 20)?),
        })
    }

    /// 第 `piece` 個零件所用材質的編號。
    pub fn material(&self, piece: usize) -> Option<usize> {
        self.offset_at(self.piece_record_at(piece)? + self.offsets.material_at)
    }

    fn piece_record_at(&self, piece: usize) -> Option<usize> {
        self.nth_record(self.offsets.pieces_table_at, piece, self.offsets.piece_record_len)
    }

    /// 讀取第 `piece` 個零件的完整紀錄，並推算其頂點步距。
    pub fn piece(&self, piece: usize) -> Option<Piece> {
        let offsets = self.offsets;
        let record = self.piece_record_at(piece)?;
        let field = |at: usize| self.u32_at(record + at);
        let (indices, vertices) = (field(0)? as usize, field(4)? as usize);
        let positions = field(offsets.positions_at)? as usize;
        let colours = field(offsets.colours_at)?;
        let coordinates = field(offsets.uv_at)?;
        let (stride, colour_stride, coordinates) = match offsets.packing {
            VertexPacking::StrideInRecord(at) => {
                let stride = field(at)? as usize;
                (stride, stride, (coordinates != ABSENT_ARRAY).then_some((coordinates as usize, stride)))
            }
            VertexPacking::InterleavedBlocks => {
                let block_list = self.infer_block_strides(piece, vertices)?;
                let stride_of = |at: usize| stride_covering(&block_list, at);
                let colour_stride = if colours == ABSENT_ARRAY { 0 } else { stride_of(colours as usize)? };
                let coordinates = (coordinates != ABSENT_ARRAY)
                    .then(|| stride_of(coordinates as usize).map(|stride| (coordinates as usize, stride)))
                    .flatten();
                (stride_of(positions)?, colour_stride, coordinates)
            }
            VertexPacking::PerAttribute => (12, 4, None),
        };
        Some(Piece {
            indices,
            vertices,
            material: field(offsets.material_at)? as usize,
            min: self.vec3_at(record + offsets.piece_box_at)?,
            max: self.vec3_at(record + offsets.piece_box_at + 12)?,
            positions,
            stride,
            colours: present_offset(colours),
            colour_stride,
            coordinates: coordinates.map(|(at, _)| at),
            coordinate_stride: coordinates.map_or(0, |(_, stride)| stride),
            index_at: field(offsets.indices_at)? as usize,
        })
    }

    /// 零件紀錄中已宣告的陣列起點，由低至高排列並去除重複。
    fn declared_array_starts(&self, record: usize) -> Option<Vec<usize>> {
        let offsets = self.offsets;
        let fields = [offsets.positions_at, offsets.normals_at, offsets.uv_at, offsets.colours_at];
        let mut arrays = Vec::new();
        for &field in fields.iter().chain(offsets.extra_arrays) {
            match self.u32_at(record + field)? {
                ABSENT_ARRAY => {}
                at => arrays.push(at as usize),
            }
        }
        arrays.sort_unstable();
        arrays.dedup();
        Some(arrays)
    }

    /// 推算不保存步距的版式中，各交錯區塊的起點與步距。
    fn infer_block_strides(&self, piece: usize, vertices: usize) -> Option<Vec<(usize, usize)>> {
        if vertices == 0 {
            return None;
        }
        let offsets = self.offsets;
        let own = self.declared_array_starts(self.piece_record_at(piece)?)?;
        let mut others = vec![self.data.len()];
        for other in 0..self.piece_count()? {
            let record = self.piece_record_at(other)?;
            others.push(self.offset_at(record + offsets.indices_at)?);
            if other != piece {
                others.extend(self.declared_array_starts(record)?);
            }
        }
        let mut block_list = Vec::new();
        let mut next = 0;
        while let Some(&start) = own.get(next) {
            let foreign = others.iter().copied().filter(|&at| at > start).min()?;
            let mut ends: Vec<usize> = own.iter().copied().filter(|&at| at > start && at < foreign).collect();
            ends.push(foreign);
            let fits = |end: usize| {
                let span = end - start;
                let stride = span / vertices;
                let within = own.iter().filter(|&&at| at >= start && at < end).all(|&at| at - start + 4 <= stride);
                (span.is_multiple_of(vertices) && stride >= 4 && within).then_some(stride)
            };
            let (end, stride) = ends.iter().rev().find_map(|&end| Some((end, fits(end)?)))?;
            block_list.push((start, stride));
            next = own.iter().position(|&at| at >= end).unwrap_or(own.len());
        }
        Some(block_list)
    }

    /// 零件第 `index` 個頂點的位置。
    pub fn position(&self, piece: &Piece, index: usize) -> Option<[f32; 3]> {
        if index >= piece.vertices {
            return None;
        }
        self.vec3_at(piece.positions.checked_add(index.checked_mul(piece.stride)?)?)
    }

    /// 零件第 `index` 個頂點的第一組紋理座標。
    pub fn coordinate(&self, piece: &Piece, index: usize) -> Option<[f32; 2]> {
        if index >= piece.vertices {
            return None;
        }
        let at = piece.coordinates?.checked_add(index.checked_mul(piece.coordinate_stride)?)?;
        Some([self.f32_at(at)?, self.f32_at(at + 4)?])
    }

    /// 讀取第 `index` 個定位點。
    pub fn locator(&self, index: usize) -> Option<Locator> {
        let at = self.nth_record(self.offsets.locators_table_at, index, LOCATOR_SIZE)?;
        Some(Locator {
            name: self.token_at(at)?,
            position: self.vec3_at(at + 8)?,
            rotation: [self.f32_at(at + 24)?, self.f32_at(at + 28)?, self.f32_at(at + 32)?, self.f32_at(at + 36)?],
        })
    }

    /// 頂點顏色的透明度（0 至 1）；沒有顏色陣列時為 1。
    pub fn alpha(&self, piece: &Piece, index: usize) -> f32 {
        piece
            .colours
            .and_then(|colours| colours.checked_add(index.checked_mul(piece.colour_stride)?)?.checked_add(3))
            .and_then(|at| self.data.get(at))
            .map_or(1.0, |&alpha| f32::from(alpha) / 255.0)
    }

    /// 零件索引表中的第 `which` 個索引。
    pub fn index(&self, piece: &Piece, which: usize) -> Option<usize> {
        if which >= piece.indices {
            return None;
        }
        let at = piece.index_at.checked_add(which.checked_mul(2)?)?;
        Some(u16::from_le_bytes(self.data.get(at..at.checked_add(2)?)?.try_into().ok()?) as usize)
    }

    /// 零件邊界盒；儲存值包不住頂點時改用頂點本身的範圍。
    pub fn bounds(&self, piece: &Piece) -> ([f32; 3], [f32; 3]) {
        let size = (0..3).map(|axis| piece.max[axis] - piece.min[axis]).fold(0.0f32, f32::max);
        let slack = BOX_SLACK + BOX_SLACK * size;
        let corners = || (0..self.held_vertices(piece)).filter_map(|index| self.position(piece, index));
        let held = corners()
            .all(|c| (0..3).all(|axis| c[axis] >= piece.min[axis] - slack && c[axis] <= piece.max[axis] + slack));
        if held || piece.vertices == 0 {
            return (piece.min, piece.max);
        }
        corners().fold(([f32::MAX; 3], [f32::MIN; 3]), |(mut min, mut max), c| {
            for axis in 0..3 {
                min[axis] = min[axis].min(c[axis]);
                max[axis] = max[axis].max(c[axis]);
            }
            (min, max)
        })
    }

    /// 檔案中實際存在的頂點數量（以檔案長度封頂）。
    pub fn held_vertices(&self, piece: &Piece) -> usize {
        let Some(room) = self.data.len().checked_sub(piece.positions.saturating_add(12)) else { return 0 };
        match piece.stride {
            0 => piece.vertices.min(1),
            stride => piece.vertices.min(room / stride + 1),
        }
    }

    /// 零件的三角形列表；讀不到或含非有限座標的三角形略去。
    pub fn triangles(&self, piece: &Piece) -> Vec<[[f32; 3]; 3]> {
        let vertex = |which: usize| -> Option<[f32; 3]> {
            self.position(piece, self.index(piece, which)?).filter(|corner| corner.iter().all(|v| v.is_finite()))
        };
        (0..self.held_indices(piece) / 3 * 3)
            .step_by(3)
            .filter_map(|first| Some([vertex(first)?, vertex(first + 1)?, vertex(first + 2)?]))
            .collect()
    }

    /// 檔案中實際存在的索引數量（以檔案長度封頂）。
    pub fn held_indices(&self, piece: &Piece) -> usize {
        piece.indices.min(self.data.len().saturating_sub(piece.index_at) / 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_u32(data: &mut Vec<u8>, at: usize, value: u32) {
        if data.len() < at + 4 {
            data.resize(at + 4, 0);
        }
        data[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn write_f32(data: &mut Vec<u8>, at: usize, value: f32) {
        write_u32(data, at, value.to_bits());
    }

    fn expected_corner(p: usize, v: usize) -> [f32; 3] {
        [(10 * p + v) as f32, v as f32, -(v as f32)]
    }

    fn build_legacy_model(version: u32, pieces: usize, arrange: impl Fn(usize) -> ([u32; 4], usize, usize)) -> Vec<u8> {
        let mut data = Vec::new();
        write_u32(&mut data, 0, version);
        write_u32(&mut data, 4, pieces as u32);
        write_u32(&mut data, 72, 200);
        let mut indices_at = 0usize;
        for p in 0..pieces {
            let ([positions, _, coordinates, colours], stride, colour_stride) = arrange(p);
            for v in 0..3 {
                let at = positions as usize + v * stride;
                for (axis, value) in expected_corner(p, v).into_iter().enumerate() {
                    write_f32(&mut data, at + 4 * axis, value);
                }
                if colours != ABSENT_ARRAY {
                    write_u32(&mut data, colours as usize + v * colour_stride, ((10 * p + v) as u32) << 24 | 0x80_8080);
                }
            }
            indices_at = indices_at.max(positions as usize + 3 * stride);
            if colours != ABSENT_ARRAY && !(positions..positions + stride as u32).contains(&colours) {
                let apart = |at: u32| at != ABSENT_ARRAY && !(positions..positions + stride as u32).contains(&at);
                let start = if apart(coordinates) { colours.min(coordinates) } else { colours };
                indices_at = indices_at.max(start as usize + 3 * colour_stride);
            }
        }
        data.resize(data.len().max(indices_at), 0);
        for p in 0..pieces {
            let record = 200 + 104 * p;
            let (arrays, _, _) = arrange(p);
            write_u32(&mut data, record, 3);
            write_u32(&mut data, record + 4, 3);
            write_u32(&mut data, record + 20, p as u32);
            for (i, at) in arrays.into_iter().enumerate() {
                write_u32(&mut data, record + 64 + 4 * i, at);
            }
            write_u32(&mut data, record + 80, ABSENT_ARRAY);
            write_u32(&mut data, record + 84, ABSENT_ARRAY);
            let at = indices_at + 6 * p;
            write_u32(&mut data, record + 88, at as u32);
            for (k, index) in [0u16, 1, 2].into_iter().enumerate() {
                if data.len() < at + 2 * k + 2 {
                    data.resize(at + 2 * k + 2, 0);
                }
                data[at + 2 * k..at + 2 * k + 2].copy_from_slice(&index.to_le_bytes());
            }
        }
        data
    }

    fn verify_pieces(data: &[u8], pieces: usize, strides: (usize, usize)) {
        let model = Pmg::read(data).expect("a format read");
        assert_eq!(model.piece_count(), Some(pieces));
        for p in 0..pieces {
            let piece = model.piece(p).expect("its record");
            assert_eq!((piece.stride, piece.colour_stride, piece.material), (strides.0, strides.1, p));
            for v in 0..3 {
                assert_eq!(model.index(&piece, v), Some(v));
                assert_eq!(model.position(&piece, v), Some(expected_corner(p, v)));
                assert_eq!(model.alpha(&piece, v), (10 * p + v) as f32 / 255.0);
            }
            assert_eq!(model.position(&piece, 3), None);
            assert_eq!(model.triangles(&piece), [[expected_corner(p, 0), expected_corner(p, 1), expected_corner(p, 2)]]);
        }
    }

    fn verify_uv(data: &[u8], pieces: usize, arrange: impl Fn(usize) -> Option<(usize, usize)>) {
        let model = Pmg::read(data).expect("a format read");
        for p in 0..pieces {
            let piece = model.piece(p).expect("its record");
            assert_eq!(piece.coordinates.map(|at| (at, piece.coordinate_stride)), arrange(p), "piece {p}");
        }
    }

    #[test]
    fn an_old_models_vertices_in_one_block_each() {
        let data = build_legacy_model(0x506d_6713, 3, |p| {
            let at = 1000 + 3 * 36 * p as u32;
            ([at, at + 12, at + 28, at + 24], 36, 36)
        });
        verify_pieces(&data, 3, (36, 36));
        verify_uv(&data, 3, |p| Some((1000 + 3 * 36 * p + 28, 36)));
    }

    #[test]
    fn an_old_models_vertices_in_two_blocks_each() {
        let data = build_legacy_model(0x506d_6713, 3, |p| {
            let (first, second) = (1000 + 3 * 24 * p as u32, 1000 + 3 * 24 * 3 + 3 * 12 * p as u32);
            ([first, first + 12, second + 4, second], 24, 12)
        });
        verify_pieces(&data, 3, (24, 12));
        verify_uv(&data, 3, |p| Some((1000 + 3 * 24 * 3 + 3 * 12 * p + 4, 12)));
    }

    #[test]
    fn a_block_read_whatever_array_starts_it() {
        let data = build_legacy_model(0x506d_6713, 3, |p| {
            let (first, second) = (1000 + 3 * 24 * p as u32, 1000 + 3 * 24 * 3 + 3 * 12 * p as u32);
            ([first, first + 12, second, second + 8], 24, 12)
        });
        verify_pieces(&data, 3, (24, 12));
        verify_uv(&data, 3, |p| Some((1000 + 3 * 24 * 3 + 3 * 12 * p, 12)));
    }

    #[test]
    fn an_array_of_the_records_more_is_one_of_its_vertex() {
        let mut data = build_legacy_model(0x506d_6713, 2, |p| {
            let at = 1000 + 3 * 52 * p as u32;
            ([at, at + 12, at + 44, at + 40], 52, 52)
        });
        for p in 0..2 {
            write_u32(&mut data, 200 + 104 * p + 84, 1000 + 3 * 52 * p as u32 + 24);
        }
        verify_pieces(&data, 2, (52, 52));
    }

    #[test]
    fn the_oldest_models_arrays_apart() {
        let data = build_legacy_model(0x506d_6712, 2, |p| {
            let at = 1000 + 3 * 44 * p as u32;
            ([at, at + 36, at + 72, at + 120], 12, 4)
        });
        verify_pieces(&data, 2, (12, 4));
        verify_uv(&data, 2, |_| None);
        let data = build_legacy_model(0x506d_6712, 1, |_| ([1000, 1036, 1072, ABSENT_ARRAY], 12, 4));
        let model = Pmg::read(&data).unwrap();
        let piece = model.piece(0).unwrap();
        assert_eq!((piece.colours, model.alpha(&piece, 0)), (None, 1.0));
    }

    #[test]
    fn each_formats_header_read_at_its_own_places() {
        for (version, box_at, parts_at, locators_at, pieces_at) in
            [(0x506d_6715, 48, 76, 80, 84), (0x506d_6714, 40, 68, 72, 76), (0x506d_6713, 36, 64, 68, 72)]
        {
            let mut data = Vec::new();
            write_u32(&mut data, 0, version);
            write_u32(&mut data, 8, 1);
            for axis in 0..3 {
                write_f32(&mut data, box_at + 4 * axis, -1.0 - axis as f32);
                write_f32(&mut data, box_at + 12 + 4 * axis, 1.0 + axis as f32);
            }
            write_u32(&mut data, parts_at, 300);
            write_u32(&mut data, locators_at, 400);
            write_u32(&mut data, pieces_at, 500);
            for (at, value) in [(0, 0x1234), (4, 0), (8, 2), (12, 5), (16, 1), (20, 3)] {
                write_u32(&mut data, 300 + at, value);
            }
            let locator = 400 + 3 * LOCATOR_SIZE;
            write_u32(&mut data, locator, 0x5678);
            for (index, value) in [1.5, -2.0, 0.25, 1.0, 0.5, 0.0, -0.5, 0.0].into_iter().enumerate() {
                write_f32(&mut data, locator + 8 + 4 * index, value);
            }
            let model = Pmg::read(&data).unwrap();
            assert_eq!(model.model_box(), Some(([-1.0, -2.0, -3.0], [1.0, 2.0, 3.0])));
            assert_eq!(model.locators_at(), Some(400));
            let read = Locator { name: 0x5678, position: [1.5, -2.0, 0.25], rotation: [0.5, 0.0, -0.5, 0.0] };
            assert_eq!(model.locator(3), Some(read));
            assert_eq!(model.locator(4), None, "past the file");
            assert_eq!(model.part(0), Some(Part { name: Some(0x1234), pieces: 5..7, locators: 3..4 }));
        }
        assert!(Pmg::read(&0x506d_6716u32.to_le_bytes()).is_none());
        for (version, box_at) in [(0x506d_6715u32, 48), (0x506d_6713, 36)] {
            let mut data = Vec::new();
            write_u32(&mut data, 0, version);
            write_u32(&mut data, 4, 1_000_000_000);
            write_u32(&mut data, 100, 0);
            write_f32(&mut data, box_at + 12, 1.0);
            let model = Pmg::read(&data).unwrap();
            assert_eq!((model.piece_count(), model.part_count()), (None, Some(0)), "{version:x}");
            assert_eq!(model.model_box(), Some(([0.0; 3], [1.0, 0.0, 0.0])), "{version:x}");
            write_u32(&mut data, 4, 0);
            write_u32(&mut data, 8, 1_000_000_000);
            let model = Pmg::read(&data).unwrap();
            assert_eq!((model.piece_count(), model.part_count()), (Some(0), None), "{version:x}");
        }
        assert!(Pmg::read(&0x506d_6711u32.to_le_bytes()).is_none());
    }

    #[test]
    fn a_pieces_vertices_are_only_those_in_the_file() {
        let mut data = build_legacy_model(0x506d_6713, 1, |_| ([1000, 1012, 1028, 1024], 36, 36));
        let model = Pmg::read(&data).unwrap();
        assert_eq!(model.held_vertices(&model.piece(0).unwrap()), 3);
        write_u32(&mut data, 200 + 4, u32::MAX);
        let model = Pmg::read(&data).unwrap();
        let piece = Piece { stride: 36, ..model.piece(0).unwrap_or(Piece { vertices: u32::MAX as usize, ..EMPTY_PIECE }) };
        assert!(model.held_vertices(&piece) <= data.len() / 36 + 1);
        let started = std::time::Instant::now();
        let _ = model.bounds(&piece);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert!(model.held_vertices(&Piece { stride: 0, ..piece }) <= 1);
    }

    #[test]
    fn a_piece_of_no_vertices_draws_nothing_and_a_damaged_index_count_ends() {
        let mut data = build_legacy_model(0x506d_6713, 3, |p| {
            let at = 1000 + 3 * 36 * p as u32;
            ([at, at + 12, at + 28, at + 24], 36, 36)
        });
        write_u32(&mut data, 200 + 104 + 4, 0);
        let model = Pmg::read(&data).unwrap();
        assert_eq!(model.piece(1), None);
        for p in [0, 2] {
            let piece = model.piece(p).expect("its record");
            assert_eq!(model.triangles(&piece), [[expected_corner(p, 0), expected_corner(p, 1), expected_corner(p, 2)]]);
        }
        let piece = Piece { indices: 3, index_at: 1000, ..EMPTY_PIECE };
        assert_eq!((model.held_vertices(&piece), model.position(&piece, 0)), (0, None));
        assert!(model.triangles(&piece).is_empty());
        assert_eq!(model.bounds(&piece), (EMPTY_PIECE.min, EMPTY_PIECE.max));
        let piece = model.piece(0).unwrap();
        let damaged = Piece { indices: u32::MAX as usize, ..piece };
        assert!(model.held_indices(&damaged) <= data.len() / 2);
        let started = std::time::Instant::now();
        let _ = model.triangles(&damaged);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    const EMPTY_PIECE: Piece = Piece {
        indices: 0,
        vertices: 0,
        material: 0,
        min: [0.0; 3],
        max: [0.0; 3],
        positions: 1000,
        stride: 36,
        colours: None,
        colour_stride: 36,
        coordinates: None,
        coordinate_stride: 0,
        index_at: 0,
    };

    #[test]
    fn a_box_that_doesnt_hold_its_vertices_is_theirs() {
        let mut data = build_legacy_model(0x506d_6713, 1, |_| ([1000, 1012, 1028, 1024], 36, 36));
        for (at, value) in [(40, -2.0), (44, 0.0), (48, -2.0), (52, 0.0), (56, 2.0), (60, 0.0)] {
            write_f32(&mut data, 200 + at, value);
        }
        let model = Pmg::read(&data).unwrap();
        let piece = model.piece(0).unwrap();
        assert_eq!(model.bounds(&piece), ([0.0, 0.0, -2.0], [2.0, 2.0, 0.0]));
        for (at, value) in [(40, -1.0), (44, -1.0), (48, -3.0), (52, 3.0), (56, 3.0), (60, 1.0)] {
            write_f32(&mut data, 200 + at, value);
        }
        let model = Pmg::read(&data).unwrap();
        let piece = model.piece(0).unwrap();
        assert_eq!(model.bounds(&piece), ([-1.0, -1.0, -3.0], [3.0, 3.0, 1.0]));
    }

    #[test]
    fn unknown_version_and_short_input_are_rejected() {
        assert!(Pmg::read(&[]).is_none());
        assert!(Pmg::read(&[0x15, 0x67]).is_none());
        assert!(Pmg::read(&0u32.to_le_bytes()).is_none());
    }

    #[test]
    fn absent_colour_array_reports_full_alpha() {
        let data = build_legacy_model(0x506d_6712, 1, |_| ([1000, 1036, 1072, ABSENT_ARRAY], 12, 4));
        let model = Pmg::read(&data).unwrap();
        let piece = model.piece(0).unwrap();
        assert_eq!(model.alpha(&piece, 99), 1.0);
        assert_eq!(model.coordinate(&piece, 0), None);
    }
}
