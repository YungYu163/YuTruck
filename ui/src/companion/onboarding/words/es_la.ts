import type { Words } from '.'
import { words as spain } from './es_es'

/** Latin American Spanish over the Spain text: computadora instead of PC, mouse, presionar, and
 * Spotify's playlists. Everything else is inherited as written. */
export const words: Words = {
  ...spain,
  locale: 'es-419',
  game: {
    ...spain.game,
    found: 'Encontrado: tu juego está instalado en esta computadora.',
    foundBoth: 'Los dos juegos están en esta computadora, así que YestPlay configurará cada uno.',
  },
  controls: {
    ...spain.controls,
    title: 'Mantén presionada una tecla, toma la pantalla',
    sub: 'Mantén presionada esta tecla y el mouse maneja la pantalla de la cabina. Suéltala y mirar alrededor de la cabina vuelve a funcionar como siempre.',
    keys: {
      leftAlt: 'Alt izquierda',
      rightCtrl: 'Ctrl derecha',
      mouseBack: 'Botón atrás del mouse',
      mouseForward: 'Botón adelante del mouse',
    },
  },
  spotify: {
    ...spain.spotify,
    sub: 'Totalmente opcional. Al iniciar sesión, Spotify suena en la pantalla de la cabina, con tus playlists y tu biblioteca. Spotify gestiona el inicio en su propia ventana; tus datos de cuenta nunca llegan a YestPlay.',
  },
  launch: {
    ...spain.launch,
    steps: [
      spain.launch.steps[0],
      spain.launch.steps[1],
      {
        title: 'A rodar',
        text: 'Mantén presionada tu tecla elegida cuando la pantalla de la cabina necesite tu mouse; suéltala para mirar alrededor. ¡Buen viaje!',
      },
    ],
  },
}
