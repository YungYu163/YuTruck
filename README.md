# YestPlay 地圖第 8 關：area／buildings 重寫

基準：54761c6（第 7 關 surface 存檔後）

## 內容（2 檔）
- `crates/mapdata/src/area.rs`：2691 → 2676 行
- `crates/mapdata/src/buildings.rs`：1640 → 1684 行

結構重組、私人改名全檔核對呼叫點、抽 helper、繁體中文自家註解，非逐行翻譯。
公開 API、欄位／變體順序、常數、錯誤字串、浮點次序、排序／tie-breaking、並行編排逐項保留；不改開啟邏輯。
既有測試全保留（area 17、buildings 18），另補邊界測試（area +9、buildings +6）。
含量估計約降 2.2 點（約 35.0% → 約 32.8%，估計口徑）。生成層至此全清，之後渲染引擎。

驗證：公開宣告零缺失零新增；crate::／super:: 引用逐一核對存在；括號平衡；
`//!` 模組註解無 `///` 打斷（E0753 防護）；迭代器未宣告 mut 卻呼叫 any/all/find/next 零殘留（E0596 防護）；
大小寫同名清零；zip 解開逐檔 diff 一致、包檔齊全。
誠實說明：本機無 Rust 工具鏈，未編譯、未跑 cargo test，正式建置為準。

## 怎樣驗（照做即可）
1. 開發「YestPlay - 複製」與正式「YestPlay」兩份各疊一次，`crates` 對齊根目錄覆蓋，重新啟動開發版。
2. 進遊戲開地圖，車開動地圖跟著車走；道路、路口、建築、地面鋪面顯示正常，無破面、無缺塊、建築不消失不浮空。
3. 搜尋一個城市設目的地，藍色路線出現；轉彎處左上距離卡有數字、白箭頭在行車線上，圓環出口提示正常。
4. 沿海或湖邊水面形狀正常；城市名稱、地標、路牌圖示正常；縮小地圖看世界圖、海岸線正常。
5. 以上正常後正式版雙擊 `Build-YestPlay.bat` 建置，通過再上傳。
   建議 commit：`Mapdata stage 8: rewrite area and buildings generation layer`
