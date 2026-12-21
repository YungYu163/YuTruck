import { startTransition, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { MapView } from '../dashboard/MapView'
import type { AppId } from '../state/apps'
import { useLaunchStyle, whenTransitionEnds } from '../state/launch'
import { useLanguage, useText } from '../state/text'
import { isCopied, noteOpened, openedBefore, saveCopy, savedCopy } from './launchCopies'
import { MusicApp } from './music/MusicApp'
import { ReeferApp } from './reefer/ReeferApp'
import { SettingsApp } from './settings/SettingsApp'
import { SpotifyApp } from './spotify/SpotifyApp'
import { YouTubeApp } from './youtube/YouTubeApp'
import { YouTubeMusicApp } from './youtubeMusic/YouTubeMusicApp'
import './apps.css'

// 應用視窗：不透明底，蓋住主畫面桌布，側欄浮在上方。
// 重型應用在本頁首次開啟時，先以靜態快照撐過視窗動畫，動畫完才掛真身，
// 避免冷啟動建置拖慢展開；真身首幀隨即存為下次快照（見 launchCopies）。
export function AppScreen({ app }: { app: AppId }) {
  const launch = useLaunchStyle(app, { kind: 'window' })
  const language = useLanguage()

  // 首次與否、快照內容只在掛載時定一次，之後不隨重繪改變。
  const [coldOpen] = useState(() => isCopied(app) && !openedBefore(app))
  const [snapshot] = useState(() => (coldOpen ? savedCopy(app, language) : null))
  // 有快照先顯示快照；沒有（非首次或未存過）直接上真身。
  const [live, setLive] = useState(snapshot === null)

  const windowRef = useRef<HTMLDivElement>(null)
  const captured = useRef(false)

  // 真身上場後、繪製前抓首幀存檔：存下的正是玩家看到的登入狀態、語言與外觀，
  // 下次快照與真身首幀一致，交接時看不出切換。只抓一次。
  useLayoutEffect(() => {
    if (!live || !coldOpen || captured.current) return
    captured.current = true
    noteOpened(app)
    const markup = windowRef.current?.innerHTML
    if (markup) saveCopy(app, language, markup)
  }, [live, coldOpen, app, language])

  // 快照階段等視窗動畫結束，再以 transition 掛真身，建置工作可分片進行。
  useEffect(() => {
    if (live) return
    let cancelled = false
    whenTransitionEnds(() => {
      if (!cancelled) startTransition(() => setLive(true))
    })
    return () => {
      cancelled = true
    }
  }, [live])

  if (!live && snapshot !== null) {
    // 快照是本頁先前自家應用存下的標記，原樣靜態呈現，內無腳本。
    return (
      <div
        ref={windowRef}
        className="screen app-window"
        style={launch}
        dangerouslySetInnerHTML={{ __html: snapshot }}
      />
    )
  }

  return (
    <div ref={windowRef} className="screen app-window" style={launch}>
      <AppBody app={app} />
    </div>
  )
}

// 各應用本體：地圖需互動檢視加無障礙標籤，podcasts 已移除只留空位，其餘直接掛載。
function AppBody({ app }: { app: AppId }) {
  const text = useText()

  if (app === 'maps') {
    return (
      <section className="app-panel maps-app" aria-label={text.apps.maps}>
        <MapView interactive />
      </section>
    )
  }
  if (app === 'podcasts') return null

  const bodies: Partial<Record<AppId, ReactNode>> = {
    music: <MusicApp />,
    youtube: <YouTubeApp />,
    spotify: <SpotifyApp />,
    youtubeMusic: <YouTubeMusicApp />,
    settings: <SettingsApp />,
    reefer: <ReeferApp />,
  }
  return <>{bodies[app] ?? null}</>
}
