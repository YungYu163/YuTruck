# 冷藏 app 修改說明（GPL-3.0-or-later）

基於 WestPlay 2.4.1 GPL 原始碼（LICENSE 保留，衍生作品同為 GPL-3.0-or-later）。
目標：冷藏控制原生入 ETS2 中控螢幕，不經 Safari；基底支援 ETS2/ATS 1.62。

## 新增檔案
- ui/src/cabin/apps/reefer/ReeferApp.tsx — 冷藏 app：每 2 秒讀 http://localhost:25560/status
  （box/setpoint/ambient/cargo/state/alarm），按鈕送 /cmd/reefer_sp_up|sp_down|power|mode|defrost|precool
- ui/src/cabin/apps/reefer/reefer.css — 駕駛室大字體/大按鈕
- ui/public/icons/westplay/reefer.light.svg / reefer.dark.svg — 原創雪花圖標

## 修改檔案
- ui/src/cabin/state/apps.ts — APP_IDS/APPS 加入 reefer（Home 出現）
- ui/src/cabin/apps/AppScreen.tsx — case 'reefer' 渲染 ReeferApp
- ui/src/shared/icons.ts — AppIconRole/FILES 加入 reefer
- ui/src/cabin/state/looks.ts — ROLES 加入 reefer（圖標預載）
- ui/src/cabin/state/strings/*.ts — apps 名稱加入 reefer（zh: 冷藏；其餘 Reefer；
  es_la/fr_ca/pl_si 繼承母語系自動取得）

## 使用
Windows 建置：npm install 後 npm run dev，或 cargo build --release -p westplay-plugin
加 companion 打包（見 README Building from source）。遊戲內 Home 開「冷藏」，
Zasty 插件需在運行（localhost:25560）。未連接時顯示「未連接 Zasty」。

## 未驗證
Linux 未做 MSVC/Rust Windows 建置與實機測試；TypeScript 未跑 tsc（無 node_modules）。
