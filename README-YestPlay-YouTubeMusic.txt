YestPlay YouTube Music 重寫包（黑屏修正累積版）
基準：d36907f（YouTube 存檔後）
內容：ui/src/cabin/apps/youtubeMusic/ 全目錄 12 檔獨立重寫
（YouTubeMusicApp、pages、NowPlaying、parts、VideoPicture、glyphs、
youtubeMusic 狀態層、pauseWithGame、coverColor 及測試、preview、youtubeMusic.css）

疊法：開發版「YestPlay - 複製」與正式版「YestPlay」兩份都要疊，
解壓後 ui 對齊根目錄覆蓋，只疊一次，重新啟動開發版。

行為保留：首頁／探索／資料庫／搜尋、情緒標籤、搜尋建議與歷史、
專輯／播放清單／藝人頁、播放／暫停／上下首／進度／音量／隨機／重複／電台／佇列、
喜歡／儲存、歌詞／佇列／相關面板、歌曲／影片切換、迷你播放器、登入登出、
跟隨遊戲暫停。深青 petrol 統一，大字大按鈕，43 語言零新鍵，不改開啟邏輯。

黑屏修正：新樣式曾把面板改成 position:relative，覆蓋外殼 .app-panel
的 absolute 四邊定位，面板高度塌陷、內容層壓成零高，只剩頂欄與分頁、
其餘全黑。已移除該行，面板回復外殼定位、內容填滿。與沒用過
YouTube Music／未登入無關。

實機必驗：首頁內容填滿畫面、分頁回到底部、首頁卡片與情緒標籤、搜尋建議、點歌播放與迷你播放器、
全屏正在播放（進度／音量／歌詞／佇列）、歌曲影片切換、淺色外觀；
正式版雙擊 Build-YestPlay.bat 建置。
建議 commit：Cabin apps: rewrite YouTube Music app in deep petrol style
