import { type ReactNode, useEffect, useState } from 'react'
import { TRACK_CHANGE_MS } from './track'
import './trackChange.css'

/** 疊層中的一層：當時的值，加上只增不減的編號作 key。 */
interface Layer {
  value: string | null
  id: number
}

/**
 * 值一改變，內容便交叉淡入淡出：新的一層淡入，舊的一層同時
 * 淡出，動畫完結後舊層移除。封面與背景共用這套做法，換曲時
 * 便與歌名文字同步過渡。
 *
 * className 負責定位整個疊層，每一層都填滿它。
 */
export function Crossfade(props: { value: string | null; className: string; render(value: string | null): ReactNode }) {
  const { value, className, render } = props
  const [layers, setLayers] = useState<Layer[]>(() => [{ value, id: 0 }])

  // 在渲染期間調整狀態：值變了就立刻疊上新層開始過渡。
  // 最多同時兩層——連續快換時，正在淡出的那層直接被換走，
  // 只留目前顯示的一層作淡出。
  const topmost = layers[layers.length - 1]
  if (topmost.value !== value) {
    setLayers([topmost, { value, id: topmost.id + 1 }])
  }

  // 過渡時間到，只留最新一層。
  useEffect(() => {
    if (layers.length < 2) return
    const timer = setTimeout(() => {
      setLayers((current) => current.slice(current.length - 1))
    }, TRACK_CHANGE_MS)
    return () => clearTimeout(timer)
  }, [layers])

  const fading = layers.length >= 2
  return (
    <div className={className}>
      {layers.map((layer, index) => (
        <div
          key={layer.id}
          className={!fading ? 'crossfade-layer' : index === 0 ? 'crossfade-layer out' : 'crossfade-layer in'}
        >
          {render(layer.value)}
        </div>
      ))}
    </div>
  )
}
