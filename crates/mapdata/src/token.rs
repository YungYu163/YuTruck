//! 遊戲 token：城市、公司、覆蓋物等短小寫名稱，以 38 進制打包進 u64。
//!
//! 字母表共 38 個符號：第 0 位是空位（名稱中間出現即代表不是有效 token），
//! 其後依序是數字、小寫字母與底線。名稱的第一個字元放在最低位，
//! 因此解包時由低位逐位取出，字元順序自然還原。最長 12 個字元。

/// 38 進制字母表，下標即位值；0 號位保留給「空」。
const GLYPHS: &[u8; 38] = b"\x000123456789abcdefghijklmnopqrstuvwxyz_";
const RADIX: u64 = 38;
const LONGEST: usize = 12;

/// 把打包好的 token 還原成名稱（例如 `calais`、`port_overlay`）。
/// 中間夾有空位、或根本不是 token 的數值，回傳 `None`；0 是空名稱。
pub fn token_to_string(token: u64) -> Option<String> {
    let mut rest = token;
    let mut name = String::new();
    while rest > 0 {
        let digit = (rest % RADIX) as usize;
        if digit == 0 {
            return None;
        }
        name.push(GLYPHS[digit] as char);
        rest /= RADIX;
    }
    Some(name)
}

/// 把名稱打包成 token。超過 12 字元、或含 token 放不下的字元（大寫、符號、
/// 非 ASCII），回傳 `None`；空名稱打包為 0。
pub fn string_to_token(name: &str) -> Option<u64> {
    if name.len() > LONGEST {
        return None;
    }
    // 由最後一個字元往前疊，第一個字元最後乘進去，自然落在最低位。
    let mut packed: u64 = 0;
    for byte in name.bytes().rev() {
        let digit = digit_of(byte)?;
        packed = packed * RADIX + digit;
    }
    Some(packed)
}

/// 單一字元的位值（1 起）；不在字母表內回傳 `None`。
fn digit_of(byte: u8) -> Option<u64> {
    GLYPHS[1..].iter().position(|&glyph| glyph == byte).map(|at| at as u64 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_names() {
        for name in ["calais", "port_overlay", "a", "dlc_east", "zzzzzzzzzzzz"] {
            let token = string_to_token(name).unwrap();
            assert_eq!(token_to_string(token).as_deref(), Some(name));
        }
        assert_eq!(string_to_token(""), Some(0));
        assert_eq!(token_to_string(0).as_deref(), Some(""));
    }

    #[test]
    fn packs_the_first_character_lowest() {
        assert_eq!(string_to_token("0"), Some(1));
        assert_eq!(string_to_token("a"), Some(11));
        assert_eq!(string_to_token("ab"), Some(11 + 12 * 38));
    }

    #[test]
    fn rejects_what_a_token_cannot_hold() {
        assert_eq!(string_to_token("Calais"), None);
        assert_eq!(string_to_token("thirteen_char"), None);
        assert_eq!(token_to_string(38), None, "a gap before the last character");
    }

    #[test]
    fn every_short_name_round_trips_and_bad_bytes_are_refused() {
        // 差分補強：全部 1–2 字元名稱往返一致；大寫與符號一律拒絕。
        let alphabet: Vec<char> = GLYPHS[1..].iter().map(|&b| b as char).collect();
        for first in &alphabet {
            for second in &alphabet {
                let name = format!("{first}{second}");
                assert_eq!(token_to_string(string_to_token(&name).unwrap()).as_deref(), Some(name.as_str()));
            }
        }
        for bad in ["A", "a-b", "a b", "a.b", "é", "____________a"] {
            assert_eq!(string_to_token(bad), None, "{bad}");
        }
        // 中間空位：最低位是空、或第二位是空，都不是 token。
        assert_eq!(token_to_string(38 * 11), None);
        assert_eq!(token_to_string(11 + 38 * 38 * 11), None);
    }
}
