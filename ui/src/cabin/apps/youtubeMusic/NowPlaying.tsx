// 播放介面三件套：底部迷你播放器、全屏「播放中」、歌曲的更多選單。
// 佈局參照平板版 YouTube Music，改為駕駛室寬屏的左右並排；開啟／關閉
// 一律經 youtubeMusic 狀態（nowPlaying、panel、menu），本檔不另設開關邏輯。
import { type CSSProperties, type PointerEvent, type ReactNode, useRef, useState } from 'react'
import { useText } from '../../state/text'
import { useCoverColor } from './coverColor'
import {
  AlbumGlyph,
  ArtistGlyph,
  ChevronDownGlyph,
  EqualizerGlyph,
  MoreGlyph,
  NextGlyph,
  PauseGlyph,
  PlayGlyph,
  PlayNextGlyph,
  PreviousGlyph,
  QueueGlyph,
  RadioGlyph,
  RepeatGlyph,
  ShuffleGlyph,
  ThumbDownGlyph,
  ThumbUpGlyph,
  VolumeGlyph,
} from './glyphs'
import { Cover, Failed, Section } from './parts'
import { VideoPicture } from './VideoPicture'
import {
  type Panel,
  type Playback,
  type YouTubeMusicItem,
  cycleRepeat,
  jumpTo,
  openPage,
  playOrPause,
  positionOf,
  queueSong,
  rate,
  seek,
  setVideo,
  setVolume,
  skip,
  startRadio,
  toggleShuffle,
  useAsked,
  useNow,
  useRating,
  useYouTubeMusic,
} from './youtubeMusic'

type Words = ReturnType<typeof useText>['youtubeMusic']

// ── 共用小工具 ──────────────────────────────────────────────────────────────

/** 把比例夾在 0–1 之間，拖動與填充寬度共用。 */
const clampShare = (value: number) => Math.min(1, Math.max(0, value))

/** 秒數寫成時鐘樣式：不足一小時是「3:08」，超過則加小時位。 */
function clock(seconds: number): string {
  const total = Math.max(0, Math.floor(seconds))
  const pad = (part: number) => String(part).padStart(2, '0')
  const tail = `${Math.floor((total % 3600) / 60)}:${pad(total % 60)}`
  const hours = Math.floor(total / 3600)
  return hours > 0 ? `${hours}:${pad(Math.floor((total % 3600) / 60))}:${pad(total % 60)}` : tail
}

/** 目前播放位置；播放中（且非載入中）才逐秒跳動。 */
function usePosition(playback: Playback): number {
  const ticking = playback.playing && !playback.loading
  return positionOf(playback, useNow(ticking))
}

/**
 * 把正在播的歌曲整理成一般歌曲項目，供更多選單與電台使用；
 * 缺少的欄位直接省略，不填空值，免得選單出現無效入口。
 */
function itemOf(playback: Playback): YouTubeMusicItem {
  const { track } = playback
  const item: YouTubeMusicItem = {
    kind: track.kind,
    title: track.title,
    subtitle: track.artists,
  }
  if (track.image) item.image = track.image
  if (track.video) item.video = track.video
  if (track.artist) item.artist = track.artist
  if (track.albumPage) item.album = track.albumPage
  return item
}

// ── 可拖動的細線（進度與音量共用） ──────────────────────────────────────────

interface SliderProps {
  /** 目前填充比例 0–1。 */
  share: number
  label: string
  className?: string
  /** 拖動途中即時回報（音量用來即時生效、進度用來預覽時間）。 */
  onMove?(share: number): void
  /** 放手時回報最終比例。 */
  onDone(share: number): void
}

/**
 * 一條可拖的細線加圓點。拖動期間以本地狀態顯示位置，
 * 不受外部值回寫干擾；取消拖動（pointercancel）則不觸發 onDone。
 */
function Slider({ share, label, className = '', onMove, onDone }: SliderProps) {
  const bar = useRef<HTMLDivElement>(null)
  const [dragged, setDragged] = useState<number | null>(null)
  const shown = clampShare(dragged ?? share)

  // 指標的水平位置換算成比例；量不到寬度時當作起點。
  const shareAt = (event: PointerEvent) => {
    const box = bar.current?.getBoundingClientRect()
    return box && box.width > 0 ? clampShare((event.clientX - box.left) / box.width) : 0
  }
  const follow = (event: PointerEvent) => {
    const value = shareAt(event)
    setDragged(value)
    onMove?.(value)
  }

  return (
    <div
      ref={bar}
      className={`ytm-slider${dragged === null ? '' : ' dragging'} ${className}`}
      role="slider"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(shown * 100)}
      onPointerDown={(event) => {
        // 鎖定指標，拖出線外仍跟隨，直至放手。
        event.currentTarget.setPointerCapture(event.pointerId)
        follow(event)
      }}
      onPointerMove={(event) => dragged !== null && follow(event)}
      onPointerUp={(event) => {
        if (dragged === null) return
        onDone(shareAt(event))
        setDragged(null)
      }}
      onPointerCancel={() => setDragged(null)}
    >
      <span className="ytm-slider-track" />
      <span className="ytm-slider-fill" style={{ transform: `scaleX(${shown})` }} />
      <span className="ytm-slider-thumb" style={{ left: `${shown * 100}%` }} />
    </div>
  )
}

/** 播放進度：可拖去歌曲任意位置；載入音源期間整條線呼吸提示。 */
function Progress({ playback }: { playback: Playback }) {
  const position = usePosition(playback)
  const [preview, setPreview] = useState<number | null>(null)
  const { duration } = playback
  return (
    <div className="ytm-progress">
      <Slider
        share={duration > 0 ? position / duration : 0}
        label={clock(position)}
        className={playback.loading ? 'loading' : ''}
        onMove={(value) => setPreview(value * duration)}
        onDone={(value) => {
          setPreview(null)
          if (duration > 0) seek(value * duration)
        }}
      />
      <div className="ytm-times">
        <span>{clock(preview ?? position)}</span>
        <span>{duration > 0 ? clock(duration) : ''}</span>
      </div>
    </div>
  )
}

/** 播放器自身的音量，左右各一個喇叭圖示標示小與大。 */
function Volume({ playback }: { playback: Playback }) {
  const text = useText()
  return (
    <div className="ytm-volume">
      <VolumeGlyph size={22} />
      <Slider
        share={playback.volume ?? 1}
        label={text.youtubeMusic.volume}
        onMove={(value) => setVolume(value)}
        // 放手才算定案（第二個參數），拖動途中只是即時試聽。
        onDone={(value) => setVolume(value, true)}
      />
      <VolumeGlyph size={22} loud />
    </div>
  )
}

// ── 迷你播放器 ──────────────────────────────────────────────────────────────

/** 迷你播放器頂部那條幼線：已播比例；載入中改為呼吸動畫。 */
function MiniLine({ playback }: { playback: Playback }) {
  const position = usePosition(playback)
  const share = playback.duration > 0 ? Math.min(1, position / playback.duration) : 0
  return (
    <span className={playback.loading ? 'ytm-mini-line loading' : 'ytm-mini-line'}>
      <span style={{ transform: `scaleX(${share})` }} />
    </span>
  )
}

/**
 * 壓在分頁列之上的幼身播放條：封面、歌名、歌手（廣告播放時改標廣告），
 * 以及播放／暫停。按整條開啟全屏播放中；播放鍵獨立，不觸發開啟。
 */
export function MiniPlayer() {
  const text = useText()
  const playback = useYouTubeMusic((state) => state.playback)
  if (!playback) return null
  const words = text.youtubeMusic
  const { track } = playback
  return (
    <div
      className="ytm-mini"
      role="button"
      tabIndex={0}
      aria-label={words.nowPlaying}
      onClick={() => useYouTubeMusic.setState({ nowPlaying: true })}
    >
      <MiniLine playback={playback} />
      <Cover item={{ title: track.title, kind: 'song', image: track.image }} className="ytm-mini-cover" />
      <span className="ytm-mini-text">
        <span className="ytm-mini-title">{track.title}</span>
        <span className="ytm-mini-sub">{playback.ad ? words.ad : track.artists}</span>
      </span>
      <button
        type="button"
        className="ytm-round"
        aria-label={playback.playing ? words.pause : words.play}
        onClick={(event) => {
          event.stopPropagation()
          playOrPause()
        }}
      >
        {playback.playing ? <PauseGlyph size={32} /> : <PlayGlyph size={32} />}
      </button>
    </div>
  )
}

// ── 全屏播放中的零件 ────────────────────────────────────────────────────────

/** 頂欄：收起全屏、歌曲／影片切換（有音樂影片才出現）、更多選單。 */
function NowTopBar({ playback, words, onClose }: { playback: Playback; words: Words; onClose(): void }) {
  const { track } = playback
  const sides = [
    { video: false, label: words.song },
    { video: true, label: words.video },
  ]
  return (
    <header className="ytm-now-top">
      <button type="button" className="ytm-round" aria-label={words.close} onClick={onClose}>
        <ChevronDownGlyph size={34} />
      </button>
      {track.hasVideo ? (
        <div className="ytm-switch" role="radiogroup">
          {sides.map((side) => (
            <button
              key={side.label}
              type="button"
              role="radio"
              aria-checked={playback.video === side.video}
              className={playback.video === side.video ? 'on' : ''}
              onClick={() => setVideo(side.video)}
            >
              {side.label}
            </button>
          ))}
        </div>
      ) : (
        // 無影片時留空位，令左右兩鍵維持原有分佈。
        <span />
      )}
      <button
        type="button"
        className="ytm-round"
        aria-label={words.moreActions}
        onClick={() => useYouTubeMusic.setState({ menu: itemOf(playback) })}
      >
        <MoreGlyph size={28} />
      </button>
    </header>
  )
}

/** 喜歡／不喜歡併成一粒膠囊；歌曲沒有影片編號（無從評分）時整粒不出現。 */
function Likes({ playback }: { playback: Playback }) {
  const text = useText()
  const rating = useRating(playback.track)
  if (!playback.track.video) return null
  const choices = [
    { value: 'like', label: text.youtubeMusic.like, Glyph: ThumbUpGlyph },
    {
      value: 'dislike',
      label: text.youtubeMusic.dislike,
      Glyph: ThumbDownGlyph,
    },
  ] as const
  return (
    <div className="ytm-likes">
      {choices.map(({ value, label, Glyph }) => (
        <button
          key={value}
          type="button"
          className={rating === value ? 'on' : ''}
          aria-label={label}
          aria-pressed={rating === value}
          onClick={() => rate(playback.track, value, rating)}
        >
          <Glyph size={24} filled={rating === value} />
        </button>
      ))}
    </div>
  )
}

/** 傳輸控制列：隨機、上一首、播放／暫停（中央大鍵）、下一首、循環模式。 */
function Transport({ playback, words }: { playback: Playback; words: Words }) {
  const repeating = playback.repeat !== 'off'
  return (
    <div className="ytm-controls">
      <button
        type="button"
        className={playback.shuffle ? 'ytm-round on' : 'ytm-round'}
        aria-label={words.shuffle}
        aria-pressed={playback.shuffle}
        onClick={toggleShuffle}
      >
        <ShuffleGlyph size={28} />
      </button>
      <button type="button" className="ytm-round" aria-label={words.previous} onClick={() => skip(-1)}>
        <PreviousGlyph size={38} />
      </button>
      <button
        type="button"
        className="ytm-play"
        aria-label={playback.playing ? words.pause : words.play}
        onClick={playOrPause}
      >
        {playback.playing ? <PauseGlyph size={42} /> : <PlayGlyph size={42} />}
      </button>
      <button type="button" className="ytm-round" aria-label={words.next} onClick={() => skip(1)}>
        <NextGlyph size={38} />
      </button>
      <button
        type="button"
        className={repeating ? 'ytm-round on' : 'ytm-round'}
        aria-label={words.repeat}
        aria-pressed={repeating}
        onClick={cycleRepeat}
      >
        <RepeatGlyph size={28} one={playback.repeat === 'one'} />
      </button>
    </div>
  )
}

/** 左側主視覺：封面，或切到影片一側時的影片畫面；廣告播放時加標記。 */
function NowArtwork({ playback, words }: { playback: Playback; words: Words }) {
  const { track } = playback
  const picture = playback.video && track.hasVideo
  // 以歌曲為 key，切歌時重新掛載，令滑入方向（back 為上一首）生效。
  return (
    <div
      key={track.video || track.title}
      className={`ytm-now-art${playback.direction === -1 ? ' back' : ''}${picture ? ' video' : ''}`}
    >
      {picture ? (
        <VideoPicture cover={track.image} />
      ) : (
        <Cover item={{ title: track.title, kind: 'song', image: track.image }} className="ytm-now-cover" />
      )}
      {playback.ad && <span className="ytm-ad">{words.ad}</span>}
    </div>
  )
}

/** 右側歌曲欄：歌名、歌手（可按入歌手頁）、評分與電台、進度、控制、音量。 */
function NowSongColumn({ playback, words }: { playback: Playback; words: Words }) {
  const { track } = playback
  return (
    <div className="ytm-now-song">
      <div className="ytm-now-text">
        <span className="ytm-now-title">{track.title}</span>
        {track.artist ? (
          <button
            type="button"
            className="ytm-now-artist"
            onClick={() => track.artist && openPage('artist', track.artist, track.artists)}
          >
            {track.artists}
          </button>
        ) : (
          <span className="ytm-now-artist">{track.artists}</span>
        )}
      </div>
      <div className="ytm-now-chips">
        <Likes playback={playback} />
        {track.video && (
          <button type="button" className="ytm-now-chip" onClick={() => startRadio(itemOf(playback))}>
            <RadioGlyph size={22} />
            {words.radio}
          </button>
        )}
      </div>
      <Progress playback={playback} />
      <Transport playback={playback} words={words} />
      <Volume playback={playback} />
    </div>
  )
}

/** 底部三個面板分頁：再按一次已開啟的即收起，回到封面。 */
function PanelTabs({ panel, words }: { panel: Panel | null; words: Words }) {
  const tabs: Panel[] = ['upNext', 'lyrics', 'related']
  return (
    <nav className="ytm-now-tabs">
      {tabs.map((each) => (
        <button
          key={each}
          type="button"
          className={each === panel ? 'on' : ''}
          aria-pressed={each === panel}
          onClick={() => useYouTubeMusic.setState({ panel: each === panel ? null : each })}
        >
          {words[each]}
        </button>
      ))}
    </nav>
  )
}

/**
 * 全屏播放中：底色取自封面主色（--now-color）。
 * 左邊封面／影片或升起的面板（佇列、歌詞、相關），右邊歌曲欄；
 * 未開啟或沒有播放中的歌曲時不渲染。
 */
export function NowPlaying() {
  const text = useText()
  const open = useYouTubeMusic((state) => state.nowPlaying)
  const playback = useYouTubeMusic((state) => state.playback)
  const panel = useYouTubeMusic((state) => state.panel)
  const color = useCoverColor(playback?.track.image)
  if (!open || !playback) return null
  const words = text.youtubeMusic
  const close = () => useYouTubeMusic.setState({ nowPlaying: false, panel: null })
  return (
    <div
      className="ytm-now"
      role="dialog"
      aria-label={words.nowPlaying}
      style={color ? ({ '--now-color': color } as CSSProperties) : undefined}
    >
      <NowTopBar playback={playback} words={words} onClose={close} />
      <div className="ytm-now-main">
        {panel ? (
          <div className="ytm-now-panel" role="region" aria-label={words[panel]}>
            {panel === 'upNext' && <UpNext playback={playback} />}
            {panel === 'lyrics' && <Lyrics video={playback.track.video} />}
            {panel === 'related' && <Related video={playback.track.video} />}
          </div>
        ) : (
          <NowArtwork key={playback.track.video || playback.track.title} playback={playback} words={words} />
        )}
        <NowSongColumn playback={playback} words={words} />
      </div>
      <PanelTabs panel={panel} words={words} />
    </div>
  )
}

// ── 三個面板：佇列、歌詞、相關 ──────────────────────────────────────────────

/** 佇列中的一行；正在播的一行有均衡器標記，按下不跳轉。 */
function QueueRow({ playback, item, index }: { playback: Playback; item: YouTubeMusicItem; index: number }) {
  const current = index === playback.index
  return (
    <div
      role="button"
      tabIndex={0}
      className={current ? 'ytm-row now current' : 'ytm-row'}
      onClick={() => !current && jumpTo(index)}
    >
      <span className="ytm-row-cover">
        <Cover item={item} />
        {current && (
          <span className={`ytm-row-playing ${playback.playing ? 'playing' : 'paused'}`}>
            <EqualizerGlyph size={24} />
          </span>
        )}
      </span>
      <span className="ytm-row-text">
        <span className="ytm-row-title">{item.title}</span>
        <span className="ytm-row-sub">{item.subtitle}</span>
      </span>
      {item.duration && <span className="ytm-row-length">{item.duration}</span>}
    </div>
  )
}

/** 「接下來播放」：先交代播放來源，再列出佇列歌曲（start 為佇列在完整清單的偏移）。 */
function UpNext({ playback }: { playback: Playback }) {
  const text = useText()
  return (
    <div className="ytm-scroll">
      {playback.from && (
        <p className="ytm-from">
          <span>{text.youtubeMusic.playingFrom}</span>
          <b>{playback.from}</b>
        </p>
      )}
      <div className="ytm-songs">
        {playback.queue.map((item, at) => (
          <QueueRow
            key={`${item.video}-${playback.start + at}`}
            playback={playback}
            item={item}
            index={playback.start + at}
          />
        ))}
      </div>
    </div>
  )
}

/** 面板共用的等待／失敗外殼：未有答案顯示進度圈，失敗給重試。 */
function SheetBody({
  failed,
  ready,
  onRetry,
  children,
}: {
  failed: boolean
  ready: boolean
  onRetry(): void
  children: ReactNode
}) {
  if (failed) return <Failed onRetry={onRetry} />
  if (!ready) return <div className="ytm-lyrics-wait" role="progressbar" />
  return <div className="ytm-scroll">{children}</div>
}

/** 歌詞面板：全文加來源；沒有歌詞時明說。 */
function Lyrics({ video }: { video: string }) {
  const text = useText()
  const asked = useAsked(video ? { ask: 'lyrics', video } : null)
  return (
    <SheetBody failed={asked.failed} ready={Boolean(asked.answer)} onRetry={asked.retry}>
      {asked.answer?.text ? (
        <div className="ytm-lyrics">
          <p>{asked.answer.text}</p>
          {asked.answer.source && <small>{asked.answer.source}</small>}
        </div>
      ) : (
        <p className="ytm-note">{text.youtubeMusic.noLyrics}</p>
      )}
    </SheetBody>
  )
}

/** 相關面板：同類歌曲、播放清單、相似歌手等區段，逐段以貨架呈現。 */
function Related({ video }: { video: string }) {
  const asked = useAsked(video ? { ask: 'related', video } : null)
  return (
    <SheetBody failed={asked.failed} ready={Boolean(asked.answer)} onRetry={asked.retry}>
      {asked.answer?.sections.map((section, index) => (
        <Section key={`${section.title}-${index}`} section={section} />
      ))}
    </SheetBody>
  )
}

// ── 歌曲更多選單 ────────────────────────────────────────────────────────────

interface MenuChoice {
  key: string
  label: string
  icon: ReactNode
  run(): void
}

/**
 * 歌曲的更多選單：由底部升起的清單，頭部是歌曲本身。
 * 選項按歌曲擁有的資料增減（有專輯／歌手才給前往入口）；
 * 選定後先收起選單才執行，點遮罩空白處亦收起。
 */
export function SongMenu() {
  const text = useText()
  const item = useYouTubeMusic((state) => state.menu)
  if (!item) return null
  const words = text.youtubeMusic
  const close = () => useYouTubeMusic.setState({ menu: null })
  const choose = (action: () => void) => {
    close()
    action()
  }
  const queued = { next: words.willPlayNext, end: words.addedToQueue }
  const choices: MenuChoice[] = [
    {
      key: 'radio',
      label: words.startRadio,
      icon: <RadioGlyph size={26} />,
      run: () => startRadio(item),
    },
    {
      key: 'playNext',
      label: words.playNext,
      icon: <PlayNextGlyph size={26} />,
      run: () => queueSong(item, true, queued),
    },
    {
      key: 'addToQueue',
      label: words.addToQueue,
      icon: <QueueGlyph size={26} />,
      run: () => queueSong(item, false, queued),
    },
  ]
  if (item.album) {
    choices.push({
      key: 'album',
      label: words.goToAlbum,
      icon: <AlbumGlyph size={26} />,
      run: () => item.album && openPage('album', item.album, ''),
    })
  }
  if (item.artist) {
    choices.push({
      key: 'artist',
      label: words.goToArtist,
      icon: <ArtistGlyph size={26} />,
      run: () => item.artist && openPage('artist', item.artist, ''),
    })
  }
  return (
    <div className="ytm-menu-sheet-veil" onClick={close}>
      <div className="ytm-menu-sheet" role="menu" onClick={(event) => event.stopPropagation()}>
        <header className="ytm-menu-sheet-head">
          <Cover item={item} className="ytm-menu-sheet-cover" />
          <span className="ytm-row-text">
            <span className="ytm-row-title">{item.title}</span>
            <span className="ytm-row-sub">{item.subtitle}</span>
          </span>
        </header>
        {choices.map((choice) => (
          <button key={choice.key} type="button" role="menuitem" onClick={() => choose(choice.run)}>
            {choice.icon}
            {choice.label}
          </button>
        ))}
      </div>
    </div>
  )
}
