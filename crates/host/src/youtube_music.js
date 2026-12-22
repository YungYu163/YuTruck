// YestPlay 的 YouTube Music 後端橋（注入 music.youtube.com 頁面，與 youtube_music.rs 配合）。
//
// 駕駛室看到的音樂介面是 YestPlay 自己的；真正播歌的是這個被藏在中控底下的原站頁面。
// 本腳本在頁面內代辦三件事：
//   1. 查資料：首頁、探索、搜尋、專輯／播放清單／歌手頁、資料庫、歌詞與相關推薦，
//      全部用原站自己的 Innertube API 在本頁發問（帶本頁身分與登入狀態）。
//   2. 播歌：播放等同在原站點一首歌（走它的佇列、電台與自動播放），
//      下一首／上一首／隨機／循環按的是播放列自己的按鈕；播甚麼就如實回報甚麼。
//   3. 登入：由桌面視窗開 Google 自己的登入頁，登入後本頁重新載入。
//
// 帳戶資料不離開本頁：工作階段 cookie 只用來簽署送往 YouTube 的請求（與原站做法相同）；
// 回報給主機的只有「是否已登入」與頭像圖片，永不回報帳戶名稱。
;(() => {
  // 只在 YouTube Music 的最上層頁面工作，子框架一概不碰。
  if (location.hostname !== 'music.youtube.com' || window.top !== window) return

  // ---- 與主機的橋、以及被改寫前先保存的原生函數 -------------------------------------------
  const sendHost = (message) => window.chrome?.webview?.postMessage(message)
  const encodeJson = JSON.stringify
  const decodeJson = JSON.parse
  const nativeResponseJson = Response.prototype.json
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))

  // ---- 廣告欄位清除 -----------------------------------------------------------------------
  // 播放器資料裏標明廣告位置的欄位，在任何入口（JSON.parse、Response.json、
  // 初始播放器回應）進來時先摘掉，播放器便無廣告可播。範圍只限這四個欄位，不擴大。
  const AD_FIELDS = ['adPlacements', 'adSlots', 'playerAds', 'adBreakHeartbeatParams']
  function purgeAdFields(data) {
    if (data && typeof data === 'object') {
      for (const field of AD_FIELDS) delete data[field]
      if (data.playerResponse) purgeAdFields(data.playerResponse)
    }
    return data
  }
  JSON.parse = function (...args) {
    return purgeAdFields(decodeJson.apply(this, args))
  }
  Response.prototype.json = async function () {
    return purgeAdFields(await nativeResponseJson.call(this))
  }
  let heldPlayerResponse
  Object.defineProperty(window, 'ytInitialPlayerResponse', {
    configurable: true,
    get: () => heldPlayerResponse,
    set: (value) => (heldPlayerResponse = purgeAdFields(value)),
  })

  // ---- 略過內容警告 -----------------------------------------------------------------------
  // 某些歌曲原站會先彈「內容可能令人不安，是否繼續」的警告；頁面藏在中控下無人可按，
  // 歌曲便停在開頭。播放請求裏直接表明已確認，與按下繼續按鈕送出的內容相同。
  JSON.stringify = function (value, ...rest) {
    try {
      if (typeof value?.videoId === 'string' && value.context?.client && value.playbackContext) {
        value.contentCheckOk = true
        value.racyCheckOk = true
      }
    } catch {}
    return encodeJson.call(this, value, ...rest)
  }

  // ---- 畫面只留影片 -----------------------------------------------------------------------
  // 本頁平時藏在中控底下，只在「正在播放」需要顯示 MV 畫面時由主機把它放到對應位置：
  // 因此全頁隱藏、只留影片本身鋪滿整個頁面，比例不合時留黑邊、畫面完整不裁切。
  const veilStyle = document.createElement('style')
  veilStyle.textContent = `
    html, body { background: #000 !important; overflow: hidden !important; }
    body * { visibility: hidden !important; }
    #movie_player, #movie_player .html5-video-container, #movie_player video { visibility: visible !important; }
    #movie_player { position: fixed !important; inset: 0 !important; width: 100vw !important; height: 100vh !important;
      z-index: 2147483647 !important; background: #000 !important; }
    #movie_player .html5-video-container, #movie_player video.html5-main-video { position: absolute !important;
      inset: 0 !important; width: 100vw !important; height: 100vh !important; left: 0 !important; top: 0 !important;
      object-fit: contain !important; }
    /* The player's page (ytmusic-player-page) carries a transform: any ancestor with one becomes what "fixed" is
       placed against, and the player sat at its corner (240, 64), the picture shifted and cut. None of them. */
    body *:has(#movie_player) { transform: none !important; translate: none !important; scale: none !important;
      rotate: none !important; filter: none !important; perspective: none !important; contain: none !important;
      will-change: auto !important; container-type: normal !important; }
  `
  function mountVeil() {
    const host = document.head || document.documentElement
    if (host) host.appendChild(veilStyle)
    else requestAnimationFrame(mountVeil)
  }
  mountVeil()

  // ---- 播放耗時診斷 -----------------------------------------------------------------------
  // 記錄一次切歌各階段花了多久，交主機寫入日誌：只記請求種類與播放器／媒體事件的時刻，
  // 不記任何網址或內容。
  const diag = { startedAt: null, marks: [], detachFns: [] }
  function markDiag(what) {
    if (diag.startedAt !== null && diag.marks.length < 60) {
      diag.marks.push(`${what} ${Math.round(performance.now() - diag.startedAt)}`)
    }
  }
  const TRACKED_REQUESTS = [
    [/\/youtubei\/v1\/player/, 'player'],
    [/\/youtubei\/v1\/next/, 'next'],
    [/\/videoplayback/, 'media'],
  ]
  const requestKind = (url) => TRACKED_REQUESTS.find(([pattern]) => pattern.test(String(url)))?.[1] ?? null
  const nativeFetch = window.fetch.bind(window)
  window.fetch = function (input, init) {
    const url = typeof input === 'string' ? input : input instanceof URL ? input.href : (input?.url ?? '')
    const kind = diag.startedAt === null ? null : requestKind(url)
    const pending = nativeFetch(input, init)
    if (kind) {
      markDiag(`${kind}>`)
      pending.then(
        (response) => markDiag(response.ok ? kind : `${kind}!${response.status}`),
        (error) => markDiag(`${kind}!${error?.name ?? 'error'}`),
      )
    }
    return pending
  }
  const nativeXhrOpen = XMLHttpRequest.prototype.open
  XMLHttpRequest.prototype.open = function (method, url, ...rest) {
    const kind = diag.startedAt === null ? null : requestKind(url)
    if (kind) {
      markDiag(`${kind}>`)
      this.addEventListener(
        'loadend',
        () => markDiag(this.status >= 200 && this.status < 400 ? kind : `${kind}!${this.status}`),
        {
          once: true,
        },
      )
    }
    return nativeXhrOpen.call(this, method, url, ...rest)
  }
  const MEDIA_MARKS = ['loadstart', 'loadedmetadata', 'canplay', 'playing', 'waiting', 'stalled']
  function beginDiag() {
    diag.startedAt = performance.now()
    diag.marks = []
    const element = mediaElement()
    if (element) {
      for (const name of MEDIA_MARKS) {
        const heard = () => markDiag(name)
        element.addEventListener(name, heard)
        diag.detachFns.push(() => element.removeEventListener(name, heard))
      }
    }
  }
  function endDiag() {
    const summary = diag.marks.join(', ')
    diag.startedAt = null
    diag.detachFns.splice(0).forEach((detach) => detach())
    return summary
  }

  // ---- 原站頁面的零件定位 -----------------------------------------------------------------
  function appRoot() {
    return document.querySelector('ytmusic-app')
  }
  // YouTube 播放器本體（播放／暫停／跳轉／時間／音量）；未就緒時回傳 null。
  function moviePlayer() {
    const element = document.getElementById('movie_player')
    return typeof element?.getPlayerState === 'function' ? element : null
  }
  function playerBar() {
    return document.querySelector('ytmusic-player-bar')
  }
  // 播放列自己的按鈕（隨機、循環）要等它建好才按得到：指令可能比按鈕早到，最多等 3 秒。
  async function tapBarButton(name) {
    for (let waited = 0; waited < 3000; waited += 50) {
      const button = playerBar()?.querySelector(`.${name}`)
      if (button) {
        button.click()
        return true
      }
      await sleep(50)
    }
    return false
  }
  // 原站的狀態倉庫：佇列（歌曲、正在播哪首、循環、隨機）、按讚、播放器狀態都在裏面。
  function queueStore() {
    return document.querySelector('ytmusic-player-queue')?.queue?.store?.store ?? null
  }
  function storeSnapshot() {
    try {
      return queueStore()?.getState?.() ?? null
    } catch {
      return null
    }
  }
  function mediaElement() {
    return document.querySelector('video.html5-main-video') ?? document.querySelector('video')
  }
  // 播放頁的「歌曲／影片」切換：playback-mode 表示目前選哪邊（ATV_PREFERRED 為歌曲、
  // OMV_PREFERRED 為 MV），selected-item-has-video 表示這首歌有沒有影片。
  function avToggle() {
    return document.querySelector('ytmusic-av-toggle')
  }

  // 頁面可用了沒有：設定、應用、播放器、倉庫四樣齊全才算就緒，之前每 200 毫秒看一次。
  const pageReady = new Promise((resolve) => {
    const probe = () => {
      if (window.ytcfg?.get?.('INNERTUBE_CONTEXT') && appRoot() && moviePlayer() && queueStore()) resolve()
      else setTimeout(probe, 200)
    }
    probe()
  })

  // ---- 向 YouTube Music 發問（與原站自己的問法相同） --------------------------------------
  let preferredLanguage = null
  const hasSession = () => !!window.ytcfg?.get?.('LOGGED_IN')
  // 已登入時，原站以工作階段 cookie 的雜湊（SAPISIDHASH）簽署請求，這裏照做；
  // cookie 本身不離開本頁，送往 YouTube 的只有雜湊，與原站相同。
  const MUSIC_ORIGIN = 'https://music.youtube.com'
  async function authHeaders() {
    if (!hasSession()) return {}
    const cookie = document.cookie
      .split('; ')
      .find((c) => c.startsWith('SAPISID=') || c.startsWith('__Secure-3PAPISID='))
    if (!cookie) return {}
    const now = Math.floor(Date.now() / 1000)
    const digest = await crypto.subtle.digest(
      'SHA-1',
      new TextEncoder().encode(`${now} ${cookie.split('=')[1]} ${MUSIC_ORIGIN}`),
    )
    const hash = [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, '0')).join('')
    return { Authorization: `SAPISIDHASH ${now}_${hash}`, 'X-Goog-AuthUser': '0', 'X-Origin': MUSIC_ORIGIN }
  }
  async function callInnertube(endpoint, body) {
    await pageReady
    const context = structuredClone(window.ytcfg.get('INNERTUBE_CONTEXT'))
    if (preferredLanguage) context.client.hl = preferredLanguage
    const visitor = window.ytcfg.get('VISITOR_DATA')
    const response = await nativeFetch(`/youtubei/v1/${endpoint}?prettyPrint=false`, {
      method: 'POST',
      credentials: 'same-origin',
      headers: {
        'Content-Type': 'application/json',
        'X-Youtube-Client-Name': String(window.ytcfg.get('INNERTUBE_CONTEXT_CLIENT_NAME') ?? 67),
        'X-Youtube-Client-Version': context.client.clientVersion,
        ...(visitor ? { 'X-Goog-Visitor-Id': visitor } : {}),
        ...(await authHeaders()),
      },
      body: encodeJson({ context, ...body }),
    })
    if (!response.ok) throw new Error(`${endpoint}: ${response.status}`)
    return nativeResponseJson.call(response)
  }

  // ---- 把 YouTube Music 的回應翻成駕駛室介面的形狀 ----------------------------------------
  // 文字欄位有兩種寫法：純字串，或一段段 runs 拼起來。
  function readText(t) {
    return typeof t === 'string' ? t : (t?.simpleText ?? t?.runs?.map((run) => run.text).join('') ?? '')
  }
  // 取一張約 size 像素的圖：Google 圖床的網址自帶尺寸參數（=w60-h60-…、=s192），改寫即可；
  // 影片縮圖則取最闊的一張。
  function pickArtwork(thumbnails, size = 544) {
    const usable = (thumbnails ?? []).filter((each) => each?.url)
    if (!usable.length) return null
    let url = usable.reduce((a, b) => ((b.width ?? 0) > (a.width ?? 0) ? b : a)).url
    if (url.startsWith('//')) url = `https:${url}`
    if (/googleusercontent\.com|ggpht\.com/.test(url)) {
      url = url.replace(/=w\d+-h\d+/, `=w${size}-h${size}`).replace(/=s\d+(?=[-?]|$)/, `=s${size}`)
    }
    return url
  }
  function artworkSources(renderer) {
    return (
      renderer?.thumbnail?.musicThumbnailRenderer?.thumbnail?.thumbnails ??
      renderer?.thumbnailRenderer?.musicThumbnailRenderer?.thumbnail?.thumbnails ??
      renderer?.thumbnail?.thumbnails ??
      renderer?.thumbnail?.croppedSquareThumbnailRenderer?.thumbnail?.thumbnails ??
      null
    )
  }
  // 原站的頁面種類／影片種類，對應到介面用的短名。
  const PAGE_KINDS = {
    MUSIC_PAGE_TYPE_ALBUM: 'album',
    MUSIC_PAGE_TYPE_AUDIOBOOK: 'album',
    MUSIC_PAGE_TYPE_PLAYLIST: 'playlist',
    MUSIC_PAGE_TYPE_ARTIST: 'artist',
    MUSIC_PAGE_TYPE_LIBRARY_ARTIST: 'artist',
    MUSIC_PAGE_TYPE_USER_CHANNEL: 'channel',
    MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE: 'podcast',
  }
  const VIDEO_KINDS = {
    MUSIC_VIDEO_TYPE_ATV: 'song',
    MUSIC_VIDEO_TYPE_OMV: 'video',
    MUSIC_VIDEO_TYPE_UGC: 'video',
    MUSIC_VIDEO_TYPE_OFFICIAL_SOURCE_MUSIC: 'video',
    MUSIC_VIDEO_TYPE_PODCAST_EPISODE: 'episode',
  }
  const pageKindOf = (browseEndpoint) =>
    browseEndpoint?.browseEndpointContextSupportedConfigs?.browseEndpointContextMusicConfig?.pageType ?? null
  const videoKindOf = (watchEndpoint) =>
    watchEndpoint?.watchEndpointMusicSupportedConfigs?.watchEndpointMusicConfig?.musicVideoType ?? null
  // 一個「去某頁」的目標。
  function browseTarget(endpoint) {
    const target = endpoint?.browseEndpoint
    return target?.browseId ? { id: target.browseId, ...(target.params ? { params: target.params } : {}) } : null
  }
  // 一個「播它」的目標：一首歌（在清單中的位置），或整個清單（隨機／電台用原站自己的參數）。
  function watchTarget(endpoint) {
    const watch = endpoint?.watchEndpoint
    if (watch?.videoId || watch?.playlistId) {
      return {
        ...(watch.videoId ? { video: watch.videoId } : {}),
        ...(watch.playlistId ? { playlist: watch.playlistId } : {}),
        ...(watch.params ? { params: watch.params } : {}),
        ...(typeof watch.index === 'number' ? { index: watch.index } : {}),
      }
    }
    const list = endpoint?.watchPlaylistEndpoint
    return list?.playlistId ? { playlist: list.playlistId, ...(list.params ? { params: list.params } : {}) } : null
  }
  // 縮圖上播放按鈕指向的目標。
  function overlayWatch(renderer) {
    return (
      (renderer?.overlay ?? renderer?.thumbnailOverlay)?.musicItemThumbnailOverlayRenderer?.content
        ?.musicPlayButtonRenderer?.playNavigationEndpoint ?? null
    )
  }
  // 一段文字裏第一個連去指定種類頁面的片段（例如歌曲的歌手、所屬專輯）。
  function linkedPage(texts, kinds) {
    for (const t of texts) {
      for (const run of t?.runs ?? []) {
        if (kinds.includes(PAGE_KINDS[pageKindOf(run.navigationEndpoint?.browseEndpoint)]))
          return browseTarget(run.navigationEndpoint)
      }
    }
    return null
  }
  const hasExplicitBadge = (badges) =>
    (badges ?? []).some((badge) => badge?.musicInlineBadgeRenderer?.icon?.iconType === 'MUSIC_EXPLICIT_BADGE')
  // 原站以數字寫的 ARGB 顏色，轉成 #rrggbb。
  function argbToCss(argb) {
    const value = Number(argb)
    return Number.isFinite(value) && value > 0 ? `#${(value & 0xffffff).toString(16).padStart(6, '0')}` : null
  }

  // 卡片（專輯／播放清單／歌手／影片），與其他卡片並排顯示的那種。
  function convertCard(r) {
    const target = browseTarget(r.navigationEndpoint)
    const play = watchTarget(overlayWatch(r)) ?? watchTarget(r.navigationEndpoint)
    const watch = r.navigationEndpoint?.watchEndpoint
    const kind =
      PAGE_KINDS[pageKindOf(r.navigationEndpoint?.browseEndpoint)] ??
      VIDEO_KINDS[videoKindOf(watch)] ??
      (watch ? 'video' : null)
    if (!kind) return null
    return {
      kind,
      title: readText(r.title),
      subtitle: readText(r.subtitle),
      image: pickArtwork(artworkSources(r)),
      ...(target && { browse: target }),
      ...(play && { play }),
      ...(watch?.videoId ? { video: watch.videoId } : {}),
      ...(kind === 'song' || kind === 'video'
        ? { artist: linkedPage([r.subtitle], ['artist', 'channel']) ?? undefined }
        : {}),
      explicit: hasExplicitBadge(r.subtitleBadges),
    }
  }
  // 一行（歌曲，或搜尋／清單找得到的任何東西）：幾欄文字、長度、播放目標。
  function convertRow(r) {
    const columns = (r.flexColumns ?? []).map((c) => c.musicResponsiveListItemFlexColumnRenderer?.text)
    const titleRun = columns[0]?.runs?.[0]
    const play =
      watchTarget(overlayWatch(r)) ?? watchTarget(titleRun?.navigationEndpoint) ?? watchTarget(r.navigationEndpoint) ?? null
    const watchEndpoint =
      overlayWatch(r)?.watchEndpoint ?? titleRun?.navigationEndpoint?.watchEndpoint ?? r.navigationEndpoint?.watchEndpoint
    const target = browseTarget(r.navigationEndpoint)
    const video = r.playlistItemData?.videoId ?? watchEndpoint?.videoId ?? null
    const kind =
      (video ? (VIDEO_KINDS[videoKindOf(watchEndpoint)] ?? 'song') : null) ??
      PAGE_KINDS[pageKindOf(r.navigationEndpoint?.browseEndpoint)] ??
      null
    if (!kind) return null
    return {
      kind,
      title: readText(columns[0]),
      subtitle: columns.slice(1).map(readText).filter(Boolean).join(' • '),
      image: pickArtwork(artworkSources(r), 226),
      ...(target && { browse: target }),
      ...(play && { play }),
      ...(video && { video }),
      ...(video ? { artist: linkedPage(columns.slice(1), ['artist', 'channel']) ?? undefined } : {}),
      ...(video ? { album: linkedPage(columns.slice(1), ['album']) ?? undefined } : {}),
      duration: readText(r.fixedColumns?.[0]?.musicResponsiveListItemFixedColumnRenderer?.text),
      explicit: hasExplicitBadge(r.badges),
      rank: readText(r.index) || readText(r.customIndexColumn?.musicCustomIndexColumnRenderer?.text),
    }
  }
  // 心情／曲風按鈕（或探索頁自己的：新發行、排行榜、心情與曲風）。
  function convertButton(r) {
    const target = browseTarget(r.clickCommand)
    return target
      ? {
          kind: 'mood',
          title: readText(r.buttonText),
          subtitle: '',
          browse: target,
          color: argbToCss(r.solid?.leftStripeColor) ?? undefined,
        }
      : null
  }
  // 首頁列出的 Podcast 單集。
  function convertEpisode(r) {
    const play = watchTarget(r.onTap) ?? watchTarget(overlayWatch(r))
    return play
      ? {
          kind: 'episode',
          title: readText(r.title),
          subtitle: readText(r.subtitle),
          image: pickArtwork(artworkSources(r)),
          play,
          ...(play.video ? { video: play.video } : {}),
        }
      : null
  }
  // 依 renderer 種類分派到對應的轉換；讀不懂的一項直接略過，不拖垮整頁。
  const ITEM_CONVERTERS = {
    musicTwoRowItemRenderer: convertCard,
    musicResponsiveListItemRenderer: convertRow,
    musicNavigationButtonRenderer: convertButton,
    musicMultiRowListItemRenderer: convertEpisode,
  }
  function convertItem(content) {
    try {
      for (const [field, convert] of Object.entries(ITEM_CONVERTERS)) {
        if (content?.[field]) return convert(content[field])
      }
    } catch {
      // 讀不懂的一項略過。
    }
    return null
  }
  const convertItems = (contents) => (contents ?? []).map(convertItem).filter((each) => each?.title)

  // 一頁的各個區塊，照原站的排法。
  function convertSections(contents) {
    const found = []
    for (const content of contents ?? []) {
      const carousel = content.musicCarouselShelfRenderer ?? content.musicImmersiveCarouselShelfRenderer
      const shelf = content.musicShelfRenderer ?? content.musicPlaylistShelfRenderer
      const grid = content.gridRenderer
      const about = content.musicDescriptionShelfRenderer
      if (carousel) {
        const header =
          carousel.header?.musicCarouselShelfBasicHeaderRenderer ??
          carousel.header?.musicImmersiveCarouselShelfBasicHeaderRenderer
        const list = convertItems(carousel.contents)
        if (!list.length) continue
        const rows = carousel.contents?.[0]?.musicResponsiveListItemRenderer
        const buttons = carousel.contents?.[0]?.musicNavigationButtonRenderer
        const more = browseTarget(header?.moreContentButton?.buttonRenderer?.navigationEndpoint)
        found.push({
          title: readText(header?.title),
          strapline: readText(header?.strapline),
          style: buttons ? 'moodRows' : rows ? 'columns' : 'shelf',
          items: list,
          ...(more && { more }),
        })
      } else if (shelf) {
        const list = convertItems(shelf.contents)
        if (!list.length) continue
        const more = browseTarget(shelf.bottomEndpoint)
        found.push({ title: readText(shelf.title), style: 'songs', items: list, ...(more && { more }) })
      } else if (grid) {
        const list = convertItems(grid.items)
        if (!list.length) continue
        const buttons = grid.items?.[0]?.musicNavigationButtonRenderer
        found.push({
          title: readText(grid.header?.gridHeaderRenderer?.title),
          style: buttons ? 'moods' : 'shelf',
          items: list,
        })
      } else if (about) {
        const words = readText(about.description)
        if (words) found.push({ title: readText(about.header), style: 'about', items: [], text: words })
      } else if (content.itemSectionRenderer) {
        found.push(...convertSections(content.itemSectionRenderer.contents))
      }
    }
    return found
  }
  function convertChips(header) {
    return (header?.chipCloudRenderer?.chips ?? [])
      .map((chip) => chip.chipCloudChipRenderer)
      .filter(Boolean)
      .map((chip) => {
        const params =
          chip.navigationEndpoint?.browseEndpoint?.params ?? chip.navigationEndpoint?.searchEndpoint?.params
        return { label: readText(chip.text), ...(params ? { params } : {}), selected: Boolean(chip.isSelected) }
      })
      .filter((chip) => chip.label)
  }
  // 「載入更多」的續傳憑證，原站放在哪裏就從哪裏取。
  const continuationOf = (list) =>
    list?.continuations?.[0]?.nextContinuationData?.continuation ??
    list?.contents?.at?.(-1)?.continuationItemRenderer?.continuationEndpoint?.continuationCommand?.token ??
    null

  // 一頁的回應（單欄，或頁首加旁邊一欄），整理成區塊。
  function assemblePage(found) {
    const single =
      found?.contents?.singleColumnBrowseResultsRenderer?.tabs?.[0]?.tabRenderer?.content?.sectionListRenderer
    const double = found?.contents?.twoColumnBrowseResultsRenderer
    const list = single ?? double?.secondaryContents?.sectionListRenderer ?? found?.contents?.sectionListRenderer
    const header = found?.header?.musicHeaderRenderer ?? found?.header?.musicImmersiveHeaderRenderer
    // 頁面頂部背後的圖（首頁隨心情而變的那張）。
    const background = pickArtwork(found?.background?.musicThumbnailRenderer?.thumbnail?.thumbnails, 1280)
    return {
      title: readText(header?.title),
      ...(background && { background }),
      chips: convertChips(list?.header),
      sections: convertSections(list?.contents),
      ...(continuationOf(list) ? { more: continuationOf(list) } : {}),
    }
  }
  // 一頁的下一批區塊。
  function assembleMorePage(found) {
    const list = found?.continuationContents?.sectionListContinuation
    return { chips: [], sections: convertSections(list?.contents), ...(continuationOf(list) ? { more: continuationOf(list) } : {}) }
  }

  // ---- 各種查詢 ---------------------------------------------------------------------------
  async function queryHome({ chip, more }) {
    if (more) return assembleMorePage(await callInnertube('browse', { continuation: more }))
    return assemblePage(await callInnertube('browse', { browseId: 'FEmusic_home', ...(chip ? { params: chip } : {}) }))
  }
  async function queryExplore() {
    return assemblePage(await callInnertube('browse', { browseId: 'FEmusic_explore' }))
  }
  async function queryBrowse({ page }) {
    return assemblePage(
      await callInnertube('browse', { browseId: page.id, ...(page.params ? { params: page.params } : {}) }),
    )
  }

  // 搜尋：最佳結果（一張卡，連同它的歌曲），其餘逐行列出；或只看某一種。
  async function querySearch({ query, filter, more }) {
    if (more) {
      const found = await callInnertube('search', { continuation: more })
      const list = found?.continuationContents?.musicShelfContinuation
      return {
        topSongs: [],
        chips: [],
        items: convertItems(list?.contents),
        ...(continuationOf(list) ? { more: continuationOf(list) } : {}),
      }
    }
    const found = await callInnertube('search', { query, ...(filter ? { params: filter } : {}) })
    const list = found?.contents?.tabbedSearchResultsRenderer?.tabs?.[0]?.tabRenderer?.content?.sectionListRenderer
    let top = null
    let topSongs = []
    const rows = []
    let token = null
    for (const content of list?.contents ?? []) {
      const card = content.musicCardShelfRenderer
      const shelf = content.musicShelfRenderer
      if (card) {
        const target = browseTarget(card.title?.runs?.[0]?.navigationEndpoint) ?? browseTarget(card.onTap)
        const play =
          watchTarget(card.onTap) ??
          watchTarget(card.title?.runs?.[0]?.navigationEndpoint) ??
          watchTarget(overlayWatch(card))
        const watch = card.onTap?.watchEndpoint ?? card.title?.runs?.[0]?.navigationEndpoint?.watchEndpoint
        const kind =
          PAGE_KINDS[pageKindOf((card.title?.runs?.[0]?.navigationEndpoint ?? card.onTap)?.browseEndpoint)] ??
          (watch ? (VIDEO_KINDS[videoKindOf(watch)] ?? 'song') : null)
        if (kind) {
          top = {
            kind,
            title: readText(card.title),
            subtitle: readText(card.subtitle),
            image: pickArtwork(artworkSources(card)),
            ...(target && { browse: target }),
            ...(play && { play }),
            ...(watch?.videoId ? { video: watch.videoId } : {}),
          }
        }
        topSongs = convertItems(card.contents)
      } else if (shelf) {
        rows.push(...convertItems(shelf.contents))
        token = continuationOf(shelf) ?? token
      } else if (content.itemSectionRenderer) {
        rows.push(...convertItems(content.itemSectionRenderer.contents))
      }
    }
    return {
      ...(top && { top }),
      topSongs,
      chips: convertChips(list?.header),
      items: rows,
      ...(token && { more: token }),
    }
  }

  async function querySuggest({ query }) {
    if (!query.trim()) return { texts: [], items: [] }
    const found = await callInnertube('music/get_search_suggestions', { input: query })
    const texts = []
    const rows = []
    for (const part of found?.contents ?? []) {
      for (const content of part.searchSuggestionsSectionRenderer?.contents ?? []) {
        const words = readText(content.searchSuggestionRenderer?.suggestion)
        if (words) texts.push(words)
        else {
          const row = convertItem(content)
          if (row?.title) rows.push(row)
        }
      }
    }
    return { texts, items: rows }
  }

  // 專輯／播放清單頁：頁首（是甚麼、幾行說明、封面、介紹、播放／隨機／電台、
  // 是否已在資料庫）、歌曲清單，以及其餘區塊。
  async function queryCollection({ id, more }) {
    if (more) {
      const found = await callInnertube('browse', { continuation: more })
      const list =
        found?.onResponseReceivedActions?.[0]?.appendContinuationItemsAction?.continuationItems ??
        found?.continuationContents?.musicPlaylistShelfContinuation?.contents ??
        []
      const token =
        list.at(-1)?.continuationItemRenderer?.continuationEndpoint?.continuationCommand?.token ??
        found?.continuationContents?.musicPlaylistShelfContinuation?.continuations?.[0]?.nextContinuationData
          ?.continuation
      return { kind: 'playlist', title: '', tracks: convertItems(list), sections: [], ...(token && { more: token }) }
    }
    const found = await callInnertube('browse', { browseId: id })
    const double = found?.contents?.twoColumnBrowseResultsRenderer
    const head =
      double?.tabs?.[0]?.tabRenderer?.content?.sectionListRenderer?.contents?.[0]?.musicResponsiveHeaderRenderer ??
      double?.tabs?.[0]?.tabRenderer?.content?.sectionListRenderer?.contents?.[0]
        ?.musicEditablePlaylistDetailHeaderRenderer?.header?.musicResponsiveHeaderRenderer ??
      found?.header?.musicDetailHeaderRenderer
    const secondary = double?.secondaryContents?.sectionListRenderer?.contents ?? []
    const shelf = secondary.map((c) => c.musicShelfRenderer ?? c.musicPlaylistShelfRenderer).find(Boolean)
    let play = null
    let shuffle = null
    let radio = null
    let saved = null
    for (const button of head?.buttons ?? []) {
      if (button.musicPlayButtonRenderer) play = watchTarget(button.musicPlayButtonRenderer.playNavigationEndpoint)
      if (button.toggleButtonRenderer) saved = Boolean(button.toggleButtonRenderer.isToggled)
      for (const entry of button.menuRenderer?.items ?? []) {
        const menu = entry.menuNavigationItemRenderer
        const icon = menu?.icon?.iconType
        if (icon === 'MUSIC_SHUFFLE') shuffle = watchTarget(menu.navigationEndpoint)
        if (icon === 'MIX') radio = watchTarget(menu.navigationEndpoint)
      }
    }
    const kind = id.startsWith('MPRE') ? 'album' : 'playlist'
    const by = linkedPage([head?.straplineTextOne], ['artist', 'channel', 'album'])
    return {
      kind,
      title: readText(head?.title),
      subtitle: readText(head?.subtitle),
      second: readText(head?.secondSubtitle),
      by: readText(head?.straplineTextOne),
      ...(by && { byPage: by }),
      image: pickArtwork(artworkSources(head) ?? head?.thumbnail?.musicThumbnailRenderer?.thumbnail?.thumbnails),
      description: readText(head?.description?.musicDescriptionShelfRenderer?.description),
      ...(play && { play }),
      ...(shuffle && { shuffle }),
      ...(radio && { radio }),
      ...(play?.playlist ? { playlist: play.playlist } : {}),
      ...(hasSession() && saved !== null ? { saved } : {}),
      tracks: convertItems(shelf?.contents),
      sections: convertSections(secondary.filter((c) => !c.musicShelfRenderer && !c.musicPlaylistShelfRenderer)),
      ...(continuationOf(shelf) ? { more: continuationOf(shelf) } : {}),
    }
  }

  async function queryArtist({ id }) {
    const found = await callInnertube('browse', { browseId: id })
    const head = found?.header?.musicImmersiveHeaderRenderer ?? found?.header?.musicVisualHeaderRenderer
    const list =
      found?.contents?.singleColumnBrowseResultsRenderer?.tabs?.[0]?.tabRenderer?.content?.sectionListRenderer
    const shuffle = watchTarget(head?.playButton?.buttonRenderer?.navigationEndpoint)
    const radio = watchTarget(head?.startRadioButton?.buttonRenderer?.navigationEndpoint)
    return {
      name: readText(head?.title),
      description: readText(head?.description),
      image: pickArtwork(
        artworkSources(head) ?? head?.foregroundThumbnail?.musicThumbnailRenderer?.thumbnail?.thumbnails,
        1440,
      ),
      subscribers: readText(head?.subscriptionButton?.subscribeButtonRenderer?.subscriberCountText),
      ...(shuffle && { shuffle }),
      ...(radio && { radio }),
      sections: convertSections(list?.contents),
    }
  }

  // 資料庫的各個清單（需登入），每個都是原站自己的頁面。
  const LIBRARY_SHELVES = {
    playlists: 'FEmusic_liked_playlists',
    songs: 'FEmusic_liked_videos',
    albums: 'FEmusic_liked_albums',
    artists: 'FEmusic_library_corpus_track_artists',
    subscriptions: 'FEmusic_library_corpus_artists',
    history: 'FEmusic_history',
  }
  async function queryLibrary({ shelf }) {
    if (!hasSession()) return { chips: [], sections: [] }
    return assemblePage(await callInnertube('browse', { browseId: LIBRARY_SHELVES[shelf] ?? LIBRARY_SHELVES.playlists }))
  }

  // 歌曲播放頁的分頁（接下來、歌詞、留言、相關）：後兩者各自開啟的頁面。
  async function watchTabs(video) {
    const found = await callInnertube('next', { videoId: video, isAudioOnly: true })
    const tabs =
      found?.contents?.singleColumnMusicWatchNextResultsRenderer?.tabbedRenderer?.watchNextTabbedResultsRenderer
        ?.tabs ?? []
    const page = (prefix) =>
      tabs
        .map((tab) => tab.tabRenderer)
        .find((tab) => !tab?.unselectable && tab?.endpoint?.browseEndpoint?.browseId?.startsWith(prefix))?.endpoint
        ?.browseEndpoint?.browseId ?? null
    return { lyrics: page('MPLYt'), related: page('MPTRt') }
  }
  async function queryLyrics({ video }) {
    const { lyrics: page } = await watchTabs(video)
    if (!page) return { text: '', source: '' }
    const found = await callInnertube('browse', { browseId: page })
    const shelf = (found?.contents?.sectionListRenderer?.contents ?? [])
      .map((c) => c.musicDescriptionShelfRenderer)
      .find(Boolean)
    return { text: readText(shelf?.description), source: readText(shelf?.footer) }
  }
  async function queryRelated({ video }) {
    const { related: page } = await watchTabs(video)
    if (!page) return { chips: [], sections: [] }
    const found = await callInnertube('browse', { browseId: page })
    return { chips: [], sections: convertSections(found?.contents?.sectionListRenderer?.contents) }
  }

  const QUERY_HANDLERS = {
    home: queryHome,
    explore: queryExplore,
    browse: queryBrowse,
    search: querySearch,
    suggest: querySuggest,
    collection: queryCollection,
    artist: queryArtist,
    library: queryLibrary,
    lyrics: queryLyrics,
    related: queryRelated,
  }
  // 回答一個問題；失敗時隔一會兒再問一次（例如連線一時中斷），兩次都失敗才報失敗。
  async function handleQuestion(id, question) {
    const handler = QUERY_HANDLERS[question?.ask]
    if (!handler) {
      sendHost({ answer: id, failed: true })
      return
    }
    for (const wait of [0, 600]) {
      if (wait) await sleep(wait)
      try {
        sendHost({ answer: id, [question.ask]: await handler(question) })
        return
      } catch {
        // 再試一次，或報失敗。
      }
    }
    sendHost({ answer: id, failed: true })
  }

  // ---- 播放狀態 ---------------------------------------------------------------------------
  // YouTube 播放器的狀態碼。
  const PS_UNSTARTED = -1
  const PS_ENDED = 0
  const PS_PLAYING = 1
  const PS_PAUSED = 2
  const PS_BUFFERING = 3
  const PS_CUED = 5
  function currentVideoId() {
    try {
      return moviePlayer()?.getVideoData?.()?.video_id || null
    } catch {
      return null
    }
  }
  function playerStateCode() {
    try {
      return moviePlayer()?.getPlayerState?.() ?? PS_UNSTARTED
    } catch {
      return PS_UNSTARTED
    }
  }
  // 聲音真的出來了沒有：媒體元素在播、時間在走、資料夠用。
  function isAudible() {
    const element = mediaElement()
    return Boolean(element && !element.paused && element.currentTime > 0.05 && element.readyState >= 3)
  }

  // 駕駛室想不想它播：按了播放（或點歌、下一首、上一首），而不是暫停。兩首歌之間
  // （一首播完、下一首未開始）與載入期間，都當作播放中、等聲音出來。
  let playIntent = false
  // 已出過聲的那首歌：載入只指等第一聲；暫停後續播或跳轉，聲音轉眼便回來，
  // 原站播放器也不會為此顯示等待。
  let soundedVideo = null
  // 想播但卡在兩首之間（播完／未開始／已備好）是從何時起：短暫是去下一首的路上，
  // 太久便是停了（佇列到尾）。
  let betweenSince = null
  const BETWEEN_LIMIT_MS = 4000
  function computePlaying() {
    const code = playerStateCode()
    if (code === PS_PLAYING || code === PS_BUFFERING) return true
    if (code === PS_PAUSED) return false
    if (!playIntent) return false
    betweenSince ??= performance.now()
    return performance.now() - betweenSince < BETWEEN_LIMIT_MS
  }
  function computeLoading() {
    const video = currentVideoId()
    if (playerStateCode() === PS_PLAYING && isAudible()) soundedVideo = video
    return computePlaying() && video !== soundedVideo
  }
  // 載入期間勤看一點：聲音一出來便立刻再回報。
  let loadingTimer = null
  function armLoadingWatch() {
    if (loadingTimer) return
    const since = performance.now()
    loadingTimer = setInterval(() => {
      if (computeLoading() && performance.now() - since < 30000) return
      clearInterval(loadingTimer)
      loadingTimer = null
      reportPlayback()
    }, 120)
  }

  // 切歌進行中（點歌、跳首、跳到佇列某首）：途中播放器會經過「無歌／未開始／緩衝」，
  // 這些都不回報，只報最後落點（新歌，播放中或載入中）。
  let changeDepth = 0
  async function runChange(change) {
    changeDepth++
    try {
      await change()
    } finally {
      changeDepth--
      reportPlayback()
    }
  }
  // 等到歌已不是 before、且原站佇列裏有它（回報要用它的歌名、歌手），或等滿 6 秒。
  function waitSongChange(before) {
    return new Promise((resolve) => {
      const since = performance.now()
      const look = setInterval(() => {
        const now = currentVideoId()
        const known = now && now !== before && queueEntries().some((entry) => panelFor(entry, now))
        if (known || performance.now() - since > 6000) {
          clearInterval(look)
          resolve()
        }
      }, 40)
    })
  }

  // 一次點歌花了多久：到原站拿到歌為止、到聲音出來為止；只報時間，主機寫入日誌。
  function measurePlay(started, queued, action, before) {
    const done = (sounding) => sendHost({ timing: { action, queued, sounding, steps: endDiag() } })
    const check = () => {
      const moved = before === null || currentVideoId() !== before
      if (moved && playerStateCode() === PS_PLAYING && isAudible()) {
        clearInterval(looking)
        clearTimeout(giveUp)
        done(Math.round(performance.now() - started))
      }
    }
    const looking = setInterval(check, 30)
    const giveUp = setTimeout(() => {
      clearInterval(looking)
      done(null)
    }, 20000)
    check()
  }

  // 原站自己跳去一首歌或一個清單（與在原站點它相同）：它的佇列、電台、自動播放都照舊。
  function navigatePage(endpoint) {
    appRoot()?.dispatchEvent(new CustomEvent('yt-navigate', { bubbles: true, composed: true, detail: { endpoint } }))
  }
  function endpointFor(watch) {
    return watch.video
      ? {
          watchEndpoint: {
            videoId: watch.video,
            ...(watch.playlist ? { playlistId: watch.playlist } : {}),
            ...(watch.params ? { params: watch.params } : {}),
            ...(typeof watch.index === 'number' ? { index: watch.index } : {}),
          },
        }
      : { watchPlaylistEndpoint: { playlistId: watch.playlist, ...(watch.params ? { params: watch.params } : {}) } }
  }

  // 由原站自己手動切歌（點歌、跳首、跳佇列），並計時。
  function performChange(action, move) {
    return runChange(async () => {
      await pageReady
      // 一首歌播到後段按「上一首」，是回到這首的開頭（原站自己的做法），不算切歌。
      if (action === 'previous' && (Number(moviePlayer()?.getCurrentTime?.()) || 0) > 3) {
        moviePlayer()?.seekTo(0, true)
        return
      }
      const started = performance.now()
      const before = currentVideoId()
      playIntent = true
      soundedVideo = null
      betweenSince = null
      beginDiag()
      move()
      await waitSongChange(before)
      measurePlay(started, Math.round(performance.now() - started), action, before)
    })
  }

  const queueEntries = () => storeSnapshot()?.queue?.items ?? []
  // 佇列一項的歌：它自己的，或（一項同時有歌曲版與 MV 版時）與 video 相符的那個
  // （正在播的那個），否則原站先顯示的那個。指定了 video 而兩者都不符，則沒有。
  function panelFor(entry, video = null) {
    const own = entry?.playlistPanelVideoRenderer
    const wrapper = entry?.playlistPanelVideoWrapperRenderer
    const candidates = [
      own ?? wrapper?.primaryRenderer?.playlistPanelVideoRenderer,
      ...(wrapper?.counterpart ?? []).map((each) => each?.counterpartRenderer?.playlistPanelVideoRenderer),
    ].filter(Boolean)
    if (video) return candidates.find((each) => each.videoId === video) ?? null
    return candidates[0] ?? null
  }

  // 駕駛室要求的音量（0 至 100；null 表示用原站自己的）。原站每載入一首歌便把自己
  // 存好的音量放回去，所以那時再設一次，也寫進原站存音量的位置。
  let cabVolume = null
  function applyCabVolume() {
    const p = moviePlayer()
    if (cabVolume === null || !p) return
    if (Number(p.getVolume?.()) !== cabVolume) p.setVolume(cabVolume)
    if (p.isMuted?.()) p.unMute()
    try {
      const now = Date.now()
      localStorage.setItem(
        'yt-player-volume',
        encodeJson({ data: encodeJson({ volume: cabVolume, muted: false }), expiration: now + 30 * 86400000, creation: now }),
      )
    } catch {
      // 存不下也沒關係：每首歌載入時仍會再設一次。
    }
  }

  // ---- 駕駛室的控制指令 -------------------------------------------------------------------
  const COMMANDS = {
    play: ({ watch }) => {
      if (watch) return performChange('play', () => navigatePage(endpointFor(watch)))
      playIntent = true
      betweenSince = null
      return pageReady.then(() => moviePlayer()?.playVideo())
    },
    pause: async () => {
      await pageReady
      playIntent = false
      moviePlayer()?.pauseVideo()
    },
    // 播放器自己的下一首／上一首，走原站佇列（與播放列按鈕相同，而按鈕未必已建好）。
    next: () => performChange('next', () => moviePlayer()?.nextVideo()),
    // 一首歌頭幾秒內是上一首，之後是回到開頭（原站自己的「上一首」）。
    previous: () => performChange('previous', () => moviePlayer()?.previousVideo()),
    seek: async ({ seconds }) => {
      await pageReady
      moviePlayer()?.seekTo(Math.max(0, Number(seconds) || 0), true)
      reportPlayback()
    },
    volume: async ({ percent }) => {
      await pageReady
      cabVolume = Math.round(Math.min(100, Math.max(0, Number(percent) || 0)))
      applyCabVolume()
      reportPlayback()
    },
    // 播放列自己的隨機開關，未如要求時才按。原站網頁版隨機是把整個佇列打亂、
    // 由第一首播起（關掉隨機則佇列還原、也是由第一首）：算一次切歌。
    shuffle: async ({ on }) => {
      await pageReady
      if (Boolean(storeSnapshot()?.queue?.shuffleEnabled) === Boolean(on)) return reportPlayback()
      return performChange('shuffle', () => tapBarButton('shuffle'))
    },
    // 播放列自己的循環是關→全部→單曲輪流按：按到如要求為止，每按一次等倉庫收下
    // 才按下一次（最多等 1 秒）。若固定隔一小段便再按、倉庫還未收下，按壓便會繞圈：
    // 關、全部、單曲、又關。倉庫始終不收的按壓，不再按下去。
    repeat: async ({ mode }) => {
      await pageReady
      const want = { off: 'NONE', all: 'ALL', one: 'ONE' }[mode] ?? 'NONE'
      const now = () => storeSnapshot()?.queue?.repeatMode ?? 'NONE'
      for (let pressed = 0; pressed < 3 && now() !== want; pressed++) {
        const before = now()
        if (!(await tapBarButton('repeat'))) break
        for (let waited = 0; waited < 1000 && now() === before; waited += 50) {
          await sleep(50)
        }
        if (now() === before) break
      }
      reportPlayback()
    },
    // 佇列裏的一首：用佇列自己的跳法，與在原站點它相同。
    jump: ({ index }) => {
      const endpoint = panelFor(queueEntries()[Number(index)])?.navigationEndpoint
      return endpoint ? performChange('jump', () => navigatePage(endpoint)) : Promise.resolve()
    },
    like: async ({ video, like }) => {
      const endpoint = { like: 'like/like', dislike: 'like/dislike' }[like] ?? 'like/removelike'
      await callInnertube(endpoint, { target: { videoId: video } })
      likeOverrides.set(video, like)
      reportPlayback()
    },
    save: async ({ playlist, on }) => {
      await callInnertube(on ? 'like/like' : 'like/removelike', { target: { playlistId: playlist } })
    },
    // 把一首歌放進佇列（正在播的之後，或佇列末尾），與原站自己的 ⋮ 選單
    // （下一首播放／加入佇列）相同：先向原站取它的佇列項，再加進原站佇列。
    queue: async ({ video, next }) => {
      await pageReady
      const found = await callInnertube('music/get_queue', { videoIds: [video] })
      const entry = found?.queueDatas?.[0]?.content
      const now = storeSnapshot()?.queue
      if (!entry || !now) throw new Error('not queued')
      if (typeof found.queueContextParams === 'string') {
        queueStore().dispatch({ type: 'SET_QUEUE_CONTEXT_PARAMS', payload: found.queueContextParams })
      }
      queueStore().dispatch({
        type: 'ADD_ITEMS',
        payload: {
          nextQueueItemId: now.nextQueueItemId,
          index: next ? Math.max(0, Number(now.selectedItemIndex) || 0) + 1 : now.items.length,
          items: [entry],
          shouldAssignIds: true,
        },
      })
      reportPlayback()
    },
    // 「歌曲／影片」切換：按原站自己的（歌曲是起始那邊，播歌曲；影片播 MV，
    // 畫面在「正在播放」裏顯示）。
    video: async ({ on }) => {
      await pageReady
      avToggle()
        ?.querySelector(on ? '.video-button' : '.song-button')
        ?.click()
      setTimeout(reportPlayback, 300)
    },
    language: ({ code }) => {
      // 語言標籤（de、pt-PT、zh-TW），與原站 hl 的寫法相同；主機只放行這種形狀。
      preferredLanguage = typeof code === 'string' && /^[a-zA-Z]{2,3}(-[a-zA-Z0-9]{2,4}){0,2}$/.test(code) ? code : null
      return Promise.resolve()
    },
  }

  // ---- 正在播甚麼 -------------------------------------------------------------------------
  // 在這裏改過的按讚，按歌曲記下（其餘由原站倉庫說了算）。
  const likeOverrides = new Map()
  const LIKE_WORDS = { LIKE: 'like', DISLIKE: 'dislike' }
  function likeWordFor(video) {
    if (likeOverrides.has(video)) return likeOverrides.get(video)
    const stored = storeSnapshot()?.likeStatus?.videos?.[video] ?? playerBar()?.likeButtonRenderer?.likeStatus
    return LIKE_WORDS[stored] ?? 'none'
  }

  // 佇列裏的一首，如「接下來」清單裏顯示的。
  function convertQueued(entry) {
    const r = panelFor(entry)
    if (!r?.videoId) return null
    const watch = r.navigationEndpoint?.watchEndpoint
    return {
      kind: VIDEO_KINDS[videoKindOf(watch)] ?? 'song',
      title: readText(r.title),
      subtitle: readText(r.shortBylineText) || readText(r.longBylineText),
      image: pickArtwork(r.thumbnail?.thumbnails, 226),
      video: r.videoId,
      duration: readText(r.lengthText),
    }
  }
  // 正在播的那首，如「正在播放」顯示的：取自佇列裏它自己的那一項（歌手、專輯、封面），
  // 長度用播放器的。
  function describeTrack(entry, video) {
    const r = panelFor(entry, video)
    const watch = r?.navigationEndpoint?.watchEndpoint
    const kind = VIDEO_KINDS[videoKindOf(watch)] ?? 'song'
    // 「歌手 • 專輯 • 年份」：先歌手，後專輯（影片的話後面是觀看次數）。
    const parts = (r?.longBylineText?.runs ?? []).reduce(
      (all, run) => {
        if (run.text === ' • ') all.push([])
        else all.at(-1).push(run)
        return all
      },
      [[]],
    )
    const words = (runs) => runs?.map((run) => run.text).join('') ?? ''
    const albumRuns = parts.find((runs) =>
      runs.some((run) => PAGE_KINDS[pageKindOf(run.navigationEndpoint?.browseEndpoint)] === 'album'),
    )
    const data = moviePlayer()?.getVideoData?.() ?? {}
    return {
      video,
      title: readText(r?.title) || data.title || '',
      artists: words(parts[0]) || data.author || '',
      ...(linkedPage([r?.longBylineText], ['artist', 'channel'])
        ? { artist: linkedPage([r?.longBylineText], ['artist', 'channel']) }
        : {}),
      album: words(albumRuns),
      ...(linkedPage([r?.longBylineText], ['album']) ? { albumPage: linkedPage([r?.longBylineText], ['album']) } : {}),
      image: pickArtwork(r?.thumbnail?.thumbnails, 1080),
      duration: Number(moviePlayer()?.getDuration?.()) || 0,
      kind,
      like: likeWordFor(video),
      // 有沒有畫面可顯示：原站的「歌曲／影片」切換表明這首歌有影片（MV）。
      hasVideo: Boolean(avToggle()?.hasAttribute('selected-item-has-video')),
    }
  }

  // 回報串行化：一次未報完，下一次排隊，避免新舊次序倒轉。
  let reportChain = Promise.resolve()
  function reportPlayback() {
    reportChain = reportChain
      .then(async () => {
        if (changeDepth > 0) return
        await pageReady
        const p = moviePlayer()
        const video = currentVideoId()
        const all = queueEntries()
        if (!video || !p) {
          // 佇列空了才算甚麼都沒播（兩首之間播放器會短暫沒有歌）。
          if (!all.length) sendHost({ playback: null })
          return
        }
        const at = all.findIndex((entry) => panelFor(entry, video))
        const index = at >= 0 ? at : Math.max(0, Number(storeSnapshot()?.queue?.selectedItemIndex) || 0)
        const start = Math.max(0, index - 20)
        const queue = all
          .slice(start, start + 100)
          .map(convertQueued)
          .filter(Boolean)
        const loading = computeLoading()
        if (loading) armLoadingWatch()
        const now = storeSnapshot()
        sendHost({
          playback: {
            track: describeTrack(all[index], video),
            playing: computePlaying(),
            loading,
            position: Math.max(0, Number(p.getCurrentTime?.()) || 0),
            duration: Number(p.getDuration?.()) || 0,
            shuffle: Boolean(now?.queue?.shuffleEnabled),
            repeat: { ALL: 'all', ONE: 'one' }[now?.queue?.repeatMode] ?? 'off',
            volume: typeof p.getVolume === 'function' ? (p.isMuted?.() ? 0 : Number(p.getVolume()) / 100) : null,
            video: avToggle()?.getAttribute('playback-mode') === 'OMV_PREFERRED',
            queue,
            start,
            index,
            from: readText(now?.queue?.header?.subtitle),
            ad: Boolean(now?.player?.adPlaying),
          },
        })
      })
      .catch(() => {})
  }

  // ---- 車廂音響、主機訊息分派、帳戶 -------------------------------------------------------
  // 貨車自己的喇叭（cab_sound.js，先載入）：把播放器的媒體元素交給它，
  // 喇叭位置、頭部與鏡頭位置由主機告訴它。
  const cabSound = window.westplayCabSound?.(() => mediaElement(), sendHost)
  if (cabSound) setInterval(() => cabSound.tick(), 250)
  const CAB_COMMANDS = {
    speakers: (data) => cabSound?.speakers(data.speakers),
    head: (data) => cabSound?.head(data),
    outside: (data) => cabSound?.outside(data.on, data.distance),
    equalizer: (data) => cabSound?.equalizer(data),
    spectrum: (data) => cabSound?.spectrum(data.on),
  }

  window.chrome?.webview?.addEventListener('message', ({ data }) => {
    if (CAB_COMMANDS[data?.action]) CAB_COMMANDS[data.action](data)
    else if (data?.action === 'ask') handleQuestion(data.id, data.question)
    else COMMANDS[data?.action]?.(data)?.catch?.(() => {})
  })

  // 帳戶頭像：登入後問一次（原站帳戶選單，只取圖片）。
  const avatarState = { url: null, asked: false }
  async function fetchAvatar() {
    avatarState.asked = true
    const found = await callInnertube('account/account_menu', {}).catch(() => null)
    const header =
      found?.actions?.[0]?.openPopupAction?.popup?.multiPageMenuRenderer?.header?.activeAccountHeaderRenderer
    avatarState.url = pickArtwork(header?.accountPhoto?.thumbnails, 160)
    reportState(true)
  }

  // 是否已登入（連同頭像），以及是否播放中；沒變就不重複回報，除非要求必報。
  let lastStateJson = ''
  function reportState(always = false) {
    if (!window.ytcfg?.get?.('INNERTUBE_CONTEXT')) return
    const now = hasSession()
    if (now && !avatarState.asked) fetchAvatar()
    if (!now) Object.assign(avatarState, { url: null, asked: false })
    const said = encodeJson({ signedIn: now, playing: computePlaying(), avatar: avatarState.url })
    if (said === lastStateJson && !always) return
    lastStateJson = said
    sendHost(decodeJson(said))
  }

  // 原站久無人碰頁面便會問「還在聽嗎」並暫停等答覆。駕駛室一直在聽
  // （頁面由中控操控），把「上次觸碰」的時鐘保持新鮮。
  setInterval(() => {
    window._lact = Date.now()
  }, 60000)

  pageReady.then(() => {
    // 本頁就緒（新載入的一頁：它錯過的問題會被重新問一次）。
    sendHost({ ready: true })
    const p = moviePlayer()
    const STATE_NAMES = {
      [PS_UNSTARTED]: 'unstarted',
      [PS_ENDED]: 'ended',
      [PS_PLAYING]: 'playing',
      [PS_PAUSED]: 'paused',
      [PS_BUFFERING]: 'buffering',
      [PS_CUED]: 'cued',
    }
    p.addEventListener('onStateChange', (now) => {
      markDiag(`yt:${STATE_NAMES[now] ?? now}`)
      applyCabVolume()
      if (now === PS_PLAYING || now === PS_BUFFERING || now === PS_PAUSED) betweenSince = null
      // 頁面自己暫停（它自己的原因）：照實反映。
      if (now === PS_PAUSED && changeDepth === 0) playIntent = false
      if (now === PS_PLAYING) playIntent = true
      reportPlayback()
      reportState()
    })
    p.addEventListener('onVolumeChange', () => {
      // 原站把自己的音量蓋回駕駛室的之上：再設回駕駛室的。
      if (cabVolume !== null && Number(p.getVolume?.()) !== cabVolume) setTimeout(applyCabVolume, 0)
      reportPlayback()
    })
    // 佇列、歌曲、循環與隨機、按讚：介面顯示的內容有變才再回報。
    let lastShownJson = ''
    queueStore().subscribe(() => {
      const now = storeSnapshot()
      const said = encodeJson([
        now?.queue?.items?.length,
        now?.queue?.selectedItemIndex,
        now?.queue?.repeatMode,
        now?.queue?.shuffleEnabled,
        now?.player?.adPlaying,
        now?.queue?.playbackContentMode,
        readText(now?.queue?.header?.subtitle),
      ])
      if (said === lastShownJson) return
      lastShownJson = said
      reportPlayback()
    })
    // 跳轉會令時間跳動：那時再回報（播放中介面自己會把時間走下去）。
    let lastTime = 0
    let lastAt = performance.now()
    setInterval(() => {
      const time = Number(p.getCurrentTime?.()) || 0
      const expected = lastTime + (playerStateCode() === PS_PLAYING ? (performance.now() - lastAt) / 1000 : 0)
      if (Math.abs(time - expected) > 2) reportPlayback()
      lastTime = time
      lastAt = performance.now()
    }, 500)
    reportState(true)
    reportPlayback()
  })
  setInterval(() => reportState(), 1000)
})()
