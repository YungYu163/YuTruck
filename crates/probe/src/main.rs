//! 探測子程序（見 `westplay_shared::probe`）：在本程序內於一個隱藏視窗上
//! 建立用完即棄的 D3D11 裝置與交換鏈，逐行印出插件要掛鉤的各函數位置，
//! 每個都須落在 Windows 本身的 `dxgi.dll` 或 `d3d11.dll` 之內。由插件在
//! 遊戲啟動時執行，以免為了探測而在遊戲程序內建立任何東西。
//!
//! 結束碼：0 表示全部找到；2 表示裝置建立失敗；3 表示某函數落在
//! Windows 本身的 DLL 之外（即本程序的 DirectX 亦被他人掛鉤，沒有
//! 可交給插件的位置）。

#![windows_subsystem = "windows"]

use std::io::Write;

use westplay_shared::probe::{
    self, Located, VTBL_CONTEXT_OM_SET_RENDER_TARGETS, VTBL_CONTEXT_OM_SET_RENDER_TARGETS_AND_UAVS,
    VTBL_CONTEXT_PS_SET_SHADER_RESOURCES, VTBL_DEVICE_CREATE_SHADER_RESOURCE_VIEW, VTBL_DEVICE_CREATE_TEXTURE2D,
    VTBL_SWAPCHAIN_PRESENT, VTBL_SWAPCHAIN1_PRESENT1,
};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, D3D11CreateDeviceAndSwapChain, ID3D11Device, ID3D11DeviceContext,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_MODE_DESC, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    DXGI_SWAP_CHAIN_DESC, DXGI_SWAP_EFFECT_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGISwapChain,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW};
use windows::core::{BOOL, Interface, w};

fn main() {
    let found = match locate_all() {
        Ok(found) => found,
        Err((code, why)) => {
            eprintln!("westplay-probe: {why}");
            std::process::exit(code);
        }
    };
    let mut out = std::io::stdout().lock();
    for (name, located) in &found {
        let _ = writeln!(out, "{}", probe::line(name, located));
    }
    let _ = out.flush();
}

// ---------------------------------------------------------------------------
// 定位與核對
// ---------------------------------------------------------------------------

/// 模組路徑（已轉小寫）是否為 Windows 系統資料夾內的 `dxgi.dll` 或
/// `d3d11.dll`；`system` 為小寫的系統資料夾路徑，查不到時一律不算。
fn is_windows_dx_module(module_lowercase: &str, system: Option<&str>) -> bool {
    let in_system = system.is_some_and(|system| module_lowercase.starts_with(&format!("{system}\\")));
    in_system && (module_lowercase.ends_with("\\dxgi.dll") || module_lowercase.ends_with("\\d3d11.dll"))
}

/// 逐個函數（名稱見 [`probe::NAMES`]）定位，並核對每個都落在 Windows
/// 本身的 DLL 之內；否則回傳結束碼與原因。
fn locate_all() -> Result<Vec<(&'static str, Located)>, (i32, String)> {
    let addresses = collect_vtable_addresses().map_err(|why| (2, why))?;
    let system = system_folder_lowercase();
    let mut found = Vec::new();
    for (name, address) in addresses {
        let located = probe::locate(address).ok_or_else(|| (3, format!("{name} at {address:#x} in no module")))?;
        if !is_windows_dx_module(&located.module.to_lowercase(), system.as_deref()) {
            return Err((3, format!("{name} in {}, not Windows' own dxgi.dll or d3d11.dll", located.module)));
        }
        found.push((name, located));
    }
    Ok(found)
}

/// Windows 的系統資料夾（例如 `C:\Windows\System32`），轉為小寫；
/// 查詢失敗或路徑過長時回傳 `None`。
fn system_folder_lowercase() -> Option<String> {
    let mut path = [0u16; 260];
    // SAFETY: 本地緩衝區，並已給出其長度。
    let length = (unsafe { GetSystemDirectoryW(Some(&mut path)) }) as usize;
    (length > 0 && length < path.len()).then(|| String::from_utf16_lossy(&path[..length]).to_lowercase())
}

// ---------------------------------------------------------------------------
// 建立用完即棄的裝置並讀取 vtable
// ---------------------------------------------------------------------------

/// 建立一個隱藏視窗，供其上的裝置與交換鏈使用。
///
/// # Safety
/// 呼叫者須在使用完畢後銷毀回傳的視窗，且只在本執行緒使用。
unsafe fn create_hidden_window() -> Result<HWND, String> {
    // SAFETY: 以系統本身的 `STATIC` 類別建立隱藏視窗，字串為靜態字串；
    // 視窗的銷毀由呼叫者負責。
    unsafe {
        let hinstance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("westplay-probe"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            64,
            64,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW: {e}"))
    }
}

/// 各函數的位址：趁用完即棄的裝置、內容與交換鏈尚存活時，從它們的
/// vtable 逐格讀出。視窗在此建立並銷毀。
fn collect_vtable_addresses() -> Result<Vec<(&'static str, usize)>, String> {
    // SAFETY: 隱藏視窗在此建立、讀取完畢後銷毀；讀取期間各物件存活，
    // 每格都在其介面的固定佈局之內。
    unsafe {
        let hwnd = create_hidden_window()?;
        let read = read_object_vtables(hwnd);
        let _ = DestroyWindow(hwnd);
        read
    }
}

/// 交換鏈的描述：64×64、單一緩衝、視窗模式，輸出至 `hwnd`。
fn swap_chain_description(hwnd: HWND) -> DXGI_SWAP_CHAIN_DESC {
    DXGI_SWAP_CHAIN_DESC {
        BufferDesc: DXGI_MODE_DESC { Width: 64, Height: 64, Format: DXGI_FORMAT_R8G8B8A8_UNORM, ..Default::default() },
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 1,
        OutputWindow: hwnd,
        Windowed: BOOL::from(true),
        SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
        Flags: 0,
    }
}

/// 讀取 COM 物件 vtable 的第 `slot` 格，即該格所指的函數位址。
///
/// # Safety
/// `object` 須為存活的 COM 物件，且 `slot` 在其介面的固定佈局之內。
unsafe fn vtable_slot(object: *mut core::ffi::c_void, slot: usize) -> usize {
    // SAFETY: 依本函數的約定，物件存活且格位在佈局之內。
    unsafe { *(*(object as *const *const usize)).add(slot) }
}

/// # Safety
/// `hwnd` 須為本執行緒尚存活的視窗。
unsafe fn read_object_vtables(hwnd: HWND) -> Result<Vec<(&'static str, usize)>, String> {
    // SAFETY: 在 `hwnd`（呼叫期間存活）上建立用完即棄的裝置與交換鏈，
    // 描述為本地結構；各函數在其存活物件的 vtable 固定佈局內讀取。
    unsafe {
        let desc = swap_chain_description(hwnd);
        let mut swapchain: Option<IDXGISwapChain> = None;
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        D3D11CreateDeviceAndSwapChain(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            D3D11_SDK_VERSION,
            Some(&desc),
            Some(&mut swapchain),
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .map_err(|e| format!("D3D11CreateDeviceAndSwapChain: {e}"))?;
        let device = device.ok_or("no device")?;
        let context = context.ok_or("no context")?;
        let swapchain = swapchain.ok_or("no swap chain")?;
        Ok(vec![
            ("create_texture2d", vtable_slot(device.as_raw(), VTBL_DEVICE_CREATE_TEXTURE2D)),
            ("create_shader_resource_view", vtable_slot(device.as_raw(), VTBL_DEVICE_CREATE_SHADER_RESOURCE_VIEW)),
            ("ps_set_shader_resources", vtable_slot(context.as_raw(), VTBL_CONTEXT_PS_SET_SHADER_RESOURCES)),
            ("om_set_render_targets", vtable_slot(context.as_raw(), VTBL_CONTEXT_OM_SET_RENDER_TARGETS)),
            ("om_set_render_targets_and_uavs", vtable_slot(context.as_raw(), VTBL_CONTEXT_OM_SET_RENDER_TARGETS_AND_UAVS)),
            ("present", vtable_slot(swapchain.as_raw(), VTBL_SWAPCHAIN_PRESENT)),
            ("present1", vtable_slot(swapchain.as_raw(), VTBL_SWAPCHAIN1_PRESENT1)),
            ("swapchain_vtable", *(swapchain.as_raw() as *const usize)),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每個函數都找到，且都在 Windows 本身的 dxgi.dll 或 d3d11.dll 之內；
    /// 印出的行經插件讀回後指向同一位置，在本程序內解析亦然。
    #[test]
    fn finds_every_function_in_windows_own_dlls() {
        let found = locate_all().unwrap();
        assert_eq!(found.iter().map(|(name, _)| *name).collect::<Vec<_>>(), probe::NAMES);
        let output: String = found.iter().map(|(name, located)| probe::line(name, located) + "\n").collect();
        let read = probe::parse(&output).unwrap();
        for (name, located) in &found {
            assert_eq!(&read[*name], located);
            let address = probe::resolve(located).unwrap();
            assert_eq!(probe::locate(address).as_ref(), Some(located), "{name}");
        }
        assert!(read["present"].module.to_lowercase().ends_with("\\dxgi.dll"));
        assert!(read["create_texture2d"].module.to_lowercase().ends_with("\\d3d11.dll"));
    }
}
