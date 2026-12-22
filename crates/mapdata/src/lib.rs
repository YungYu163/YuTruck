//! 從玩家自有的遊戲副本讀取地圖，供 YestPlay 的地圖應用使用。本 crate 讀到的
//! 任何東西都不隨 YestPlay 發佈：每位玩家的地圖都來自其自有遊戲檔案
//! （且只包括其擁有的地圖 DLC 與模組）。
//!
//! 遊戲檔案直接從其 `.scs` 封存讀取（[`archive`]，由 [`files`] 掛載）。
//!
//! 遊戲封存與二進位地圖檔案的佈局由 ts-map 專案摸清
//! （<https://github.com/dariowouters/ts-map>，MIT 授權，© Dario Wouters），
//! 本 crate 的讀取方式跟隨其做法；見 THIRD_PARTY_NOTICES.md。地形、`.aux`
//! 與 `.data` 的佈局參考 TruckLib（<https://github.com/sk-zk/TruckLib>，GPL）
//! 學得，僅作參考：沒有使用其任何程式碼。

pub mod access;
pub mod archive;
pub mod area;
pub mod buildings;
/// CityHash64，與外掛程式共用（外掛程式以車輛 id 的雜湊指名車輛：`yestplay_shared::vehicle_marked`）。
pub use yestplay_shared::cityhash;
pub mod countries;
pub mod data;
pub mod dlc;
pub mod export;
pub mod files;
pub mod gdeflate;
pub mod geometry;
pub mod junctions;
pub mod landmarks;
pub mod lanes;
pub mod locale;
pub mod meshes;
pub mod no_entry;
pub mod phases;
pub mod pmd;
pub mod pmg;
pub mod prefab;
pub mod reader;
pub mod routing;
pub mod same_map;
pub mod save;
pub mod sea;
pub mod sector;
pub mod signs;
pub mod surface;
pub mod sii;
pub mod terrain;
pub mod texture;
pub mod threads;
pub mod tiles;
pub mod token;
pub mod world;
pub mod world_picture;

#[cfg(test)]
mod test_dir;
