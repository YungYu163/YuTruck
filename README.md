YestPlay by YUX2004
YestPlay 是 Euro Truck Simulator 2 的駕駛室中控系統，把 ZastyReefer 冷藏控制原生放入駕駛室螢幕，並提供地圖導航、音樂、訊息、天氣等應用，大字大按鈕，駕駛途中一眼看清。
功能
原生冷藏控制：溫度、設定、環境、貨物狀態，電源、模式、除霜、預冷直接在中控操作
冷鏈預冷玩法：手動選貨、逐格調溫到目標
地圖與導航：分層載入原版與 ProMods，效能分檔
伴隨程式：設定、地圖準備、效能模式
建置
需要 Rust、Node.js。雙擊 Build-YestPlay.bat 建置 Windows 安裝程式，輸出在 dist/。
開發版：
cargo build --release -p westplay-plugin
cargo build --release -p westplay-maps
cd app
..\ui\node_modules\.bin\tauri.cmd dev
授權與聲明
YestPlay 是基於 WestPlay 2.4.1（GPL-3.0-or-later）衍生的非官方分支，與 WestPlay 作者及 SCS Software 無關。原始碼依 GPL-3.0-or-later 授權，見 LICENSE；第三方授權見 THIRD_PARTY_LICENSES.md 與 THIRD_PARTY_NOTICES.md。
目前只作自用及朋友私下測試，未公開發佈。