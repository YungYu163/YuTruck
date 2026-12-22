/**
 * YestPlay 同伴程式在首次設定之後的文案：各分區、其頁面、教學與解除安裝，
 * 涵蓋遊戲的 43 種語言（用遊戲的代碼，同首次設定的文案），說遊戲的語言，
 * 跟駕駛室一致；遊戲沒有的語言用英文。每種語言稱呼「你」的方式（正式與否）
 * 與事物名稱（貨車、遊戲的模組管理員）都跟首次設定一致。
 * 首次設定已說過的（按鍵、登入、地圖階段、遊戲摘要）歸首次設定的文案。
 *
 * 英文與土耳其文以外的譯文尚未經母語者審閱。
 */
/** 地圖頁的效能模式選擇器：標題與三個模式。 */
export interface PerfWords {
  title: string
  low: { title: string; detail: string }
  balanced: { title: string; detail: string }
  high: { title: string; detail: string }
}

/** 操作方式頁的打字輸入法選擇器：標題、說明與各選項。 */
export interface ImeWords {
  title: string
  note: string
  system: string
  pinyin: string
  cangjie: string
  quick: string
  zhuyin: string
  cantonese: string
  english: string
}

export interface CompanionWords {
  sections: Record<SectionId, string>
  /** YestPlay 的分支身分：標語、出處說明與原生冷藏功能。 */
  brand: { tagline: string; fork: string; reeferTitle: string; reeferText: string; edition: string }
  /** 左欄名稱下的一行：YestPlay 目前的狀態。 */
  state: {
    starting: string
    stopped: string
    noGame: string
    /** 玩家身處的貨車不支援顯示 YestPlay。 */
    unsupported: string
    notInCab: string
    live: string
    original: string
  }
  /** 本分支的頁面錯誤邊界。 */
  pageFailed: { title: string; text: string; retry: string }
  values: {
    on: string
    off: string
    ready: string
    waiting: string
    failed: string
    /** `{n}`：百分比。 */
    building: string
    signedIn: string
    none: string
    noGame: string
  }
  screen: {
    titles: {
      starting: string
      stopped: string
      noGame: string
      unsupported: string
      notInCab: string
      live: string
      original: string
    }
    subs: {
      starting: string
      stopped: string
      noGame: string
      unsupported: string
      notInCab: string
      live: string
      original: string
    }
    show: string
    showDetail: string
    connection: string
    engine: string
    engineRunning: string
    engineStarting: string
    gameConnected: string
    gameNotRunning: string
    truckScreen: string
    /** `{fps}` */
    screenLive: string
    /** 貨車螢幕一行，身處不支援顯示 YestPlay 的貨車時。 */
    screenUnsupported: string
    screenNotInView: string
    /** 繪製螢幕所用的顯示卡（分組標題用 `about.gpu`）：YestPlay 挑選的，
     * 或玩家自選的。 */
    gpuAuto: string
    gpuAutoDetail: string
    gpuInUse: string
    gpuNote: string
    /** 客車喇叭：客車經司機的一對喇叭播放，或經乘客座位上方每一個喇叭播放；
     * 在此選擇、駕駛室內不選，並為處理器較弱的玩家附一句說明：所駕客車的
     * 喇叭數目（`coachNote`，`{n}`），或不在客車內時（`coachNoteAny`，分組變灰）。 */
    coachSpeakers: string
    coachDriver: string
    coachDriverDetail: string
    coachPassengers: string
    coachPassengersDetail: string
    coachNote: string
    coachNoteAny: string
    /** 本分支的幀率選擇。 */
    frameRate: string
    frameRate30: string
    frameRate30Detail: string
    frameRate60: string
    frameRate60Detail: string
    /** 遊戲以系統管理員身分執行：YestPlay 讀不到路線、導航與天氣
     * （YestPlay 不伸入權限較高的遊戲程序；會告知玩家）。 */
    elevated: { title: string; text: string }
    banners: {
      live: { title: string; text: string }
      original: { title: string; text: string }
      noGame: { title: string; text: string }
      unsupported: { title: string; text: string }
      notInCab: { title: string; text: string }
    }
  }
  controls: {
    title: string
    sub: string
    key: string
    pointer: string
    speed: string
    speedDetail: string
    strip: string
    stripDetail: string
    /** 切換模式下按鍵的標題（`key` 為長按模式）。 */
    keyToggle: string
    keybinds: string
    /** 螢幕按鍵，作為一個快捷鍵綁定（亦是被拒按鍵所被視作的用途）。 */
    useScreen: string
    toggle: string
    /** `{key}`：螢幕按鍵。 */
    toggleDetail: string
    volumeUp: string
    volumeDown: string
    playPause: string
    brightnessDown: string
    brightnessUp: string
    /** 正在等候新按鍵的快捷鍵綁定。 */
    pressKey: string
    /** `{key}`：螢幕按鍵。 */
    keybindsNote: string
    /** `{action}`：該按鍵被視作的用途。 */
    inUse: string
    /** 打字輸入法選擇器；語言檔未翻譯前可省略，`companionWords` 以英文補上。 */
    ime?: ImeWords
  }
  accounts: {
    title: string
    sub: string
  }
  map: {
    titles: { ready: string; building: string; waiting: string; failed: string; unknown: string; noGame: string }
    sub: string
    /** 重新準備每個玩家檔案地圖的按鈕。 */
    prepareAgain: string
    /** 挑選要重新準備的地圖的面板：其作用與按鈕。 */
    pickText: string
    prepare: string
    /** 地圖立體建築的開關。 */
    buildings: string
    buildingsDetail: string
    /** 地圖道路按真實高度顯示的開關。 */
    roads: string
    roadsDetail: string
    /** 以整個處理器、最多 80% 記憶體準備地圖的開關。 */
    fast: string
    fastDetail: string
    inCab: string
    /** `{date}` */
    built: string
    notBuilt: string
    profiles: string
    checking: string
    /** 說明地圖準備已停止的面板：準備期間遊戲啟動了（`GameStoppedSheet`）。 */
    gameStopped: { title: string; text: string; ok: string }
    /** 等待記憶體釋放：頁面標題、螢幕橫幅與說明（`{needed}`、`{free}`
     * 以 GB 計）。 */
    memory: { title: string; banner: { title: string; text: string }; note: { title: string; text: string } }
    /** YestPlay 的效能模式選擇器與共用基礎層說明。語言檔未翻譯前可省略；
     * `companionWords` 會以下面的英文補上，頁面不會顯示另一種語言的字。 */
    perf?: PerfWords
    baseLayer?: { title: string; detail: string }
  }
  setup: {
    title: string
    sub: string
    game: string
    folder: string
    installed: string
    plugin: string
    pluginStates: { current: string; different: string; missing: string }
    reinstall: string
    tutorial: string
    /** 橫幅標題；其一行是外掛程式的用途（首次設定的 `pluginDetail`）。 */
    reinstalled: string
    closeGame: { title: string; text: string }
    checking: { title: string; text: string }
    checked: { title: string; text: string }
    /** YestPlay 使用的語言（一行及其清單）：選定一種，或自動跟隨遊戲（`{name}`）。 */
    language: string
    languageAutomatic: string
    languageAutomaticDetail: string
    languageNote: string
  }
  uninstall: UninstallWords
  tutorial: TutorialWords
  about: {
    title: string
    sub: string
    version: string
    diagnostics: string
    frames: string
    /** `{n}` */
    perSecond: string
    dropped: string
    gpu: string
    cabGpu: string
    gameGpu: string
    webview: string
    waitingForGame: string
    log: string
    /** 程式自己的記錄檔（app.log）及其位置：文件資料夾，或文件資料夾拒絕時 YestPlay 的資料夾。 */
    appLog: string
    copy: string
    copied: { title: string; text: string }
  }
  /** 自訂：玩家自備的桌布與應用圖示。`{n}` 為數量；`{names}` 為列出的名稱。 */
  customize: {
    title: string
    sub: string
    wallpapers: string
    add: string
    pair: string
    wallpapersNote: string
    icons: string
    yestplay: string
    iconCount: string
    addFolder: string
    addZip: string
    iconsNote: string
    looksNote: string
    style: { title: string; auto: string; light: string; dark: string }
    remove: string
    pickWallpapers: string
    pickWallpaperFolder: string
    pickFolder: string
    pickZip: string
    images: string
    zips: string
    added: string
    nothingAdded: string
    problems: { notAnImage: string; tooLarge: string; unknownName: string; twice: string; unreadable: string }
    /** 主畫面應用顯示開關。未翻譯前可省略，以英文補上。 */
    appsShow?: { title: string; note: string }
  }
  /** 更新相關文案。程式內沒有更新通道：`finish`、`banners.updated`、
   * `closeGame` 與 `later` 仍供手動安裝新版後的收尾面板使用；其餘鍵因型別
   * 要求 43 種語言檔齊備而保留，只作文案、不觸發任何更新流程。
   * `{version}` 為版本號。 */
  update: {
    row: string
    upToDate: string
    available: string
    badge: string
    title: string
    sub: string
    whatsNew: string
    later: string
    install: string
    closeGame: { title: string; text: string }
    downloading: string
    installing: string
    failed: string
    banners: { updating: { title: string; text: string }; updated: { title: string; text: string } }
    finish: { title: string; text: string; button: string }
  }
  /** 支援頁：支援 YestPlay 開發的說明與按鈕（在瀏覽器開啟）。 */
  support: {
    title: string
    sub: string
    button: string
    note: string
    /** YestPlay 的支援地區政策。語言檔未翻譯前可省略；
     * `companionWords` 會以下面的英文補上。 */
    policy?: { title: string; text: string }
  }
}

export interface UninstallWords {
  row: string
  title: string
  text: string
  keep: string
  keepDetail: string
  cancel: string
  confirm: string
  asAdministrator: string
  closeGame: { title: string; text: string }
  steps: { profiles: string; plugin: string; data: string }
  /** `{n}`：數量。 */
  profilesFailed: string
  banners: { working: { title: string; text: string }; done: { title: string; text: string } }
  doneTitle: string
  doneSub: string
}

/** 教學一步：螢幕下的文案與螢幕上的橫幅。`{key}` 為玩家要按住的按鍵。 */
export interface Lesson {
  title: string
  sub: string
  banner: { title: string; text: string }
}

export interface TutorialWords {
  intro: { title: string; sub: string; start: string; skip: string }
  hold: Lesson
  open: Lesson
  home: Lesson
  dashboard: Lesson
  letGo: Lesson
  done: Lesson
  /** 按鍵太早放開。 */
  holdAgain: { title: string; text: string }
  next: string
  /** 各分區，導覽中所顯示者。 */
  tour: Record<SectionId, string>
  finish: string
}

export type SectionId = 'screen' | 'controls' | 'customize' | 'accounts' | 'map' | 'setup' | 'about' | 'support'

const WORDS: Record<string, CompanionWords> = Object.fromEntries(
  Object.entries(import.meta.glob<CompanionWords>('./[a-z][a-z]_[a-z][a-z].ts', { eager: true, import: 'words' })).map(
    ([path, words]) => [path.slice(2, -3), words],
  ),
)

/** 地圖頁 YestPlay 專有文案的英文版，供尚未翻譯的語言使用。 */
const PERF_ENGLISH: PerfWords = {
  title: 'Performance mode',
  low: { title: 'Low', detail: 'Fewer threads, 3D buildings off, 30fps — the game stays smooth first' },
  balanced: { title: 'Balanced', detail: 'Half the threads, buildings on, 60fps (default)' },
  high: {
    title: 'High',
    detail: 'More threads for faster preparation (about 80% CPU, idle threads work ahead), full detail, 60fps',
  },
}
const POLICY_ENGLISH = {
  title: 'Support regions',
  text: 'Support is currently available in Hong Kong, Macau and overseas regions. Support services are not currently available in mainland China.',
}
const BASE_LAYER_ENGLISH = {
  title: 'Shared base layer preparing',
  detail:
    'Vanilla and modded profiles share one base layer and their progress moves together. Once it is ready, vanilla profiles are done at once and modded ones only continue with their differences.',
}

/** 同伴程式文案，保證地圖頁專有文案齊備（未翻譯處用英文）。 */
const IME_ENGLISH: ImeWords = {
  title: 'Typing input method',
  note: 'Chosen here, ready in game: selecting a text field in the cab switches to this Windows input method automatically. It must already be installed in Windows.',
  system: 'Follow Windows',
  pinyin: 'Microsoft Pinyin',
  cangjie: 'Microsoft Cangjie',
  quick: 'Microsoft Quick',
  zhuyin: 'Microsoft Zhuyin',
  cantonese: 'Microsoft Cantonese',
  english: 'English keyboard',
}

export type ResolvedCompanionWords = CompanionWords & {
  controls: CompanionWords['controls'] & { ime: ImeWords }
  map: CompanionWords['map'] & { perf: PerfWords; baseLayer: { title: string; detail: string } }
  support: CompanionWords['support'] & { policy: { title: string; text: string } }
  customize: CompanionWords['customize'] & { appsShow: { title: string; note: string } }
}
const APPS_SHOW_ENGLISH = {
  title: 'Apps on Home',
  note: 'Music, Spotify, YouTube and YouTube Music overlap — show only the ones you use. Maps, Reefer and Settings always show.',
}

/** 遊戲語言 `code`（如 `tr_tr`）的同伴程式文案，沒有該語言便用英文。 */
const RESOLVED = new Map<string, ResolvedCompanionWords>()

export function companionWords(code: string): ResolvedCompanionWords {
  const words = WORDS[code] ?? WORDS.en_us
  if (words.map.perf && words.map.baseLayer && words.support.policy && words.customize.appsShow && words.controls.ime)
    return words as ResolvedCompanionWords
  const key = WORDS[code] ? code : 'en_us'
  const cached = RESOLVED.get(key)
  if (cached) return cached
  const resolved: ResolvedCompanionWords = {
    ...words,
    controls: { ...words.controls, ime: words.controls.ime ?? IME_ENGLISH },
    map: { ...words.map, perf: words.map.perf ?? PERF_ENGLISH, baseLayer: words.map.baseLayer ?? BASE_LAYER_ENGLISH },
    support: { ...words.support, policy: words.support.policy ?? POLICY_ENGLISH },
    customize: { ...words.customize, appsShow: words.customize.appsShow ?? APPS_SHOW_ENGLISH },
  }
  RESOLVED.set(key, resolved)
  return resolved
}

export function companionLanguages(): string[] {
  return Object.keys(WORDS).sort()
}
