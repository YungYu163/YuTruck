import { useEffect, useRef, useState } from 'react'
import { useWallpapers } from '../state/looks'
import { allWallpaperSources, prepareWallpaper } from '../wallpapers'

/** 須與 shell.css 的 --motion-duration 一致：舊桌布在新桌布之下保留多久。 */
const TRANSITION_MS = 650

interface WallpaperLayer {
  src: string
  key: number
}

/**
 * 一切畫面背後的桌布。換圖時交叉淡化：新圖層在舊圖層之上淡入，淡化完成後移除舊
 * 圖層。每張桌布都預先備妥為畫面大小的點陣圖，令淡化永不卡頓。
 */
export function Wallpaper({ src }: { src: string }) {
  const [layers, setLayers] = useState<WallpaperLayer[]>([{ src, key: 0 }])
  const prepared = usePreparedWallpapers()

  // 新圖開始交叉淡化。在渲染期間調整狀態（而非在 effect 內）是 React 處理「狀態
  // 跟隨 prop」的模式：新圖層在帶著新圖的首次渲染便已存在。
  const top = layers[layers.length - 1]
  if (top.src !== src) {
    setLayers([top, { src, key: top.key + 1 }])
  }

  useEffect(() => {
    if (layers.length < 2) return
    const timer = setTimeout(() => setLayers((current) => current.slice(-1)), TRANSITION_MS)
    return () => clearTimeout(timer)
  }, [layers])

  return (
    <div className="wallpaper-stack">
      {layers.map((layer) => (
        <img key={layer.key} className="wallpaper" src={prepared[layer.src] ?? layer.src} alt="" />
      ))}
    </div>
  )
}

/**
 * 每張桌布圖片備妥的畫面大小點陣圖，以來源為鍵；備妥後逐一填入（每張只備一次，
 * 玩家自訂的桌布加入時亦然）。
 */
function usePreparedWallpapers(): Record<string, string> {
  const wallpapers = useWallpapers()
  const [prepared, setPrepared] = useState<Record<string, string>>({})
  const started = useRef(new Set<string>())
  const urls = useRef<string[]>([])
  const alive = useRef(true)
  const sources = allWallpaperSources(wallpapers)
  const key = sources.join('\n')

  useEffect(() => {
    const prepareOne = (source: string) => {
      prepareWallpaper(source, window.innerWidth, window.innerHeight)
        .then((url) => {
          urls.current.push(url)
          if (alive.current) setPrepared((current) => ({ ...current, [source]: url }))
        })
        .catch((error: unknown) => console.warn(`cannot prepare wallpaper ${source}`, error))
    }
    for (const source of sources) {
      if (started.current.has(source)) continue
      started.current.add(source)
      prepareOne(source)
    }
    // 以來源本身為鍵：每張只備一次，不受先前備過甚麼影響。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key])
  useEffect(() => {
    alive.current = true
    const made = urls.current
    return () => {
      alive.current = false
      made.forEach((url) => URL.revokeObjectURL(url))
    }
  }, [])
  return prepared
}
