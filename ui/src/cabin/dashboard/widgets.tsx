import type { ReactNode } from 'react'
import { type Backdrop, type Look, useWordsOver, wordsClass } from '../apps/music/contrast'
import { Crossfade } from '../apps/music/Crossfade'
import { NextGlyph, NoteGlyph, PauseGlyph, PlayGlyph, PreviousGlyph } from '../apps/music/glyphs'
import { TrackSlide } from '../apps/music/TrackSlide'
import { useTrackTransition } from '../apps/music/useTrackTransition'
import {
  playOrPause as playOrPauseAppleMusic,
  skip as skipAppleMusic,
  useAppleMusic,
  useAppleMusicSource,
} from '../apps/music/appleMusic'
import { playOrPause, skip, useSpotify, useSpotifySource } from '../apps/spotify/spotify'
import { VideoWidget } from '../apps/youtube/VideoWidget'
import {
  playOrPause as playOrPauseYouTubeMusic,
  skip as skipYouTubeMusic,
  useYouTubeMusic,
  useYouTubeMusicSource,
} from '../apps/youtubeMusic/youtubeMusic'
import type { MediaAction, MediaSource } from '../../shared/media'
import { useLook } from '../state/hooks'
import { go, useCabin } from '../state/store'
import { useText } from '../state/text'
import { useNowPlaying } from './useNowPlaying'
import { EMPTY, useDestinationView } from './widgetState'

/*
 * 儀表板右欄的兩張自家卡：正在播放與目的地（轉向提示由 GuidanceCard 負責）。
 * 每張卡住在一個 widget-slot 裏，出現時槽位在欄內長高、其他卡讓位，
 * 消失時交回空間（dashboard.css）；設定關閉的卡不渲染，空間全歸其餘卡片。
 */

/** 卡片槽位：open 時在欄內佔一席位，關閉時收至零高。 */
function WidgetSlot({ open, children }: { open: boolean; children?: ReactNode }) {
  return <div className={`widget-slot${open ? ' open' : ''}`}>{open ? children : null}</div>
}

/**
 * 正在播放：優先序為 YouTube 影片、Spotify、音樂（Apple Music）、YouTube Music，
 * 全無播放時顯示上次播放的內容（useNowPlaying），連上次都沒有便顯示「未播放」。
 */
export function NowPlayingWidget() {
  const shown = useCabin((state) => state.dashboardWidgets.nowPlaying)
  const { showing, spotify, appleMusic, youtubeMusic } = useNowPlaying()
  return (
    <WidgetSlot open={shown}>
      {showing === 'video' && <VideoWidget />}
      {showing === 'spotify' && spotify && <SpotifyWidget spotify={spotify} />}
      {showing === 'appleMusic' && appleMusic && <AppleMusicWidget appleMusic={appleMusic} />}
      {showing === 'youtubeMusic' && youtubeMusic && <YouTubeMusicWidget youtubeMusic={youtubeMusic} />}
      {showing === null && <MusicWidget source={null} artwork={null} onControl={() => {}} />}
    </WidgetSlot>
  )
}

/** 三個音樂來源的共同形狀：曲目來源、封面、開啟所屬 app、原地控制。 */
interface SourceWidgetProps {
  source: MediaSource
  artwork: string | null
  onOpen(): void
  onControl(action: MediaAction): void
}

/** 把某來源的播放／暫停與跳曲函數收斂成統一的控制分派。 */
function controlWith(toggle: () => void, jump: (by: 1 | -1) => void) {
  return (action: MediaAction) => {
    if (action === 'playPause') toggle()
    else if (action === 'next') jump(1)
    else if (action === 'previous') jump(-1)
  }
}

/** 點曲目開啟所屬 app 並直達其「正在播放」頁。 */
function openNowPlaying(
  markNowPlaying: () => void,
  app: 'music' | 'spotify' | 'youtubeMusic',
) {
  return () => {
    markNowPlaying()
    go({ type: 'openApp', app })
  }
}

function SpotifyWidget({ spotify }: { spotify: NonNullable<ReturnType<typeof useSpotifySource>> }) {
  const props: SourceWidgetProps = {
    source: spotify.source,
    artwork: spotify.artwork,
    onOpen: openNowPlaying(() => useSpotify.setState({ nowPlaying: true }), 'spotify'),
    onControl: controlWith(playOrPause, skip),
  }
  return <MusicWidget {...props} />
}

function AppleMusicWidget({
  appleMusic,
}: {
  appleMusic: NonNullable<ReturnType<typeof useAppleMusicSource>>
}) {
  const props: SourceWidgetProps = {
    source: appleMusic.source,
    artwork: appleMusic.artwork,
    onOpen: openNowPlaying(() => useAppleMusic.setState({ nowPlaying: true }), 'music'),
    onControl: controlWith(playOrPauseAppleMusic, skipAppleMusic),
  }
  return <MusicWidget {...props} />
}

function YouTubeMusicWidget({
  youtubeMusic,
}: {
  youtubeMusic: NonNullable<ReturnType<typeof useYouTubeMusicSource>>
}) {
  const props: SourceWidgetProps = {
    source: youtubeMusic.source,
    artwork: youtubeMusic.artwork,
    onOpen: openNowPlaying(() => useYouTubeMusic.setState({ nowPlaying: true }), 'youtubeMusic'),
    onControl: controlWith(playOrPauseYouTubeMusic, skipYouTubeMusic),
  }
  return <MusicWidget {...props} />
}

/**
 * 正在播放卡文字背後的底色估算，供對比判定（contrast.ts）決定用深字還是淺字：
 * 封面模糊層以 0.55 不透明度（dashboard.css 的 .np-tint img）疊在深青卡面上，
 * rest 為無封面時卡面本身的顏色，須與 dashboard.css 的 --glass-system 大致一致。
 */
const WIDGET_BACKDROPS: Record<Look, Backdrop> = {
  dark: { cover: 0.55, rest: [10, 52, 64] },
  light: { cover: 0.55, rest: [233, 244, 244] },
}

/**
 * 音樂卡本體：封面模糊作底色暈染，曲目切換時封面與底色交叉淡入、文字滑動
 * （useTrackTransition 等候新封面載好才切換）。點曲目開所屬 app，
 * 三顆控制鈕原地操作；封面太淺／太深令本外觀文字讀不清時，自動換另一外觀的字色，
 * 卡面玻璃與暈染不變。
 */
function MusicWidget({
  source,
  artwork,
  onOpen,
  onControl,
}: {
  source: MediaSource | null
  artwork: string | null
  onOpen?(): void
  onControl(action: MediaAction): void
}) {
  const text = useText()
  const transition = useTrackTransition(source, artwork)
  const albumArt = useCabin((state) => state.albumArt)
  const cover = albumArt ? (transition.shown?.artwork ?? null) : null
  const ink = useWordsOver(cover, useLook().appearance, WIDGET_BACKDROPS)
  const controls = source?.controls
  const playing = source?.status === 'playing'

  const buttons: {
    action: MediaAction
    label: string
    enabled: boolean | undefined
    glyph: ReactNode
  }[] = [
    {
      action: 'previous',
      label: text.previous,
      enabled: controls?.previous,
      glyph: <PreviousGlyph size={34} />,
    },
    {
      action: 'playPause',
      label: playing ? text.pause : text.play,
      enabled: controls?.playPause,
      glyph: playing ? <PauseGlyph size={40} /> : <PlayGlyph size={40} />,
    },
    { action: 'next', label: text.next, enabled: controls?.next, glyph: <NextGlyph size={34} /> },
  ]

  return (
    <article className={`widget glass lg-system now-playing ${wordsClass(ink)}`}>
      <Crossfade
        value={cover}
        className="np-tint"
        render={(url) => url && <img src={url} alt="" aria-hidden />}
      />
      <button type="button" className="np-top" onClick={onOpen} disabled={!onOpen}>
        <Crossfade
          value={cover}
          className="art"
          render={(url) =>
            url ? (
              <img src={url} alt="" />
            ) : (
              <span className="art-placeholder" aria-hidden>
                <NoteGlyph size={36} />
              </span>
            )
          }
        />
        <TrackSlide
          transition={transition}
          className="track"
          layerClassName="track-lines"
          render={(track) => (
            <>
              <span className="title">{track?.source.title ?? text.notPlaying}</span>
              {track && <span className="artist">{track.source.artist}</span>}
            </>
          )}
        />
      </button>
      <div className="controls">
        {buttons.map((button) => (
          <button
            key={button.action}
            type="button"
            aria-label={button.label}
            disabled={!button.enabled}
            onClick={() => onControl(button.action)}
          >
            {button.glyph}
          </button>
        ))}
      </div>
    </article>
  )
}

/**
 * 目的地卡：任務的取貨點、其後送貨點（期限與剩餘距離），或遊戲路線的終點
 * （destination.ts 決定內容）；無目的地或設定關閉時槽位收起，讓位予其他卡。
 */
export function DestinationWidget() {
  const view = useDestinationView()
  const enabled = useCabin((state) => state.dashboardWidgets.destination)
  const shown = enabled && view !== EMPTY
  return (
    <WidgetSlot open={shown}>
      <article className="widget glass lg-system job">
        <div className="kicker">{view.kicker}</div>
        <div className="destination">{view.title}</div>
        {view.subtitle && <div className="place">{view.subtitle}</div>}
        <div className={`deadline${view.late ? ' late' : ''}`}>{view.detail}</div>
      </article>
    </WidgetSlot>
  )
}
