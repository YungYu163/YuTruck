import type { YouTubeAnswer, YouTubeChannel, YouTubePlaylist, YouTubeVideo } from '../../../shared/host'
import type { Question } from './youtube'

/**
 * 開發預覽專用：一般瀏覽器沒有主機可查詢 YouTube，改以固定公式生成的
 * 假資料回應，讓介面能完整走過搜尋、頻道、播放清單等流程。
 * 正式環境（主機內）不會走到這裡。縮圖一律留空，由介面畫佔位圖。
 */

const CHANNEL_NAMES = ['Nordic Haul', 'Road Diaries', 'Sim Roads', 'Bus Workshop', 'Convoy Club']

const VIDEO_TITLES = [
  "Norway's coast road, start to finish: Bergen to Ålesund",
  'Night run Kiel to Hamburg, no music, just the road',
  'Coaches DLC: how tourist jobs work',
  'Every coach mod worth installing in 2026, tested on a long route',
  'Winter tyres or chains? A Finnish driver explains',
  "Crossing Spain's interior in one day",
  'Long drive mix: three hours of calm',
  'Scenic tour preview, Scandinavia by coach',
  "Let's play, episode 92",
  '1.61 update changelog',
]

const PLAYLIST_TITLES = ['Long drive mix', 'Every Scandinavia video', 'Night runs, start to finish', 'Coach tours']

const SUGGESTION_SUFFIXES = ['coaches dlc', 'coaches tourist jobs', 'coach mod scania', 'scania', 'scania sound mod']

/** 以序號推導出的假數字，讓同一序號永遠得到同一份資料。 */
const pseudo = (index: number, step: number, span: number, base: number): number => ((index * step) % span) + base

const pick = <T>(items: readonly T[], index: number): T => items[index % items.length]

const channelIdOf = (index: number): string => `UCpreview${String(index).padStart(15, '0')}`

function fakeVideo(index: number, query: string): YouTubeVideo {
  const live = index % 7 === 3
  const minutes = 3 + ((index * 7) % 50)
  const seconds = String((index * 13) % 60).padStart(2, '0')
  return {
    // 十一碼，仿 YouTube 影片編號長度（非真實編號）。
    video: `preview${String(index).padStart(4, '0')}`,
    title: index === 0 && query ? `${VIDEO_TITLES[0]} (${query})` : pick(VIDEO_TITLES, index),
    channel: pick(CHANNEL_NAMES, index),
    channelId: channelIdOf(index % CHANNEL_NAMES.length),
    avatar: null,
    thumbnail: null,
    duration: live ? '' : `${minutes}:${seconds}`,
    views: `${pseudo(index, 37, 900, 12)}K`,
    age: `${(index % 6) + 1} days ago`,
    live,
  }
}

function fakeChannel(index: number, name: string): YouTubeChannel {
  return {
    // 「UC」加二十二碼，仿 YouTube 頻道編號長度。
    channel: channelIdOf(index),
    name,
    avatar: null,
    banner: null,
    handle: `@${name.replace(/\s/g, '')}`,
    subscribers: `${pseudo(index, 53, 900, 40)}K subscribers`,
    videos: `${pseudo(index, 17, 300, 20)} videos`,
    subscribed: false,
  }
}

function fakePlaylist(index: number, after: number): YouTubePlaylist {
  return {
    // 「PL」加三十二碼，仿 YouTube 播放清單編號長度。
    playlist: `PLpreview${String(index).padStart(25, '0')}`,
    title: pick(PLAYLIST_TITLES, index),
    channel: pick(CHANNEL_NAMES, index),
    channelId: channelIdOf(index % CHANNEL_NAMES.length),
    thumbnail: null,
    count: `${pseudo(index, 11, 90, 8)} videos`,
    views: `${pseudo(index, 29, 900, 3)}K views`,
    after,
  }
}

/** 一頁假影片：由起始序號起連續十二支（related 用十支）。 */
const videoPage = (from: number, count = 12): YouTubeVideo[] =>
  Array.from({ length: count }, (_, offset) => fakeVideo(from + offset, ''))

/** 續頁起點：有 more 權杖就用它，否則用該問題的起始序號。 */
const pageStart = (more: string | undefined, first: number): number => (more ? Number(more) : first)

/** 由編號尾兩碼反推假資料序號，讓同一頻道／清單每次打開都一致。 */
const indexFromId = (id: string): number => Number(id.slice(-2)) || 0

type Handler<Q extends Question> = (question: Q) => YouTubeAnswer

const searchAnswer: Handler<Extract<Question, { action: 'search' }>> = (question) => {
  const from = pageStart(question.more, 0)
  const { filter } = question
  // 第一頁才帶頻道與播放清單區塊；指定篩選時只回該類別。
  const channels =
    question.more || filter === 'playlists'
      ? []
      : CHANNEL_NAMES.slice(0, filter ? 5 : 1).map((name, i) => fakeChannel(i, name))
  const playlists =
    filter === 'playlists'
      ? Array.from({ length: 8 }, (_, i) => fakePlaylist(i, 0))
      : filter
        ? []
        : [fakePlaylist(from, 2), fakePlaylist(from + 1, 7)]
  return {
    videos: filter
      ? []
      : Array.from({ length: 12 }, (_, i) => fakeVideo(from + i, question.more ? '' : question.query)),
    channels,
    playlists,
    more: !filter && from < 36 ? String(from + 12) : null,
  }
}

const HANDLERS: { [A in Question['action']]: Handler<Extract<Question, { action: A }>> } = {
  search: searchAnswer,
  suggest: (question) => ({
    suggestions: SUGGESTION_SUFFIXES.map((suffix) => `${question.query.trim()} ${suffix}`.trim()),
  }),
  related: () => ({ videos: videoPage(50, 10) }),
  feed: (question) => {
    const from = pageStart(question.more, question.which === 'home' ? 100 : 200)
    return { videos: videoPage(from), more: String(from + 12) }
  },
  channel: (question) => {
    const from = pageStart(question.more, 300)
    return {
      channel: question.more ? null : fakeChannel(indexFromId(question.channel), CHANNEL_NAMES[0]),
      videos: videoPage(from),
      more: String(from + 12),
    }
  },
  subscribe: () => ({}),
  playlist: (question) => {
    const from = pageStart(question.more, 400)
    return {
      playlist: question.more ? null : fakePlaylist(indexFromId(question.playlist), 0),
      videos: videoPage(from),
      more: from < 424 ? String(from + 12) : null,
    }
  },
}

/** 依問題種類回覆假資料，稍作延遲以模擬主機往返。 */
export function previewAnswer(question: Question): Promise<YouTubeAnswer> {
  const handler = HANDLERS[question.action] as Handler<Question>
  const answer = handler(question)
  return new Promise((resolve) => setTimeout(() => resolve(answer), 350))
}
