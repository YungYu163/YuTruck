//! Steam 的 KeyValues 純文字格式（`libraryfolders.vdf`、`appmanifest_*.acf`）：
//! 一連串帶引號的鍵，每個鍵後面跟著帶引號的值，或一個 `{ … }` 區塊，
//! 區塊內又是同樣的鍵值對。`//` 註解會被略過；跳脫序列（`\\`、`\"`）會被還原。

/// 一個值：純文字，或一組依序排列的鍵值對區塊。
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Block(Vec<(String, Value)>),
}

impl Value {
    /// 區塊中 `key` 之下的值（Steam 的鍵不分大小寫，取第一個吻合者）；沒有時為 `None`。
    pub fn get(&self, key: &str) -> Option<&Value> {
        let entries = match self {
            Value::Block(entries) => entries,
            Value::Text(_) => return None,
        };
        for (name, value) in entries {
            if name.eq_ignore_ascii_case(key) {
                return Some(value);
            }
        }
        None
    }

    /// 純文字值的內容；區塊則為 `None`。
    pub fn text(&self) -> Option<&str> {
        if let Value::Text(content) = self {
            Some(content)
        } else {
            None
        }
    }

    /// 區塊的全部鍵值對（純文字值則為空清單）。
    pub fn entries(&self) -> &[(String, Value)] {
        if let Value::Block(entries) = self {
            entries
        } else {
            &[]
        }
    }
}

/// 解析整份檔案，頂層鍵值對包成一個區塊回傳；內容不是 KeyValues 文字時為 `None`。
pub fn parse(text: &str) -> Option<Value> {
    let mut pieces = scan_pieces(text)?.into_iter();
    let top_level = read_entries(&mut pieces, false)?;
    Some(Value::Block(top_level))
}

/// 詞法層的最小單位：一段文字，或左右大括號。
#[derive(Debug, PartialEq)]
enum Piece {
    Word(String),
    BraceOpen,
    BraceClose,
}

type CharStream<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// 讀完一串帶引號文字（開引號已消耗）：`\n`、`\t` 還原為換行與定位字元，
/// 其餘跳脫一律取跳脫字元本身（`\\` 得 `\`、`\"` 得 `"`）。
/// 引號未閉合或跳脫後無字元時回傳 `None`。
fn read_quoted(chars: &mut CharStream<'_>) -> Option<String> {
    let mut content = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(content),
            '\\' => match chars.next()? {
                'n' => content.push('\n'),
                't' => content.push('\t'),
                escaped => content.push(escaped),
            },
            plain => content.push(plain),
        }
    }
}

/// 略過 `//` 註解的其餘部分，直至行尾（含換行本身）；檔案在此結束亦可。
fn skip_comment(chars: &mut CharStream<'_>) {
    for next in chars.by_ref() {
        if next == '\n' {
            break;
        }
    }
}

/// 讀完一個無引號詞（Steam 本身不寫這種形式，但格式允許）：起首字元已消耗，
/// 後續字元讀至空白、大括號或引號之前為止。
fn read_bare(first: char, chars: &mut CharStream<'_>) -> String {
    let mut word = first.to_string();
    while let Some(&next) = chars.peek() {
        if next.is_whitespace() || next == '{' || next == '}' || next == '"' {
            break;
        }
        word.push(next);
        chars.next();
    }
    word
}

/// 把整份文字切成詞法單位；帶引號文字未閉合時回傳 `None`。
fn scan_pieces(text: &str) -> Option<Vec<Piece>> {
    let mut pieces = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(current) = chars.next() {
        match current {
            '{' => pieces.push(Piece::BraceOpen),
            '}' => pieces.push(Piece::BraceClose),
            '"' => pieces.push(Piece::Word(read_quoted(&mut chars)?)),
            '/' if chars.peek() == Some(&'/') => skip_comment(&mut chars),
            blank if blank.is_whitespace() => {}
            start => pieces.push(Piece::Word(read_bare(start, &mut chars))),
        }
    }
    Some(pieces)
}

/// 讀取一層鍵值對：`nested` 為真時以右大括號收尾，否則讀至輸入結束。
/// 結構不合格式（鍵的位置出現大括號、值的位置出現右大括號、區塊未閉合、
/// 頂層多出右大括號、鍵後無值）一律回傳 `None`。
fn read_entries(
    pieces: &mut std::vec::IntoIter<Piece>,
    nested: bool,
) -> Option<Vec<(String, Value)>> {
    let mut entries = Vec::new();
    loop {
        let key = match pieces.next() {
            None => return if nested { None } else { Some(entries) },
            Some(Piece::BraceClose) => return if nested { Some(entries) } else { None },
            Some(Piece::BraceOpen) => return None,
            Some(Piece::Word(key)) => key,
        };
        let value = match pieces.next()? {
            Piece::Word(content) => Value::Text(content),
            Piece::BraceOpen => Value::Block(read_entries(pieces, true)?),
            Piece::BraceClose => return None,
        };
        entries.push((key, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steams_library_folders() {
        let text = r#""libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"apps"
		{
			"730"		"71589381210"
		}
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
		"apps"
		{
			"227300"		"40863153459"
		}
	}
}"#;
        let file = parse(text).unwrap();
        let folders = file.get("libraryfolders").unwrap();
        let second = folders.get("1").unwrap();
        assert_eq!(second.get("path").unwrap().text(), Some(r"D:\SteamLibrary"));
        assert!(second.get("apps").unwrap().get("227300").is_some());
        assert_eq!(folders.entries().len(), 2);
    }

    #[test]
    fn skips_comments_and_refuses_what_isnt_keyvalues() {
        let file = parse("// a comment\n\"AppState\" { \"installdir\" \"Euro Truck Simulator 2\" }").unwrap();
        assert_eq!(file.get("appstate").unwrap().get("InstallDir").unwrap().text(), Some("Euro Truck Simulator 2"));
        assert_eq!(parse("\"a\" { \"b\" "), None);
        assert_eq!(parse("\"a\" }"), None);
    }

    // 邊界：跳脫還原、無引號詞、註解至檔尾、重複鍵取第一個、純文字值的查詢。
    #[test]
    fn escapes_bare_words_and_duplicate_keys() {
        let file = parse(r#""a" "x\ny\tz\"w\\v" bare word // trailing comment"#).unwrap();
        assert_eq!(file.get("a").unwrap().text(), Some("x\ny\tz\"w\\v"));
        assert_eq!(file.get("bare").unwrap().text(), Some("word"));
        let dup = parse("\"k\" \"first\" \"K\" \"second\"").unwrap();
        assert_eq!(dup.get("k").unwrap().text(), Some("first"));
        let leaf = file.get("a").unwrap();
        assert_eq!(leaf.get("anything"), None);
        assert!(leaf.entries().is_empty());
        assert_eq!(file.text(), None);
    }

    // 邊界：未閉合引號、鍵後無值、值為右大括號、頂層左大括號、空輸入。
    #[test]
    fn refuses_malformed_input_and_accepts_empty() {
        assert_eq!(parse("\"a\" \"unterminated"), None);
        assert_eq!(parse("\"a\""), None);
        assert_eq!(parse("\"a\" }"), None);
        assert_eq!(parse("{ \"a\" \"b\" }"), None);
        assert_eq!(parse(""), Some(Value::Block(Vec::new())));
        assert_eq!(parse("// only a comment"), Some(Value::Block(Vec::new())));
    }
}
