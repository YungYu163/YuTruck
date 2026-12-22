# YestPlay setup 安裝鏈核心重寫修正包（基準 cfe7b37，累積包）

修正：game_mod.rs collect_sharp_interior_files 內 newline_of(text) 改為 newline_of(&text)，解決 E0308 型別不符（expected &str, found String）。其餘 4 檔與原包相同。本包含原包全部 5 檔，只疊一次即齊全，不論原包疊過與否。

內容：crates/setup/src/game_mod.rs、tablet.rs、map.rs、cab_mark.rs、plugin.rs 共 5 檔。
開發「YestPlay - 複製」與正式「YestPlay」兩份各疊一次，crates 對齊根目錄覆蓋，完全關閉開發版後重新啟動。

怎樣驗：
1. 兩份各疊一次，完全關閉開發版後重新啟動，開 companion 主畫面：左欄黃色卡（2.5.0-yux2004）正常，無黑屏、白屏。
2. 切到地圖頁：遊戲、玩家檔案、DLC／地圖準備狀態與之前一致；已就緒不無故重新準備。
3. 進遊戲開駕駛室：中控畫面正常顯示（平板模型與畫面在）、切地圖車走地圖跟、藍線與白箭頭正常；冷藏頁能開、溫度顯示正常。
4. 切音樂／Spotify 開一次能載入播放；回主畫面七個應用 4+3 正常。
5. 以上正常後正式版雙擊 Build-YestPlay.bat 建置，通過再上傳。
建議 commit：Setup: rewrite game mod, tablet, map, cab mark and plugin installation modules
