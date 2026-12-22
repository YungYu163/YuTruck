// YestPlay 的 Spotify 後端腳本：注入 Spotify 網頁播放器頁面，在頁面內部替駕駛室應用做事。
// 駕駛室看到的 Spotify 應用是 YestPlay 自己的介面；這個腳本藏在頁面裏，負責兩類工作：
//
// 一、查詢：首頁、媒體庫、瀏覽、搜尋、播放清單／專輯／藝人頁面、歌詞。查詢走 Spotify
//     自己的 pathfinder 介面，用頁面自己的登入工作階段發問；每個查詢的名稱與雜湊值
//     從頁面自己的程式碼裏找，因為它們隨頁面每次改版而變。
// 二、播放：經 Spotify Connect 指示裝置播放（這個頁面本身就是裝置）；Connect 未就緒時
//     改按頁面自己的按鈕。在本頁播放時，暫停與繼續直接按頁面按鈕、淡入淡出直接調
//     播放元素的音量，因為 Connect 指令要繞經伺服器往返，狀態回來更遲，離開與回到
//     遊戲之間的一暫一播曾在途中交叉，令音樂停住。
//
// 正在播放甚麼，同樣以 Connect 的狀態為準（頁面聽到的那一份），歌曲名稱與封面再另行查詢。
//
// 帳戶資料不離開頁面：工作階段憑證與裝置清單只在頁面內按頁面原本的用法使用，送回
// 駕駛室的只有應用要顯示的內容（名稱、封面、播放狀態）。「已按讚的歌曲」原址含有
// 帳戶名稱，對外一律改寫為 spotify:collection:tracks；帳戶方面只回報是否已登入。
;(() => {
  if (location.hostname !== 'open.spotify.com' || window.top !== window) return
  const sendHost = (message) => window.chrome?.webview?.postMessage(message)
  const rawFetch = window.fetch.bind(window)
  const fail = (message) => {
    throw new Error(message)
  }
  const clampShare = (value, high, low) => Math.min(high, Math.max(low, value))

  // --- 播放耗時記錄：只記步驟種類與毫秒數，供主機日誌診斷；不記網址、不記內容 -------------
  const timingLog = { startedAt: null, actionKind: null, entries: [], ticker: null }
  const markStep = (stepName) => {
    if (timingLog.startedAt !== null && timingLog.entries.length < 60) {
      timingLog.entries.push(`${stepName} ${Math.round(performance.now() - timingLog.startedAt)}`)
    }
  }
  const STEP_PATTERNS = [
    [/\/player\/command\//, 'command'],
    [/\/connect\/volume/, 'volume'],
    [/widevine-license/, 'licence'],
    [/\/track-playback\//, 'playback'],
    [/\/storage-resolve\//, 'resolve'],
    [/\/(audio|seektables)\//, 'audio'],
  ]
  const stepKindFor = (requestUrl) =>
    STEP_PATTERNS.find(([patternRe]) => patternRe.test(String(requestUrl)))?.[1] ?? null
  const requestStepKind = (requestUrl) => (timingLog.startedAt === null ? null : stepKindFor(requestUrl))

  // --- 旁觀頁面送出的請求（只看不改）：工作階段、查詢雜湊、Connect 裝置 -------------------
  const SESSION_HEADER_NAMES = ['authorization', 'client-token', 'app-platform', 'spotify-app-version', 'accept-language']
  const sessionState = { captured: null, waiters: [] }
  const queryHashes = new Map()
  // Connect 狀態：服務基址、本頁裝置（播放器自己的 40 字元識別碼）、觀察者給出的前綴
  // （hobs_ 之後那截，本身不是裝置識別碼）、以及目前正在播放的裝置。
  const connectState = { baseUrl: null, ownDevice: null, observerPrefix: null, activeDevice: null }

  const toHeaders = (headerSource) => {
    try {
      return new Headers(headerSource ?? undefined)
    } catch {
      return new Headers()
    }
  }
  const adoptSession = (sentHeaders) => {
    sessionState.captured = Object.fromEntries(
      SESSION_HEADER_NAMES.filter((headerName) => sentHeaders.get(headerName)).map((headerName) => [
        headerName,
        sentHeaders.get(headerName),
      ]),
    )
    sessionState.waiters.splice(0).forEach((resolveWait) => resolveWait())
  }
  const CONNECT_BASE_RE = /^(https:\/\/[^/]+\/connect-state)\/v1\//
  const OBSERVER_RE = /\/connect-state\/v1\/devices\/hobs_([0-9a-f]+)/
  // 裝置自己的識別碼出現在播放器自己的請求裏（指令、播放登記）。
  const DEVICE_RE = /\/(?:player\/command\/from|track-playback\/v1\/devices)\/([0-9a-f]{40})(?:[/?]|$)/
  const observeOutgoing = (requestUrl, requestHeaders, requestBody) => {
    try {
      if (requestUrl.includes('/pathfinder/')) {
        const sentHeaders = toHeaders(requestHeaders)
        if (sentHeaders.get('authorization')) adoptSession(sentHeaders)
        if (typeof requestBody === 'string') {
          const parsedBody = JSON.parse(requestBody)
          const queryHash = parsedBody?.extensions?.persistedQuery?.sha256Hash
          if (parsedBody?.operationName && queryHash) queryHashes.set(parsedBody.operationName, queryHash)
        }
      }
      const endpointMatch = requestUrl.match(CONNECT_BASE_RE)
      if (endpointMatch) connectState.baseUrl = endpointMatch[1]
      const observerMatch = requestUrl.match(OBSERVER_RE)
      if (observerMatch) connectState.observerPrefix = observerMatch[1]
      const deviceMatch = requestUrl.match(DEVICE_RE)
      if (deviceMatch) connectState.ownDevice = deviceMatch[1]
      // 播放器登記自己時，識別碼在它送出的內容裏。
      if (/\/track-playback\/v1\/devices\/?$/.test(requestUrl) && typeof requestBody === 'string') {
        const deviceId = JSON.parse(requestBody)?.device?.device_id
        if (/^[0-9a-f]{40}$/.test(deviceId ?? '')) connectState.ownDevice = deviceId
      }
    } catch {
      // 看不懂的請求照原樣放行，不屬於我們處理的範圍。
    }
  }

  window.fetch = function (requestInput, requestInit) {
    const requestUrl =
      typeof requestInput === 'string'
        ? requestInput
        : requestInput instanceof URL
          ? requestInput.href
          : (requestInput?.url ?? '')
    observeOutgoing(
      requestUrl,
      requestInit?.headers ?? (requestInput instanceof Request ? requestInput.headers : undefined),
      requestInit?.body,
    )
    const responsePromise = rawFetch(requestInput, requestInit)
    const stepKind = requestStepKind(requestUrl)
    if (stepKind) {
      markStep(`${stepKind}>`)
      responsePromise.then(
        () => markStep(stepKind),
        () => markStep(`${stepKind}!`),
      )
    }
    // 頁面續期工作階段時跟上新憑證；裝置登記的回覆即帳戶的 Connect 狀態，一併聽取。
    if (requestUrl.startsWith('https://open.spotify.com/api/token')) {
      responsePromise
        .then((responseValue) => responseValue.clone().json())
        .then((tokenData) => {
          if (tokenData?.accessToken && sessionState.captured) {
            sessionState.captured.authorization = `Bearer ${tokenData.accessToken}`
          }
        })
        .catch(() => {})
    }
    if (/\/connect-state\/v1\/devices\//.test(requestUrl)) {
      responsePromise
        .then((responseValue) => responseValue.clone().json())
        .then(onCluster)
        .catch(() => {})
    }
    return responsePromise
  }

  const XHR_MARK = Symbol('yestplay')
  const nativeOpen = XMLHttpRequest.prototype.open
  const nativeSetRequestHeader = XMLHttpRequest.prototype.setRequestHeader
  const nativeSend = XMLHttpRequest.prototype.send
  XMLHttpRequest.prototype.open = function (method, url) {
    this[XHR_MARK] = { url: String(url), headers: {} }
    return nativeOpen.apply(this, arguments)
  }
  XMLHttpRequest.prototype.setRequestHeader = function (name, value) {
    if (this[XHR_MARK]) this[XHR_MARK].headers[String(name).toLowerCase()] = value
    return nativeSetRequestHeader.apply(this, arguments)
  }
  XMLHttpRequest.prototype.send = function (body) {
    if (this[XHR_MARK]) {
      observeOutgoing(this[XHR_MARK].url, this[XHR_MARK].headers, body)
      const stepKind = requestStepKind(this[XHR_MARK].url)
      if (stepKind) {
        markStep(`${stepKind}>`)
        this.addEventListener('loadend', () => markStep(stepKind), { once: true })
      }
    }
    return nativeSend.apply(this, arguments)
  }

  // Connect 狀態經 dealer 插座推送，頁面聽到的那一份我們也聽。
  const NativeWebSocket = window.WebSocket
  window.WebSocket = new Proxy(NativeWebSocket, {
    construct(target, args) {
      const socket = Reflect.construct(target, args)
      if (String(args[0]).includes('dealer')) socket.addEventListener('message', (event) => onDealerMessage(event.data))
      return socket
    },
  })

  const decodePayload = async (encodedText, payloadHeaders) => {
    const bytes = Uint8Array.from(atob(encodedText), (char) => char.charCodeAt(0))
    const gzipped =
      /gzip/i.test(payloadHeaders?.['Transfer-Encoding'] ?? '') || (bytes[0] === 0x1f && bytes[1] === 0x8b)
    const byteStream = new Blob([bytes]).stream()
    return JSON.parse(
      await new Response(gzipped ? byteStream.pipeThrough(new DecompressionStream('gzip')) : byteStream).text(),
    )
  }
  const onDealerMessage = async (rawData) => {
    try {
      if (typeof rawData !== 'string') return
      const dealerMessage = JSON.parse(rawData)
      if (!String(dealerMessage.uri ?? '').startsWith('hm://connect-state/v1/cluster')) return
      let clusterPayload = dealerMessage.payloads?.[0]
      if (typeof clusterPayload === 'string') clusterPayload = await decodePayload(clusterPayload, dealerMessage.headers)
      onCluster(clusterPayload)
    } catch {
      // 頁面自己會讀的訊息，讀不懂就放過。
    }
  }

  // --- 查詢定義：從頁面自己的程式碼裏找 -----------------------------------------------------
  // 頁面程式碼裏每個查詢的定義形如 ("home","query","<sha256>",…)。
  const QUERY_DEF_RE = /"([A-Za-z0-9]+)","(?:query|mutation)","([0-9a-f]{64})"/g
  const PLAYER_SCRIPT_RE = /^https:\/\/open\.spotifycdn\.com\/cdn\/build\/web-player\/[^?#]+\.js$/
  const scannedScripts = new Set()
  const scanPlayerScripts = async () => {
    const candidateUrls = [
      ...performance.getEntriesByType('resource').map((resourceEntry) => resourceEntry.name),
      ...[...document.scripts].map((scriptElement) => scriptElement.src),
    ].filter((scriptUrl) => PLAYER_SCRIPT_RE.test(scriptUrl) && !scannedScripts.has(scriptUrl))
    for (const scriptUrl of new Set(candidateUrls)) {
      scannedScripts.add(scriptUrl)
      try {
        const scriptText = await (await rawFetch(scriptUrl)).text()
        for (const [, queryName, queryHash] of scriptText.matchAll(QUERY_DEF_RE)) {
          if (!queryHashes.has(queryName)) queryHashes.set(queryName, queryHash)
        }
      } catch {
        scannedScripts.delete(scriptUrl)
      }
    }
  }
  const lookupQueryHash = async (queryName) => {
    if (!queryHashes.has(queryName)) await scanPlayerScripts()
    return queryHashes.get(queryName)
  }

  // 工作階段在頁面第一次向 Spotify 發問時便已存在（載入時就會問），等它出現即可。
  const SESSION_TIMEOUT_MS = 20000
  const awaitSession = () =>
    sessionState.captured
      ? Promise.resolve()
      : new Promise((resolveWait, rejectWait) => {
          sessionState.waiters.push(resolveWait)
          setTimeout(() => rejectWait(new Error('no session')), SESSION_TIMEOUT_MS)
        })

  const askPathfinder = async (operationNameValue, variablesValue) => {
    await awaitSession()
    const queryHash = await lookupQueryHash(operationNameValue)
    if (!queryHash) fail(`no query ${operationNameValue}`)
    const sendQuery = () =>
      rawFetch('https://api-partner.spotify.com/pathfinder/v2/query', {
        method: 'POST',
        headers: {
          ...sessionState.captured,
          'content-type': 'application/json;charset=UTF-8',
          accept: 'application/json',
        },
        body: JSON.stringify({
          variables: variablesValue,
          operationName: operationNameValue,
          extensions: { persistedQuery: { version: 1, sha256Hash: queryHash } },
        }),
      })
    let responseValue = await sendQuery()
    // 工作階段過期：等頁面續期後用新憑證再問一次。
    if (responseValue.status === 401) {
      sessionState.captured = null
      await awaitSession()
      responseValue = await sendQuery()
    }
    if (!responseValue.ok) fail(`${operationNameValue}: ${responseValue.status}`)
    const responseJson = await responseValue.json()
    if (!responseJson?.data) fail(`${operationNameValue}: no data`)
    return responseJson.data
  }

  // --- 把 Spotify 的回覆裁剪成應用要顯示的形狀 ------------------------------------------------
  const DEFAULT_COLOUR = '#535353'
  const LIKED_URI = 'spotify:collection:tracks'
  // 「已按讚的歌曲」原址含有帳戶名稱，只留在頁面內，永不外送。
  let likedRealUri = null
  let likedTitle = null

  const toPublicUri = (uriValue) => {
    if (!uriValue) return uriValue
    if (/^spotify:user:[^:]+:collection$/.test(uriValue) || uriValue === likedRealUri) {
      likedRealUri = likedRealUri ?? uriValue
      return LIKED_URI
    }
    const legacyMatch = uriValue.match(/^spotify:user:[^:]+:playlist:([A-Za-z0-9]+)$/)
    return legacyMatch ? `spotify:playlist:${legacyMatch[1]}` : uriValue
  }
  const toRealUri = (uriValue) => (uriValue === LIKED_URI ? (likedRealUri ?? uriValue) : uriValue)

  const unwrapData = (wrapper) => wrapper?.data ?? wrapper ?? null
  const pickImage = (imageSources) => {
    const usable = (imageSources ?? []).filter((source) => source?.url)
    if (usable.length === 0) return null
    const sized = usable.filter((source) => source.width).sort((a, b) => a.width - b.width)
    return (sized.find((source) => source.width >= 300) ?? sized.at(-1) ?? usable[0]).url
  }
  const pickColour = (colourSet) => {
    const chosen = colourSet?.colorDark ?? colourSet?.colorRaw ?? colourSet?.colorLight
    return chosen?.hex && !chosen.isFallback ? chosen.hex : DEFAULT_COLOUR
  }
  const coverFields = (artwork) => ({
    image: pickImage(artwork?.sources),
    color: pickColour(artwork?.extractedColors),
  })
  const artistNames = (artistsData) =>
    (artistsData?.items ?? []).map((artistEntry) => artistEntry?.profile?.name).filter(Boolean)
  // Spotify 的簡介是 HTML（內含連往其他播放清單的連結），只取文字。
  const plainWords = (htmlText) => {
    if (!htmlText) return ''
    const parsedPage = new DOMParser().parseFromString(String(htmlText), 'text/html')
    return (parsedPage.body.textContent ?? '').replace(/\s+/g, ' ').trim()
  }

  const shapeTrack = (rawTrack, albumArg) => {
    if (rawTrack?.__typename && rawTrack.__typename !== 'Track') return null
    if (!rawTrack?.uri?.startsWith('spotify:track:')) return null
    const albumData = rawTrack.albumOfTrack ?? albumArg ?? {}
    const coverArt = albumData.coverArt ?? albumArg?.coverArt
    return {
      uri: rawTrack.uri,
      name: rawTrack.name ?? '',
      artists: (rawTrack.artists?.items ?? rawTrack.firstArtist?.items ?? [])
        .map((artistEntry) => ({
          uri: artistEntry.uri,
          name: artistEntry.profile?.name ?? '',
        }))
        .filter((artistEntry) => artistEntry.uri && artistEntry.name),
      album: {
        uri: albumData.uri ?? albumArg?.uri ?? '',
        name: albumData.name ?? albumArg?.name ?? '',
      },
      image: pickImage(coverArt?.sources),
      color: pickColour(coverArt?.extractedColors),
      duration: Number((rawTrack.duration ?? rawTrack.trackDuration)?.totalMilliseconds ?? 0) / 1000,
      explicit: rawTrack.contentRating?.label === 'EXPLICIT',
      ...(typeof rawTrack.saved === 'boolean' ? { saved: rawTrack.saved } : {}),
    }
  }

  const shapeItem = (rawItem, extraFields = {}) => {
    if (!rawItem) return null
    const baseFields = { by: '', description: '', ...extraFields }
    switch (rawItem.__typename) {
      case 'Playlist': {
        const picture = rawItem.images?.items?.[0]
        return {
          ...baseFields,
          uri: toPublicUri(rawItem.uri),
          kind: 'playlist',
          name: rawItem.name ?? '',
          by: unwrapData(rawItem.ownerV2)?.name ?? '',
          description: plainWords(rawItem.description),
          ...coverFields(picture),
        }
      }
      case 'Album': {
        const byLine = artistNames(rawItem.artists).join(', ')
        return {
          ...baseFields,
          uri: rawItem.uri,
          kind: 'album',
          name: rawItem.name ?? '',
          by: byLine,
          description: byLine,
          ...coverFields(rawItem.coverArt),
        }
      }
      case 'Artist':
        return {
          ...baseFields,
          uri: rawItem.uri,
          kind: 'artist',
          name: rawItem.profile?.name ?? '',
          ...coverFields(rawItem.visuals?.avatarImage),
        }
      case 'Podcast':
        return {
          ...baseFields,
          uri: rawItem.uri,
          kind: 'show',
          name: rawItem.name ?? '',
          by: rawItem.publisher?.name ?? '',
          ...coverFields(rawItem.coverArt),
        }
      case 'PseudoPlaylist': {
        // 只認「已按讚的歌曲」（新址或舊址），「你的集數」不算。
        if (rawItem.uri !== LIKED_URI && !/^spotify:user:[^:]+:collection$/.test(rawItem.uri ?? '')) return null
        likedRealUri = rawItem.uri
        likedTitle = rawItem.name ?? likedTitle
        return {
          ...baseFields,
          uri: LIKED_URI,
          kind: 'liked',
          name: rawItem.name ?? '',
          songs: Number(rawItem.count ?? 0),
          image: null,
          color: pickColour(rawItem.image?.extractedColors),
        }
      }
      case 'Track': {
        const shaped = shapeTrack(rawItem)
        if (!shaped) return null
        const byLine = shaped.artists.map((artistEntry) => artistEntry.name).join(', ')
        return {
          ...baseFields,
          uri: shaped.uri,
          kind: 'track',
          name: shaped.name,
          by: byLine,
          description: shaped.artists.map((artistEntry) => artistEntry.name).join(', '),
          image: shaped.image,
          color: shaped.color,
          context: shaped.album.uri,
        }
      }
      default:
        return null
    }
  }
  const shapeItems = (rawList, pickEntry = (entry) => entry) =>
    (rawList ?? [])
      .map((entry) => shapeItem(unwrapData(pickEntry(entry))))
      .filter((shaped) => shaped?.uri && shaped.name)
  const titleText = (titleData) =>
    titleData?.transformedLabel ??
    titleData?.translatedBaseText ??
    titleData?.text ??
    (typeof titleData === 'string' ? titleData : '')

  const fetchHome = async ({ facet: facetValue }) => {
    const homeData = await askPathfinder('home', {
      homeEndUserIntegration: 'INTEGRATION_WEB_PLAYER',
      timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
      sp_t: '',
      facet: facetValue ?? '',
      sectionItemsLimit: 10,
      includeHomeChapterVideoCards: false,
      includeEpisodeContentRatingsV2: false,
    })
    const homePage = homeData.home ?? {}
    const homeSections = homePage.sectionContainer?.sections?.items ?? []
    let shortcutItems = []
    const shelfList = []
    for (const sectionEntry of homeSections) {
      const sectionItems = shapeItems(sectionEntry.sectionItems?.items, (entry) => entry.content)
      if (sectionItems.length === 0) continue
      if (/Short/i.test(sectionEntry.data?.__typename ?? '')) {
        shortcutItems = shortcutItems.length ? shortcutItems : sectionItems
      } else {
        // 「最近播放」架子按 Spotify 自己的資料辨認，應用會留起即時顯示。
        const isRecent = /RecentlyPlayed/i.test(sectionEntry.data?.__typename ?? '')
        shelfList.push({
          title: titleText(sectionEntry.data?.title),
          items: sectionItems,
          ...(isRecent ? { recent: isRecent } : {}),
        })
      }
    }
    const chipList = (homePage.homeChips ?? [])
      .map((chipEntry) => ({
        id: String(chipEntry?.id ?? ''),
        label: titleText(chipEntry?.label),
      }))
      .filter((chipEntry) => chipEntry.id && chipEntry.label)
    return {
      chips: chipList,
      shortcuts: shortcutItems.slice(0, 8),
      sections: shelfList.filter((shelf) => shelf.title),
    }
  }

  // 歌詞：走 Spotify 自己的歌詞服務（網頁播放器問的那個），逐行連同演唱時間、來源與
  // Spotify 給的配色；沒有歌詞的歌曲回空答案。
  const emptyLyrics = () => ({ synced: false, lines: [] })
  const argbToHex = (argbValue) => {
    const numeric = Number(argbValue)
    return Number.isFinite(numeric) ? `#${((numeric >>> 0) & 0xffffff).toString(16).padStart(6, '0')}` : null
  }
  const fetchLyrics = async ({ uri: trackUri }) => {
    const trackId = /^spotify:track:([0-9A-Za-z]{22})$/.exec(trackUri ?? '')?.[1]
    if (!trackId) return emptyLyrics()
    await awaitSession()
    const lyricsResponse = await rawFetch(
      `https://spclient.wg.spotify.com/color-lyrics/v2/track/${trackId}?format=json&vocalRemoval=false&market=from_token`,
      { headers: { ...sessionState.captured, 'app-platform': 'WebPlayer', accept: 'application/json' } },
    )
    // 這首歌沒有歌詞。
    if (lyricsResponse.status === 404) return emptyLyrics()
    if (!lyricsResponse.ok) fail(`lyrics: ${lyricsResponse.status}`)
    const lyricsJson = await lyricsResponse.json()
    const lyricsData = lyricsJson?.lyrics ?? {}
    const isSynced = lyricsData.syncType === 'LINE_SYNCED'
    const colourSet = lyricsJson?.colors
    const [bgColour, textColour, highlightColour] = [colourSet?.background, colourSet?.text, colourSet?.highlightText].map(
      argbToHex,
    )
    return {
      synced: isSynced,
      lines: (lyricsData.lines ?? []).map((lineEntry) => ({
        start: isSynced ? Number(lineEntry.startTimeMs) / 1000 || 0 : 0,
        end: isSynced ? Number(lineEntry.endTimeMs) / 1000 || 0 : 0,
        text: String(lineEntry.words ?? ''),
      })),
      provider: String(lyricsData.providerDisplayName ?? lyricsData.provider ?? ''),
      ...(bgColour && textColour && highlightColour
        ? { colors: { background: bgColour, text: textColour, highlight: highlightColour } }
        : {}),
      rtl: Boolean(lyricsData.isRtlLanguage),
    }
  }

  const fetchLibrary = async () => {
    const libraryData = await askPathfinder('libraryV3', {
      filters: [],
      order: null,
      textFilter: null,
      features: ['LIKED_SONGS', 'YOUR_EPISODES_V2', 'PRERELEASES', 'PRERELEASES_V2', 'EVENTS'],
      limit: 50,
      offset: 0,
      flatten: false,
      expandedFolders: [],
      folderUri: null,
      includeFoldersWhenFlattening: true,
    })
    return (libraryData.me?.libraryV3?.items ?? [])
      .map((entry) => shapeItem(unwrapData(entry.item), entry.pinned ? { pinned: true } : {}))
      .filter((shaped) => shaped?.uri && shaped.name)
  }

  const fetchBrowse = async () => {
    const browseData = await askPathfinder('browseAll', {
      browseEndUserIntegration: 'INTEGRATION_WEB_PLAYER',
      pagePagination: { offset: 0, limit: 10 },
      sectionPagination: { offset: 0, limit: 99 },
    })
    const tileEntries = (browseData.browseStart?.sections?.items ?? []).flatMap(
      (sectionEntry) => sectionEntry.sectionItems?.items ?? [],
    )
    return tileEntries
      .map((tileEntry) => {
        // 磚塊的卡片藏在 content.data.data.cardRepresentation（包了兩層的區段容器）。
        const unwrapped = unwrapData(tileEntry.content)
        const cardData = unwrapped?.data?.cardRepresentation ?? unwrapped?.cardRepresentation
        const tileName = titleText(cardData?.title)
        if (!tileName) return null
        const tileColour = cardData.backgroundColor?.hex ?? DEFAULT_COLOUR
        const artUrl = pickImage(cardData.artwork?.sources)
        return {
          name: tileName,
          color: tileColour,
          cover: artUrl
            ? {
                uri: tileEntry.uri ?? tileName,
                kind: 'playlist',
                name: tileName,
                by: '',
                description: '',
                image: artUrl,
                color: tileColour,
              }
            : null,
        }
      })
      .filter(Boolean)
  }

  const fetchSearch = async ({ query: searchTerm }) => {
    const searchData = await askPathfinder('searchDesktop', {
      searchTerm,
      offset: 0,
      limit: 10,
      numberOfTopResults: 5,
      includeAudiobooks: false,
      includeArtistHasConcertsField: false,
      includePreReleases: false,
      includeLocalConcertsField: false,
      includeAuthors: false,
    })
    const results = searchData.searchV2 ?? {}
    const trackList = (results.tracksV2?.items ?? [])
      .map((entry) => shapeTrack(unwrapData(entry.item)))
      .filter(Boolean)
    let topItem = null
    let topSong = null
    for (const entry of results.topResultsV2?.itemsV2 ?? []) {
      const entityData = unwrapData(entry.item)
      if (entityData?.__typename === 'Track') topSong = shapeTrack(entityData)
      else topItem = shapeItem(entityData)
      if (topItem || topSong) break
    }
    if (topItem) topSong = null
    return {
      top: topItem,
      topTrack: topSong,
      tracks: trackList,
      artists: shapeItems(results.artists?.items),
      playlists: [...shapeItems(results.playlists?.items), ...shapeItems(results.podcasts?.items)],
      albums: shapeItems(results.albumsV2?.items),
    }
  }

  // 分頁續問的起點：已由 startOffset 讀了 readCount 首、總數 totalCount，尚有更多時回傳
  // 下一頁起點（以字串形式，作下一次查詢的 more）。Spotify 自己的播放器捲近清單尾時
  // 才問下一頁；「已按讚的歌曲」與長播放清單有數千首，不能只停在頭 50 首。
  const nextOffset = (startOffset, readCount, totalCount, pageLimit) => {
    const nextStart = startOffset + readCount
    const hasMore = Number.isFinite(totalCount) ? nextStart < totalCount : readCount === pageLimit
    return readCount > 0 && hasMore ? String(nextStart) : undefined
  }

  const fetchCollection = async ({ uri: pageUri, more: moreToken }) => {
    const startOffset = Number(moreToken ?? 0) || 0
    if (pageUri === LIKED_URI) {
      const pageLimit = 50
      const likedData = await askPathfinder('fetchLibraryTracks', { offset: startOffset, limit: pageLimit })
      const tracksPage = likedData.me?.library?.tracks
      const songList = (tracksPage?.items ?? [])
        .map((entry) => shapeTrack({ uri: entry.track?._uri, ...unwrapData(entry.track) }))
        .filter(Boolean)
        .map((shaped) => ({ ...shaped, saved: true }))
      return {
        item: {
          uri: LIKED_URI,
          kind: 'liked',
          name: likedTitle ?? '',
          by: '',
          description: '',
          songs: Number(tracksPage?.totalCount ?? songList.length),
          image: null,
          color: '#5038a0',
        },
        description: '',
        owner: '',
        year: null,
        tracks: songList,
        more: nextOffset(startOffset, tracksPage?.items?.length ?? 0, Number(tracksPage?.totalCount), pageLimit),
      }
    }
    if (pageUri.startsWith('spotify:album:')) {
      const pageLimit = 50
      const albumData = (
        await askPathfinder('getAlbum', { uri: pageUri, locale: '', offset: startOffset, limit: pageLimit })
      ).albumUnion
      if (!albumData || albumData.__typename !== 'Album') fail('no album')
      const byLine = artistNames(albumData.artists).join(', ')
      const releaseYear = albumData.date?.isoString
        ? new Date(albumData.date.isoString).getUTCFullYear()
        : (albumData.date?.year ?? null)
      return {
        item: {
          ...shapeItem(albumData),
          ...(typeof albumData.saved === 'boolean' ? { saved: albumData.saved } : {}),
        },
        description: '',
        owner: byLine,
        year: releaseYear,
        tracks: (albumData.tracksV2?.items ?? []).map((entry) => shapeTrack(entry.track, albumData)).filter(Boolean),
        more: nextOffset(
          startOffset,
          albumData.tracksV2?.items?.length ?? 0,
          Number(albumData.tracksV2?.totalCount),
          pageLimit,
        ),
      }
    }
    if (pageUri.startsWith('spotify:playlist:')) {
      const pageLimit = 100
      const playlistData = (
        await askPathfinder('fetchPlaylist', {
          uri: pageUri,
          offset: startOffset,
          limit: pageLimit,
          enableWatchFeedEntrypoint: false,
        })
      ).playlistV2
      if (!playlistData || playlistData.__typename !== 'Playlist') fail('no playlist')
      const shownItem = shapeItem(playlistData)
      return {
        item: shownItem,
        description: shownItem.description,
        owner: shownItem.by,
        year: null,
        tracks: (playlistData.content?.items ?? [])
          .map((entry) => shapeTrack(unwrapData(entry.itemV2)))
          .filter(Boolean),
        more: nextOffset(
          startOffset,
          playlistData.content?.items?.length ?? 0,
          Number(playlistData.content?.totalCount),
          pageLimit,
        ),
      }
    }
    fail('not a page the app shows')
  }

  const fetchArtist = async ({ uri: artistUri }) => {
    const artistData = (
      await askPathfinder('queryArtistOverview', {
        uri: artistUri,
        locale: '',
        preReleaseV2: false,
      })
    ).artistUnion
    if (!artistData || artistData.__typename !== 'Artist') fail('no artist')
    return {
      item: {
        ...shapeItem({ ...artistData, __typename: 'Artist' }),
        ...(typeof artistData.saved === 'boolean' ? { saved: artistData.saved } : {}),
      },
      listeners: Number(artistData.stats?.monthlyListeners ?? 0),
      verified: Boolean(
        artistData.profile?.verified ?? artistData.onPlatformReputationTrait?.verification?.isVerified,
      ),
      popular: (artistData.discography?.topTracks?.items ?? [])
        .map((entry) => shapeTrack(entry.track))
        .filter(Boolean)
        .slice(0, 5),
      releases: (artistData.discography?.popularReleasesAlbums?.items ?? [])
        .map((releaseEntry) =>
          shapeItem({
            ...releaseEntry,
            __typename: 'Album',
            artists: releaseEntry.artists ?? { items: [{ profile: artistData.profile }] },
          }),
        )
        .filter(Boolean),
    }
  }

  const QUESTION_HANDLERS = {
    home: fetchHome,
    library: fetchLibrary,
    browse: fetchBrowse,
    search: fetchSearch,
    collection: fetchCollection,
    artist: fetchArtist,
    lyrics: fetchLyrics,
  }
  const answerQuestion = async (answerId, questionData) => {
    try {
      const handler = QUESTION_HANDLERS[questionData?.ask]
      if (!handler) fail('not a question')
      sendHost({ answer: answerId, [questionData.ask]: await handler(questionData) })
    } catch {
      sendHost({ answer: answerId, failed: true })
    }
  }

  // --- 播放控制 -----------------------------------------------------------------------------------
  const newCommandId = () =>
    [...crypto.getRandomValues(new Uint8Array(16))].map((byte) => byte.toString(16).padStart(2, '0')).join('')

  // 由本頁裝置發出的 Connect 請求：送往本頁（在本頁播放）或送往正在播放的裝置（遙控）。
  const sendConnect = async (method, requestPath, requestBody, toHere) => {
    if (!connectState.baseUrl || !connectState.ownDevice) fail('no device')
    await awaitSession()
    const targetDevice = toHere ? connectState.ownDevice : (connectState.activeDevice ?? connectState.ownDevice)
    const connectResponse = await rawFetch(
      `${connectState.baseUrl}/v1/${requestPath}/from/${connectState.ownDevice}/to/${targetDevice}`,
      {
        method,
        headers: {
          authorization: sessionState.captured.authorization,
          'client-token': sessionState.captured['client-token'],
          'content-type': 'application/json',
        },
        body: JSON.stringify(requestBody),
      },
    )
    if (!connectResponse.ok) fail(`${requestPath}: ${connectResponse.status}`)
  }
  const sendCommand = (commandName, extraFields = {}, toHere = false) =>
    sendConnect(
      'POST',
      'player/command',
      { command: { ...extraFields, endpoint: commandName, logging_params: { command_id: newCommandId() } } },
      toHere,
    )

  // 按頁面自己的按鈕，回報按鈕是否存在。
  const clickPageButton = (testId) => {
    const buttonElement = document.querySelector(`[data-testid="${testId}"]`)
    buttonElement?.click()
    return Boolean(buttonElement)
  }
  const commandOrButton = (commandPromise, testId) => commandPromise.catch(() => clickPageButton(testId))

  // 是否在本頁裝置播放（而非帳戶的其他裝置，例如手機）。
  const isPlayingHere = () =>
    !connectState.activeDevice || !connectState.ownDevice || connectState.activeDevice === connectState.ownDevice
  // 本頁播放器此刻是否真的在播：看播放元素本身（或正載入續播）。這是即時狀態，Connect
  // 的狀態經伺服器回來較遲，暫停前送出的舊狀態還可能說正在播放。系統媒體控制在這裏
  // 被 Spotify 留在無狀態，不可作準。
  const elementPlayingHere = () => {
    const mediaNode = currentNode()
    return Boolean(mediaNode && !mediaNode.paused && !mediaNode.ended)
  }
  // 在本頁暫停／繼續：暫停按頁面按鈕即時生效，不繞伺服器；按鈕不在才用 Connect。
  // 繼續播放則經 Connect 送往本頁（在本頁按播放鍵只會通知伺服器，實測 20 秒也未出聲）。
  // 若繼續指令尚在途中玩家又離開遊戲，元素仍是暫停狀態：最後一次暫停要求要守住
  // （pauseRequestedAt），待它落地。
  let pauseRequestedAt = null
  // 守暫停期間被靜音的元素與要還原的音量：靜音到它暫停為止，或駕駛室另有要求為止。
  let silenced = null
  const restoreSilenced = () => {
    if (silenced) silenced.node.volume = silenced.savedVolume
    silenced = null
  }
  const clearPauseGuard = () => {
    pauseRequestedAt = null
    restoreSilenced()
  }
  const toggleLocal = async (shouldPlay, commandName) => {
    if (shouldPlay) restoreSilenced()
    pauseRequestedAt = shouldPlay ? null : performance.now()
    if (elementPlayingHere() === shouldPlay) return
    if (!shouldPlay && clickPageButton('control-button-playpause')) {
      markStep('button')
      return
    }
    markStep('command')
    await sendCommand(commandName, {}, true)
  }
  // 暫停要求後元素才遲遲起播、期間又無繼續要求：立即再暫停，經 Connect 下令（起播一刻
  // 頁面按鈕仍顯示播放圖示，按下去反而會續播）。
  const guardPause = () => {
    if (pauseRequestedAt === null || performance.now() - pauseRequestedAt > 5000 || !isPlayingHere()) return
    markStep('kept paused')
    const mediaNode = currentNode()
    if (mediaNode && !silenced) {
      silenced = { node: mediaNode, savedVolume: mediaNode.volume }
      mediaNode.volume = 0
      mediaNode.addEventListener('pause', restoreSilenced, { once: true })
    }
    sendCommand('pause', {}, true).catch(() => {})
  }

  // 駕駛室的淡入淡出（離開／回到遊戲）在頁面內完成：直接調播放元素的音量，由 Spotify
  // 原音量（level 為 1）到靜音再回來，即時生效。經 Connect 調 Spotify 音量每步都要繞
  // 伺服器，又遲又跟不上每秒三十步的淡變；Spotify 自己的音量設定保持不動。
  let fadeState = null
  const applyFade = ({ level: levelValue }) => {
    restoreSilenced()
    const mediaNode = currentNode()
    if (!mediaNode) return
    const shareValue = clampShare(Number(levelValue) || 0, 1, 0)
    // 暫停後 Spotify 可能換另一元素續播（它會預備下一首）：舊元素音量先還原，
    // 新元素以其自身音量為淡變基準。
    if (fadeState?.node !== mediaNode) {
      if (fadeState) fadeState.node.volume = fadeState.baseVolume
      fadeState = shareValue < 1 ? { node: mediaNode, baseVolume: mediaNode.volume } : null
    }
    if (!fadeState) return
    mediaNode.volume = fadeState.baseVolume * shareValue
    if (shareValue >= 1) fadeState = null
  }

  // 播放計時（play／resume／next／previous）：由駕駛室下令起計，到歌曲時間在播放元素裏
  // 真的移動為止（下令時那個元素不算，除非它續播），連同各步驟回報主機；20 秒未出聲
  // 亦如實回報。新的計時會取代未完成的舊計時。
  const beginTiming = (actionName) => {
    clearInterval(timingLog.ticker)
    timingLog.startedAt = performance.now()
    timingLog.actionKind = actionName
    timingLog.entries = []
    const nodeBefore = currentNode()
    const timeBefore = nodeBefore && !nodeBefore.paused ? nodeBefore.currentTime : null
    let lastSample = null
    timingLog.ticker = setInterval(() => {
      const elapsedMs = Math.round(performance.now() - timingLog.startedAt)
      const mediaNode = currentNode()
      const isMoving = Boolean(
        mediaNode && !mediaNode.paused && lastSample?.[0] === mediaNode && mediaNode.currentTime > lastSample[1],
      )
      lastSample = mediaNode ? [mediaNode, mediaNode.currentTime] : null
      const isFresh =
        actionName === 'resume' ||
        mediaNode !== nodeBefore ||
        timeBefore === null ||
        Math.abs(mediaNode.currentTime - timeBefore) > 1
      if ((isMoving && isFresh) || elapsedMs > 20000) {
        clearInterval(timingLog.ticker)
        sendHost({
          timing: {
            action: actionName,
            sounding: isMoving && isFresh ? elapsedMs : null,
            steps: timingLog.entries.join(', '),
          },
        })
        timingLog.startedAt = null
      }
    }, 100)
  }

  // 在頁面本身播放（Connect 未就緒或拒絕時）：以頁面自己的方式前往目標頁（不重新載入），
  // 按它的播放鍵，或按清單裏該歌曲自己的播放鍵。
  const PAGE_SEGMENTS = { album: 'album', playlist: 'playlist', artist: 'artist', show: 'show', track: 'track' }
  const pagePathFor = (uriValue) => {
    if (uriValue === LIKED_URI || /:collection$/.test(uriValue)) return '/collection/tracks'
    const [, segment, entityId] = uriValue.split(':')
    return PAGE_SEGMENTS[segment] && entityId ? `/${PAGE_SEGMENTS[segment]}/${entityId}` : null
  }
  const waitForElement = (findElement, waitMs = 8000) =>
    new Promise((resolveWait) => {
      const startedAt = Date.now()
      const poll = () => {
        const foundNode = findElement()
        if (foundNode || Date.now() - startedAt > waitMs) resolveWait(foundNode ?? null)
        else setTimeout(poll, 150)
      }
      poll()
    })
  const playViaPage = async (contextUri, songUri) => {
    const pagePath = pagePathFor(songUri && !contextUri ? songUri : contextUri)
    if (!pagePath) fail('no page')
    if (location.pathname !== pagePath) {
      history.pushState(null, '', pagePath)
      dispatchEvent(new PopStateEvent('popstate', { state: null }))
    }
    const trackId = songUri?.split(':')[2]
    const rowLink = trackId
      ? await waitForElement(
          () => document.querySelector(`[data-testid="tracklist-row"] a[href*="/track/${trackId}"]`),
          5000,
        )
      : null
    const playButton = rowLink
      ? rowLink.closest('[data-testid="tracklist-row"]')?.querySelector('button')
      : await waitForElement(() => document.querySelector('[data-testid="action-bar-row"] [data-testid="play-button"]'))
    if (!playButton) fail('no play button')
    playButton.click()
  }

  // Connect 不在時，改推頁面自己的音量滑桿。
  const setSliderVolume = (shareValue) => {
    const slider = document.querySelector('[data-testid="volume-bar"] input[type="range"]')
    if (!slider) return
    const maxValue = Number(slider.max || 1)
    const minValue = Number(slider.min || 0)
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(
      slider,
      String(minValue + shareValue * (maxValue - minValue)),
    )
    slider.dispatchEvent(new Event('input', { bubbles: true }))
    slider.dispatchEvent(new Event('change', { bubbles: true }))
  }

  // 待送的音量（null 表示無）與是否已有請求在途。駕駛室淡變每 30 毫秒一步、每步一請求；
  // 若全部同時送出，可能亂序落地，音樂停在淡變中途甚至靜音（玩家回到遊戲時播放全停）。
  // 一次只送一個，待回覆後只送最新要求，Spotify 最終停在最後要求的音量。
  let pendingVolume = null
  let volumeInFlight = false
  const flushVolume = async () => {
    volumeInFlight = true
    try {
      while (pendingVolume !== null) {
        const shareValue = pendingVolume
        pendingVolume = null
        await sendConnect('PUT', 'connect/volume', { volume: Math.round(shareValue * 65535) }, false).catch(() =>
          setSliderVolume(shareValue),
        )
      }
    } finally {
      volumeInFlight = false
    }
  }

  const startPlayback = async ({ context: contextUri, track: songUri }) => {
    if (!contextUri) {
      if (isPlayingHere()) {
        if (elementPlayingHere()) return
        beginTiming('resume')
        await toggleLocal(true, 'resume')
        return
      }
      if (playbackState.current?.isPlaying) return
      await commandOrButton(sendCommand('resume'), 'control-button-playpause')
      return
    }
    clearPauseGuard()
    beginTiming('play')
    markStep('command')
    // 「已按讚的歌曲」要用原址播放，原址由媒體庫查詢得知。
    if (contextUri === LIKED_URI && !likedRealUri) await fetchLibrary().catch(() => {})
    const realUri = toRealUri(contextUri)
    await sendCommand(
      'play',
      {
        context: { uri: realUri, url: `context://${realUri}`, metadata: {} },
        play_origin: { feature_identifier: realUri.split(':')[1] ?? 'playlist' },
        options: {
          license: 'on-demand',
          skip_to: songUri ? { track_uri: songUri } : {},
          player_options_override: {},
        },
      },
      true,
    ).catch(() => playViaPage(realUri, songUri))
  }

  const CONTROL_HANDLERS = {
    play: startPlayback,
    pause: () => {
      if (isPlayingHere()) return toggleLocal(false, 'pause')
      return playbackState.current && !playbackState.current.isPlaying
        ? null
        : commandOrButton(sendCommand('pause'), 'control-button-playpause')
    },
    next: () => {
      clearPauseGuard()
      beginTiming('next')
      return commandOrButton(sendCommand('skip_next'), 'control-button-skip-forward')
    },
    previous: () => {
      clearPauseGuard()
      beginTiming('previous')
      return commandOrButton(sendCommand('skip_prev'), 'control-button-skip-back')
    },
    fade: applyFade,
    seek: ({ seconds: secondsValue }) =>
      sendCommand('seek_to', { value: Math.max(0, Math.round(secondsValue * 1000)) }),
    // Connect 音量上限 65535；一次一個請求，待回覆後只送最新要求（見 flushVolume）。
    volume: ({ percent: percentValue }) => {
      pendingVolume = clampShare(percentValue / 100, 1, 0)
      if (!volumeInFlight) return flushVolume()
    },
    shuffle: ({ on: shuffleOn }) =>
      commandOrButton(sendCommand('set_shuffling_context', { value: Boolean(shuffleOn) }), 'control-button-shuffle'),
    repeat: ({ mode: repeatMode }) =>
      sendCommand('set_options', {
        repeating_context: repeatMode !== 'off',
        repeating_track: repeatMode === 'one',
      }),
    save: async ({ uri: itemUri, on: saveOn }) => {
      await askPathfinder(saveOn ? 'addToLibrary' : 'removeFromLibrary', {
        libraryItemUris: [toRealUri(itemUri)],
      })
      const cachedSong = songCache.get(itemUri)
      if (cachedSong) songCache.set(itemUri, { ...cachedSong, saved: Boolean(saveOn) })
    },
  }

  // --- 正在播放甚麼 ---------------------------------------------------------------------------------
  const playbackState = { current: null }
  // 歌曲名稱與封面、播放上下文名稱：每項只問一次，本次工作階段內快取。
  const songCache = new Map()
  const contextCache = new Map()

  const onCluster = (clusterPayload) => {
    const clusterData = clusterPayload?.cluster ?? clusterPayload
    const playerState = clusterData?.player_state
    if (!playerState) return
    if (clusterData.active_device_id) connectState.activeDevice = clusterData.active_device_id
    // 在帳戶裝置清單裏認出本頁裝置（觀察者只給了識別碼開頭）。
    const deviceIds = Object.keys(clusterData.devices ?? {})
    if (!connectState.ownDevice && connectState.observerPrefix) {
      connectState.ownDevice =
        deviceIds.find((deviceId) => deviceId.length === 40 && deviceId.startsWith(connectState.observerPrefix)) ??
        null
    }
    // Connect 會省略音量 0（曾被讀成無音量：音量條消失、保留的音量永不還原，歌曲無聲續播）。
    markStep(`cluster:${playerState.is_playing && !playerState.is_paused ? 'playing' : 'paused'}`)
    const activeDeviceData = clusterData.devices?.[clusterData.active_device_id]
    const rawVolume =
      activeDeviceData && !activeDeviceData.capabilities?.disable_volume ? (activeDeviceData.volume ?? 0) : null
    const serverNowMs = Number(clusterData.server_timestamp_ms ?? 0)
    playbackState.current = {
      trackUri: playerState.track?.uri ?? null,
      contextUri: playerState.context_uri ?? null,
      contextName: playerState.context_metadata?.context_description ?? null,
      isPlaying: Boolean(playerState.is_playing) && !playerState.is_paused,
      positionMs: Number(playerState.position_as_of_timestamp ?? 0),
      // 位置時間換算到本機時鐘（伺服器時鐘可能與本機有差）。
      positionAtMs: Number(playerState.timestamp ?? 0) + (serverNowMs ? Date.now() - serverNowMs : 0),
      durationMs: Number(playerState.duration ?? 0),
      shuffleOn: Boolean(playerState.options?.shuffling_context),
      repeatMode: playerState.options?.repeating_track ? 'one' : playerState.options?.repeating_context ? 'all' : 'off',
      nextUris: (playerState.next_tracks ?? [])
        .map((nextEntry) => nextEntry.uri)
        .filter((nextUri) => nextUri?.startsWith('spotify:track:'))
        .slice(0, 10),
      // 播放裝置的音量，0 至 1（null 表示 Spotify 無法設定其音量）。
      volumeShare: typeof rawVolume === 'number' ? rawVolume / 65535 : null,
    }
    reportPlayback()
  }

  const fillSongDetails = async (songUris) => {
    const missingUris = songUris.filter((songUri) => !songCache.has(songUri))
    if (missingUris.length === 0) return
    // 正在播放的一首查完整資料（配色、是否已按讚）；之後的歌曲一次過查。
    const [firstUri, ...remainingUris] = missingUris
    if (firstUri === playbackState.current?.trackUri) {
      const trackResponse = (await askPathfinder('getTrack', { uri: firstUri }).catch(() => null))?.trackUnion
      const shaped = trackResponse
        ? shapeTrack({
            ...trackResponse,
            artists: trackResponse.artists ?? {
              items: [...(trackResponse.firstArtist?.items ?? []), ...(trackResponse.otherArtists?.items ?? [])],
            },
          })
        : null
      if (shaped) songCache.set(firstUri, shaped)
    } else remainingUris.unshift(firstUri)
    if (remainingUris.length) {
      const decorated = (await askPathfinder('decorateContextTracks', { uris: remainingUris }).catch(() => null))?.tracks ?? []
      for (const entryData of decorated) {
        const shaped = shapeTrack(entryData)
        if (shaped) songCache.set(shaped.uri, shaped)
      }
    }
  }

  const describeContext = async (contextUri, nameHint) => {
    if (!contextUri) return null
    const publicUri = toPublicUri(contextUri)
    const contextKind = publicUri === LIKED_URI ? 'liked' : (contextUri.split(':')[1] ?? 'playlist')
    if (!contextCache.has(publicUri)) {
      let resolvedName = nameHint ?? null
      if (!resolvedName && publicUri === LIKED_URI) resolvedName = likedTitle
      if (!resolvedName) {
        const nameLookups = {
          'playlist': async () =>
            (
              await askPathfinder('fetchPlaylistMetadata', {
                uri: contextUri,
                offset: 0,
                limit: 1,
                enableWatchFeedEntrypoint: false,
              }).catch(() => null)
            )?.playlistV2?.name,
          'album': async () =>
            (
              await askPathfinder('getAlbum', {
                uri: contextUri,
                locale: '',
                offset: 0,
                limit: 1,
              }).catch(() => null)
            )?.albumUnion?.name,
          'artist': async () =>
            (
              await askPathfinder('queryArtistOverview', {
                uri: contextUri,
                locale: '',
                preReleaseV2: false,
              }).catch(() => null)
            )?.artistUnion?.profile?.name,
        }
        const lookupName = nameLookups[contextKind]
        if (lookupName) resolvedName = await lookupName()
      }
      contextCache.set(publicUri, resolvedName ?? '')
    }
    return {
      uri: publicUri,
      name: contextCache.get(publicUri),
      kind: ['playlist', 'album', 'artist', 'show', 'liked'].includes(contextKind) ? contextKind : 'playlist',
    }
  }

  let reportChain = Promise.resolve()
  const reportPlayback = () => {
    reportChain = reportChain.then(async () => {
      const snapshot = playbackState.current
      if (!snapshot) return
      if (!snapshot.trackUri) {
        sendHost({ playback: null })
        return
      }
      await fillSongDetails([snapshot.trackUri, ...snapshot.nextUris]).catch(() => {})
      const positionSeconds =
        (snapshot.positionMs + (snapshot.isPlaying ? Math.max(0, Date.now() - snapshot.positionAtMs) : 0)) / 1000
      sendHost({
        playback: {
          track: songCache.get(snapshot.trackUri) ?? null,
          context: await describeContext(snapshot.contextUri, snapshot.contextName).catch(() => null),
          playing: snapshot.isPlaying,
          position: positionSeconds,
          duration: snapshot.durationMs / 1000,
          shuffle: snapshot.shuffleOn,
          repeat: snapshot.repeatMode,
          volume: snapshot.volumeShare,
          // 是否在本頁裝置播放（而非帳戶其他裝置）：只有本頁播放才隨遊戲暫停。
          here: isPlayingHere(),
          next: snapshot.nextUris.map((nextUri) => songCache.get(nextUri)).filter(Boolean),
        },
      })
    })
  }

  // --- 駕駛室指令與帳戶狀態 ---------------------------------------------------------------------------
  // 貨車喇叭（cab_sound.js，先載入）：Spotify 播放的元素由其程式建立，未必放進頁面。
  // 在它取得受保護音樂的金鑰時、被要求播放時、或頁面內元素起播時記下該元素；
  // 喇叭位置、頭部與鏡頭位置由主機告知。
  let lastTouchedNode = null
  const trackedNodes = new Set()
  const MEDIA_STEP_EVENTS = ['waitingforkey', 'loadedmetadata', 'canplay', 'playing', 'pause', 'waiting', 'stalled']
  const trackNode = (mediaNode) => {
    if (!(mediaNode instanceof HTMLMediaElement)) return
    lastTouchedNode = mediaNode
    if (trackedNodes.has(mediaNode)) return
    trackedNodes.add(mediaNode)
    for (const eventName of MEDIA_STEP_EVENTS) mediaNode.addEventListener(eventName, () => markStep(eventName))
    // 播放狀態一變即時回報：駕駛室淡入在等這個訊號。
    for (const eventName of ['play', 'pause', 'ended']) mediaNode.addEventListener(eventName, () => reportAccountState())
    mediaNode.addEventListener('playing', () => guardPause())
  }
  // 此刻播放的元素：Spotify 會在另一元素預備下一首（預先取得金鑰），暫停後任一元素都可能
  // 續播。靜音元素永不取：歌曲的 Canvas 循環影片在頁面內靜音播放，曾被誤取，喇叭播了
  // 它的寂靜。無元素在播時取最後觸及的一個。
  const currentNode = () =>
    [...trackedNodes].find((mediaNode) => !mediaNode.paused && !mediaNode.ended && !mediaNode.muted) ?? lastTouchedNode
  const nativeMediaPlay = HTMLMediaElement.prototype.play
  HTMLMediaElement.prototype.play = function (...args) {
    trackNode(this)
    markStep('mediaplay')
    return nativeMediaPlay.apply(this, args)
  }
  const nativeSetMediaKeys = HTMLMediaElement.prototype.setMediaKeys
  HTMLMediaElement.prototype.setMediaKeys = function (...args) {
    trackNode(this)
    return nativeSetMediaKeys.apply(this, args)
  }
  addEventListener('playing', (playingEvent) => trackNode(playingEvent.target), true)
  const cabAudio = window.yestplayCabSound?.(() => currentNode() ?? document.querySelector('audio, video'), sendHost)
  // 喇叭處理結果每種情況只回報一次，供主機日誌：元素已找到並經喇叭播放、Spotify 在播卻
  // 找不到元素、或 Spotify 在播而喇叭連續 4 秒聽不到聲音（連同元素數目與所取元素狀態）。
  let lastCabMessage = ''
  let quietSinceAt = null
  const reportCab = () => {
    const isPlaying = elementPlayingHere()
    const foundNode = currentNode() ?? document.querySelector('audio, video')
    const levelPair = cabAudio?.level()
    // 只要有任何聲音：Spotify 音量 10% 時約 0.0001，聲音失效時是零。
    const isHeard = Array.isArray(levelPair) && levelPair.slice(0, 2).some((earLevel) => earLevel > 0.00001)
    quietSinceAt = isPlaying && levelPair && !isHeard ? (quietSinceAt ?? Date.now()) : null
    const messageNow =
      quietSinceAt && Date.now() - quietSinceAt > 4000
        ? `silent while playing (${trackedNodes.size} elements, taken one ${foundNode?.paused ? 'paused' : 'playing'})`
        : levelPair
          ? `through the speakers (${foundNode?.tagName.toLowerCase() ?? 'media'})`
          : isPlaying && !foundNode
            ? 'no media element found'
            : ''
    if (messageNow && messageNow !== lastCabMessage) sendHost({ speakers: (lastCabMessage = messageNow) })
  }
  if (cabAudio) {
    setInterval(() => {
      cabAudio.tick()
      reportCab()
    }, 250)
  }
  // 經喇叭的左右耳音量（連同限幅器削減量），供實機測試讀取。
  window.yestplaySpeakerLevel = () => cabAudio?.level() ?? null
  const CAB_HANDLERS = {
    speakers: (messageData) => cabAudio?.speakers(messageData.speakers),
    head: (messageData) => cabAudio?.head(messageData),
    outside: (messageData) => cabAudio?.outside(messageData.on, messageData.distance),
    equalizer: (messageData) => cabAudio?.equalizer(messageData),
    spectrum: (messageData) => cabAudio?.spectrum(messageData.on),
  }

  window.chrome?.webview?.addEventListener('message', ({ data: messageData }) => {
    if (CAB_HANDLERS[messageData?.action]) CAB_HANDLERS[messageData.action](messageData)
    else if (messageData?.action === 'ask') answerQuestion(messageData.id, messageData.question)
    else CONTROL_HANDLERS[messageData?.action]?.(messageData)?.catch?.(() => {})
  })
  // 頁面重新載入：主機要再告知駕駛室狀態。
  addEventListener('DOMContentLoaded', () => sendHost({ ready: true }))

  // 頁面若顯示 Spotify 自己的登入／註冊入口，改走桌面登入流程。
  const SIGN_IN_SELECTOR = 'a[href*="accounts.spotify.com"], [data-testid="login-button"], [data-testid="signup-button"]'
  addEventListener(
    'click',
    (clickEvent) => {
      if (!clickEvent.isTrusted || !clickEvent.target?.closest?.(SIGN_IN_SELECTOR)) return
      clickEvent.preventDefault()
      clickEvent.stopPropagation()
      sendHost({ signIn: true })
    },
    true,
  )

  // 是否已登入（頁面有帳戶按鈕，或有登入按鈕）與是否在本頁播放。兩者皆無表示頁面仍在
  // 載入，未知之前不回報。
  const readAccountState = () => {
    const signedInFlag = document.querySelector('[data-testid="user-widget-link"]')
      ? true
      : document.querySelector('[data-testid="login-button"]')
        ? false
        : null
    return signedInFlag === null
      ? null
      : {
          signedIn: signedInFlag,
          playing: elementPlayingHere(),
        }
  }
  let lastToldState = ''
  const reportAccountState = () => {
    const currentState = readAccountState()
    if (!currentState) return
    const serialised = JSON.stringify(currentState)
    if (serialised === lastToldState) return
    lastToldState = serialised
    sendHost(JSON.parse(serialised))
  }
  setInterval(reportAccountState, 500)
  // 供實機測試讀取：播放元素、其音量與時間。
  window.yestplayPlaying = () => {
    const mediaNode = currentNode()
    return mediaNode
      ? { paused: mediaNode.paused, volume: mediaNode.volume, time: mediaNode.currentTime, here: isPlayingHere() }
      : null
  }
})()
