//! 把 Visual C++ 執行階段靜態連結進外掛程式，做法與 Tauri 連結主程式相同：
//! 玩家電腦若未裝 Visual C++ Redistributable，便沒有 `VCRUNTIME140.dll`，
//! 遊戲根本載入不了外掛程式（game.log 報「unable to load: 0000007E」，
//! 主程式卻能照常運行）。C 執行階段本體（UCRT）仍用 Windows 自帶的，
//! 它是 Windows 10 與 11 的一部分。
//!
//! 做法取自 ChrisDenton 的 `static_vcruntime`
//! （MIT/Apache-2.0，<https://github.com/ChrisDenton/static_vcruntime/>），
//! 與 `tauri-build` 所用相同，debug 建置亦然。

use std::fs;
use std::io::Write;
use std::path::Path;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    override_msvcrt_lib();
    // Rust 未寫死、但會互相衝突的程式庫：一律排除。
    for lib in [
        "libvcruntimed.lib",
        "vcruntime.lib",
        "vcruntimed.lib",
        "libcmtd.lib",
        "msvcrt.lib",
        "msvcrtd.lib",
        "libucrt.lib",
        "libucrtd.lib",
    ] {
        println!("cargo:rustc-link-arg=/NODEFAULTLIB:{lib}");
    }
    // 要用的：執行階段啟動部分與 VC 執行階段靜態庫，UCRT 用 Windows 自帶的。
    for lib in ["libcmt.lib", "libvcruntime.lib", "ucrt.lib"] {
        println!("cargo:rustc-link-arg=/DEFAULTLIB:{lib}");
    }
}

/// Rust 寫死了 `msvcrt.lib`：放一個近乎空白的同名檔在前面，讓連結器先找到它。
fn override_msvcrt_lib() {
    let machine: &[u8] = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => &[0x64, 0x86],
        Ok("x86") => &[0x4C, 0x01],
        _ => return,
    };
    let bytes: &[u8] = &[
        1, 0, 94, 3, 96, 98, 60, 0, 0, 0, 1, 0, 0, 0, 0, 0, 132, 1, 46, 100, 114, 101, 99, 116, 118, 101, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 60, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 10, 16, 0, 46, 100, 114, 101, 99,
        116, 118, 101, 0, 0, 0, 0, 1, 0, 0, 0, 3, 0, 4, 0, 0, 0,
    ];
    let out_dir = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    let path = Path::new(&out_dir).join("msvcrt.lib");
    if let Ok(mut file) = fs::OpenOptions::new().write(true).create_new(true).open(path) {
        file.write_all(machine).expect("writing the empty msvcrt.lib");
        file.write_all(bytes).expect("writing the empty msvcrt.lib");
    }
    println!("cargo:rustc-link-search=native={out_dir}");
}
