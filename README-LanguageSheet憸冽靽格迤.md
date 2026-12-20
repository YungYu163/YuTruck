# LanguageSheet 風格修正

基準 f265854 加 yestplay-companion-langsheet.zip 之上覆蓋，開發版與正式版兩份都要疊。
解壓後 `ui` 對齊根目錄。

只改 `ui/src/companion/pages/LanguageSheet.css` 一檔：
- 外殼由中性深灰改為 companion 深 petrol 漸層＋冰青邊框，與左欄一致
- 卡片改冰青邊框深青底，圓角與頁面卡片一致（大圓角＋右下小角）
- 選中狀態與左欄 cp-lit 一致：冰青漸層＋琥珀左條，勾改琥珀色
- 目前語言提示改琥珀卡，與左欄黃色版本卡同一語言
- 徽章與完成按鈕改深青漸層，不再淺藍白
- 搜尋、置頂、Esc、選中勾功能不變；未改其他頁、開啟邏輯

驗證：TypeScript tsc -b 含全部 test 檔零錯誤（重建驗證樹）。
建議 commit：Companion: align LanguageSheet style with petrol theme
