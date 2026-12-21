import { previewLyrics } from '../lyricsTime'
import type {
  AppleMusicArtist,
  AppleMusicCollection,
  AppleMusicItem,
  AppleMusicLibrary,
  AppleMusicPage,
  AppleMusicResults,
  AppleMusicSection,
  AppleMusicTrack,
  Answers,
  Question,
} from './appleMusic'

/**
 * 開發預覽用的虛構音樂庫。
 *
 * 在普通瀏覽器開啟（沒有主機、沒有 Apple Music 網頁播放器）時，
 * 音樂 app 的所有問題都由這裡回答：歌手、專輯、歌單、電台全部
 * 是自家編造的冷鏈公路主題內容，不涉及任何真實音樂。預覽沒有
 * 圖片，封面由 app 按每張卡的顏色自行繪製。
 *
 * 資料形狀刻意與主機回傳的真實答案一致，讓預覽走的正是正式
 * 路徑；只有內容是假的。
 */

// --- 虛構目錄的原始資料 -----------------------------------------------------

interface Release {
  key: string
  title: string
  year: number
  color: string
  genre: string
  songs: string[]
}

interface Performer {
  key: string
  name: string
  color: string
  releases: Release[]
}

const PERFORMERS: Performer[] = [
  {
    key: '1',
    name: '霜線公路樂團',
    color: '#0e7c86',
    releases: [
      {
        key: '11',
        title: '冷藏車廂日誌',
        year: 2026,
        color: '#14608f',
        genre: 'Pop',
        songs: ['零下二十五度', '預冷完成', '高速公路夜班', '溫度記錄儀', '服務區的燈', '車廂門關上', '到達倉庫前'],
      },
      {
        key: '12',
        title: '配送路線圖',
        year: 2023,
        color: '#c96f3b',
        genre: 'Pop',
        songs: ['配送路線圖', '兩條車道', '送貨單', '訊號不良', '十點前到家'],
      },
    ],
  },
  {
    key: '2',
    name: '柴油引擎合唱團',
    color: '#a03d24',
    releases: [
      {
        key: '21',
        title: '燃油與火花',
        year: 2025,
        color: '#b0301c',
        genre: 'Rock',
        songs: ['燃油與火花', '急彎甩尾', '引擎煞車', '紅線區', '長途夜行', '黑冰路面'],
      },
      {
        key: '22',
        title: '地磅站',
        year: 2021,
        color: '#5f6b2a',
        genre: 'Rock',
        songs: ['地磅站', '超載警告', '繞道而行', '貨車站藍調'],
      },
    ],
  },
  {
    key: '3',
    name: '極夜訊號',
    color: '#1d6f7a',
    releases: [
      {
        key: '31',
        title: '極地長夜',
        year: 2026,
        color: '#173f7d',
        genre: 'Electronic',
        songs: ['極地長夜', '極光之下', '峽灣回聲', '苔原幹線', '午夜太陽', '防滑鏈', '雪原漂移'],
      },
      {
        key: '32',
        title: '海岸線電波',
        year: 2023,
        color: '#1f7d6b',
        genre: 'Electronic',
        songs: ['海岸線電波', '燈塔守望', '暗流', '鹹水與柴油'],
      },
    ],
  },
  {
    key: '4',
    name: '阿葵與冷氣',
    color: '#c98a1b',
    releases: [
      {
        key: '41',
        title: '黃金出口',
        year: 2025,
        color: '#d99a16',
        genre: 'Dance',
        songs: ['黃金出口', '鏡面球', '熱浪來襲', '慢舞時刻', '加班到天亮'],
      },
    ],
  },
  {
    key: '5',
    name: '長路漫漫樂隊',
    color: '#7d5230',
    releases: [
      {
        key: '51',
        title: '向西行',
        year: 2024,
        color: '#9c5a24',
        genre: 'Country',
        songs: ['向西行', '塵土與柴油', '草原電台', '最後出口', '一望無際', '無人小鎮'],
      },
    ],
  },
]

/** 虛構歌曲的長度池（秒），按專輯與曲序輪流取用，令每首長度不一。 */
const LENGTH_POOL = [192, 218, 236, 204, 229, 251, 178, 211]

// --- 把原始資料砌成 app 認識的卡片與歌曲 ------------------------------------

/** 一張卡的共通骨架：預覽無圖、無寬圖，個別欄位再覆寫。 */
function card(
  fields: Partial<AppleMusicItem> & Pick<AppleMusicItem, 'id' | 'kind' | 'name' | 'color'>,
): AppleMusicItem {
  return { by: '', note: '', image: null, wide: null, explicit: false, live: false, ...fields }
}

const albumCard = (owner: Performer, release: Release): AppleMusicItem =>
  card({ id: `albums:${release.key}`, kind: 'album', name: release.title, by: owner.name, color: release.color })

const performerCard = (owner: Performer): AppleMusicItem =>
  card({ id: `artists:${owner.key}`, kind: 'artist', name: owner.name, color: owner.color })

function tracksOf(owner: Performer, release: Release): AppleMusicTrack[] {
  return release.songs.map((title, position) => ({
    id: `songs:${release.key}${position}`,
    name: title,
    artist: owner.name,
    album: release.title,
    albumId: `albums:${release.key}`,
    artistId: `artists:${owner.key}`,
    image: null,
    color: release.color,
    duration: LENGTH_POOL[(position + Number(release.key)) % LENGTH_POOL.length],
    explicit: position === 2,
    number: position + 1,
  }))
}

/** 全部專輯連同其歌手攤平，方便按編號查找與砌頁面。 */
const RELEASES = PERFORMERS.flatMap((owner) => owner.releases.map((release) => ({ owner, release })))
const EVERY_TRACK = RELEASES.flatMap(({ owner, release }) => tracksOf(owner, release))

const trackCard = (track: AppleMusicTrack): AppleMusicItem =>
  card({ id: track.id, kind: 'song', name: track.name, by: track.artist, color: track.color, explicit: track.explicit })

// --- 歌單、電台、分類 --------------------------------------------------------

interface MixList {
  key: string
  title: string
  editor: string
  color: string
  note: string
  /** 收錄歌曲在 EVERY_TRACK 的位置。 */
  picks: number[]
}

const MIX_LISTS: MixList[] = [
  {
    key: 'pl.1',
    title: '今日冷鏈精選',
    editor: 'YestPlay 冷鏈編輯',
    color: '#c22e4a',
    note: '路上最熱門的歌曲，一次聽齊。',
    picks: [0, 7, 12, 19, 25, 1, 31, 14],
  },
  {
    key: 'pl.2',
    title: '夜行冷藏車',
    editor: 'YestPlay 電子編輯',
    color: '#232a6e',
    note: '熄燈之後，眼睛留給路面。',
    picks: [19, 20, 21, 22, 26, 2, 5],
  },
  {
    key: 'pl.3',
    title: '柴油搖滾',
    editor: 'YestPlay 搖滾編輯',
    color: '#6e2417',
    note: '長途駕駛專用的結他聲。',
    picks: [12, 13, 14, 15, 16, 17, 18],
  },
  {
    key: 'pl.4',
    title: '開闊鄉郊',
    editor: 'YestPlay 鄉村編輯',
    color: '#8a5c22',
    note: '遼闊天空與鋼弦結他。',
    picks: [35, 36, 37, 38, 39, 40],
  },
  {
    key: 'pl.5',
    title: '清晨第一杯咖啡',
    editor: 'YestPlay 輕鬆編輯',
    color: '#55794a',
    note: '裝貨之前，輕鬆開始。',
    picks: [7, 8, 9, 10, 4, 33],
  },
  {
    key: 'pl.6',
    title: '舞曲熱播',
    editor: 'YestPlay 舞曲編輯',
    color: '#9c2685',
    note: '',
    picks: [30, 31, 32, 33, 34],
  },
]

const mixCard = (mix: MixList): AppleMusicItem =>
  card({
    id: `playlists:${mix.key}`,
    kind: 'playlist',
    name: mix.title,
    by: mix.editor,
    note: mix.note,
    color: mix.color,
  })

const STATION_CARDS: AppleMusicItem[] = (
  [
    ['冷鏈電台一台', '全程陪你守住溫度。', '#d12b45', true],
    ['高速公路精選台', '整條路線都合聽。', '#1f63c4', true],
    ['搖滾休息站', '', '#7d2817', false],
    ['輕鬆服務區', '', '#2e7d68', false],
    ['鄉村公路台', '', '#96681f', false],
  ] as const
).map(([name, by, color, live], position) =>
  card({ id: `stations:ra.${position}`, kind: 'station', name, by, color, live }),
)

const CATEGORY_CARDS: AppleMusicItem[] = (
  [
    ['熱門精選', '#c22e4a'],
    ['流行', '#d45b96'],
    ['搖滾', '#7d2817'],
    ['鄉村', '#96681f'],
    ['電子', '#232a6e'],
    ['舞曲', '#9c2685'],
    ['輕鬆', '#2e7d68'],
    ['排行榜', '#1f63c4'],
    ['年代金曲', '#5a3fa3'],
    ['心情愉快', '#d99a16'],
  ] as const
).map(([name, color], position) => card({ id: `apple-curators:${position}`, kind: 'curator', name, color }))

const ALBUM_CARDS = RELEASES.map(({ owner, release }) => albumCard(owner, release))
const MIX_CARDS = MIX_LISTS.map(mixCard)

// --- 頁面砌法 ----------------------------------------------------------------

const shelfSection = (title: string, items: AppleMusicItem[]): AppleMusicSection => ({
  title,
  style: 'shelf',
  items,
  songs: [],
})

/** 頁首大卡：每張加一個標籤，副題缺席時以作者欄補上。 */
function heroSection(items: AppleMusicItem[], labels: string[]): AppleMusicSection {
  return {
    title: '',
    style: 'hero',
    items: items.map((item, position) => ({
      ...item,
      label: labels[position % labels.length],
      note: item.note || item.by,
    })),
    songs: [],
  }
}

const NEW_PAGE: AppleMusicPage = {
  sections: [
    heroSection(
      [MIX_CARDS[0], ALBUM_CARDS[0], MIX_CARDS[1], ALBUM_CARDS[4]],
      ['歌單已更新', '新專輯', '歌單已更新', '新專輯'],
    ),
    {
      title: '本週新歌',
      style: 'songs',
      items: [],
      songs: [0, 12, 19, 30, 35, 7, 13, 20].map((position) => EVERY_TRACK[position]),
    },
    shelfSection('最新發行', ALBUM_CARDS),
    shelfSection('歌單更新', MIX_CARDS),
  ],
}

const RADIO_PAGE: AppleMusicPage = {
  sections: [
    heroSection(STATION_CARDS.slice(0, 2), ['直播中', '直播中']),
    shelfSection('熱門電台', STATION_CARDS.slice(2)),
  ],
}

const HOME_PAGE: AppleMusicPage = {
  sections: [
    {
      title: '',
      style: 'recent',
      items: [ALBUM_CARDS[2], MIX_CARDS[1], ALBUM_CARDS[0], STATION_CARDS[0], MIX_CARDS[2]],
      songs: [],
    },
    shelfSection('為你精選', [MIX_CARDS[4], ALBUM_CARDS[5], MIX_CARDS[3], ALBUM_CARDS[6], ALBUM_CARDS[1]]),
    shelfSection('專屬推薦', MIX_CARDS.slice(0, 4)),
    shelfSection('最近播放', [ALBUM_CARDS[3], ALBUM_CARDS[7], MIX_CARDS[5]]),
  ],
}

// --- 各類問題的答案 ----------------------------------------------------------

function collectionAnswer(id: string): AppleMusicCollection {
  const foundRelease = RELEASES.find(({ release }) => `albums:${release.key}` === id)
  if (foundRelease) {
    const { owner, release } = foundRelease
    return {
      item: albumCard(owner, release),
      description: '',
      genre: release.genre,
      year: release.year,
      tracks: tracksOf(owner, release),
    }
  }
  const mix = MIX_LISTS.find((each) => `playlists:${each.key}` === id)
  if (!mix) throw new Error('not in the preview')
  return {
    item: mixCard(mix),
    description: mix.note,
    genre: '',
    year: null,
    tracks: mix.picks.map((position) => EVERY_TRACK[position % EVERY_TRACK.length]),
  }
}

function performerAnswer(id: string): AppleMusicArtist {
  const owner = PERFORMERS.find((each) => `artists:${each.key}` === id)
  if (!owner) throw new Error('not in the preview')
  const ownAlbums = owner.releases.map((release) => albumCard(owner, release))
  return {
    item: performerCard(owner),
    top: owner.releases.flatMap((release) => tracksOf(owner, release)).slice(0, 8),
    sections: [
      shelfSection('最新作品', ownAlbums.slice(0, 1)),
      shelfSection('專輯', ownAlbums),
      shelfSection('相似歌手', PERFORMERS.filter((each) => each !== owner).map(performerCard)),
    ],
  }
}

function searchAnswer(query: string): AppleMusicResults {
  const needle = query.toLowerCase()
  const matches = (text: string) => text.toLowerCase().includes(needle)
  const songs = EVERY_TRACK.filter((track) => matches(track.name) || matches(track.artist))
  const artists = PERFORMERS.filter((each) => matches(each.name)).map(performerCard)
  const albums = ALBUM_CARDS.filter((album) => matches(album.name) || matches(album.by))
  const playlists = MIX_CARDS.filter((mix) => matches(mix.name))
  return {
    top: [...artists.slice(0, 1), ...albums.slice(0, 2), ...songs.slice(0, 3).map(trackCard)],
    songs,
    artists,
    albums,
    playlists,
    stations: STATION_CARDS.filter((station) => matches(station.name)),
  }
}

/** 資料庫的排序選項：編號與標籤沿用 Apple Music 的叫法（預覽不分語言）。 */
const SORT_OPTIONS = {
  albums: [
    { id: '-dateAdded', label: 'Recently Added' },
    { id: 'name', label: 'Title' },
    { id: 'artistName', label: 'Artist' },
  ],
  songs: [
    { id: '-dateAdded', label: 'Recently Added' },
    { id: 'name', label: 'Title' },
    { id: 'artistName', label: 'Artist' },
    { id: 'albumName', label: 'Album' },
  ],
  playlists: [
    { id: 'name', label: '' },
    { id: '-dateAdded', label: '' },
    { id: '-lastPlayed', label: '' },
    { id: '-updated', label: '' },
    { id: 'type', label: '' },
  ],
}

/** 預覽裡每三項有一項是心水，令心水篩選有東西可看。 */
function markFavourites<T>(list: T[]): (T & { favorite: boolean })[] {
  return list.map((each, position) => ({ ...each, favorite: position % 3 === 1 }))
}

/** 按名稱或副鍵排序；其他排序編號（例如加入日期）維持原序。 */
function applySort<T extends { name: string }>(list: T[], sort: string, secondary: (each: T) => string): T[] {
  switch (sort) {
    case 'name':
      return [...list].sort((a, b) => a.name.localeCompare(b.name))
    case 'artistName':
    case 'albumName':
      return [...list].sort((a, b) => secondary(a).localeCompare(secondary(b)))
    default:
      return list
  }
}

function libraryAnswer(shelf: string, sort?: string): AppleMusicLibrary {
  switch (shelf) {
    case 'songs': {
      const chosen = sort ?? '-dateAdded'
      const songs = applySort(markFavourites(EVERY_TRACK.slice(0, 24)), chosen, (track) =>
        chosen === 'albumName' ? track.album : track.artist,
      )
      return { items: [], songs, sorts: SORT_OPTIONS.songs, sort: chosen }
    }
    case 'artists':
      return { items: PERFORMERS.map(performerCard), songs: [], sorts: [], sort: null }
    case 'albums': {
      const chosen = sort ?? '-dateAdded'
      return {
        items: applySort(markFavourites(ALBUM_CARDS), chosen, (album) => album.by),
        songs: [],
        sorts: SORT_OPTIONS.albums,
        sort: chosen,
      }
    }
    case 'playlists': {
      const chosen = sort ?? '-lastPlayed'
      return {
        items: applySort(markFavourites(MIX_CARDS), chosen, (mix) => mix.by),
        songs: [],
        sorts: SORT_OPTIONS.playlists,
        sort: chosen,
      }
    }
    default:
      // 「最近加入」一類的混合清單。
      return {
        items: [
          ALBUM_CARDS[0],
          MIX_CARDS[1],
          ALBUM_CARDS[3],
          ALBUM_CARDS[5],
          MIX_CARDS[3],
          ALBUM_CARDS[2],
          ALBUM_CARDS[7],
        ],
        songs: [],
        sorts: [],
        sort: null,
      }
  }
}

function buildAnswer(question: Question): Answers[Question['ask']] {
  switch (question.ask) {
    case 'home':
      return HOME_PAGE
    case 'new':
      return NEW_PAGE
    case 'radio':
      return RADIO_PAGE
    case 'browse':
      return CATEGORY_CARDS
    case 'curator':
      return {
        sections: [
          shelfSection('歌單', MIX_CARDS.slice(0, 4)),
          shelfSection('最新發行', ALBUM_CARDS.slice(2, 7)),
          shelfSection('電台', STATION_CARDS.slice(2)),
        ],
      }
    case 'search':
      return searchAnswer(question.query)
    case 'collection':
      return collectionAnswer(question.id)
    case 'artist':
      return performerAnswer(question.id)
    case 'library':
      return libraryAnswer(question.shelf, question.sort)
    case 'lyrics':
      return previewLyrics()
  }
}

/** 回答一個問題，稍等片刻才回覆，模仿向 Apple Music 查詢的延遲。 */
export function previewAnswer<Q extends Question>(question: Q): Promise<Answers[Q['ask']]> {
  return new Promise((resolve, reject) => {
    setTimeout(() => {
      try {
        resolve(buildAnswer(question) as Answers[Q['ask']])
      } catch (error) {
        reject(error)
      }
    }, 350)
  })
}

/**
 * 單按一張電台卡或歌曲卡時，預覽實際播甚麼：電台播一個由它編號
 * 決定的輪轉歌單（全部歌曲由某處開始、繞回開頭）；歌曲則播它
 * 所屬的整張專輯，並由該曲開始。找不到對應歌曲時回 null。
 */
export function previewQueue(
  item: AppleMusicItem,
): { context: AppleMusicItem | null; tracks: AppleMusicTrack[]; index: number } | null {
  if (item.kind === 'station') {
    const startAt = Number(item.id.slice(-1)) * 5
    return { context: item, tracks: [...EVERY_TRACK.slice(startAt), ...EVERY_TRACK.slice(0, startAt)], index: 0 }
  }
  const track = EVERY_TRACK.find((each) => each.id === item.id)
  if (!track?.albumId) return null
  const albumPage = collectionAnswer(track.albumId)
  return {
    context: albumPage.item,
    tracks: albumPage.tracks,
    index: albumPage.tracks.findIndex((each) => each.id === track.id),
  }
}
