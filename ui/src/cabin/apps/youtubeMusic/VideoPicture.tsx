// 全屏播放中「影片」一側的畫面位置。
// 真正的影片由主機放在頁面之下播放，本元件只負責量度自己在
// CarPlay 區域中的位置：把座標交給外殼在該處切開透視孔（連圓角），
// 同時通知主機把影片移到同一位置。位置可能變動時重新量度；
// 元件離開、畫面交回貨車、或有面板／選單蓋在上面時收起影片。
// 不在主機內（一般瀏覽器預覽）時只顯示封面圖作替身。
import { useEffect, useRef } from 'react'
import { isInHost } from '../../../shared/host'
import { useCabin } from '../../state/store'
import { followArea } from '../youtube/youtube'
import { youtubeMusic, useYouTubeMusic } from './youtubeMusic'

/** 全屏升起動畫期間的補量時刻（毫秒）：變換位置不會觸發尺寸變化通知。 */
const SETTLE_MS = [120, 380, 700]

export function VideoPicture({ cover }: { cover: string | undefined }) {
  const frame = useRef<HTMLSpanElement>(null)
  const handedOver = useCabin((state) => state.truckScreen)
  // 面板或選單開啟時影片會從透視孔透出來蓋住內容，須先收起，封面頂上。
  const covered = useYouTubeMusic((state) => state.panel !== null || state.menu !== null)

  useEffect(() => {
    const element = frame.current
    if (!element || handedOver || covered || !isInHost()) return

    // 量度目前位置並同步透視孔與主機影片；量不到（未排版）就跳過。
    const place = () => {
      const area = document.querySelector('.carplay')?.getBoundingClientRect()
      const box = element.getBoundingClientRect()
      if (!area || box.width === 0) return
      // 內容經縮放顯示，圓角要換算回螢幕像素，透視孔邊緣才貼合。
      const zoom = box.width / element.offsetWidth
      const radius = parseFloat(getComputedStyle(element).borderTopLeftRadius) * zoom
      useYouTubeMusic.setState({
        hole: {
          x: box.left - area.left,
          y: box.top - area.top,
          width: box.width,
          height: box.height,
          radius,
        },
      })
      // 主機以裝置像素定位，故座標乘上 devicePixelRatio。
      const scale = window.devicePixelRatio
      youtubeMusic({
        action: 'show',
        x: Math.round(box.left * scale),
        y: Math.round(box.top * scale),
        width: Math.round(box.width * scale),
        height: Math.round(box.height * scale),
      })
    }

    // 跟隨區域變動（視窗尺寸等）即時重放，並在升起動畫沉降時補量幾次。
    const stopFollowing = followArea(place, element)
    const settling = SETTLE_MS.map((ms) => setTimeout(place, ms))
    return () => {
      stopFollowing()
      settling.forEach(clearTimeout)
      useYouTubeMusic.setState({ hole: null })
      youtubeMusic({ action: 'hide' })
    }
  }, [handedOver, covered])

  return (
    <span ref={frame} className="ytm-video">
      {cover && <img src={cover} alt="" draggable={false} />}
    </span>
  )
}
