import { SunGlyph } from '../apps/settings/glyphs'
import { VolumeGlyph } from '../apps/spotify/glyphs'
import { useVolumeHud } from './volumeShown'
import './volumeHud.css'

/** 指示條：以百分比寬度呈現目前的量值。 */
function LevelBar({ level }: { level: number }) {
  return (
    <div className="volume-hud-bar">
      <i style={{ width: `${Math.round(level * 100)}%` }} />
    </div>
  )
}

/**
 * 音量指示，仿 CarPlay 在方向盤按鈕改變音量時的呈現：畫面頂部的玻璃膠囊，內有喇叭圖標與
 * 量值條，每次改變後短暫顯示（apps/keybinds.ts、volumeShown.ts）。螢幕亮度亦以同一方式
 * 顯示，只是圖標換成太陽（車主 2026-11-13：亮度按鍵的提示與音量一致）。
 */
export function VolumeHud() {
  const { kind, level, shown } = useVolumeHud()
  return (
    <div className={shown ? 'volume-hud shown' : 'volume-hud'} aria-hidden={!shown}>
      <div className="volume-hud-pill glass">
        {kind === 'brightness' ? <SunGlyph large /> : <VolumeGlyph volume={level} />}
        <LevelBar level={level} />
      </div>
    </div>
  )
}
