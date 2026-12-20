import type { CompanionWords } from '.'
import { words as polish } from './pl_pl'

/** Silesian rides on the Polish text for now, as in onboarding, keeping the game's own Silesian
 * name for its Mod Manager so it matches what the player sees there. */
export const words: CompanionWords = {
  ...polish,
  uninstall: {
    ...polish.uninstall,
    profilesFailed:
      'Nie zaktualizowano profili gracza: {n}. Nadal widnieje w nich YestPlay — usuń go tam w menu „Mynedżer modōw”.',
  },
}
