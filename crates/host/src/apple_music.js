// YestPlay 駕駛室音樂橋接：在 Apple Music 網頁播放器內運行，頁面本身隱藏於中控之下。
// 車機介面看到的是 YestPlay 自家的音樂應用；本腳本負責回答介面的查詢，並按介面要求
// 透過頁面自身已設定好的 MusicKit 播放。分工如下：
//
// - 查詢（主頁、新歌、電台、資料庫、搜尋、專輯／播放列表／藝人頁）經 MusicKit 向
//   Apple Music API 提出，使用頁面自己的憑證，憑證不會離開頁面。
// - 播放交給 MusicKit 的佇列，與頁面自身按鈕設定佇列的方式相同；正在播放的內容
//   以 MusicKit 的回報為準。
// - 登入使用 Apple 自己的對話框，在桌面視窗中完成（apple_music_sign_in.js）；
//   登入後本頁會重新載入並處於已登入狀態。
//
// 帳戶資料不會離開頁面：憑證、商店地區與訂閱狀態只留在這裡。回傳的只有介面需要
// 顯示的內容（名稱、封面、正在播放的歌曲）；帳戶方面僅回報是否已登入，以及
// Apple Music 個人檔案圖片（顯示於帳戶按鈕），絕不回傳帳戶名稱。
;(() => {
  if (location.hostname !== 'music.apple.com' || window.top !== window) return

  const sendToHost = (payload) => window.chrome?.webview?.postMessage(payload)
  const nativeFetch = window.fetch.bind(window)

  // ── 靜態對照表 ──────────────────────────────────────────────────────────────
  // 播放耗時追蹤只記錄請求種類與時間（供主機日誌），不記錄地址或內容。
  const REQUEST_KIND_PATTERNS = [
    [/licen[sc]e|keyserver|widevine|\bfps\b/i, 'licence'],
    [/webPlayback/i, 'asset'],
    [/\.m3u8/i, 'playlist'],
    [/\.(mp4|m4a|aac|ts)(\?|$)/i, 'segment'],
  ]
  const ADDRESS_REQUEST_PATH = /\/WebObjects\/MZPlay\.woa\/wa\/webPlayback$/
  const MEDIA_EVENT_NAMES = [
    'loadstart',
    'encrypted',
    'waitingforkey',
    'loadedmetadata',
    'canplay',
    'playing',
    'waiting',
    'stalled',
  ]
  const KIND_BY_RESOURCE_TYPE = {
    albums: 'album',
    'library-albums': 'album',
    playlists: 'playlist',
    'library-playlists': 'playlist',
    artists: 'artist',
    'library-artists': 'artist',
    stations: 'station',
    songs: 'song',
    'library-songs': 'song',
    'apple-curators': 'curator',
    curators: 'curator',
    'library-playlist-folders': 'folder',
  }
  const GROUPING_REQUEST_PARAMS = {
    platform: 'web',
    'art[url]': 'c,f',
    extend: 'editorialArtwork,plainEditorialNotes,artistUrl',
    'include[albums]': 'artists',
    'include[songs]': 'artists,albums',
    'include[stations]': 'events',
  }
  const LIBRARY_SHELF_REQUESTS = {
    albums: ['/v1/me/library/albums', { include: 'catalog', 'include[library-albums]': 'artists' }],
    artists: ['/v1/me/library/artists', { include: 'catalog' }],
    songs: ['/v1/me/library/songs', { include: 'albums,catalog' }],
  }
  const RATING_TYPE_BY_SHELF = { playlists: 'library-playlists', albums: 'library-albums', songs: 'library-songs' }
  const PLAYLIST_ORDERINGS = ['name', '-dateAdded', '-lastPlayed', '-updated', 'type']
  const QUEUE_DESCRIPTOR_BY_TYPE = {
    albums: (catalogueKey) => ({ album: catalogueKey }),
    'library-albums': (catalogueKey) => ({ album: catalogueKey }),
    playlists: (catalogueKey) => ({ playlist: catalogueKey }),
    'library-playlists': (catalogueKey) => ({ playlist: catalogueKey }),
    stations: (catalogueKey) => ({ station: catalogueKey }),
    songs: (catalogueKey) => ({ song: catalogueKey }),
    'library-songs': (catalogueKey) => ({ song: catalogueKey }),
  }
  // MusicKit 狀態 1 載入中、2 播放中、6 搜尋位置、8 等待、9 停滯，均視為播放中；
  // 已停止、暫停或結束則不算。
  const PLAYING_STATE_CODES = new Set([1, 2, 6, 8, 9])
  const TIME_UNIT_SECONDS = { h: 3600, m: 60, s: 1, ms: 0.001 }
  const QUESTION_RETRY_WAITS = [0, 600]
  const RECENT_PLAYLIST_OFFSETS = [0, 10, 20, 30, 40, 50, 60, 70, 80, 90]
  const ARTIST_VIEW_NAMES = ['latest-release', 'full-albums', 'singles', 'featured-playlists', 'similar-artists']

  const ANSWER_CACHE_TTL_MS = 10 * 60 * 1000
  const PREFETCH_DELAY_MS = 1500
  const WARMED_PIECE_LIMIT = 12

  // ── 可變狀態（集中管理） ────────────────────────────────────────────────────
  const traceState = { startedAt: null, entries: [], detachMediaListeners: [] }
  const prefetchState = {
    // Apple 自身的地址請求副本（連同頁面自己的標頭），換一首歌再問一次。
    requestTemplate: null,
    // 以歌曲目錄 id 保存的地址答案及取得時間，保留一段時間（按「上一首」亦可命中）。
    answersBySong: new Map(),
    // Apple 播放器選用的串流品質，用來以相同品質預取下一首。
    streamSuffix: null,
    targetSong: null,
    notes: [],
  }
  const warmedPieces = new Map()
  const knownDisplayNames = new Map()
  const playbackSource = { id: null, name: '', kind: null }
  const positionClock = { itemId: null, seconds: 0, sampledAt: 0, advancing: false }
  const favouriteCache = new Map()
  const profilePicture = { url: null, requested: false }

  let musicKitReady = null
  let lastSoundedItemId = null
  let loadingPollTimer = null
  let transitionDepth = 0
  let playbackReportChain = Promise.resolve()
  let lastStateSnapshot = ''
  let lastKnownPlaybackSeconds = 0
  let lastKnownPlaybackAt
  // 真正播放的音訊元素（MusicKit 建立的元素未必在頁面 DOM 內）與受保護元素。
  // 受保護串流一旦接入 WebAudio，Chromium 只會餵入靜音，而且原生輸出已被
  // 一併切走，無法還原；故這類元素永不交給駕駛室喇叭圖，保留原生聲音。
  const trackedAudioElements = new Set()
  const protectedAudioElements = new WeakSet()
  let lastRequestedVolumePercent = null
  // 玩家已按暫停的保持旗標：電台直播時 MusicKit 的 pause() 有時不起作用，
  // 元素會繼續出聲；保持期間直接暫停元素，MusicKit 若自行恢復亦再暫停，
  // 直至玩家按播放／下一首／跳播才解除。
  let userPauseHold = false

  // ── 小型共用 helper ─────────────────────────────────────────────────────────
  function classifyRequestUrl(url) {
    const matched = REQUEST_KIND_PATTERNS.find(([pattern]) => pattern.test(String(url)))
    return matched?.[1] ?? null
  }

  function markTrace(label) {
    if (traceState.startedAt !== null && traceState.entries.length < 60) {
      traceState.entries.push(`${label} ${Math.round(performance.now() - traceState.startedAt)}`)
    }
  }

  function notePrefetch(label) {
    if (prefetchState.notes.length < 12) {
      prefetchState.notes.push(`prep:${label} ${Math.round(performance.now() % 100000)}`)
    }
  }

  function isNumericCatalogueId(value) {
    return /^\d+$/.test(String(value ?? ''))
  }

  function relationshipEntries(resource, relationshipName) {
    return resource?.relationships?.[relationshipName]?.data ?? []
  }

  function splitCompositeId(compositeId) {
    const separatorAt = String(compositeId ?? '').indexOf(':')
    if (separatorAt < 1) throw new Error('not an id')
    return [compositeId.slice(0, separatorAt), compositeId.slice(separatorAt + 1)]
  }

  // ── 音訊輸出守護 ────────────────────────────────────────────────────────────
  // 記下 MusicKit 真正播放的 <audio>：它可能不在 DOM 內，頁面 DOM 裡的
  // 其他音訊元素亦可能是靜音封面或預覽，不能隨便取一個接入喇叭圖。
  function trackAudioElement(mediaElement, isProtected = false) {
    if (!(mediaElement instanceof HTMLMediaElement) || mediaElement.tagName !== 'AUDIO') return
    trackedAudioElements.add(mediaElement)
    if (isProtected || mediaElement.mediaKeys) protectedAudioElements.add(mediaElement)
  }

  function installAudioTracking() {
    const nativePlay = HTMLMediaElement.prototype.play
    HTMLMediaElement.prototype.play = function (...args) {
      trackAudioElement(this)
      return nativePlay.apply(this, args)
    }
    const nativeSetMediaKeys = HTMLMediaElement.prototype.setMediaKeys
    if (typeof nativeSetMediaKeys === 'function') {
      HTMLMediaElement.prototype.setMediaKeys = function (...args) {
        trackAudioElement(this, Boolean(args[0]))
        if (!args[0]) protectedAudioElements.delete(this)
        return nativeSetMediaKeys.apply(this, args)
      }
    }
    addEventListener(
      'playing',
      (event) => {
        trackAudioElement(event.target)
        if (userPauseHold && event.target instanceof HTMLMediaElement && event.target.tagName === 'AUDIO') {
          event.target.pause()
          return
        }
        ensureAudibleOutput()
      },
      true,
    )
  }

  function isProtectedAudioElement(mediaElement) {
    return protectedAudioElements.has(mediaElement) || Boolean(mediaElement.mediaKeys)
  }

  function playingAudioElements() {
    const tracked = [...trackedAudioElements].filter((mediaElement) => !mediaElement.paused && !mediaElement.ended)
    if (tracked.length) return tracked
    return [...document.querySelectorAll('audio')].filter(
      (mediaElement) => !mediaElement.paused && !mediaElement.ended && !mediaElement.muted,
    )
  }

  // 元素來源能否接入駕駛室喇叭圖（WebAudio）：經 MediaSource 的串流
  // （blob:，整首歌與電台，含受保護串流，基準實測有聲）與同源／已獲
  // CORS 許可的來源可以；跨來源直接檔案（試聽片段的 m4a）接入後，
  // 瀏覽器基於安全只會向 WebAudio 餵入靜音，原生輸出又已被切走，
  // 結果是控制正常但完全無聲。
  function sourceIsCabSafe(mediaElement) {
    const sourceUrl = mediaElement.currentSrc || mediaElement.src || ''
    if (!sourceUrl) return false
    if (sourceUrl.startsWith('blob:') || sourceUrl.startsWith('data:')) return true
    if (mediaElement.crossOrigin) return true
    try {
      return new URL(sourceUrl, location.href).origin === location.origin
    } catch {
      return false
    }
  }

  // 只把已在播放、未靜音、來源安全的元素交給駕駛室喇叭圖。試聽模式
  // （未登入或無訂閱）整段工作階段永不接入：MusicKit 會重用同一音訊
  // 元素播電台與試聽，一旦接入便無法還原，之後的試聽必定無聲；這類
  // 帳戶保留原生輸出，優先保證試聽與電台有聲（不經喇叭空間化、車外
  // 隔牆、等化器與頻譜處理）。暫停中的元素亦不預先接入。
  function cabSafeAudioElement() {
    const musicKit = musicKitInstance()
    if (!musicKit || musicKit.previewOnly || !musicKit.isAuthorized) return null
    return (
      playingAudioElements().find(
        (mediaElement) => !mediaElement.muted && mediaElement.volume > 0 && sourceIsCabSafe(mediaElement),
      ) ?? null
    )
  }

  // 播放控制正常但無聲時的最後防線：若介面已要求非零音量，MusicKit 或
  // 元素本身被壓到零／靜音便立即還原；介面明確要求靜音時絕不擅自開聲。
  function ensureAudibleOutput() {
    const musicKit = musicKitInstance()
    const requestedShare =
      lastRequestedVolumePercent === null ? null : Math.min(1, Math.max(0, lastRequestedVolumePercent / 100))
    if (requestedShare === 0) return
    const desiredShare = requestedShare ?? (typeof musicKit?.volume === 'number' && musicKit.volume > 0 ? musicKit.volume : null)
    if (musicKit && requestedShare !== null && requestedShare > 0 && musicKit.volume < requestedShare - 0.001) {
      musicKit.volume = requestedShare
    }
    if (desiredShare === null || desiredShare <= 0) return
    const playingElements = playingAudioElements()
    const protectedElements = playingElements.filter(isProtectedAudioElement)
    // 有受保護主播放元素時只處理它，避免誤開靜音封面之類的附帶音訊。
    for (const mediaElement of protectedElements.length ? protectedElements : playingElements) {
      if (mediaElement.muted) mediaElement.muted = false
      if (mediaElement.volume === 0) mediaElement.volume = desiredShare
    }
  }

  // ── 下一首預取 ──────────────────────────────────────────────────────────────
  // Apple Music 每首歌開始時依次發出三類請求：串流地址（webPlayback）、串流本身
  // （播放清單，再按位元組範圍取音訊）、以及播放當刻才產生的授權（瀏覽器 DRM）。
  // 歌曲播放期間，下一首的前兩類在此先行完成，做法與 Apple 播放器相同：地址答案
  // 保存下來即時回覆播放器，串流開頭取入保存（Apple 標示可快取一年）；授權留待
  // 播放當刻。任何意外情況都交回 Apple 播放器自行請求，不作干預。

  function readCachedAnswer(songId) {
    const cached = prefetchState.answersBySong.get(songId)
    return cached && performance.now() - cached.cachedAt < ANSWER_CACHE_TTL_MS ? cached.bodyText : null
  }

  function rememberAnswer(songId, bodyText) {
    prefetchState.answersBySong.set(songId, { bodyText, cachedAt: performance.now() })
    for (const [eachSongId, { cachedAt }] of prefetchState.answersBySong) {
      if (performance.now() - cachedAt >= ANSWER_CACHE_TTL_MS) prefetchState.answersBySong.delete(eachSongId)
    }
  }

  function songIdFromRequestBody(bodyText) {
    try {
      const parsedId = JSON.parse(bodyText)?.salableAdamId
      return isNumericCatalogueId(parsedId) ? String(parsedId) : null
    } catch {
      return null
    }
  }

  function makeJsonResponse(bodyText) {
    return new Response(bodyText, { status: 200, headers: { 'content-type': 'application/json' } })
  }

  // Apple 播放器查詢某首歌的地址：有保存的答案即回覆，否則向 Apple 查詢並保存。
  async function handleAddressRequest(input, init) {
    let bodyCopy = null
    try {
      bodyCopy = input.clone()
      if (!prefetchState.requestTemplate) prefetchState.requestTemplate = input.clone()
    } catch {
      return nativeFetch(input, init)
    }
    const requestedSongId = songIdFromRequestBody(await bodyCopy.text().catch(() => ''))
    const cachedAnswer = requestedSongId ? readCachedAnswer(requestedSongId) : null
    if (cachedAnswer) {
      markTrace('asset:prepared')
      return makeJsonResponse(cachedAnswer)
    }
    const upstreamRequest = nativeFetch(input, init)
    if (requestedSongId) {
      upstreamRequest
        .then((response) => (response.ok ? response.clone().text() : null))
        .then((bodyText) => bodyText && rememberAnswer(requestedSongId, bodyText))
        .catch(() => {})
    }
    return upstreamRequest
  }

  // 播放器選用的串流品質：串流檔名的尾段（例如 `.rphq.aac.wa.m3u8`），
  // 同一品質的每首歌串流都以此結尾。
  function streamSuffixOf(url) {
    const fileName = String(url).split('?')[0].split('/').pop() ?? ''
    const firstDotAt = fileName.indexOf('.')
    return firstDotAt > 0 ? fileName.slice(firstDotAt) : null
  }

  function noteChosenStream(url) {
    if (/aod/.test(url)) prefetchState.streamSuffix = streamSuffixOf(url) ?? prefetchState.streamSuffix
  }

  // 下一首串流的開頭保存在此（瀏覽器快取不會按 Apple 播放器的位元組範圍方式保存）：
  // 播放清單、初始化片段與首段音訊，範圍與播放器所問相同，每份只交出一次。
  // 各片段一併取得，合共數百 KB。
  function warmedPieceKey(url, rangeHeader) {
    return `${url}|${rangeHeader ?? ''}`
  }

  function storeWarmedPiece(key, piece) {
    warmedPieces.set(key, piece)
    while (warmedPieces.size > WARMED_PIECE_LIMIT) warmedPieces.delete(warmedPieces.keys().next().value)
  }

  async function warmStreamStart(playlistUrl) {
    const playlistResponse = await nativeFetch(playlistUrl)
    if (!playlistResponse.ok) return
    const playlistText = await playlistResponse.text()
    storeWarmedPiece(warmedPieceKey(playlistUrl), {
      body: playlistText,
      status: 200,
      headers: { 'content-type': playlistResponse.headers.get('content-type') ?? 'application/vnd.apple.mpegurl' },
    })
    const playlistLines = playlistText.split('\n')
    const byteRanges = []
    const initSegment = /#EXT-X-MAP:URI="([^"]+)",BYTERANGE="(\d+)@(\d+)"/.exec(playlistText)
    if (initSegment) byteRanges.push([initSegment[1], Number(initSegment[2]), Number(initSegment[3])])
    for (let lineIndex = 0; lineIndex < playlistLines.length && byteRanges.length < 3; lineIndex++) {
      const rangeMatch = /^#EXT-X-BYTERANGE:(\d+)@(\d+)/.exec(playlistLines[lineIndex])
      const segmentUri = playlistLines[lineIndex + 1]?.trim()
      if (rangeMatch && segmentUri && !segmentUri.startsWith('#')) {
        byteRanges.push([segmentUri, Number(rangeMatch[1]), Number(rangeMatch[2])])
      }
    }
    await Promise.all(
      byteRanges.map(async ([segmentUri, byteLength, byteOffset]) => {
        const segmentAddress = new URL(segmentUri, playlistUrl).href
        const rangeHeader = `bytes=${byteOffset}-${byteOffset + byteLength - 1}`
        const pieceResponse = await nativeFetch(segmentAddress, { headers: { range: rangeHeader } }).catch(() => null)
        if (!pieceResponse || (pieceResponse.status !== 206 && pieceResponse.status !== 200)) return
        const keptHeaders = {}
        for (const headerName of ['content-type', 'content-range', 'content-length']) {
          const headerValue = pieceResponse.headers.get(headerName)
          if (headerValue) keptHeaders[headerName] = headerValue
        }
        storeWarmedPiece(warmedPieceKey(segmentAddress, rangeHeader), {
          body: await pieceResponse.arrayBuffer(),
          status: pieceResponse.status,
          headers: keptHeaders,
        })
      }),
    )
  }

  // Apple 播放器索取已保存的串流片段：交出一次，之後不再保存。
  function takeWarmedPiece(url, init) {
    if (warmedPieces.size === 0) return null
    let requestedRange = null
    try {
      requestedRange = new Headers(init?.headers ?? {}).get('range')
    } catch {
      return null
    }
    const pieceKey = warmedPieceKey(url, requestedRange)
    const keptPiece = warmedPieces.get(pieceKey)
    if (!keptPiece) return null
    warmedPieces.delete(pieceKey)
    return new Response(keptPiece.body, { status: keptPiece.status, headers: keptPiece.headers })
  }

  // 正在播放之後的一首，以 Apple Music 目錄 id 表示（資料庫歌曲用其目錄 id）。
  function followingSongId(musicKit) {
    const followingItem = musicKit.queue?.items?.[(musicKit.nowPlayingItemIndex ?? -1) + 1]
    const candidateId =
      followingItem?.attributes?.playParams?.catalogId ?? followingItem?.playParams?.catalogId ?? followingItem?.id
    return /^\d+$/.test(String(candidateId ?? '')) ? String(candidateId) : null
  }

  // 預取下一首（每首只做一次）：先取地址，再按已選品質取串流開頭。
  async function prefetchFollowingSong(musicKit) {
    const targetSongId = followingSongId(musicKit)
    if (!targetSongId || targetSongId === prefetchState.targetSong || !prefetchState.requestTemplate || !musicKit.isAuthorized) {
      notePrefetch(
        !targetSongId
          ? 'nonext'
          : targetSongId === prefetchState.targetSong
            ? 'done'
            : !prefetchState.requestTemplate
              ? 'notemplate'
              : 'signedout',
      )
      return
    }
    prefetchState.targetSong = targetSongId
    notePrefetch('start')
    try {
      let answerText = readCachedAnswer(targetSongId)
      if (!answerText) {
        const addressRequest = new Request(prefetchState.requestTemplate, {
          body: JSON.stringify({ salableAdamId: targetSongId }),
        })
        const addressResponse = await nativeFetch(addressRequest)
        if (!addressResponse.ok) throw new Error(`addresses: ${addressResponse.status}`)
        answerText = await addressResponse.text()
        rememberAnswer(targetSongId, answerText)
      }
      const availableAssets = JSON.parse(answerText)?.songList?.[0]?.assets ?? []
      notePrefetch('addresses')
      const chosenStream =
        availableAssets.find(
          (asset) => prefetchState.streamSuffix && streamSuffixOf(asset?.URL) === prefetchState.streamSuffix,
        ) ?? null
      if (!chosenStream?.URL) notePrefetch(prefetchState.streamSuffix ? 'noquality' : 'qualityunknown')
      if (chosenStream?.URL) {
        await warmStreamStart(chosenStream.URL)
        notePrefetch('stream')
      }
    } catch {
      // 未能預取：Apple 播放器會自行請求，一如以往。
      notePrefetch('failed')
      prefetchState.targetSong = null
    }
  }

  // ── fetch／XHR 攔截：地址答案、預取片段與耗時追蹤 ──────────────────────────
  function installFetchInterceptor() {
    window.fetch = function (input, init) {
      const requestUrl = typeof input === 'string' ? input : input instanceof URL ? input.href : (input?.url ?? '')
      const requestKind = traceState.startedAt === null ? null : classifyRequestUrl(requestUrl)
      if (input instanceof Request && input.method === 'POST' && ADDRESS_REQUEST_PATH.test(new URL(requestUrl, location.href).pathname)) {
        if (requestKind) markTrace(`${requestKind}>`)
        const addressRequest = handleAddressRequest(input, init)
        if (requestKind) addressRequest.then(() => markTrace(requestKind)).catch(() => markTrace(`${requestKind}!`))
        return addressRequest
      }
      if (/\.m3u8(\?|$)/.test(requestUrl)) noteChosenStream(requestUrl)
      // 已預取的下一首串流開頭：即時交出。
      const warmedPiece =
        typeof input === 'string' && (!init?.method || init.method === 'GET') ? takeWarmedPiece(requestUrl, init) : null
      if (warmedPiece) {
        if (requestKind) markTrace(`${requestKind}:prepared`)
        return Promise.resolve(warmedPiece)
      }
      const upstreamRequest = nativeFetch(input, init)
      if (requestKind) {
        markTrace(`${requestKind}>`)
        upstreamRequest.then(
          (response) => {
            // 來自瀏覽器快取：沒有經網絡傳輸。
            const timingEntry = performance.getEntriesByName(response.url || requestUrl).at(-1)
            const servedFromCache = timingEntry && timingEntry.transferSize === 0 && timingEntry.decodedBodySize > 0
            markTrace(response.ok ? `${requestKind}${servedFromCache ? ':cache' : ''}` : `${requestKind}!${response.status}`)
          },
          (error) => markTrace(`${requestKind}!${error?.name ?? 'error'}`),
        )
      }
      return upstreamRequest
    }
  }

  function installXhrInterceptor() {
    const originalXhrOpen = XMLHttpRequest.prototype.open
    XMLHttpRequest.prototype.open = function (method, url, ...rest) {
      const requestKind = traceState.startedAt === null ? null : classifyRequestUrl(url)
      if (requestKind) {
        markTrace(`${requestKind}>`)
        this.addEventListener(
          'loadend',
          (event) =>
            markTrace(
              this.status >= 200 && this.status < 400
                ? requestKind
                : `${requestKind}!x${this.status}${event.type === 'loadend' && this.status === 0 ? 'aborted' : ''}`,
            ),
          { once: true },
        )
        this.addEventListener('abort', () => markTrace(`${requestKind}!abort`), { once: true })
      }
      return originalXhrOpen.call(this, method, url, ...rest)
    }
  }

  function beginTrace() {
    traceState.startedAt = performance.now()
    // 先放入預取的記錄，再記錄本次播放的步驟。
    traceState.entries = prefetchState.notes.splice(0)
    for (const mediaElement of document.querySelectorAll('audio, video')) {
      for (const eventName of MEDIA_EVENT_NAMES) {
        const onMediaEvent = () => markTrace(eventName)
        mediaElement.addEventListener(eventName, onMediaEvent)
        traceState.detachMediaListeners.push(() => mediaElement.removeEventListener(eventName, onMediaEvent))
      }
    }
  }

  function finishTrace() {
    const traceSummary = traceState.entries.join(', ')
    traceState.startedAt = null
    traceState.detachMediaListeners.splice(0).forEach((detach) => detach())
    return traceSummary
  }

  // ── MusicKit（頁面自身設定的一份） ──────────────────────────────────────────
  function musicKitInstance() {
    try {
      return window.MusicKit?.getInstance?.() ?? null
    } catch {
      return null
    }
  }

  function waitForMusicKit() {
    return new Promise((resolve) => {
      const pollForInstance = () => {
        const candidate = musicKitInstance()
        if (candidate?.storefrontId) resolve(candidate)
        else setTimeout(pollForInstance, 200)
      }
      pollForInstance()
    })
  }

  // 向 Apple Music API 提出請求，憑證由 MusicKit 加入：可以是查詢，
  // 也可以是變更（附 method 與傳送內容）。
  async function requestAppleApi(path, parameters = {}, method = null, body = null) {
    const musicKit = await musicKitReady
    const fetchOptions = method ? { method, ...(body ? { body: JSON.stringify(body) } : {}) } : null
    const apiResponse = await musicKit.api.music(path, parameters, fetchOptions ? { fetchOptions } : undefined)
    return apiResponse?.data ?? null
  }

  async function cataloguePath(pathSuffix) {
    return `/v1/catalog/${(await musicKitReady).storefrontId}${pathSuffix}`
  }

  // ── 把 Apple Music 的回覆整理成介面顯示的形狀 ───────────────────────────────
  // 圖像地址按指定尺寸填入（Apple 的地址預留了尺寸與格式位置）。
  function artworkUrl(artwork, size = 600, height = size) {
    return artwork?.url
      ? artwork.url.replace('{w}', String(size)).replace('{h}', String(height)).replace('{c}', 'bb').replace('{f}', 'jpg')
      : null
  }

  function artworkColour(artwork) {
    return /^[0-9a-f]{6}$/i.test(artwork?.bgColor ?? '') ? `#${artwork.bgColor}` : '#2c2c2e'
  }

  // 寬幅圖像：Apple 編輯為「新歌」與「電台」大卡製作的一款（12:5；其他寬幅圖是
  // 帶文字的橫幅，放在卡上會被裁掉）。
  function wideArtworkUrl(attributes) {
    const wideArtwork = attributes?.editorialArtwork?.superHeroWide
    return wideArtwork?.url ? artworkUrl(wideArtwork, 1200, 500) : null
  }

  function shapeCard(resource) {
    const cardKind = KIND_BY_RESOURCE_TYPE[resource?.type]
    const attributes = resource?.attributes
    if (!cardKind || !attributes) return null
    const compositeId = `${resource.type}:${resource.id}`
    const artwork = attributes.artwork ?? attributes.editorialArtwork?.bannerUber ?? null
    const displayName = attributes.name ?? attributes.title?.stringForDisplay ?? ''
    knownDisplayNames.set(compositeId, displayName)
    let byline
    if (cardKind === 'playlist') byline = attributes.curatorName ?? ''
    else if (cardKind === 'station') {
      byline = attributes.editorialNotes?.tagline ?? attributes.plainEditorialNotes?.tagline ?? ''
    } else byline = attributes.artistName ?? ''
    return {
      id: compositeId,
      kind: cardKind,
      name: displayName,
      by: byline,
      note: attributes.plainEditorialNotes?.short ?? attributes.editorialNotes?.short ?? '',
      image: artworkUrl(artwork),
      wide: wideArtworkUrl(attributes),
      color: artworkColour(artwork),
      explicit: attributes.contentRating === 'explicit',
      live: Boolean(attributes.isLive),
    }
  }

  // 歌曲所屬專輯／藝人：優先用其關聯資料，否則從頁面地址推斷。
  function linkedAlbumId(resource) {
    const linkedAlbum = resource?.relationships?.albums?.data?.[0]
    if (linkedAlbum?.id) return `${linkedAlbum.type ?? 'albums'}:${linkedAlbum.id}`
    const pageUrl = resource?.attributes?.url ?? ''
    const urlMatch = pageUrl.match(/\/album\/[^/]+\/(\d+)/)
    return urlMatch ? `albums:${urlMatch[1]}` : null
  }

  function linkedArtistId(resource) {
    const linkedArtist = resource?.relationships?.artists?.data?.[0]
    if (linkedArtist?.id) return `${linkedArtist.type ?? 'artists'}:${linkedArtist.id}`
    const artistPageUrl = resource?.attributes?.artistUrl ?? ''
    const urlMatch = artistPageUrl.match(/\/artist\/[^/]+\/(\d+)/)
    return urlMatch ? `artists:${urlMatch[1]}` : null
  }

  function shapeTrack(resource) {
    if (!['songs', 'library-songs'].includes(resource?.type) || !resource.attributes) return null
    const attributes = resource.attributes
    return {
      id: `${resource.type}:${resource.id}`,
      name: attributes.name ?? '',
      artist: attributes.artistName ?? '',
      album: attributes.albumName ?? '',
      albumId: linkedAlbumId(resource),
      artistId: linkedArtistId(resource),
      image: artworkUrl(attributes.artwork),
      color: artworkColour(attributes.artwork),
      duration: Number(attributes.durationInMillis ?? 0) / 1000,
      explicit: attributes.contentRating === 'explicit',
      number: attributes.trackNumber ?? null,
    }
  }

  function shapeCardList(resources) {
    return (resources ?? []).map(shapeCard).filter(Boolean)
  }

  function shapeTrackList(resources) {
    return (resources ?? []).map(shapeTrack).filter(Boolean)
  }

  function buildSection(title, style, cards, songs) {
    return { title, style, items: cards, songs }
  }

  // 編輯頁面（新歌、電台、分類）的一個區塊：名稱，加上卡片（輪播的每張投影片
  // 各載一張卡）或歌曲。
  function shapeSection(sectionElement) {
    const sectionAttributes = sectionElement?.attributes ?? {}
    const childElements = relationshipEntries(sectionElement, 'children')
    const contentResources = relationshipEntries(sectionElement, 'contents')
    // 輪播：每張投影片載一張卡，並附投影片自己的標籤（例如「UPDATED PLAYLIST」）。
    if (childElements.length > 0 && contentResources.length === 0) {
      const heroCards = childElements
        .map((childElement) => {
          const slideCard = shapeCard(relationshipEntries(childElement, 'contents')[0])
          if (!slideCard) return null
          const slideLabel = childElement.attributes?.designBadge ?? childElement.attributes?.designTag ?? ''
          return { ...slideCard, label: typeof slideLabel === 'string' ? slideLabel : '' }
        })
        .filter(Boolean)
      return heroCards.length ? buildSection(sectionAttributes.name ?? '', 'hero', heroCards, []) : null
    }
    const sectionSongs = shapeTrackList(contentResources)
    if (sectionSongs.length > 0 && sectionSongs.length >= contentResources.length / 2) {
      return buildSection(sectionAttributes.name ?? '', 'songs', [], sectionSongs)
    }
    const shelfCards = shapeCardList(contentResources)
    return shelfCards.length ? buildSection(sectionAttributes.name ?? '', 'shelf', shelfCards, []) : null
  }

  // 編輯頁面（grouping）：依序排列的區塊。
  function shapeGrouping(groupingResource) {
    const topLevel = relationshipEntries(groupingResource, 'tabs')[0] ?? groupingResource
    const sectionElements = relationshipEntries(topLevel, 'children')
    return { sections: sectionElements.map(shapeSection).filter(Boolean) }
  }

  async function loadEditorialGrouping(groupingName) {
    const musicKit = await musicKitReady
    const groupingPayload = await requestAppleApi(`/v1/editorial/${musicKit.storefrontId}/groupings`, {
      ...GROUPING_REQUEST_PARAMS,
      name: groupingName,
    })
    return shapeGrouping(groupingPayload?.data?.[0])
  }

  function localTimezoneOffsetLabel() {
    const offsetMinutes = -new Date().getTimezoneOffset()
    const offsetHours = String(Math.floor(Math.abs(offsetMinutes) / 60)).padStart(2, '0')
    return `${offsetMinutes < 0 ? '-' : '+'}${offsetHours}:${String(Math.abs(offsetMinutes) % 60).padStart(2, '0')}`
  }

  // 主頁（已登入）：最近播放，然後是 Apple Music 為帳戶挑選的內容。
  async function loadHome() {
    const [recentlyPlayed, recommendations] = await Promise.all([
      requestAppleApi('/v1/me/recent/played', { limit: 10, 'art[url]': 'c,f' }).catch(() => null),
      requestAppleApi('/v1/me/recommendations', {
        timezone: localTimezoneOffsetLabel(),
        'art[url]': 'c,f',
        extend: 'editorialArtwork,plainEditorialNotes',
      }),
    ])
    const homeSections = []
    const recentCards = shapeCardList(recentlyPlayed?.data)
    if (recentCards.length) homeSections.push(buildSection('', 'recent', recentCards, []))
    for (const recommendation of recommendations?.data ?? []) {
      const recommendationCards = shapeCardList(relationshipEntries(recommendation, 'contents'))
      if (recommendationCards.length === 0) continue
      homeSections.push(
        buildSection(recommendation.attributes?.title?.stringForDisplay ?? '', 'shelf', recommendationCards, []),
      )
    }
    return { sections: homeSections }
  }

  // 搜尋頁起點：Apple Music 的分類。
  async function loadBrowseCategories() {
    const musicKit = await musicKitReady
    const landingPayload = await requestAppleApi(`/v1/recommendations/${musicKit.storefrontId}`, {
      name: 'search-landing',
      platform: 'web',
      'art[url]': 'f',
      extend: 'editorialArtwork',
    })
    const categoryResources = (landingPayload?.data ?? []).flatMap((shelf) => relationshipEntries(shelf, 'contents'))
    return categoryResources
      .map((resource) => {
        const categoryCard = shapeCard(resource)
        if (!categoryCard) return null
        const editorialArt = resource.attributes?.editorialArtwork ?? {}
        const tileArtwork =
          editorialArt.bannerUber ?? editorialArt.brandLogo ?? Object.values(editorialArt).find((eachArt) => eachArt?.url)
        return {
          ...categoryCard,
          image: tileArtwork ? artworkUrl(tileArtwork, 800, 400) : categoryCard.image,
          color: artworkColour(tileArtwork ?? null),
        }
      })
      .filter(Boolean)
  }

  // 分類頁面（Apple 為該分類設的策展人頁）。
  async function loadCuratorPage({ id }) {
    const [resourceType, resourceKey] = splitCompositeId(id)
    const curatorPayload = await requestAppleApi(await cataloguePath(`/${resourceType}/${resourceKey}`), {
      platform: 'web',
      include: 'grouping',
      extend: 'editorialArtwork',
      'art[url]': 'c,f',
    })
    const curatorResource = curatorPayload?.data?.[0]
    const groupingStub = relationshipEntries(curatorResource, 'grouping')[0]
    if (!groupingStub) return { sections: [] }
    const fullGrouping = groupingStub.relationships?.tabs
      ? groupingStub
      : (await requestAppleApi(await cataloguePath(`/groupings/${groupingStub.id}`), GROUPING_REQUEST_PARAMS).catch(
          () => null,
        ))?.data?.[0]
    return shapeGrouping(fullGrouping ?? groupingStub)
  }

  async function runSearch({ query }) {
    const searchPayload = await requestAppleApi(await cataloguePath('/search'), {
      term: query,
      types: 'songs,albums,artists,playlists,stations',
      limit: 12,
      with: 'topResults',
      'art[url]': 'c,f',
      'include[songs]': 'albums,artists',
    })
    const searchResults = searchPayload?.results ?? {}
    return {
      top: shapeCardList(searchResults.topResults?.data).slice(0, 6),
      songs: shapeTrackList(searchResults.songs?.data),
      artists: shapeCardList(searchResults.artists?.data),
      albums: shapeCardList(searchResults.albums?.data),
      playlists: shapeCardList(searchResults.playlists?.data),
      stations: shapeCardList(searchResults.stations?.data),
    }
  }

  // 逐頁取齊一份清單（例如長播放列表的歌曲），上限為 most。
  async function collectPagedEntries(firstPage, most = 300) {
    const collected = [...(firstPage?.data ?? [])]
    let nextPagePath = firstPage?.next
    while (nextPagePath && collected.length < most) {
      const nextPage = await requestAppleApi(nextPagePath).catch(() => null)
      if (!nextPage) break
      collected.push(...(nextPage.data ?? []))
      nextPagePath = nextPage.next
    }
    return collected
  }

  async function loadCollection({ id }) {
    const [resourceType, resourceKey] = splitCompositeId(id)
    const isLibraryResource = resourceType.startsWith('library-')
    const requestPath = isLibraryResource
      ? `/v1/me/library/${resourceType.slice(8)}/${resourceKey}`
      : await cataloguePath(`/${resourceType}/${resourceKey}`)
    const collectionPayload = await requestAppleApi(requestPath, {
      include: 'tracks',
      'include[songs]': 'albums,artists',
      extend: 'editorialArtwork,plainEditorialNotes,artistUrl',
      'art[url]': 'c,f',
    })
    const collectionResource = collectionPayload?.data?.[0]
    const collectionCard = shapeCard(collectionResource)
    if (!collectionCard) throw new Error('not found')
    const collectionTracks = shapeTrackList(await collectPagedEntries(collectionResource.relationships?.tracks))
    const collectionAttributes = collectionResource.attributes ?? {}
    const releaseYear = Number(String(collectionAttributes.releaseDate ?? '').slice(0, 4)) || null
    return {
      item: collectionCard,
      description:
        collectionAttributes.description?.standard ?? collectionAttributes.editorialNotes?.standard ?? '',
      genre: (collectionAttributes.genreNames ?? []).find((genreName) => genreName !== 'Music') ?? '',
      year: releaseYear,
      tracks: collectionTracks,
    }
  }

  async function loadArtist({ id }) {
    let [resourceType, resourceKey] = splitCompositeId(id)
    // 資料庫中的藝人：改用 Apple Music 自己的藝人頁。
    if (resourceType === 'library-artists') {
      const libraryArtistPayload = await requestAppleApi(`/v1/me/library/artists/${resourceKey}`, { include: 'catalog' })
      const catalogueArtist = relationshipEntries(libraryArtistPayload?.data?.[0], 'catalog')[0]
      if (!catalogueArtist) throw new Error('no catalog artist')
      ;[resourceType, resourceKey] = ['artists', catalogueArtist.id]
    }
    const artistPayload = await requestAppleApi(await cataloguePath(`/${resourceType}/${resourceKey}`), {
      views: 'top-songs,latest-release,full-albums,singles,featured-playlists,similar-artists',
      extend: 'editorialArtwork,artistBio',
      'art[url]': 'c,f',
      'include[songs]': 'albums',
    })
    const artistResource = artistPayload?.data?.[0]
    const artistCard = shapeCard(artistResource)
    if (!artistCard) throw new Error('not found')
    const artistViews = artistResource.views ?? {}
    const buildArtistShelf = (viewName) =>
      buildSection(artistViews[viewName]?.attributes?.title ?? '', 'shelf', shapeCardList(artistViews[viewName]?.data), [])
    return {
      // 藝人圖片放大顯示於頁面頂部。
      item: { ...artistCard, wide: artworkUrl(artistResource.attributes?.artwork, 1400) },
      top: shapeTrackList(artistViews['top-songs']?.data).slice(0, 10),
      sections: ARTIST_VIEW_NAMES.map(buildArtistShelf).filter((shelfSection) => shelfSection.items.length > 0),
    }
  }

  // ── 資料庫 ──────────────────────────────────────────────────────────────────
  // 資料庫清單的取法與 Apple 自家網頁播放器相同。專輯、藝人與歌曲的排序由
  // Apple Music 提供（以 meta: 'sorts' 取得排序方式，並以車機語言顯示）；
  // 播放列表（及其資料夾）採用 iPhone 的五種排序，在此自行完成（Apple 的網頁
  // 資料沒有播放列表的播放時間：「最近播放」改以資料庫播放列表的最近播放
  // 次序為準，其餘按加入日期排在其後）。

  // 資料庫中最近播放的播放列表，最新在前（Apple Music 的最近播放，含私人列表；
  // 每次十個，最多一百個）：以 id 記錄各自的名次。
  async function recentPlaylistOrder() {
    const recentPages = await Promise.all(
      RECENT_PLAYLIST_OFFSETS.map((pageOffset) =>
        requestAppleApi('/v1/me/recent/played', { limit: 10, offset: pageOffset, types: 'library-playlists' }).catch(
          () => null,
        ),
      ),
    )
    const orderById = new Map()
    for (const playedResource of recentPages.flatMap((page) => page?.data ?? [])) {
      if (playedResource?.id && !orderById.has(playedResource.id)) orderById.set(playedResource.id, orderById.size)
    }
    return orderById
  }

  // 資料庫中哪些項目是我的最愛（Apple Music 評分為 1），每次查詢一百個。
  async function favouriteIdsFor(ratingType, resourceIds) {
    const lovedIds = new Set()
    for (let batchStart = 0; batchStart < resourceIds.length; batchStart += 100) {
      const ratingsPayload = await requestAppleApi(`/v1/me/ratings/${ratingType}`, {
        ids: resourceIds.slice(batchStart, batchStart + 100).join(','),
      }).catch(() => null)
      for (const ratingEntry of ratingsPayload?.data ?? []) {
        if (ratingEntry?.attributes?.value === 1) lovedIds.add(ratingEntry.id)
      }
    }
    return lovedIds
  }

  // 資料庫的藝人或專輯本身沒有圖片：改用其 Apple Music 版本的圖片（如有）。
  function withCatalogueArtwork(resource) {
    const catalogueVersion = relationshipEntries(resource, 'catalog')[0]
    return !resource?.attributes?.artwork && catalogueVersion?.attributes?.artwork
      ? { ...resource, attributes: { ...resource.attributes, artwork: catalogueVersion.attributes.artwork } }
      : resource
  }

  // 逐頁取齊清單：每頁以原參數加上下一頁 offset 重新查詢（Apple 的 next
  // 可能漏掉排序參數），上限為 most；同時回傳第一頁的回覆（內含 meta）。
  async function fetchEveryPage(requestPath, requestParameters, most = 500) {
    const firstPage = await requestAppleApi(requestPath, requestParameters)
    const collected = [...(firstPage?.data ?? [])]
    let hasMorePages = Boolean(firstPage?.next)
    while (hasMorePages && collected.length < most) {
      const nextPage = await requestAppleApi(requestPath, { ...requestParameters, offset: collected.length }).catch(
        () => null,
      )
      const pageEntries = nextPage?.data ?? []
      if (pageEntries.length === 0) break
      collected.push(...pageEntries)
      hasMorePages = Boolean(nextPage.next)
    }
    return { first: firstPage, list: collected }
  }

  function sortPlaylistResources(resources, chosenOrdering, playedOrder) {
    // 播放列表類型排序：資料夾先，自己的播放列表次之，其餘最後；各組按名稱排。
    const typeRank = (resource) =>
      resource.type === 'library-playlist-folders' ? 0 : resource.attributes?.canEdit ? 1 : 2
    const nameOf = (resource) => String(resource.attributes?.name ?? '')
    const addedAtOf = (resource) => String(resource.attributes?.dateAdded ?? '')
    const updatedAtOf = (resource) => String(resource.attributes?.lastModifiedDate ?? resource.attributes?.dateAdded ?? '')
    const playedRankOf = (resource) => playedOrder.get(resource.id) ?? Infinity
    resources.sort((left, right) =>
      chosenOrdering === 'name'
        ? nameOf(left).localeCompare(nameOf(right))
        : chosenOrdering === '-dateAdded'
          ? addedAtOf(right).localeCompare(addedAtOf(left))
          : chosenOrdering === '-updated'
            ? updatedAtOf(right).localeCompare(updatedAtOf(left))
            : chosenOrdering === '-lastPlayed'
              ? playedRankOf(left) - playedRankOf(right) || addedAtOf(right).localeCompare(addedAtOf(left))
              : typeRank(left) - typeRank(right) || nameOf(left).localeCompare(nameOf(right)),
    )
  }

  async function loadLibrary({ shelf, sort, folder, language }) {
    // 車機的語言地區（例如 de-DE）：商店地區支援時 Apple Music 以該語言回覆，
    // 否則以其自身語言回覆。
    const localeParameter =
      typeof language === 'string' && /^[a-zA-Z]{2,3}(-[a-zA-Z0-9]{2,4}){0,2}$/.test(language) ? language : undefined
    if (shelf === 'recent') {
      const recentlyAddedPayload = await requestAppleApi('/v1/me/library/recently-added', {
        limit: 25,
        'art[url]': 'c,f',
      })
      return {
        items: shapeCardList((recentlyAddedPayload?.data ?? []).map(withCatalogueArtwork)),
        songs: [],
        sorts: [],
        sort: null,
      }
    }
    if (shelf === 'playlists') {
      const folderKey = folder ? splitCompositeId(folder)[1] : 'p.playlistsroot'
      const { list: folderChildren } = await fetchEveryPage(`/v1/me/library/playlist-folders/${folderKey}/children`, {
        platform: 'web',
        include: 'catalog',
        limit: 100,
        'art[url]': 'c,f',
        ...(localeParameter ? { l: localeParameter } : {}),
      })
      const playlistResources = folderChildren.map(withCatalogueArtwork)
      const chosenOrdering = PLAYLIST_ORDERINGS.includes(sort) ? sort : '-lastPlayed'
      const playedOrder =
        chosenOrdering === '-lastPlayed' ? await recentPlaylistOrder().catch(() => new Map()) : new Map()
      sortPlaylistResources(playlistResources, chosenOrdering, playedOrder)
      const lovedPlaylistIds = await favouriteIdsFor(
        RATING_TYPE_BY_SHELF.playlists,
        playlistResources.filter((resource) => resource.type === 'library-playlists').map((resource) => resource.id),
      )
      return {
        items: playlistResources
          .map((resource) => {
            const playlistCard = shapeCard(resource)
            return playlistCard && { ...playlistCard, favorite: lovedPlaylistIds.has(resource.id) }
          })
          .filter(Boolean),
        songs: [],
        sorts: PLAYLIST_ORDERINGS.map((orderingId) => ({ id: orderingId, label: '' })),
        sort: chosenOrdering,
      }
    }
    const [shelfPath, shelfParameters] = LIBRARY_SHELF_REQUESTS[shelf] ?? LIBRARY_SHELF_REQUESTS.albums
    const { first: firstShelfPage, list: allShelfResources } = await fetchEveryPage(shelfPath, {
      limit: 100,
      'art[url]': 'c,f',
      meta: 'sorts',
      ...shelfParameters,
      ...(sort ? { sort } : {}),
      ...(localeParameter ? { l: localeParameter } : {}),
    })
    const availableSorts = (firstShelfPage?.meta?.sorts ?? [])
      .filter((sortEntry) => sortEntry?.name && sortEntry?.displayName)
      .map((sortEntry) => ({ id: String(sortEntry.name), label: String(sortEntry.displayName) }))
    const currentSort = firstShelfPage?.meta?.currentSort ?? sort ?? null
    const shelfResources = allShelfResources.map(withCatalogueArtwork)
    const lovedIds = RATING_TYPE_BY_SHELF[shelf]
      ? await favouriteIdsFor(
          RATING_TYPE_BY_SHELF[shelf],
          shelfResources.map((resource) => resource.id),
        )
      : new Set()
    if (shelf === 'songs') {
      return {
        items: [],
        songs: shapeTrackList(shelfResources).map((trackEntry) => ({
          ...trackEntry,
          favorite: lovedIds.has(splitCompositeId(trackEntry.id)[1]),
        })),
        sorts: availableSorts,
        sort: currentSort,
      }
    }
    return {
      items: shelfResources
        .map((resource) => {
          const shelfCard = shapeCard(resource)
          return shelfCard && (RATING_TYPE_BY_SHELF[shelf] ? { ...shelfCard, favorite: lovedIds.has(resource.id) } : shelfCard)
        })
        .filter(Boolean),
      songs: [],
      sorts: availableSorts,
      sort: currentSort,
    }
  }

  // ── 歌詞 ────────────────────────────────────────────────────────────────────
  // 歌曲的歌詞：Apple Music 自己的 TTML，逐行附演唱時間、段落與作詞人。
  // 資料庫歌曲以其 Apple Music 版本查詢；沒有訂閱或沒有歌詞時回傳空答案。
  // TTML 時間換算為秒：時鐘格式（00:15.29、1:02.345）或附單位的偏移
  // （22.391s、500ms、1.5m）；無法辨認時回傳 null。（以 22.391s 計時的歌曲
  // 曾被讀成全部 0 秒，每行同時演唱、永遠顯示最後一行。）
  function parseTtmlSeconds(timeValue) {
    const timeText = String(timeValue ?? '').trim()
    const offsetMatch = /^(\d+(?:\.\d+)?)(h|ms|m|s)$/.exec(timeText)
    if (offsetMatch) return Number(offsetMatch[1]) * TIME_UNIT_SECONDS[offsetMatch[2]]
    const clockParts = timeText.split(':').map(Number)
    return timeText && clockParts.length <= 3 && clockParts.every((part) => Number.isFinite(part))
      ? clockParts.reduce((totalSeconds, part) => totalSeconds * 60 + part, 0)
      : null
  }

  async function loadLyrics({ id }) {
    const [resourceType, resourceKey] = splitCompositeId(id)
    let catalogueSongId = resourceType === 'songs' ? resourceKey : null
    if (resourceType === 'library-songs') {
      const librarySongPayload = await requestAppleApi(`/v1/me/library/songs/${resourceKey}`, {})
      const linkedCatalogueId = librarySongPayload?.data?.[0]?.attributes?.playParams?.catalogId
      catalogueSongId = /^\d+$/.test(String(linkedCatalogueId ?? '')) ? String(linkedCatalogueId) : null
    }
    if (!catalogueSongId) return { synced: false, lines: [] }
    const lyricsPayload = await requestAppleApi(await cataloguePath(`/songs/${catalogueSongId}/lyrics`), {}).catch(
      () => null,
    )
    const ttmlDocument = lyricsPayload?.data?.[0]?.attributes?.ttml
    if (!ttmlDocument) return { synced: false, lines: [] }
    const parsedDocument = new DOMParser().parseFromString(ttmlDocument, 'application/xml')
    const documentRoot = parsedDocument.documentElement
    const isTimed = (documentRoot.getAttribute('itunes:timing') ?? 'None') !== 'None'
    const lyricLines = []
    for (const stanzaElement of parsedDocument.getElementsByTagName('div')) {
      let isFirstLineOfStanza = true
      for (const lineElement of stanzaElement.getElementsByTagName('p')) {
        const lineText = (lineElement.textContent ?? '').replace(/\s+/g, ' ').trim()
        if (!lineText) continue
        lyricLines.push({
          start: isTimed ? parseTtmlSeconds(lineElement.getAttribute('begin')) : 0,
          end: isTimed ? parseTtmlSeconds(lineElement.getAttribute('end')) : 0,
          text: lineText,
          ...(isFirstLineOfStanza && lyricLines.length > 0 ? { stanza: true } : {}),
        })
        isFirstLineOfStanza = false
      }
    }
    const songwriterNames = [...parsedDocument.getElementsByTagName('songwriter')]
      .map((writerElement) => (writerElement.textContent ?? '').trim())
      .filter(Boolean)
    // 有時間無法讀取：歌詞照樣回傳但不同步，總好過每行都在 0:00 演唱。
    const isSynced = isTimed && lyricLines.every((line) => line.start !== null && line.end !== null)
    if (!isSynced) for (const line of lyricLines) Object.assign(line, { start: 0, end: 0 })
    return { synced: isSynced, lines: lyricLines, writers: songwriterNames }
  }

  const QUESTION_HANDLERS = {
    lyrics: loadLyrics,
    home: loadHome,
    new: () => loadEditorialGrouping('music'),
    radio: () => loadEditorialGrouping('radio'),
    browse: loadBrowseCategories,
    curator: loadCuratorPage,
    search: runSearch,
    collection: loadCollection,
    artist: loadArtist,
    library: loadLibrary,
  }

  // 回答查詢：失敗時向 Apple Music 再問一次（可能是短暫問題，例如憑證更新或
  // 連線中斷），第二次仍失敗才回報失敗。
  async function dispatchQuestion(answerId, question) {
    const questionHandler = QUESTION_HANDLERS[question?.ask]
    if (!questionHandler) {
      sendToHost({ answer: answerId, failed: true })
      return
    }
    for (const retryWait of QUESTION_RETRY_WAITS) {
      if (retryWait) await new Promise((resolve) => setTimeout(resolve, retryWait))
      try {
        sendToHost({ answer: answerId, [question.ask]: await questionHandler(question) })
        return
      } catch {
        // 再試一次，或回報失敗。
      }
    }
    sendToHost({ answer: answerId, failed: true })
  }

  // ── 播放 ────────────────────────────────────────────────────────────────────
  function playbackIsActive(musicKit) {
    return PLAYING_STATE_CODES.has(musicKit.playbackState)
  }

  // 聲音是否已傳出：有音訊元素正在播放、時間在推進（MusicKit 的時間只到整秒）。
  function soundIsAudible() {
    return [...document.querySelectorAll('audio, video')].some(
      (mediaElement) => !mediaElement.paused && mediaElement.currentTime > 0.05 && mediaElement.readyState >= 3,
    )
  }

  // 歌曲已播放多久，精確至十分之一秒：MusicKit 只報整秒（四捨五入），整首歌的
  // 音訊元素又不保存自身歌曲的時間。因此在此維護一個時鐘：聲音傳出時由 0 開始，
  // 播放期間持續推進，只有與 MusicKit 的時間相差超過一秒（即跳播）才校正。
  function estimatePlaybackPosition(musicKit) {
    const currentItemId = musicKit.nowPlayingItem?.id ?? null
    const roughPosition = Number(musicKit.currentPlaybackTime) || 0
    const sampledAt = performance.now()
    let estimatedPosition = positionClock.seconds + (positionClock.advancing ? (sampledAt - positionClock.sampledAt) / 1000 : 0)
    if (positionClock.itemId !== currentItemId) estimatedPosition = roughPosition >= 1 ? roughPosition - 0.5 : 0
    else if (Math.abs(estimatedPosition - roughPosition) > 1.2) estimatedPosition = roughPosition
    Object.assign(positionClock, {
      itemId: currentItemId,
      seconds: estimatedPosition,
      sampledAt,
      advancing: musicKit.playbackState === 2 && soundIsAudible(),
    })
    return Math.max(0, estimatedPosition)
  }

  // 載入中：已要求播放但聲音未傳出（歌曲載入中、等待串流）。介面在此期間
  // 保持時間不動並顯示等待。只有歌曲首次發聲前才算：暫停後續播或跳播時
  // 聲音很快回復，Apple 自家播放器也不會顯示等待。
  function playbackIsLoading(musicKit) {
    const currentItemId = musicKit.nowPlayingItem?.id ?? null
    if (musicKit.playbackState === 2 && soundIsAudible()) lastSoundedItemId = currentItemId
    return playbackIsActive(musicKit) && currentItemId !== lastSoundedItemId
  }

  // 載入期間頻密檢查：聲音一傳出便立即再回報（MusicKit 那時不會發出通知）。
  function watchForSound(musicKit) {
    if (loadingPollTimer) return
    const watchStartedAt = performance.now()
    loadingPollTimer = setInterval(() => {
      if (playbackIsLoading(musicKit) && performance.now() - watchStartedAt < 30000) return
      clearInterval(loadingPollTimer)
      loadingPollTimer = null
      reportPlayback()
    }, 120)
  }

  // 換歌進行中（播放、跳過、跳至佇列某首）：MusicKit 會經過無歌曲、然後新歌
  // 停止、等待、載入等階段；這些都不回報，只回報最終狀態。
  async function runPlaybackTransition(changeAction) {
    transitionDepth++
    try {
      await changeAction()
    } finally {
      transitionDepth--
      reportPlayback()
    }
  }

  function startPlaybackCommand(command) {
    return runPlaybackTransition(() => beginPlayback(command))
  }

  // 量度一次播放需時多久：直至 MusicKit 取得佇列、直至歌曲時間首次推進（發聲）；
  // 結果回報主機記錄（只有時間）。
  function measurePlayStart(musicKit, startedAt, queuedAfterMs, action = 'play', previousItemId = null) {
    const reportTiming = (soundingAfterMs) =>
      sendToHost({
        timing: {
          action,
          queued: queuedAfterMs,
          sounding: soundingAfterMs,
          full: !musicKit.previewOnly && musicKit.isAuthorized,
          steps: finishTrace(),
        },
      })
    const checkForSound = () => {
      // 發聲的定義：播放中、時間推進中，而且（跳歌時）已換成另一首歌。
      const itemChanged = previousItemId === null || (musicKit.nowPlayingItem?.id ?? null) !== previousItemId
      if (itemChanged && musicKit.playbackState === 2 && soundIsAudible()) {
        clearInterval(soundPollTimer)
        clearTimeout(giveUpTimer)
        reportTiming(Math.round(performance.now() - startedAt))
      }
    }
    // 頻密檢查（Apple 自己的時間事件約每四分之一秒才來一次）。
    const soundPollTimer = setInterval(checkForSound, 30)
    const giveUpTimer = setTimeout(() => {
      clearInterval(soundPollTimer)
      reportTiming(null)
    }, 20000)
    checkForSound()
  }

  // 按下播放時 MusicKit 的佇列：專輯或播放列表（目錄或資料庫的）、電台、
  // 藝人的熱門歌曲、歌曲清單，或單首歌曲。
  async function beginPlayback({ id, songs, index, shuffle }) {
    userPauseHold = false
    const musicKit = await musicKitReady
    const playStartedAt = performance.now()
    if (id || songs) beginTrace()
    if (!id && !songs) {
      await musicKit.play()
      // 暫停保持期間元素是被直接暫停的，MusicKit 未必會自行恢復它；
      // 只恢復最近播放的那一個，避免舊元素一併出聲。
      const lastElement = [...trackedAudioElements].at(-1)
      if (lastElement?.paused && !lastElement.ended && lastElement.readyState >= 2) {
        lastElement.play().catch(() => {})
      }
      ensureAudibleOutput()
      return
    }
    lastSoundedItemId = null
    let queueDescriptor
    if (songs?.length) {
      queueDescriptor = { songs: songs.map((songCompositeId) => splitCompositeId(songCompositeId)[1]) }
    } else {
      const [resourceType, resourceKey] = splitCompositeId(id)
      if (resourceType === 'artists' || resourceType === 'library-artists') {
        const artistPage = await loadArtist({ id })
        queueDescriptor = { songs: artistPage.top.map((topTrack) => splitCompositeId(topTrack.id)[1]) }
      } else if (QUEUE_DESCRIPTOR_BY_TYPE[resourceType]) {
        queueDescriptor = QUEUE_DESCRIPTOR_BY_TYPE[resourceType](resourceKey)
      } else throw new Error('nothing to play')
    }
    // 要求的歌曲先播，然後（隨機模式下）其餘隨機排列：先按次序由該曲排入佇列，
    // 再開啟隨機，這樣該曲仍是第一首。（排入佇列時已開啟隨機的話，MusicKit 會按
    // 隨機次序計算起始位置，起始位置 0 會保留清單第一首在首位。）
    const shouldShuffle = typeof shuffle === 'boolean' ? shuffle : musicKit.shuffleMode === 1
    musicKit.shuffleMode = 0
    const startIndex = typeof index === 'number' && index > 0 ? index : 0
    await musicKit.setQueue({ ...queueDescriptor, startWith: startIndex, startPlaying: true })
    measurePlayStart(musicKit, playStartedAt, Math.round(performance.now() - playStartedAt))
    if (startIndex > 0 && musicKit.nowPlayingItemIndex !== startIndex) {
      await musicKit.changeToMediaAtIndex(startIndex).catch(() => {})
    }
    if (shouldShuffle) musicKit.shuffleMode = 1
    await musicKit.play().catch(() => {})
    ensureAudibleOutput()
    if (id) {
      const [resourceType] = splitCompositeId(id)
      playbackSource.id = id
      playbackSource.name = knownDisplayNames.get(id) ?? ''
      playbackSource.kind = KIND_BY_RESOURCE_TYPE[resourceType] ?? null
    } else {
      playbackSource.id = null
    }
  }

  const CONTROL_HANDLERS = {
    play: startPlaybackCommand,
    pause: async () => {
      userPauseHold = true
      const musicKit = await musicKitReady
      await musicKit.pause().catch(() => {})
      // 電台直播時 MusicKit 的 pause() 有時不起作用：直接暫停正在出聲的
      // 元素，並靠 userPauseHold 阻止其自行恢復，直至玩家按播放。
      for (const mediaElement of playingAudioElements()) mediaElement.pause()
      reportPlayback()
      reportAccountState(true)
    },
    next: () =>
      runPlaybackTransition(async () => {
        userPauseHold = false
        const musicKit = await musicKitReady
        const skipStartedAt = performance.now()
        const previousItemId = musicKit.nowPlayingItem?.id ?? null
        lastSoundedItemId = null
        beginTrace()
        await musicKit.skipToNextItem()
        ensureAudibleOutput()
        measurePlayStart(musicKit, skipStartedAt, Math.round(performance.now() - skipStartedAt), 'next', previousItemId)
      }),
    // 歌曲首數秒內按「上一首」回到前一首；其後則回到本曲開頭（與 Apple 自家相同）。
    previous: () =>
      runPlaybackTransition(async () => {
        const musicKit = await musicKitReady
        if (musicKit.currentPlaybackTime > 3) {
          await musicKit.seekToTime(0)
          return
        }
        userPauseHold = false
        const skipStartedAt = performance.now()
        const previousItemId = musicKit.nowPlayingItem?.id ?? null
        lastSoundedItemId = null
        beginTrace()
        await musicKit.skipToPreviousItem()
        ensureAudibleOutput()
        measurePlayStart(
          musicKit,
          skipStartedAt,
          Math.round(performance.now() - skipStartedAt),
          'previous',
          previousItemId,
        )
      }),
    seek: async ({ seconds }) => (await musicKitReady).seekToTime(Math.max(0, Number(seconds) || 0)),
    volume: async ({ percent }) => {
      const requestedPercent = Math.min(100, Math.max(0, Number(percent) || 0))
      lastRequestedVolumePercent = requestedPercent
      ;(await musicKitReady).volume = requestedPercent / 100
      ensureAudibleOutput()
      reportPlayback()
    },
    shuffle: async ({ on }) => {
      ;(await musicKitReady).shuffleMode = on ? 1 : 0
      reportPlayback()
    },
    // MusicKit 的重複模式：0 不重複、1 重複本曲、2 全部重複。
    repeat: async ({ mode }) => {
      ;(await musicKitReady).repeatMode = mode === 'one' ? 1 : mode === 'all' ? 2 : 0
      reportPlayback()
    },
    // 跳至佇列中相距 offset 首的歌曲。
    jump: ({ offset }) =>
      runPlaybackTransition(async () => {
        userPauseHold = false
        const musicKit = await musicKitReady
        lastSoundedItemId = null
        await musicKit.changeToMediaAtIndex(musicKit.nowPlayingItemIndex + Number(offset))
        ensureAudibleOutput()
      }),
    favorite: async ({ id, on }) => {
      const [resourceType, resourceKey] = splitCompositeId(id)
      // 我的最愛即 Apple Music 評分 1（其「喜愛」標記）：資料庫歌曲用其自身
      // 評分（library-songs，與資料庫讀取方式相同），否則用 Apple Music 歌曲的。
      const ratingPath = `/v1/me/ratings/${resourceType}/${resourceKey}`
      if (on) await requestAppleApi(ratingPath, {}, 'PUT', { type: 'rating', attributes: { value: 1 } })
      else await requestAppleApi(ratingPath, {}, 'DELETE')
      favouriteCache.set(id, Boolean(on))
      reportPlayback()
    },
    add: async ({ id }) => {
      const [resourceType, resourceKey] = splitCompositeId(id)
      await requestAppleApi('/v1/me/library', { [`ids[${resourceType}]`]: resourceKey }, 'POST')
    },
    // 登出：MusicKit 忘記帳戶（其憑證保存在頁面儲存空間），然後主機清除
    // Apple 的 cookie 並重新載入頁面。
    signOut: async () => {
      const musicKit = await musicKitReady
      await musicKit.unauthorize().catch(() => {})
      try {
        localStorage.clear()
        sessionStorage.clear()
      } catch {
        // 沒有保存的內容，或無可清除。
      }
      sendToHost({ signedOut: true })
    },
  }

  // ── 正在播放的回報 ──────────────────────────────────────────────────────────
  // 已標記為最愛（或取消）的歌曲，以 Apple Music 所說或在此更改的為準。資料庫
  // 歌曲的評分是其自身的（library-songs；以 Apple Music 歌曲查詢則沒有評分）。
  // 未能取得答案時，下次再問。
  async function currentFavouriteState(trackEntry) {
    const musicKit = await musicKitReady
    if (!trackEntry || !musicKit.isAuthorized) return null
    if (!favouriteCache.has(trackEntry.id)) {
      const [resourceType, resourceKey] = splitCompositeId(trackEntry.id)
      const ratingPayload = await requestAppleApi(`/v1/me/ratings/${resourceType}/${resourceKey}`)
      favouriteCache.set(trackEntry.id, ratingPayload?.data?.[0]?.attributes?.value === 1)
    }
    return favouriteCache.get(trackEntry.id)
  }

  // MusicKit 佇列中的一首歌，整理成介面顯示歌曲的形狀。
  function shapeQueuedTrack(mediaItem) {
    if (!mediaItem) return null
    const mediaAttributes = mediaItem.attributes ?? {}
    // 資料庫歌曲有自己的 id（i.…，或由 Apple Music 加入的 a.…），其 Apple Music
    // id 則是數字。MusicKit 先說播放中的資料庫歌曲是 library-songs，其後又以
    // 相同 id 稱為 song；其播放參數全程表明它屬於資料庫。（若 id 的種類改變，
    // 歌詞會以資料庫 id 向 Apple Music 重新查詢並失敗。）
    const isLibraryTrack =
      mediaItem.type === 'library-songs' || mediaItem.playParams?.isLibrary === true || String(mediaItem.id).startsWith('i.')
    const trackKind = isLibraryTrack ? 'library-songs' : 'songs'
    const compositeId = `${trackKind}:${mediaItem.id}`
    return {
      id: compositeId,
      name: mediaAttributes.name ?? mediaItem.title ?? '',
      artist: mediaAttributes.artistName ?? mediaItem.artistName ?? '',
      album: mediaAttributes.albumName ?? mediaItem.albumName ?? '',
      albumId: linkedAlbumId({ attributes: mediaAttributes, relationships: mediaItem.relationships }),
      artistId: linkedArtistId({ attributes: mediaAttributes, relationships: mediaItem.relationships }),
      image: artworkUrl(mediaAttributes.artwork),
      color: artworkColour(mediaAttributes.artwork),
      duration: Number(mediaAttributes.durationInMillis ?? mediaItem.playbackDuration ?? 0) / 1000,
      explicit: mediaAttributes.contentRating === 'explicit',
      number: mediaAttributes.trackNumber ?? null,
    }
  }

  function reportPlayback() {
    playbackReportChain = playbackReportChain
      .then(async () => {
        const musicKit = musicKitInstance()
        if (!musicKit || transitionDepth > 0) return
        const currentItem = musicKit.nowPlayingItem
        if (!currentItem) {
          // 只有佇列已空才算沒有播放（歌曲之間 MusicKit 會短暫沒有當前歌曲）。
          if (!musicKit.queue?.items?.length) sendToHost({ playback: null })
          return
        }
        const currentTrack = shapeQueuedTrack(currentItem)
        const favouriteState = await currentFavouriteState(currentTrack).catch(() => null)
        const currentIndex = musicKit.nowPlayingItemIndex ?? 0
        const queueItems = musicKit.queue?.items ?? []
        const playbackDuration = Number(musicKit.currentPlaybackDuration) || currentTrack.duration
        const isLoadingNow = playbackIsLoading(musicKit)
        if (isLoadingNow) watchForSound(musicKit)
        const itemContainer = currentItem.container
        const sourceDescription =
          playbackSource.id && (!itemContainer?.id || playbackSource.id.endsWith(`:${itemContainer.id}`))
            ? { id: playbackSource.id, name: playbackSource.name, kind: playbackSource.kind }
            : null
        sendToHost({
          playback: {
            track: { ...currentTrack, favorite: favouriteState },
            context: sourceDescription?.kind ? sourceDescription : null,
            playing: playbackIsActive(musicKit) && !userPauseHold,
            loading: isLoadingNow && !userPauseHold,
            position: estimatePlaybackPosition(musicKit),
            duration: playbackDuration,
            // 沒有訂閱的帳戶或未登入時，Apple Music 只播放歌曲的試聽片段（90 秒）。
            preview: currentTrack.duration > 0 && playbackDuration > 0 && playbackDuration < currentTrack.duration - 5,
            shuffle: musicKit.shuffleMode === 1,
            repeat: musicKit.repeatMode === 1 ? 'one' : musicKit.repeatMode === 2 ? 'all' : 'off',
            volume: typeof musicKit.volume === 'number' ? musicKit.volume : null,
            next: queueItems
              .slice(currentIndex + 1, currentIndex + 11)
              .map(shapeQueuedTrack)
              .filter(Boolean),
          },
        })
      })
      .catch(() => {})
  }

  // ── 帳戶狀態 ────────────────────────────────────────────────────────────────
  // 帳戶圖片：其 Apple Music 個人檔案圖片（如已建立），登入後查詢一次。
  async function requestProfilePicture() {
    profilePicture.requested = true
    const profilePayload = await requestAppleApi('/v1/me/social-profile', { 'art[url]': 'f' }).catch(() => null)
    profilePicture.url = artworkUrl(profilePayload?.data?.[0]?.attributes?.artwork, 160)
    reportAccountState(true)
  }

  // 是否已登入（及帳戶圖片），以及是否正在播放。
  function reportAccountState(alwaysReport = false) {
    const musicKit = musicKitInstance()
    if (!musicKit?.storefrontId) return
    const signedIn = Boolean(musicKit.isAuthorized)
    if (signedIn && !profilePicture.requested) requestProfilePicture()
    if (!signedIn) Object.assign(profilePicture, { url: null, requested: false })
    const stateSnapshot = JSON.stringify({ signedIn, playing: playbackIsActive(musicKit) && !userPauseHold, avatar: profilePicture.url })
    if (stateSnapshot === lastStateSnapshot && !alwaysReport) return
    lastStateSnapshot = stateSnapshot
    sendToHost(JSON.parse(stateSnapshot))
  }

  function onMusicKitReady(musicKit) {
    // 本頁已就緒（頁面重新載入後，錯過的查詢會再次提出）。
    sendToHost({ ready: true })
    const PLAYBACK_EVENT_NAMES = [
      'playbackStateDidChange',
      'nowPlayingItemDidChange',
      'queueItemsDidChange',
      'queuePositionDidChange',
      'shuffleModeDidChange',
      'repeatModeDidChange',
      'playbackVolumeDidChange',
    ]
    // MusicKit 自身的狀態，作為播放計時期間的步驟記錄。
    const PLAYBACK_STATE_NAMES = [
      'none',
      'loading',
      'playing',
      'paused',
      'stopped',
      'ended',
      'seeking',
      '',
      'waiting',
      'stalled',
      'completed',
    ]
    musicKit.addEventListener('playbackStateDidChange', () =>
      markTrace(`mk:${PLAYBACK_STATE_NAMES[musicKit.playbackState] ?? musicKit.playbackState}`),
    )
    // 每首歌播放數秒後預取下一首（不與歌曲開頭爭奪資源），佇列改變時亦然
    // （隨機排列、換了清單）。
    let prefetchTimer
    const schedulePrefetch = () => {
      clearTimeout(prefetchTimer)
      prefetchTimer = setTimeout(() => {
        if (musicKit.playbackState === 2) prefetchFollowingSong(musicKit)
      }, PREFETCH_DELAY_MS)
    }
    for (const eventName of ['nowPlayingItemDidChange', 'queueItemsDidChange', 'shuffleModeDidChange']) {
      musicKit.addEventListener(eventName, schedulePrefetch)
    }
    musicKit.addEventListener('playbackStateDidChange', () => {
      if (musicKit.playbackState === 2) schedulePrefetch()
    })
    for (const eventName of PLAYBACK_EVENT_NAMES) {
      musicKit.addEventListener(eventName, () => {
        reportPlayback()
        reportAccountState()
      })
    }
    // 跳播會移動時間：那時再回報一次（播放期間介面自行推進時間）。
    musicKit.addEventListener('playbackTimeDidChange', () => {
      const reportedTime = Number(musicKit.currentPlaybackTime) || 0
      if (Math.abs(reportedTime - (lastKnownPlaybackSeconds + (Date.now() - lastKnownPlaybackAt) / 1000)) > 2 && musicKit.playbackState === 2) {
        reportPlayback()
      }
      lastKnownPlaybackSeconds = reportedTime
      lastKnownPlaybackAt = Date.now()
    })
    musicKit.addEventListener('authorizationStatusDidChange', () => {
      favouriteCache.clear()
      reportAccountState(true)
      reportPlayback()
    })
    reportAccountState(true)
    reportPlayback()
  }

  // ── 啟動：攔截器、駕駛室喇叭、主機訊息與定期回報 ────────────────────────────
  // 貨車自身的喇叭（cab_sound.js，先行載入）：只接入可安全處理的 Apple
  // 音訊元素；受保護串流保留原生輸出，避免 WebAudio 靜音且無法還原。
  installAudioTracking()
  installFetchInterceptor()
  installXhrInterceptor()
  musicKitReady = waitForMusicKit()

  const cabSoundClient = window.yestplayCabSound?.(cabSafeAudioElement, sendToHost)
  setInterval(() => {
    ensureAudibleOutput()
    cabSoundClient?.tick()
  }, 250)
  const CAB_COMMAND_HANDLERS = {
    speakers: (data) => cabSoundClient?.speakers(data.speakers),
    head: (data) => cabSoundClient?.head(data),
    outside: (data) => cabSoundClient?.outside(data.on, data.distance),
    equalizer: (data) => cabSoundClient?.equalizer(data),
    spectrum: (data) => cabSoundClient?.spectrum(data.on),
  }

  window.chrome?.webview?.addEventListener('message', ({ data }) => {
    if (CAB_COMMAND_HANDLERS[data?.action]) CAB_COMMAND_HANDLERS[data.action](data)
    else if (data?.action === 'ask') dispatchQuestion(data.id, data.question)
    else CONTROL_HANDLERS[data?.action]?.(data)?.catch?.(() => {})
  })

  musicKitReady.then(onMusicKitReady)
  lastKnownPlaybackAt = Date.now()
  setInterval(() => reportAccountState(), 1000)
})()
