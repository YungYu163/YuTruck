import { type CSSProperties, type PointerEvent, type ReactNode, useRef, useState } from 'react'
import { useText } from '../../state/text'
import {
  AddGlyph,
  DownGlyph,
  LyricsGlyph,
  NextGlyph,
  PauseGlyph,
  PlayGlyph,
  PreviousGlyph,
  QueueGlyph,
  RepeatGlyph,
  ShuffleGlyph,
  VolumeGlyph,
} from './glyphs'
import { clock, trackCover } from './look'
import { Cover } from './parts'
import {
  currentTrack,
  cycleRepeat,
  jumpTo,
  openView,
  type Playback,
  playOrPause,
  positionOf,
  seek,
  setVolume,
  skip,
  type SpotifyTrack,
  toggleSaved,
  toggleShuffle,
  useAsked,
  useNow,
  useSaved,
  useSpotify,
} from './spotify'
import { LyricsLines } from '../Lyrics'

/**
 * 「正在播放」一組畫面：底部迷你播放器、全屏面板、進度與音量拖桿、歌詞卡、播放佇列。
 *
 * 設計原則（駕駛室優先）：字大、按鈕大、狀態一眼可辨——隨機／循環啟用時
 * 以 on 類別亮起，拖桿在拖動時以 dragging 類別放大。所有 class 名稱、
 * 語言鍵與 CSS 變數（--song／--share／--lyrics-*）都是與 spotify.css
 * 及語言檔的契約，逐一保留；本檔只重組結構，不改行為。
 */

/* ---------- 共用小件 ---------- */

/** 把數值夾在 0–1 之間，拖桿比例計算共用。 */
const clamp01 = (value: number) => Math.min(1, Math.max(0, value))

/** 歌曲主色轉成 CSS 變數，令面板與迷你播放器跟隨封面色調。 */
const songWash = (track: SpotifyTrack) => ({ '--song': track.color }) as CSSProperties

/** 藝人名單以逗號連成一行（迷你播放器與佇列列共用）。 */
const artistLine = (track: SpotifyTrack) => track.artists.map((artist) => artist.name).join(', ')

/**
 * 「加入已按讚歌曲」按鈕：未加入顯示圈中加號，已加入顯示綠勾。
 * 點擊不冒泡，免得在迷你播放器上誤觸打開全屏面板。
 */
function LikeButton({ track, className }: { track: SpotifyTrack; className: string }) {
  const text = useText()
  const liked = useSaved(track.uri, track.saved)
  return (
    <button
      type="button"
      className={liked ? `${className} sp-add added` : `${className} sp-add`}
      aria-label={text.spotify.addToLiked}
      aria-pressed={liked}
      onClick={(event) => {
        event.stopPropagation()
        toggleSaved(track.uri, liked, { added: text.spotify.added, removed: text.spotify.removed })
      }}
    >
      <AddGlyph added={liked} />
    </button>
  )
}

/** 播放／暫停圖示二選一，迷你播放器與全屏面板共用。 */
function PlayPauseIcon({ playing }: { playing: boolean }) {
  return playing ? <PauseGlyph /> : <PlayGlyph />
}

/* ---------- 拖桿（進度與音量共用骨架） ---------- */

/**
 * 拖桿的指標邏輯：按下即捕捉指標並回報位置，移動時持續回報，
 * 放開時以 commit 回報最終位置，取消則只通知結束。
 * 位置一律換算成 0–1 比例，呼叫方再映射到秒數或音量。
 */
function useScrubBar(handlers: { onScrub(share: number): void; onCommit(share: number): void; onCancel(): void }) {
  const bar = useRef<HTMLDivElement>(null)
  const [active, setActive] = useState(false)

  const shareAt = (event: PointerEvent) => {
    const box = bar.current!.getBoundingClientRect()
    return clamp01((event.clientX - box.left) / box.width)
  }

  const pointerProps = {
    onPointerDown(event: PointerEvent<HTMLDivElement>) {
      event.currentTarget.setPointerCapture(event.pointerId)
      setActive(true)
      handlers.onScrub(shareAt(event))
    },
    onPointerMove(event: PointerEvent<HTMLDivElement>) {
      if (active) handlers.onScrub(shareAt(event))
    },
    onPointerUp(event: PointerEvent<HTMLDivElement>) {
      if (!active) return
      handlers.onCommit(shareAt(event))
      setActive(false)
    },
    onPointerCancel() {
      handlers.onCancel()
      setActive(false)
    },
  }

  return { bar, active, pointerProps }
}

/** 拖桿本體：填充段加圓形把手，比例經 --share 變數交給 CSS 繪製。 */
function ScrubBar({
  scrub,
  share,
  label,
  valueNow,
  valueMax,
}: {
  scrub: ReturnType<typeof useScrubBar>
  share: number
  label?: string
  valueNow: number
  valueMax: number
}) {
  return (
    <div
      ref={scrub.bar}
      className={scrub.active ? 'sp-bar dragging' : 'sp-bar'}
      role="slider"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={valueMax}
      aria-valuenow={valueNow}
      style={{ '--share': share } as CSSProperties}
      {...scrub.pointerProps}
    >
      <span className="sp-bar-fill" />
      <span className="sp-bar-knob" />
    </div>
  )
}

/* ---------- 迷你播放器 ---------- */

/**
 * 應用底部迷你播放器：封面、歌名藝人、按讚、播放／暫停，
 * 底部細線顯示進度。點按整條打開全屏「正在播放」；
 * 面板已打開或畫面退到旁邊（aside）時以 away 類別滑走。
 */
export function MiniPlayer({ aside }: { aside: boolean }) {
  const text = useText()
  const playback = useSpotify((state) => state.playback)
  const panelOpen = useSpotify((state) => state.nowPlaying)
  const now = useNow(playback?.playing ?? false)
  const track = currentTrack(playback)
  if (!playback || !track) return null

  const share = track.duration > 0 ? positionOf(playback, now) / track.duration : 0
  return (
    <div
      className={panelOpen || aside ? 'sp-mini away' : 'sp-mini'}
      style={songWash(track)}
      role="button"
      tabIndex={0}
      aria-label={text.spotify.nowPlaying}
      onClick={() => useSpotify.setState({ nowPlaying: true })}
    >
      <Cover key={track.uri} item={trackCover(track)} className="sp-mini-cover" />
      <span className="sp-mini-text">
        <span className="sp-mini-name">{track.name}</span>
        <span className="sp-mini-artists">{artistLine(track)}</span>
      </span>
      <LikeButton track={track} className="sp-mini-button" />
      <button
        type="button"
        className="sp-mini-button sp-mini-play"
        aria-label={playback.playing ? text.pause : text.play}
        onClick={(event) => {
          event.stopPropagation()
          playOrPause()
        }}
      >
        <PlayPauseIcon playing={playback.playing} />
      </button>
      <span className="sp-mini-time" style={{ '--share': share } as CSSProperties} />
    </div>
  )
}

/* ---------- 全屏「正在播放」 ---------- */

/** 面板頂列工具切換鈕（歌詞／佇列）：啟用時亮起，兩者互斥由呼叫方保證。 */
function PanelToggle({
  on,
  label,
  onToggle,
  children,
}: {
  on: boolean
  label: string
  onToggle(): void
  children: ReactNode
}) {
  return (
    <button
      type="button"
      className={on ? 'sp-icon-button sp-toggle on' : 'sp-icon-button sp-toggle'}
      aria-label={label}
      aria-pressed={on}
      onClick={onToggle}
    >
      {children}
    </button>
  )
}

/** 播放控制列的單顆按鈕：big 為上一首／下一首，toggle 為隨機／循環。 */
function ControlButton({
  variant,
  on = false,
  label,
  pressed,
  onPress,
  children,
}: {
  variant: 'toggle' | 'big' | 'play'
  on?: boolean
  label: string
  pressed?: boolean
  onPress(): void
  children: ReactNode
}) {
  const className =
    variant === 'play'
      ? 'sp-control sp-now-play'
      : variant === 'big'
        ? 'sp-control big'
        : on
          ? 'sp-control sp-toggle on'
          : 'sp-control sp-toggle'
  return (
    <button type="button" className={className} aria-label={label} aria-pressed={pressed} onClick={onPress}>
      {children}
    </button>
  )
}

/** 藝人名逐個可點：點按先收起面板，再跳到該藝人頁。 */
function ArtistLinks({ track, onArtist }: { track: SpotifyTrack; onArtist(uri: string): void }) {
  return (
    <span className="sp-now-artists">
      {track.artists.map((artist, index) => (
        <span key={artist.uri}>
          {index > 0 && ', '}
          <button type="button" onClick={() => onArtist(artist.uri)}>
            {artist.name}
          </button>
        </span>
      ))}
    </span>
  )
}

/**
 * 全屏「正在播放」面板，覆蓋整個應用並以歌曲主色渲染。
 * 左側（藝術區）三態互斥：封面／歌詞卡／播放佇列；右側為歌名藝人、
 * 按讚、進度、五顆控制鈕，以及裝置支援時的音量拖桿。
 * 封面依切歌方向（direction）決定滑入方向。
 */
export function NowPlaying() {
  const text = useText()
  const open = useSpotify((state) => state.nowPlaying)
  const showQueue = useSpotify((state) => state.queue)
  const showLyrics = useSpotify((state) => state.lyrics)
  const playback = useSpotify((state) => state.playback)
  const track = currentTrack(playback)
  if (!playback || !track) return null

  const close = () => useSpotify.setState({ nowPlaying: false })
  const goToArtist = (uri: string) => {
    close()
    openView({ kind: 'artist', uri })
  }

  return (
    <div className={open ? 'sp-now open' : 'sp-now'} style={songWash(track)} aria-hidden={!open}>
      <div className="sp-now-head">
        <button type="button" className="sp-icon-button" aria-label={text.spotify.close} onClick={close}>
          <DownGlyph />
        </button>
        {/* 播放來源：由其他裝置開始播放時未知，留空不顯示。 */}
        <div className="sp-now-from">
          {playback.context && (
            <>
              <span>{text.spotify.playingFrom[playback.context.kind]}</span>
              <b>{playback.context.name}</b>
            </>
          )}
        </div>
        <div className="sp-now-tools">
          <PanelToggle
            on={showLyrics}
            label={text.spotify.lyrics}
            onToggle={() => useSpotify.setState({ lyrics: !showLyrics, queue: false })}
          >
            <LyricsGlyph />
          </PanelToggle>
          <PanelToggle
            on={showQueue}
            label={text.spotify.queue}
            onToggle={() => useSpotify.setState({ queue: !showQueue, lyrics: false })}
          >
            <QueueGlyph />
          </PanelToggle>
        </div>
      </div>

      <div className="sp-now-body">
        <div className="sp-now-art">
          {showQueue ? (
            <Queue playback={playback} />
          ) : showLyrics ? (
            <Words key={track.uri} playback={playback} track={track} />
          ) : (
            <Cover
              key={track.uri}
              item={trackCover(track)}
              className={playback.direction === 1 ? 'sp-now-cover from-right' : 'sp-now-cover from-left'}
            />
          )}
        </div>

        <div className="sp-now-side">
          <div className="sp-now-names">
            <div className="sp-now-text">
              <span key={track.uri} className="sp-now-name">
                {track.name}
              </span>
              <ArtistLinks track={track} onArtist={goToArtist} />
            </div>
            <LikeButton track={track} className="sp-now-like" />
          </div>

          <Progress playback={playback} track={track} />

          <div className="sp-controls">
            <ControlButton
              variant="toggle"
              on={playback.shuffle}
              label={text.spotify.shuffle}
              pressed={playback.shuffle}
              onPress={toggleShuffle}
            >
              <ShuffleGlyph />
            </ControlButton>
            <ControlButton variant="big" label={text.spotify.previous} onPress={() => skip(-1)}>
              <PreviousGlyph />
            </ControlButton>
            <ControlButton
              variant="play"
              label={playback.playing ? text.pause : text.play}
              onPress={() => playOrPause()}
            >
              <PlayPauseIcon playing={playback.playing} />
            </ControlButton>
            <ControlButton variant="big" label={text.spotify.next} onPress={() => skip(1)}>
              <NextGlyph />
            </ControlButton>
            <ControlButton
              variant="toggle"
              on={playback.repeat !== 'off'}
              label={text.spotify.repeat}
              pressed={playback.repeat !== 'off'}
              onPress={cycleRepeat}
            >
              <RepeatGlyph one={playback.repeat === 'one'} />
            </ControlButton>
          </div>

          {playback.volume !== null && <Volume volume={playback.volume} />}
        </div>
      </div>
    </div>
  )
}

/* ---------- 進度與音量 ---------- */

/**
 * 歌曲進度：拖動時先預覽位置（時間數字跟隨），放開才真正跳播；
 * 取消拖動則回到實際播放位置，不發出跳播指令。
 */
function Progress({ playback, track }: { playback: Playback; track: SpotifyTrack }) {
  const now = useNow(playback.playing)
  const [preview, setPreview] = useState<number | null>(null)
  const scrub = useScrubBar({
    onScrub: (share) => setPreview(share * track.duration),
    onCommit: (share) => {
      seek(share * track.duration)
      setPreview(null)
    },
    onCancel: () => setPreview(null),
  })

  const position = preview ?? positionOf(playback, now)
  const share = track.duration > 0 ? position / track.duration : 0
  return (
    <div className="sp-progress">
      <ScrubBar scrub={scrub} share={share} valueNow={Math.round(position)} valueMax={track.duration} />
      <div className="sp-times">
        <span>{clock(position)}</span>
        <span>{clock(track.duration)}</span>
      </div>
    </div>
  )
}

/**
 * 播放裝置音量：拖動即時跟隨、放開確認；點喇叭靜音，再點回復靜音前音量
 * （從未調過則回復一半）。音量為 null 的裝置在上層已隱藏本列。
 */
function Volume({ volume }: { volume: number }) {
  const text = useText()
  const levelBeforeMute = useRef(volume || 0.5)
  const scrub = useScrubBar({
    onScrub: (share) => setVolume(share),
    onCommit: (share) => setVolume(share, true),
    onCancel: () => {},
  })

  const toggleMute = () => {
    if (volume > 0) levelBeforeMute.current = volume
    setVolume(volume > 0 ? 0 : levelBeforeMute.current, true)
  }

  return (
    <div className="sp-volume">
      <button
        type="button"
        className="sp-icon-button"
        aria-label={volume === 0 ? text.spotify.unmute : text.spotify.mute}
        onClick={toggleMute}
      >
        <VolumeGlyph volume={volume} />
      </button>
      <ScrubBar
        scrub={scrub}
        share={volume}
        label={text.spotify.volume}
        valueNow={Math.round(volume * 100)}
        valueMax={100}
      />
    </div>
  )
}

/* ---------- 歌詞卡 ---------- */

/**
 * 歌詞卡，佔據封面位置，配色採用歌詞服務為該曲提供的三色
 * （底色／未唱／已唱），經 CSS 變數注入。四態：載入失敗可重試、
 * 載入中、無歌詞、正常逐行顯示（點行跳播該句）。
 */
function Words({ playback, track }: { playback: Playback; track: SpotifyTrack }) {
  const text = useText()
  const asked = useAsked({ ask: 'lyrics', uri: track.uri })
  const now = useNow(playback.playing)
  const lyrics = asked.answer

  const palette = lyrics?.colors
    ? ({
        '--lyrics-back': lyrics.colors.background,
        '--lyrics-text': lyrics.colors.text,
        '--lyrics-lit': lyrics.colors.highlight,
      } as CSSProperties)
    : undefined

  return (
    <div className="sp-lyrics-card" style={palette}>
      {asked.failed ? (
        <div className="sp-lyrics-note">
          <p>{text.spotify.failed}</p>
          <button type="button" className="sp-pill white small" onClick={asked.retry}>
            {text.spotify.tryAgain}
          </button>
        </div>
      ) : !lyrics ? (
        <div className="sp-lyrics-wait" role="progressbar" />
      ) : lyrics.lines.length === 0 ? (
        <div className="sp-lyrics-note">
          <p>{text.spotify.noLyrics}</p>
        </div>
      ) : (
        <LyricsLines
          className="sp-lyrics"
          lyrics={lyrics}
          position={positionOf(playback, now)}
          onSeek={seek}
          before={!lyrics.synced && <p className="sp-lyrics-unsynced">{text.spotify.notSynced}</p>}
          after={lyrics.provider ? <small>{text.spotify.lyricsFrom(lyrics.provider)}</small> : null}
        />
      )}
    </div>
  )
}

/* ---------- 播放佇列 ---------- */

/** 佇列單列：目前歌曲高亮且不可點，其餘點按即跳播至該首。 */
function QueueRow({ track, current = false, onPlay }: { track: SpotifyTrack; current?: boolean; onPlay?(): void }) {
  return (
    <button
      type="button"
      className={current ? 'sp-queue-row sp-current' : 'sp-queue-row'}
      onClick={onPlay}
      disabled={current}
    >
      <Cover item={trackCover(track)} />
      <span className="sp-track-text">
        <span className="sp-track-name">{track.name}</span>
        <span className="sp-track-artists">{artistLine(track)}</span>
      </span>
    </button>
  )
}

/**
 * 播放佇列，佔據封面位置：先列目前歌曲，再列其後最多 11 首；
 * 第二段標題在已知播放來源時點名來源，否則用通用「接下來」。
 */
function Queue({ playback }: { playback: Playback }) {
  const text = useText()
  const track = currentTrack(playback)!
  const upcoming = playback.tracks.slice(playback.index + 1, playback.index + 12)
  return (
    <div className="sp-queue">
      <h3>{text.spotify.nowPlaying}</h3>
      <QueueRow track={track} current />
      {upcoming.length > 0 && (
        <h3>{playback.context?.name ? text.spotify.nextFrom(playback.context.name) : text.spotify.nextUp}</h3>
      )}
      {upcoming.map((song, offset) => (
        <QueueRow key={`${song.uri}:${offset}`} track={song} onPlay={() => jumpTo(offset + 1)} />
      ))}
    </div>
  )
}
