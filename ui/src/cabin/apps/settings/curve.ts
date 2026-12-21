/**
 * 穿過一列由左至右的點畫平滑曲線，輸出 SVG 路徑字串。
 *
 * 用單調三次插值（Steffen 法）揀每點的切線斜率：曲線必過每一點，
 * 而且在每段之內只朝該段的方向走，不會衝過兩端的高低——
 * 等化器圖表兩端水平時，曲線貼平走，不會隆起越界。
 */
export function smoothThrough(points: [number, number][]): string {
  if (points.length === 0) return ''
  const [firstX, firstY] = points[0]
  if (points.length === 1) return `M${firstX},${firstY}`

  // 每段的寬度與割線斜率。
  const widths: number[] = []
  const secants: number[] = []
  for (let i = 0; i < points.length - 1; i++) {
    const width = points[i + 1][0] - points[i][0]
    widths.push(width)
    secants.push((points[i + 1][1] - points[i][1]) / width)
  }

  // 每點的切線斜率。兩端跟隨相鄰一段；中間點取左右割線的加權平均，
  // 再封頂至較小割線的兩倍——左右方向相反或有一邊水平時，切線直接歸零。
  // 這個封頂正是單調性的保證：每段兩端切線都不超過該段斜率的兩倍。
  const tangents = points.map((_, i) => {
    if (i === 0) return secants[0]
    if (i === points.length - 1) return secants[secants.length - 1]
    const before = secants[i - 1]
    const after = secants[i]
    if (before === 0 || after === 0 || Math.sign(before) !== Math.sign(after)) return 0
    const weighted = (before * widths[i] + after * widths[i - 1]) / (widths[i - 1] + widths[i])
    const cap = 2 * Math.min(Math.abs(before), Math.abs(after), Math.abs(weighted) / 2)
    return Math.sign(before) * cap
  })

  // 逐段以三次貝茲曲線連接：控制點沿切線方向放在段寬的三分之一處，
  // 端點原樣寫入，確保路徑準確穿過每一點。
  let path = `M${firstX},${firstY}`
  for (let i = 0; i < points.length - 1; i++) {
    const [x1, y1] = points[i]
    const [x2, y2] = points[i + 1]
    const step = widths[i] / 3
    const c1x = x1 + step
    const c1y = y1 + tangents[i] * step
    const c2x = x2 - step
    const c2y = y2 - tangents[i + 1] * step
    path += ` C${c1x},${c1y} ${c2x},${c2y} ${x2},${y2}`
  }
  return path
}
