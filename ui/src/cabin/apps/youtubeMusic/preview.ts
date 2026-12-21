import type {
  YouTubeMusicAnswers,
  YouTubeMusicCollection,
  YouTubeMusicItem,
  YouTubeMusicPage,
  YouTubeMusicQuestion,
  YouTubeMusicSection,
  YouTubeMusicWatch,
} from '../../../shared/host'

/*
 * YestPlay 預覽資料（自家撰寫）：在一般瀏覽器預覽時，沒有真實
 * YouTube Music 主機回應，便以一座虛構的冷鏈公路唱片庫作答。
 * 藝人、專輯與曲目全為原創虛構、沒有圖片（封面由應用自行繪製）；
 * 每個問題延遲一小段時間才回覆，模擬真實網絡節奏，播放佇列
 * 亦由此生成。對外簽名 previewAnswer／previewPlay 與假資料
 * 行為（分類、數量、電台與洗牌邏輯）保持不變。
 */

/** 虛構藝人：名字都帶一點長途與冷藏的氣息。 */
const BANDS = ['零下十八度', '冰青公路', '夜班冷鏈', '霧燈旅人', '北緯車隊', '霜花電台']

/** 虛構曲目：冷鏈、夜路與貨場日常。 */
const TRACKS = [
  '預冷完成再出發',
  '零下十八度的約定',
  '凌晨三點的貨場',
  '冰青色高速公路',
  '溫度記錄儀',
  '霧燈下的休息站',
  '香蕉要十三度',
  '疫苗專車',
  '除霜模式',
  '跨海大橋夜行',
  '冷藏櫃的嗡鳴',
  '下一個出口見',
  '雨刷與霜花',
  '長下坡低速檔',
  '邊境燈火',
  '清晨第一杯咖啡',
]

const ALBUMS = ['冷鏈全程', '夜班路線', '霜與霧燈', '跨海夜行', '行車記錄', '休息站手記']
const PLAYLISTS = ['冷藏車歌單', '深夜長途', '冰青巡航', '駕駛室經典', '雨夜高速', '專注車道']
const MOOD_NAMES = ['放鬆', '通勤', '提神', '好心情', '專注', '派對', '浪漫', '入睡', '運動', '低落']
const MOOD_TONES = ['#7fe7dc', '#4fb0c9', '#ffb454', '#5ad0b8', '#8fd8f2', '#f2a65a', '#a5f3ec', '#6fb7a5']

/** 依序號生成一首虛構歌曲／影片，欄位形狀與真實回應一致。 */
function trackAt(order: number, listId?: string, position?: number): YouTubeMusicItem {
  const band = BANDS[order % BANDS.length]
  const video = `preview${String(order).padStart(4, '0')}`
  const minutes = 2 + (order % 3)
  const seconds = (order * 23 + 7) % 60
  return {
    kind: order % 5 === 4 ? 'video' : 'song',
    title: TRACKS[order % TRACKS.length],
    subtitle: `${band} • ${order % 2 ? '夜班路線' : '冷鏈全程'}`,
    video,
    play: { video, ...(listId ? { playlist: listId, index: position ?? 0 } : { playlist: `RDAMVM${video}` }) },
    artist: { id: `UCpreview${order % BANDS.length}` },
    album: { id: `MPREbpreview${order % 4}` },
    duration: `${minutes}:${String(seconds).padStart(2, '0')}`,
    explicit: order % 7 === 3,
  }
}

const trackRun = (start: number, amount: number, listId?: string) =>
  Array.from({ length: amount }, (_, step) => trackAt(start + step, listId, step))

function albumAt(order: number): YouTubeMusicItem {
  return {
    kind: 'album',
    title: ALBUMS[order % ALBUMS.length],
    subtitle: `專輯 • ${BANDS[order % BANDS.length]}`,
    browse: { id: `MPREbpreview${order}` },
    play: { playlist: `OLAKpreview${order}` },
  }
}

function playlistAt(order: number): YouTubeMusicItem {
  return {
    kind: 'playlist',
    title: PLAYLISTS[order % PLAYLISTS.length],
    subtitle: `播放清單 • YouTube Music • ${24 + order * 6} 首歌曲`,
    browse: { id: `VLPLpreview${order}` },
    play: { playlist: `PLpreview${order}` },
  }
}

function artistAt(order: number): YouTubeMusicItem {
  return {
    kind: 'artist',
    title: BANDS[order % BANDS.length],
    subtitle: `藝人 • ${((order + 1) * 1.1).toFixed(1)}M 每月聽眾`,
    browse: { id: `UCpreview${order % BANDS.length}` },
  }
}

const moodTiles = (amount: number): YouTubeMusicItem[] =>
  MOOD_NAMES.slice(0, amount).map((title, step) => ({
    kind: 'mood',
    title,
    subtitle: '',
    browse: { id: 'FEmusic_moods_and_genres_category', params: `preview${step}` },
    color: MOOD_TONES[step % MOOD_TONES.length],
  }))

const shelfOf = (title: string, items: YouTubeMusicItem[], strapline?: string): YouTubeMusicSection => ({
  title,
  ...(strapline ? { strapline } : {}),
  style: 'shelf',
  items,
})

/** 首頁：心情標籤加五個區塊；選了標籤便整體換一批內容。 */
function homePage(chip?: string): YouTubeMusicPage {
  const shift = chip ? Number(chip.replace(/\D/g, '')) * 3 : 0
  return {
    chips: MOOD_NAMES.map((label, step) => ({ label, params: `chip${step}`, selected: chip === `chip${step}` })),
    sections: [
      { title: '快速精選', strapline: '由一首歌開啟電台', style: 'columns', items: trackRun(shift, 16) },
      shelfOf('再聽一次', [...trackRun(shift + 3, 2), albumAt(1), artistAt(2), playlistAt(0), albumAt(3)]),
      shelfOf(
        '為你混搭',
        [0, 1, 2, 3, 4].map((step) => playlistAt(step + shift)),
      ),
      shelfOf(
        '推薦專輯',
        [0, 1, 2, 3, 4, 5].map((step) => albumAt(step + shift)),
      ),
      shelfOf('與零下十八度相似', [1, 2, 3, 4].map(artistAt), '更多同類'),
    ],
    more: 'previewmore',
  }
}

/** 探索頁：入口磚、新碟、心情列、熱門榜與新影片。 */
function explorePage(): YouTubeMusicPage {
  return {
    chips: [],
    sections: [
      {
        title: '',
        style: 'moods',
        items: [
          { kind: 'mood', title: '新發行', subtitle: '', browse: { id: 'FEmusic_new_releases' } },
          { kind: 'mood', title: '排行榜', subtitle: '', browse: { id: 'FEmusic_charts' } },
          { kind: 'mood', title: '心情與曲風', subtitle: '', browse: { id: 'FEmusic_moods_and_genres' } },
        ],
      },
      shelfOf('新專輯與單曲', [0, 1, 2, 3, 4, 5].map(albumAt)),
      { title: '心情與曲風', style: 'moodRows', items: moodTiles(10) },
      {
        title: '熱門',
        style: 'columns',
        items: trackRun(5, 12).map((each, step) => ({ ...each, rank: String(step + 1) })),
      },
      shelfOf(
        '新音樂影片',
        trackRun(9, 6).map((each) => ({ ...each, kind: 'video' as const })),
      ),
    ],
  }
}

/** 專輯或播放清單詳情：左邊封面資料、右邊曲目，附播放／洗牌／電台入口。 */
function collectionOf(id: string): YouTubeMusicCollection {
  const order = Number(id.replace(/\D/g, '')) || 0
  const isAlbum = id.startsWith('MPRE')
  const card = isAlbum ? albumAt(order) : playlistAt(order)
  const listId = isAlbum ? `OLAKpreview${order}` : `PLpreview${order}`
  const tracks = trackRun(order * 2, isAlbum ? 10 : 24, listId).map((each, step) => ({
    ...each,
    ...(isAlbum ? { rank: String(step + 1) } : {}),
  }))
  return {
    kind: isAlbum ? 'album' : 'playlist',
    title: card.title,
    subtitle: isAlbum ? '專輯 • 2025' : '播放清單 • 2026',
    second: `${tracks.length} 首歌曲 • ${Math.round(tracks.length * 3.4)} 分鐘`,
    by: isAlbum ? BANDS[order % BANDS.length] : 'YouTube Music',
    ...(isAlbum ? { byPage: { id: `UCpreview${order % BANDS.length}` } } : {}),
    description: isAlbum ? '' : '為長途駕駛室挑的歌，陪冷鏈走完整程。',
    play: { playlist: listId },
    shuffle: { playlist: listId, params: 'shuffle' },
    radio: { playlist: `RDAMPL${listId}` },
    playlist: listId,
    saved: false,
    tracks,
    sections: isAlbum ? [shelfOf(`更多 ${BANDS[order % BANDS.length]} 作品`, [1, 2, 3, 4].map(albumAt))] : [],
  }
}

/** 依問題種類組裝預覽答案，形狀與真實主機回應逐一對應。 */
function compose(question: YouTubeMusicQuestion): YouTubeMusicAnswers[YouTubeMusicQuestion['ask']] {
  switch (question.ask) {
    case 'home':
      return question.more
        ? { chips: [], sections: [shelfOf('冷鏈精選', [3, 4, 5].map(playlistAt))] }
        : homePage(question.chip)
    case 'explore':
      return explorePage()
    case 'browse':
      return {
        title: question.page.id === 'FEmusic_charts' ? '排行榜' : '心情',
        chips: [],
        sections: [
          shelfOf('精選播放清單', [0, 1, 2, 3].map(playlistAt)),
          { title: '熱門歌曲', style: 'songs', items: trackRun(2, 8) },
          { title: '心情與曲風', style: 'moods', items: moodTiles(10) },
        ],
      }
    case 'search': {
      const mixed = [
        artistAt(0),
        ...trackRun(0, 6),
        albumAt(0),
        albumAt(2),
        playlistAt(1),
        artistAt(3),
        ...trackRun(8, 4),
      ]
      return {
        top: artistAt(0),
        topSongs: trackRun(0, 3),
        chips: ['歌曲', '影片', '專輯', '藝人', '社群播放清單', 'Podcast'].map((label, step) => ({
          label,
          params: `filter${step}`,
          selected: question.filter === `filter${step}`,
        })),
        items: question.filter ? trackRun(3, 12) : mixed,
      }
    }
    case 'suggest':
      return {
        texts: [question.query, `${question.query} 混音`, `${question.query} 現場版`].filter((each) => each.trim()),
        items: question.query.trim() ? [artistAt(0), trackAt(2)] : [],
      }
    case 'collection':
      return collectionOf(question.id)
    case 'artist': {
      const order = Number(question.id.replace(/\D/g, '')) || 0
      const band = BANDS[order % BANDS.length]
      return {
        name: band,
        description: '在長途貨場邊成軍的樂團，唱夜班、休息站與下一座城的燈火。',
        subscribers: '1.2M',
        shuffle: { playlist: `RDAOpreview${order}`, params: 'shuffle' },
        radio: { playlist: `RDEMpreview${order}` },
        sections: [
          { title: '熱門歌曲', style: 'songs', items: trackRun(order, 5) },
          shelfOf('專輯', [0, 1, 2].map(albumAt)),
          shelfOf('單曲與 EP', [3, 4, 5].map(albumAt)),
          shelfOf('粉絲也喜歡', [1, 2, 4, 5].map(artistAt)),
          {
            title: '關於',
            style: 'about',
            items: [],
            text: '他們在跨海大橋下的休息站第一次合奏，之後每一趟冷鏈夜行都帶著結他。',
          },
        ],
      }
    }
    case 'library':
      return {
        chips: [],
        sections: [
          question.shelf === 'songs'
            ? { title: '', style: 'songs', items: trackRun(4, 14) }
            : shelfOf(
                '',
                question.shelf === 'artists' || question.shelf === 'subscriptions'
                  ? [0, 1, 2, 3].map(artistAt)
                  : [0, 1, 2, 3, 4].map(playlistAt),
              ),
        ],
      }
    case 'lyrics':
      return {
        text: '預冷完成，燈號轉綠\n霧燈照著濕滑路面\n溫度穩穩守在零下\n下一座城還在遠方\n\n冷鏈全程，冷鏈全程\n我們把清晨準時送達',
        source: '來源：預覽資料',
      }
    case 'related':
      return {
        chips: [],
        sections: [
          { title: '你可能也喜歡', style: 'columns', items: trackRun(6, 8) },
          shelfOf('推薦播放清單', [2, 3, 4].map(playlistAt)),
          shelfOf('相似藝人', [1, 2, 3].map(artistAt)),
          { title: '關於藝人', style: 'about', items: [], text: '為預覽而虛構的藝人。' },
        ],
      }
  }
}

/** 預覽答案：稍等片刻才回覆，節奏與真實服務相近。 */
export function previewAnswer(question: YouTubeMusicQuestion): Promise<unknown> {
  return new Promise((resolve) => setTimeout(() => resolve(compose(question)), 350))
}

/**
 * 預覽播放佇列：清單播放由指定曲目開始（洗牌則打亂並由首曲開始）；
 * 單曲或電台則以該曲打頭，續播同類曲目。
 */
export function previewPlay(
  watch: YouTubeMusicWatch,
): { items: YouTubeMusicItem[]; index: number; from: string } | null {
  const listId = watch.playlist ?? ''
  if (listId.startsWith('OLAK') || listId.startsWith('PL')) {
    const found = collectionOf(listId.startsWith('OLAK') ? `MPREb${listId}` : `VL${listId}`)
    const at = watch.video
      ? Math.max(
          0,
          found.tracks.findIndex((each) => each.video === watch.video),
        )
      : 0
    const items = watch.params === 'shuffle' ? [...found.tracks].sort(() => Math.random() - 0.5) : found.tracks
    return { items, index: watch.params === 'shuffle' ? 0 : at, from: found.title }
  }
  const first = Number(watch.video?.replace(/\D/g, '')) || 0
  const items = trackRun(first, 20)
  return { items, index: 0, from: `${items[0].title} 電台` }
}
