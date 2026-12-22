//! 接收主程式送來的畫面幀。
//!
//! 主程式把每一幀發佈在一張共享紋理裏（格式見 `westplay-shared`）。插件按名稱
//! 開啟那張紋理，在它的鍵控互斥鎖保護下把新幀複製到一張本地紋理；螢幕實際
//! 用的是本地副本，所以某一幀來不及取（互斥鎖被佔用）只是繼續顯示上一幀，
//! 不會令遊戲的渲染執行緒停下來等。

use std::sync::atomic::Ordering;

use westplay_shared::{FRAME_KEY, SCREEN_HEIGHT, SCREEN_WIDTH, frame_texture_name};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Device1,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIKeyedMutex};
use windows::core::{HSTRING, Interface};

use crate::{bridge, log};

/// 一個畫面來源：目前開啟的是哪一代共享紋理、它的本地副本，
/// 以及副本裏裝的是第幾幀。欄位次序與原版一致，勿隨意調動。
#[derive(Default)]
pub struct FrameSource {
    opened_generation: u32,
    shared_texture: Option<(ID3D11Texture2D, IDXGIKeyedMutex)>,
    local_copy: Option<ID3D11Texture2D>,
    copied_sequence: u64,
    copy_ready: bool,
}

impl FrameSource {
    /// 若主程式發佈了新幀便取回來。回傳最新一幀（B8G8R8A8、無型別）連同一個
    /// 隨每幀改變的版本號；主程式未運行或尚未送出任何幀時回傳 `None`。
    ///
    /// # Safety
    /// 必須在遊戲的渲染執行緒上呼叫，`device` 與 `context` 是遊戲當下
    /// 仍然有效的裝置與即時內容。
    pub unsafe fn update(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
    ) -> Option<(ID3D11Texture2D, u64)> {
        // SAFETY: 裝置與內容屬遊戲所有，在它這一幀期間有效（呼叫方的約定）；
        // 共享紋理只在持有其鍵控互斥鎖時複製，複製完立即釋放。
        unsafe {
            let host = &bridge::get()?.host;
            if !bridge::host_alive() {
                return None;
            }

            let generation = host.frame_generation.load(Ordering::Acquire);
            if generation == 0 {
                return None;
            }
            if generation != self.opened_generation {
                self.reopen_for_generation(device, generation);
            }

            let shared_pair = self.shared_texture.as_ref()?;
            let local = self.local_copy.as_ref()?;
            let sequence = host.frame_seq.load(Ordering::Acquire);
            if sequence != self.copied_sequence {
                copy_frame_now(
                    context,
                    shared_pair,
                    local,
                    sequence,
                    &mut self.copied_sequence,
                    &mut self.copy_ready,
                );
            }
            self.copy_ready.then(|| (local.clone(), self.copied_sequence))
        }
    }

    /// 換到新一代共享紋理：先把舊狀態全部清掉，再嘗試開啟新一代。
    /// 開不起來也不要緊，之後每一幀都會因為沒有共享紋理而回傳 `None`，
    /// 直到主程式再換一代為止。
    ///
    /// # Safety
    /// 與 [`Self::update`] 相同：遊戲的有效裝置，在其渲染執行緒上。
    unsafe fn reopen_for_generation(&mut self, device: &ID3D11Device, generation: u32) {
        // SAFETY: 遊戲的有效裝置（呼叫方的約定）。
        unsafe {
            self.reset_for_generation(generation);
            match self.open_and_prepare(device, generation) {
                Ok(()) => log!("frame: opened shared texture generation {generation}"),
                Err(e) => log!("frame: cannot open shared texture generation {generation}: {e}"),
            }
        }
    }

    /// 清空上一代留下的紋理與進度，次序與原版相同。
    fn reset_for_generation(&mut self, generation: u32) {
        self.opened_generation = generation;
        self.shared_texture = None;
        self.local_copy = None;
        self.copy_ready = false;
        self.copied_sequence = 0;
    }

    /// 開啟指定一代的共享紋理並備好本地副本，兩者都成功才存進 `self`。
    ///
    /// # Safety
    /// 與 [`Self::update`] 相同：遊戲的有效裝置，在其渲染執行緒上。
    unsafe fn open_and_prepare(&mut self, device: &ID3D11Device, generation: u32) -> windows::core::Result<()> {
        // SAFETY: 遊戲的有效裝置（呼叫方的約定）；描述結構都是本地變數，
        // 共享紋理若不是螢幕預期的那種幀，會在開啟階段已被拒絕。
        unsafe {
            let (shared, mutex, desc) = open_shared_texture(device, generation)?;
            let local = create_local_copy(device, &desc)?;
            self.shared_texture = Some((shared, mutex));
            self.local_copy = Some(local);
            Ok(())
        }
    }
}

/// 按名稱開啟某代共享紋理，連同它的鍵控互斥鎖與描述一併交回。
/// 紋理規格不合螢幕要求時直接拒絕，不會留下一張不能用的紋理。
///
/// # Safety
/// `device` 是遊戲的有效裝置，在其渲染執行緒上呼叫。
unsafe fn open_shared_texture(
    device: &ID3D11Device,
    generation: u32,
) -> windows::core::Result<(ID3D11Texture2D, IDXGIKeyedMutex, D3D11_TEXTURE2D_DESC)> {
    // SAFETY: 遊戲的有效裝置（呼叫方的約定）；描述結構是本地變數。
    unsafe {
        let device1: ID3D11Device1 = device.cast()?;
        let name = HSTRING::from(frame_texture_name(generation));
        let shared: ID3D11Texture2D =
            device1.OpenSharedResourceByName(&name, (DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE).0)?;
        let mutex: IDXGIKeyedMutex = shared.cast()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        shared.GetDesc(&mut desc);
        // 螢幕會把整幀複製進遊戲自己的紋理，所以只接受為螢幕而造的那種幀。
        if let Err(problem) = check_shared_frame(desc.Width, desc.Height, desc.Format, desc.SampleDesc.Count) {
            return Err(windows::core::Error::new(E_INVALIDARG, format!("refused: {problem}")));
        }
        Ok((shared, mutex, desc))
    }
}

/// 按共享紋理的尺寸造一張本地副本紋理。
///
/// # Safety
/// `device` 是遊戲的有效裝置，在其渲染執行緒上呼叫。
unsafe fn create_local_copy(
    device: &ID3D11Device,
    desc: &D3D11_TEXTURE2D_DESC,
) -> windows::core::Result<ID3D11Texture2D> {
    // SAFETY: 遊戲的有效裝置（呼叫方的約定）；描述結構是本地變數。
    unsafe {
        // 用無型別格式，之後才複製得進螢幕紋理——遊戲以 B8G8R8A8 sRGB 載入它，
        // 而主程式的像素本來就是 sRGB 編碼，遊戲取樣時解碼正好正確。
        let local_desc = D3D11_TEXTURE2D_DESC {
            Width: desc.Width,
            Height: desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_TYPELESS,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut local = None;
        device.CreateTexture2D(&local_desc, None, Some(&mut local))?;
        local.ok_or_else(windows::core::Error::empty)
    }
}

/// 把共享紋理裏的新幀複製到本地副本。取不到互斥鎖便甚麼都不做，
/// 進度保持原樣，下一幀再試。
///
/// # Safety
/// `context` 是遊戲的即時內容，在其渲染執行緒上呼叫；`shared_pair` 與
/// `local` 是同一代的共享紋理與其本地副本。
unsafe fn copy_frame_now(
    context: &ID3D11DeviceContext,
    shared_pair: &(ID3D11Texture2D, IDXGIKeyedMutex),
    local: &ID3D11Texture2D,
    sequence: u64,
    copied_sequence: &mut u64,
    copy_ready: &mut bool,
) {
    let (shared, mutex) = shared_pair;
    // SAFETY: 遊戲的即時內容（呼叫方的約定）；共享紋理只在持有其鍵控
    // 互斥鎖期間複製，複製完立即釋放。
    unsafe {
        // 逾時設零：絕不拖住遊戲的渲染執行緒。`AcquireSync` 逾時時回傳的
        // 是成功碼，所以要直接比較原始 HRESULT 是否為零。
        let acquired = (Interface::vtable(mutex).AcquireSync)(mutex.as_raw(), FRAME_KEY, 0);
        if acquired.0 == 0 {
            context.CopyResource(local, shared);
            let _ = mutex.ReleaseSync(FRAME_KEY);
            *copied_sequence = sequence;
            *copy_ready = true;
        }
    }
}

/// 共享紋理是否為螢幕能接收的那種幀（[`SCREEN_WIDTH`] x [`SCREEN_HEIGHT`]、
/// 單一樣本、主程式所造的 B8G8R8A8）；不合時說明哪裏不合。螢幕會把整幀
/// 複製進遊戲自己的螢幕紋理，而在規格不符的紋理之間複製，於遊戲驅動裏
/// 是未定義行為，所以寧可拒絕也不能將就。
fn check_shared_frame(width: u32, height: u32, format: DXGI_FORMAT, samples: u32) -> Result<(), String> {
    if (width, height) != (SCREEN_WIDTH, SCREEN_HEIGHT) {
        return Err(format!("{width} x {height}, not {SCREEN_WIDTH} x {SCREEN_HEIGHT}"));
    }
    if format != DXGI_FORMAT_B8G8R8A8_UNORM {
        return Err(format!("format {}, not B8G8R8A8", format.0));
    }
    if samples != 1 {
        return Err(format!("{samples} samples, not one"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

    #[test]
    fn takes_only_the_frames_the_screens_are_made_for() {
        let format = DXGI_FORMAT_B8G8R8A8_UNORM;
        assert_eq!(check_shared_frame(SCREEN_WIDTH, SCREEN_HEIGHT, format, 1), Ok(()));
        // 開發用主程式用了另一尺寸：太大會溢出螢幕，太小會填不滿。
        assert!(check_shared_frame(1920, 1080, format, 1).is_err());
        assert!(check_shared_frame(800, 480, format, 1).is_err());
        assert!(check_shared_frame(SCREEN_WIDTH, SCREEN_HEIGHT + 1, format, 1).is_err());
        assert!(check_shared_frame(SCREEN_WIDTH, SCREEN_HEIGHT, DXGI_FORMAT_R8G8B8A8_UNORM, 1).is_err());
        assert!(check_shared_frame(SCREEN_WIDTH, SCREEN_HEIGHT, format, 4).is_err());
    }

    #[test]
    fn rejects_frames_one_pixel_or_one_sample_out() {
        let format = DXGI_FORMAT_B8G8R8A8_UNORM;
        assert!(check_shared_frame(SCREEN_WIDTH + 1, SCREEN_HEIGHT, format, 1).is_err());
        assert!(check_shared_frame(SCREEN_WIDTH - 1, SCREEN_HEIGHT, format, 1).is_err());
        assert!(check_shared_frame(SCREEN_WIDTH, SCREEN_HEIGHT - 1, format, 1).is_err());
        assert!(check_shared_frame(SCREEN_WIDTH, SCREEN_HEIGHT, format, 0).is_err());
        assert!(check_shared_frame(SCREEN_WIDTH, SCREEN_HEIGHT, format, 2).is_err());
    }
}
