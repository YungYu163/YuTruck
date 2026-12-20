# LanguageSheet 風格修正第二輪

根因：外殼同時掛 `.cp-sheet` 與 `.cp-lang-sheet`，兩者同為單一 class 優先級（0,1,0），而 companion.css 在 Companion.tsx 中較 LanguageSheet.css 後載入，故 `.cp-sheet` 深灰底 rgb(30 30 33) 勝出；卡片等獨有 class 無衝突，所以只有外殼未生效。

修法（只改 LanguageSheet.css）：
- 外殼改雙 class 選擇器 `.cp-sheet.cp-lang-sheet`（0,2,0），不論載入次序都勝過 `.cp-sheet`
- 子元件一律加 `.cp-lang-sheet` 前綴，提高優先級
- 關閉繼承自 .cp-sheet 的 backdrop-filter，避免灰底透出

覆蓋：基準 f265854 + LanguageSheet 包 + stylefix 包之上，兩份資料夾都要疊，解壓後 ui 對齊根目錄。
驗證：tsc -b 含全部 test 檔零錯誤（重建驗證樹）。
建議 commit：Companion: fix LanguageSheet shell specificity for petrol theme
