YestPlay YouTube 重寫包
基準：f1b8552（設定＋地圖存檔版）
內容：ui/src/cabin/apps/youtube/ 共 17 檔獨立重寫
（YouTubeApp、Player、VideoHole、VideoWidget、glyphs、youtube 狀態層、
account/follow/time/withGame/pauseWithGame/preview、youtube.css 及 4 個測試檔）。

疊法：開發版「YestPlay - 複製」與正式版「YestPlay」各疊一次，
ui 對齊根目錄覆蓋，重新啟動開發版。不論之前疊過哪些中間包，
本包自帶全部 YouTube 檔案，不漏檔。

行為保留：首頁/訂閱/搜尋建議/頻道/播放清單/繼續觀看/最近搜尋、
登入登出、影片 hole、全螢幕播放、進度/音量/字幕/畫質/倍速、
上下片、雙擊跳轉、儀表板小工具、跟隨遊戲暫停。
43 語言零新鍵（語言鍵與基準逐鍵相同），不改開啟邏輯。

實機必驗：首頁卡片與分類籤大字大按鈕、搜尋打字建議、
點片全螢幕播放與控制列、字幕/畫質選單、上下片、
返回首頁正在播放條、儀表板小工具、淺色外觀。
正式版雙擊 Build-YestPlay.bat 建置，通過後上傳。

建議 commit：Cabin apps: rewrite YouTube app in deep petrol style
