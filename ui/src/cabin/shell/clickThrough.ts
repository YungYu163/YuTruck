// 畫面切換期間的點擊轉交。
//
// 轉場動畫播放時，瀏覽器以快照呈現參與元素，版面本身雖已是新畫面，
// 點擊卻可能穿過動畫後落在空白的 body 上。為免最後一次按壓遺失，
// 這裡按新版面的實際位置找出被點中的按鈕，再把點擊交給它；
// 側邊欄位於上層，因此優先檢查側邊欄內的按鈕。

type ButtonList = HTMLButtonElement[]

/** 收集符合選擇器的全部按鈕，維持文件中的先後次序。 */
function buttonsMatching(selector: string): ButtonList {
  return [...document.querySelectorAll<HTMLButtonElement>(selector)]
}

/** 判斷座標是否落在按鈕範圍內；停用中的按鈕不算命中。 */
function hits(button: HTMLButtonElement, x: number, y: number): boolean {
  const box = button.getBoundingClientRect()
  return !button.disabled && x >= box.left && x <= box.right && y >= box.top && y <= box.bottom
}

/**
 * 依版面位置找出座標下的可用按鈕：
 * 先取側邊欄中第一個命中的，否則取主區域中最後一個命中的。
 */
export function buttonAt(x: number, y: number): HTMLButtonElement | null {
  const inSidebar = buttonsMatching('.sidebar button').find((button) => hits(button, x, y))
  if (inSidebar) return inSidebar
  const inMain = buttonsMatching('.carplay button').filter((button) => hits(button, x, y))
  return inMain.at(-1) ?? null
}

/** 點擊是否正落在轉場期間的空白處，因而需要轉交。 */
function needsRouting(event: MouseEvent): boolean {
  const root = document.documentElement
  if (!root.dataset.transition) return false
  return event.target === document.body || event.target === root
}

/**
 * 安裝轉場期間的點擊轉交處理器（擷取階段），
 * 回傳移除處理器的函數。
 */
export function routeClicksDuringTransitions(): () => void {
  const handle = (event: MouseEvent) => {
    if (!needsRouting(event)) return
    const target = buttonAt(event.clientX, event.clientY)
    if (!target) return
    event.stopPropagation()
    target.click()
  }
  window.addEventListener('click', handle, true)
  return () => window.removeEventListener('click', handle, true)
}
