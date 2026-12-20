import type { Strings } from '.'
import { strings as spain } from './es_es'

/** Latin American Spanish: the Spain text underneath, swapped only where usage really parts ways —
 * computadora, manejar, agregar, presionar territory, en vivo, clima and Configuración, Spotify's
 * playlist and Tus me gusta, and the simple past where Spain reaches for the perfect. */
export const strings: Strings = {
  ...spain,
  locale: 'es-419',
  turns: { ...spain.turns, 'u-turn': 'Da vuelta en U' },
  destinations: {
    ...spain.destinations,
    kinds: { ...spain.destinations.kinds, parking: 'Lugar de descanso' },
    nearby: { ...spain.destinations.nearby, parking: 'Lugares de descanso' },
    stopAdds: (distance, time) => `Parada agregada · +${distance}, +${time}`,
    notOnRoute: 'Parada agregada, aunque queda fuera de la ruta que trazó el juego',
    addStop: 'Agregar parada',
    done: { ...spain.destinations.done, addStop: 'Parada agregada' },
  },
  keyboard: { ...spain.keyboard, pausedWhileDriving: 'La escritura se pausa mientras manejas' },
  openMusicApp: 'Abre primero Apple Music, Spotify o YouTube Music en tu computadora.',
  youtube: {
    ...spain.youtube,
    chips: [
      { label: 'Camiones', query: 'camiones' },
      { label: 'Música', query: 'música' },
      { label: 'Podcasts', query: 'podcast' },
      { label: 'Videojuegos', query: 'videojuegos' },
      { label: 'En vivo', query: 'en vivo' },
    ],
    live: 'EN VIVO',
    finishOnPc: 'Completa el inicio de sesión en tu computadora: hay una ventana de Google abierta en el escritorio.',
  },
  spotify: {
    ...spain.spotify,
    finishOnPc: 'Completa el inicio de sesión en tu computadora: hay una ventana de Spotify abierta en el escritorio.',
    filters: { ...spain.spotify.filters, podcasts: 'Podcasts' },
    playlists: 'Playlists',
    podcasts: 'Podcasts y programas',
    kinds: { ...spain.spotify.kinds, playlist: 'Playlist', liked: 'Playlist', show: 'Podcast' },
    playingFrom: {
      ...spain.spotify.playingFrom,
      playlist: 'Desde la playlist',
      show: 'Desde el podcast',
    },
    failed: 'Eso no funcionó',
    addToLiked: 'Agregar a Tus me gusta',
    addToLibrary: 'Agregar a Tu biblioteca',
    added: 'Guardado en Tus me gusta.',
    removed: 'Retirado de Tus me gusta.',
    previewText:
      'Crea una cuenta gratuita para escuchar música y podcasts sin límite, con algunos anuncios. Sin tarjeta.',
    prompts: {
      ...spain.spotify.prompts,
      save: {
        title: 'Guardar en Tu biblioteca',
        text: 'Inicia sesión primero para guardar canciones, álbumes, playlists y artistas.',
      },
      playlist: {
        title: 'Crear una playlist',
        text: 'Inicia sesión primero para crear y compartir playlists.',
      },
    },
    firstPlaylist: {
      title: 'Crea tu primera playlist',
      text: 'Empezar lleva un momento',
      button: 'Crear playlist',
    },
    firstPodcasts: {
      title: 'Busca podcasts que merezcan la pena',
      text: 'Los episodios nuevos aparecerán aquí',
      button: 'Explorar podcasts',
    },
  },
  appleMusic: {
    ...spain.appleMusic,
    stations: 'Estaciones',
    noResultsHint: 'Prueba con otra búsqueda.',
    recentlyAdded: 'Agregado recientemente',
    kinds: { ...spain.appleMusic.kinds, station: 'Estación' },
    live: 'EN VIVO',
    favorited: 'Agregado a Favoritos',
    addToLibrary: 'Agregar a la biblioteca',
    added: 'Agregado a la biblioteca',
    finishOnPc:
      'Completa el inicio de sesión en tu computadora: hay una ventana de Apple Music abierta en el escritorio.',
    libraryPitch: { title: 'Tu biblioteca', text: 'Inicia sesión para ver todo lo que guardaste.' },
    promptFor: { ...spain.appleMusic.promptFor, library: 'Para agregar a tu biblioteca hay que iniciar sesión.' },
  },
  youtubeMusic: {
    ...spain.youtubeMusic,
    searchHint: 'Canciones, artistas o podcasts',
    video: 'Video',
    finishOnPc: 'Completa el inicio de sesión en tu computadora.',
    addToQueue: 'Agregar a la cola',
    addedToQueue: 'Agregada a la cola',
  },
  weatherApp: { ...spain.weatherApp, unavailable: 'El clima aparece cuando el juego está en marcha.' },
  apps: { ...spain.apps, weather: 'Clima', settings: 'Configuración' },
  safari: {
    ...spain.safari,
    searchOrEnter: 'Busca o ingresa una dirección web',
    notConnected: 'Tu computadora parece estar sin conexión, así que Safari no puede cargar esta página.',
    searchEngine: 'Motor de búsqueda',
  },
}
