import { type ReactNode, useEffect, useRef } from 'react'
import { createPortal } from 'react-dom'
import { whenTransitionEnds } from '../../state/launch'
import { useCabin } from '../../state/store'
import { command, followArea, useYouTube } from './youtube'

// 畫面由貨車螢幕交還回來時，CarPlay 區域彈回原尺寸所需的上限時間（毫秒）。
const RETURN_SETTLE_MS = 900
// 應用程式視窗由圖示放大進場屬於 transform 變化，尺寸監聽察覺不到，
// 因此在進場後幾個時間點主動重新量度位置。
const SETTLE_RECHECKS_MS = [120, 350, 700]

/**
 * 在全螢幕播放器以外顯示正在播放的影片（例如 YouTube 的「正在播放」與儀表板小工具）。
 *
 * 影片畫面本身不在網頁內，而是由主機放在頁面下方；這裡負責量度佔位元素的位置，
 * 一方面通知主機把畫面放到對應座標，另一方面把座標寫入 store，
 * 讓外殼在 CarPlay 區域上開出同形狀（連圓角）的洞，畫面便能透出來。
 * `crop` 為真時畫面填滿佔位並裁切多餘部分，否則完整顯示並留黑邊。
 *
 * 畫面不在頁面內，無法跟隨頁面滑動或淡入淡出：所在畫面進出期間，
 * 以及儀表板欄位為放大地圖而滑走期間，先收起真畫面、由縮圖頂替跟隨移動，
 * 待位置穩定後才把真畫面放回去。在一般瀏覽器（無主機）中只會看到縮圖。
 */
export function VideoHole({ className, crop = false }: { className: string; crop?: boolean }) {
  const thumbnail = useYouTube((store) => store.current?.thumbnail ?? null)
  const handedToTruck = useCabin((state) => state.truckScreen)
  const frameRef = useRef<HTMLSpanElement>(null)
  // 上一次是因交還貨車螢幕而收起：下一次放置時要等 CarPlay 區域長回原尺寸。
  const awaitingReturn = useRef(false)

  useEffect(() => {
    const element = frameRef.current
    if (!element) return
    if (handedToTruck) {
      // 交還貨車螢幕時 CarPlay 區域會縮走，畫面須即時收起（由下方清理負責），
      // 並記下回來時要等區域回復。
      awaitingReturn.current = true
      return
    }

    const slot = element.closest('.screen-slot')
    const board = element.closest('.dashboard')
    const areaElement = document.querySelector('.carplay')

    // 所在畫面正進場或離場中。
    const screenMoving = () =>
      slot !== null && (slot.classList.contains('entering') || slot.classList.contains('leaving'))
    // 儀表板欄位已為放大地圖而讓開。
    const columnAway = () => board?.classList.contains('map-wide') ?? false

    // 量度佔位元素，同步更新開洞位置與主機畫面位置。
    const place = () => {
      const area = document.querySelector('.carplay')?.getBoundingClientRect()
      const box = element.getBoundingClientRect()
      if (!area || box.width === 0) return
      // 圓角要換算成螢幕像素：CarPlay 內容按介面比例縮放，
      // 以實際寬度除以版面寬度得出縮放倍率。
      const zoom = box.width / element.offsetWidth
      const radius = parseFloat(getComputedStyle(element).borderTopLeftRadius) * zoom
      useYouTube.setState({
        hole: { x: box.left - area.left, y: box.top - area.top, width: box.width, height: box.height, radius },
      })
      const scale = window.devicePixelRatio
      command({
        action: 'show',
        x: Math.round(box.left * scale),
        y: Math.round(box.top * scale),
        width: Math.round(box.width * scale),
        height: Math.round(box.height * scale),
        crop,
      })
    }

    let stopFollowing: (() => void) | null = null
    let rechecks: ReturnType<typeof setTimeout>[] = []
    let disposed = false

    const clearRechecks = () => {
      rechecks.forEach(clearTimeout)
      rechecks = []
    }

    // 開始跟隨佔位元素的位置變化；畫面移動中或欄位讓開時先不放置。
    const startFollowing = () => {
      if (disposed || stopFollowing || screenMoving() || columnAway()) return
      stopFollowing = followArea(place, element)
      rechecks = SETTLE_RECHECKS_MS.map((ms) => setTimeout(place, ms))
    }

    // 收起真畫面（縮圖繼續跟隨版面），待欄位回來再重新放置。
    const stopAndHide = () => {
      if (!stopFollowing) return
      stopFollowing()
      stopFollowing = null
      clearRechecks()
      useYouTube.setState({ hole: null })
      command({ action: 'hide' })
    }

    // 畫面進出與儀表板欄位開合都以 class 變化表示，監聽它們決定放置或收起。
    // 進場中的畫面要等停定才放畫面；離場中的畫面永遠不放。
    const slotWatcher = slot ? new MutationObserver(startFollowing) : null
    if (slot) slotWatcher?.observe(slot, { attributes: true, attributeFilter: ['class'] })
    const boardWatcher = board ? new MutationObserver(() => (columnAway() ? stopAndHide() : startFollowing())) : null
    if (board) boardWatcher?.observe(board, { attributes: true, attributeFilter: ['class'] })

    // 由貨車螢幕交還回來：CarPlay 區域以 transform 彈回，沒有尺寸事件可依，
    // 改等它的 transition 結束，最遲也在上限時間後放置。
    let returnTimer: ReturnType<typeof setTimeout> | undefined
    const onAreaGrown = (event: Event) => {
      if (event.target !== areaElement || (event as TransitionEvent).propertyName !== 'transform') return
      areaElement?.removeEventListener('transitionend', onAreaGrown)
      clearTimeout(returnTimer)
      startFollowing()
    }
    if (awaitingReturn.current && areaElement) {
      awaitingReturn.current = false
      areaElement.addEventListener('transitionend', onAreaGrown)
      returnTimer = setTimeout(() => {
        areaElement.removeEventListener('transitionend', onAreaGrown)
        startFollowing()
      }, RETURN_SETTLE_MS)
    } else {
      awaitingReturn.current = false
      // 一般畫面切換（例如全螢幕播放器收回儀表板）期間，
      // 畫面先留在原位、頁面在其上淡入，切換完成後才重新放置。
      whenTransitionEnds(startFollowing)
    }

    return () => {
      disposed = true
      slotWatcher?.disconnect()
      boardWatcher?.disconnect()
      areaElement?.removeEventListener('transitionend', onAreaGrown)
      clearTimeout(returnTimer)
      clearRechecks()
      if (!stopFollowing) return
      stopFollowing()
      useYouTube.setState({ hole: null })
      // 離開此處後收起畫面，下一個顯示位置會自行重新放置。
      command({ action: 'hide' })
    }
  }, [crop, handedToTruck])

  // 縮圖墊在真畫面之下：畫面顯示時連同頁面被開洞裁走，
  // 畫面收起或移動期間則由它頂替。
  return (
    <span ref={frameRef} className={className}>
      {thumbnail && <img src={thumbnail} alt="" />}
    </span>
  )
}

/**
 * 疊在透出來的影片畫面之上的內容。CarPlay 區域內的東西會連同開洞一起被裁走，
 * 因此內容要畫在外殼預留的獨立圖層上，位置、尺寸與圓角跟隨開洞，
 * 內層再按介面縮放比例換算回版面尺寸，讓字體與按鈕維持正常大小。
 */
export function OverVideo({ children }: { children: ReactNode }) {
  const hole = useYouTube((store) => store.hole)
  // 圖層由外殼提供；有開洞時它必然已存在（開洞在圖層之後才放置）。
  const layer = hole ? document.getElementById('video-over') : null
  if (!hole || !layer) return null
  return createPortal(
    <div
      className="over-video"
      style={{ left: hole.x, top: hole.y, width: hole.width, height: hole.height, borderRadius: hole.radius }}
    >
      <div
        className="over-video-content"
        style={{
          width: `calc(${hole.width}px / var(--ui-scale, 1))`,
          height: `calc(${hole.height}px / var(--ui-scale, 1))`,
        }}
      >
        {children}
      </div>
    </div>,
    layer,
  )
}
