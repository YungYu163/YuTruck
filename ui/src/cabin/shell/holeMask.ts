// 挖洞遮罩：讓頁面下方播放的影片能從指定圓角矩形透出來，
// 其餘位置維持顯示頁面本身（供影片類應用與外殼共用）。

import type { Hole } from '../apps/youtube/youtube'

/** 把半徑夾到不超過寬高一半，避免圓弧互相重疊。 */
function cappedRadius(radius: number, width: number, height: number): number {
  return Math.min(radius, width / 2, height / 2)
}

/** 圓角矩形的 SVG 路徑；上方圓角可與下方不同。 */
function roundedPath(width: number, height: number, topRadius: number, bottomRadius: number): string {
  const t = cappedRadius(topRadius, width, height)
  const b = cappedRadius(bottomRadius, width, height)
  const w = width
  const h = height
  return (
    `M${t} 0H${w - t}A${t} ${t} 0 0 1 ${w} ${t}` +
    `V${h - b}A${b} ${b} 0 0 1 ${w - b} ${h}` +
    `H${b}A${b} ${b} 0 0 1 0 ${h - b}` +
    `V${t}A${t} ${t} 0 0 1 ${t} 0Z`
  )
}

/** 把洞的形狀編成可作 CSS mask-image 的 data URI。 */
function shapeImage({ width, height, radius, top = radius }: Hole): string {
  const path = roundedPath(width, height, top, radius)
  const svg = `<svg xmlns='http://www.w3.org/2000/svg' width='${width}' height='${height}'><path d='${path}'/></svg>`
  return `url("data:image/svg+xml,${encodeURIComponent(svg)}")`
}

interface MaskLayer {
  image: string
  at: Hole | null
  composite: string
}

/** 兩層遮罩：全幅底層以 exclude 挖去洞形，洞形層本身以 add 補回。 */
function maskLayers(hole: Hole): MaskLayer[] {
  return [
    { image: 'linear-gradient(#000 0 0)', at: null, composite: 'exclude' },
    { image: shapeImage(hole), at: hole, composite: 'add' },
  ]
}

/** 產生顯示全部、唯獨挖空 `hole` 的 CSS mask 樣式物件。 */
export function holeMask(hole: Hole): Record<string, string> {
  const layers = maskLayers(hole)
  const join = (pick: (layer: MaskLayer) => string) => layers.map(pick).join(', ')
  return {
    maskImage: join((layer) => layer.image),
    maskPosition: join((layer) => (layer.at ? `${layer.at.x}px ${layer.at.y}px` : '0 0')),
    maskSize: join((layer) => (layer.at ? `${layer.at.width}px ${layer.at.height}px` : '100% 100%')),
    maskRepeat: join(() => 'no-repeat'),
    maskComposite: join((layer) => layer.composite),
  }
}
