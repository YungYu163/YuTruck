//! 畫面亮度（設定 › 外觀 › 亮度）：要的是真正的亮度，不是黑色遮罩——
//! 按螢幕背光縮放光量那樣縮放畫面發出的光。在遊戲顯示的幀合成時套用：
//! 頁面、其中播放的影片、以及蓋在上面的游標一併變暗，這是頁面本身做不到的。
//! 在線性光中處理：每種顏色由 sRGB 解碼、縮放光量、再編碼，
//! 經 Direct2D 的表格傳輸完成。
//!
//! 滑桿按人眼均勻（CIE 明度）由最低光量到全部光量，永不全黑，
//! 正如任何螢幕的最低亮度都不會全黑。

use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COMPOSITE_MODE_SOURCE_COPY, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1TableTransfer, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_MULTI_THREADED,
    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_PROPERTY_TYPE_BOOL, D2D1_PROPERTY_TYPE_UNKNOWN,
    D2D1_TABLETRANSFER_PROP_ALPHA_DISABLE, D2D1_TABLETRANSFER_PROP_BLUE_TABLE, D2D1_TABLETRANSFER_PROP_CLAMP_OUTPUT,
    D2D1_TABLETRANSFER_PROP_GREEN_TABLE, D2D1_TABLETRANSFER_PROP_RED_TABLE, D2D1CreateFactory, ID2D1Bitmap1,
    ID2D1DeviceContext, ID2D1Effect, ID2D1Factory1, ID2D1Image,
};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::core::{Interface, Result};

use crate::gpu::Gpu;

/// 滑桿最低的光量，佔螢幕全部光量的比例（CIE 明度 100 分之 9）。
pub const LEAST_LIGHT: f32 = 0.01;

/// 每個通道表格的項目數（Direct2D 在項目之間作直線插值）。
const TABLE_ENTRIES: usize = 256;

/// 滑桿位置 `level`（0 至 1）對應的光量（0 至 1，線性）：按 CIE 明度
/// 對人眼均勻，底部為最低光量，頂部為全部光量。
pub fn light(level: f32) -> f32 {
    let level = if level.is_finite() { level.clamp(0.0, 1.0) } else { 1.0 };
    let least = cie_lightness(LEAST_LIGHT);
    light_from_lightness(least + (100.0 - least) * level)
}

/// 光量 `y`（0 至 1）的 CIE 明度（0 至 100）。
fn cie_lightness(y: f32) -> f32 {
    if y > 216.0 / 24389.0 { 116.0 * y.cbrt() - 16.0 } else { y * 24389.0 / 27.0 }
}

/// CIE 明度 `l`（0 至 100）對應的光量（0 至 1）。
fn light_from_lightness(l: f32) -> f32 {
    if l > 8.0 { ((l + 16.0) / 116.0).powi(3) } else { l * 27.0 / 24389.0 }
}

/// sRGB 通道值（0 至 1）換算成光量。
fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

/// 光量（0 至 1）換算成 sRGB 通道值。
fn linear_to_srgb(light: f32) -> f32 {
    if light <= 0.003_130_8 { light * 12.92 } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 }
}

/// sRGB 通道值 `value`（0 至 1）把光量按 `light` 縮放後的結果。
pub fn dimmed(value: f32, light: f32) -> f32 {
    linear_to_srgb(srgb_to_linear(value.clamp(0.0, 1.0)) * light.clamp(0.0, 1.0))
}

/// `light` 對應的通道表格：輸入 sRGB 值，輸出光量縮放後的 sRGB 值。
fn channel_table(light: f32) -> Vec<f32> {
    (0..TABLE_ENTRIES).map(|step| dimmed(step as f32 / (TABLE_ENTRIES - 1) as f32, light)).collect()
}


/// 來源與目標紋理共用的點陣圖描述（B8G8R8A8 預乘 alpha、96 dpi），只差用途選項。
fn bitmap_properties(
    options: windows::Win32::Graphics::Direct2D::D2D1_BITMAP_OPTIONS,
) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: options,
        colorContext: std::mem::ManuallyDrop::new(None),
    }
}

/// 一個通道的轉換表位元組（小端序 f32），供 Direct2D 表格傳輸效果設定。
fn table_bytes(light: f32) -> Vec<u8> {
    channel_table(light).iter().flat_map(|value| value.to_le_bytes()).collect()
}

/// 把一張紋理複製到另一張（頁面幀到遊戲顯示的幀），同時縮放光量。
pub struct Dimmer {
    device_context: ID2D1DeviceContext,
    transfer: ID2D1Effect,
    cached_light: std::cell::Cell<Option<f32>>,
    _held_source: ID2D1Bitmap1,
    _held_target: ID2D1Bitmap1,
}

impl Dimmer {
    /// 由 `source`（B8G8R8A8，著色器資源）到 `target`（同大小同格式，渲染目標），
    /// 在 `gpu` 的裝置上建立。
    pub fn new(gpu: &Gpu, source: &ID3D11Texture2D, target: &ID3D11Texture2D) -> Result<Self> {
        // SAFETY: 在主機存活的裝置與紋理上作一般 Direct2D 呼叫，描述都是區域變數。
        // 工廠用多執行緒模式：裝置與 Windows 擷取執行緒共用。
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)?;
            let device = factory.CreateDevice(&gpu.device.cast::<IDXGIDevice>()?)?;
            let context = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let source = context.CreateBitmapFromDxgiSurface(
                &source.cast::<IDXGISurface>()?,
                Some(&bitmap_properties(D2D1_BITMAP_OPTIONS_NONE)),
            )?;
            let target = context.CreateBitmapFromDxgiSurface(
                &target.cast::<IDXGISurface>()?,
                Some(&bitmap_properties(D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)),
            )?;
            context.SetTarget(&target);
            let effect = context.CreateEffect(&CLSID_D2D1TableTransfer)?;
            effect.SetInput(0, &source, true);
            let yes = 1i32.to_le_bytes();
            effect.SetValue(D2D1_TABLETRANSFER_PROP_ALPHA_DISABLE.0 as u32, D2D1_PROPERTY_TYPE_BOOL, &yes)?;
            effect.SetValue(D2D1_TABLETRANSFER_PROP_CLAMP_OUTPUT.0 as u32, D2D1_PROPERTY_TYPE_BOOL, &yes)?;
            Ok(Self { device_context: context, transfer: effect, cached_light: std::cell::Cell::new(None), _held_source: source, _held_target: target })
        }
    }

    /// 把來源複製到目標，光量按 `light`（0 至 1）縮放。
    pub fn draw(&self, light: f32) -> Result<()> {
        if self.cached_light.get() != Some(light) {
            let bytes: Vec<u8> = table_bytes(light);
            for channel in [
                D2D1_TABLETRANSFER_PROP_RED_TABLE,
                D2D1_TABLETRANSFER_PROP_GREEN_TABLE,
                D2D1_TABLETRANSFER_PROP_BLUE_TABLE,
            ] {
                // SAFETY: 效果自身屬性的浮點表格，位元組在呼叫期間存活。
                unsafe { self.transfer.SetValue(channel.0 as u32, D2D1_PROPERTY_TYPE_UNKNOWN, &bytes)? };
            }
            self.cached_light.set(Some(light));
        }
        // SAFETY: 在存活的內容、其目標與來源上的效果作一般 Direct2D 呼叫。
        // 整個目標都會被寫入（複製而非混合，幀的透明角落保持透明）。
        unsafe {
            self.device_context.BeginDraw();
            self.device_context.DrawImage(
                &self.transfer.cast::<ID2D1Image>()?,
                None,
                None,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                D2D1_COMPOSITE_MODE_SOURCE_COPY,
            );
            self.device_context.EndDraw(None, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slider_goes_from_the_least_light_to_all_of_it_evenly_for_the_eye() {
        assert!((light(0.0) - LEAST_LIGHT).abs() < 1e-4);
        assert!((light(1.0) - 1.0).abs() < 1e-5);
        assert!((light(0.5) - 0.225).abs() < 0.01, "{}", light(0.5));
        assert!((1..=100).all(|step| light(step as f32 / 100.0) > light((step - 1) as f32 / 100.0)));
        assert_eq!((light(-1.0), light(2.0), light(f32::NAN)), (light(0.0), 1.0, 1.0));
    }

    #[test]
    fn dims_in_light_not_in_srgb_values() {
        let value = dimmed(188.0 / 255.0, 0.5);
        assert!((value * 255.0 - 137.0).abs() < 1.0, "{}", value * 255.0);
        assert_eq!(dimmed(0.0, 0.3), 0.0);
        assert!((0..=255).all(|step| (dimmed(step as f32 / 255.0, 1.0) * 255.0 - step as f32).abs() < 0.01));
        let half = channel_table(0.5);
        assert_eq!((half.len(), half[0]), (TABLE_ENTRIES, 0.0));
        assert!((half[TABLE_ENTRIES - 1] - linear_to_srgb(0.5)).abs() < 1e-6);
    }

    #[test]
    #[ignore = "draws on the GPU"]
    fn copies_a_frame_with_its_light_scaled() {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ,
            D3D11_MAPPED_SUBRESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
            D3D11_USAGE_STAGING,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        let (width, height) = (8u32, 2u32);
        let gpu = Gpu::new(None).unwrap();
        let greys = [255u8, 255, 188, 188, 100, 100, 20, 20];
        let pixels: Vec<u8> =
            greys.iter().flat_map(|&g| [g, g, g, 255]).chain(std::iter::repeat_n(0u8, width as usize * 4)).collect();
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let initial =
            D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: width * 4, SysMemSlicePitch: 0 };
        let white = vec![255u8; (width * height * 4) as usize];
        let before =
            D3D11_SUBRESOURCE_DATA { pSysMem: white.as_ptr().cast(), SysMemPitch: width * 4, SysMemSlicePitch: 0 };
        let (mut source, mut target, mut staging) = (None, None, None);
        unsafe {
            gpu.device.CreateTexture2D(&desc, Some(&initial), Some(&mut source)).unwrap();
            desc.BindFlags = (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32;
            gpu.device.CreateTexture2D(&desc, Some(&before), Some(&mut target)).unwrap();
        }
        let (source, target) = (source.unwrap(), target.unwrap());
        let dimmer = Dimmer::new(&gpu, &source, &target).unwrap();
        dimmer.draw(0.5).unwrap();

        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut read = vec![0u8; (width * height * 4) as usize];
        unsafe {
            gpu.device.CreateTexture2D(&desc, None, Some(&mut staging)).unwrap();
            let staging = staging.unwrap();
            gpu.context.CopyResource(&staging, &target);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
            for row in 0..height as usize {
                let from = (mapped.pData as *const u8).add(row * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(from, read[row * width as usize * 4..].as_mut_ptr(), width as usize * 4);
            }
            gpu.context.Unmap(&staging, 0);
        }
        let pixel = |x: u32, y: u32| {
            let at = ((y * width + x) * 4) as usize;
            [read[at], read[at + 1], read[at + 2], read[at + 3]]
        };
        for (x, &grey) in greys.iter().enumerate() {
            let want = (dimmed(grey as f32 / 255.0, 0.5) * 255.0).round() as i32;
            let [b, g, r, a] = pixel(x as u32, 0);
            assert!(
                [b, g, r].iter().all(|&c| (c as i32 - want).abs() <= 1) && a == 255,
                "grey {grey}: {:?}, want {want}",
                pixel(x as u32, 0)
            );
        }
        assert!((0..width).all(|x| pixel(x, 1) == [0, 0, 0, 0]), "the clear row: {:?}", pixel(0, 1));
    }

    #[test]
    fn dimmed_clamps_out_of_range_inputs() {
        assert_eq!(dimmed(-1.0, 0.5), 0.0);
        assert!((dimmed(2.0, 1.0) - 1.0).abs() < 1e-6);
        assert_eq!(dimmed(0.5, -1.0), 0.0);
        assert_eq!(table_bytes(1.0).len(), TABLE_ENTRIES * 4);
    }

}
