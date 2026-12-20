import type { Words } from '.'
import { words as polish } from './pl_pl'

/**
 * Silesian rides on the Polish text for now, as elsewhere: its readers read Polish, and guessed
 * Silesian would serve them worse than honest Polish until a native speaker can write it. Where the
 * game itself is quoted, its own Silesian wording stays, so the screen matches what the player sees.
 * Polish plural rules, as Intl has none for Silesian.
 */
export const words: Words = {
  ...polish,
  install: {
    ...polish.install,
    sub: 'Mała wtyczka trafia do Twojej gry i wczytuje ekrany YestPlay w kabinie przy każdej jeździe — w menu „Mynedżer modōw” nie trzeba niczego włączać. Nic należącego do samej gry nie jest zmieniane, a usunięcie YestPlay wycofuje wszystko.',
  },
  launch: {
    ...polish.launch,
    steps: [
      {
        title: polish.launch.steps[0].title,
        text: 'Wybierz „Ok”, gdy pojawi się komunikat „Wykrytŏ prōbã skorzistaniŏ ze zaawansowanych nŏczyniōw deweloperskich.” — ten komunikat pochodzi od YestPlay.',
      },
      polish.launch.steps[1],
      polish.launch.steps[2],
    ],
  },
}
