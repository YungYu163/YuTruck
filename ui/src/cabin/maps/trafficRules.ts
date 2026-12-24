/**
 * 歐洲各國交通規則表（Yu 2026-12-25 建議：把規則寫進車機，
 * 導航判定順逆才有依據，不靠逐案幾何猜測）。
 *
 * 來源：各國道路交通法規公開常識與 SCS 官方遊戲地圖國家範圍；
 * 行駛側為國際公認事實（英國、愛爾蘭靠左，歐洲大陸靠右）。
 * 紅綠燈位置慣例與圓環方向為一般慣例描述，不作硬性剔除依據，
 * 只校準偏移守衛符號與顯示側別。未抄任何競品資料。
 */

export type DrivingSide = 'left' | 'right'

export interface CountryTrafficRules {
  /** 國家代碼（ISO 3166-1 alpha-2）。 */
  code: string
  /** 行駛側：靠左或靠右。 */
  drivingSide: DrivingSide
  /** 紅綠燈常見位置：路口前行車側、對面、或兩者。 */
  signalPosition: 'near-side' | 'far-side' | 'both'
  /** 圓環行駛方向（俯視）：靠右國家逆時針、靠左國家順時針。 */
  roundabout: 'counterclockwise' | 'clockwise'
  /** 無標誌路口優先慣例：右方優先為歐洲大陸主流。 */
  priority: 'right-hand' | 'signed'
}

/** ETS2（含 DLC）覆蓋國家。靠左只有英國與愛爾蘭。 */
export const ETS2_COUNTRY_RULES: readonly CountryTrafficRules[] = [
  { code: 'GB', drivingSide: 'left', signalPosition: 'near-side', roundabout: 'clockwise', priority: 'signed' },
  { code: 'IE', drivingSide: 'left', signalPosition: 'near-side', roundabout: 'clockwise', priority: 'signed' },
  { code: 'SE', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'NO', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'DK', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'FI', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'EE', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'LV', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'LT', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'DE', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'NL', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'BE', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'LU', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'FR', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'ES', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'PT', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'IT', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'CH', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'AT', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'CZ', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'SK', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'PL', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'HU', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'SI', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'HR', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'RS', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'BA', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'ME', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'MK', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'AL', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'BG', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'RO', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'GR', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'TR', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'RU', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'BY', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
  { code: 'UA', drivingSide: 'right', signalPosition: 'both', roundabout: 'counterclockwise', priority: 'right-hand' },
]

const BY_CODE = new Map(ETS2_COUNTRY_RULES.map((rules) => [rules.code, rules]))

/** 查國家規則；未知代碼回 null，呼叫方退回現行邏輯。 */
export function trafficRulesOf(code: string): CountryTrafficRules | null {
  return BY_CODE.get(code.toUpperCase()) ?? null
}

/**
 * 該行駛側下 laneOffset 的預期符號：靠右停車線在道路中心右側
 * 為正，靠左為負（與數據層符號約定一致）。
 */
export function expectedLaneOffsetSign(side: DrivingSide): 1 | -1 {
  return side === 'right' ? 1 : -1
}

/**
 * 由一批燈的 laneOffset 符號推斷所在地區行駛側：地圖數據未帶
 * 國家欄位時，以多數符號為準（單顆異常偏移不翻轉整區判定）。
 * 有效樣本不足回 null，呼叫方退回逐顆符號的現行邏輯。
 */
export function inferDrivingSide(offsets: readonly (number | null | undefined)[]): DrivingSide | null {
  let positive = 0
  let negative = 0
  for (const offset of offsets) {
    if (typeof offset !== 'number' || !Number.isFinite(offset)) continue
    if (offset >= 1 && offset <= 6) positive++
    else if (offset <= -1 && offset >= -6) negative++
  }
  if (positive + negative < 5) return null
  if (positive >= negative * 3) return 'right'
  if (negative >= positive * 3) return 'left'
  return null
}
