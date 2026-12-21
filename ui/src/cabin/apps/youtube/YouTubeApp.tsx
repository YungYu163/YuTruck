// YestPlay 的 YouTube 主畫面：搜尋欄在頂，內容分層疊放。
// 首頁墊底，搜尋結果／頻道／播放清單逐頁蓋上去，輸入時建議清單再蓋一層；
// 下層不卸載，返回時清單與捲動位置原封不動。點任何影片交給全螢幕播放器。
// 版面尺寸（大字、大按鈕）全由 youtube.css 決定，本檔只負責結構與行為，
// class 名稱與語言鍵沿用既有約定，不新增。

import { useCallback, useEffect, useReducer, useRef, useState, type ReactNode } from 'react'
import {
  isInHost,
  type YouTubeAnswer,
  type YouTubeChannel,
  type YouTubePlaylist,
  type YouTubeVideo,
} from '../../../shared/host'
import { SearchGlyph } from '../../keyboard/glyphs'
import { useKeyboard } from '../../keyboard/store'
import { TextField } from '../../keyboard/TextField'
import { googleLanguage, useText } from '../../state/text'
import {
  BackGlyph,
  CloseGlyph,
  FillGlyph,
  HistoryGlyph,
  PauseGlyph,
  PersonGlyph,
  PlayGlyph,
  QueueGlyph,
} from './glyphs'
import {
  ask,
  clearSearches,
  clearWatched,
  command,
  forgetSearch,
  goBack,
  type KnownPlaylist,
  openChannel,
  openPlaylist,
  openResults,
  play,
  type Question,
  type SearchFilter,
  rememberSearch,
  reopenPlayer,
  setLanguage,
  signIn,
  signOut,
  stopVideo,
  useYouTube,
  type View,
  type Watched,
} from './youtube'
import { VideoHole } from './VideoHole'
import './youtube.css'

/** 搜尋欄在鍵盤系統裡的身分，用來判斷玩家是否正在打字。 */
const SEARCH_FIELD = 'youtube-search'

type ChannelView = Extract<View, { kind: 'channel' }>

/** 把有值的片段以中點串成一行副資訊（頻道 · 觀看次數 · 時間之類）。 */
function metaLine(...parts: (string | undefined | null)[]): string {
  return parts.filter(Boolean).join(' · ')
}

/** 沒有頭像時顯示的代表字母。 */
function initialOf(name: string): string {
  return name.slice(0, 1).toLocaleUpperCase()
}

// ---------------------------------------------------------------------------
// 基本零件：縮圖、頭像、頻道入口、標籤按鈕
// ---------------------------------------------------------------------------

/**
 * 影片縮圖：圖本身、右下角的時長（直播則顯示直播標籤），
 * 以及繼續觀看用的已看進度條。播放器那邊也共用這一個。
 */
export function Thumbnail({ video, progress = 0 }: { video: YouTubeVideo; progress?: number }) {
  const text = useText()
  const badge = video.live ? (
    <span className="yt-badge live">{text.youtube.live}</span>
  ) : video.duration ? (
    <span className="yt-badge">{video.duration}</span>
  ) : null
  return (
    <span className="yt-thumb">
      {video.thumbnail ? <img src={video.thumbnail} alt="" loading="lazy" /> : <span className="yt-thumb-blank" />}
      {badge}
      {progress > 0 && <span className="yt-progress" style={{ width: `${Math.min(100, progress * 100)}%` }} />}
    </span>
  )
}

/** 圓形頭像；沒有圖片時以名稱首字代替。影片與頻道共用。 */
function RoundPicture({ name, avatar, large = false }: { name: string; avatar?: string | null; large?: boolean }) {
  const base = large ? 'yt-avatar large' : 'yt-avatar'
  if (avatar) return <img className={base} src={avatar} alt="" loading="lazy" />
  return <span className={`${base} blank`}>{initialOf(name)}</span>
}

/**
 * 影片／播放清單所屬頻道的入口：點下去開頻道頁，且不觸發外層的播放。
 * 沒有頻道編號時只是普通文字，不假裝可點。
 */
function ChannelJump({
  channel,
  channelId,
  avatar,
  className,
  children,
}: {
  channel: string
  channelId?: string
  avatar?: string | null
  className?: string
  children: ReactNode
}) {
  if (!channelId) return <span className={className}>{children}</span>
  return (
    <button
      type="button"
      className={className ? `yt-channel-link ${className}` : 'yt-channel-link'}
      onClick={(event) => {
        event.stopPropagation()
        openChannel({ channel: channelId, name: channel, avatar: avatar ?? null })
      }}
    >
      {children}
    </button>
  )
}

/** 橫向標籤按鈕：可選的目前狀態（aria-pressed）與點擊動作。 */
function Chip({ label, active, onClick }: { label: string; active?: boolean; onClick(): void }) {
  return (
    <button
      type="button"
      className={active ? 'yt-chip on' : 'yt-chip'}
      aria-pressed={active === undefined ? undefined : active}
      onClick={onClick}
    >
      {label}
    </button>
  )
}

/** 播放清單封面：首支影片縮圖疊在牌堆上，右下角標出影片數量。 */
function PlaylistCover({ playlist }: { playlist: KnownPlaylist }) {
  return (
    <span className="yt-stack">
      <span className="yt-thumb">
        {playlist.thumbnail ? (
          <img src={playlist.thumbnail} alt="" loading="lazy" />
        ) : (
          <span className="yt-thumb-blank" />
        )}
        {playlist.count && (
          <span className="yt-badge yt-count">
            <QueueGlyph />
            {playlist.count}
          </span>
        )}
      </span>
    </span>
  )
}

/** 搜尋結果裡的一張播放清單列：點下去開播放清單頁。 */
function PlaylistRow({ playlist }: { playlist: YouTubePlaylist }) {
  const text = useText()
  return (
    <div role="button" tabIndex={0} className="yt-row" onClick={() => openPlaylist(playlist)}>
      <PlaylistCover playlist={playlist} />
      <span className="yt-row-text">
        <span className="yt-title">{playlist.title}</span>
        <span className="yt-sub">{text.youtube.playlist}</span>
        {playlist.channel && (
          <ChannelJump channel={playlist.channel} channelId={playlist.channelId} className="yt-channel">
            {playlist.channel}
          </ChannelJump>
        )}
      </span>
    </div>
  )
}

// ---------------------------------------------------------------------------
// 影片清單引擎：首頁動態、搜尋結果、頻道、播放清單共用
// ---------------------------------------------------------------------------

type PlacedPlaylist = YouTubePlaylist & { at: number }

interface ListState {
  videos: YouTubeVideo[]
  playlists: PlacedPlaylist[]
  channels: YouTubeChannel[]
  more: string | null
  status: 'loading' | 'done' | 'failed'
}

type ListAction = { type: 'asking' } | { type: 'failed' } | { type: 'answered'; answer: YouTubeAnswer }

const EMPTY_LIST: ListState = { videos: [], playlists: [], channels: [], more: null, status: 'loading' }

/**
 * 把新一頁答案併入清單：影片去重（YouTube 跨頁可能重複列出同一支），
 * 播放清單記下它在影片序列中的位置，頻道直接累積在頂部。
 */
function mergeAnswer(state: ListState, action: ListAction): ListState {
  switch (action.type) {
    case 'asking':
      return { ...state, status: 'loading' }
    case 'failed':
      return { ...state, status: 'failed' }
    case 'answered': {
      const { answer } = action
      const seenVideos = new Set(state.videos.map((v) => v.video))
      const freshVideos = (answer.videos ?? []).filter((v) => !seenVideos.has(v.video))
      const freshPlaylists = (answer.playlists ?? [])
        .filter((p) => !state.playlists.some((had) => had.playlist === p.playlist))
        .map((p) => ({ ...p, at: state.videos.length + Math.min(p.after, freshVideos.length) }))
      return {
        videos: [...state.videos, ...freshVideos],
        playlists: [...state.playlists, ...freshPlaylists],
        channels: answer.channels?.length ? [...state.channels, ...answer.channels] : state.channels,
        more: answer.more ?? null,
        status: 'done',
      }
    }
  }
}

/** 載入中的骨架：先佔好卡片／列的形狀，避免內容到達時版面跳動。 */
function Skeletons({ layout, count }: { layout: 'rows' | 'grid'; count: number }) {
  return (
    <>
      {Array.from({ length: count }, (_, index) =>
        layout === 'grid' ? (
          <div key={index} className="yt-card yt-feed-card yt-skeleton" role="progressbar">
            <span className="yt-thumb" />
            <span className="yt-meta">
              <span className="yt-avatar" />
              <span className="yt-meta-text">
                <span className="yt-skeleton-line" />
                <span className="yt-skeleton-line short" />
              </span>
            </span>
          </div>
        ) : (
          <div key={index} className="yt-row yt-skeleton" role="progressbar">
            <span className="yt-thumb" />
            <span className="yt-row-text">
              <span className="yt-skeleton-line" />
              <span className="yt-skeleton-line short" />
              <span className="yt-channel">
                <span className="yt-avatar" />
                <span className="yt-skeleton-line shorter" />
              </span>
            </span>
          </div>
        ),
      )}
    </>
  )
}

/** 網格佈局的一張影片卡：縮圖在上，頻道頭像與標題在下。 */
function VideoCard({ video, onPlay }: { video: YouTubeVideo; onPlay(video: YouTubeVideo): void }) {
  return (
    <div role="button" tabIndex={0} className="yt-card yt-feed-card" onClick={() => onPlay(video)}>
      <Thumbnail video={video} />
      <span className="yt-meta">
        <ChannelJump channel={video.channel} channelId={video.channelId} avatar={video.avatar}>
          <RoundPicture name={video.channel} avatar={video.avatar} />
        </ChannelJump>
        <span className="yt-meta-text">
          <span className="yt-title">{video.title}</span>
          <span className="yt-sub">{metaLine(video.channel, video.views, video.age)}</span>
        </span>
      </span>
    </div>
  )
}

/** 列式佈局的一支影片：縮圖在左，標題與頻道在右。 */
function VideoRow({ video, onPlay }: { video: YouTubeVideo; onPlay(video: YouTubeVideo): void }) {
  return (
    <div role="button" tabIndex={0} className="yt-row" onClick={() => onPlay(video)}>
      <Thumbnail video={video} />
      <span className="yt-row-text">
        <span className="yt-title">{video.title}</span>
        <span className="yt-sub">{metaLine(video.views, video.age)}</span>
        <ChannelJump channel={video.channel} channelId={video.channelId} avatar={video.avatar} className="yt-channel">
          <RoundPicture name={video.channel} avatar={video.avatar} />
          {video.channel}
        </ChannelJump>
      </span>
    </div>
  )
}

/**
 * 可捲動的影片清單：掛載時問第一頁，捲近底部自動問下一頁。
 * question 以 more 是否為 null 區分首頁與續頁；換問題要換 key 重新掛載，
 * 清單只認自己出生時的那條問題。header 跟著一起捲，onAnswer 旁聽每頁答案
 * （頻道／播放清單頁靠它更新頁首），onPlay 決定點片時怎麼播（預設單支播放）。
 */
function VideoList({
  question,
  layout,
  header,
  onAnswer,
  onPlay = (video) => play(video),
}: {
  question(more: string | null): Question
  layout: 'rows' | 'grid'
  header?: ReactNode
  onAnswer?(answer: YouTubeAnswer): void
  onPlay?(video: YouTubeVideo): void
}) {
  const text = useText()
  const [list, dispatch] = useReducer(mergeAnswer, EMPTY_LIST)
  const { videos, playlists, channels, more, status } = list

  // 出生時的問題與旁聽者固定下來；busy 防止捲動連續觸發重複請求。
  const born = useRef({ question, onAnswer })
  const busy = useRef(false)
  const load = useCallback((next: string | null) => {
    if (busy.current) return
    busy.current = true
    dispatch({ type: 'asking' })
    ask(born.current.question(next)).then((answer) => {
      busy.current = false
      if (answer.failed) {
        dispatch({ type: 'failed' })
        return
      }
      born.current.onAnswer?.(answer)
      dispatch({ type: 'answered', answer })
    })
  }, [])
  useEffect(() => load(null), [load])

  const onScroll = (event: React.UIEvent<HTMLDivElement>) => {
    const el = event.currentTarget
    const nearEnd = el.scrollTop + el.clientHeight > el.scrollHeight - el.clientHeight * 0.8
    if (more && status === 'done' && nearEnd) load(more)
  }

  // 播放清單按記錄的位置插回影片序列；排在最後的補在尾端。
  const entries: ReactNode[] = []
  videos.forEach((video, index) => {
    for (const p of playlists.filter((placed) => placed.at === index)) {
      entries.push(<PlaylistRow key={p.playlist} playlist={p} />)
    }
    entries.push(
      layout === 'grid' ? (
        <VideoCard key={video.video} video={video} onPlay={onPlay} />
      ) : (
        <VideoRow key={video.video} video={video} onPlay={onPlay} />
      ),
    )
  })
  for (const p of playlists.filter((placed) => placed.at >= videos.length)) {
    entries.push(<PlaylistRow key={p.playlist} playlist={p} />)
  }

  const nothingFound = status === 'done' && videos.length === 0 && channels.length === 0 && playlists.length === 0
  const skeletonCount = videos.length > 0 ? 2 : layout === 'grid' ? 6 : 5

  return (
    <div className={layout === 'grid' ? 'yt-scroll yt-grid' : 'yt-scroll yt-results'} onScroll={onScroll}>
      {header}
      {channels.map((channel) => (
        <button key={channel.channel} type="button" className="yt-channel-row" onClick={() => openChannel(channel)}>
          <span className="yt-channel-row-picture">
            <RoundPicture name={channel.name} avatar={channel.avatar} large />
          </span>
          <span className="yt-row-text">
            <span className="yt-title">{channel.name}</span>
            <span className="yt-sub">{metaLine(channel.handle, channel.subscribers)}</span>
          </span>
        </button>
      ))}
      {entries}
      {status === 'loading' && <Skeletons layout={layout} count={skeletonCount} />}
      {nothingFound && <p className="yt-note">{text.youtube.noResults}</p>}
      {status === 'failed' && (
        <p className="yt-note">
          {text.youtube.failed}{' '}
          <button type="button" className="yt-chip" onClick={() => load(videos.length ? more : null)}>
            {text.youtube.tryAgain}
          </button>
        </p>
      )}
    </div>
  )
}

// ---------------------------------------------------------------------------
// 蓋在首頁上的頁面：搜尋結果、播放清單、頻道
// ---------------------------------------------------------------------------

/** 搜尋結果：頂部三個篩選標籤（全部／頻道／播放清單），下接列式清單。 */
function ResultsPage({ query, filter }: { query: string; filter: SearchFilter }) {
  const text = useText()
  const filters: { filter: SearchFilter; label: string }[] = [
    { filter: 'all', label: text.youtube.all },
    { filter: 'channels', label: text.youtube.channels },
    { filter: 'playlists', label: text.youtube.playlists },
  ]
  return (
    <>
      <div className="yt-chips">
        {filters.map((chip) => (
          <Chip
            key={chip.filter}
            label={chip.label}
            active={filter === chip.filter}
            onClick={() => filter !== chip.filter && openResults(query, chip.filter)}
          />
        ))}
      </div>
      <VideoList
        layout="rows"
        question={(more) => {
          const asked: Question = more ? { action: 'search', query, more } : { action: 'search', query }
          return filter === 'all' ? asked : { ...asked, filter }
        }}
      />
    </>
  )
}

/**
 * 播放清單頁：封面、標題、所屬頻道與統計，連「全部播放」；
 * 下接依序排列的影片。從任何一支點下去，整張清單成為播放佇列往後播。
 */
function PlaylistPage({ playlist: known }: { playlist: KnownPlaylist }) {
  const text = useText()
  const [playlist, setPlaylist] = useState<KnownPlaylist>(known)
  // 已載入的影片與續頁憑證，就是點片時交給播放器的佇列內容。
  const [loaded, setLoaded] = useState<{ videos: YouTubeVideo[]; more: string | null }>({
    videos: [],
    more: null,
  })
  const playFrom = (video: YouTubeVideo) =>
    play(video, true, { playlist: known.playlist, title: playlist.title, videos: loaded.videos, more: loaded.more })

  return (
    <VideoList
      layout="rows"
      header={
        <div className="yt-playlist-head">
          <PlaylistCover playlist={playlist} />
          <div className="yt-playlist-text">
            <h2>{playlist.title}</h2>
            {playlist.channel && (
              <ChannelJump channel={playlist.channel} channelId={playlist.channelId} className="yt-channel">
                {playlist.channel}
              </ChannelJump>
            )}
            <span className="yt-sub">{metaLine(playlist.count, playlist.views)}</span>
            <button
              type="button"
              className="yt-play-all"
              disabled={loaded.videos.length === 0}
              onClick={() => playFrom(loaded.videos[0])}
            >
              <PlayGlyph />
              {text.youtube.playAll}
            </button>
          </div>
        </div>
      }
      onAnswer={(answer) => {
        if (answer.playlist) setPlaylist(answer.playlist)
        setLoaded((before) => {
          const seen = new Set(before.videos.map((v) => v.video))
          const added = (answer.videos ?? []).filter((v) => !seen.has(v.video))
          return { videos: [...before.videos, ...added], more: answer.more ?? null }
        })
      }}
      onPlay={playFrom}
      question={(more) =>
        more ? { action: 'playlist', playlist: known.playlist, more } : { action: 'playlist', playlist: known.playlist }
      }
    />
  )
}

/** 訂閱按鈕：先樂觀切換外觀，YouTube 拒絕時才退回原狀；請求期間停用防連點。 */
function SubscribeButton({
  channel,
  subscribed,
  onChange,
}: {
  channel: string
  subscribed: boolean
  onChange(subscribed: boolean): void
}) {
  const text = useText()
  const [asking, setAsking] = useState(false)
  const toggle = () => {
    const on = !subscribed
    onChange(on)
    setAsking(true)
    ask({ action: 'subscribe', channel, on }).then((answer) => {
      setAsking(false)
      if (answer.failed) onChange(!on)
    })
  }
  return (
    <button
      type="button"
      className={subscribed ? 'yt-subscribe subscribed' : 'yt-subscribe'}
      aria-pressed={subscribed}
      disabled={asking}
      onClick={toggle}
    >
      {subscribed ? text.youtube.subscribed : text.youtube.subscribe}
    </button>
  )
}

/** 頻道頁：橫幅、頭像、名稱與統計，連訂閱按鈕；下接網格影片。 */
function ChannelPage({ channel: known }: { channel: ChannelView['channel'] }) {
  const [channel, setChannel] = useState<Partial<YouTubeChannel> & { name: string }>(known)
  return (
    <VideoList
      layout="grid"
      header={
        <div className="yt-channel-head">
          {channel.banner && <img className="yt-banner" src={channel.banner} alt="" />}
          <div className="yt-channel-who">
            <RoundPicture name={channel.name} avatar={channel.avatar} large />
            <div className="yt-channel-text">
              <h2>{channel.name}</h2>
              <span className="yt-sub">{metaLine(channel.handle, channel.subscribers, channel.videos)}</span>
            </div>
            {typeof channel.subscribed === 'boolean' && (
              <SubscribeButton
                channel={known.channel}
                subscribed={channel.subscribed}
                onChange={(subscribed) => setChannel((before) => ({ ...before, subscribed }))}
              />
            )}
          </div>
        </div>
      }
      onAnswer={(answer) => {
        if (answer.channel) setChannel(answer.channel)
      }}
      question={(more) =>
        more ? { action: 'channel', channel: known.channel, more } : { action: 'channel', channel: known.channel }
      }
    />
  )
}

/** 依頁面種類分派到對應頁面元件。 */
function Page({ view }: { view: View }) {
  switch (view.kind) {
    case 'results':
      return <ResultsPage query={view.query} filter={view.filter} />
    case 'channel':
      return <ChannelPage channel={view.channel} />
    case 'playlist':
      return <PlaylistPage playlist={view.playlist} />
  }
}

// ---------------------------------------------------------------------------
// 首頁：已登入看 YouTube 動態，未登入看本機紀錄
// ---------------------------------------------------------------------------

/** 區段標題列：標題加一個清除本機紀錄的按鈕。 */
function SectionTitle({ title, onClear }: { title: string; onClear(): void }) {
  const text = useText()
  return (
    <div className="yt-section-title">
      <h3 className="yt-section">{title}</h3>
      <button type="button" className="yt-clear" onClick={onClear}>
        {text.youtube.clear}
      </button>
    </div>
  )
}

/** 繼續觀看貨架上的一張卡：縮圖帶已看進度，點下去接著播。 */
function ShelfCard({ watched }: { watched: Watched }) {
  const { video, time, duration } = watched
  return (
    <button type="button" className="yt-card" onClick={() => play(video)}>
      <Thumbnail video={video} progress={duration > 0 ? time / duration : 0} />
      <span className="yt-title">{video.title}</span>
      <span className="yt-sub">{video.channel}</span>
    </button>
  )
}

/** 已登入首頁：首頁推薦與訂閱內容兩個標籤切換，其餘標籤各自觸發搜尋。 */
function SignedInHome({ onSearch }: { onSearch(query: string): void }) {
  const text = useText()
  const [feed, setFeed] = useState<'home' | 'subscriptions'>('home')
  return (
    <>
      <div className="yt-chips">
        <Chip label={text.youtube.home} active={feed === 'home'} onClick={() => setFeed('home')} />
        <Chip
          label={text.youtube.subscriptions}
          active={feed === 'subscriptions'}
          onClick={() => setFeed('subscriptions')}
        />
        {text.youtube.chips.map((chip) => (
          <Chip key={chip.label} label={chip.label} onClick={() => onSearch(chip.query)} />
        ))}
      </div>
      <VideoList
        key={feed}
        layout="grid"
        question={(more) => (more ? { action: 'feed', which: feed, more } : { action: 'feed', which: feed })}
      />
    </>
  )
}

/** 未登入首頁：搜尋標籤、本機看過的影片與搜尋過的字詞。 */
function LocalHome({ onSearch }: { onSearch(query: string): void }) {
  const text = useText()
  const watched = useYouTube((store) => store.watched)
  const searches = useYouTube((store) => store.searches)
  const empty = watched.length === 0 && searches.length === 0
  return (
    <div className="yt-scroll yt-home">
      <div className="yt-chips">
        {text.youtube.chips.map((chip) => (
          <Chip key={chip.label} label={chip.label} onClick={() => onSearch(chip.query)} />
        ))}
      </div>
      {empty && <p className="yt-start">{text.youtube.start}</p>}
      {watched.length > 0 && (
        <section>
          <SectionTitle title={text.youtube.continueWatching} onClear={clearWatched} />
          <div className="yt-shelf">
            {watched.slice(0, 12).map((w) => (
              <ShelfCard key={w.video.video} watched={w} />
            ))}
          </div>
        </section>
      )}
      {searches.length > 0 && (
        <section>
          <SectionTitle title={text.youtube.recentSearches} onClear={clearSearches} />
          <div className="yt-chips wrap">
            {searches.map((s) => (
              <span key={s} className="yt-chip yt-recent">
                <button type="button" className="yt-chip-search" onClick={() => onSearch(s)}>
                  <HistoryGlyph />
                  {s}
                </button>
                <button
                  type="button"
                  className="yt-chip-forget"
                  aria-label={text.youtube.forget}
                  onClick={() => forgetSearch(s)}
                >
                  <CloseGlyph />
                </button>
              </span>
            ))}
          </div>
        </section>
      )}
    </div>
  )
}

function Home({ onSearch }: { onSearch(query: string): void }) {
  const signedIn = useYouTube((store) => store.account?.signedIn ?? false)
  return signedIn ? <SignedInHome onSearch={onSearch} /> : <LocalHome onSearch={onSearch} />
}

// ---------------------------------------------------------------------------
// 輸入中的搜尋建議
// ---------------------------------------------------------------------------

/**
 * 打字時的建議清單：本機搜尋紀錄中吻合的排前面，YouTube 的建議接在後面，
 * 合計最多七列。已輸入的部分以正常字重顯示，其餘加粗；每列右邊的箭頭
 * 把整句填回搜尋欄繼續改，不直接搜尋。
 */
function Suggestions({
  query,
  onSearch,
  onFill,
}: {
  query: string
  onSearch(q: string): void
  onFill(q: string): void
}) {
  const text = useText()
  const searches = useYouTube((store) => store.searches)
  const [remote, setRemote] = useState<{ query: string; list: string[] }>({ query: '', list: [] })

  // 停頓一下才向 YouTube 問建議，避免每按一鍵就發請求；舊請求的回覆直接丟棄。
  useEffect(() => {
    if (!query.trim()) return
    let alive = true
    const timer = setTimeout(() => {
      ask({ action: 'suggest', query }).then((answer) => {
        if (alive) setRemote({ query, list: answer.suggestions ?? [] })
      })
    }, 150)
    return () => {
      alive = false
      clearTimeout(timer)
    }
  }, [query])

  const typed = query.trim().toLocaleLowerCase()
  const past = (typed ? searches.filter((s) => s.toLocaleLowerCase().startsWith(typed)) : searches).slice(0, 4)
  const fresh = (typed && remote.query.trim() ? remote.list : []).filter(
    (s) => !past.some((p) => p.toLocaleLowerCase() === s.toLocaleLowerCase()),
  )
  const rows = [...past.map((s) => ({ s, past: true })), ...fresh.map((s) => ({ s, past: false }))].slice(0, 7)

  return (
    <div className="yt-scroll yt-suggestions">
      {!typed && past.length > 0 && <SectionTitle title={text.youtube.recentSearches} onClear={clearSearches} />}
      {rows.map(({ s, past: isPast }) => (
        <div key={`${isPast}:${s}`} className="yt-suggestion">
          <button type="button" className="yt-suggestion-search" onClick={() => onSearch(s)}>
            {isPast ? <HistoryGlyph /> : <SearchGlyph />}
            <span>
              {s.toLocaleLowerCase().startsWith(typed) ? (
                <>
                  {s.slice(0, typed.length)}
                  <b>{s.slice(typed.length)}</b>
                </>
              ) : (
                <b>{s}</b>
              )}
            </span>
          </button>
          <button
            type="button"
            className="yt-suggestion-fill"
            aria-label={text.youtube.fill}
            onClick={() => onFill(`${s} `)}
          >
            <FillGlyph />
          </button>
        </div>
      ))}
    </div>
  )
}

// ---------------------------------------------------------------------------
// 頂欄周邊：帳戶、登入提示、正在播放條
// ---------------------------------------------------------------------------

/** 搜尋欄旁的帳戶位置：未登入顯示登入按鈕，已登入顯示頭像與登出選單。 */
function Account() {
  const text = useText()
  const account = useYouTube((store) => store.account)
  const [menuOpen, setMenuOpen] = useState(false)
  if (!account) return null
  if (!account.signedIn) {
    return (
      <button type="button" className="yt-sign-in" onClick={signIn}>
        <PersonGlyph />
        {text.youtube.signIn}
      </button>
    )
  }
  return (
    <div className="yt-account">
      <button type="button" className="yt-me" aria-label={text.youtube.signOut} onClick={() => setMenuOpen(!menuOpen)}>
        {account.avatar ? <img src={account.avatar} alt="" /> : <PersonGlyph />}
      </button>
      {menuOpen && (
        <div className="yt-menu" role="menu">
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              setMenuOpen(false)
              signOut()
            }}
          >
            {text.youtube.signOut}
          </button>
        </div>
      )}
    </div>
  )
}

/** Google 登入視窗在電腦桌面開啟期間，提示玩家去那邊完成。 */
function SigningIn() {
  const text = useText()
  const signingIn = useYouTube((store) => store.signingIn)
  if (!signingIn) return null
  return (
    <p className="yt-signing-in" role="status">
      <PersonGlyph />
      {text.youtube.finishOnPc}
    </p>
  )
}

/**
 * 播放器收起後仍在播的影片條：小畫面即時播放（主機內），未就緒時先用縮圖。
 * 點條身重開全螢幕，旁邊是暫停／續播與完全停止。
 */
function NowPlaying() {
  const text = useText()
  const current = useYouTube((store) => store.current)
  const open = useYouTube((store) => store.open)
  const state = useYouTube((store) => store.state)
  if (!current || open) return null
  const isCurrent = state?.video === current.video
  const playing = isCurrent && state.state === 1
  const live = isInHost() && isCurrent
  return (
    <div className="yt-now">
      <button type="button" className="yt-now-open" aria-label={text.youtube.nowPlaying} onClick={() => reopenPlayer()}>
        {live ? <VideoHole className="yt-thumb yt-now-video" /> : <Thumbnail video={current} />}
        <span className="yt-now-text">
          <span className="yt-title">{current.title}</span>
          <span className="yt-sub">{current.channel}</span>
        </span>
      </button>
      <button
        type="button"
        className="yt-round"
        aria-label={playing ? text.pause : text.play}
        onClick={() => command({ action: playing ? 'pause' : 'play' })}
      >
        {playing ? <PauseGlyph /> : <PlayGlyph />}
      </button>
      <button type="button" className="yt-round" aria-label={text.close} onClick={stopVideo}>
        <CloseGlyph />
      </button>
    </div>
  )
}

// ---------------------------------------------------------------------------
// 主畫面外殼
// ---------------------------------------------------------------------------

/**
 * YouTube 應用外殼：頂欄（返回、搜尋欄、帳戶）、分層內容、正在播放條。
 * 打字期間頂欄只留搜尋欄，內容換成建議清單；其餘層保留但退到後面。
 */
export function YouTubeApp() {
  const text = useText()
  const views = useYouTube((store) => store.views)
  const typing = useKeyboard((state) => state.field?.id === SEARCH_FIELD)
  const [query, setQuery] = useState('')

  // 介面語言同步給 YouTube，讓推薦與標題跟著玩家語言走。
  const language = googleLanguage(text.locale)
  useEffect(() => setLanguage(language), [language])

  // 上次離開時播放器還開著：回來直接回到影片。
  useEffect(() => {
    if (useYouTube.getState().returnToPlayer) reopenPlayer(true)
  }, [])

  const search = (wanted: string) => {
    const trimmed = wanted.trim()
    if (!trimmed) return
    rememberSearch(trimmed)
    setQuery(trimmed)
    useKeyboard.getState().detach(SEARCH_FIELD)
    openResults(trimmed)
  }
  const back = () => {
    useKeyboard.getState().detach(SEARCH_FIELD)
    goBack()
  }

  // 搜尋欄跟隨目前頁面：結果頁顯示該次搜尋，首頁與頻道頁清空。
  const top = views.at(-1)
  const shownQuery = top?.kind === 'results' ? top.query : ''
  const [lastShown, setLastShown] = useState(shownQuery)
  if (shownQuery !== lastShown) {
    setLastShown(shownQuery)
    setQuery(shownQuery)
  }

  const layerClass = (front: boolean) => (front ? 'yt-layer' : 'yt-layer away')

  return (
    <section className="app-panel youtube-app" aria-label={text.apps.youtube}>
      <div className="yt-top">
        {views.length > 0 && !typing && (
          <button type="button" className="yt-round" aria-label={text.youtube.back} onClick={back}>
            <BackGlyph />
          </button>
        )}
        <TextField
          id={SEARCH_FIELD}
          value={query}
          onChange={setQuery}
          onSubmit={() => search(query)}
          returnKind="search"
          hint={text.youtube.search}
          label={text.youtube.search}
          icon={<SearchGlyph />}
        />
        {!typing && <Account />}
      </div>
      {!typing && <SigningIn />}
      <div className="yt-body">
        <div className={layerClass(views.length === 0 && !typing)}>
          <Home onSearch={search} />
        </div>
        {views.map((view, index) => (
          <div key={view.id} className={layerClass(index === views.length - 1 && !typing)}>
            <Page view={view} />
          </div>
        ))}
        {typing && (
          <div className="yt-layer">
            <Suggestions query={query} onSearch={search} onFill={setQuery} />
          </div>
        )}
      </div>
      {!typing && <NowPlaying />}
    </section>
  )
}
