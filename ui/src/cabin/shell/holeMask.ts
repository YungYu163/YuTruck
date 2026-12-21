import type { Hole } from '../apps/youtube/youtube'

/** A rounded rectangle as an image, for a CSS mask (its top corners rounded by `top` where that's given). */
function shapeOf({ width, height, radius, top = radius }: Hole): string {
  const [w, h] = [width, height]
  const [t, b] = [Math.min(top, w / 2, h / 2), Math.min(radius, w / 2, h / 2)]
  const path = `M${t} 0H${w - t}A${t} ${t} 0 0 1 ${w} ${t}V${h - b}A${b} ${b} 0 0 1 ${w - b} ${h}H${b}A${b} ${b} 0 0 1 0 ${h - b}V${t}A${t} ${t} 0 0 1 ${t} 0Z`
  const shape = `<svg xmlns='http://www.w3.org/2000/svg' width='${w}' height='${h}'><path d='${path}'/></svg>`
  return `url("data:image/svg+xml,${encodeURIComponent(shape)}")`
}

/**
 * A mask showing everything but `hole`, through which a video under the page shows (YouTube's and
 * YouTube Music's, Shell.tsx).
 */
export function holeMask(hole: Hole): Record<string, string> {
  const layers = [
    { image: 'linear-gradient(#000 0 0)', at: null, op: 'exclude' },
    { image: shapeOf(hole), at: hole, op: 'add' },
  ]
  return {
    maskImage: layers.map((layer) => layer.image).join(', '),
    maskPosition: layers.map((layer) => (layer.at ? `${layer.at.x}px ${layer.at.y}px` : '0 0')).join(', '),
    maskSize: layers.map((layer) => (layer.at ? `${layer.at.width}px ${layer.at.height}px` : '100% 100%')).join(', '),
    maskRepeat: layers.map(() => 'no-repeat').join(', '),
    maskComposite: layers.map((layer) => layer.op).join(', '),
  }
}
