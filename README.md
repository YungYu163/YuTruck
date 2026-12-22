# YestPlay host 地圖層重寫（基準 2253043）

內容：crates/host/src/maps.rs、performance.rs、map_process.rs、gpu_contention.rs 共 4 檔。
效能參數原樣保留：地圖查看間隔、進度節流、建置程序優先級、效能取樣窗口、GPU 競爭測量參數均未改。

## 怎樣驗
1. 開發「YestPlay - 複製」與正式「YestPlay」兩份各疊一次，crates 對齊根目錄覆蓋；完全關閉開發版後重新啟動。
2. 開 companion 主畫面：左欄黃色卡 2.5.0-yux2004 正常，無黑屏、白屏；切到地圖頁，遊戲、玩家檔案、DLC／地圖準備狀態與之前一致，已就緒的地圖直接顯示就緒、不無故重新準備。
3. 進遊戲開地圖：車走地圖跟，搜尋城市藍線出現、轉彎距離卡有數字、白箭頭貼在行車線上，圓環出口正常。
4. 開車數分鐘：地圖跟隨流暢、無卡頓加重；切 Spotify 或 YouTube Music 能載入播放（效能取樣涉及各設定檔）。
5. （可選，效能對照）如本來就要重新準備地圖：準備期間進度持續推進、CPU 使用與之前相若（高配約 80%），完成時間不應明顯變長；不用為驗此包特意全量重建 ProMods。
6. 以上正常後正式版雙擊 Build-YestPlay.bat 建置，通過再上傳。
建議 commit：Host: rewrite maps, performance, map process and GPU contention modules
