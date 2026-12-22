// YouTube 與 YouTube Music 的隱藏播放頁共用：在歐盟、英國與瑞士，YouTube 會先跳出
// consent.youtube.com 的 cookie 同意頁，但隱藏頁裏沒有人可以按。主機預先種下的 cookie
// 通常已令它不出現，偶爾仍會冒出來，這裏就代為按「全部拒絕」。
// 「全部拒絕」那張 form 的特徵與頁面語言無關：set_eom 為 true，而且不帶 set_ytc
// （即不儲存 YouTube 的 cookie）。同一次造訪只答一次：若 YouTube 再問，留待日誌察覺，
// 不在這裏無限重答。
;(() => {
  // 只處理同意頁本身的頂層視窗，嵌入的 iframe 一律不碰。
  if (location.hostname !== 'consent.youtube.com' || window.top !== window) return

  const answerRejectAll = () => {
    const rejectForm = [...document.forms].find(
      (form) => form.elements.namedItem('set_eom')?.value === 'true' && !form.elements.namedItem('set_ytc'),
    )
    if (!rejectForm) return
    try {
      if (sessionStorage.getItem('yestplay-consent')) return
      sessionStorage.setItem('yestplay-consent', '1')
    } catch {}
    rejectForm.submit()
  }

  // form 要等 DOM 建好才找得到；已建好就即時答。
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', answerRejectAll, { once: true })
  else answerRejectAll()
})()
