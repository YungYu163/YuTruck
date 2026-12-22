// YestPlay 登入視窗橋接：在 Apple Music 登入視窗內運行（signin.rs 注入）。
// 登入本身是 Apple 網頁播放器自己的對話框；本視窗只為登入而開，因此對話框
// 會立即開啟（代按頁面自己的「登入」按鈕），頁面登入後（以 MusicKit 的說法
// 為準）便回報主機，除此之外不回報任何帳戶資料。
;(() => {
  if (location.hostname !== 'music.apple.com' || window.top !== window) return

  const notifyHost = (payload) => window.chrome?.webview?.postMessage(payload)
  let dialogAlreadyOpened = false

  function currentMusicKit() {
    try {
      return window.MusicKit?.getInstance?.() ?? null
    } catch {
      // MusicKit 尚未就緒。
      return null
    }
  }

  function checkSignInState() {
    const musicKit = currentMusicKit()
    if (musicKit?.isAuthorized) {
      notifyHost({ signedIn: true })
      return
    }
    // 頁面自己的「登入」按鈕一出現便代按一次（頁面重新載入時再按）。
    const signInButton = document.querySelector('button[data-testid="sign-in-button"]')
    if (signInButton && !dialogAlreadyOpened) {
      dialogAlreadyOpened = true
      signInButton.click()
    }
    setTimeout(checkSignInState, 500)
  }

  checkSignInState()
})()
