import { useEffect } from 'react'
import { command, useYouTube } from '../apps/youtube/youtube'
import { playOrPause, useSpotifySource } from '../apps/spotify/spotify'
import { playOrPause as playOrPauseAppleMusic, useAppleMusicSource } from '../apps/music/appleMusic'
import { playOrPause as playOrPauseYouTubeMusic, useYouTubeMusicSource } from '../apps/youtubeMusic/youtubeMusic'
import { type NowPlayingSource, shownSource } from './nowPlaying'

/**
 * The source most recently heard playing. Kept outside React so it survives
 * the screens that display Now Playing mounting and unmounting; the pure
 * selection rule in `nowPlaying.ts` uses it to avoid flickering to a paused
 * video between songs.
 */
let lastHeardPlaying: NowPlayingSource | null = null

/**
 * Resolve which player Now Playing presents, alongside every player's raw
 * state so each screen (the dashboard widget, the equalizer track row) can
 * draw the winner in its own way.
 */
export function useNowPlaying() {
  const spotify = useSpotifySource()
  const appleMusic = useAppleMusicSource()
  const youtubeMusic = useYouTubeMusicSource()
  const video = useYouTube((store) => store.current)
  const videoIsPlaying = useYouTube((store) => store.state?.state === 1 && store.state.video === store.current?.video)

  const playing: Record<NowPlayingSource, boolean> = {
    video: video !== null && videoIsPlaying,
    spotify: spotify?.source.status === 'playing',
    appleMusic: appleMusic?.source.status === 'playing',
    youtubeMusic: youtubeMusic?.source.status === 'playing',
  }
  const has: Record<NowPlayingSource, boolean> = {
    video: video !== null,
    spotify: Boolean(spotify),
    appleMusic: Boolean(appleMusic),
    youtubeMusic: Boolean(youtubeMusic),
  }

  const showing = shownSource(playing, has, lastHeardPlaying)
  const showingPlays = showing !== null && playing[showing]
  useEffect(() => {
    if (showing !== null && showingPlays) lastHeardPlaying = showing
  }, [showing, showingPlays])

  return { showing, playing, spotify, appleMusic, youtubeMusic, video }
}

/** One track row: title, artist/channel, cover art, and its transport toggle. */
interface NowPlayingTrack {
  title: string
  by: string
  artwork: string | null
  playing: boolean
  playPause: (() => void) | null
}

/** Shape shared by the three music players, as far as a track row cares. */
interface MusicPlayer {
  source: { title: string; artist: string; controls: { playPause: boolean } }
  artwork: string | null
}

function musicTrack(player: MusicPlayer, toggle: () => void, isPlaying: boolean): NowPlayingTrack {
  return {
    title: player.source.title,
    by: player.source.artist,
    artwork: player.artwork,
    playing: isPlaying,
    playPause: player.source.controls.playPause ? toggle : null,
  }
}

/**
 * The presented track flattened into a single list row, or `null` when
 * nothing is available to show. The toggle is `null` for players that do
 * not currently allow play/pause control.
 */
export function useNowPlayingTrack(): NowPlayingTrack | null {
  const { showing, playing, spotify, appleMusic, youtubeMusic, video } = useNowPlaying()

  if (showing === 'video') {
    if (!video) return null
    return {
      title: video.title,
      by: video.channel,
      artwork: video.thumbnail,
      playing: playing.video,
      playPause: () => command({ action: playing.video ? 'pause' : 'play' }),
    }
  }
  if (showing === 'spotify') return spotify ? musicTrack(spotify, playOrPause, playing.spotify) : null
  if (showing === 'appleMusic') {
    return appleMusic ? musicTrack(appleMusic, playOrPauseAppleMusic, playing.appleMusic) : null
  }
  if (showing === 'youtubeMusic') {
    return youtubeMusic ? musicTrack(youtubeMusic, playOrPauseYouTubeMusic, playing.youtubeMusic) : null
  }
  return null
}
