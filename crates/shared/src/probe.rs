//! 探針程序（`westplay-probe.exe`，放在遊戲 plugins 資料夾裏、插件旁邊）：
//! 在自己獨立的程序裏找出插件要掛鉤的 DirectX 函數在哪裏。
//!
//! 插件以前在遊戲內造一個用完即棄的 D3D11 裝置與交換鏈來讀這些函數位址。
//! 監視遊戲建立交換鏈的工具（OptiScaler 逐個包裝、Steam overlay 掛鉤
//! Present）連我們那個也一併接管，放掉之後遊戲第一幀就崩（玩家個案
//! 2026-11-07：test.7 造了又放、甚麼都沒掛，崩；test.6 沒造，正常玩）。
//! 探針改在自己的程序裏造，那些工具不在場；它以「DLL 檔案 + 檔內偏移」
//! 報出每個函數：Windows 自家的 `dxgi.dll` 與 `d3d11.dll`，與遊戲載入的
//! 是同一批檔案（以映像的時間戳與大小核對）。
//!
//! 輸出每行一個函數：名稱、DLL 路徑、映像時間戳、大小、偏移，以 tab 分隔
//! （[`line`] 組行、[`parse`] 讀回）。

use std::collections::HashMap;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
    GetModuleHandleExW, GetModuleHandleW,
};
use windows::core::{HSTRING, PCWSTR};

/// 探針的檔名，放在插件旁邊。
pub const FILE_NAME: &str = "westplay-probe.exe";

/// 各函數在所屬介面 vtable 的槽位（介面佈局固定）：依次是 ID3D11Device、
/// ID3D11DeviceContext、IDXGISwapChain、IDXGISwapChain1。
pub const VTBL_DEVICE_CREATE_TEXTURE2D: usize = 5;
pub const VTBL_DEVICE_CREATE_SHADER_RESOURCE_VIEW: usize = 7;
pub const VTBL_CONTEXT_PS_SET_SHADER_RESOURCES: usize = 8;
pub const VTBL_CONTEXT_OM_SET_RENDER_TARGETS: usize = 33;
pub const VTBL_CONTEXT_OM_SET_RENDER_TARGETS_AND_UAVS: usize = 34;
pub const VTBL_SWAPCHAIN_PRESENT: usize = 8;
pub const VTBL_SWAPCHAIN1_PRESENT1: usize = 22;

/// 探針要找的東西，以名稱報出：插件掛鉤的 D3D11 裝置與 context 函數、
/// 交換鏈的 Present 與 Present1、以及交換鏈的 vtable。
pub const NAMES: [&str; 8] = [
    "create_texture2d",
    "create_shader_resource_view",
    "ps_set_shader_resources",
    "om_set_render_targets",
    "om_set_render_targets_and_uavs",
    "present",
    "present1",
    "swapchain_vtable",
];

/// 一樣東西的位置：所在 DLL 的路徑、該映像的時間戳與大小（PE 標頭的
/// `TimeDateStamp` 與 `SizeOfImage`；同一檔案在另一程序載入，兩者相同）、
/// 以及在映像內的偏移。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Located {
    pub module: String,
    pub stamp: u32,
    pub size: u32,
    pub offset: usize,
}

/// 把 `address` 定位到它所在的 DLL（不在任何 DLL 則 `None`）。
pub fn locate(address: usize) -> Option<Located> {
    let module = module_containing(address)?;
    // SAFETY: 模組已載入（引用計數原封不動），標頭就地讀取、路徑讀進本地緩衝。
    let (stamp, size) = unsafe { pe_identity(module.0 as usize) }?;
    Some(Located {
        module: module_path(module),
        stamp,
        size,
        offset: address.wrapping_sub(module.0 as usize),
    })
}

/// 查包含 `address` 的已載入模組，不增減其引用計數。
fn module_containing(address: usize) -> Option<HMODULE> {
    let mut module = HMODULE::default();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    // SAFETY: `address` 只作查詢、從不跟隨解引用；`module` 是本地變數。
    unsafe { GetModuleHandleExW(flags, PCWSTR(address as *const u16), &mut module).ok()? };
    Some(module)
}

/// 已載入模組的檔案路徑。
fn module_path(module: HMODULE) -> String {
    let mut path = [0u16; 520];
    // SAFETY: `module` 是已載入模組的控制代碼；緩衝為本地陣列，長度如實傳入。
    let length = (unsafe { GetModuleFileNameW(Some(module), &mut path) }) as usize;
    String::from_utf16_lossy(&path[..length])
}

/// `located` 在本程序的位置：同一 DLL 已在此載入（路徑相同、時間戳與大小
/// 相符）則回傳基址加偏移；否則回傳不合的原因。
pub fn resolve(located: &Located) -> Result<usize, String> {
    let module = loaded_module(&located.module)
        .ok_or_else(|| format!("{} isn't loaded here", located.module))?;
    // SAFETY: 模組已載入，其標頭就地讀取。
    let (stamp, size) = unsafe { pe_identity(module.0 as usize) }
        .ok_or_else(|| format!("{}: no PE header", located.module))?;
    if (stamp, size) != (located.stamp, located.size) {
        return Err(format!(
            "{} here isn't the probe's (stamp {stamp:#x} size {size:#x}, the probe's {:#x} {:#x})",
            located.module, located.stamp, located.size
        ));
    }
    if located.offset >= size as usize {
        return Err(format!("{} offset {:#x} past its image", located.module, located.offset));
    }
    Ok(module.0 as usize + located.offset)
}

/// 以路徑查已載入的模組（不取引用計數：是遊戲載入的，長駐不卸）。
fn loaded_module(path: &String) -> Option<HMODULE> {
    let wide = HSTRING::from(path);
    // SAFETY: `wide` 在呼叫期間存活，指標指向其 NUL 結尾的 UTF-16 內容。
    unsafe { GetModuleHandleW(PCWSTR(wide.as_ptr())).ok() }
}

/// 已載入映像的 PE 身份：`TimeDateStamp` 與 `SizeOfImage`。
///
/// # Safety
/// `base` 必須是已載入模組的基址（其標頭已映射）。
unsafe fn pe_identity(base: usize) -> Option<(u32, u32)> {
    // SAFETY: DOS 標頭在基址，NT 標頭在 e_lfanew 所指處（呼叫方的契約）。
    unsafe {
        if std::ptr::read_unaligned(base as *const u16) != 0x5A4D {
            return None;
        }
        let nt = base + std::ptr::read_unaligned((base + 0x3C) as *const u32) as usize;
        if std::ptr::read_unaligned(nt as *const u32) != 0x0000_4550 {
            return None;
        }
        // FileHeader.TimeDateStamp 在 +8；OptionalHeader（在 +24）的 SizeOfImage 在其 +56。
        let stamp = std::ptr::read_unaligned((nt + 8) as *const u32);
        let size = std::ptr::read_unaligned((nt + 24 + 56) as *const u32);
        Some((stamp, size))
    }
}

/// 探針輸出的一行。
pub fn line(name: &str, located: &Located) -> String {
    format!("{name}\t{}\t{:x}\t{:x}\t{:x}", located.module, located.stamp, located.size, located.offset)
}

/// 讀探針的全部輸出：[`NAMES`] 每個都要齊（缺了回傳原因）。
pub fn parse(output: &str) -> Result<HashMap<String, Located>, String> {
    let mut found: HashMap<String, Located> = HashMap::new();
    for text in output.lines().filter(|text| !text.trim().is_empty()) {
        let (name, located) = parse_line(text)?;
        found.insert(name, located);
    }
    match NAMES.iter().find(|name| !found.contains_key(**name)) {
        Some(missing) => Err(format!("no {missing} in its output")),
        None => Ok(found),
    }
}

/// 讀探針輸出的一行：名稱加位置，五個 tab 分隔欄位，數字為十六進位。
fn parse_line(text: &str) -> Result<(String, Located), String> {
    let fields: Vec<&str> = text.trim_end_matches('\r').split('\t').collect();
    let [name, module, stamp, size, offset] = fields[..] else {
        return Err(format!("not a line of it: {text}"));
    };
    let located = Located {
        module: module.to_owned(),
        stamp: hex_field(stamp, text)? as u32,
        size: hex_field(size, text)? as u32,
        offset: hex_field(offset, text)? as usize,
    };
    Ok((name.to_owned(), located))
}

/// 一個十六進位欄位；讀不懂時錯誤訊息帶上整行原文。
fn hex_field(field: &str, whole_line: &str) -> Result<u64, String> {
    u64::from_str_radix(field, 16).map_err(|_| format!("not a number: {whole_line}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 在此定位一個函數、再解析回來：同一位址；其輸出列讀回：同一位置。
    #[test]
    fn locates_and_resolves_a_function_in_its_dll() {
        // SAFETY: kernel32 自己的匯出，以名稱查詢，位址只作比對。
        let address = unsafe {
            let kernel32 = GetModuleHandleW(windows::core::w!("kernel32.dll")).unwrap();
            windows::Win32::System::LibraryLoader::GetProcAddress(kernel32, windows::core::s!("GetModuleFileNameW"))
                .unwrap() as usize
        };
        let located = locate(address).unwrap();
        assert!(located.module.to_lowercase().ends_with("kernel32.dll"), "{located:?}");
        assert_eq!(resolve(&located).unwrap(), address);
        // 同路徑但另一版本的檔案：拒絕。
        assert!(resolve(&Located { stamp: located.stamp ^ 1, ..located.clone() }).is_err());
        let all: String = NAMES.iter().map(|name| line(name, &located) + "\n").collect();
        let read = parse(&all).unwrap();
        assert_eq!(read["present"], located);
        assert!(parse("present\tx\t1\t2\t3\n").unwrap_err().contains("no create_texture2d"));
        assert!(parse("half a line\n").is_err());
    }

    /// 邊界：空輸出缺第一個名稱；欄位數不對與非十六進位數字各有其錯誤；
    /// 空行與 CRLF 行尾照常讀。
    #[test]
    fn parse_rejects_malformed_output_and_tolerates_blank_lines() {
        assert!(parse("").unwrap_err().contains("no create_texture2d"));
        assert!(parse("present\tx\t1\t2\n").unwrap_err().contains("not a line of it"));
        assert!(parse("present\tx\tzz\t2\t3\n").unwrap_err().contains("not a number"));
        let located = Located { module: "C:\\dxgi.dll".to_owned(), stamp: 0xab, size: 0x1000, offset: 0x42 };
        let mut output = String::from("\n");
        for name in NAMES {
            output.push_str(&line(name, &located));
            output.push_str("\r\n");
        }
        assert_eq!(parse(&output).unwrap()["present1"], located);
    }
}
