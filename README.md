# YestPlay plugin 輸入／導航層重寫（建置錯誤修正累積包）

修正：keybinds.rs:40、navigation.rs:426/435 三處 `unsafe { ... } as ...` 加括號（編譯器要求），另 navigation.rs:500 同類寫法一併加括號防同錯。含原包全部 8 檔，只疊一次即齊全，不論原包疊過與否。

基準：96617f6 之上只疊一次。開發「YestPlay - 複製」與正式「YestPlay」兩份都要疊，crates 對齊根目錄覆蓋，完全關閉開發版後重新啟動。

內容 8 檔（crates/plugin/src/）：input.rs、navigation.rs、truckersmp.rs、mod_mount.rs、keybinds.rs、typing.rs、keyboard.rs、camera.rs。基準合共 2,982 行。
結構重組、私人改名全檔核對呼叫點、抽 helper、繁體中文自家註解，非逐行翻譯；公開 API、欄位／變體順序、常數、位元組模式、鍵碼表、字串、計時、浮點次序、原子 Ordering、extern "C" ABI 逐項保留；開啟邏輯不動；顯示注入（d3d/screens/hooks/frame）與遙測層未碰。

怎樣驗（照做即可）：
1. 兩份各疊一次，完全關閉開發版後重新啟動，開 companion 主畫面：左欄黃色卡（2.5.0-yux2004）正常，無黑屏、白屏。
2. 進遊戲開駕駛室：中控畫面正常顯示；滑鼠點中控應用能切換、點按鈕有反應；鍵盤按鍵（例如切換畫面、音量）與之前一致。
3. 地圖：車走地圖跟，搜尋城市藍線、轉彎距離卡、白箭頭正常；如方便在地圖加一個途經點／前往，路線正常更新，結束路線正常。
4. 冷藏頁能開、溫度顯示、電源與溫度加減按鈕正常；切音樂／Spotify 能載入播放，YouTube 聲音距離感與之前相若（鏡頭定位）。
5. 打字情境（如搜尋城市輸入）能正常輸入，遊戲本身按鍵不被吃掉；停車與行車時輸入行為與之前一致。
6. 以上正常後正式版雙擊 Build-YestPlay.bat 建置，通過再上傳。建議 commit：Plugin: rewrite input, navigation, truckersmp, mod mount, keybinds, typing, keyboard and camera modules
