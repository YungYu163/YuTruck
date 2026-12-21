//! 地圖需要的遊戲紋理：未壓縮的 8 位元色影像（道路編號牌）。
//!
//! 來源有二：封存內的紋理條目，或由封存解出的 `.dds` 檔。讀入後裁切到
//! 可見範圍（alpha 大於 0 的部分），再寫成 PNG 給頁面顯示。
//! PNG 的壓縮設定是輸出合約的一部分（黃金比對逐位元組看路牌），不可順手更改。

use std::io::Write;

/// 一張影像的像素：由上而下逐列，每像素 4 位元組（紅、綠、藍、alpha；
/// 色彩照儲存原樣，遊戲 UI 紋理為 sRGB）。
#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 讀得懂的 DXGI 格式：8 位元 RGBA 與 BGRA，線性或 sRGB 位元組相同。
const RGBA_FORMATS: [u32; 2] = [28, 29];
const BGRA_FORMATS: [u32; 2] = [87, 91];

impl Texture {
    /// 由最上層 mip 的位元組建影像：DXGI `format`，列距 `pitch` 位元組
    /// （`None` 代表緊密排列）。讀不懂時 `Err` 說明原因。
    pub fn from_pixels(
        width: u32,
        height: u32,
        format: u32,
        data: &[u8],
        pitch: Option<usize>,
    ) -> Result<Self, String> {
        let swap_red_blue = if BGRA_FORMATS.contains(&format) {
            true
        } else if RGBA_FORMATS.contains(&format) {
            false
        } else {
            return Err(format!("texture format {format} (only uncompressed 8-bit colour is read)"));
        };
        if width == 0 || height == 0 {
            return Err(format!("a {width}×{height} image"));
        }
        let row_bytes = width as usize * 4;
        let pitch = pitch.unwrap_or(row_bytes);
        // 最後一列只需 row_bytes，不必佔滿 pitch。
        let needed = pitch.checked_mul(height as usize - 1).and_then(|n| n.checked_add(row_bytes));
        if pitch < row_bytes || needed.map_or(true, |n| data.len() < n) {
            return Err(format!("{} bytes for a {width}×{height} image", data.len()));
        }
        let mut rgba = Vec::with_capacity(row_bytes * height as usize);
        for y in 0..height as usize {
            let row = &data[y * pitch..y * pitch + row_bytes];
            for pixel in row.chunks_exact(4) {
                let [first, green, third, alpha] = pixel.try_into().unwrap();
                if swap_red_blue {
                    rgba.extend([third, green, first, alpha]);
                } else {
                    rgba.extend([first, green, third, alpha]);
                }
            }
        }
        Ok(Texture { width, height, rgba })
    }

    /// 由 `.dds` 檔建影像：DX10 標頭帶格式，舊標頭以 32 位元遮罩判讀。
    pub fn from_dds(data: &[u8]) -> Result<Self, String> {
        let word_at = |at: usize| -> Option<u32> {
            data.get(at..at + 4).map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
        };
        if data.get(..4) != Some(b"DDS ") {
            return Err("not a DDS file".into());
        }
        let height = word_at(12).unwrap_or(0);
        let width = word_at(16).unwrap_or(0);
        let fourcc = data.get(84..88).unwrap_or_default();
        if fourcc == b"DX10" {
            let format = word_at(128).ok_or("short DX10 header")?;
            return Self::from_pixels(width, height, format, data.get(148..).unwrap_or_default(), None);
        }
        // 舊標頭：每像素 32 位元，紅遮罩在高位是 BGRA、在低位是 RGBA。
        let bits = word_at(88).unwrap_or(0);
        let red_mask = word_at(92).unwrap_or(0);
        let format = match (bits, red_mask) {
            (32, 0x00ff_0000) => BGRA_FORMATS[0],
            (32, 0x0000_00ff) => RGBA_FORMATS[0],
            _ => return Err(format!("DDS pixel format {:?}", String::from_utf8_lossy(fourcc))),
        };
        Self::from_pixels(width, height, format, data.get(128..).unwrap_or_default(), None)
    }

    /// 裁切到可見像素（alpha 大於 0）的最小矩形；整張透明回 `None`。
    pub fn cropped(&self) -> Option<Texture> {
        let width = self.width as usize;
        if width == 0 || self.height == 0 {
            return None;
        }
        let (mut x0, mut y0) = (usize::MAX, usize::MAX);
        let (mut x1, mut y1) = (0usize, 0usize);
        let mut any = false;
        for (index, pixel) in self.rgba.chunks_exact(4).enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            any = true;
            let (x, y) = (index % width, index / width);
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
        }
        if !any {
            return None;
        }
        let (out_width, out_height) = (x1 - x0 + 1, y1 - y0 + 1);
        let mut rgba = Vec::with_capacity(out_width * out_height * 4);
        for y in y0..=y1 {
            let start = (y * width + x0) * 4;
            rgba.extend(&self.rgba[start..start + out_width * 4]);
        }
        Some(Texture { width: out_width as u32, height: out_height as u32, rgba })
    }

    /// 寫成 PNG 位元組（8 位元 RGBA、逐列無濾鏡、zlib 最佳壓縮）。
    pub fn png(&self) -> Vec<u8> {
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend((data.len() as u32).to_be_bytes());
            let mut crc = flate2::Crc::new();
            crc.update(kind);
            crc.update(data);
            out.extend(kind);
            out.extend(data);
            out.extend(crc.sum().to_be_bytes());
        }
        let mut header = Vec::with_capacity(13);
        header.extend(self.width.to_be_bytes());
        header.extend(self.height.to_be_bytes());
        header.extend([8, 6, 0, 0, 0]); // 8 位元、RGBA、deflate、無濾鏡選擇、不交錯
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        for row in self.rgba.chunks_exact((self.width * 4) as usize) {
            encoder.write_all(&[0]).and_then(|()| encoder.write_all(row)).expect("writing to memory");
        }
        let compressed = encoder.finish().expect("writing to memory");
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        chunk(&mut out, b"IHDR", &header);
        chunk(&mut out, b"IDAT", &compressed);
        chunk(&mut out, b"IEND", &[]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_bgra_into_rgba_and_crops_to_what_shows() {
        // 3×2, BGRA: a transparent column on the left; blue and red pixels.
        let bgra = [0, 0, 0, 0, 255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0, 0, 255, 0, 128, 0, 0, 0, 0];
        let texture = Texture::from_pixels(3, 2, 91, &bgra, None).unwrap();
        assert_eq!(&texture.rgba[4..8], &[0, 0, 255, 255]);
        let cropped = texture.cropped().unwrap();
        assert_eq!(&cropped.rgba[..4], &[0, 0, 255, 255]);
        assert_eq!((cropped.width, cropped.height), (2, 2));
        assert!(Texture::from_pixels(3, 2, 71, &bgra, None).is_err(), "block-compressed formats aren't read");
        // An image of nothing: refused, not a wrap of its rows.
        for (width, height) in [(0, 2), (3, 0), (0, 0)] {
            assert!(Texture::from_pixels(width, height, 91, &bgra, None).is_err(), "{width}×{height}");
        }
    }

    #[test]
    fn writes_a_png_file() {
        let texture = Texture { width: 1, height: 1, rgba: vec![10, 20, 30, 255] };
        let png = texture.png();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert!(png.ends_with(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82]));
    }

    #[test]
    fn pitch_and_dds_headers_read_the_same_pixels() {
        // 差分補強：pitch 大於列寬、DX10 與舊遮罩兩種 DDS 標頭。
        let padded = [10, 20, 30, 255, 99, 99, 99, 99, 40, 50, 60, 255, 99, 99, 99, 99];
        let texture = Texture::from_pixels(1, 2, 28, &padded, Some(8)).unwrap();
        assert_eq!(texture.rgba, vec![10, 20, 30, 255, 40, 50, 60, 255]);
        assert!(Texture::from_pixels(2, 2, 28, &padded, Some(4)).is_err(), "pitch narrower than a row");

        let mut dds = vec![0u8; 148];
        dds[..4].copy_from_slice(b"DDS ");
        dds[12..16].copy_from_slice(&1u32.to_le_bytes());
        dds[16..20].copy_from_slice(&1u32.to_le_bytes());
        dds[84..88].copy_from_slice(b"DX10");
        dds[128..132].copy_from_slice(&28u32.to_le_bytes());
        dds.extend([10, 20, 30, 255]);
        assert_eq!(Texture::from_dds(&dds).unwrap().rgba, vec![10, 20, 30, 255]);

        let mut legacy = vec![0u8; 128];
        legacy[..4].copy_from_slice(b"DDS ");
        legacy[12..16].copy_from_slice(&1u32.to_le_bytes());
        legacy[16..20].copy_from_slice(&1u32.to_le_bytes());
        legacy[88..92].copy_from_slice(&32u32.to_le_bytes());
        legacy[92..96].copy_from_slice(&0x00ff_0000u32.to_le_bytes());
        legacy.extend([30, 20, 10, 255]); // BGRA 儲存
        assert_eq!(Texture::from_dds(&legacy).unwrap().rgba, vec![10, 20, 30, 255]);
        assert!(Texture::from_dds(b"nope").is_err());
        assert!(Texture { width: 1, height: 1, rgba: vec![0, 0, 0, 0] }.cropped().is_none());
    }
}
