import type { MusicPlayer } from './musicWithGame'

// 駕駛室同時只容許一個播放器出聲：任何一個在本機開始播放，
// 其餘正在本機播放的即時暫停，最新開始的那個繼續播。
// 在其他裝置上播放的（例如手機上的 Spotify）不受影響。
// 回傳停止監聽的函式。
export function oneAtATime(players: readonly MusicPlayer[]): () => void {
  const unsubscribes: (() => void)[] = []

  for (const player of players) {
    const unsubscribe = player.subscribe((started) => {
      if (!started) return
      for (const other of players) {
        if (other !== player && other.playingHere()) other.pauseHere()
      }
    })
    unsubscribes.push(unsubscribe)
  }

  return () => {
    for (const unsubscribe of unsubscribes) unsubscribe()
  }
}
