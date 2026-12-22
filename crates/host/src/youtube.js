// 在主機的隱藏 YouTube WebView 裏、趕在 youtube.com 自家 script 之前執行（注入時機由
// youtube.rs 決定，這裏不改開啟邏輯）。職責分四塊：
// 一、令播放請求不帶廣告、亦不被串流伺服器以「等廣告播完」的名義拖住；
// 二、把頁面收窄到只剩影片畫面；
// 三、執行主機指令（載入、播放、音量、字幕、畫質……），並代替駕駛室頁面向 YouTube
//     查詢搜尋、建議、相關影片等資料；
// 四、定期向主機回報播放狀態，未能開播時附上診斷資料方便查日誌。
(() => {
  if (location.hostname !== 'www.youtube.com') return

  // ---- 共用小工具與原生函數存底 ----
  // 下面的攔截會覆寫 JSON.stringify / JSON.parse / window.fetch，先把原版存好：
  // 自家查詢與回報一律用原版，避免被自己的攔截加工。
  const nativeStringify = JSON.stringify
  const nativeParse = JSON.parse
  const nativeFetch = window.fetch
  const sendToHost = (message) => window.chrome?.webview?.postMessage(message)
  // 重新載入同一條片並稍後播放：被拖住、警告頁、不可播放等幾條重試路徑共用。
  const reloadAndPlay = (playerElement, videoId, startSeconds) => {
    playerElement.loadVideoById({ videoId, startSeconds })
    setTimeout(() => playerElement.playVideo(), 300)
  }

  // ---- 一、播放請求改寫：不要廣告，也不要等廣告 ----
  // YouTube 若本來要播廣告，會先令串流伺服器只回「等 N 毫秒」，影片被拖住接近廣告長度。
  // 播放器索取影片資料的請求可以改寫成 YouTube 視為無廣告、無需等待的形狀（寫法源自
  // uBlock Origin 過濾規則作者的發現）；若仍被拖住，就換下一種寫法重新索取。
  // 請求送出前會壓縮，只能在它被序列化的一刻改，而且要趕在 YouTube 的鎖定 script
  // 凍結 JSON 之前——所以這段必須最先裝上。
  const REWRITE_WAYS = [
    (requestBody, playbackContent) => {
      requestBody.params = '8AUB'
      playbackContent.lactMilliseconds = String(Date.now())
    },
    (requestBody) => {
      requestBody.params = 'YAHI'
    },
    (requestBody, playbackContent) => {
      requestBody.playbackContext.adPlaybackContext = { adType: 'AD_TYPE_INSTREAM' }
      playbackContent.lactMilliseconds = String(Date.now())
    },
  ]
  // 改寫狀態：下一次用第幾種寫法（用完所有寫法後回復 YouTube 原寫法）、上一次請求
  // 有否被改寫、最近被改寫的是哪條片、以及哪條片要原樣索取一次（見回報段的處理）。
  // 注意 YouTube 自家由首頁跳去影片的請求不帶 attestation，照 uBlock 的做法不改寫，
  // 之後再以改寫形狀重新索取。
  const adRequest = { wayIndex: 0, lastWasRewritten: false, rewrittenFor: '', plainFor: '' }
  // 播放進度記憶：已重試過的「影片:寫法」組合、已真正播出的影片、被拖住的次數（供日誌）。
  const playbackMemory = { retriedKey: '', playedVideo: '', holdCount: 0 }

  const preparePlayerRequest = (body) => {
    const playbackContent = body?.playbackContext?.contentPlaybackContext
    if (typeof body?.videoId !== 'string' || !body.context?.client || !playbackContent) return
    // 順手越過「內容可能令人不安，是否繼續」的警告：隱藏頁裏沒有人按確認，
    // 它曾擋住歌曲影片（CONTENT_CHECK_REQUIRED，2026-10-27）。
    body.contentCheckOk = true
    body.racyCheckOk = true
    adRequest.lastWasRewritten =
      !!body.attestationRequest && adRequest.wayIndex < REWRITE_WAYS.length && body.videoId !== adRequest.plainFor
    if (!adRequest.lastWasRewritten) return
    adRequest.rewrittenFor = body.videoId
    REWRITE_WAYS[adRequest.wayIndex](body, playbackContent)
    playbackContent.referer = (playbackContent.referer || location.href).replace(/(#reloadxhr)?$/, '#reloadxhr')
  }
  JSON.stringify = function (value, ...rest) {
    try {
      preparePlayerRequest(value)
    } catch {}
    return nativeStringify.call(this, value, ...rest)
  }

  // 判斷串流伺服器的回應是否「只有等待」：UMP 格式裏有 part 35（request policy，
  // 其 field 4 是 backoff 毫秒）而沒有 part 21（媒體資料）。這種回應只有百來字節，
  // 只讀開頭一段就夠。
  const readUmpLength = (bytes, offset) => {
    const head = bytes[offset]
    if (head < 128) return [head, offset + 1]
    if (head < 192) return [(head & 0x3f) + 64 * bytes[offset + 1], offset + 2]
    if (head < 224) return [(head & 0x1f) + 32 * (bytes[offset + 1] + 256 * bytes[offset + 2]), offset + 3]
    if (head < 240)
      return [(head & 0x0f) + 16 * (bytes[offset + 1] + 256 * (bytes[offset + 2] + 256 * bytes[offset + 3])), offset + 4]
    return [bytes[offset + 1] + 256 * (bytes[offset + 2] + 256 * (bytes[offset + 3] + 256 * bytes[offset + 4])), offset + 5]
  }
  const readBackoffMillis = (policyBytes) => {
    let cursor = 0
    const readVarint = () => {
      let value = 0
      let scale = 1
      let byte
      do {
        byte = policyBytes[cursor++]
        value += (byte & 0x7f) * scale
        scale *= 128
      } while (byte & 0x80 && cursor < policyBytes.length)
      return value
    }
    while (cursor < policyBytes.length) {
      const key = readVarint()
      const field = Math.floor(key / 8)
      const wireType = key & 7
      if (wireType === 0) {
        const value = readVarint()
        if (field === 4) return value
      } else if (wireType === 2) cursor += readVarint()
      else if (wireType === 1) cursor += 8
      else if (wireType === 5) cursor += 4
      else return 0
    }
    return 0
  }
  const isWaitOnlyResponse = (bytes) => {
    let waitMillis = 0
    let cursor = 0
    while (cursor < bytes.length) {
      let partType, partSize
      ;[partType, cursor] = readUmpLength(bytes, cursor)
      ;[partSize, cursor] = readUmpLength(bytes, cursor)
      if (partType === 21) return false
      if (partType === 35) waitMillis = readBackoffMillis(bytes.subarray(cursor, cursor + partSize))
      cursor += partSize
    }
    return waitMillis > 0
  }
  // 只旁觀 /videoplayback 的回應開頭，不影響播放器拿到的原回應（讀的是 clone）。
  window.fetch = function (input, init) {
    const pending = nativeFetch.call(this, input, init)
    const requestUrl = typeof input === 'string' ? input : (input?.url ?? '')
    if (requestUrl.includes('/videoplayback')) {
      pending
        .then(async (response) => {
          const reader = response.clone().body?.getReader()
          if (!reader) return
          const { value } = await reader.read()
          const { done } = value && value.length <= 512 ? await reader.read() : { done: false }
          reader.cancel().catch(() => {})
          if (done && value && isWaitOnlyResponse(value)) retryAfterHold()
        })
        .catch(() => {})
    }
    return pending
  }
  // 影片被拖住時重新索取：上次已用改寫形狀索取的話，換下一種寫法；每種寫法對同一條片
  // 只試一次。成功播出的寫法會保留給之後的影片。播放途中出現的「等待」只是伺服器說
  // 緩衝已足夠，不是拖住，所以已播出的影片不處理。
  const retryAfterHold = () => {
    const playerElement = currentPlayer()
    const videoId = playerElement?.getVideoData?.()?.video_id
    if (!videoId || videoId === playbackMemory.playedVideo) return
    playbackMemory.holdCount++
    if (adRequest.lastWasRewritten) adRequest.wayIndex++
    const attemptKey = `${videoId}:${adRequest.wayIndex}`
    if (adRequest.wayIndex >= REWRITE_WAYS.length || playbackMemory.retriedKey === attemptKey) return
    playbackMemory.retriedKey = attemptKey
    reloadAndPlay(playerElement, videoId, playerElement.getCurrentTime?.() ?? 0)
  }

  // 就算仍有廣告欄位混進播放器資料，不論來源一律摘走（同樣是 uBlock 的做法）：
  // 攔截 JSON.parse、Response.json，以及頁面內嵌的 ytInitialPlayerResponse 賦值。
  const AD_FIELD_NAMES = ['adPlacements', 'adSlots', 'playerAds', 'adBreakHeartbeatParams']
  const removeAdFields = (data) => {
    if (data && typeof data === 'object') {
      for (const fieldName of AD_FIELD_NAMES) delete data[fieldName]
      if (data.playerResponse) removeAdFields(data.playerResponse)
    }
    return data
  }
  JSON.parse = function (...args) {
    return removeAdFields(nativeParse.apply(this, args))
  }
  const nativeResponseJson = Response.prototype.json
  Response.prototype.json = async function () {
    return removeAdFields(await nativeResponseJson.call(this))
  }
  let initialPlayerResponse
  Object.defineProperty(window, 'ytInitialPlayerResponse', {
    configurable: true,
    get: () => initialPlayerResponse,
    set: (value) => (initialPlayerResponse = removeAdFields(value)),
  })

  // ---- 二、只剩影片畫面 ----
  // 其餘介面全部隱形，播放器鋪滿整個頁面（主機按影片要顯示的位置決定頁面大小），
  // 畫面以 letterbox 方式完整呈現；westplay-crop 時改為裁切填滿（例如中控的
  // Now Playing 方格）。CSS 內容是與頁面的契約，逐字保留。
  const onlyVideoStyle = document.createElement('style')
  onlyVideoStyle.textContent = `
    html, body { background: #000 !important; overflow: hidden !important; }
    body * { visibility: hidden !important; }
    #movie_player, #movie_player .html5-video-container, #movie_player video { visibility: visible !important; }
    /* And its captions, when they're on: YouTube's own, over the picture. */
    #movie_player .ytp-caption-window-container, #movie_player .ytp-caption-window-container * {
      visibility: visible !important; }
    #movie_player { position: fixed !important; inset: 0 !important; width: 100vw !important; height: 100vh !important;
      z-index: 2147483647 !important; background: #000 !important; }
    /* Every video in the player, as every one shows: one YouTube sizes itself (its own box's, from the page's top
       left) would play small in the corner (players, 2026-10-27: the next video, after the first full). */
    #movie_player .html5-video-container, #movie_player video { position: absolute !important;
      inset: 0 !important; width: 100vw !important; height: 100vh !important; left: 0 !important; top: 0 !important;
      object-fit: contain !important; }
    /* Filling a box of another shape (the Dashboard's Now Playing): cropped, no bars. */
    html.westplay-crop #movie_player video { object-fit: cover !important; }
  `
  const insertOnlyVideoStyle = () => {
    const parent = document.head || document.documentElement
    if (parent) parent.appendChild(onlyVideoStyle)
    else requestAnimationFrame(insertOnlyVideoStyle)
  }
  insertOnlyVideoStyle()

  // ---- 播放器與頁面導航 ----
  // 主機指令落在 YouTube 自家播放器上；播放器未就緒的指令先排隊（見指令段）。
  // 頁面由 YouTube 首頁開起、起初沒有影片：第一條片用 YouTube 自家的導航跳過去
  // （如同點擊該片），之後的片直接在已存在的播放器上載入。兩種路徑都是播放器
  // 自己索取影片，請求自然帶上上面的「無廣告」改寫。
  const currentPlayer = () => {
    const element = document.getElementById('movie_player')
    return element?.loadVideoById && location.pathname === '/watch' ? element : null
  }
  // YouTube app 要等第一頁載入完成才可導航，太早跳會被首頁載入完成時撤銷。
  let firstNavigationDone = false
  document.addEventListener('yt-navigate-finish', () => (firstNavigationDone = true))
  const appElement = () => (firstNavigationDone ? document.querySelector('ytd-app') : null)
  const navigateToVideo = (videoId, startSeconds) => {
    const url = `/watch?v=${videoId}${startSeconds ? `&t=${Math.floor(startSeconds)}s` : ''}`
    appElement().dispatchEvent(
      new CustomEvent('yt-navigate', {
        bubbles: true,
        composed: true,
        detail: {
          endpoint: {
            commandMetadata: { webCommandMetadata: { url, webPageType: 'WEB_PAGE_TYPE_WATCH', rootVe: 3832 } },
            watchEndpoint: startSeconds ? { videoId, startTimeSeconds: Math.floor(startSeconds) } : { videoId },
          },
        },
      }),
    )
  }

  // ---- 三、代替駕駛室頁面向 YouTube 查詢資料 ----
  // 搜尋、搜尋建議、相關影片、首頁／訂閱、頻道、訂閱動作、播放清單：以 YouTube 自家
  // 網站的方式、由它自己的頁面發出（帶它自己的身分，以及播放器已登入時的登入狀態），
  // 語言跟駕駛室設定。回應裁剪成頁面要顯示的少數字欄位，以 {answer: id, ...} 回主機；
  // YouTube 沒有回應時回 failed。
  const preferences = {
    uiLanguage: null,
    captionLang: null,
    pickedCaption: { video: null, track: null },
    qualityChoice: 'auto',
    playbackRate: 1,
  }
  const DATA_ACTIONS = new Set(['search', 'suggest', 'related', 'feed', 'channel', 'subscribe', 'playlist'])
  const innertubeContext = () => window.ytcfg?.get?.('INNERTUBE_CONTEXT') ?? null
  const isSignedIn = () => !!window.ytcfg?.get?.('LOGGED_IN')
  // 已登入時，YouTube 自家網站以 session cookie 的雜湊（SAPISIDHASH）簽署請求，
  // 這裏照做。cookie 本身不離開此頁，只以雜湊形式送回 YouTube，與它自家網站相同。
  const authHeaders = async () => {
    if (!isSignedIn()) return {}
    const cookie = document.cookie.split('; ').find((entry) => entry.startsWith('SAPISID=') || entry.startsWith('__Secure-3PAPISID='))
    if (!cookie) return {}
    const nowSeconds = Math.floor(Date.now() / 1000)
    const origin = 'https://www.youtube.com'
    const digest = await crypto.subtle.digest('SHA-1', new TextEncoder().encode(`${nowSeconds} ${cookie.split('=')[1]} ${origin}`))
    const hash = [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, '0')).join('')
    return { Authorization: `SAPISIDHASH ${nowSeconds}_${hash}`, 'X-Goog-AuthUser': '0', 'X-Origin': origin }
  }
  const callInnertube = async (endpoint, body) => {
    const context = structuredClone(innertubeContext())
    if (preferences.uiLanguage) context.client.hl = preferences.uiLanguage
    const response = await nativeFetch(`/youtubei/v1/${endpoint}?prettyPrint=false`, {
      method: 'POST',
      credentials: 'same-origin',
      headers: {
        'Content-Type': 'application/json',
        'X-Youtube-Client-Name': '1',
        'X-Youtube-Client-Version': context.client.clientVersion,
        ...(await authHeaders()),
      },
      body: nativeStringify({ context, ...body }),
    })
    if (!response.ok) throw new Error(`${endpoint}: ${response.status}`)
    return response.json()
  }

  // ---- YouTube 回應的裁剪工具 ----
  // YouTube 的文字有三種形狀：simpleText、runs 陣列、view model 的 content。
  const textOf = (textNode) => textNode?.simpleText ?? textNode?.runs?.map((segment) => segment.text).join('') ?? textNode?.content ?? ''
  // 一組圖片裏挑最寬但不超過上限的一張；全部超寬時取第一張有網址的。
  const pickImageUrl = (sources, maxWidth = 720) => {
    const fitting = (sources ?? []).filter((source) => source.url && (source.width ?? 0) <= maxWidth)
    const chosen = fitting.length
      ? fitting.reduce((best, source) => ((source.width ?? 0) > (best.width ?? 0) ? source : best))
      : (sources ?? []).find((source) => source.url)
    const url = chosen?.url ?? null
    return url?.startsWith('//') ? `https:${url}` : url
  }
  // 內容標頭／lockup 共用的 metadata 列。
  const contentRowsOf = (owner) => owner?.metadata?.contentMetadataViewModel?.metadataRows ?? []
  // 某段 YouTube 資料裏出現的第一個頻道 id（lockup 把頻道 id 藏在頭像的點擊目標裏）。
  const firstChannelIdIn = (thing) => nativeStringify(thing ?? {}).match(/"browseId":"(UC[\w-]{22})"/)?.[1] ?? null
  // 續載 token：清單裏 continuation 項帶的那個。
  const continuationTokenOf = (items) =>
    items.map((item) => item.continuationItemRenderer?.continuationEndpoint?.continuationCommand?.token).find(Boolean) ?? null
  // 續載回應裏追加的項目。
  const appendedItemsOf = (actions) =>
    (actions ?? []).flatMap((action) => action.appendContinuationItemsAction?.continuationItems ?? [])
  // 瀏覽頁分頁裏的 rich grid 內容（首頁、頻道影片頁共用）。
  const richGridContentsOf = (data) =>
    (data.contents?.twoColumnBrowseResultsRenderer?.tabs ?? [])
      .map((tab) => tab.tabRenderer?.content?.richGridRenderer?.contents)
      .find(Boolean) ?? []
  // rich grid 拆成影片項目與續載 token。
  const splitRichGrid = (grid) => ({
    items: grid.map((item) => item.richItemRenderer?.content).filter(Boolean),
    more: continuationTokenOf(grid),
  })

  // 搜尋結果的一條影片。
  const mapVideoRenderer = (renderer) => {
    const duration = textOf(renderer.lengthText)
    const live =
      !duration &&
      ((renderer.badges ?? []).some((badge) => badge.metadataBadgeRenderer?.style === 'BADGE_STYLE_TYPE_LIVE_NOW') ||
        (renderer.thumbnailOverlays ?? []).some((overlay) => overlay.thumbnailOverlayTimeStatusRenderer?.style === 'LIVE'))
    const channelNameNode = renderer.ownerText ?? renderer.longBylineText ?? renderer.shortBylineText
    return {
      video: renderer.videoId,
      title: textOf(renderer.title),
      channel: textOf(channelNameNode),
      avatar: pickImageUrl(
        renderer.avatar?.decoratedAvatarViewModel?.avatar?.avatarViewModel?.image?.sources ??
          renderer.channelThumbnailSupportedRenderers?.channelThumbnailWithLinkRenderer?.thumbnail?.thumbnails,
        88,
      ),
      thumbnail: pickImageUrl(renderer.thumbnail?.thumbnails),
      duration,
      views: textOf(renderer.shortViewCountText) || textOf(renderer.viewCountText),
      age: textOf(renderer.publishedTimeText),
      live,
      channelId: channelNameNode?.runs?.[0]?.navigationEndpoint?.browseEndpoint?.browseId ?? null,
    }
  }
  // 已登入播放器有否訂閱某頻道（null：未登入或 YouTube 沒有明說）。搜尋結果的頻道
  // 把狀態寫在按鈕上；頻道頁則藏在 entity store（frameworkUpdates）裏，由標頭按鈕
  // 以 key 指名的訂閱狀態，或舊式按鈕上的欄位。
  const subscriptionFromButton = (button) => {
    if (!isSignedIn()) return null
    return typeof button?.subscribed === 'boolean' ? button.subscribed : null
  }
  const subscriptionFromPage = (data, header) => {
    if (!isSignedIn()) return null
    const headerText = nativeStringify(header ?? {})
    const matchedStates = (data?.frameworkUpdates?.entityBatchUpdate?.mutations ?? [])
      .map((mutation) => ({ key: mutation.entityKey, subState: mutation.payload?.subscriptionStateEntity }))
      .filter(
        ({ key, subState }) =>
          subState && typeof subState.subscribed === 'boolean' && (headerText.includes(key) || headerText.includes(subState.key)),
      )
    if (matchedStates.length) return matchedStates[0].subState.subscribed
    const olderButton = headerText.match(/"subscribeButtonRenderer":\{[^{}]*"subscribed":(true|false)/)
    return olderButton ? olderButton[1] === 'true' : null
  }
  // 搜尋結果列出的頻道（YouTube 會互換兩個文字欄位：有 handle 時，訂閱數放在
  // 原本放影片數的位置）。
  const mapChannelRenderer = (renderer) => {
    const handleOrCount = textOf(renderer.subscriberCountText)
    const handle = handleOrCount.startsWith('@') ? handleOrCount : ''
    return {
      channel: renderer.channelId,
      name: textOf(renderer.title),
      avatar: pickImageUrl(renderer.thumbnail?.thumbnails, 176),
      banner: null,
      handle,
      subscribers: handle ? textOf(renderer.videoCountText) : handleOrCount,
      videos: '',
      subscribed: subscriptionFromButton(renderer.subscriptionButton),
    }
  }
  // 頻道頁標頭的頻道資料（搜尋的頻道卡片用同一種標頭）。
  const mapChannelHeader = (header, channelId) => {
    const parts = contentRowsOf(header)
      .flatMap((row) => row.metadataParts ?? [])
      .map((part) => textOf(part.text))
    const handle = parts.find((part) => part.startsWith('@')) ?? ''
    const counts = parts.filter((part) => !part.startsWith('@'))
    return {
      channel: channelId,
      name: textOf(header?.title?.dynamicTextViewModel?.text),
      avatar: pickImageUrl(header?.image?.decoratedAvatarViewModel?.avatar?.avatarViewModel?.image?.sources, 176),
      banner: pickImageUrl(header?.banner?.imageBannerViewModel?.image?.sources, 1280),
      handle,
      subscribers: counts[0] ?? '',
      videos: counts[1] ?? '',
      subscribed: null,
    }
  }
  const collectChannels = (items) =>
    items
      .map((item) => {
        if (item.channelRenderer) return mapChannelRenderer(item.channelRenderer)
        const card = item.officialCardViewModel
        if (card?.header?.pageHeaderViewModel) return mapChannelHeader(card.header.pageHeaderViewModel, firstChannelIdIn(card))
        return null
      })
      .filter((channel) => channel?.channel && channel.name)
  // 相關影片／格狀清單裏的一條影片（YouTube 較新的 lockup 形狀）。
  const mapVideoLockup = (lockup) => {
    if (lockup.contentType !== 'LOCKUP_CONTENT_TYPE_VIDEO') return null
    const meta = lockup.metadata?.lockupMetadataViewModel
    const rows = contentRowsOf(meta)
    const badges = (lockup.contentImage?.thumbnailViewModel?.overlays ?? []).flatMap(
      (overlay) => overlay.thumbnailBottomOverlayViewModel?.badges ?? overlay.thumbnailOverlayBadgeViewModel?.thumbnailBadges ?? [],
    )
    const badge = badges.map((entry) => entry.thumbnailBadgeViewModel).find(Boolean)
    const live = badge?.badgeStyle === 'THUMBNAIL_OVERLAY_BADGE_STYLE_LIVE'
    const statParts = rows[1]?.metadataParts ?? []
    return {
      video: lockup.contentId,
      title: textOf(meta?.title),
      channel: textOf(rows[0]?.metadataParts?.[0]?.text),
      avatar: pickImageUrl(meta?.image?.decoratedAvatarViewModel?.avatar?.avatarViewModel?.image?.sources, 88),
      thumbnail: pickImageUrl(lockup.contentImage?.thumbnailViewModel?.image?.sources),
      duration: live ? '' : (badge?.text ?? ''),
      views: textOf(statParts[0]?.text),
      age: textOf(statParts[1]?.text),
      live,
      channelId: firstChannelIdIn(lockup),
    }
  }
  const collectVideos = (items) =>
    items
      .map((item) => {
        const listed = item.videoRenderer ?? item.playlistVideoRenderer
        return listed ? mapVideoRenderer(listed) : item.lockupViewModel ? mapVideoLockup(item.lockupViewModel) : null
      })
      .filter((video) => video?.video && video.title)
  // 搜尋結果列出的播放清單：封面（第一條片的縮圖）、標題、頻道與 YouTube 的計數
  // 文字。YouTube 的 mix（RD 開頭、邊播邊生成的無限清單）不列出。
  const mapPlaylistLockup = (lockup) => {
    if (lockup.contentType !== 'LOCKUP_CONTENT_TYPE_PLAYLIST' || !lockup.contentId || lockup.contentId.startsWith('RD')) return null
    const meta = lockup.metadata?.lockupMetadataViewModel
    const rows = contentRowsOf(meta)
    const cover = lockup.contentImage?.collectionThumbnailViewModel?.primaryThumbnail?.thumbnailViewModel
    const badges = (cover?.overlays ?? []).flatMap((overlay) => overlay.thumbnailOverlayBadgeViewModel?.thumbnailBadges ?? [])
    return {
      playlist: lockup.contentId,
      title: textOf(meta?.title),
      channel: textOf(rows[0]?.metadataParts?.[0]?.text),
      channelId: firstChannelIdIn(rows[0]),
      thumbnail: pickImageUrl(cover?.image?.sources),
      count: badges.map((entry) => entry.thumbnailBadgeViewModel?.text).find(Boolean) ?? '',
      views: '',
    }
  }
  // 搜尋的影片與播放清單分開收集；清單記下它在影片序列中的位置（after：前面有幾條片）。
  const collectSearchResults = (items) => {
    const videos = []
    const playlists = []
    for (const item of items) {
      const [video] = collectVideos([item])
      const playlist = !video && item.lockupViewModel ? mapPlaylistLockup(item.lockupViewModel) : null
      if (video) videos.push(video)
      else if (playlist?.title) playlists.push({ ...playlist, after: videos.length })
    }
    return { videos, playlists }
  }
  // 播放清單頁標頭：擁有者與 YouTube 的計數文字（影片數、觀看數）。
  const mapPlaylistHeader = (header, playlistId) => {
    const rows = contentRowsOf(header)
    const owner = rows[0]?.metadataParts?.[0]
    const counts = rows
      .slice(1)
      .flatMap((row) => row.metadataParts ?? [])
      .map((part) => textOf(part.text))
      .filter((part) => /\d/.test(part))
    return {
      playlist: playlistId,
      title: textOf(header?.title?.dynamicTextViewModel?.text),
      channel: textOf(owner?.avatarStack?.avatarStackViewModel?.text ?? owner?.text),
      channelId: firstChannelIdIn(owner),
      thumbnail: pickImageUrl(header?.heroImage?.contentPreviewImageViewModel?.image?.sources),
      count: counts[0] ?? '',
      views: counts[1] ?? '',
    }
  }
  // 播放清單頁的影片項目（埋在分頁與區塊裏，逐層攤平）。
  const playlistPageItems = (data) =>
    (data.contents?.twoColumnBrowseResultsRenderer?.tabs ?? [])
      .flatMap((tab) => tab.tabRenderer?.content?.sectionListRenderer?.contents ?? [])
      .flatMap((section) => section.itemSectionRenderer?.contents ?? [section])
      .flatMap((item) => item.playlistVideoListRenderer?.contents ?? [item])
  // 清單自身的續載 token（舊式項目或新式 view model 都認；頁面層級的 token 排在後面）。
  const listContinuationToken = (list) =>
    list
      .map((item) => item.continuationItemRenderer ?? item.continuationItemViewModel)
      .map((more) => more && nativeStringify(more).match(/"continuationCommand":\{"token":"([^"]+)"/)?.[1])
      .find(Boolean) ?? null

  const answerDataRequest = async (instruction) => {
    const reply = (fields) => sendToHost({ answer: instruction.id, ...fields })
    try {
      switch (instruction.action) {
        case 'search': {
          // YouTube 自家的篩選參數：只看頻道、只看播放清單。
          const filterParams = { channels: 'EgIQAg%3D%3D', playlists: 'EgIQAw%3D%3D' }[instruction.filter]
          const data = instruction.more
            ? await callInnertube('search', { continuation: instruction.more })
            : await callInnertube(
                'search',
                filterParams ? { query: instruction.query, params: filterParams } : { query: instruction.query },
              )
          const sections = instruction.more
            ? appendedItemsOf(data.onResponseReceivedCommands)
            : (data.contents?.twoColumnSearchResultsRenderer?.primaryContents?.sectionListRenderer?.contents ?? [])
          const items = sections.flatMap((section) => section.itemSectionRenderer?.contents ?? [])
          reply({ ...collectSearchResults(items), channels: collectChannels(items), more: continuationTokenOf(sections) })
          break
        }
        case 'playlist': {
          // 播放清單頁：清單本身與它的影片（一次一百條），或續載下一批。
          if (instruction.more) {
            const list = appendedItemsOf(await callInnertube('browse', { continuation: instruction.more }))
            reply({ videos: collectVideos(list), more: listContinuationToken(list) })
            break
          }
          const data = await callInnertube('browse', { browseId: `VL${instruction.playlist}` })
          const header = data.header?.pageHeaderRenderer?.content?.pageHeaderViewModel
          const list = playlistPageItems(data)
          const playlist = header ? mapPlaylistHeader(header, instruction.playlist) : null
          reply({ playlist, videos: collectVideos(list), more: listContinuationToken(list) })
          break
        }
        case 'channel': {
          // 頻道頁：標頭與影片分頁的影片，或續載下一批。
          if (instruction.more) {
            const { items, more } = splitRichGrid(appendedItemsOf(await callInnertube('browse', { continuation: instruction.more })))
            reply({ videos: collectVideos(items), more })
            break
          }
          const data = await callInnertube('browse', { browseId: instruction.channel, params: 'EgZ2aWRlb3PyBgQKAjoA' })
          const header = data.header?.pageHeaderRenderer?.content?.pageHeaderViewModel
          const { items, more } = splitRichGrid(richGridContentsOf(data))
          const channel = header
            ? { ...mapChannelHeader(header, instruction.channel), subscribed: subscriptionFromPage(data, data.header) }
            : null
          reply({ channel, videos: collectVideos(items), more })
          break
        }
        case 'subscribe': {
          // 以已登入播放器的身分訂閱／取消訂閱頻道，如同按 YouTube 自家的按鈕。
          await callInnertube(instruction.on ? 'subscription/subscribe' : 'subscription/unsubscribe', {
            channelIds: [instruction.channel],
          })
          reply({})
          break
        }
        case 'feed': {
          // 已登入播放器的首頁或訂閱頁：影片格（Shorts 之類的架子不列），附續載 token。
          const data = instruction.more
            ? await callInnertube('browse', { continuation: instruction.more })
            : await callInnertube('browse', { browseId: instruction.which === 'subscriptions' ? 'FEsubscriptions' : 'FEwhat_to_watch' })
          const grid = instruction.more ? appendedItemsOf(data.onResponseReceivedActions) : richGridContentsOf(data)
          const { items, more } = splitRichGrid(grid)
          reply({ videos: collectVideos(items), more })
          break
        }
        case 'related': {
          const data = await callInnertube('next', { videoId: instruction.video })
          const results = data.contents?.twoColumnWatchNextResults?.secondaryResults?.secondaryResults?.results ?? []
          reply({ videos: collectVideos(results.flatMap((result) => result.itemSectionRenderer?.contents ?? [result])) })
          break
        }
        case 'suggest': {
          const query = encodeURIComponent(instruction.query)
          const languageParam = preferences.uiLanguage ? `&hl=${encodeURIComponent(preferences.uiLanguage)}` : ''
          const response = await nativeFetch(
            `https://suggestqueries-clients6.youtube.com/complete/search?client=youtube&ds=yt${languageParam}&q=${query}`,
            { credentials: 'include' },
          )
          // 回應形狀：window.google.ac.h([查詢, [[建議, …], …], …])
          const body = await response.text()
          const parsed = nativeParse(body.slice(body.indexOf('(') + 1, body.lastIndexOf(')')))
          reply({ suggestions: (parsed[1] ?? []).map((entry) => entry[0]).filter((entry) => typeof entry === 'string') })
          break
        }
      }
    } catch {
      reply({ failed: true })
    }
  }

  // 頁面載入後向主機交代一次：是否已登入、播放器頭像。帳戶的其他資料一概不問不留。
  let accountAnnounced = false
  const announceAccount = async () => {
    accountAnnounced = true
    let avatar = null
    if (isSignedIn()) {
      try {
        const menu = await callInnertube('account/account_menu', {})
        const header = (menu.actions ?? [])
          .flatMap((action) => action.openPopupAction?.popup?.multiPageMenuRenderer?.header ?? [])
          .map((entry) => entry.activeAccountHeaderRenderer)
          .find(Boolean)
        avatar = pickImageUrl(header?.accountPhoto?.thumbnails, 88)
      } catch {}
    }
    sendToHost({ account: { signedIn: isSignedIn(), avatar } })
  }

  // ---- 字幕、畫質、速度、音軌：在每條片上守住駕駛室的選擇 ----
  // 字幕：在當時那條片選的軌道照用；之後的片用同一語言的軌道（自家字幕優先於自動
  // 字幕），沒有就不用。畫質：交回 YouTube 自選（auto），或守住不超過所選的最高一級。
  // 不守畫質時 YouTube 按播放器大小與連線速度自選，如同瀏覽器裏一樣（硬守高畫質，
  // 慢連線只會卡住）。
  const QUALITY_LADDER = ['tiny', 'small', 'medium', 'large', 'hd720', 'hd1080', 'hd1440', 'hd2160', 'hd2880', 'highres']
  // 一條片的字幕軌道（播放器資料所列；vssId 形如 .en，a.en 是自動字幕）。
  const listCaptionTracks = (playerElement) =>
    (playerElement.getPlayerResponse?.()?.captions?.playerCaptionsTracklistRenderer?.captionTracks ?? [])
      .map((track) => ({ track: track.vssId, language: track.languageCode ?? '', auto: track.kind === 'asr', name: textOf(track.name) }))
      .filter((track) => track.track && track.name)
  const chooseCaptionTrack = (videoId, tracks) => {
    if (preferences.pickedCaption.video === videoId) return preferences.pickedCaption.track
    if (!preferences.captionLang) return null
    const baseLanguage = (code) => code.split('-')[0]
    const exact = tracks.filter((track) => track.language === preferences.captionLang)
    const near = tracks.filter(
      (track) => track.language !== preferences.captionLang && baseLanguage(track.language) === baseLanguage(preferences.captionLang),
    )
    const ranked = [...exact, ...near]
    return (ranked.find((track) => !track.auto) ?? ranked[0])?.track ?? null
  }
  // 把正在顯示的字幕換成想要的那條：先載入字幕模組（它才知道這條片的軌道），
  // 不要字幕就清空。未生效前隔一會再試。
  const captionAttempt = { key: '', at: 0 }
  const enforceCaptionTrack = (playerElement, videoId, wantedTrack) => {
    const shownTrack = playerElement.getOption?.('captions', 'track')?.vss_id ?? null
    const attemptKey = `${videoId}:${wantedTrack}`
    if (shownTrack === wantedTrack || (captionAttempt.key === attemptKey && Date.now() - captionAttempt.at < 2000)) return
    captionAttempt.key = attemptKey
    captionAttempt.at = Date.now()
    if (!wantedTrack) {
      playerElement.setOption?.('captions', 'track', {})
      return
    }
    playerElement.loadModule?.('captions')
    // 模組預設不列自動字幕，要明說包含才列。
    const track = (playerElement.getOption?.('captions', 'tracklist', { includeAsr: true }) ?? []).find(
      (entry) => entry.vss_id === wantedTrack,
    )
    if (track) playerElement.setOption('captions', 'track', track)
  }
  // 畫質每條片守一次就夠（播放期間 YouTube 會維持），或交回自選時守一次。
  const qualityHold = { key: '', holding: false }
  const enforceQuality = (playerElement, videoId) => {
    const levels = (playerElement.getAvailableQualityLevels?.() ?? []).filter((level) => QUALITY_LADDER.includes(level))
    if (!levels.length) return
    const ceiling = QUALITY_LADDER.indexOf(preferences.qualityChoice)
    const target =
      preferences.qualityChoice === 'auto' ? 'auto' : (levels.find((level) => QUALITY_LADDER.indexOf(level) <= ceiling) ?? levels.at(-1))
    const holdKey = `${videoId}:${target}`
    if (qualityHold.key === holdKey || (target === 'auto' && !qualityHold.holding)) return
    qualityHold.key = holdKey
    qualityHold.holding = target !== 'auto'
    playerElement.setPlaybackQualityRange(target, target)
  }
  // 播放速度在之後的片繼續守住，如同 YouTube app 的做法。
  const enforceRate = (playerElement) => {
    if (playerElement.getPlaybackRate?.() !== preferences.playbackRate && (playerElement.getAvailablePlaybackRates?.() ?? []).includes(preferences.playbackRate))
      playerElement.setPlaybackRate(preferences.playbackRate)
  }
  // 一條片的音軌（配音或原聲）：每條的 id、名稱與是否預設。名稱與預設旗標藏在一個
  // 欄位名隨 YouTube build 而變的物件裏，靠它裝的內容認出來。
  const listAudioTracks = (playerElement) =>
    (playerElement.getAvailableAudioTracks?.() ?? [])
      .map((track) => {
        const about = Object.values(track).find(
          (value) => value && typeof value === 'object' && typeof value.name === 'string' && 'isDefault' in value,
        )
        return about && typeof track.id === 'string' ? { track, id: track.id, name: about.name, original: !!about.isDefault } : null
      })
      .filter(Boolean)

  // 貨車自家的喇叭（cab_sound.js）負責播影片的聲音；這裏把影片元素與回主機的
  // 通道交給它。window.westplayCabSound 是與 cab_sound.js 的契約名，不改。
  const cabSound = window.westplayCabSound(
    () => document.querySelector('#movie_player video.html5-main-video'),
    (message) => sendToHost(message),
  )

  // ---- 主機指令 ----
  // 未能即時執行的指令按次序排隊，由下面的定期檢查再試。
  const queuedCommands = []
  const handleCommand = (instruction) => {
    if (instruction.action === 'language') {
      preferences.uiLanguage = instruction.code
      return
    }
    if (instruction.action === 'crop') {
      document.documentElement.classList.toggle('westplay-crop', instruction.on)
      return
    }
    if (instruction.action === 'captions') {
      // 為正在播的片選一條字幕軌道（或不用）；它的語言留給之後的片。
      const playerElement = currentPlayer()
      const videoId = playerElement?.getVideoData?.()?.video_id ?? null
      const track = instruction.track ?? null
      const listed = playerElement && listCaptionTracks(playerElement).find((entry) => entry.track === track)
      preferences.captionLang = track ? (listed?.language ?? track.replace(/^a?\./, '').split('.')[0]) : null
      preferences.pickedCaption = { video: videoId, track }
      return
    }
    if (instruction.action === 'quality') {
      preferences.qualityChoice = instruction.quality
      return
    }
    if (instruction.action === 'rate') {
      preferences.playbackRate = instruction.rate
      return
    }
    if (instruction.action === 'stableVolume') {
      currentPlayer()?.setDrcUserPreference?.(instruction.on)
      return
    }
    if (instruction.action === 'voiceBoost') {
      currentPlayer()?.setVoiceBoostUserPreference?.(instruction.on)
      return
    }
    if (instruction.action === 'audioTrack') {
      const playerElement = currentPlayer()
      const chosen = playerElement && listAudioTracks(playerElement).find((entry) => entry.id === instruction.id)
      if (chosen) playerElement.setAudioTrack(chosen.track)
      return
    }
    if (instruction.action === 'speakers') {
      cabSound.speakers(instruction.speakers)
      return
    }
    if (instruction.action === 'outside') {
      cabSound.outside(instruction.on, instruction.distance)
      return
    }
    if (instruction.action === 'head') {
      cabSound.head(instruction)
      return
    }
    if (instruction.action === 'equalizer') {
      cabSound.equalizer(instruction)
      return
    }
    if (instruction.action === 'spectrum') {
      cabSound.spectrum(instruction.on)
      return
    }
    if (DATA_ACTIONS.has(instruction.action)) {
      if (innertubeContext()) answerDataRequest(instruction)
      else queuedCommands.push(instruction)
      return
    }
    const playerElement = currentPlayer()
    if (instruction.action === 'load') {
      if (playerElement) {
        reloadAndPlay(playerElement, instruction.video, instruction.start ?? 0)
      } else if (appElement()) {
        navigateToVideo(instruction.video, instruction.start)
      } else {
        queuedCommands.push(instruction)
      }
      return
    }
    if (!playerElement) {
      queuedCommands.push(instruction)
      return
    }
    switch (instruction.action) {
      case 'play':
        playerElement.playVideo()
        break
      case 'pause':
        playerElement.pauseVideo()
        break
      case 'seek':
        playerElement.seekTo(instruction.seconds, true)
        break
      case 'volume':
        playerElement.setVolume(instruction.percent)
        if (instruction.percent > 0) playerElement.unMute()
        break
    }
  }
  window.chrome?.webview?.addEventListener('message', (event) => handleCommand(event.data))
  // 告訴主機這頁已就緒：它會把之前扣住的指令送過來。
  sendToHost({ ready: true })

  // ---- 四、向主機回報播放狀態 ----
  // 有變化即報；播放中每秒報一次；未開播時附診斷：為甚麼還未播（YouTube 的
  // playability 狀態與原因、播放器最近的錯誤、請求用了第幾種寫法、被拖住幾次、
  // 影片元素的 ready/network 狀態、錯誤、已緩衝秒數、已解碼幀數）。
  // 2026-10-27 曾有玩家的片一直載入而日誌甚麼都沒說，才加上這份診斷。
  // 不含帳戶資料。
  let lastPlayerError = null
  const errorHookedPlayers = new WeakSet()
  const hookPlayerErrors = (playerElement) => {
    if (errorHookedPlayers.has(playerElement)) return
    errorHookedPlayers.add(playerElement)
    try {
      playerElement.addEventListener('onError', (code) => (lastPlayerError = typeof code === 'number' ? code : (code?.data ?? null)))
    } catch {}
  }
  const buildDiagnosis = (playerElement) => {
    const playability = playerElement.getPlayerResponse?.()?.playabilityStatus ?? {}
    const element = document.querySelector('#movie_player video')
    let bufferedSeconds = 0
    try {
      for (let index = 0; index < (element?.buffered?.length ?? 0); index++)
        bufferedSeconds += element.buffered.end(index) - element.buffered.start(index)
    } catch {}
    return {
      playability: typeof playability.status === 'string' ? playability.status : null,
      reason: typeof playability.reason === 'string' ? playability.reason.slice(0, 80) : null,
      error: lastPlayerError,
      way: adRequest.wayIndex,
      ways: REWRITE_WAYS.length,
      holds: playbackMemory.holdCount,
      ready: element?.readyState ?? -1,
      network: element?.networkState ?? -1,
      mediaError: element?.error?.code ?? null,
      buffered: Math.round(bufferedSeconds * 10) / 10,
      frames: element?.getVideoPlaybackQuality?.()?.totalVideoFrames ?? 0,
    }
  }
  // 播放中若畫面沒有鋪滿頁面，描述出來供日誌（null 即鋪滿）：每個影片元素的
  // 位置大小，以及播放器外層有甚麼令它的 fixed 定位改以別的盒子為準。
  const describePictureBox = () => {
    const videos = [...document.querySelectorAll('#movie_player video')]
    const boxOf = (element) => {
      const rect = element.getBoundingClientRect()
      return `${Math.round(rect.x)},${Math.round(rect.y)} ${Math.round(rect.width)}x${Math.round(rect.height)}`
    }
    const pageSize = `${innerWidth}x${innerHeight}`
    const fillsPage = (element) => {
      const rect = element.getBoundingClientRect()
      return Math.abs(rect.x) < 2 && Math.abs(rect.y) < 2 && Math.abs(rect.width - innerWidth) < 2 && Math.abs(rect.height - innerHeight) < 2
    }
    const shown = videos.filter((video) => !video.paused && video.src)
    if (shown.length > 0 && shown.every(fillsPage) && videos.length === 1) return null
    const holders = []
    for (
      let ancestor = document.getElementById('movie_player')?.parentElement;
      ancestor && ancestor !== document.documentElement;
      ancestor = ancestor.parentElement
    ) {
      const computed = getComputedStyle(ancestor)
      if (computed.transform !== 'none' || computed.contain !== 'none' || computed.filter !== 'none')
        holders.push(`${ancestor.tagName.toLowerCase()}#${ancestor.id}`)
    }
    const eachVideo = videos.map((video) => `${video.className || 'no class'} ${video.paused ? 'paused' : 'playing'} at ${boxOf(video)}`)
    return `${videos.length} video(s) in a ${pageSize} page: ${eachVideo.join('; ')}${holders.length ? `; held by ${holders.join(', ')}` : ''}`
  }
  // 正在顯示的字幕軌道（報實際顯示的，不是所求的）。
  const shownCaptionTrack = (playerElement) => {
    try {
      return playerElement.getOption?.('captions', 'track')?.vss_id ?? null
    } catch {
      return null
    }
  }
  // 可選畫質（最好排先）。
  const availableQualities = (playerElement) =>
    (playerElement.getAvailableQualityData?.() ?? [])
      .filter((entry) => entry.isPlayable !== false && QUALITY_LADDER.includes(entry.quality))
      .map((entry) => ({ quality: entry.quality, label: entry.qualityLabel ?? '' }))
  // 音軌（多於一條才列，即有配音）與正在播的那條；Stable volume 與 Voice boost
  // 以播放器現況為準（該片不提供時為 null）。
  const playbackExtras = (playerElement) => {
    let dubs = []
    let audio = null
    let stableVolume = null
    let voiceBoost = null
    try {
      dubs = listAudioTracks(playerElement)
      audio = dubs.find((entry) => entry.id === playerElement.getAudioTrack?.()?.id)?.id ?? null
      if (dubs.length < 2) dubs = []
      if (playerElement.hasDrcAudioTrack?.()) stableVolume = !!playerElement.getDrcUserPreference?.()
      if ((playerElement.getVoiceBoostState?.() ?? 0) !== 0) voiceBoost = !!playerElement.getVoiceBoostUserPreference?.()
    } catch {}
    return { dubs, audio, stableVolume, voiceBoost }
  }

  const reportMemory = { sentKey: '', sentAt: 0 }
  // 最近一條已越過內容警告的片（只重新索取一次）。
  let warnedVideo = ''
  // 以改寫形狀索取卻被判不可播放時，當時用的寫法編號（null：沒有等著確認的片）。
  let plainWayIndex = null
  const tick = () => {
    // 排隊的指令逐個再試（仍做不到的會重新排隊，次序不變）。
    for (const instruction of queuedCommands.splice(0)) handleCommand(instruction)
    if (!accountAnnounced && firstNavigationDone && innertubeContext()) announceAccount()
    const playerElement = currentPlayer()
    if (!playerElement) return
    hookPlayerErrors(playerElement)
    // 喇叭路徑接到現在這個影片元素上（YouTube 可能換了新的）；聲音 context 睡了就喚醒。
    cabSound.tick()
    const state = playerElement.getPlayerState()
    const videoData = playerElement.getVideoData?.() ?? {}
    // 播放器還沒有片時無可回報。
    if (!videoData.video_id) return
    if (state === 1) playbackMemory.playedVideo = videoData.video_id
    // 內容警告擋在片前面（YouTube 自家跳過來時索取的，當時這頁還來不及說繼續）：
    // 重新索取一次，這次請求會帶上 contentCheckOk。
    if (playerElement.getPlayerResponse?.()?.playabilityStatus?.status === 'CONTENT_CHECK_REQUIRED' && warnedVideo !== videoData.video_id) {
      warnedVideo = videoData.video_id
      reloadAndPlay(playerElement, videoData.video_id, 0)
      return
    }
    // 改寫形狀的請求換來「此內容暫時不可用，稍後再試」：YouTube 把它當成廣告攔截器
    // 的請求（2026-10-27 有玩家第三種寫法被記住，之後每條片都如此）。原樣重新索取
    // 一次（可能要等廣告，但播得到）。播出後，這種寫法之後不再用；仍不可播放的話
    // 是片本身不可用，寫法保留。
    if (
      playerElement.getPlayerResponse?.()?.playabilityStatus?.status === 'UNPLAYABLE' &&
      adRequest.rewrittenFor === videoData.video_id &&
      adRequest.plainFor !== videoData.video_id
    ) {
      adRequest.plainFor = videoData.video_id
      plainWayIndex = adRequest.wayIndex
      reloadAndPlay(playerElement, videoData.video_id, 0)
      return
    }
    if (state === 1 && adRequest.plainFor === videoData.video_id && plainWayIndex !== null) {
      adRequest.wayIndex = Math.max(adRequest.wayIndex, plainWayIndex + 1)
      plainWayIndex = null
    }
    const tracks = listCaptionTracks(playerElement)
    // 播出過才守字幕／畫質／速度（那時 YouTube 已拿到片；被拖住重索期間不守）。
    if (playbackMemory.playedVideo === videoData.video_id) {
      try {
        enforceCaptionTrack(playerElement, videoData.video_id, chooseCaptionTrack(videoData.video_id, tracks))
        enforceQuality(playerElement, videoData.video_id)
        enforceRate(playerElement)
      } catch {}
    }
    const extras = playbackExtras(playerElement)
    const report = {
      video: videoData.video_id ?? null,
      title: videoData.title ?? '',
      author: videoData.author ?? '',
      live: !!videoData.isLive,
      // -1 未開始、0 已結束、1 播放中、2 已暫停、3 緩衝中、5 已排隊。
      state,
      time: Math.round((playerElement.getCurrentTime?.() ?? 0) * 10) / 10,
      duration: Math.round(playerElement.getDuration?.() ?? 0),
      volume: playerElement.isMuted?.() ? 0 : (playerElement.getVolume?.() ?? 100),
      ad: !!document.getElementById('movie_player')?.classList.contains('ad-showing'),
      // 字幕軌道與正在顯示的一條；可選畫質、所選畫質與正在播的畫質標籤。
      captions: tracks.map(({ track, name }) => ({ track, name })),
      caption: shownCaptionTrack(playerElement),
      qualities: availableQualities(playerElement),
      quality: preferences.qualityChoice,
      qualityLabel: playerElement.getPlaybackQualityLabel?.() ?? '',
      rates: playerElement.getAvailablePlaybackRates?.() ?? [],
      rate: playerElement.getPlaybackRate?.() ?? 1,
      audioTracks: extras.dubs.map(({ id, name, original }) => ({ id, name, original })),
      audioTrack: extras.audio,
      stableVolume: extras.stableVolume,
      voiceBoost: extras.voiceBoost,
      cabLevel: cabSound.level(),
      // 未開播（未開始、緩衝、排隊）時附診斷。
      diag: state === -1 || state === 3 || state === 5 ? buildDiagnosis(playerElement) : null,
      // 播放中畫面未鋪滿頁面時附描述，供日誌。
      picture: state === 1 ? describePictureBox() : null,
    }
    // 時間以外有變化即報；播放中每秒報一次（頁面在兩次回報之間自行推進進度條）；
    // 未開播時每五秒報一次，讓主機日誌知道進展。
    const reportKey = nativeStringify({ ...report, time: undefined, cabLevel: undefined, diag: undefined })
    const now = Date.now()
    if (reportKey !== reportMemory.sentKey || (state === 1 && now - reportMemory.sentAt >= 1000) || (report.diag && now - reportMemory.sentAt >= 5000)) {
      reportMemory.sentKey = reportKey
      reportMemory.sentAt = now
      sendToHost(report)
    }
  }
  setInterval(tick, 250)
})()
