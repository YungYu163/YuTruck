# YuTruck 優卡

ETS2 駕駛室中控車機：地圖導航、冷藏控制、音樂與設定，一頁看完。
An in-cab computer for Euro Truck Simulator 2: map navigation, reefer
control, music and settings on one screen.

## 更正與致謝 / Correction and credit

YuTruck 是 WestPlay 的修改版，基於 WestPlay 的程式碼開發。WestPlay 由
enes-less 所建立，若沒有這份作品，便不會有 YuTruck。我本應從一開始就
清楚標明出處，對於先前的疏漏，我深感抱歉。

YuTruck is a modified version of WestPlay, based on WestPlay's code.
WestPlay was created by enes-less, and YuTruck would not exist without
that work. I should have credited it clearly from the start, and I am
sorry for the omission.

WestPlay: https://github.com/enes-less/WestPlay

YuTruck 未使用 WestPlay 3.0 或之後版本（閉源）的任何程式碼、素材或
文字；基準為 WestPlay 2.4.1（GPL-3.0-or-later）。
No code, assets, or text from WestPlay 3.0 or later (closed source)
have been used; the base is WestPlay 2.4.1 (GPL-3.0-or-later).

修改聲明見 NOTICE；授權全文見 LICENSE。
See NOTICE for copyright and modification notices, and LICENSE for the
full licence text.


v2.6.1 標籤（tag）保留當時分發時的原始檔案，其中 LICENSE 為舊專有文本；
該版本同樣以 GPL-3.0 授權，舊 LICENSE 文本不適用。現行授權全文見本倉庫
根目錄 LICENSE，版權與修改聲明見 NOTICE。
The v2.6.1 tag preserves the files exactly as distributed at the time,
including its old proprietary LICENSE text. Version 2.6.1 is also licensed
under GPL-3.0; that old LICENSE text does not apply. See LICENSE in the
repository root for the current licence text and NOTICE for copyright and
modification notices.

## 功能概覽 / Features

1. 地圖導航：自家地圖解析與圖磚管線、藍線路線引導、車道引導、
   沿途紅綠燈（只顯示前方路線燈與距離）、測速相機提醒、沿路線
   快速停靠（油站／休息／維修／車庫）。
2. 冷藏控制：原生放入駕駛室中控，親手按電源、預冷、逐格調溫，
   六種貨物預設與手動選貨預冷。
3. 音樂：音樂、Spotify、YouTube、YouTube Music，顯示開關自由選擇。
4. 輸入法：自家拼音詞庫，候選橫條編號選字，英文可切換。
5. 語言：43 種遊戲語言，繁體／簡體中文完整支援。
6. 設定：陪伴程式（companion）傻瓜式設定，玩家設定與地圖進度保留。

1. Map navigation: own map parsing and tile pipeline, blue route
   guidance, lane guidance, traffic lights along the route (forward
   light and distance only), speed-camera reminders, and quick stops
   along the route (fuel / rest / repair / garage).
2. Reefer control: native in the cab, manual power, pre-cool and
   step-by-step temperature control, six cargo presets and manual
   cargo selection for pre-cooling.
3. Music: Music, Spotify, YouTube and YouTube Music with display
   toggles.
4. Input method: own pinyin dictionary with numbered candidates and
   English switching.
5. Languages: 43 game languages with full Traditional and Simplified
   Chinese support.
6. Settings: a companion app with simple setup; player settings and
   map progress are preserved across upgrades.

## 建置說明 / Building

### 前提 / Prerequisites

1. Windows 10/11（x64）。
2. Rust stable 工具鏈（含 cargo）。
3. Node.js LTS 與 npm。
4. Tauri 2 前置需求（WebView2 Runtime、MSVC Build Tools），
   見 https://v2.tauri.app/start/prerequisites/ 。
5. Euro Truck Simulator 2 本體（運行與地圖準備需要，建置本身不需要）。

1. Windows 10/11 (x64).
2. Rust stable toolchain (with cargo).
3. Node.js LTS and npm.
4. Tauri 2 prerequisites (WebView2 Runtime, MSVC Build Tools), see
   https://v2.tauri.app/start/prerequisites/ .
5. Euro Truck Simulator 2 (needed to run and to prepare maps, not to
   build).

### 步驟 / Steps

1. 取得原始碼：`git clone` 本倉庫。
2. 安裝前端依賴：在倉庫根目錄執行 `npm install`，再在 `ui/`
   目錄執行 `npm install`（以 package.json 所在位置為準）。
3. 開發模式：在根目錄雙擊開發啟動腳本，或按 PACKAGING.md 的
   開發指令啟動 companion 與車機介面。
4. 正式建置：在根目錄雙擊 `Build-YuTruck.bat`，等待建置完成，
   應零錯誤結束。
5. 產出：安裝包 `YuTruck-<版本>-setup.exe`（版本號由
   `app/tauri.conf.json` 決定），以及遊戲插件 DLL 與 companion
   程式，位置見 PACKAGING.md。
6. 安裝與首次設定：運行安裝包，開啟 companion 完成設定與地圖
   準備，進遊戲後車機自動接上。

1. Get the source: `git clone` this repository.
2. Install front-end dependencies: run `npm install` at the
   repository root and in `ui/` (wherever package.json files live).
3. Development: use the development launch script at the root, or the
   development commands in PACKAGING.md.
4. Release build: double-click `Build-YuTruck.bat` at the root and
   wait for it to finish with zero errors.
5. Output: the installer `YuTruck-<version>-setup.exe` (version from
   `app/tauri.conf.json`), plus the game plugin DLL and companion
   program; see PACKAGING.md for locations.
6. Install and first setup: run the installer, open the companion to
   finish setup and map preparation, then start the game; the cab
   computer connects automatically.

### 建置資產缺口 / Build asset notes

以下項目被 .gitignore 排除、不在本倉庫內，建置或運行時需自行準備，
不影響程式碼完整性：

1. 品牌標誌原始檔（logo）：倉庫只含程式引用的圖標；品牌原始檔
   由 Yu 保管，衍生版本請使用自家標誌（見 NOTICE 商標段）。
2. placeholder 圖標／桌布：可用自家圖片替代，路徑見 ui 公開資產
   目錄說明。
3. SCS 官方 extractor 工具：地圖準備若需要，請自 SCS 官方渠道
   取得，本倉庫不分發。
4. dev 地圖資料與 reference 參考檔：開發用資料，運行時由遊戲
   本體與 MOD 生成，不需預置。
5. target/、node_modules/、dist/、*.log：建置產物與記錄，
   建置時自動生成。

The following are excluded by .gitignore and are not in this
repository; prepare them yourself when building or running. They do
not affect the completeness of the source code:

1. Brand logo source files: the repository contains only the icons
   the program references; brand sources are kept by Yu, and forks
   should use their own logo (see the trademark note in NOTICE).
2. Placeholder icons / wallpapers: substitute your own images; see
   the ui public assets directory.
3. SCS official extractor tools: obtain them from SCS through
   official channels if map preparation needs them; not distributed
   here.
4. Dev map data and reference files: development data; at runtime
   they are generated from the game and mods.
5. target/, node_modules/, dist/, *.log: build outputs and logs,
   generated during the build.

## 授權 / Licence

YuTruck 整體以 GNU 通用公共授權第 3 版（GPL-3.0）分發。您可以
自由使用、研究、修改與再分發，但再分發時必須以相同授權公開
完整原始碼、保留版權與授權聲明，並標明修改。全文見 LICENSE，
版權與修改聲明見 NOTICE，第三方組件授權見
THIRD_PARTY_LICENSES.md 與 THIRD_PARTY_NOTICES.md。

YuTruck as a whole is distributed under the GNU General Public
License, version 3 (GPL-3.0). You may use, study, modify and
redistribute it, provided redistributions publish the complete
source under the same licence, keep copyright and licence notices,
and mark modifications. See LICENSE for the full text, NOTICE for
copyright and modification notices, and THIRD_PARTY_LICENSES.md /
THIRD_PARTY_NOTICES.md for third-party components.

車機本身免費。YuTruck is free.

## 支援地區 / Supported regions

支援與維護以香港、澳門、台灣及海外華語玩家為主；簡體中文保留
方便港澳及海外華語玩家。中國內地用戶不獲得支援。

Support and maintenance focus on players in Hong Kong, Macau,
Taiwan and overseas Chinese-speaking communities; Simplified Chinese
is kept for Hong Kong, Macau and overseas Chinese-speaking players.
Users in mainland China do not receive support.

## 社群 / Community

優途 Yutopia Discord：https://discord.gg/6ufFBbSWQa

歡迎回報問題與建議；更正聲明永久保留於社群置頂。
Bug reports and suggestions are welcome; the correction notice is
kept permanently pinned in the community.
