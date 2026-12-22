//! 遊戲鏡頭所在之處，好讓 YouTube 的聲音由駕駛室傳出、距離與鏡頭相若（SDK 沒有說，
//! GPU 也只拿到相對於鏡頭的位置）。
//!
//! 鏡頭位置存在遊戲執行檔的一個靜態變數裏：三個 32 位元浮點數，即鏡頭的世界座標
//! （遊戲圍繞它繪製世界的那個）。靠它周邊的遊戲程式碼來找，所以遊戲更新搬動了它
//! 仍找得到：每幀寫入它的程式碼（位置由堆疊複製過來，x 與 y 一次寫八個位元組、
//! z 寫四個位元組），以及讀取它來把位置換成相對鏡頭的程式碼（三下減法）。
//! 兩者都必須恰好出現一處、而且指向同一位址；否則鏡頭位置視為未知。
//! 2026-10-15 於 1.61 找到（在 +0x36921d8），以讀取遊戲記憶體探測確認。

use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::System::LibraryLoader::GetModuleHandleW;

use crate::log;
use crate::navigation::Image;

/// 鏡頭位置靜態變數的位址；0 表示未知。
static CAMERA_ADDR: AtomicUsize = AtomicUsize::new(0);

/// `movsd xmm0, [rsp+70h]; mov eax, [rsp+78h]; movsd [rip+X], xmm0; mov [rip+X+8], eax`（`None`：任何位元組）。
const WRITE_SITE: &[Option<u8>] = &[
    Some(0xf2),
    Some(0x0f),
    Some(0x10),
    Some(0x44),
    Some(0x24),
    Some(0x70),
    Some(0x8b),
    Some(0x44),
    Some(0x24),
    Some(0x78),
    Some(0xf2),
    Some(0x0f),
    Some(0x11),
    Some(0x05),
    None,
    None,
    None,
    None,
    Some(0x89),
    Some(0x05),
    None,
    None,
    None,
    None,
];

/// `subss xmm7, [rip+X]; mulss xmm0, xmm6; subss xmm1, [rip+X+4]; subss xmm0, [rip+X+8]`。
const READ_SITE: &[Option<u8>] = &[
    Some(0xf3),
    Some(0x0f),
    Some(0x5c),
    Some(0x3d),
    None,
    None,
    None,
    None,
    Some(0xf3),
    Some(0x0f),
    Some(0x59),
    Some(0xc6),
    Some(0xf3),
    Some(0x0f),
    Some(0x5c),
    Some(0x0d),
    None,
    None,
    None,
    None,
    Some(0xf3),
    Some(0x0f),
    Some(0x5c),
    Some(0x05),
    None,
    None,
    None,
    None,
];

/// 在執行中的遊戲裏找鏡頭位置；找到與否都會記錄。
///
/// # Safety
/// 在遊戲程序內（外掛程式載入其中）。
pub unsafe fn locate() {
    // SAFETY: 在遊戲程序內（本函數的約定）。
    let found = unsafe { search_camera() };
    if found.is_none() {
        log!("camera: the game's camera code isn't the version WestPlay knows; the camera isn't known");
    }
    CAMERA_ADDR.store(found.unwrap_or(0), Ordering::Release);
}

/// [`locate`] 的實際搜尋；找到時記錄其偏移，找不到回傳 `None` 由呼叫者記錄。
///
/// # Safety
/// 在遊戲程序內（外掛程式載入其中）。
unsafe fn search_camera() -> Option<usize> {
    // SAFETY: 不給名稱即遊戲自己的執行檔，整個程序存續期間都映射着。
    let base = unsafe { GetModuleHandleW(None) }.ok()?.0 as usize;
    // SAFETY: `base` 是遊戲執行檔，如其映射的樣子。
    let image = unsafe { Image::of(base) }?;
    let position = agreeing_position(&image)?;
    log!("camera: found at +{:#x}", position - base);
    Some(position)
}

/// 鏡頭位置在遊戲程式碼（`image`，其執行檔如映射的樣子）裏的位址：寫入處與讀取處
/// 共同指向的那個；兩者不是各恰好一處、或指向不一致，便回傳 `None`。
fn agreeing_position(image: &Image) -> Option<usize> {
    let write_at = image.unique_masked(WRITE_SITE)?;
    let read_at = image.unique_masked(READ_SITE)?;
    // 每個 RIP 相對位址：位移在 `at`，由其指令結尾起算。
    // SAFETY: `at` 在模式配對到的指令之內，位於映像的程式碼中。
    let rip_target =
        |at: usize| (at + 4).wrapping_add_signed(i32::from_le_bytes(unsafe { *(at as *const [u8; 4]) }) as isize);
    let position = rip_target(write_at + 14);
    let checks: [(usize, usize); 4] = [
        (rip_target(write_at + 20), position + 8),
        (rip_target(read_at + 4), position),
        (rip_target(read_at + 16), position + 4),
        (rip_target(read_at + 24), position + 8),
    ];
    checks.iter().all(|(named, expected)| named == expected).then_some(position)
}

/// 鏡頭現時的世界座標（米），若已知。
pub fn position() -> Option<[f32; 3]> {
    let at = CAMERA_ADDR.load(Ordering::Acquire);
    match at {
        0 => None,
        // 遊戲執行檔的一個靜態變數：遊戲運行多久它就在多久。
        // SAFETY: 遊戲執行檔的靜態變數（由 `locate` 找到），遊戲運行期間一直映射着；
        // 按其原樣讀取。
        _ => Some(unsafe { (at as *const [f32; 3]).read_unaligned() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 在 `WESTPLAY_GAME_EXES` 點名的每個遊戲版本（ETS2 的、ATS 的）裏找到的鏡頭位置，印出來。
    #[test]
    #[ignore = "needs game executables: WESTPLAY_GAME_EXES"]
    fn camera_found_in_each_game_build() {
        for (exe, image) in crate::navigation::game_exes() {
            let base = image.as_ptr() as usize;
            // SAFETY: `image` 按映射的 PE 映像排好，搜尋期間一直存活。
            let found =
                unsafe { Image::of(base) }.as_ref().and_then(agreeing_position).map(|position| position - base);
            println!("{exe}: camera at {found:x?}");
            assert!(found.is_some(), "{exe}: the camera isn't found");
        }
    }
}
