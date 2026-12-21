//! 遊戲文字定義檔 `.sii` 與它 include 的 `.sui` 片段：
//! unit（類別、名稱、屬性列）的集合。
//!
//! ```text
//! SiiNunit
//! {
//! road_look : road.template1
//! {
//!     name: "*Road 1 scan temp"
//!     lanes_left[]: traffic_lane.road.local
//! }
//! @include "city/calais.sui"
//! }
//! ```
//!
//! 只支援地圖需要的部分：unit、屬性（陣列以重複 key 表示）、註解、include。
//! 值照原文保留，唯引號字串去除引號並還原跳脫
//! （`\"`、`\\`、`\n`、`\t`，以及 `\xNN` 形式的 UTF-8 位元組）。
//!
//! 邊界約定（不可改）：檔案不存在靜默跳過；解不開（加密／混淆／二進位
//! 解碼失敗）記 unread 後跳過其餘照讀；掛載層錯誤往上拋。
//! 加密等寫法的解碼在中層 `save::definitions`，本檔只接它的結果。

use crate::files::{FileError, GameFiles};

/// 一個定義 unit。屬性保檔案順序；陣列條目以重複 key 存放（不帶括號）。
#[derive(Debug, PartialEq)]
pub struct Unit {
    /// 例如 `road_look`。
    pub class: String,
    /// 例如 `road.template1`。
    pub name: String,
    pub attributes: Vec<(String, String)>,
}

impl Unit {
    /// `key` 的第一個值。
    pub fn get(&self, key: &str) -> Option<&str> {
        self.attributes.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str())
    }

    /// `key` 的全部值（陣列屬性），依檔案順序。
    pub fn all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        self.attributes.iter().filter(move |(name, _)| name == key).map(|(_, value)| value.as_str())
    }

    /// `key` 的第一個值當浮點數讀；沒有或不是數字回 `None`。
    pub fn number(&self, key: &str) -> Option<f32> {
        self.get(key)?.parse().ok()
    }
}

/// include 跟隨的深度上限（檔案 include 自己會無限遞迴）。
const MOST_INCLUDES: u32 = 8;

/// 讀一個定義檔的全部 unit，跟隨它的 include
/// （相對路徑以該檔所在目錄為準，`/` 開頭由遊戲根目錄起）。
/// 缺失的 include 跳過。
pub fn read_units(files: &GameFiles, path: &str) -> Result<Vec<Unit>, FileError> {
    let mut units = Vec::new();
    let mut open: Option<Unit> = None;
    read_file(files, path, &mut units, &mut open, 0)?;
    Ok(units)
}

/// 讀 `<dir>/<base>.sii` 與全部 `<dir>/<base>.*.sii` 擴充檔
/// （DLC 與 MOD 加的），基礎檔先行、其餘依檔名序。
/// 後讀的覆蓋先讀的語意由呼叫方處理，這裡只保證順序。
pub fn read_family(files: &GameFiles, dir: &str, base: &str) -> Result<Vec<Unit>, FileError> {
    let plain = format!("{base}.sii");
    let mut names: Vec<String> = files
        .list(dir)?
        .into_iter()
        .filter(|name| match name.strip_prefix(base) {
            Some(rest) => rest == ".sii" || (rest.starts_with('.') && rest.ends_with(".sii")),
            None => false,
        })
        .collect();
    names.sort_by(|a, b| (a != &plain, a).cmp(&(b != &plain, b)));
    let mut units = Vec::new();
    for name in &names {
        units.extend(read_units(files, &format!("{dir}/{name}"))?);
    }
    Ok(units)
}

/// [`read_family`] 的寬容版：整族讀不到時記 unread 並回空，
/// 它定義的東西就當不存在，其餘照常。
pub fn read_family_or_note(files: &GameFiles, dir: &str, base: &str) -> Vec<Unit> {
    match read_family(files, dir, base) {
        Ok(units) => units,
        Err(error) => {
            files.note_unread(&format!("{dir}/{base}.sii"), &error);
            Vec::new()
        }
    }
}

/// 讀單一檔案進 `units`；`open` 是跨 include 延續的「正在寫的 unit」
/// （include 可以出現在 unit 中間，片段補的是同一個 unit 的屬性）。
fn read_file(
    files: &GameFiles,
    path: &str,
    units: &mut Vec<Unit>,
    open: &mut Option<Unit>,
    depth: u32,
) -> Result<(), FileError> {
    let Some(bytes) = files.read(path)? else {
        return Ok(()); // 不存在：靜默跳過
    };
    if depth > MOST_INCLUDES {
        files.note_unread(path, &format_args!("included more than {MOST_INCLUDES} deep"));
        return Ok(());
    }
    // 不論檔案以何種寫法存（明文、加密、混淆、二進位），都照遊戲讀法解；
    // 解不開的記名跳過，不拖垮整族。
    let text = match crate::save::definitions(&bytes) {
        Ok(crate::save::Sii::Text(text)) => text,
        Ok(crate::save::Sii::Units(read)) => {
            units.extend(read);
            return Ok(());
        }
        Err(error) => {
            files.note_unread(path, &error);
            return Ok(());
        }
    };
    let text = String::from_utf8_lossy(&text);
    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    parse_lines(&text, units, open, &mut |include, units, open| {
        let target = if include.starts_with('/') {
            include.to_owned()
        } else {
            format!("{dir}/{include}")
        };
        read_file(files, &target, units, open, depth + 1)
    })
}

/// 解析無 include 的 SII 文字（例如文字版存檔）；include 行直接略過。
pub fn parse(text: &str) -> Vec<Unit> {
    let (mut units, mut open) = (Vec::new(), None);
    let _ = parse_lines(text, &mut units, &mut open, &mut |_, _, _| Ok(()));
    units
}

type Include<'a> = dyn FnMut(&str, &mut Vec<Unit>, &mut Option<Unit>) -> Result<(), FileError> + 'a;

/// 逐行解析。狀態只有「目前開著的 unit」與「是否在區塊註解內」；
/// 大括號行本身不帶語意，unit 由 `class : name` 開、由 `}` 關。
fn parse_lines(
    text: &str,
    units: &mut Vec<Unit>,
    open: &mut Option<Unit>,
    include: &mut Include,
) -> Result<(), FileError> {
    let mut in_block_comment = false;
    for raw_line in text.lines() {
        let cleaned = strip_comments(raw_line, &mut in_block_comment);
        let line = cleaned.trim();
        if line.is_empty() || line == "SiiNunit" || line == "{" {
            continue;
        }
        if let Some(target) = line.strip_prefix("@include") {
            include(&unquote(target.trim()), units, open)?;
            continue;
        }
        if line == "}" {
            if let Some(unit) = open.take() {
                units.push(unit);
            }
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match open {
            Some(unit) => push_attribute(unit, key, value),
            None => {
                // `class : name`，開括號可能在同一行尾，空 unit 也可能同行收尾。
                let name = value.trim_end_matches('{').trim();
                *open = Some(Unit { class: key.to_owned(), name: name.to_owned(), attributes: Vec::new() });
                if value.ends_with('}') {
                    units.extend(open.take());
                }
            }
        }
    }
    Ok(())
}

/// 把一條屬性放進 unit。陣列有兩種寫法，都收斂成重複 key：
/// `key[]: 值`，以及先寫計數再逐索引 `key: 2`、`key[0]: 值`、`key[1]: 值`
/// ——計數行不是條目，見到 `[0]` 時把先前同名的計數行移除。
fn push_attribute(unit: &mut Unit, key: &str, value: &str) {
    if let Some(name) = key.strip_suffix("[0]") {
        if let Some(count_at) =
            unit.attributes.iter().rposition(|(k, v)| k == name && v.parse::<usize>().is_ok())
        {
            unit.attributes.remove(count_at);
        }
    }
    let stored = match key.strip_suffix("[]") {
        Some(name) => name,
        None => match key.split_once('[') {
            Some((name, _)) => name,
            None => key,
        },
    };
    unit.attributes.push((stored.to_owned(), unquote(value)));
}

/// 剝除 `#`、`//` 行註解與 `/* */` 區塊註解（可跨行），字串內的符號不算註解。
fn strip_comments(line: &str, in_block_comment: &mut bool) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if *in_block_comment {
            if c == '*' && chars.peek() == Some(&'/') {
                chars.next();
                *in_block_comment = false;
            }
            continue;
        }
        match c {
            // 字串內的跳脫字元（例如 `\"`）原樣保留，不影響字串開關判定。
            '\\' if in_string => {
                out.push(c);
                out.extend(chars.next());
            }
            '"' => {
                in_string = !in_string;
                out.push(c);
            }
            '#' if !in_string => break,
            '/' if !in_string && chars.peek() == Some(&'/') => break,
            '/' if !in_string && chars.peek() == Some(&'*') => {
                chars.next();
                *in_block_comment = true;
            }
            _ => out.push(c),
        }
    }
    out
}

/// 值還原：引號字串去引號並解跳脫，其餘照原文。
fn unquote(value: &str) -> String {
    let inner = match value.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
        Some(inner) => inner,
        None => return value.to_owned(),
    };
    if !inner.contains('\\') {
        return inner.to_owned();
    }
    // 跳脫可以拼出 UTF-8 位元組（`\xc3\xa9`），所以以位元組重建再解碼。
    let mut bytes = Vec::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            push_utf8(&mut bytes, c);
            continue;
        }
        match chars.next() {
            Some('n') => bytes.push(b'\n'),
            Some('t') => bytes.push(b'\t'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                match u8::from_str_radix(&hex, 16) {
                    Ok(byte) => bytes.push(byte),
                    Err(_) => bytes.extend(format!("\\x{hex}").as_bytes()),
                }
            }
            // `\"`、`\\` 與其他跳脫：字元本身。
            Some(other) => push_utf8(&mut bytes, other),
            None => bytes.push(b'\\'),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn push_utf8(bytes: &mut Vec<u8>, c: char) {
    let mut buffer = [0u8; 4];
    bytes.extend(c.encode_utf8(&mut buffer).as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::files::Mount;
    use crate::test_dir::TempDir;

    fn files_with(contents: &[(&str, &str)]) -> (GameFiles, TempDir) {
        let dir = TempDir::new();
        for (path, text) in contents {
            let file = dir.path.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        (GameFiles::new(vec![Mount::Folder(dir.path.clone())]), dir)
    }

    /// A family's files written otherwise than as text are read as the game reads them (a scrambled one here); one
    /// that can't be read is noted, its units left out, the rest read.
    #[test]
    fn reads_a_family_however_its_written_and_notes_what_it_cant() {
        let (files, dir) = files_with(&[("def/world/road_look.sii", "SiiNunit\n{\nroad_look : road.a\n{\n}\n}\n")]);
        let text = b"SiiNunit\n{\nroad_look : road.b\n{\n}\n}\n";
        let mut scrambled = b"3nK\x01\x00\x50".to_vec();
        scrambled.extend(text.iter().enumerate().map(|(place, &byte)| {
            let x = 0x50u8.wrapping_add(place as u8);
            byte ^ ((((x << 2) ^ !x) << 3) ^ x)
        }));
        std::fs::write(dir.path.join("def/world/road_look.b.sii"), scrambled).unwrap();
        std::fs::write(dir.path.join("def/world/road_look.c.sii"), b"ScsC broken").unwrap();
        let units = read_family_or_note(&files, "/def/world", "road_look");
        let names: Vec<&str> = units.iter().map(|unit| unit.name.as_str()).collect();
        assert_eq!(names, ["road.a", "road.b"]);
        let unread = files.unread();
        assert_eq!(unread.count, 1);
        assert!(unread.first[0].starts_with("/def/world/road_look.c.sii in "), "{}", unread.first[0]);
    }

    /// An array written by index has its entries alone, not its count; one written `key[]` has its entries; a plain
    /// value stays.
    #[test]
    fn an_indexed_arrays_count_is_no_entry_of_it() {
        let units = parse(
            "SiiNunit
{
road_look : road.a
{
 lanes_left: 2
 lanes_left[0]: traffic_lane.road.local
              lanes_left[1]: traffic_lane.road.local
 lanes_right[]: traffic_lane.road.motorway
 offset: 3
              shoulders: 1
}
}
",
        );
        assert_eq!(units[0].all("lanes_left").collect::<Vec<_>>(), ["traffic_lane.road.local"; 2]);
        assert_eq!(units[0].all("lanes_right").collect::<Vec<_>>(), ["traffic_lane.road.motorway"]);
        assert_eq!((units[0].get("offset"), units[0].get("shoulders")), (Some("3"), Some("1")));
    }

    #[test]
    fn reads_units_arrays_and_includes() {
        let (files, _dir) = files_with(&[
            (
                "def/city.sii",
                "SiiNunit\n{\n# comment: not a unit\n@include \"city/calais.sui\"\n@include \"/def/more.sui\"\n}\n",
            ),
            ("def/city/calais.sui", "city_data : city.calais\n{\n\tcity_name: \"Calais: port\" // trailing\n}\n"),
            ("def/more.sui", "road_look : road.look1 {\n lanes_left[]: a\n lanes_left[]: b /* x */\n}\n"),
        ]);
        let units = read_units(&files, "/def/city.sii").unwrap();
        assert_eq!(units.len(), 2);
        assert_eq!((units[0].class.as_str(), units[0].name.as_str()), ("city_data", "city.calais"));
        assert_eq!(units[0].get("city_name"), Some("Calais: port"));
        assert_eq!(units[1].all("lanes_left").collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn unescapes_strings() {
        let text = r#"SiiNunit
{
u : n.a
{
k: "say \"hi\" // not a comment"
m: "two\nlines \xc3\xa9"
}
}
"#;
        let (files, _dir) = files_with(&[("a.sii", text)]);
        let units = read_units(&files, "a.sii").unwrap();
        assert_eq!(units[0].get("k"), Some(r#"say "hi" // not a comment"#));
        assert_eq!(units[0].get("m"), Some("two\nlines é"));
    }

    #[test]
    fn ignores_block_comments_across_lines() {
        let (files, _dir) = files_with(&[("a.sii", "SiiNunit\n{\n/* x : y\n{\n}*/\nu : n.a\n{\nk: 1.5\n}\n}\n")]);
        let units = read_units(&files, "a.sii").unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].number("k"), Some(1.5));
    }

    #[test]
    fn family_order_and_missing_files_are_kept() {
        // 差分補強：基礎檔先行、擴充檔依名序；不存在的族回空而非錯誤。
        let (files, _dir) = files_with(&[
            ("def/x.b.sii", "SiiNunit\n{\nu : n.b\n{\n}\n}\n"),
            ("def/x.sii", "SiiNunit\n{\nu : n.a\n{\n}\n}\n"),
            ("def/x.a.sii", "SiiNunit\n{\nu : n.c\n{\n}\n}\n"),
            ("def/other.sii", "SiiNunit\n{\nu : n.z\n{\n}\n}\n"),
        ]);
        let units = read_family(&files, "/def", "x").unwrap();
        let names: Vec<&str> = units.iter().map(|unit| unit.name.as_str()).collect();
        assert_eq!(names, ["n.a", "n.c", "n.b"]);
        assert!(read_units(&files, "/def/missing.sii").unwrap().is_empty());
    }
}
