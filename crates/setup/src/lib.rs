//! 在玩家電腦上設定 WestPlay，供同伴程式的初次引導使用：找出遊戲
//! （每個安裝、其版本與 DLC）、玩家的設定檔與各設定檔使用的模組，
//! 以及哪些模組帶有地圖。尋找過程只讀不寫；建置 WestPlay 的遊戲模組時
//! 只寫入它自己的檔案（`game_mod`）。
//!
//! 模組宣告順序保持不變：先是駕駛室標記與遊戲本體相關模組，
//! 其後是地圖、位置與插件，再到設定檔、紀錄與周邊工具。

pub mod cab_mark;
pub mod dlc;
pub mod game;
pub mod game_mod;
pub mod map;
pub mod map_builder;
pub mod pick;
pub mod places;
pub mod plugin;
pub mod profiles;
pub mod record;
pub mod tablet;
pub mod truckersmp;
pub mod trucks;
pub mod uninstall;
pub mod vdf;
