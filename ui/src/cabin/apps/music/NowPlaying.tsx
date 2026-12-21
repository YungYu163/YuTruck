import { type CSSProperties, type PointerEvent, type ReactNode, useRef, useState } from 'react'
import { useLook } from '../../state/hooks'
import { useCabin } from '../../state/store'
import { useText } from '../../state/text'
import {
  type AppleMusicTrack,
  currentTrack,
  cycleRepeat,
  jumpTo,
  openAlbum,
  openArtist,
  type Playback,
  playOrPause,
  positionOf,
  seek,
  setVolume,
  signIn,
  skip,
  toggleFavorite,
  toggleShuffle,
  useAppleMusic,
  useAsked,
  useFavorite,
  useNow,
} from './appleMusic'
import { LyricsLines } from '../Lyrics'
import { Crossfade } from './Crossfade'
import {
  ChevronDownGlyph,
  LyricsGlyph,
  NextGlyph,
  NoteGlyph,
  PauseGlyph,
  PlayGlyph,
  PreviousGlyph,
  QueueGlyph,
  RepeatGlyph,
  RepeatOneGlyph,
  ShuffleGlyph,
  SpeakerGlyph,
  StarGlyph,
} from './glyphs'
import { type Backdrop, type Look, useBackdropLight, useWordsOver, wordsClass } from './contrast'
import { clock, trackCover } from './look'
import { Cover, Explicit, Failed, Loading } from './parts'

/**
 * 播放器兩種形態：
 * - MiniPlayer：全屏未開時貼在 app 底部的玻璃膠囊，顯示封面、
 *   歌名與歌手，可直接播放／暫停與下一首；按膠囊本身開全屏。
 * - NowPlaying：全屏正在播放頁，由膠囊升起。封面顏色鋪滿背景，
 *   左邊是歌名與主控制，右邊是封面（或歌詞／接下來播放清單），
 *   下方是進度，再下是隨機、重複、收藏與音量。
 *
 * 試聽歌曲會標明，並在旁邊提供登入入口。
 */

/** 全屏頁文字背後的底層（兩種外觀）：模糊封面分別壓上黑遮罩
 *  或混入白色，比例與 music.css 的實際畫法對應，供對比判定。 */
const NOW_PLAYING_BACKDROPS: Record<Look, Backdrop> = {
  dark: { cover: 0.58, rest: [0, 0, 0] },
  light: { cover: 0.55, rest: [255, 255, 255] },
}

/** 指標在橫條上的位置比例（0 到 1，超出兩端截斷）。
 *  進度條與音量條共用。 */
function shareAt(bar: HTMLElement, event: PointerEvent): number {
  const box = bar.getBoundingClientRect()
  const share = (event.clientX - box.left) / box.width
  return share < 0 ? 0 : share > 1 ? 1 : share
}

// ---------------------------------------------------------------------------
// 迷你播放器
// ---------------------------------------------------------------------------

/** 膠囊裏的小按鈕：按下時不觸發膠囊本身的開啟動作。 */
function MiniButton(props: { label: string; onPress: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      className="am-mini-button"
      aria-label={props.label}
      onClick={(event) => {
        event.stopPropagation()
        props.onPress()
      }}
    >
      {props.children}
    </button>
  )
}

export function MiniPlayer({ aside }: { aside: boolean }) {
  const text = useText()
  const playback = useAppleMusic((state) => state.playback)
  const open = useAppleMusic((state) => state.nowPlaying)
  const now = useNow(playback?.playing ?? false)
  const track = currentTrack(playback)
  const bar = useRef<HTMLDivElement>(null)
  const away = open || aside
  // 壓在淺色內容上時，玻璃轉淺、文字轉深（liquidGlass.css 的
  // lg-light 與 appleMusic.css 配合，平滑過渡）。
  const light = useBackdropLight(bar, Boolean(track) && !away)

  if (!playback || !track) return null
  const share = playback.duration > 0 ? positionOf(playback, now) / playback.duration : 0

  return (
    <div
      ref={bar}
      className={`am-mini glass${away ? ' away' : ''}${light ? ' on-light lg-light' : ''}`}
      role="button"
      tabIndex={0}
      aria-label={text.appleMusic.nowPlaying}
      onClick={() => useAppleMusic.setState({ nowPlaying: true })}
    >
      <Cover key={track.id} item={trackCover(track)} className="am-mini-cover" />
      <span className="am-mini-text">
        <span className="am-mini-name">{track.name}</span>
        <span className="am-mini-by">
          {playback.preview && <span className="am-badge">{text.appleMusic.preview}</span>}
          {track.artist}
        </span>
      </span>
      <MiniButton label={playback.playing ? text.pause : text.play} onPress={playOrPause}>
        {playback.playing ? <PauseGlyph size={36} /> : <PlayGlyph size={36} />}
      </MiniButton>
      <MiniButton label={text.appleMusic.next} onPress={() => skip(1)}>
        <NextGlyph size={38} />
      </MiniButton>
      <span
        className={playback.loading ? 'am-mini-time loading' : 'am-mini-time'}
        style={{ '--share': share } as CSSProperties}
      />
    </div>
  )
}

// ---------------------------------------------------------------------------
// 全屏頁的各個部分
// ---------------------------------------------------------------------------

/** 頁首：左邊關閉，右邊歌詞與接下來播放兩個開關（互斥）。 */
function HeaderBar(props: { showLyrics: boolean; showQueue: boolean; onClose: () => void }) {
  const words = useText().appleMusic
  const { showLyrics, showQueue, onClose } = props
  return (
    <div className="music-header">
      <button type="button" className="music-corner glass" aria-label={words.close} onClick={onClose}>
        <ChevronDownGlyph size={34} />
      </button>
      <div className="am-corners">
        <button
          type="button"
          className={showLyrics ? 'music-corner glass am-on' : 'music-corner glass'}
          aria-label={words.lyrics}
          aria-pressed={showLyrics}
          onClick={() => useAppleMusic.setState({ lyrics: !showLyrics, queue: false })}
        >
          <LyricsGlyph size={32} />
        </button>
        <button
          type="button"
          className={showQueue ? 'music-corner glass am-on' : 'music-corner glass'}
          aria-label={words.upNext}
          aria-pressed={showQueue}
          onClick={() => useAppleMusic.setState({ queue: !showQueue, lyrics: false })}
        >
          <QueueGlyph size={32} />
        </button>
      </div>
    </div>
  )
}

/**
 * 歌名、歌手、專輯三行。歌手與專輯有編號時可按，跳去對應頁面
 * 並先關閉全屏；沒有編號便只是文字。換曲時整組按方向滑入。
 * 試聽時多一行標記與登入入口。
 */
function TrackHeading(props: { track: AppleMusicTrack; playback: Playback; signingIn: boolean; onClose: () => void }) {
  const words = useText().appleMusic
  const { track, playback, signingIn, onClose } = props
  return (
    <div key={track.id} className={playback.direction === 1 ? 'am-now-text from-right' : 'am-now-text from-left'}>
      <span className="music-title">
        {track.name}
        {track.explicit && <Explicit />}
      </span>
      {track.artistId ? (
        <button
          type="button"
          className="music-artist am-now-link"
          onClick={() => {
            onClose()
            openArtist(track.artistId!, track.artist)
          }}
        >
          {track.artist}
        </button>
      ) : (
        <span className="music-artist">{track.artist}</span>
      )}
      {track.album &&
        (track.albumId ? (
          <button
            type="button"
            className="music-album am-now-link"
            onClick={() => {
              onClose()
              openAlbum(track)
            }}
          >
            {track.album}
          </button>
        ) : (
          <span className="music-album">{track.album}</span>
        ))}
      {playback.preview && (
        <span className="am-now-preview">
          <span className="am-badge">{words.preview}</span>
          <button type="button" className="am-now-link" onClick={signIn} disabled={signingIn}>
            {signingIn ? words.finishOnPc : words.previewBanner.title}
          </button>
        </span>
      )}
    </div>
  )
}

/** 主控制：上一首、播放／暫停、下一首。 */
function TransportControls({ playing }: { playing: boolean }) {
  const text = useText()
  const words = text.appleMusic
  return (
    <div className="music-controls">
      <button type="button" className="music-button" aria-label={words.previous} onClick={() => skip(-1)}>
        <PreviousGlyph size={54} />
      </button>
      <button
        type="button"
        className="music-button primary"
        aria-label={playing ? text.pause : text.play}
        onClick={playOrPause}
      >
        {playing ? <PauseGlyph size={72} /> : <PlayGlyph size={72} />}
      </button>
      <button type="button" className="music-button" aria-label={words.next} onClick={() => skip(1)}>
        <NextGlyph size={54} />
      </button>
    </div>
  )
}

/** 收藏星：已收藏時填實，按下切換並給出提示文字。 */
function FavouriteToggle({ track }: { track: AppleMusicTrack }) {
  const text = useText()
  const favorite = useFavorite(track)
  return (
    <button
      type="button"
      className={favorite ? 'music-button small active' : 'music-button small'}
      aria-label={text.appleMusic.favorite}
      aria-pressed={favorite}
      onClick={() =>
        toggleFavorite(track, favorite, { on: text.appleMusic.favorited, off: text.appleMusic.unfavorited })
      }
    >
      <StarGlyph size={36} on={favorite} />
    </button>
  )
}

/** 底部一排：隨機、重複（關／全部／一首循環）、收藏、音量。 */
function ExtraControls(props: { playback: Playback; track: AppleMusicTrack }) {
  const text = useText()
  const words = text.appleMusic
  const { playback, track } = props
  return (
    <div className="music-extras am-extras">
      <button
        type="button"
        className={playback.shuffle ? 'music-button small active' : 'music-button small'}
        aria-label={text.shuffle}
        aria-pressed={playback.shuffle}
        onClick={toggleShuffle}
      >
        <ShuffleGlyph size={36} />
      </button>
      <button
        type="button"
        className={playback.repeat !== 'off' ? 'music-button small active' : 'music-button small'}
        aria-label={words.repeat}
        aria-pressed={playback.repeat !== 'off'}
        onClick={cycleRepeat}
      >
        {playback.repeat === 'one' ? <RepeatOneGlyph size={36} /> : <RepeatGlyph size={36} />}
      </button>
      <FavouriteToggle track={track} />
      {playback.volume !== null && <VolumeControl volume={playback.volume} />}
    </div>
  )
}

/**
 * 右邊那格三選一：接下來播放清單、歌詞，或封面本身。
 * 封面換曲時交叉淡出；沒有封面時顯示音符佔位。
 */
function SidePane(props: {
  showQueue: boolean
  showLyrics: boolean
  playback: Playback
  track: AppleMusicTrack
  cover: string | null
}) {
  const { showQueue, showLyrics, playback, track, cover } = props
  if (showQueue) return <QueuePane playback={playback} />
  if (showLyrics) {
    // key 與旁邊進度條分開寫：兩者若共用歌曲編號作 key，
    // React 分不清誰是誰，上一首的歌詞會留在頁上疊住下一首。
    return <LyricsPane key={`words:${track.id}`} playback={playback} track={track} />
  }
  return (
    <Crossfade
      value={cover}
      className="music-art"
      render={(url) =>
        url ? (
          <img src={url} alt="" />
        ) : (
          <div className="music-art-placeholder am-art-drawn" aria-hidden>
            <NoteGlyph size={72} />
          </div>
        )
      }
    />
  )
}

// ---------------------------------------------------------------------------
// 音量與進度
// ---------------------------------------------------------------------------

/**
 * 音量：喇叭按下靜音、再按回復靜音前的音量；橫條可拖動，
 * 拖動途中即時生效，放手時才作最終確認（setVolume 第二參數）。
 */
function VolumeControl({ volume }: { volume: number }) {
  const text = useText()
  const bar = useRef<HTMLDivElement>(null)
  const [dragging, setDragging] = useState(false)
  const beforeMute = useRef(volume || 0.5)

  const toggleMute = () => {
    if (volume > 0) beforeMute.current = volume
    setVolume(volume > 0 ? 0 : beforeMute.current, true)
  }

  return (
    <div className="am-volume">
      <button
        type="button"
        className="music-button small"
        aria-label={volume === 0 ? text.appleMusic.unmute : text.appleMusic.mute}
        onClick={toggleMute}
      >
        <SpeakerGlyph size={34} volume={volume} />
      </button>
      <div
        ref={bar}
        className={dragging ? 'am-slider dragging' : 'am-slider'}
        role="slider"
        aria-label={text.appleMusic.volume}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(volume * 100)}
        style={{ '--share': volume } as CSSProperties}
        onPointerDown={(event) => {
          event.currentTarget.setPointerCapture(event.pointerId)
          setDragging(true)
          setVolume(shareAt(bar.current!, event))
        }}
        onPointerMove={(event) => {
          if (dragging) setVolume(shareAt(bar.current!, event))
        }}
        onPointerUp={(event) => {
          if (!dragging) return
          setVolume(shareAt(bar.current!, event), true)
          setDragging(false)
        }}
        onPointerCancel={() => setDragging(false)}
      >
        <span className="am-slider-fill" />
      </div>
    </div>
  )
}

/**
 * 播放進度：左邊已播時間、右邊剩餘時間，中間橫條。
 * 拖動時先預覽位置（時間數字跟隨），放手才真正跳播。
 */
function ProgressBar({ playback }: { playback: Playback }) {
  const now = useNow(playback.playing)
  const bar = useRef<HTMLDivElement>(null)
  const [draggedTo, setDraggedTo] = useState<number | null>(null)

  const length = playback.duration
  const position = draggedTo ?? positionOf(playback, now)
  const share = length > 0 ? position / length : 0
  const remaining = Math.max(0, length - position)

  return (
    <div className="music-progress">
      <span className="music-time">{clock(position)}</span>
      <div
        ref={bar}
        className={`am-slider am-time${draggedTo === null ? '' : ' dragging'}${playback.loading ? ' loading' : ''}`}
        role="slider"
        aria-valuemin={0}
        aria-valuemax={Math.round(length)}
        aria-valuenow={Math.round(position)}
        style={{ '--share': share } as CSSProperties}
        onPointerDown={(event) => {
          if (length <= 0) return
          event.currentTarget.setPointerCapture(event.pointerId)
          setDraggedTo(shareAt(bar.current!, event) * length)
        }}
        onPointerMove={(event) => {
          if (draggedTo !== null) setDraggedTo(shareAt(bar.current!, event) * length)
        }}
        onPointerUp={(event) => {
          if (draggedTo === null) return
          seek(shareAt(bar.current!, event) * length)
          setDraggedTo(null)
        }}
        onPointerCancel={() => setDraggedTo(null)}
      >
        <span className="am-slider-fill" />
      </div>
      <span className="music-time">-{clock(remaining)}</span>
    </div>
  )
}

// ---------------------------------------------------------------------------
// 歌詞與接下來播放
// ---------------------------------------------------------------------------

/**
 * 歌詞佔據封面位置：大字粗體，正在唱的一行最亮，
 * 按一行跳到該處播放；作詞人寫在最後。
 * 載入中、失敗、沒有歌詞各有對應畫面。
 */
function LyricsPane({ playback, track }: { playback: Playback; track: AppleMusicTrack }) {
  const text = useText()
  const asked = useAsked({ ask: 'lyrics', id: track.id })
  const now = useNow(playback.playing)
  const lyrics = asked.answer

  if (asked.failed) {
    return (
      <div className="am-lyrics-box">
        <Failed onRetry={asked.retry} />
      </div>
    )
  }
  if (!lyrics) {
    return (
      <div className="am-lyrics-box">
        <Loading />
      </div>
    )
  }
  if (lyrics.lines.length === 0) {
    return (
      <div className="am-lyrics-box">
        <p className="am-lyrics-none">{text.appleMusic.noLyrics}</p>
      </div>
    )
  }
  return (
    <LyricsLines
      className="am-lyrics"
      lyrics={lyrics}
      position={positionOf(playback, now)}
      onSeek={seek}
      after={
        lyrics.writers?.length ? (
          <small className="am-lyrics-credit">{text.appleMusic.writtenBy(lyrics.writers.join(', '))}</small>
        ) : null
      }
    />
  )
}

/**
 * 接下來播放佔據封面位置：由目前位置往後列出將播的歌，
 * 按一首便跳去播它。標題寫明來源（播放清單名）或泛稱。
 */
function QueuePane({ playback }: { playback: Playback }) {
  const text = useText()
  const upcoming = playback.tracks.slice(playback.index + 1, playback.index + 30)
  return (
    <div className="am-up-next">
      <h3>{playback.context?.name ? text.appleMusic.from(playback.context.name) : text.appleMusic.upNext}</h3>
      {upcoming.length === 0 && <p className="am-empty">{text.appleMusic.empty}</p>}
      {upcoming.map((song, offset) => (
        <button key={`${song.id}:${offset}`} type="button" className="am-song" onClick={() => jumpTo(offset + 1)}>
          <span className="am-song-cover">
            <Cover item={trackCover(song)} />
          </span>
          <span className="am-song-text">
            <span className="am-song-name">{song.name}</span>
            <span className="am-song-by">{song.artist}</span>
          </span>
        </button>
      ))}
    </div>
  )
}

// ---------------------------------------------------------------------------
// 全屏正在播放
// ---------------------------------------------------------------------------

export function NowPlaying() {
  const text = useText()
  const open = useAppleMusic((state) => state.nowPlaying)
  const showQueue = useAppleMusic((state) => state.queue)
  const showLyrics = useAppleMusic((state) => state.lyrics)
  const playback = useAppleMusic((state) => state.playback)
  const signingIn = useAppleMusic((state) => state.signingIn)
  const albumArt = useCabin((state) => state.albumArt)
  const track = currentTrack(playback)
  const cover = albumArt && track ? track.image : null
  // 文字深淺按封面平均色決定，確保壓在封面背景上仍讀得清。
  const ink = useWordsOver(cover, useLook().appearance, NOW_PLAYING_BACKDROPS)

  if (!playback || !track) return null
  const close = () => useAppleMusic.setState({ nowPlaying: false })
  const words = text.appleMusic

  return (
    <div
      className={`am-now ${wordsClass(ink)}${open ? ' open' : ''}`}
      aria-hidden={!open}
      style={{ '--cover': track.color } as CSSProperties}
    >
      <Crossfade value={cover} className="music-backdrop" render={(url) => url && <img src={url} alt="" />} />
      <section className="app-panel music-app am-now-panel" aria-label={words.nowPlaying}>
        <div className="music-layout">
          <HeaderBar showLyrics={showLyrics} showQueue={showQueue} onClose={close} />
          <div className="music-info">
            <TrackHeading track={track} playback={playback} signingIn={signingIn} onClose={close} />
            <TransportControls playing={playback.playing} />
          </div>
          <SidePane showQueue={showQueue} showLyrics={showLyrics} playback={playback} track={track} cover={cover} />
          <ProgressBar key={`progress:${track.id}`} playback={playback} />
          <ExtraControls playback={playback} track={track} />
        </div>
      </section>
    </div>
  )
}
