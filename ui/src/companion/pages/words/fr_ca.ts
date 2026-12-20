import type { CompanionWords } from '.'
import { words as france } from './fr_fr'

/** Canadian French over the France text: plugiciel wherever France says plug-in. */
export const words: CompanionWords = {
  ...france,
  setup: {
    ...france.setup,
    plugin: 'Plugiciel',
    checking: { title: 'Vérification de votre jeu', text: 'Version, plugiciel et mods en un coup d’œil' },
  },
  uninstall: {
    ...france.uninstall,
    steps: { ...france.uninstall.steps, plugin: 'Retrait du plugiciel' },
  },
  about: { ...france.about, log: 'Journal du plugiciel' },
  update: {
    ...france.update,
    finish: {
      ...france.update.finish,
      text: 'Le nouveau plugiciel entre maintenant dans votre jeu. Windows demandera l’autorisation, comme à l’installation.',
    },
  },
}
