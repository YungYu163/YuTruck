import { previewLyrics } from '../lyricsTime'
import type {
  Answers,
  Question,
  SpotifyArtist,
  SpotifyCategory,
  SpotifyCollection,
  SpotifyItem,
  SpotifyResults,
  SpotifyTrack,
} from './spotify'

/**
 * 開發預覽資料：在一般瀏覽器開啟（沒有宿主）時，由這批虛構內容作答，
 * 令介面可以完整走一遍。藝人、專輯、歌單全屬虛構、冷鏈主題，
 * 不是任何人的真實音樂；封面一律無圖，介面以顏色繪製。
 */

// ---- 虛構藝人與專輯 -------------------------------------------------------

interface Artist {
  name: string
  color: string
  tags: string[]
  albums: { name: string; year: number; color: string }[]
}

// 名冊以緊湊表格書寫：[藝人, 顏色, 標籤, [[專輯, 年份, 顏色], …]]
type RosterEntry = [string, string, string[], [string, number, string][]]

const ROSTER: RosterEntry[] = [
  [
    'Frostline Crew',
    '#2f7f9f',
    ['electronic', 'driving', 'focus'],
    [
      ['Pre-Cooling', 2025, '#1f6f8b'],
      ['Minus Twenty-Five', 2022, '#274b73'],
    ],
  ],
  [
    'The Reefer Sisters',
    '#c2477a',
    ['pop', 'chill'],
    [
      ['Cold Room Confessions', 2025, '#a83a68'],
      ['Banana Deck Thirteen', 2023, '#d9a13b'],
    ],
  ],
  [
    'Diesel & Frost',
    '#b5432e',
    ['rock', 'driving'],
    [
      ['Compressor Blues', 2024, '#8c3b2e'],
      ['Defrost Cycle', 2021, '#6b6f2a'],
    ],
  ],
  [
    'Vaccine Run',
    '#3f9b6e',
    ['electronic', 'dance', 'focus'],
    [
      ['Five Degrees', 2026, '#2a8c7d'],
      ['Cold Box Lullaby', 2023, '#4e7fb3'],
    ],
  ],
  [
    'Harbour Cold Store',
    '#4e7fb3',
    ['chill', 'sleep', 'focus'],
    [
      ['Dock Seven', 2025, '#3a6ea8'],
      ['Night Loading', 2022, '#2b3a67'],
    ],
  ],
  [
    'Ripening Room',
    '#e0a526',
    ['pop', 'dance'],
    [
      ['Thirteen Degrees', 2025, '#d4875b'],
      ['Golden Bunch', 2023, '#9c3fb8'],
    ],
  ],
  [
    'Salmon Smokehouse',
    '#7a5233',
    ['rock', 'country', 'driving'],
    [
      ['Zero Point', 2024, '#a0612c'],
      ['Smoked & Chilled', 2020, '#55704a'],
    ],
  ],
  [
    'Night Reefer',
    '#34345c',
    ['hip-hop', 'pop'],
    [
      ['Minus Eighteen', 2025, '#5a2a7a'],
      ['Fridge Door Slam', 2024, '#b22d3d'],
    ],
  ],
]

const ARTISTS: Artist[] = ROSTER.map(([name, color, tags, albums]) => ({
  name,
  color,
  tags,
  albums: albums.map(([albumName, year, albumColor]) => ({ name: albumName, year, color: albumColor })),
}))

/** 虛構曲名池，按固定步距輪替派給各專輯。 */
const TRACK_TITLES = [
  'Pre-Cool Before Dawn',
  'Set Point',
  'Defrost',
  'Cold Chain',
  'Thermostat',
  'Banana Thirteen',
  'Vaccine Five',
  'Salmon Zero',
  'Dairy Three',
  'Fresh Meat Two',
  'Pears at Zero',
  'Compressor Hum',
  'Door Seal',
  'Loading Bay',
  'Temperature Logger',
  'Excursion',
  'Chill Tunnel',
  'Ice on the Evaporator',
  'Reefer Fuel',
  'Standby Mode',
  'Shore Power',
  'Clip-On Unit',
  'Frozen Peas',
  'Ice Cream Run',
  'Pharma Box',
  'Data Logger',
  'Alarm at Midnight',
  'Hold the Cold',
  'Warm Air In',
  'Close the Doors',
  'Set Point Reached',
  'Cold Store Waltz',
]

/** 名稱轉 uri 用的 slug：小寫、去音標、只留英數字。 */
function slug(text: string): string {
  return text
    .toLocaleLowerCase()
    .normalize('NFD')
    .replace(/[^a-z0-9]+/g, '')
}

const artistUri = (artist: Artist): string => `spotify:artist:preview${slug(artist.name)}`

function artistItem(artist: Artist): SpotifyItem {
  return {
    uri: artistUri(artist),
    kind: 'artist',
    name: artist.name,
    by: '',
    description: '',
    image: null,
    color: artist.color,
  }
}

interface Album {
  item: SpotifyItem
  artist: Artist
  year: number
  tracks: SpotifyTrack[]
}

function buildAlbum(artist: Artist, artistIndex: number, albumIndex: number): Album {
  const spec = artist.albums[albumIndex]
  const uri = `spotify:album:preview${slug(spec.name)}`
  const trackCount = 8 + ((artistIndex + albumIndex) % 4)
  const tracks = Array.from({ length: trackCount }, (_, t): SpotifyTrack => {
    const guest = t % 5 === 3 ? ARTISTS[(artistIndex + 3) % ARTISTS.length] : null
    const billed = guest ? [artist, guest] : [artist]
    return {
      uri: `spotify:track:preview${slug(spec.name)}${t}`,
      // 首曲與專輯同名，其餘由曲名池輪替。
      name: t === 0 ? spec.name : TRACK_TITLES[(artistIndex * 5 + albumIndex * 11 + t * 3) % TRACK_TITLES.length],
      artists: billed.map((who) => ({ uri: artistUri(who), name: who.name })),
      album: { uri, name: spec.name },
      image: null,
      color: spec.color,
      duration: 150 + ((artistIndex * 37 + albumIndex * 53 + t * 29) % 140),
      explicit: artist.tags.includes('hip-hop') && t % 3 === 1,
    }
  })
  return {
    item: {
      uri,
      kind: 'album',
      name: spec.name,
      by: artist.name,
      description: `${spec.year} • ${artist.name}`,
      image: null,
      color: spec.color,
    },
    artist,
    year: spec.year,
    tracks,
  }
}

const ALBUMS: Album[] = ARTISTS.flatMap((artist, a) => artist.albums.map((_, b) => buildAlbum(artist, a, b)))
const ALL_TRACKS = ALBUMS.flatMap((album) => album.tracks)

// ---- 歌單 -----------------------------------------------------------------

/** 以名稱作種子的確定性抽歌：同一名稱每次抽出同一批。 */
function mix(seedName: string, count: number, include: (artist: Artist) => boolean = () => true): SpotifyTrack[] {
  const pool = ALBUMS.filter((album) => include(album.artist)).flatMap((album) => album.tracks)
  let seed = 7
  for (const letter of seedName) seed = (seed * 31 + letter.charCodeAt(0)) % 9973
  return Array.from({ length: Math.min(count, pool.length) }, (_, i) => pool[(seed + i * 7) % pool.length])
}

const tagged = (tag: string) => (artist: Artist): boolean => artist.tags.includes(tag)

interface Playlist {
  item: SpotifyItem
  tracks: SpotifyTrack[]
}

function makePlaylist(
  name: string,
  color: string,
  description: string,
  tracks: SpotifyTrack[],
  by = 'Spotify',
): Playlist {
  return {
    item: { uri: `spotify:playlist:preview${slug(name)}`, kind: 'playlist', name, by, description, image: null, color },
    tracks,
  }
}

function coldMix(number: number, color: string, artistIndexes: number[]): Playlist {
  const who = artistIndexes.map((i) => ARTISTS[i])
  return makePlaylist(
    `Cold Mix ${number}`,
    color,
    `${who[0].name}, ${who[1].name} and more`,
    mix(`coldmix${number}`, 24, (artist) => who.includes(artist)),
  )
}

const LIKED: Playlist = {
  item: {
    uri: 'spotify:collection:tracks',
    kind: 'liked',
    name: 'Liked Songs',
    by: '',
    description: '',
    songs: 128,
    image: null,
    color: '#5038a0',
    pinned: true,
    downloaded: true,
  },
  tracks: mix('liked', 40),
}

const PLAYLISTS: Playlist[] = [
  coldMix(1, '#1f6f8b', [2, 6, 7]),
  coldMix(2, '#3f9b6e', [1, 5, 3]),
  coldMix(3, '#5b57d1', [0, 4, 7]),
  coldMix(4, '#c43d7a', [5, 1, 2]),
  makePlaylist('Weekly Defrost', '#3e6fd8', 'Fresh tracks thawed out for you every week.', mix('weeklydefrost', 30)),
  makePlaylist('New Stock Radar', '#68b04a', 'Just loaded in: new music from artists you follow.', mix('newstock', 30)),
  makePlaylist('Set Point Repeat', '#e2405a', 'The ones you keep coming back to.', mix('setpointrepeat', 30)),
  makePlaylist(
    'Night Reefer Run',
    '#2c2c78',
    'Keep the cold chain unbroken through the small hours.',
    mix('nightrun', 40, (a) => a.tags.includes('driving') || a.tags.includes('electronic')),
  ),
  makePlaylist('Compressor Rock', '#c22a1e', 'Loud enough to hear over the unit.', mix('compressorrock', 40, tagged('rock'))),
  makePlaylist('Deep Chill Hits', '#3fa8a3', 'Down to temperature, easy does it.', mix('deepchill', 40, tagged('chill'))),
  makePlaylist('Cold Chain Road Trip', '#e0952c', 'Songs for the long way round, kept at set point.', mix('roadtrip', 40)),
  makePlaylist(
    'Dockside Coffee',
    '#8b5e3c',
    'Ease into the shift before the doors open.',
    mix('dockcoffee', 30, (a) => a.tags.includes('chill') || a.tags.includes('pop')),
  ),
  makePlaylist('My Cold Routes', '#41639c', '', mix('myroutes', 52), 'You'),
  makePlaylist('Rock Defrost Mix', '#b5432e', 'Diesel & Frost, Salmon Smokehouse and more', mix('rockmix', 30, tagged('rock'))),
  makePlaylist('Chill Room Mix', '#4e7fb3', 'Harbour Cold Store, The Reefer Sisters and more', mix('chillmix', 30, tagged('chill'))),
  makePlaylist('2020s Cold Mix', '#9c3fb8', 'Ripening Room, Night Reefer and more', mix('2020scold', 30)),
  makePlaylist('Dance Floor Freezer', '#dc148c', 'Vaccine Run, Ripening Room and more', mix('dancefreezer', 30, tagged('dance'))),
]

// ---- 節目、榜單、電台 -----------------------------------------------------

const SHOW_SPECS: [string, string, string, string][] = [
  ['The Cold Chain Diaries', 'Cold Chain Media', '#2b6b4f', 'One load, one driver, one unbroken chain at a time.'],
  ['Reefer Talk', 'Open Lane Audio', '#8a3b2c', 'Set points, alarms and stories from the loading bay.'],
  ['Set Point Stories', 'Set Point Stories', '#3d4f8f', 'Why minus twenty-five, and what happens at minus twenty-four.'],
  ['Loading Bay Legends', 'Dockside Audio', '#a07a1f', 'Forklifts, paperwork and the people behind the cold stores.'],
  ['Temperature Excursions', 'Nightline', '#40285e', 'When the logger graph goes the wrong way.'],
]

const SHOWS: SpotifyItem[] = SHOW_SPECS.map(([name, by, color, description]) => ({
  uri: `spotify:show:preview${slug(name)}`,
  kind: 'show',
  name,
  by,
  description,
  image: null,
  color,
}))

const playlistByName = (name: string): SpotifyItem => PLAYLISTS.find((p) => p.item.name === name)!.item
const albumByName = (name: string): SpotifyItem => ALBUMS.find((a) => a.item.name === name)!.item

/** 榜單：未登入首頁展示的公開歌單。 */
const CHARTS: Playlist[] = [
  makePlaylist('Coldest 50 - Global', '#2b6cb0', 'Your daily update of the most played tracks right now.', mix('coldest50', 50)),
  makePlaylist('Viral Cold 50 - Global', '#1e9e6a', 'Your daily update of the most viral tracks right now.', mix('viralcold50', 50)),
  makePlaylist('Coldest 50 - Northern Routes', '#c53030', 'Your daily update of the most played tracks right now.', mix('coldestnorth', 50)),
  makePlaylist('Top Cold Songs - Global', '#6b46c1', 'Your weekly update of the most played tracks.', mix('topcoldweekly', 50)),
]

const RADIOS: Playlist[] = ARTISTS.slice(0, 6).map((artist, i) =>
  makePlaylist(
    `${artist.name} Radio`,
    artist.color,
    `With ${ARTISTS[(i + 2) % ARTISTS.length].name} and more`,
    mix(`radio${artist.name}`, 30, (a) => a.tags.some((tag) => artist.tags.includes(tag))),
  ),
)

// ---- 首頁、音樂庫、瀏覽分類 -----------------------------------------------

/** 未登入的首頁：大眾熱門內容，沒有個人捷徑格。 */
function publicHome(): Answers['home'] {
  return {
    chips: [],
    shortcuts: [],
    sections: [
      {
        title: 'Popular artists',
        items: [5, 7, 1, 2, 0, 3, 6].map((i) => artistItem(ARTISTS[i])),
      },
      {
        title: 'Popular albums and singles',
        items: [
          'Thirteen Degrees',
          'Minus Eighteen',
          'Compressor Blues',
          'Five Degrees',
          'Cold Room Confessions',
          'Pre-Cooling',
          'Zero Point',
        ].map(albumByName),
      },
      { title: 'Popular radio', items: RADIOS.map((r) => r.item) },
      { title: 'Featured Charts', items: CHARTS.map((c) => c.item) },
      {
        title: 'Spotify Playlists',
        items: ['Compressor Rock', 'Deep Chill Hits', 'Cold Chain Road Trip', 'Dockside Coffee', 'Night Reefer Run'].map(
          playlistByName,
        ),
      },
    ],
  }
}

/** 首頁頂部的分面切換，與 Spotify 本身相同。 */
const HOME_CHIPS = [
  { id: 'music', label: 'Music' },
  { id: 'podcasts', label: 'Podcasts' },
]

function signedInHome(facet: string): Answers['home'] {
  if (facet === 'podcasts') {
    return {
      chips: HOME_CHIPS,
      shortcuts: SHOWS.slice(0, 4),
      sections: [
        { title: 'Your shows', items: SHOWS },
        { title: 'Popular podcasts', items: [...SHOWS].reverse() },
      ],
    }
  }
  const musicOnly = facet === 'music'
  return {
    chips: HOME_CHIPS,
    shortcuts: [
      LIKED.item,
      playlistByName('Cold Mix 1'),
      playlistByName('Night Reefer Run'),
      albumByName('Compressor Blues'),
      playlistByName('Weekly Defrost'),
      artistItem(ARTISTS[0]),
      playlistByName('Set Point Repeat'),
      playlistByName('My Cold Routes'),
    ],
    sections: [
      {
        title: 'Made For You',
        items: [
          'Cold Mix 1',
          'Cold Mix 2',
          'Cold Mix 3',
          'Cold Mix 4',
          'Weekly Defrost',
          'New Stock Radar',
          'Set Point Repeat',
        ].map(playlistByName),
      },
      {
        title: 'Jump back in',
        items: [
          albumByName('Cold Room Confessions'),
          artistItem(ARTISTS[2]),
          playlistByName('Cold Chain Road Trip'),
          albumByName('Pre-Cooling'),
          artistItem(ARTISTS[7]),
          albumByName('Zero Point'),
        ],
      },
      ...(musicOnly ? [] : [{ title: 'Your shows', items: SHOWS.slice(0, 4) }]),
      {
        title: 'Your top mixes',
        items: ['Rock Defrost Mix', 'Chill Room Mix', '2020s Cold Mix', 'Dance Floor Freezer'].map(playlistByName),
      },
      {
        title: 'Popular playlists',
        items: ['Compressor Rock', 'Deep Chill Hits', 'Cold Chain Road Trip', 'Dockside Coffee', 'Night Reefer Run'].map(
          playlistByName,
        ),
      },
    ],
  }
}

function libraryItems(): SpotifyItem[] {
  return [
    LIKED.item,
    { ...playlistByName('My Cold Routes'), pinned: true, downloaded: true },
    playlistByName('Cold Mix 1'),
    albumByName('Compressor Blues'),
    artistItem(ARTISTS[0]),
    playlistByName('Night Reefer Run'),
    SHOWS[0],
    albumByName('Cold Room Confessions'),
    artistItem(ARTISTS[1]),
    playlistByName('Weekly Defrost'),
    artistItem(ARTISTS[2]),
    albumByName('Thirteen Degrees'),
    playlistByName('Compressor Rock'),
    SHOWS[2],
    artistItem(ARTISTS[6]),
    albumByName('Five Degrees'),
  ]
}

// [分類名, 顏色, 封面歌單名（null 則用節目封面）]
const CATEGORY_SPECS: [string, string, string | null][] = [
  ['Music', '#dc148c', 'Cold Mix 2'],
  ['Podcasts', '#006450', null],
  ['Made For You', '#1e3264', 'Weekly Defrost'],
  ['New Releases', '#e8115b', 'New Stock Radar'],
  ['Driving', '#509bf5', 'Night Reefer Run'],
  ['Rock', '#e61e32', 'Compressor Rock'],
  ['Pop', '#148a08', 'Cold Mix 4'],
  ['Chill', '#d84000', 'Deep Chill Hits'],
  ['Hip-Hop', '#ba5d07', 'Cold Mix 2'],
  ['Dance/Electronic', '#8d67ab', 'Dance Floor Freezer'],
  ['Focus', '#503750', 'Cold Mix 3'],
  ['Sleep', '#1e3264', 'Chill Room Mix'],
]

function browseCategories(): SpotifyCategory[] {
  return CATEGORY_SPECS.map(([name, color, cover]) => ({
    name,
    color,
    cover: cover ? playlistByName(cover) : SHOWS[1],
  }))
}

// ---- 搜尋與詳情頁 ---------------------------------------------------------

function searchResults(query: string): SpotifyResults {
  const wanted = slug(query)
  const nameMatches = (name: string): boolean => slug(name).includes(wanted)
  const tagMatches = (artist: Artist): boolean =>
    artist.tags.some((tag) => slug(tag) === wanted || wanted.startsWith(slug(tag)))

  const artists = ARTISTS.filter((a) => nameMatches(a.name) || tagMatches(a))
  const artistUris = new Set(artists.map(artistUri))
  const byTitle = ALL_TRACKS.filter((t) => nameMatches(t.name))
  const byArtist = ALL_TRACKS.filter((t) => !nameMatches(t.name) && artistUris.has(t.artists[0].uri))
  const seenTitles = new Set<string>()
  const tracks = [...byTitle, ...byArtist].filter((track) => {
    if (seenTitles.has(track.name)) return false
    seenTitles.add(track.name)
    return true
  })

  const playlists = PLAYLISTS.filter((p) => nameMatches(p.item.name) || nameMatches(p.item.description)).map(
    (p) => p.item,
  )
  const albums = ALBUMS.filter((a) => nameMatches(a.item.name) || artists.includes(a.artist)).map((a) => a.item)
  // 瀏覽頁的 Podcasts（或搜尋 podcasts 時）：全部節目。
  const shows = wanted.startsWith('podcast') ? SHOWS : SHOWS.filter((s) => nameMatches(s.name))

  const namedArtist = artists.find((a) => nameMatches(a.name))
  const top = namedArtist
    ? artistItem(namedArtist)
    : (playlists[0] ??
      albums.find((a) => nameMatches(a.name)) ??
      shows[0] ??
      (tracks[0] ? null : artists[0] ? artistItem(artists[0]) : null))

  return {
    top,
    topTrack: top ? null : (tracks[0] ?? null),
    tracks: tracks.slice(0, 8),
    artists: artists.map(artistItem),
    playlists: [...playlists, ...shows],
    albums,
  }
}

function collectionPage(uri: string): SpotifyCollection {
  if (uri === LIKED.item.uri) {
    return { item: LIKED.item, description: '', owner: '', year: null, tracks: LIKED.tracks }
  }
  const album = ALBUMS.find((a) => a.item.uri === uri)
  if (album) {
    return { item: album.item, description: '', owner: album.artist.name, year: album.year, tracks: album.tracks }
  }
  const list = [...PLAYLISTS, ...CHARTS, ...RADIOS].find((p) => p.item.uri === uri)
  if (list) {
    return { item: list.item, description: list.item.description, owner: list.item.by, year: null, tracks: list.tracks }
  }
  const show = SHOWS.find((s) => s.uri === uri) ?? SHOWS[0]
  // 節目集數以歌曲充當：預覽資料沒有自己的集數。
  return { item: show, description: show.description, owner: show.by, year: null, tracks: mix(show.name, 12) }
}

function artistPage(uri: string): SpotifyArtist {
  const artist = ARTISTS.find((a) => artistUri(a) === uri) ?? ARTISTS[0]
  const ownAlbums = ALBUMS.filter((a) => a.artist === artist)
  return {
    item: artistItem(artist),
    listeners: 180_000 + ((artist.name.length * 731_117) % 4_800_000),
    verified: true,
    popular: ownAlbums
      .flatMap((a) => a.tracks)
      .filter((_, i) => i % 3 === 0)
      .slice(0, 5),
    releases: ownAlbums.map((a) => a.item),
  }
}

// ---- 對外入口 -------------------------------------------------------------

/** 預覽答案：稍等片刻才回覆，模仿向 Spotify 查詢的往返。 */
export function previewAnswer(question: Question): Promise<unknown> {
  const answer = ((): unknown => {
    switch (question.ask) {
      case 'home':
        return question.signedIn ? signedInHome(question.facet) : publicHome()
      case 'library':
        return libraryItems()
      case 'browse':
        return browseCategories()
      case 'search':
        return searchResults(question.query)
      case 'collection':
        return collectionPage(question.uri)
      case 'artist':
        return artistPage(question.uri)
      case 'lyrics':
        return previewLyrics({ background: '#5b7c99', text: '#000000', highlight: '#ffffff' }, 'YestPlay')
    }
  })()
  return new Promise((resolve) => setTimeout(() => resolve(answer), 120))
}
