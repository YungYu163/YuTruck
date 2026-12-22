import { useEffect, useState } from 'react'
import { BUILT_IN_WALLPAPERS, customWallpaper, type Wallpaper } from '../../cabin/wallpapers'
import type { IconSet, IconStyle } from '../../shared/customize'
import { appIcon, type AppIconRole } from '../../shared/icons'
import {
  addIconSet,
  addWallpapers,
  customFile,
  FILES_BASE,
  onAdding,
  removeIconSet,
  removeWallpaper,
  type Added,
} from '../customize'
import { list } from '../onboarding/words'
import { Panel } from '../room/parts'
import { useWords } from '../room/room'
import { GLOW, useScreenAt } from '../room/screen'
import type { Settings } from '../useSettings'
import { sortedToggleableApps, type ToggleableApp } from '../../shared/appShow'
import type { PageProps } from './page'
import type { ResolvedCompanionWords } from './words'
import './Customize.css'

/**
 * YestPlay companion 重寫（第 2 批最後一頁）：自訂外觀。
 *
 * 兩張卡：桌布與 App 圖示。行為與原頁逐項一致：
 * - 桌布網格先內置、後玩家自加，最後一格加入圖片；
 *   另有從資料夾加入。選中即寫入 look.wallpaper 設定保存，
 *   預覽螢幕與駕駛室即時跟隨（Companion 與 look 設定負責）。
 * - 圖示集先 YestPlay 內置、後玩家自加，每集顯示圖示條；
 *   缺少的圖示沿用內置並淡化。從資料夾或 .zip 加入。
 * - 圖示外觀自動／淺色／深色分段選擇，寫入 look.iconStyle；
 *   預覽螢幕偏深，自動在此顯示深色圖示（原頁判定保留）。
 * - 加入期間：選擇器開啟時鎖住加入格，檔案複製檢查開始後
 *   （onAdding 事件）對應入口顯示轉圈；完成後在該分區下方
 *   顯示加入報告（成功名單與逐檔失敗原因），並重新列出自訂內容。
 * - 移除只出現在玩家自加的桌布與圖示集，hover／聚焦才顯示，
 *   按下即移除、清掉舊報告並重新列出；不加確認步驟。
 * - 文案全用語言系統既有鍵 cw.customize，43 種語言自動跟隨，
 *   本頁不新增任何文案。customize.ts 邏輯不動。
 */

const STYLE_CHOICES: IconStyle[] = ['auto', 'light', 'dark']

/** 加入入口的四種來源，決定報告顯示在哪個分區下方。 */
type AddSource = 'wallpaperFiles' | 'wallpaperFolder' | 'iconFolder' | 'iconZip'

/** 圖示集預覽條的 App 次序（與主畫面相同），連同檔案命名用的名稱。 */
const ICON_SLOTS: { role: AppIconRole; file: string }[] = [
  { role: 'maps', file: 'maps' },
  { role: 'music', file: 'music' },
  { role: 'spotify', file: 'spotify' },
  { role: 'podcasts', file: 'podcasts' },
  { role: 'settings', file: 'settings' },
  { role: 'reefer', file: 'reefer' },
  { role: 'youtube', file: 'youtube' },
  { role: 'youtubeMusic', file: 'youtube-music' },
]

export function Customize({ cw, settings, custom, refreshCustom }: PageProps) {
  const w = cw.customize
  const words = useWords()
  const [report, setReport] = useState<{ section: 'wallpapers' | 'icons'; result: Added } | null>(null)
  const [busySource, setBusySource] = useState<AddSource | null>(null)
  const [copying, setCopying] = useState(false)

  useEffect(() => onAdding(() => setCopying(true)), [])
  useScreenAt('home', GLOW.home, null)

  const look = settings.settings?.look
  const saveLook = (change: Partial<Settings['look']>) => {
    const current = settings.settings
    if (current) void settings.update({ ...current, look: { ...current.look, ...change } })
  }

  const runAdd = async (source: AddSource, action: () => Promise<Added | null>) => {
    if (busySource) return
    setBusySource(source)
    setCopying(false)
    try {
      const result = await action()
      if (result) {
        setReport({
          section: source === 'wallpaperFiles' || source === 'wallpaperFolder' ? 'wallpapers' : 'icons',
          result,
        })
        refreshCustom()
      }
    } catch (error) {
      console.error('Adding failed', error)
    } finally {
      setBusySource(null)
      setCopying(false)
    }
  }
  const spinning = (source: AddSource) => busySource === source && copying

  const runRemove = async (action: Promise<void>) => {
    setReport(null)
    await action.catch((error: unknown) => console.error('Removing failed', error))
    refreshCustom()
  }

  const shownLook: 'light' | 'dark' = look?.iconStyle === 'light' ? 'light' : 'dark'
  const appsShown = settings.settings?.apps
  const toggleApp = (app: ToggleableApp, on: boolean) => {
    const current = settings.settings
    if (current) void settings.update({ ...current, apps: { ...current.apps, [app]: on } })
  }
  const APP_LABELS: Record<ToggleableApp, string> = {
    music: 'Music',
    spotify: 'Spotify',
    youtube: 'YouTube',
    youtubeMusic: 'YouTube Music',
  }
  const wallpapers = [
    ...BUILT_IN_WALLPAPERS,
    ...(custom?.wallpapers ?? []).map((entry) => customWallpaper(entry, FILES_BASE)),
  ]
  const activeWallpaper = look?.wallpaper ?? wallpapers[0]?.id
  const fileNames = list(
    words,
    ICON_SLOTS.map((slot) => slot.file),
  )

  return (
    <Panel place="page" title={w.title} sub={w.sub}>
      <div className="cp-customize">
        <section className="cp-customize-card" aria-label={w.appsShow.title}>
          <h2 className="cp-customize-heading">{w.appsShow.title}</h2>
          <p className="cp-customize-note">{w.appsShow.note}</p>
          {sortedToggleableApps(appsShown).map((app) => (
            <div key={app} className="cp-customize-app-row" data-on={appsShown?.[app] !== false || undefined}>
              <span>{APP_LABELS[app]}</span>
              <button
                type="button"
                role="switch"
                aria-checked={appsShown?.[app] !== false}
                aria-label={APP_LABELS[app]}
                className="cp-customize-switch"
                data-on={appsShown?.[app] !== false || undefined}
                disabled={!appsShown}
                onClick={() => toggleApp(app, appsShown?.[app] === false)}
              >
                <span />
              </button>
            </div>
          ))}
        </section>
        <section className="cp-customize-card" aria-label={w.wallpapers}>
          <h2 className="cp-customize-heading">{w.wallpapers}</h2>
          <div className="cp-customize-grid">
            {wallpapers.map((wallpaper) => (
              <WallpaperChoice
                key={wallpaper.id}
                wallpaper={wallpaper}
                active={wallpaper.id === activeWallpaper}
                cw={cw}
                pick={() => saveLook({ wallpaper: wallpaper.id })}
                remove={
                  wallpaper.id.startsWith('custom:') ? () => void runRemove(removeWallpaper(wallpaper.id)) : undefined
                }
              />
            ))}
            <button
              type="button"
              className="cp-customize-add-tile"
              disabled={busySource !== null}
              aria-busy={spinning('wallpaperFiles')}
              onClick={() => void runAdd('wallpaperFiles', () => addWallpapers(false, w.pickWallpapers, w.images))}
            >
              {spinning('wallpaperFiles') ? (
                <span className="cp-customize-spinner" aria-hidden="true" />
              ) : (
                <span className="cp-customize-plus" aria-hidden="true">
                  +
                </span>
              )}
              <span>{w.add}</span>
            </button>
          </div>
          <ActionRow
            label={w.addFolder}
            busy={spinning('wallpaperFolder')}
            act={() => void runAdd('wallpaperFolder', () => addWallpapers(true, w.pickWallpaperFolder, w.images))}
          />
        </section>
        {report?.section === 'wallpapers' && <ReportCard result={report.result} cw={cw} />}
        <p className="cp-customize-note">{w.wallpapersNote}</p>

        <section className="cp-customize-card" aria-label={w.icons}>
          <h2 className="cp-customize-heading">{w.icons}</h2>
          <div className="cp-customize-sets">
            <IconSetChoice
              name={w.yestplay}
              set={null}
              active={!look?.iconSet}
              shownLook={shownLook}
              cw={cw}
              pick={() => saveLook({ iconSet: null })}
            />
            {(custom?.iconSets ?? []).map((set) => (
              <IconSetChoice
                key={set.name}
                name={set.name}
                set={set}
                active={look?.iconSet === set.name}
                shownLook={shownLook}
                cw={cw}
                pick={() => saveLook({ iconSet: set.name })}
                remove={() => void runRemove(removeIconSet(set.name))}
              />
            ))}
          </div>
          <ActionRow
            label={w.addFolder}
            busy={spinning('iconFolder')}
            act={() => void runAdd('iconFolder', () => addIconSet(false, w.pickFolder, w.zips))}
          />
          <ActionRow
            label={w.addZip}
            busy={spinning('iconZip')}
            act={() => void runAdd('iconZip', () => addIconSet(true, w.pickZip, w.zips))}
          />
        </section>
        {report?.section === 'icons' && <ReportCard result={report.result} cw={cw} />}

        <div className="cp-customize-style" role="radiogroup" aria-label={w.style.title}>
          <span className="cp-customize-style-title">{w.style.title}</span>
          <span className="cp-customize-segments">
            {STYLE_CHOICES.map((style) => (
              <button
                key={style}
                type="button"
                role="radio"
                aria-checked={(look?.iconStyle ?? 'auto') === style}
                onClick={() => saveLook({ iconStyle: style })}
              >
                {w.style[style]}
              </button>
            ))}
          </span>
        </div>
        <p className="cp-customize-note">
          {w.iconsNote.replace('{names}', fileNames)} {w.looksNote}
        </p>
      </div>
    </Panel>
  )
}

/** 一張桌布格：縮圖、名稱、淺深配對標記；自加的可移除。 */
function WallpaperChoice({
  wallpaper,
  active,
  cw,
  pick,
  remove,
}: {
  wallpaper: Wallpaper
  active: boolean
  cw: ResolvedCompanionWords
  pick(): void
  remove?: () => void
}) {
  const paired = Boolean(
    wallpaper.variants.dark && wallpaper.variants.light && wallpaper.variants.dark !== wallpaper.variants.light,
  )
  return (
    <div className="cp-customize-tile" data-active={active || undefined}>
      <button type="button" className="cp-customize-tile-pick" aria-pressed={active} onClick={pick}>
        <span className="cp-customize-thumb">
          <img src={wallpaper.variants.dark ?? wallpaper.variants.light} alt="" loading="lazy" />
          {active && (
            <span className="cp-customize-check" aria-hidden="true">
              <CheckGlyph />
            </span>
          )}
        </span>
        <span className="cp-customize-tile-name" title={wallpaper.name}>
          {wallpaper.name}
        </span>
        {paired && <span className="cp-customize-tile-pair">{cw.customize.pair}</span>}
      </button>
      {remove && (
        <button
          type="button"
          className="cp-customize-remove"
          aria-label={`${cw.customize.remove} ${wallpaper.name}`}
          onClick={remove}
        >
          <CrossGlyph />
        </button>
      )}
    </div>
  )
}

/** 一套圖示：名稱、已加入數目、圖示條（缺少的沿用內置並淡化）、選中勾；自加的可移除。 */
function IconSetChoice({
  name,
  set,
  active,
  shownLook,
  cw,
  pick,
  remove,
}: {
  name: string
  set: IconSet | null
  active: boolean
  shownLook: 'light' | 'dark'
  cw: ResolvedCompanionWords
  pick(): void
  remove?: () => void
}) {
  return (
    <div className="cp-customize-set" data-active={active || undefined}>
      <button type="button" className="cp-customize-set-pick" aria-pressed={active} onClick={pick}>
        <span className="cp-customize-set-text">
          <span className="cp-customize-set-head">
            <b title={name}>{name}</b>
            {set && <span>{cw.customize.iconCount.replace('{n}', String(Object.keys(set.icons).length))}</span>}
          </span>
          <span className="cp-customize-strip" aria-hidden="true">
            {ICON_SLOTS.map((slot) => {
              const own = set?.icons[slot.role]?.[shownLook]
              return (
                <span key={slot.role} className="cp-customize-strip-slot">
                  <img
                    src={own ? customFile(own) : appIcon(slot.role, shownLook)}
                    alt=""
                    data-fallback={set && !own ? true : undefined}
                  />
                </span>
              )
            })}
          </span>
        </span>
        <span className="cp-customize-set-check" aria-hidden="true">
          {active && <CheckGlyph />}
        </span>
      </button>
      {remove && (
        <button
          type="button"
          className="cp-customize-remove cp-customize-remove-set"
          aria-label={`${cw.customize.remove} ${name}`}
          onClick={remove}
        >
          <CrossGlyph />
        </button>
      )}
    </div>
  )
}

/** 卡片底部的加入入口行：文字加箭頭，複製檢查期間換轉圈。 */
function ActionRow({ label, busy, act }: { label: string; busy: boolean; act(): void }) {
  return (
    <button type="button" className="cp-customize-action" aria-busy={busy} onClick={act}>
      <span>{label}</span>
      {busy ? (
        <span className="cp-customize-spinner cp-customize-spinner-small" aria-hidden="true" />
      ) : (
        <span className="cp-customize-chevron" aria-hidden="true">
          ›
        </span>
      )}
    </button>
  )
}

/** 加入報告：成功加入的名單，或未有加入；逐檔列出被略過的檔案與原因。 */
function ReportCard({ result, cw }: { result: Added; cw: ResolvedCompanionWords }) {
  const words = useWords()
  const w = cw.customize
  return (
    <div className="cp-customize-report" data-tone={result.added.length ? 'calm' : 'bad'} aria-live="polite">
      <b>{result.added.length ? w.added.replace('{names}', list(words, result.added)) : w.nothingAdded}</b>
      {result.problems.map((problem) => (
        <span key={problem.file} className="cp-customize-problem">
          {problem.file}: {w.problems[problem.reason]}
        </span>
      ))}
    </div>
  )
}

function CheckGlyph() {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.8"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M5 12.5l4.5 4.5L19 7.5" />
    </svg>
  )
}

function CrossGlyph() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round">
      <path d="M8 8l8 8M16 8l-8 8" />
    </svg>
  )
}
