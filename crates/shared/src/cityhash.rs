//! 遊戲封存檔以路徑雜湊命名條目，所用的是 CityHash64 1.0 版（Geoff Pike 與
//! Jyrki Alakuijala，Google；MIT 授權，見 THIRD_PARTY_NOTICES.md）。1.1 版改了
//! 結果，所以必須固定用這一版，逐位元對齊遊戲自己的命名。
//!
//! 本檔按輸入長度分四個區間處理：短輸入直接收尾，中長輸入取首尾數個字組
//! 混合，超過 64 位元組則先以尾段播種，再逐個 64 位元組區塊推進狀態。

/// 四個混合常數，數值由演算法本身定死，不可更動。
const SEED_A: u64 = 0xc3a5_c85c_97cb_3127;
const SEED_B: u64 = 0xb492_b66f_be98_f273;
const SEED_C: u64 = 0x9ae1_6a3b_2f90_404f;
const SEED_D: u64 = 0xc949_d7c7_509e_6557;

/// 計算 `data` 的 CityHash64（1.0 版）雜湊值。
pub fn city_hash64(data: &[u8]) -> u64 {
    match data.len() {
        0..=16 => hash_short(data),
        17..=32 => hash_medium(data),
        33..=64 => hash_longish(data),
        _ => hash_streamed(data),
    }
}

/// 由 `at` 起讀一個小端序 64 位元字組。
fn word_at(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
}

/// 由 `at` 起讀一個小端序 32 位元字組，零擴展到 64 位。
fn half_word_at(data: &[u8], at: usize) -> u64 {
    u64::from(u32::from_le_bytes(data[at..at + 4].try_into().unwrap()))
}

/// 向右旋轉，演算法各處的位移混合都經這裡。
fn spin(value: u64, by: u32) -> u64 {
    value.rotate_right(by)
}

/// 把高位摺回低位：與右移 47 位的自己異或。
fn fold_high(value: u64) -> u64 {
    value ^ (value >> 47)
}

/// 把兩個 64 位元值壓成一個（Murmur 風格的收尾混合）。
fn merge_pair(first: u64, second: u64) -> u64 {
    const STEP: u64 = 0x9ddf_ea08_eb38_2d69;
    let mut left = (first ^ second).wrapping_mul(STEP);
    left ^= left >> 47;
    let mut right = (second ^ left).wrapping_mul(STEP);
    right ^= right >> 47;
    right.wrapping_mul(STEP)
}

/// 0 至 16 位元組：按還剩多少材料分三小段，空輸入回傳固定種子。
fn hash_short(data: &[u8]) -> u64 {
    let len = data.len();
    let len64 = len as u64;
    if len > 8 {
        let head = word_at(data, 0);
        let tail = word_at(data, len - 8);
        // 以長度本身作旋轉量（9 至 16，永不為 0），再與尾字組異或。
        return merge_pair(head, spin(tail.wrapping_add(len64), len as u32)) ^ tail;
    }
    if len >= 4 {
        let head = half_word_at(data, 0);
        return merge_pair(len64.wrapping_add(head << 3), half_word_at(data, len - 4));
    }
    if len > 0 {
        // 只剩首、中、尾三個位元組可用。
        let first = u64::from(data[0]);
        let middle = u64::from(data[len >> 1]);
        let last = u64::from(data[len - 1]);
        let low = first.wrapping_add(middle << 8);
        let high = len64.wrapping_add(last << 2);
        return fold_high(low.wrapping_mul(SEED_C) ^ high.wrapping_mul(SEED_D)).wrapping_mul(SEED_C);
    }
    SEED_C
}

/// 17 至 32 位元組：首尾各取兩個字組，交叉旋轉後合併。
fn hash_medium(data: &[u8]) -> u64 {
    let len = data.len();
    let a = word_at(data, 0).wrapping_mul(SEED_B);
    let b = word_at(data, 8);
    let c = word_at(data, len - 8).wrapping_mul(SEED_C);
    let d = word_at(data, len - 16).wrapping_mul(SEED_A);
    merge_pair(
        spin(a.wrapping_sub(b), 43).wrapping_add(spin(c, 30)).wrapping_add(d),
        a.wrapping_add(spin(b ^ SEED_D, 20)).wrapping_sub(c).wrapping_add(len as u64),
    )
}

/// 33 至 64 位元組的一半：由起點值與錨點出發，再吃兩個字組，產出一對值。
/// 前後兩半共用這段推進，差別只在餵入的字組位置。
fn half_pair(start: u64, anchor: u64, then: u64, last: u64) -> (u64, u64) {
    let side = spin(start.wrapping_add(anchor), 52);
    let mut carry = spin(start, 37);
    let mut acc = start.wrapping_add(then);
    carry = carry.wrapping_add(spin(acc, 7));
    acc = acc.wrapping_add(last);
    (acc.wrapping_add(anchor), side.wrapping_add(spin(acc, 31)).wrapping_add(carry))
}

/// 33 至 64 位元組：前半看開頭、後半看結尾，兩對值交叉收尾。
fn hash_longish(data: &[u8]) -> u64 {
    let len = data.len();
    let len64 = len as u64;

    let front_anchor = word_at(data, 24);
    let front_start =
        word_at(data, 0).wrapping_add(len64.wrapping_add(word_at(data, len - 16)).wrapping_mul(SEED_A));
    let (front_first, front_second) =
        half_pair(front_start, front_anchor, word_at(data, 8), word_at(data, 16));

    let back_anchor = word_at(data, len - 8);
    let back_start = word_at(data, 16).wrapping_add(word_at(data, len - 32));
    let (back_first, back_second) = half_pair(
        back_start,
        back_anchor,
        word_at(data, len - 24),
        word_at(data, len - 16),
    );

    let mixed = fold_high(
        front_first
            .wrapping_add(back_second)
            .wrapping_mul(SEED_C)
            .wrapping_add(back_first.wrapping_add(front_second).wrapping_mul(SEED_A)),
    );
    fold_high(mixed.wrapping_mul(SEED_A).wrapping_add(front_second)).wrapping_mul(SEED_C)
}

/// 以兩個種子混合 `data[at..at + 32]` 的四個字組，產出一對值；
/// 長輸入的播種與每輪推進都靠它。
fn seeded_block(data: &[u8], at: usize, seed_a: u64, seed_b: u64) -> (u64, u64) {
    let w = word_at(data, at);
    let x = word_at(data, at + 8);
    let y = word_at(data, at + 16);
    let z = word_at(data, at + 24);

    let mut left = seed_a.wrapping_add(w);
    let mut right = spin(seed_b.wrapping_add(left).wrapping_add(z), 21);
    let kept = left;
    left = left.wrapping_add(x).wrapping_add(y);
    right = right.wrapping_add(spin(left, 44));
    (left.wrapping_add(z), right.wrapping_add(kept))
}

/// 超過 64 位元組時的滾動狀態：三個單值加兩對區塊混合結果。
struct Rolling {
    x: u64,
    y: u64,
    z: u64,
    v: (u64, u64),
    w: (u64, u64),
}

impl Rolling {
    /// 先看輸入尾段播種：尾部 64 位元組決定初始狀態，開頭第一字組再拌入 x。
    fn seeded_from_tail(data: &[u8]) -> Self {
        let len = data.len();
        let len64 = len as u64;
        let x = word_at(data, len - 40);
        let y = word_at(data, len - 16).wrapping_add(word_at(data, len - 56));
        let z = merge_pair(word_at(data, len - 48).wrapping_add(len64), word_at(data, len - 24));
        let v = seeded_block(data, len - 64, len64, z);
        let w = seeded_block(data, len - 32, y.wrapping_add(SEED_B), x);
        let x = x.wrapping_mul(SEED_B).wrapping_add(word_at(data, 0));
        Self { x, y, z, v, w }
    }

    /// 吃下 `at` 起的一個 64 位元組區塊，推進全部狀態。
    fn advance(&mut self, data: &[u8], at: usize) {
        let (v_old, w_old) = (self.v, self.w);
        self.x = spin(
            self.x.wrapping_add(self.y).wrapping_add(v_old.0).wrapping_add(word_at(data, at + 8)),
            37,
        )
        .wrapping_mul(SEED_B);
        self.y = spin(self.y.wrapping_add(v_old.1).wrapping_add(word_at(data, at + 48)), 42)
            .wrapping_mul(SEED_B);
        self.x ^= w_old.1;
        self.y = self.y.wrapping_add(v_old.0).wrapping_add(word_at(data, at + 40));
        self.z = spin(self.z.wrapping_add(w_old.0), 33).wrapping_mul(SEED_B);
        // 兩對新值都以推進中的單值與舊對值播種，次序不可換。
        self.v = seeded_block(data, at, v_old.1.wrapping_mul(SEED_B), self.x.wrapping_add(w_old.0));
        self.w = seeded_block(
            data,
            at + 32,
            self.z.wrapping_add(w_old.1),
            self.y.wrapping_add(word_at(data, at + 16)),
        );
        std::mem::swap(&mut self.z, &mut self.x);
    }

    /// 全部區塊吃完後，把狀態壓成最終雜湊。
    fn finish(self) -> u64 {
        merge_pair(
            merge_pair(self.v.0, self.w.0)
                .wrapping_add(fold_high(self.y).wrapping_mul(SEED_B))
                .wrapping_add(self.z),
            merge_pair(self.v.1, self.w.1).wrapping_add(self.x),
        )
    }
}

/// 超過 64 位元組：尾段播種後，由頭逐個整區塊推進（尾段不重吃，
/// 區塊數以 len - 1 計，剛好覆蓋播種段之前的部分）。
fn hash_streamed(data: &[u8]) -> u64 {
    let mut state = Rolling::seeded_from_tail(data);
    for block in 0..(data.len() - 1) / 64 {
        state.advance(data, block * 64);
    }
    state.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_the_empty_path_as_the_root() {
        assert_eq!(city_hash64(b""), SEED_C);
    }

    /// 各長度區間的路徑，雜湊值取自遊戲封存檔本身的條目命名。
    #[test]
    fn hashes_paths_as_the_game_does() {
        for (path, hash) in [
            ("def", 0x2c6f_469e_fb31_c45a),
            ("def/city.sii", 0x9a5c_b1eb_aac9_8229),
            ("map/europe/sec+0000+0000.base", 0xc6c0_3649_95a4_439a),
            ("def/world/sign_board_model.mod_switzerland_reskin.sii", 0xff57_0adb_89db_74c0),
            (
                concat!(
                    "effect/eut2/dif_spec_weight_weight_dif_spec_weight/eut2.dif.spec.weight.weight.dif.spec.weight",
                    ".fmtsnmapcalc.shadow.tg0.tg1.a.heightmap.jittered.vcol2.clodblend.rfx",
                ),
                0xa2dc_9dd5_414d_e604,
            ),
        ] {
            assert_eq!(city_hash64(path.as_bytes()), hash, "{path}");
        }
    }

    /// 區間邊界兩側都應走得通，且同長度不同內容不應撞值。
    #[test]
    fn band_boundaries_do_not_collide_on_neighbouring_inputs() {
        for len in [1_usize, 3, 4, 8, 9, 16, 17, 32, 33, 64, 65, 128, 129] {
            let zeros = vec![0_u8; len];
            let mut tweaked = zeros.clone();
            tweaked[len - 1] = 1;
            assert_ne!(city_hash64(&zeros), city_hash64(&tweaked), "len {len}");
            // 同一輸入重算必須穩定。
            assert_eq!(city_hash64(&zeros), city_hash64(&zeros), "len {len}");
        }
    }
}
