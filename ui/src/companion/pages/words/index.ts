/**
 * YestPlay's companion words, past the onboarding: its sections, their pages, the tutorial and the uninstall,
 * in each of the game's 43 languages (by the game's codes, as the onboarding's words), in the game's language
 * as YestPlay speaks it in the cab; English for a language the game doesn't have. Each language says "you"
 * as its onboarding does (informally or not) and names things as it does (the truck, the game's Mod Manager).
 * What the onboarding already says (the keys, the sign-ins, the map's stages, the game's summary) is the
 * onboarding's words.
 *
 * The translations other than English and Turkish were written without a native speaker's review yet.
 */
/** The performance mode picker on the map page: its heading and the three modes. */
export interface PerfWords {
  title: string
  low: { title: string; detail: string }
  balanced: { title: string; detail: string }
  high: { title: string; detail: string }
}

export interface CompanionWords {
  sections: Record<SectionId, string>
  /** YestPlay's fork identity: tagline, attribution and its native reefer feature. */
  brand: { tagline: string; fork: string; reeferTitle: string; reeferText: string; edition: string }
  /** The list's line under WestPlay's name: where WestPlay is now. */
  state: {
    starting: string
    stopped: string
    noGame: string
    /** The player's truck isn't one WestPlay shows in. */
    unsupported: string
    notInCab: string
    live: string
    original: string
  }
  /** This fork's page error boundary. */
  pageFailed: { title: string; text: string; retry: string }
  values: {
    on: string
    off: string
    ready: string
    waiting: string
    failed: string
    /** `{n}`: a percentage. */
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
    /** The truck screen's row, in a truck WestPlay doesn't show in. */
    screenUnsupported: string
    screenNotInView: string
    /** The graphics card the screen is drawn on (its group is titled with `about.gpu`): WestPlay's pick, or
     * one the player chose. */
    gpuAuto: string
    gpuAutoDetail: string
    gpuInUse: string
    gpuNote: string
    /** The coach speakers (owner 2026-11-13): a coach plays through its driver's pair, or through every unit over
     * the passengers' seats; a choice here, never in the cab, with a word for players with weak processors: the
     * coach driven's own count (`coachNote`, `{n}`), or none outside a coach (`coachNoteAny`, the group greyed). */
    coachSpeakers: string
    coachDriver: string
    coachDriverDetail: string
    coachPassengers: string
    coachPassengersDetail: string
    coachNote: string
    coachNoteAny: string
    /** This fork's frame-rate choice. */
    frameRate: string
    frameRate30: string
    frameRate30Detail: string
    frameRate60: string
    frameRate60Detail: string
    /** The game runs as administrator: WestPlay can't read its route, guidance or weather (owner 2026-10-28:
     * WestPlay doesn't reach into an elevated game; the player is told). */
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
    /** The key's title in toggle mode (`key`: held). */
    keyToggle: string
    keybinds: string
    /** The screen's key, as a keybind (and what a key refused is taken for). */
    useScreen: string
    toggle: string
    /** `{key}`: the screen's key. */
    toggleDetail: string
    volumeUp: string
    volumeDown: string
    playPause: string
    brightnessDown: string
    brightnessUp: string
    /** A keybind listening for its new key. */
    pressKey: string
    /** `{key}`: the screen's key. */
    keybindsNote: string
    /** `{action}`: what the key is taken for. */
    inUse: string
  }
  accounts: {
    title: string
    sub: string
  }
  map: {
    titles: { ready: string; building: string; waiting: string; failed: string; unknown: string; noGame: string }
    sub: string
    /** The button that prepares every profile's map again. */
    prepareAgain: string
    /** The sheet picking the maps to prepare again: what it does; its button. */
    pickText: string
    prepare: string
    /** The switch for the map's raised buildings. */
    buildings: string
    buildingsDetail: string
    /** The switch for the map's roads at their real heights. */
    roads: string
    roadsDetail: string
    /** The switch for preparing the maps on the whole processor and up to 80% of the memory. */
    fast: string
    fastDetail: string
    inCab: string
    /** `{date}` */
    built: string
    notBuilt: string
    profiles: string
    checking: string
    /** The sheet saying a map's preparation stopped: the game started while it was prepared (`GameStoppedSheet`). */
    gameStopped: { title: string; text: string; ok: string }
    /** Waiting for memory to be free: the page's title, the screen's banner, and the note (`{needed}`,
     * `{free}`: gigabytes). */
    memory: { title: string; banner: { title: string; text: string }; note: { title: string; text: string } }
    /** YestPlay's performance mode picker and the shared base-layer note. Optional in a language file
     * until it is translated; `companionWords` fills in the English below, so the page never shows
     * another language's words. */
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
    /** The banner's title; its line is what the plugin does (the onboarding's `pluginDetail`). */
    reinstalled: string
    closeGame: { title: string; text: string }
    checking: { title: string; text: string }
    checked: { title: string; text: string }
    /** The language WestPlay speaks (a row, and its list): one chosen, or Automatic, the game's (`{name}`). */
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
    /** The app's own log (app.log), with where it is: Documents, or WestPlay's folder where Documents refused it. */
    appLog: string
    copy: string
    copied: { title: string; text: string }
  }
  /** Customize: the player's own wallpapers and app icons. `{n}`: a count; `{names}`: names, listed. */
  customize: {
    title: string
    sub: string
    wallpapers: string
    add: string
    pair: string
    wallpapersNote: string
    icons: string
    westplay: string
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
    /** Home app show toggles. Optional until translated; English fills in. */
    appsShow?: { title: string; note: string }
  }
  /** WestPlay's updates: the About page's row, the list's note, the sheet offering one, and finishing one
   * (its plugin and mod into the game). `{version}`: the update's. */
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
  /** Support me: WestPlay's development, supported on its maker's Kreosus page (opened in the browser). */
  support: {
    title: string
    sub: string
    button: string
    note: string
    /** YestPlay's regional support policy. Optional in a language file until translated;
     * `companionWords` fills in the English below. */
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
  /** `{n}`: how many. */
  profilesFailed: string
  banners: { working: { title: string; text: string }; done: { title: string; text: string } }
  doneTitle: string
  doneSub: string
}

/** A tutorial step: its words under the screen, and its banner on it. `{key}`: the key the player holds. */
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
  /** The key let go too soon. */
  holdAgain: { title: string; text: string }
  next: string
  /** Each section, as the tour shows it. */
  tour: Record<SectionId, string>
  finish: string
}

export type SectionId = 'screen' | 'controls' | 'customize' | 'accounts' | 'map' | 'setup' | 'about' | 'support'

const WORDS: Record<string, CompanionWords> = Object.fromEntries(
  Object.entries(import.meta.glob<CompanionWords>('./[a-z][a-z]_[a-z][a-z].ts', { eager: true, import: 'words' })).map(
    ([path, words]) => [path.slice(2, -3), words],
  ),
)

/** English for the map page's YestPlay-only words, for a language that hasn't translated them yet. */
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

/** Companion words with the map page's YestPlay-only words always present (English where untranslated). */
export type ResolvedCompanionWords = CompanionWords & {
  map: CompanionWords['map'] & { perf: PerfWords; baseLayer: { title: string; detail: string } }
  support: CompanionWords['support'] & { policy: { title: string; text: string } }
  customize: CompanionWords['customize'] & { appsShow: { title: string; note: string } }
}
const APPS_SHOW_ENGLISH = {
  title: 'Apps on Home',
  note: 'Music, Spotify, YouTube and YouTube Music overlap — show only the ones you use. Maps, Reefer and Settings always show.',
}

/** The companion's words in the game's language `code` (`tr_tr`), English for one without. */
const RESOLVED = new Map<string, ResolvedCompanionWords>()

export function companionWords(code: string): ResolvedCompanionWords {
  const words = WORDS[code] ?? WORDS.en_us
  if (words.map.perf && words.map.baseLayer && words.support.policy && words.customize.appsShow)
    return words as ResolvedCompanionWords
  const key = WORDS[code] ? code : 'en_us'
  const cached = RESOLVED.get(key)
  if (cached) return cached
  const resolved: ResolvedCompanionWords = {
    ...words,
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
