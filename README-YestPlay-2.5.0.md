# YestPlay 2.5.0 增量包

基準：效能第十九版（包含全部效能與地圖修正），介面為 2.4.2 原版樣子。
覆蓋乾淨版 2.4.2 或已疊到第十九版的資料夾即可，不改開啟邏輯。

## 版本顯示面（逐個核對）
- 關於頁：2.5.0（由 brand 版本去除後綴顯示）
- 左邊欄黃色卡：2.5.0-yux2004（`ui/src/companion/brand.ts`）
- `Cargo.toml` workspace 版本：2.5.0-yux2004
- `ui/package.json` 版本：2.5.0-yux2004
- `app/tauri.conf.json` 版本：2.5.0，安裝程式名稱隨之為 YestPlay-2.5.0-setup.exe

## 本版內容回顧
效能三檔（低配／平衡／高配約 80% CPU）、工作竊取、超前預算、拆單線、
流水線化、分層加載（原版基礎層共用、ProMods 差異清單）、進度同步、
就緒標記（不重算）、總進度修正、開發模式地圖路徑、白屏最小修正。

實測參考（9950X + ProMods）：4 分 30 秒到 35%，12 分 25 秒完成；
原版存檔基礎層共用不再第二次全量計算。

## 驗證
覆蓋後跑 `npx tauri dev`：關於頁 2.5.0、黃色卡 2.5.0-yux2004、
介面正常不白屏、地圖就緒。建置報錯截圖終端原文。

## 正式建置 TypeScript 修正（buildfix）
正式建置 `tsc -b` 報 3 個錯誤，逐個按原文修正：
- `ui/src/cabin/state/launch.ts:139,140` TS18047 'launch' is possibly 'null'：
  根因是第十六版白屏修正以 `return` 停用 view-transition 後，後面整段
  轉場程式碼變成死碼，TypeScript 在死碼中不做 null 窄化。本版直接刪除
  死碼（animateNavigation / animateAppearance 的快照轉場段、intoSidebar、
  ICON_RADIUS、flushSync import），行為與第十六版完全相同：導航與外觀
  直接更新、不經快照，不白屏。不改開啟邏輯、不改介面排版。
- `ui/src/companion/preview.ts:87` TS2741 缺 perfMode：效能三檔新增
  `Settings.map.perfMode` 後，預覽用假設定未同步。補
  `perfMode: 'balanced'`（與 fast: false 的平衡檔一致）。

驗證：本機以完整 UI 原始碼疊加本包後跑 `tsc -p tsconfig.app.json`
與 `tsconfig.node.json`，均零錯誤通過；launch.ts / preview.ts 通過
Prettier 檢查。覆蓋後重新跑 Build-YestPlay.bat 即可。

## 最終修正（final）：補回 useSettings 遺失邏輯
效能包的 useSettings.ts 以較舊底稿製作，遺失 2.4.2 已有的
SerialQueue 儲存佇列、載入重試（退避最多 4 次）與 diagnostics 記錄。
本版以乾淨 2.4.2（commit 9d7cc0d）原版為底恢復全部邏輯，
只保留效能三檔新增的 perfMode 型別；diagnostics.ts 與
settingsQueue.ts 一併附上（與乾淨版相同），確保覆蓋一次完整。
不改開啟邏輯、不改介面排版。
