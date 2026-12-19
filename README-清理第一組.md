# YestPlay 第一組低風險刪除包

基準：2.5.0 commit `1083747`。依《資產死碼盤點-2.5.0.md》，Yu 已批准。

## 用法

1. 把 `Delete-YestPlay-Cleanup1.bat` 和 `Delete-YestPlay-Cleanup1.ps1` 放到 YestPlay 倉庫根目錄（有 `app\tauri.conf.json` 的那層）。
2. 雙擊 `.bat`。腳本會先列出 27 個待刪檔案（存在／不存在），按 Y 才刪除；不存在的跳過、不報錯。
3. 刪完跑 `npx tauri dev` 確認能開，再看 GitHub Desktop 改動清單，應約為 27 個檔案被刪除，然後 commit。

## 刪除清單（27 檔）

- 上游標誌（全庫無引用）：`assets/logo.svg`、`assets/logo-flat.svg`、`assets/logo-reference.png`
- 已不顯示的舊平板模型檔：`assets/tablet/Kedi739.pmg`（`Kedi739.pmd` 格式範本保留）
- 未引用圖標尺寸：`app/icons/source.png`、`icon.icns`、`64x64.png`、`Square30/44/71/89/107/142/150/284/310x...Logo.png`、`StoreLogo.png`
- 交付說明：`README-YestPlay-2.5.0.md`
- 根目錄舊開發記錄 9 份：`MAIN_SYSTEM_SPRINT1/2/3.md`、`MAP_SPEED_CHANGES.md`、`REEFER_CHANGES.md`、`STABILITY_CHANGES.md`、`WEBVIEW_STABILITY_CHANGES.md`、`WINDOW_CHROME_CHANGES.md`、`YESTPLAY_CHANGES.md`（Git 歷史仍可找回）

## 保留不刪

- `app/icons/32x32.png`、`128x128.png`、`128x128@2x.png`、`icon.ico`：`tauri.conf.json` 引用中，腳本會先檢查存在才執行
- 需自製取代與高風險保留項目（開機標誌、圖標集、桌布、截圖、平板模型本體、SCS SDK、授權文件、識別名）全部不動
- `app/icons/icon.png` 盤點未列入本組，今次不刪

## 驗證

- 逐檔全庫 grep 核實無程式引用（僅文件提及：平板 README 提及 Kedi739.pmg、舊記錄互相提及）
- 型別檢查：本地 UI 疊加 2.5.0 最終包後 `tsc -p tsconfig.app.json` 與 `tsconfig.node.json` 均零錯誤（驗證副本排除了批次樹測試檔；本組刪除不觸及 UI 程式碼）
- 未在 Windows 實機驗證，刪後請以開發版開機確認為準
