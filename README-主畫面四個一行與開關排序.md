# 主畫面四個一行＋開關清單排序

基準：`f99a4fd` 加 `yestplay-remove-six-apps.zip`（刪除六個 apps 與顯示開關）之上只疊一次。
開發版「YestPlay - 複製」與正式版「YestPlay」兩份都要疊，解壓後 `ui` 對齊根目錄覆蓋。

## 內容（7 檔）

- `ui/src/cabin/home/pages.ts`：新增 `MOST_COLUMNS = 4`，主畫面最多四個一行，螢幕再寬也不排五個；窄螢幕或大字體仍可少於四個。圖示與字體大小不變，四欄下每格更寬、標籤更易讀。
- `ui/src/cabin/home/home.css`：註明四欄上限與隱藏後自動排版。
- `ui/src/cabin/home/pages.test.ts`：Scania Smart Dash 寬區改驗 4 欄，另驗超寬螢幕仍 4 欄。
- `ui/src/shared/appShow.ts`：新增 `sortedToggleableApps`，啟用的在上、停用的在下，兩組各自保持原有次序。
- `ui/src/shared/appShow.test.ts`：排序測試。
- `ui/src/companion/pages/Customize.tsx`：主畫面應用開關清單改用排序後次序，開關一撥即時跟隨（關掉的沉到下面、打開的回到上面）。
- `ui/src/companion/pages/Customize.css`：停用項名稱淡化，與啟用組分明。

主畫面隱藏應用後自動排版沿用既有邏輯：七個全顯示 4+3，隱藏音樂類後其餘自動補位成 4+2、4+1 等。

## 驗證

- TypeScript `tsc -b --force` 含全部 test 檔零錯誤（重建驗證樹：final-source 疊歷次包至 remove-six-apps 再疊本包，刪已刪的 `update.test.ts`；包內不含驗證樹改動）。
- pages 11 項、appShow 3 項、語言 words 兩檔 133 項測試全過。
- 最終 zip 解開逐檔核對一致。未寫入 GitHub。

## 實機必驗

- 駕駛室主畫面四個一行（Scania Smart Dash 寬區亦然），七個應用 4+3 一頁看完。
- companion 自訂外觀逐一關閉音樂／Spotify／YouTube／YouTube Music：清單即時排序（啟用在上、停用在下、停用名淡化），主畫面即時補位；重新打開回到上面；重開 companion 保存。
- 正式版雙擊 `Build-YestPlay.bat` 建置確認。

建議 commit：`Home: four apps per row; sort app show toggles enabled first`
