//! 唯讀檔案協定：把主機產生的地圖資料夾與玩家自訂素材資料夾，分別以兩個自訂
//! URI scheme 供應給伴隨視窗的頁面。請求路徑只准落在指定資料夾之內，任何
//! 往上跳、帶磁碟機或根目錄的路徑一律視為不存在。

use std::path::{Component, Path, PathBuf};

use tauri::http::{Request, Response, StatusCode, header};
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};

/// 地圖圖磚與索引的 scheme 名稱。
pub const SCHEME: &str = "yestplay-maps";
/// 玩家桌布與圖示集的 scheme 名稱。
pub const CUSTOMIZE_SCHEME: &str = "yestplay-customize";

/// 地圖資料夾在應用程式本機資料目錄下的子目錄名。
const MAPS_FOLDER: &str = "maps";

/// 回應地圖資料夾內檔案的請求。圖磚由地圖函式庫的 worker 跨來源抓取，
/// 故回應一律附上允許跨來源的標頭（見 [`build_reply`]）。
pub fn serve<R: Runtime>(context: UriSchemeContext<'_, R>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    dispatch_folder(context, request, responder, MAPS_FOLDER);
}

/// 回應玩家桌布或圖示集檔案的請求。
pub fn serve_customize<R: Runtime>(
    context: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    dispatch_folder(context, request, responder, yestplay_host::customize::FOLDER);
}

/// 兩個 scheme 共用的分派：先算出資料夾位置與請求路徑，再把讀檔交給
/// 另一條執行緒，避免阻塞協定回呼。
fn dispatch_folder<R: Runtime>(
    context: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
    folder: &str,
) {
    let root = context.app_handle().path().app_local_data_dir().map(|dir| dir.join(folder));
    let requested = request.uri().path().to_owned();
    std::thread::spawn(move || {
        responder.respond(read_reply(root.ok().as_deref(), &requested));
    });
}

/// 依請求路徑讀檔並組回應；路徑不合法或檔案讀不到都回 404 空內容。
fn read_reply(root: Option<&Path>, requested: &str) -> Response<Vec<u8>> {
    let found = root.and_then(|root| locate_file(root, requested));
    match found {
        Some(file) => match std::fs::read(&file) {
            Ok(bytes) => build_reply(StatusCode::OK, mime_for(&file), bytes),
            Err(_) => not_found_reply(),
        },
        None => not_found_reply(),
    }
}

fn not_found_reply() -> Response<Vec<u8>> {
    build_reply(StatusCode::NOT_FOUND, "text/plain", Vec::new())
}

/// 組 HTTP 回應：內容類型、允許跨來源、禁止快取，三者缺一不可。
fn build_reply(status: StatusCode, content_type: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(body)
        .unwrap_or_default()
}

/// 把請求路徑解讀為 `root` 之內的檔案：先做百分比解碼，再要求相對路徑
/// 非空且每一段都是普通名稱（擋下 `..`、根目錄與磁碟機前綴）。
fn locate_file(root: &Path, requested: &str) -> Option<PathBuf> {
    let decoded = decode_percent(requested)?;
    let relative = Path::new(decoded.trim_start_matches('/'));
    if relative.as_os_str().is_empty() || !only_plain_segments(relative) {
        return None;
    }
    Some(root.join(relative))
}

fn only_plain_segments(relative: &Path) -> bool {
    relative.components().all(|segment| matches!(segment, Component::Normal(_)))
}

/// 百分比解碼；`%` 後不是兩位十六進位、或解碼結果不是有效 UTF-8 時回 `None`。
fn decode_percent(text: &str) -> Option<String> {
    let raw = text.as_bytes();
    let mut decoded = Vec::with_capacity(raw.len());
    let mut index = 0;
    while index < raw.len() {
        match raw[index] {
            b'%' => {
                let pair = std::str::from_utf8(raw.get(index + 1..index + 3)?).ok()?;
                decoded.push(u8::from_str_radix(pair, 16).ok()?);
                index += 3;
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(decoded).ok()
}

/// 副檔名對照表（小寫比對，玩家檔名大小寫不限）。
const MIME_BY_EXTENSION: &[(&str, &str)] = &[
    ("json", "application/json"),
    ("pbf", "application/x-protobuf"),
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
    ("bmp", "image/bmp"),
    ("svg", "image/svg+xml"),
];

fn mime_for(file: &Path) -> &'static str {
    let extension = file.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase);
    let Some(extension) = extension.as_deref() else {
        return "application/octet-stream";
    };
    MIME_BY_EXTENSION
        .iter()
        .find(|(known, _)| *known == extension)
        .map_or("application/octet-stream", |(_, mime)| *mime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 只供應地圖資料夾之內的檔案() {
        let root = Path::new(r"C:\data\maps");
        assert_eq!(
            locate_file(root, "/europe-cbf29ce484222325/tiles-1/5/16/10.pbf"),
            Some(root.join("europe-cbf29ce484222325/tiles-1/5/16/10.pbf"))
        );
        assert_eq!(locate_file(root, "/my%20map/map.json"), Some(root.join("my map/map.json")));
        assert_eq!(locate_file(root, "/../settings.json"), None);
        assert_eq!(locate_file(root, "/europe/%2E%2E/%2E%2E/secret"), None);
        assert_eq!(locate_file(root, "/C:/Windows/win.ini"), None);
        assert_eq!(locate_file(root, "/"), None);
    }

    #[test]
    fn 百分比解碼邊界() {
        assert_eq!(decode_percent("/plain/path"), Some("/plain/path".to_owned()));
        assert_eq!(decode_percent("%41%42"), Some("AB".to_owned()));
        assert_eq!(decode_percent("%"), None);
        assert_eq!(decode_percent("%1"), None);
        assert_eq!(decode_percent("%zz"), None);
        assert_eq!(decode_percent("%ff"), None);
        assert_eq!(decode_percent(""), Some(String::new()));
    }

    #[test]
    fn 內容類型不分副檔名大小寫() {
        assert_eq!(mime_for(Path::new("Dusk.JPG")), "image/jpeg");
        assert_eq!(mime_for(Path::new("tile.pbf")), "application/x-protobuf");
        assert_eq!(mime_for(Path::new("notes.unknown")), "application/octet-stream");
        assert_eq!(mime_for(Path::new("noextension")), "application/octet-stream");
    }
}
