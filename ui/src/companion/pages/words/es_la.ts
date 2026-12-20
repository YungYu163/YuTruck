import type { CompanionWords } from '.'
import { words as spain } from './es_es'

/** Latin American Spanish over the Spain text: computadora, mouse, presionar, agregar, videos,
 * en vivo, clima and autobús where Spain parts ways. The brand block is inherited whole. */
export const words: CompanionWords = {
  ...spain,
  screen: {
    ...spain.screen,
    subs: {
      ...spain.screen.subs,
      stopped: 'El motor de YestPlay se detuvo: los detalles están en Acerca de.',
    },
    gpuNote:
      '¿La pantalla de la cabina se traba? Prueba otra tarjeta gráfica: YestPlay se reiniciará en la que elijas.',
    coachSpeakers: 'Altavoces del autobús',
    coachNote:
      'Altavoces de pasajeros en este autobús: {n}. Todos suenan a la vez, y un procesador más lento puede trabar el juego mientras tanto.',
    coachNoteAny:
      'En un autobús, todos los altavoces de los pasajeros suenan a la vez, lo que puede trabar el juego con un procesador más lento.',
    elevated: {
      ...spain.screen.elevated,
      text: 'En ese modo, YestPlay no puede leer la ruta, la guía ni el clima. Vuelve a abrir el juego de la forma normal, sin permisos de administrador.',
    },
  },
  controls: {
    ...spain.controls,
    sub: 'Mantén presionada la tecla y tu mouse maneja la pantalla de la cabina. Suéltala y mirar alrededor de la cabina con el mouse vuelve a funcionar como siempre.',
    key: 'Mantener presionada para controlar la pantalla',
    keyToggle: 'Presionar para controlar la pantalla',
    toggle: 'Presionar en vez de mantener',
    toggleDetail:
      'Presiona {key} una vez para controlar la pantalla; presiónala otra vez para volver a mirar alrededor de la cabina.',
    pressKey: 'Presiona una tecla…',
    keybindsNote:
      'Elige una asignación y presiona la tecla que quieras para ella. Mantén {key} mientras presionas para que solo esté activa al controlar la pantalla. Presiona Esc para cancelar.',
  },
  accounts: {
    ...spain.accounts,
    sub: 'Inicia sesión para que tus propias bibliotecas de música y videos aparezcan en la pantalla de la cabina. Cada servicio abre su propia ventana de inicio, así que tus credenciales nunca pasan por YestPlay.',
  },
  tutorial: {
    ...spain.tutorial,
    hold: {
      title: 'Mantén presionada {key}',
      sub: 'Mientras esa tecla esté presionada en la cabina, la pantalla es tuya. Pruébalo.',
      banner: { title: 'Mantén presionada {key}', text: 'Para controlar la pantalla' },
    },
    open: {
      title: 'Abre cualquier app',
      sub: 'Sigue manteniendo: tu mouse ya está en la pantalla de la cabina.',
      banner: { title: 'Tu mouse está en la pantalla', text: 'Abre cualquier app' },
    },
    letGo: {
      ...spain.tutorial.letGo,
      sub: 'Al soltarla, tu mouse vuelve a mirar alrededor de la cabina. La dirección con el teclado sigue funcionando en todo momento.',
    },
    holdAgain: { title: 'Mantén presionada {key}', text: 'Para controlar la pantalla' },
    tour: {
      ...spain.tutorial.tour,
      controls: 'Ajusta la tecla que mantienes presionada y la velocidad del puntero.',
    },
  },
  uninstall: {
    ...spain.uninstall,
    text: 'Esto retira YestPlay del juego y de tus perfiles de jugador, y luego lo elimina de esta computadora junto con inicios de sesión y registros.',
    steps: { ...spain.uninstall.steps, data: 'Eliminando YestPlay de esta computadora' },
  },
  about: {
    ...spain.about,
    sub: 'Lecturas en vivo de YestPlay y del juego, útiles cuando algo no se comporta.',
  },
  customize: {
    ...spain.customize,
    add: 'Agregar',
    wallpapersNote:
      'Cualquier imagen sirve. Para que un fondo siga los modos claro y oscuro, deja una copia oscura junto a él con .dark agregado al nombre: por ejemplo, puerto.jpg junto a puerto.dark.jpg. Agregar cualquiera de los dos trae ambos.',
    addFolder: 'Agregar desde carpeta',
    addZip: 'Agregar desde .zip',
    looksNote:
      'Para iconos que sigan los modos claro y oscuro, agrega una versión .dark junto al original: por ejemplo, nav.dark.png junto a nav.png.',
    added: 'Agregado: {names}',
    nothingAdded: 'No se agregó nada.',
  },
}
