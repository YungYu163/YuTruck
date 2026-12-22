/// <reference types="vitest/config" />
import { createReadStream, existsSync, readFileSync, readdirSync, statSync } from 'node:fs'
import { extname, join, resolve, sep } from 'node:path'
import react from '@vitejs/plugin-react'
import { type Plugin, defineConfig } from 'vite'

/**
 * 只供開發用的資料夾（永不隨正式版出貨）：開發期間借用的圖示與桌布佔位素材，
 * 以及由開發者自己遊戲匯出的地圖數據（玩家的地圖來自玩家自己的遊戲）。
 */
const PLACEHOLDER_FOLDERS = [
  'public/placeholder-icons',
  'public/placeholder-icons-dark',
  'public/placeholder-wallpapers',
  'public/dev-map',
]

/**
 * 正式建置（WESTPLAY_RELEASE=1，`tauri build` 時設定）不可夾帶開發佔位素材
 * （見 src/shared/icons.ts 與駕駛室桌布登記表）。Vite 會把 public/ 整份複製進
 * 建置產物，故上述資料夾必須先清空或移除，正式版才可建置。
 */
function noPlaceholders(): Plugin {
  return {
    name: 'westplay-no-placeholders',
    apply: 'build',
    buildStart() {
      if (process.env.WESTPLAY_RELEASE !== '1') return
      for (const relative of PLACEHOLDER_FOLDERS) {
        const folder = resolve(import.meta.dirname, relative)
        if (existsSync(folder) && readdirSync(folder).length > 0) {
          this.error(
            `Release build blocked: ${relative} still contains placeholders. Replace them with YestPlay's own assets first.`,
          )
        }
      }
    },
  }
}

/**
 * 開發用地圖（public/dev-map，見 src/cabin/maps/mapData.ts），直接由磁碟供應：Vite 不監看它
 * （見 `server.watch`），啟動後才匯出的地圖它不會知道。匯出時缺掉的磚塊代表該處無內容
 * （外海，畫成地圖底色），故回空內容，而不是 Vite 對未知地址的預設頁面。
 */
function devMap(): Plugin {
  const ROOT = resolve(import.meta.dirname, 'public/dev-map')
  // 效能修正：`npx tauri dev` 時，伴隨預覽／駕駛室頁在一般瀏覽器會向 Vite 索取
  // /dev-map/map.json，但準備好的地圖在應用程式的本機數據資料夾
  // （maps/<folder>/map.json），索取不到便 404、駕駛室畫面變白。故退回該處
  // 最新一份準備好的地圖（可用 YESTPLAY_MAPS_DIR 指定）。只在開發供應時生效，
  // 正式建置永不包含此邏輯。
  const preparedRoot = (): string | null => {
    const candidates: string[] = []
    if (process.env.YESTPLAY_MAPS_DIR) candidates.push(process.env.YESTPLAY_MAPS_DIR)
    const local = process.env.LOCALAPPDATA
    if (local) {
      try {
        for (const app of readdirSync(local)) candidates.push(join(local, app, 'maps'))
      } catch { /* 沒有本機應用數據：只用 dev-map */ }
    }
    let best: { dir: string; at: number } | null = null
    for (const maps of candidates) {
      try {
        for (const folder of readdirSync(maps)) {
          const dir = join(maps, folder)
          const manifest = join(dir, 'map.json')
          if (existsSync(manifest)) {
            const at = statSync(manifest).mtimeMs
            if (!best || at > best.at) best = { dir, at }
          }
        }
      } catch { /* 不是地圖資料夾 */ }
    }
    return best?.dir ?? null
  }
  const TILE = /\/tiles(?:-\d+)?\/\d+\/\d+\/\d+\.pbf$/
  const TYPES: Record<string, string> = {
    '.pbf': 'application/x-protobuf',
    '.json': 'application/json',
    '.png': 'image/png',
  }
  return {
    name: 'westplay-dev-map',
    apply: 'serve',
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        const path = decodeURIComponent(request.url?.split('?')[0] ?? '')
        if (!path.startsWith('/dev-map/')) return next()
        const file = resolve(ROOT, `.${path.slice('/dev-map'.length)}`)
        const type = TYPES[extname(file)]
        if (!file.startsWith(ROOT + sep) || !type) return next()
        let served = file
        if (!existsSync(served)) {
          const prepared = preparedRoot()
          const fallback = prepared ? resolve(prepared, `.${path.slice('/dev-map'.length)}`) : null
          if (fallback && fallback.startsWith(prepared + sep) && existsSync(fallback)) served = fallback
          else {
            response.statusCode = TILE.test(path) ? 204 : 404
            response.end()
            return
          }
        }
        response.setHeader('Content-Type', type)
        // 新匯出是新資料夾，但指名它的清單檔是原地重寫的，故不可快取。
        response.setHeader('Cache-Control', 'no-cache')
        createReadStream(served).pipe(response)
      })
    },
  }
}

// 兩個頁面：伴隨視窗（index.html，由 Tauri 顯示）與駕駛室螢幕
// （cabin.html，由 YestPlay 主機離屏渲染，再串流到貨車的 GPS 螢幕）。
/** YestPlay 版本號：取工作區的（Cargo.toml），供應用程式外的預覽頁使用。 */
const VERSION = /^version = "([^"]+)"/m.exec(readFileSync(resolve(import.meta.dirname, '../Cargo.toml'), 'utf8'))?.[1]

export default defineConfig({
  define: { __WESTPLAY_VERSION__: JSON.stringify(VERSION ?? '') },
  plugins: [react(), noPlaceholders(), devMap()],
  clearScreen: false,
  test: {
    include: ['src/**/*.test.ts'],
    environment: 'node',
  },
  server: {
    port: 5173,
    strictPort: true,
    // 開發地圖的磚塊有數以萬計的檔案（每保留一份匯出便再多一批）：監看它們只會拖慢
    // 伺服器啟動；供應時照樣直接讀磁碟。
    watch: { ignored: ['**/public/dev-map/**'] },
  },
  build: {
    target: 'es2023',
    rollupOptions: {
      input: {
        companion: resolve(import.meta.dirname, 'index.html'),
        cabin: resolve(import.meta.dirname, 'cabin.html'),
      },
    },
  },
})
