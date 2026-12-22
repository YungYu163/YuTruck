//! 在遊戲所用顯示卡上建立的 D3D11 裝置，以及與遊戲插件共享的那張畫面紋理。

use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIAdapter, IDXGIDevice,
    IDXGIFactory4, IDXGIKeyedMutex, IDXGIResource1,
};
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::core::{HSTRING, Interface, Result};

/// 一個已建立好的 D3D11 裝置連同其即時內容（context）、WinRT 包裝與所屬顯示卡資料。
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    /// 同一裝置的 WinRT `IDirect3DDevice` 形式，供 Windows Graphics Capture 使用。
    pub winrt_device: IDirect3DDevice,
    pub luid: LUID,
    pub adapter_name: String,
}

impl Gpu {
    /// 在 `luid` 指定的顯示卡上建立裝置；`None` 時用系統預設卡。
    pub fn new(luid: Option<LUID>) -> Result<Self> {
        // SAFETY: 全部是傳本機變數的一般 Direct3D／DXGI 呼叫；裝置與 context 以擁有權形式回傳。
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1()?;
            let adapter = pick_adapter(&factory, luid)?;
            let description = adapter.GetDesc()?;
            let (device, context) = create_device_pair(&adapter)?;
            // 擷取回呼在工作執行緒上跑，裝置要容許多執行緒同時使用。
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let winrt_device = CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
            Ok(Self {
                device,
                context,
                winrt_device,
                luid: description.AdapterLuid,
                adapter_name: adapter_display_name(&description.Description),
            })
        }
    }
}

/// 按 LUID 找指定顯示卡；未指定時取列舉的第一張（預設卡）。
///
/// # Safety
/// `factory` 必須是仍然有效的 DXGI 工廠。
unsafe fn pick_adapter(factory: &IDXGIFactory4, wanted: Option<LUID>) -> Result<IDXGIAdapter> {
    // SAFETY: 由呼叫者保證工廠有效；回傳的 adapter 自帶參照計數。
    unsafe {
        match wanted {
            Some(luid) => factory.EnumAdapterByLuid(luid),
            None => factory.EnumAdapters(0),
        }
    }
}

/// 在 `adapter` 上建立 D3D11 裝置與其即時 context（BGRA 支援開啟，WebView2 畫面是 BGRA）。
///
/// # Safety
/// `adapter` 必須是仍然有效的 DXGI adapter。
unsafe fn create_device_pair(adapter: &IDXGIAdapter) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    // SAFETY: 由呼叫者保證 adapter 有效；其餘參數全是本機變數或常數，
    // 裝置與 context 經輸出參數以擁有權形式交回。
    unsafe {
        let mut device_slot = None;
        let mut context_slot = None;
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device_slot),
            None,
            Some(&mut context_slot),
        )?;
        let device: ID3D11Device = device_slot.ok_or_else(windows::core::Error::empty)?;
        let context = context_slot.ok_or_else(windows::core::Error::empty)?;
        Ok((device, context))
    }
}

/// DXGI 描述裏的定長 UTF-16 名稱轉成字串，只去掉尾部補的 NUL（不修空白，與 graphics 的清理不同）。
fn adapter_display_name(units: &[u16]) -> String {
    String::from_utf16_lossy(units).trim_end_matches('\0').to_string()
}

/// 以名稱與遊戲共享的 BGRA 紋理，由 keyed mutex 守護，同一時間只有一方能碰。
pub struct SharedFrame {
    pub texture: ID3D11Texture2D,
    pub mutex: IDXGIKeyedMutex,
    pub width: u32,
    pub height: u32,
    handle: HANDLE,
}

// SAFETY: D3D11 資源與 DXGI keyed mutex 本身可跨執行緒使用（不像 device context，而這裏沒有持有它）；
// handle 只在銷毀時關閉一次。
unsafe impl Send for SharedFrame {}
// SAFETY: 同 Send 的理由：紋理與 mutex 可同時被多條執行緒使用。
unsafe impl Sync for SharedFrame {}

impl SharedFrame {
    /// 建立 `width`×`height` 的共享紋理，並以 `generation` 對應的名稱開共享 handle，
    /// 令遊戲插件能按名找到它。舊一代的名稱隨其 handle 關閉而失效。
    pub fn new(gpu: &Gpu, width: u32, height: u32, generation: u32) -> Result<Self> {
        // SAFETY: gpu 的裝置在呼叫期間有效；紋理描述與 handle 都是本機變數。
        unsafe {
            let description = shared_texture_description(width, height);
            let mut texture_slot = None;
            gpu.device.CreateTexture2D(&description, None, Some(&mut texture_slot))?;
            let texture: ID3D11Texture2D = texture_slot.ok_or_else(windows::core::Error::empty)?;
            let mutex = texture.cast()?;
            let shared_name = HSTRING::from(westplay_shared::frame_texture_name(generation));
            // 只要這個 handle 開著，名稱就一直可被解析。
            let handle = texture.cast::<IDXGIResource1>()?.CreateSharedHandle(
                None,
                (DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE).0,
                &shared_name,
            )?;
            Ok(Self { texture, mutex, width, height, handle })
        }
    }

    /// 不等待地嘗試鎖住紋理。`AcquireSync` 把逾時也報作成功碼，所以要直接比較原始 HRESULT。
    pub fn try_lock(&self) -> Lock {
        let outcome =
            // SAFETY: keyed mutex 是這張紋理自己的，隨紋理存活；逾時為零，只回狀態。
            unsafe { (Interface::vtable(&self.mutex).AcquireSync)(self.mutex.as_raw(), westplay_shared::FRAME_KEY, 0) };
        classify_lock_result(outcome.0)
    }

    /// 放開 [`SharedFrame::try_lock`] 取得的鎖。
    pub fn unlock(&self) {
        // SAFETY: 只由持鎖者呼叫：unlock 必跟在成功取得鎖的 try_lock 之後。
        unsafe {
            let _ = self.mutex.ReleaseSync(westplay_shared::FRAME_KEY);
        }
    }
}

/// 共享畫面紋理的描述：單層 BGRA、無多重取樣、可作 shader 資源與 render target，
/// 以 NT handle 加 keyed mutex 形式共享。
fn shared_texture_description(width: u32, height: u32) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0) as u32,
    }
}

/// 嘗試鎖定共享紋理的結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    /// 已鎖定：複製完記得 [`SharedFrame::unlock`]。
    Held,
    /// 遊戲正在從中複製（或等待逾時）：稍後再試。
    Busy,
    /// 另一方持鎖時死掉（遊戲在複製途中崩潰）：紋理與其鎖已不一致，
    /// 須按 DXGI 指引以新一代重新建立。
    Abandoned,
}

/// 解讀 `AcquireSync` 的原始 HRESULT：0 是拿到鎖，0x80（放棄碼）是對方持鎖身亡，
/// 其餘（包括同屬成功碼的 WAIT_TIMEOUT）一律當忙碌、稍後重試。
fn classify_lock_result(hresult: i32) -> Lock {
    const ABANDONED_CODE: i32 = 0x80;
    match hresult {
        0 => Lock::Held,
        ABANDONED_CODE => Lock::Abandoned,
        _ => Lock::Busy,
    }
}

impl Drop for SharedFrame {
    fn drop(&mut self) {
        // SAFETY: 共享 handle 是這張紋理自己的，只在銷毀時關閉這一次。
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_a_lock_abandoned_by_a_dead_game_from_a_busy_one() {
        assert_eq!(classify_lock_result(0), Lock::Held);
        // WAIT_TIMEOUT 同屬成功碼：當忙碌。
        assert_eq!(classify_lock_result(0x102), Lock::Busy);
        assert_eq!(classify_lock_result(0x80), Lock::Abandoned);
        // DXGI_ERROR_DEVICE_REMOVED 之類不在這裏處理（管線本來就會按遊戲的 GPU 重建）。
        assert_eq!(classify_lock_result(0x887A0005u32 as i32), Lock::Busy);
    }

    #[test]
    fn only_the_exact_codes_mean_held_or_abandoned() {
        // 鄰近值、負數與極端值都不誤判。
        assert_eq!(classify_lock_result(1), Lock::Busy);
        assert_eq!(classify_lock_result(0x7f), Lock::Busy);
        assert_eq!(classify_lock_result(0x81), Lock::Busy);
        assert_eq!(classify_lock_result(-1), Lock::Busy);
        assert_eq!(classify_lock_result(i32::MIN), Lock::Busy);
        assert_eq!(classify_lock_result(i32::MAX), Lock::Busy);
    }

    #[test]
    fn adapter_display_name_strips_only_trailing_nuls() {
        let padded: Vec<u16> = "Card X".encode_utf16().chain([0, 0]).collect();
        assert_eq!(adapter_display_name(&padded), "Card X");
        // 空白保留（與 graphics::cleaned_name 的修空白不同），中間的 NUL 亦保留。
        let spaced: Vec<u16> = " Card ".encode_utf16().chain([0]).collect();
        assert_eq!(adapter_display_name(&spaced), " Card ");
        assert_eq!(adapter_display_name(&[]), "");
        assert_eq!(adapter_display_name(&[0, 0]), "");
    }

    #[test]
    fn shared_texture_description_keeps_its_shape() {
        let description = shared_texture_description(1920, 1080);
        assert_eq!((description.Width, description.Height), (1920, 1080));
        assert_eq!((description.MipLevels, description.ArraySize), (1, 1));
        assert_eq!(description.Format, DXGI_FORMAT_B8G8R8A8_UNORM);
        assert_eq!((description.SampleDesc.Count, description.SampleDesc.Quality), (1, 0));
        assert_eq!(description.Usage, D3D11_USAGE_DEFAULT);
        assert_eq!(
            description.BindFlags,
            (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32
        );
        assert_eq!(description.CPUAccessFlags, 0);
        assert_eq!(
            description.MiscFlags,
            (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0) as u32
        );
    }
}
