# YestPlay 地圖解析管線第 0＋1 關

基準：`ede4e57`（地圖資料小檔存檔後）。一個累積包，開發「YestPlay - 複製」
與正式「YestPlay」兩份資料夾各疊一次，`crates`、`tools` 對齊根目錄覆蓋。
不改開啟邏輯、不改地圖 UI 與白箭頭定案樣式。

## 內容

### 第 0 關：黃金比對工具（新增，不進安裝包）

- `crates/mapdata/examples/golden_map.rs`：單檔自家工具，只用 mapdata 公開 API。
  把已建地圖存成黃金檔（全量檔案串流 SHA-256、manifest 正規化、
  places 集合／順序雜湊、路網節點／邊正規化雜湊、城市路線抽樣），
  之後 `compare` 逐項比對。`tiles-<時間>` 名稱正規化，`source` 只存雜湊。
- `tools/golden-map.bat`：包裝指令。
- 用法（在專案根目錄）：
  - `tools\golden-map.bat selftest`
  - 建圖前後各一次：`tools\golden-map.bat snapshot <已建地圖資料夾> golden.json --label promods`
  - 換實現重建後：`tools\golden-map.bat compare <已建地圖資料夾> golden.json`
  - 退出碼 0 相同、2 有差異、3 來源不一致（無效比對）、1 錯誤。
- 建議流程：先用現行版本建原版＋ProMods 兩圖各存黃金，再以另一效能模式
  重建驗證確定性；之後每關換完重建比對，差異出現停在該關評估，
  不順手更新黃金（更新須 Yu 明確批准並記錄原因）。

### 第 1 關：易層獨立重寫（7 檔，基準 1,035 行）

`crates/mapdata/src/` 下 token、reader、texture、pmd、sii、locale、phases：
結構重組、註解繁體中文自家撰寫，非逐行翻譯；公開 API、行為、錯誤語意、
溢位形狀、PNG 壓縮設定、環境變數名全部保留。既有測試全保留，
另補差分測試（token 窮舉往返、reader 邊界、texture pitch／DDS、
pmd 合成樣本、sii family 順序、locale 三態）。

誠實範圍：`files.rs`（開啟邏輯／覆寫歸責，引用最廣）與 `data.rs`
（勾住語意層 sector 型別）屬邊界檔，本關不碰，留待第 2／3 關相鄰處理；
開工單「約 1,500 行」含這兩檔，本包實收 1,035 行，含量估計約降 0.5 點。

## 實機驗證（Yu 只驗一次）

1. 疊包後重新啟動開發版，開地圖確認跟隨、搜尋、標籤如常。
2. `cargo test -p westplay-mapdata`（易層測試含新增差分測試）。
3. `tools\golden-map.bat selftest`，並對現有已建地圖跑一次 snapshot＋compare
   自比（應完全相同）。
4. 正式版雙擊 `Build-YestPlay.bat` 建置（本機無 Rust 工具鏈，未編譯驗證，
   逐行自審，正式建置為準）。

建議 commit：`Mapdata stage 0+1: golden comparison tool, rewrite easy format layer`
