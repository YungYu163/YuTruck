import { type CSSProperties, type ReactNode, useEffect, useLayoutEffect, useRef } from 'react'
import { isInHost, postToHost } from '../../shared/host'
import { cursorArea } from './cursorArea'
import { useLook, useLookChanges, useOemStrip, useScreenProfile } from '../state/hooks'
import { usePreparedIcons } from '../state/looks'
import { frameInsets, NO_INSETS, OEM_STRIPS } from '../state/oem'
import { RETURN_BUTTON_SIZE, SIDEBAR_BUTTONS, returnButtonCentre } from '../state/screen'
import { textScale } from '../state/textSize'
import { Player } from '../apps/youtube/Player'
import { holeMask } from './holeMask'
import { useYouTube } from '../apps/youtube/youtube'
import { useYouTubeMusic } from '../apps/youtubeMusic/youtubeMusic'
import { Keyboard } from '../keyboard/Keyboard'
import { useCabin, useLive } from '../state/store'
import { Sidebar } from './Sidebar'
import { startLiquidGlass } from './liquidGlass'
import { useSidebarPeek } from './sidebarPeek'
import { VolumeHud } from './VolumeHud'
import './transitions.css'
import './reduceTransparency.css'
import { Wallpaper } from './Wallpaper'

interface ShellProps {
  /** 目前畫面，置於 CarPlay 區域之內。 */
  children: ReactNode
  /** 蓋在一切之上的全屏內容，包括 OEM 條在內（開機程序）。 */
  overlay?: ReactNode
  /** 開機程序結束後的最初時刻：畫面淡入。 */
  entering?: boolean
}

type ScreenProfile = ReturnType<typeof useScreenProfile>
type FrameInsets = { left: number; bottom: number }

/** 設定檔中的長度（頁面單位）轉為 CSS 長度；沒有設定時交由樣式表決定。 */
function cssLength(value: number | undefined): string | undefined {
  return value === undefined ? undefined : `${value}px`
}

/** 外殼根元素的 CSS 變數：OEM 條預留空間、介面縮放與側欄尺寸。 */
function shellVariables(profile: ScreenProfile, insets: FrameInsets): CSSProperties {
  return {
    '--oem-left': `${insets.left}px`,
    '--oem-bottom': `${insets.bottom}px`,
    '--ui-scale': profile.scale,
    '--sidebar-icon-scale': profile.sidebarIcons ?? 1,
    '--sidebar-button-scale': profile.sidebarButtons ?? SIDEBAR_BUTTONS,
    // 沒有設定：用樣式表自身的數值。
    '--screen-app-gap': cssLength(profile.sidebarGaps?.apps),
    '--screen-home-bottom': cssLength(profile.sidebarGaps?.homeBottom),
    '--screen-button-gap': cssLength(profile.sidebarGaps?.buttons),
  } as CSSProperties
}

/**
 * 把外殼的量度同步到 <html>，並啟動 Liquid Glass。畫面切換的快照掛在 <html> 之下
 * 而非外殼之內，須以相同的 OEM 預留空間裁切至 CarPlay 區域（transitions.css）；
 * 設定檔在 CarPlay 四周的邊距亦然，畫面起點（`--content-left`）在該處由此推算，
 * 沒有設定時用樣式表自身的數值。應用的文字大小（state/textSize.ts）放在 <html>
 * 上，令彈出應用之外的選單與畫面切換快照一併適用。降低透明度
 * （reduceTransparency.css）同樣放在 <html>：每處玻璃表面一律平坦化，包括彈出
 * 應用之外者與畫面切換快照。
 */
function useRootFrameSync(profile: ScreenProfile, insets: FrameInsets) {
  useLayoutEffect(() => {
    const root = document.documentElement.style
    root.setProperty('--oem-left', `${insets.left}px`)
    root.setProperty('--oem-bottom', `${insets.bottom}px`)
  }, [insets.left, insets.bottom])
  useLayoutEffect(() => {
    const root = document.documentElement.style
    if (profile.edge === undefined) root.removeProperty('--edge')
    else root.setProperty('--edge', `${profile.edge}px`)
  }, [profile.edge])
  const textSize = useCabin((state) => state.textSize)
  useLayoutEffect(() => {
    document.documentElement.style.setProperty('--text-scale', String(textScale(textSize)))
  }, [textSize])
  const reduceTransparency = useCabin((state) => state.reduceTransparency)
  useLayoutEffect(() => {
    document.documentElement.classList.toggle('reduce-transparency', reduceTransparency)
  }, [reduceTransparency])
  // Liquid Glass 的透鏡與觸感，隨每處玻璃表面出現而套用（liquidGlass.ts）。
  useEffect(() => startLiquidGlass(), [])
}

/**
 * 把主機游標可見的範圍告知主機（shell/cursorArea.ts）：黑色圓角之下、CarPlay
 * 區域靜止時的範圍（在貨車 OEM 條旁邊；不隨它縮入貨車畫面再放大而變），圓角
 * 半徑按實際排版量度（以 CarPlay 區域自身的單位，即其介面縮放）。範圍有變即
 * 重新告知。回傳須掛到圓角量度元素上的 ref。
 */
function useCursorAreaReport(profile: ScreenProfile, insets: FrameInsets, truckScreen: boolean) {
  const corners = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const element = corners.current
    if (!element) return
    const tell = () => {
      const [width, height] = [window.innerWidth, window.innerHeight]
      // 圓角半徑（shell.css 的 `--screen-radius`）：側欄圓角加邊距，以頁面像素計。
      const sidebar = element.parentElement?.querySelector('.sidebar')
      const edge = parseFloat(getComputedStyle(element).getPropertyValue('--edge'))
      const sidebarRadius = sidebar ? parseFloat(getComputedStyle(sidebar).borderTopLeftRadius) : 0
      const radius = (sidebarRadius + edge) * profile.scale
      // 畫面切換的根快照以相同圓角裁切（transitions.css）：寫在它所掛的 <html>
      // 上，以頁面像素計。
      document.documentElement.style.setProperty('--carplay-corner', `${radius}px`)
      const area = cursorArea(
        { left: insets.left, top: 0, right: width, bottom: height - insets.bottom, radius },
        { width, height },
        truckScreen,
      )
      if (isInHost()) postToHost({ type: 'cursorArea', area })
    }
    tell()
    const resized = new ResizeObserver(tell)
    resized.observe(element)
    return () => resized.disconnect()
  }, [truckScreen, profile.scale, insets.left, insets.bottom])
  return corners
}

/** CarPlay 區域的 class：交還貨車、影片全屏、保留側欄、探出側欄各有標記。 */
function carplayClassName(flags: {
  truckScreen: boolean
  watching: boolean
  holdSidebar: boolean
  peek: boolean
}): string {
  const parts = ['carplay']
  if (flags.truckScreen) parts.push('handed-over')
  if (flags.watching) parts.push('watching')
  if (flags.watching && flags.holdSidebar) parts.push('hold-sidebar')
  if (flags.peek) parts.push('peek-sidebar')
  return parts.join(' ')
}

/** 交還貨車畫面後留下的返回按鈕：按下即把 CarPlay 放大回來。 */
function ReturnButton({ truckScreen, centre }: { truckScreen: boolean; centre: { x: number; y: number } }) {
  return (
    <button
      type="button"
      className={truckScreen ? 'return-button shown' : 'return-button'}
      style={{ left: centre.x - RETURN_BUTTON_SIZE / 2, top: centre.y - RETURN_BUTTON_SIZE / 2 }}
      aria-label="YestPlay"
      aria-hidden={!truckScreen}
      tabIndex={truckScreen ? 0 : -1}
      onClick={() => useCabin.getState().setTruckScreen(false)}
    >
      <img src="/yestplay.svg" alt="" />
    </button>
  )
}

/**
 * 每個畫面所在的框架：CarPlay 區域（桌布、側欄與目前畫面），以及 Glass 樣式下
 * 旁邊預留給貨車自身 OEM 條的空間。CarPlay 區域以外一律透明：遊戲在底下繪製
 * 貨車真正的 OEM 條。
 */
export function Shell({ children, overlay, entering = false }: ShellProps) {
  useLookChanges()
  usePreparedIcons()
  const { appearance, wallpaperSrc } = useLook()
  const profile = useScreenProfile()
  const stripId = useOemStrip()
  const strip = stripId && OEM_STRIPS[stripId]
  const layout = useLive((state) => state.screenLayout)
  const insets = strip ? frameInsets(strip.insets, layout) : NO_INSETS
  const style = shellVariables(profile, insets)
  useRootFrameSync(profile, insets)

  // 交還貨車（側欄貨車按鈕，或 W 快捷鍵）：CarPlay 縮入 YestPlay 按鈕，貨車自身
  // 畫面顯示；按鈕再把它放大回來。
  const truckScreen = useCabin((state) => state.truckScreen)
  const button = returnButtonCentre(profile, insets.left, layout)
  // 影片全屏：CarPlay 區域其餘部分讓開（apps/youtube/youtube.css）。影片以小窗
  // 顯示（YouTube 的 Now playing）：CarPlay 區域在它顯示之處挖開。
  const watching = useYouTube((state) => state.open)
  const holdSidebar = useYouTube((state) => state.holdSidebar)
  // YouTube Music 在 Now Playing 的音樂影片，同樣處理。
  const youtubeHole = useYouTube((state) => state.hole)
  const musicHole = useYouTubeMusic((state) => state.hole)
  const hole = youtubeHole ?? musicHole
  // 影片全屏之上，指向左邊緣可把側欄帶回來（shell/sidebarPeek.ts）。
  const carplay = useRef<HTMLDivElement>(null)
  const peek = useSidebarPeek(watching, carplay)
  useEffect(() => {
    // 帶回來之後，一離開便立即再走，不等 YouTube 開啟時的那段等待。
    if (peek) useYouTube.setState({ holdSidebar: false })
  }, [peek])

  const corners = useCursorAreaReport(profile, insets, truckScreen)

  return (
    <main className={`shell appearance-${appearance}`} style={style}>
      {strip && !isInHost() && <GameStripPreview name={strip.name} />}
      <div
        ref={carplay}
        className={carplayClassName({ truckScreen, watching, holdSidebar, peek })}
        style={{
          transformOrigin: `${button.x - insets.left}px ${button.y}px`,
          ...(hole && !watching && isInHost() ? holeMask(hole) : {}),
        }}
        aria-hidden={truckScreen}
      >
        <Wallpaper src={wallpaperSrc} />
        <div className={entering ? 'carplay-content entering' : 'carplay-content'}>
          <Sidebar />
          {children}
          <Player />
          <Keyboard />
          <VolumeHud />
          <div ref={corners} className="screen-corners" aria-hidden />
        </div>
      </div>
      {/* 在影片透出 CarPlay 區域之處繪於其上的內容（apps/youtube/VideoHole.tsx）。 */}
      <div id="video-over" className={truckScreen ? 'video-over handed-over' : 'video-over'} />
      <ReturnButton truckScreen={truckScreen} centre={button} />
      {overlay}
      {/* 蓋在一切之上，游標亦然：圖像最外層像素，遊戲把它們重複填入螢幕邊框
          （screen.ts 的 `rim`）。它不令任何東西移位：只覆蓋那些像素。 */}
      {profile.rim && <div className="screen-rim" style={{ color: profile.rim }} aria-hidden />}
    </main>
  )
}

/** 瀏覽器預覽背後沒有遊戲畫面：標示遊戲本應繪製 OEM 條的位置。 */
function GameStripPreview({ name }: { name: string }) {
  return (
    <div className="game-strip-preview" aria-hidden>
      <span>{name} strip (drawn by the game)</span>
    </div>
  )
}
