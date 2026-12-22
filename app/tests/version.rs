//! YestPlay 只有一個版本號：工作區的（Cargo.toml 的 workspace.package.version），發佈時改該處。
//! 必須重複寫同一版本號的地方（Tauri 設定，會寫入應用程式的檔案詳細資料；介面的 package.json）
//! 須與它一致，更新記錄亦須有該版本的條目（或 Unreleased 段）。

use std::path::Path;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn read(path: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).unwrap()
}

fn json_version(path: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(&read(path)).unwrap();
    value["version"].as_str().unwrap_or_else(|| panic!("{path} has no version")).to_owned()
}

#[test]
fn every_place_says_the_workspaces_version() {
    assert_eq!(json_version("tauri.conf.json"), VERSION, "app/tauri.conf.json");
    assert_eq!(json_version("../ui/package.json"), VERSION, "ui/package.json");
}

#[test]
fn the_changelog_has_this_version_or_whats_to_come() {
    let changelog = read("../CHANGELOG.md");
    let release = format!("\n## {VERSION} ");
    assert!(
        changelog.contains(&release) || changelog.contains("\n## Unreleased"),
        "CHANGELOG.md has neither `## {VERSION} (date)` nor `## Unreleased`"
    );
}
