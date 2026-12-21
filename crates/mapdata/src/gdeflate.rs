//! GDeflate 解壓：遊戲封存檔存放紋理時採用的壓縮方式（HashFS v2）。
//! 本質上是 DEFLATE（RFC 1951，另加 DEFLATE64 的長長度與長距離），
//! 但編碼被拆散到 32 條交錯的位元串流之中，讓 GPU 能平行解碼；
//! 資料以 64 KiB 為一塊（tile）切分。本實作依其規格草案
//! （draft-uralsky-gdeflate）及參考解碼器的讀取次序撰寫
//! （NVIDIA 為 DirectStorage 提供的 libdeflate 分支，Apache-2.0，
//! 見 THIRD_PARTY_NOTICES.md）。
//!
//! 串流格式要點：
//! - 檔頭依序為編解碼器編號 4 與其補數（各 u8）、tile 數目（u16），
//!   接著一個 u32，其第 2..20 位元是最後一塊的未壓縮大小
//!   （0 代表整塊 64 KiB）；其後每塊一個 u32（第一個是最後一塊的
//!   壓縮後大小，其餘是各塊在表格之後的起始偏移），最後才是各塊本體。
//! - 每塊之內，32 條串流各先讀入一個 32 位元字，次序固定。
//!   之後輪流從各串流讀編碼；某串流被讀過後若剩不足 32 位元，
//!   立即從塊中補入下一個字，所以字的出現次序正好是被需要的次序。
//! - 區塊檔頭來自串流 0；碼長編碼、碼長本身與區塊符號則逐條串流
//!   輪流讀取。複製指令的長度佔用其串流的一輪，距離在同一串流的
//!   下一輪才讀，屆時才真正複製（空間事先已預留）。
//!   區塊結束符號之後再多走一整輪，把仍在等待距離的複製做完。
//!   儲存型區塊的長度是串流 0 上的 16 位元（無補數、無對齊），
//!   其位元組逐條串流輪流讀取。

/// 交錯的位元串流數目。
const LANES: usize = 32;
/// 串流讀越過塊尾多少位元組仍未結束，便視為損壞：每條串流幾個字的
/// 餘量（完好的塊在最後一輪最多各補一次字）。
const OVERRUN_LIMIT: usize = LANES * 4 * 4;
/// 一塊解壓後的大小。
const TILE_BYTES: usize = 65536;
/// 檔頭的編解碼器編號。
const CODEC_TAG: u8 = 4;

/// 解開一條 tile 串流，預期得到 `size` 個位元組；
/// 若輸入不是這種串流、或解不開，回傳 `None`。
pub fn decompress(data: &[u8], size: usize) -> Option<Vec<u8>> {
    let head = data.get(..8)?;
    if head[0] != CODEC_TAG || head[1] != CODEC_TAG ^ 0xff {
        return None;
    }
    let tile_count = usize::from(u16::from_le_bytes([head[2], head[3]]));
    let tail_word = u32::from_le_bytes(head[4..8].try_into().unwrap());
    let last_len = ((tail_word >> 2) & 0x3ffff) as usize;
    let table = data.get(8..8 + tile_count * 4)?;
    let table_word = |i: usize| {
        u32::from_le_bytes(table[i * 4..i * 4 + 4].try_into().unwrap()) as usize
    };
    let body = &data[8 + tile_count * 4..];
    // 各塊合計不可能超過宣稱的大小，單一封存項目亦有上限。大小來自
    // 封存檔、不可盡信：預留的空間只隨真正解出的塊數增長，
    // 與 archive::starting_room 的做法一致。
    if size > tile_count * TILE_BYTES || size > crate::archive::MOST_ENTRY {
        return None;
    }
    let mut out = Vec::with_capacity(crate::archive::starting_room(data.len(), size));
    for index in 0..tile_count {
        let begin = if index == 0 { 0 } else { table_word(index) };
        let finish = if index + 1 < tile_count {
            table_word(index + 1)
        } else {
            begin + table_word(0)
        };
        let expect = if index + 1 == tile_count && last_len != 0 {
            last_len
        } else {
            TILE_BYTES
        };
        let chunk = TileDecoder::new(body.get(begin..finish)?).run(expect)?;
        out.extend(chunk);
    }
    (out.len() == size).then_some(out)
}

/// 一塊的解碼器狀態：32 條位元串流、目前輪到哪一條，
/// 以及等待距離的複製指令（按串流記下目的地與長度）。
struct TileDecoder<'a> {
    /// 本塊的壓縮位元組。
    bytes: &'a [u8],
    /// 下一個待讀字在 `bytes` 中的位置。
    cursor: usize,
    /// 每條串流已緩衝的位元，低位先讀。
    accum: [u64; LANES],
    /// 每條串流緩衝中有效的位元數。
    held: [u32; LANES],
    /// 每條串流緩衝頂端有多少位元是塊尾之後補入的填充零。
    padding: [u32; LANES],
    /// 是否曾把填充位元當成資料讀走：代表塊被截短
    /// （完好的塊，其編碼全在塊內）。
    used_padding: bool,
    /// 目前輪到的串流編號。
    lane: usize,
    /// 各串流等待距離的複製：（目的地偏移，長度）。
    pending: [Option<(usize, usize)>; LANES],
}

impl<'a> TileDecoder<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        let mut decoder = TileDecoder {
            bytes,
            cursor: 0,
            accum: [0; LANES],
            held: [0; LANES],
            padding: [0; LANES],
            used_padding: false,
            lane: 0,
            pending: [None; LANES],
        };
        // 每條串流先各讀入一個字：逐輪推進正好做到這件事。
        for _ in 0..LANES {
            decoder.advance();
        }
        decoder
    }

    /// 把目前串流補到至少 32 位元；越過塊尾的部分以零填充。
    fn top_up(&mut self) {
        let lane = self.lane;
        if self.held[lane] >= 32 {
            return;
        }
        let rest = self.bytes.get(self.cursor..).unwrap_or_default();
        let present = rest.len().min(4);
        let mut word = [0u8; 4];
        word[..present].copy_from_slice(&rest[..present]);
        self.padding[lane] += (4 - present as u32) * 8;
        self.cursor += 4;
        self.accum[lane] |= u64::from(u32::from_le_bytes(word)) << self.held[lane];
        self.held[lane] += 32;
    }

    /// 補好目前串流，然後輪到下一條。
    fn advance(&mut self) {
        self.top_up();
        self.lane = (self.lane + 1) % LANES;
    }

    /// 從目前串流取走低端的 `n` 個位元。
    fn read_bits(&mut self, n: u32) -> Option<u32> {
        let lane = self.lane;
        if n > self.held[lane] {
            return None;
        }
        let value = (self.accum[lane] & ((1u64 << n) - 1)) as u32;
        self.accum[lane] >>= n;
        // 位元自低端消耗：先耗真實位元，耗盡後便進入填充區。
        let real = self.held[lane] - self.padding[lane];
        if n > real {
            self.used_padding = true;
            self.padding[lane] -= n - real;
        }
        self.held[lane] -= n;
        Some(value)
    }

    /// 從目前串流讀下一個符號；編碼的位元逐個先到先讀。
    fn read_symbol(&mut self, code: &CanonCode) -> Option<u16> {
        let (mut value, mut first, mut index) = (0i32, 0i32, 0i32);
        for length in 1..=15 {
            value |= self.read_bits(1)? as i32;
            let count = i32::from(code.per_length[length]);
            if value - first < count {
                return code.ordered.get((index + value - first) as usize).copied();
            }
            index += count;
            first = (first + count) << 1;
            value <<= 1;
        }
        None
    }

    /// 串流是否已遠遠讀越塊尾：到此仍未結束的塊永遠不會結束
    /// （塊尾之後讀到的全是零，會無止境解出空區塊）。
    fn overrun(&self) -> bool {
        self.used_padding || self.cursor > self.bytes.len() + OVERRUN_LIMIT
    }

    /// 解開整塊，預期得到 `size` 個位元組。
    fn run(mut self, size: usize) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(size);
        loop {
            if self.overrun() {
                return None;
            }
            self.lane = 0;
            let is_final = self.read_bits(1)? == 1;
            let kind = self.read_bits(2)?;
            self.top_up();
            match kind {
                0 => self.run_stored(&mut out, size)?,
                1 | 2 => self.run_compressed(&mut out, size, kind == 2)?,
                _ => return None,
            }
            if out.len() > size {
                return None;
            }
            if is_final {
                return (out.len() == size && !self.used_padding).then_some(out);
            }
        }
    }

    /// 儲存型區塊：16 位元長度在串流 0，位元組逐條串流輪流讀。
    fn run_stored(&mut self, out: &mut Vec<u8>, size: usize) -> Option<()> {
        let length = self.read_bits(16)?;
        if out.len() + length as usize > size {
            return None;
        }
        for _ in 0..length {
            out.push(self.read_bits(8)? as u8);
            self.advance();
        }
        // 區塊結尾要走滿一輪（處理等待中的複製；此處沒有）。
        for _ in 0..LANES {
            self.advance();
        }
        Some(())
    }

    /// 壓縮型區塊：固定編碼或動態編碼，符號逐條串流輪流讀。
    fn run_compressed(&mut self, out: &mut Vec<u8>, size: usize, dynamic: bool) -> Option<()> {
        let (literals, distances) = if dynamic {
            self.read_dynamic_tables()?
        } else {
            fixed_tables()
        };
        self.lane = 0;
        loop {
            if self.pending[self.lane].is_some() {
                self.finish_copy(out, &distances)?;
            } else {
                if out.len() > size || self.overrun() {
                    return None;
                }
                match self.read_symbol(&literals)? {
                    symbol @ 0..=255 => out.push(symbol as u8),
                    256 => break,
                    symbol => {
                        let slot = usize::from(symbol - 257);
                        let (base, extra) = *LENGTH_TABLE.get(slot)?;
                        let length = base as usize + self.read_bits(extra)? as usize;
                        // 先預留空間並記下待辦，距離留待本串流下一輪。
                        self.pending[self.lane] = Some((out.len(), length));
                        out.resize(out.len() + length, 0);
                    }
                }
            }
            self.advance();
        }
        // 區塊結束後再走一輪，把仍等待距離的複製逐一完成。
        for _ in 0..LANES {
            if self.pending[self.lane].is_some() {
                self.finish_copy(out, &distances)?;
            }
            self.advance();
        }
        Some(())
    }

    /// 完成目前串流等待中的複製：此刻才讀它的距離編碼。
    fn finish_copy(&mut self, out: &mut [u8], distances: &CanonCode) -> Option<()> {
        let (dest, length) = self.pending[self.lane].take()?;
        let (base, extra) = *DISTANCE_TABLE.get(usize::from(self.read_symbol(distances)?))?;
        let distance = base as usize + self.read_bits(extra)? as usize;
        let source = dest.checked_sub(distance)?;
        for i in 0..length {
            out[dest + i] = out[source + i];
        }
        Some(())
    }

    /// 動態區塊的編碼表：檔頭與碼長編碼先讀（串流 0 起、逐條輪流），
    /// 其後碼長本身亦逐條串流輪流讀。
    fn read_dynamic_tables(&mut self) -> Option<(CanonCode, CanonCode)> {
        // 碼長編碼的傳送次序（RFC 1951 3.2.7）。
        const CLEN_ORDER: [usize; 19] =
            [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
        let literal_count = self.read_bits(5)? as usize + 257;
        let distance_count = self.read_bits(5)? as usize + 1;
        let clen_count = self.read_bits(4)? as usize + 4;
        self.top_up();
        let mut clen_lengths = [0u8; 19];
        for &symbol in &CLEN_ORDER[..clen_count] {
            clen_lengths[symbol] = self.read_bits(3)? as u8;
            self.advance();
        }
        let precode = CanonCode::from_lengths(&clen_lengths)?;
        self.lane = 0;
        let total = literal_count + distance_count;
        let mut lengths = Vec::with_capacity(total);
        while lengths.len() < total {
            match self.read_symbol(&precode)? {
                length @ 0..=15 => lengths.push(length as u8),
                16 => {
                    let previous = *lengths.last()?;
                    let repeat = 3 + self.read_bits(2)? as usize;
                    lengths.extend(std::iter::repeat_n(previous, repeat));
                }
                17 => {
                    let repeat = 3 + self.read_bits(3)? as usize;
                    lengths.extend(std::iter::repeat_n(0, repeat));
                }
                _ => {
                    let repeat = 11 + self.read_bits(7)? as usize;
                    lengths.extend(std::iter::repeat_n(0, repeat));
                }
            }
            self.advance();
        }
        if lengths.len() > total {
            return None;
        }
        Some((
            CanonCode::from_lengths(&lengths[..literal_count])?,
            CanonCode::from_lengths(&lengths[literal_count..])?,
        ))
    }
}

/// 正規 Huffman 編碼：各長度有多少個編碼，及符號按編碼次序的排列。
struct CanonCode {
    per_length: [u16; 16],
    ordered: Vec<u16>,
}

impl CanonCode {
    /// 由每個符號的碼長建立編碼表；碼長超出 15 視為損壞。
    fn from_lengths(lengths: &[u8]) -> Option<Self> {
        let mut per_length = [0u16; 16];
        for &length in lengths {
            *per_length.get_mut(usize::from(length))? += 1;
        }
        per_length[0] = 0;
        // 每種長度的符號在 ordered 中的起始位置。
        let mut offsets = [0u16; 16];
        for length in 1..15 {
            offsets[length + 1] = offsets[length] + per_length[length];
        }
        let used = lengths.iter().filter(|&&length| length > 0).count();
        let mut ordered = vec![0u16; used];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length > 0 {
                let slot = &mut offsets[usize::from(length)];
                ordered[usize::from(*slot)] = symbol as u16;
                *slot += 1;
            }
        }
        Some(CanonCode { per_length, ordered })
    }
}

/// 固定編碼區塊的編碼表（RFC 1951 3.2.6）。
fn fixed_tables() -> (CanonCode, CanonCode) {
    let mut lengths = [0u8; 288];
    lengths[..144].fill(8);
    lengths[144..256].fill(9);
    lengths[256..280].fill(7);
    lengths[280..].fill(8);
    (
        CanonCode::from_lengths(&lengths).unwrap(),
        CanonCode::from_lengths(&[5; 32]).unwrap(),
    )
}

/// 長度編碼 257 至 285：基數與額外位元數（285 是 DEFLATE64 的：基數 3 加 16 位元）。
const LENGTH_TABLE: [(u32, u32); 29] = [
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 0),
    (11, 1),
    (13, 1),
    (15, 1),
    (17, 1),
    (19, 2),
    (23, 2),
    (27, 2),
    (31, 2),
    (35, 3),
    (43, 3),
    (51, 3),
    (59, 3),
    (67, 4),
    (83, 4),
    (99, 4),
    (115, 4),
    (131, 5),
    (163, 5),
    (195, 5),
    (227, 5),
    (3, 16),
];

/// 距離編碼 0 至 31：基數與額外位元數（30 與 31 是 DEFLATE64 的）。
const DISTANCE_TABLE: [(u32, u32); 32] = [
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 1),
    (7, 1),
    (9, 2),
    (13, 2),
    (17, 3),
    (25, 3),
    (33, 4),
    (49, 4),
    (65, 5),
    (97, 5),
    (129, 6),
    (193, 6),
    (257, 7),
    (385, 7),
    (513, 8),
    (769, 8),
    (1025, 9),
    (1537, 9),
    (2049, 10),
    (3073, 10),
    (4097, 11),
    (6145, 11),
    (8193, 12),
    (12289, 12),
    (16385, 13),
    (24577, 13),
    (32769, 14),
    (49153, 14),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// 製造一塊只含一個儲存型區塊的 tile：把每條串流的位元打包成字，
    /// 再按解碼器實際讀取的次序（重演其輪次安排）排列這些字。
    fn make_stored_tile(bytes: &[u8], is_final: bool) -> Vec<u8> {
        // 每條串流將被取走的位元（值、位元數），及解碼器的輪次安排。
        let mut streams: Vec<Vec<(u32, u32)>> = vec![Vec::new(); LANES];
        streams[0].push((u32::from(is_final), 3)); // BFINAL 加 BTYPE 00：儲存型
        streams[0].push((bytes.len() as u32, 16));
        let mut turns = Vec::new();
        for (i, &byte) in bytes.iter().enumerate() {
            streams[i % LANES].push((u32::from(byte), 8));
            turns.push(i % LANES);
        }
        // 把每條串流的位元打包成字；反轉後可由尾端逐個取用。
        let mut packed: Vec<Vec<u32>> = streams
            .iter()
            .map(|codes| {
                let mut words = Vec::new();
                let (mut acc, mut n) = (0u64, 0u32);
                for &(value, bits) in codes {
                    acc |= u64::from(value) << n;
                    n += bits;
                    while n >= 32 {
                        words.push(acc as u32);
                        acc >>= 32;
                        n -= 32;
                    }
                }
                words.push(acc as u32);
                words.reverse();
                words
            })
            .collect();
        // 重演解碼器的讀取：先是各串流的起始字，其後每次補字。
        let mut left = [0u32; LANES];
        let mut out = Vec::new();
        let mut read_word = |stream: usize, left: &mut [u32; LANES], out: &mut Vec<u8>| {
            if left[stream] < 32 {
                out.extend(packed[stream].pop().unwrap_or(0).to_le_bytes());
                left[stream] += 32;
            }
        };
        for stream in 0..LANES {
            read_word(stream, &mut left, &mut out);
        }
        // 檔頭在串流 0：先取 3 位元、檢查補字，再在同一輪取 16 位元長度。
        left[0] -= 3;
        read_word(0, &mut left, &mut out);
        left[0] -= 16;
        for &stream in &turns {
            left[stream] -= 8;
            read_word(stream, &mut left, &mut out);
        }
        // 區塊之後的一整輪（沒有等待中的複製），由下一條串流起。
        let next = turns.len() % LANES;
        for k in 0..LANES {
            read_word((next + k) % LANES, &mut left, &mut out);
        }
        out
    }

    /// 把一塊 tile 包成完整的 tile 串流。
    fn wrap_tile_stream(tile: &[u8], size: usize) -> Vec<u8> {
        let mut data = vec![CODEC_TAG, CODEC_TAG ^ 0xff, 1, 0];
        data.extend((((size % TILE_BYTES) as u32) << 2 | 1).to_le_bytes());
        data.extend((tile.len() as u32).to_le_bytes());
        data.extend(tile);
        data
    }

    #[test]
    fn stored_block_spread_over_the_lanes_unpacks() {
        let bytes: Vec<u8> = (0..100u32).map(|i| (i * 7 + 3) as u8).collect();
        let data = wrap_tile_stream(&make_stored_tile(&bytes, true), bytes.len());
        assert_eq!(decompress(&data, bytes.len()), Some(bytes));
    }

    #[test]
    fn non_stream_input_and_wrong_size_are_refused() {
        let bytes = [1u8, 2, 3];
        let data = wrap_tile_stream(&make_stored_tile(&bytes, true), bytes.len());
        assert_eq!(decompress(&data, 4), None);
        let mut wrong = data.clone();
        wrong[1] = 0;
        assert_eq!(decompress(&wrong, 3), None);
    }

    /// 在獨立執行緒解壓，令永不結束的解碼器令測試失敗而非掛起。
    fn decompress_within_a_second(data: Vec<u8>, size: usize) -> Option<Vec<u8>> {
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(decompress(&data, size));
        });
        result
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("the decoder didn't finish (or panicked)")
    }

    #[test]
    fn damaged_tiles_are_refused_without_panic_or_hang() {
        let bytes: Vec<u8> = (0..100u32).map(|i| i as u8).collect();
        let tile = make_stored_tile(&bytes, true);
        // 截短到資料之中（封存損壞、或寫入途中被讀取）。
        // 最後幾個字只是結尾一輪的補字、無編碼使用：截在那裏仍能完整解出。
        for keep in [0, 3, 17, tile.len() / 2] {
            assert_eq!(
                decompress_within_a_second(wrap_tile_stream(&tile[..keep], bytes.len()), bytes.len()),
                None
            );
        }
        assert_eq!(
            decompress_within_a_second(wrap_tile_stream(&tile[..tile.len() - 1], 100), 100),
            Some(bytes.clone())
        );
        // 塊尾之後的零、以及全零的塊：無止境的空區塊，永遠不是最後一個。
        assert_eq!(decompress_within_a_second(wrap_tile_stream(&[0; 64], 100), 100), None);
        assert_eq!(
            decompress_within_a_second(wrap_tile_stream(&[0; 4096], TILE_BYTES), TILE_BYTES),
            None
        );
    }

    #[test]
    fn claimed_size_beyond_the_tiles_is_refused_without_reserving_it() {
        let bytes = [1u8, 2, 3];
        let data = wrap_tile_stream(&make_stored_tile(&bytes, true), bytes.len());
        // 一塊不可能解出一太位元組：拒絕，且不先預留那個空間。
        assert_eq!(decompress_within_a_second(data, 1 << 40), None);
        // 任何項目亦不可能超過 MOST_ENTRY，不論其塊數宣稱多大
        // （65,535 塊即 4 GiB；只需幾百 KiB 的表格便能如此宣稱）。
        let tiles = 65_535usize;
        let mut many = vec![CODEC_TAG, CODEC_TAG ^ 0xff];
        many.extend((tiles as u16).to_le_bytes());
        many.extend(0u32.to_le_bytes());
        many.extend(std::iter::repeat_n(0u8, tiles * 4));
        assert_eq!(decompress_within_a_second(many, crate::archive::MOST_ENTRY + 1), None);
    }

    #[test]
    fn canonical_code_tables_are_built_in_code_order() {
        // RFC 1951 的例子：碼長 (3, 3, 3, 3, 3, 2, 4, 4) 給出 F = 00、A = 010、…、H = 1111。
        let code = CanonCode::from_lengths(&[3, 3, 3, 3, 3, 2, 4, 4]).unwrap();
        assert_eq!(code.per_length[2..5], [1, 5, 2]);
        assert_eq!(code.ordered, [5, 0, 1, 2, 3, 4, 6, 7]);
    }

    #[test]
    fn boundary_inputs_are_handled() {
        // 空輸入與截短的檔頭。
        assert_eq!(decompress(&[], 0), None);
        assert_eq!(decompress(&[CODEC_TAG, CODEC_TAG ^ 0xff, 1], 0), None);
        // 零塊、零大小：空串流解出空結果。
        let mut empty = vec![CODEC_TAG, CODEC_TAG ^ 0xff, 0, 0];
        empty.extend(0u32.to_le_bytes());
        assert_eq!(decompress(&empty, 0), Some(Vec::new()));
        assert_eq!(decompress(&empty, 1), None);
        // 碼長超出上限的編碼表視為損壞。
        assert!(CanonCode::from_lengths(&[16]).is_none());
        assert!(CanonCode::from_lengths(&[0, 0]).is_some());
    }
}
