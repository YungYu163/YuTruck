import { describe, expect, it } from 'vitest'
import { barLayout, CIRCLE, framed, GAP, INNER } from './barLayout'

// 一條 1000px 闊的頂欄：左邊無按鈕，右邊佔 150px，分頁列 500px。
const sizes = { bar: 1000, start: 0, end: 150, tabs: 500 }

describe('音樂頂欄佈局', () => {
  it('兩側無阻礙時，分頁列與搜尋圓鈕整組置中', () => {
    const { tabs, search } = barLayout({ ...sizes, end: 0 }, false)
    const group = 500 + INNER + CIRCLE
    expect(tabs).toEqual({ left: (1000 - group) / 2, width: 500 })
    expect(search).toEqual({ left: tabs.left + 500 + INNER, width: CIRCLE })
  })

  it('置中會壓到兩側時讓開，左邊優先守住', () => {
    // 分頁列加闊後，置中會令搜尋圓鈕撞上右邊的登入鈕：
    // 整組向左退到剛好不撞為止。
    const { search } = barLayout({ ...sizes, tabs: 600 }, false)
    expect(search.left + search.width).toBe(1000 - 150 - GAP)
    // 窄欄加左邊返回鈕：空間不足時貼左邊界，絕不遮返回鈕，
    // 即使右邊因此被擠到。
    const narrow = barLayout({ bar: 700, start: 64, end: 150, tabs: 500 }, false)
    expect(narrow.tabs.left).toBe(64 + GAP)
  })

  it('過渡畫法：排在較大位置，平移加裁切到顯示位置', () => {
    const closed = barLayout(sizes, false)
    const open = barLayout(sizes, true)
    // 分頁列以展開寬度排版，顯示成左邊的圓鈕。
    expect(framed(closed.tabs, open.tabs)).toEqual({
      left: closed.tabs.left,
      width: closed.tabs.width,
      shift: open.tabs.left - closed.tabs.left,
      cut: closed.tabs.width - CIRCLE,
    })
    expect(framed(closed.tabs, closed.tabs)).toMatchObject({ shift: 0, cut: 0 })
    // 搜尋欄以展開寬度排版，顯示成未搜尋時的圓鈕。
    expect(framed(open.search, closed.search)).toMatchObject({
      left: open.search.left,
      shift: closed.search.left - open.search.left,
      cut: open.search.width - CIRCLE,
    })
  })

  it('搜尋中：分頁列縮成圓鈕，搜尋欄佔滿餘下空間', () => {
    const { tabs, search } = barLayout(sizes, true)
    expect(tabs).toEqual({ left: 0, width: CIRCLE })
    expect(search.left).toBe(CIRCLE + INNER)
    expect(search.left + search.width).toBe(1000 - 150 - GAP)
    // 有返回鈕時圓鈕要避開它。
    expect(barLayout({ ...sizes, start: 64 }, true).tabs.left).toBe(64 + GAP)
    // 輸入時右邊帳戶隱藏，搜尋欄一路伸到欄尾。
    const typing = barLayout({ ...sizes, end: 0 }, true)
    expect(typing.search.left + typing.search.width).toBe(1000)
  })
})
