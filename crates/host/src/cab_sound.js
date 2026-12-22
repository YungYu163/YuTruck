// 駕駛室喇叭音效：供頁面聲音（YouTube 影片、Apple Music 音樂）經貨車自身的
// 喇叭播放。在頁面自身腳本之前載入；頁面以 `window.yestplayCabSound(media, say)`
// 建立一個（`media` 為目前聲音來源元素或無，`say` 為向主機回報頻譜的通道），
// 再把主機告知的喇叭、司機頭部與鏡頭位置告訴它。在有喇叭可播（且有頭部可聽）、
// 或有駕駛室牆壁要穿過之前，聲音維持頁面原樣。
window.yestplayCabSound = (media, say) => {
  // 貨車自身的喇叭：把聲音按車載音響方式分頻（每側高音喇叭負責高頻、
  // 門低音負責低音以上的其餘部分、低音單元負責兩側的低音），各自從其在
  // 駕駛室的位置播放，由司機頭部聆聽（瀏覽器的 HRTF 三維音效）。駕駛室座標
  // 與遊戲相同：x 右、y 上、z 後，與 Web Audio 一致。沒有喇叭資料的貨車
  // 則原樣播放。每個分頻用兩個濾波器串聯（Linkwitz-Riley），各部分加起來等於整體。
  // 喇叭的頻段：由 `band[0]` Hz 至 `band[1]`（0 表示該方向不限）；電平以 dB 計；
  // 延遲以毫秒計（後排補聲用，讓先聽到的前方定位音樂）。
  // 喇叭聲音隨與頭部距離衰減的起點（米）：靠向車門時該側喇叭會明顯更響。
  // 整體增益會補償到頭部在喇叭定位時的位置（司機座位，主機先告知頭部）與原聲同響。
  const NEAR_METRES = 0.3
  const distanceGain = (at, from) => NEAR_METRES / Math.max(NEAR_METRES, Math.hypot(at[0] - from.x, at[1] - from.y, at[2] - from.z))
  // 分貝換算成線性增益。
  const gainFromDb = (db) => 10 ** (db / 20)
  // 把參數即時或平滑地（0.05 秒時間常數，避免爆音）設到目標值。
  const glideTo = (param, value, atOnce, currentTime) =>
    atOnce ? param.setValueAtTime(value, currentTime) : param.setTargetAtTime(value, currentTime, 0.05)
  let speakerList = null
  let headPose = null
  // 鏡頭在駕駛室外：聲音穿過緊閉的牆壁，只剩低音，即時切換；越遠越靜、越悶，
  // 16 米起淡出，20 米無聲（距離由司機頭部計，米；0 表示未知）。
  // 每行：距離（米）、電平（dB）、低通截止（Hz）；行與行之間按距離倍增平滑過渡。
  let cameraOutside = false
  let cameraDistance = 0
  const MUFFLE_CURVE = [
    [4, -6, 250],
    [5, -9, 224],
    [6, -12, 204],
    [8, -16, 177],
    [16, -24, 125],
  ]
  const SILENT_AT_METRES = 20
  const muffleAtDistance = () => {
    const last = MUFFLE_CURVE.at(-1)
    const d = Math.min(Math.max(MUFFLE_CURVE[0][0], cameraDistance), last[0])
    const after = Math.max(1, MUFFLE_CURVE.findIndex(([at]) => at >= d))
    const [from, to] = [MUFFLE_CURVE[after - 1], MUFFLE_CURVE[after]]
    const t = Math.log2(d / from[0]) / Math.log2(to[0] / from[0])
    const level = from[1] + (to[1] - from[1]) * t
    const frequency = from[2] * (to[2] / from[2]) ** t
    const fade = Math.min(1, Math.max(0, (SILENT_AT_METRES - cameraDistance) / (SILENT_AT_METRES - last[0])))
    return { frequency, gain: gainFromDb(level) * fade }
  }
  const applyMuffle = (cut) => {
    if (!graph?.wall) return
    const { currentTime } = graph.context
    const { frequency, gain } = cameraOutside ? muffleAtDistance() : { frequency: 20000, gain: 1 }
    for (const [param, value] of [[graph.wall.filter.frequency, frequency], [graph.wall.gain.gain, gain]]) {
      glideTo(param, value, cut, currentTime)
    }
  }
  // 玩家的音調（設定 › 聲音）：如車載音響的低音、中音、高音，各以 dB 計，
  // 在分頻到喇叭之前作用於全部聲音。每段一個濾波器（低音為 100 Hz 以下擱架、
  // 中音為 1 kHz 附近寬峰、高音為 8 kHz 以上擱架）；整體按最大提升量調低，
  // 使提升只改變音色而不超過滿幅。改變時平滑過渡，避免爆音。
  let toneSettings = { bass: 0, mid: 0, treble: 0 }
  const TONE_BANDS = [
    ['bass', { type: 'lowshelf', frequency: 100 }],
    ['mid', { type: 'peaking', frequency: 1000, Q: 0.7 }],
    ['treble', { type: 'highshelf', frequency: 8000 }],
  ]
  const toneIsFlat = () => TONE_BANDS.every(([band]) => !toneSettings[band])
  const applyTone = (atOnce) => {
    if (!graph?.toneChain) return
    const { currentTime } = graph.context
    const set = (param, value) => glideTo(param, value, atOnce, currentTime)
    TONE_BANDS.forEach(([band], i) => set(graph.toneChain.bands[i].gain, toneSettings[band]))
    const lift = Math.max(0, ...TONE_BANDS.map(([band]) => toneSettings[band]))
    set(graph.toneChain.trim.gain, gainFromDb(-lift))
  }
  // 音樂頻譜，在駕駛室等化器要求時（`spectrum(true)`）量度：由最低至最高 Hz
  // 按八度均分（合乎聽覺），每條取其頻段內最響一格的響度（0 至 255），
  // 在音調之後量度（曲線會塑造頻譜），音樂播放期間每隔一段時間向主機回報；
  // 停止或暫停時回報一次全靜（條柱落回圓點）。
  const BAR_COUNT = 48
  const LOWEST_HZ = 40
  const HIGHEST_HZ = 16000
  const SPECTRUM_INTERVAL_MS = 50
  let spectrumRequested = false
  let spectrumInterval = null
  let silenceReported = false
  const reportSilence = () => {
    if (!silenceReported) say?.({ spectrum: new Array(BAR_COUNT).fill(0) })
    silenceReported = true
  }
  const reportSpectrum = () => {
    const analyser = graph?.spectrumEar
    const video = graph?.element
    if (!analyser || !video || video.paused || video.ended) return reportSilence()
    const data = new Uint8Array(analyser.frequencyBinCount)
    analyser.getByteFrequencyData(data)
    const perBin = graph.context.sampleRate / 2 / data.length
    const bars = Array.from({ length: BAR_COUNT }, (_, i) => {
      const from = LOWEST_HZ * (HIGHEST_HZ / LOWEST_HZ) ** (i / BAR_COUNT)
      const to = LOWEST_HZ * (HIGHEST_HZ / LOWEST_HZ) ** ((i + 1) / BAR_COUNT)
      const first = Math.floor(from / perBin)
      const last = Math.max(first + 1, Math.ceil(to / perBin))
      let loudest = 0
      for (let bin = first; bin < last; bin++) loudest = Math.max(loudest, data[bin] ?? 0)
      return loudest === 0 ? 0 : Math.min(255, Math.round(loudest + (i / BAR_COUNT) * 40))
    })
    say?.({ spectrum: bars })
    silenceReported = bars.every((bar) => bar === 0)
  }
  // 聲音的通路：音訊內容、來源元素，以及喇叭通路的節點（保留以便喇叭改變時拆除）。
  let graph = null
  // 每個元素接入內容的通路，保留下來：一個元素只能接入一次。
  const elementSources = new WeakMap()
  // 上次放置的頭部。頭部追蹤永不靜止：其噪聲（零點幾度、每秒多次）曾令三維音效
  // 不停更換濾波器，持續有微弱爆裂聲。故頭部轉動達一度或移動達 2 厘米才更新音效；
  // 真正轉動時微弱的更換聲仍在（瀏覽器本身的，約 -50 dB）。
  const STILL_TURN_TURNS = 1 / 360
  const STILL_MOVE_METRES = 0.02
  let placedHead = null
  const applyHeadPose = () => {
    if (!graph || !headPose) return
    const turn = (a, b) => Math.abs(((a - b + 1.5) % 1) - 0.5)
    if (
      placedHead &&
      turn(headPose.heading, placedHead.heading) < STILL_TURN_TURNS &&
      Math.abs(headPose.pitch - placedHead.pitch) < STILL_TURN_TURNS &&
      Math.hypot(headPose.x - placedHead.x, headPose.y - placedHead.y, headPose.z - placedHead.z) < STILL_MOVE_METRES
    )
      return
    placedHead = { ...headPose }
    const { listener, currentTime } = graph.context
    const across = headPose.heading * 2 * Math.PI
    const up = headPose.pitch * 2 * Math.PI
    const values = {
      positionX: headPose.x,
      positionY: headPose.y,
      positionZ: headPose.z,
      forwardX: -Math.sin(across) * Math.cos(up),
      forwardY: Math.sin(up),
      forwardZ: -Math.cos(across) * Math.cos(up),
      upX: Math.sin(across) * Math.sin(up),
      upY: Math.cos(up),
      upZ: Math.cos(across) * Math.sin(up),
    }
    for (const [name, value] of Object.entries(values)) listener[name].setTargetAtTime(value, currentTime, 0.03)
  }
  // 重建聲音通路：未有喇叭可播（且有頭部）、牆壁要穿、音調要加、或頻譜要量之前，
  // 聲音維持頁面原樣。
  const rebuildGraph = () => {
    const video = media()
    if (!video || (!graph && !(speakerList && headPose) && !cameraOutside && toneIsFlat() && !spectrumRequested)) return
    if (!graph) {
      graph = { context: new AudioContext(), element: null, elementSource: null, ownedNodes: [], earMeters: null, wall: null, wiredFor: undefined }
    }
    const { context } = graph
    if (graph.element !== video) {
      let source = elementSources.get(video)
      if (!source) {
        source = context.createMediaElementSource(video)
        elementSources.set(video, source)
      }
      graph.element = video
      graph.elementSource = source
      graph.wiredFor = undefined
    }
    if (graph.wiredFor === speakerList || (speakerList && !headPose)) return
    graph.elementSource.disconnect()
    for (const node of graph.ownedNodes) node.disconnect()
    graph.ownedNodes = []
    graph.earMeters = null
    graph.wiredFor = speakerList
    const keep = (node) => (graph.ownedNodes.push(node), node)
    const bands = TONE_BANDS.map(([, options]) => keep(new BiquadFilterNode(context, options)))
    const trim = keep(new GainNode(context))
    bands.reduce((from, to) => (from.connect(to), to)).connect(trim)
    graph.elementSource.connect(bands[0])
    graph.toneChain = { bands, trim }
    applyTone(true)
    graph.spectrumEar = keep(new AnalyserNode(context, { fftSize: 4096, smoothingTimeConstant: 0.5, minDecibels: -80, maxDecibels: -22 }))
    trim.connect(graph.spectrumEar)
    const walls = keep(new BiquadFilterNode(context, { type: 'lowpass', frequency: cameraOutside ? muffleAtDistance().frequency : 20000, Q: Math.SQRT1_2 }))
    const through = keep(new GainNode(context, { gain: cameraOutside ? muffleAtDistance().gain : 1 }))
    walls.connect(through)
    graph.wall = { filter: walls, gain: through }
    if (!speakerList) {
      trim.connect(walls)
      through.connect(context.destination)
      return
    }
    const stereo = keep(new GainNode(context, { channelCount: 2, channelCountMode: 'explicit', channelInterpretation: 'speakers' }))
    const split = keep(context.createChannelSplitter(2))
    trim.connect(stereo)
    stereo.connect(split)
    const channels = { left: keep(context.createGain()), right: keep(context.createGain()), both: keep(new GainNode(context, { gain: 0.5 })) }
    split.connect(channels.left, 0)
    split.connect(channels.right, 1)
    split.connect(channels.both, 0)
    split.connect(channels.both, 1)
    const seat = Math.sqrt(
      speakerList.reduce((sum, speaker) => sum + (distanceGain(speaker.at, headPose) * gainFromDb(speaker.level ?? 0)) ** 2, 0),
    )
    const HEADROOM = gainFromDb(-2)
    const out = keep(new GainNode(context, { gain: Math.min(6, Math.max(1, HEADROOM / seat)) }))
    const limiter = keep(new DynamicsCompressorNode(context, { threshold: -3, knee: 0, ratio: 20, attack: 0.003, release: 0.1 }))
    graph.limiter = limiter
    out.connect(limiter)
    limiter.connect(walls)
    through.connect(context.destination)
    const ears = keep(context.createChannelSplitter(2))
    through.connect(ears)
    graph.earMeters = [0, 1].map((ear) => {
      const meter = keep(new AnalyserNode(context, { fftSize: 2048 }))
      ears.connect(meter, ear)
      return meter
    })
    for (const speaker of speakerList) {
      let node = channels[speaker.channel]
      const [from, to] = speaker.band
      const filters = [...(from > 0 ? [['highpass', from]] : []), ...(to > 0 ? [['lowpass', to]] : [])]
      for (const [type, frequency] of filters) {
        for (let i = 0; i < 2; i++) {
          const filter = keep(new BiquadFilterNode(context, { type, frequency, Q: Math.SQRT1_2 }))
          node.connect(filter)
          node = filter
        }
      }
      const level = keep(new GainNode(context, { gain: gainFromDb(speaker.level ?? 0) }))
      node.connect(level)
      node = level
      if (speaker.delay > 0) {
        const late = keep(new DelayNode(context, { delayTime: Math.min(speaker.delay, 50) / 1000, maxDelayTime: 0.05 }))
        node.connect(late)
        node = late
      }
      const [x, y, z] = speaker.at
      const panner = keep(
        new PannerNode(context, {
          panningModel: 'HRTF',
          distanceModel: 'inverse',
          refDistance: NEAR_METRES,
          rolloffFactor: 1,
          positionX: x,
          positionY: y,
          positionZ: z,
        }),
      )
      node.connect(panner)
      panner.connect(out)
    }
    placedHead = null
    applyHeadPose()
  }
  // 喇叭現在在每隻耳朵的響度（0 至 1，最近一刻聲音的響度），以及限幅器
  // 壓下多少（dB，0 或負數）；沒有量度時為無。
  const readCabLevel = () =>
    graph?.earMeters && [...graph.earMeters.map((meter) => {
      const samples = new Float32Array(meter.fftSize)
      meter.getFloatTimeDomainData(samples)
      let sum = 0
      for (const sample of samples) sum += sample * sample
      return Math.round(Math.sqrt(sum / samples.length) * 10000) / 10000
    }), Math.round((graph.limiter?.reduction ?? 0) * 100) / 100]

  return {
    speakers(list) {
      speakerList = list ?? null
      try {
        rebuildGraph()
      } catch {}
    },
    head(told) {
      headPose = told
      applyHeadPose()
      try {
        rebuildGraph()
      } catch {}
    },
    spectrum(on) {
      spectrumRequested = Boolean(on)
      clearInterval(spectrumInterval)
      spectrumInterval = null
      silenceReported = false
      if (spectrumRequested) spectrumInterval = setInterval(reportSpectrum, SPECTRUM_INTERVAL_MS)
      else reportSilence()
      try {
        rebuildGraph()
      } catch {}
    },
    equalizer(told) {
      toneSettings = Object.fromEntries(TONE_BANDS.map(([band]) => [band, Number(told?.[band]) || 0]))
      applyTone(false)
      try {
        rebuildGraph()
      } catch {}
    },
    outside(on, far) {
      const cut = cameraOutside !== on
      cameraOutside = on
      cameraDistance = far ?? 0
      try {
        rebuildGraph()
        applyMuffle(cut)
      } catch {}
    },
    tick() {
      try {
        rebuildGraph()
        if (graph?.context.state === 'suspended') graph.context.resume()
      } catch {}
    },
    level: readCabLevel,
  }
}
