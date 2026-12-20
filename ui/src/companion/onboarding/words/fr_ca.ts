import type { Words } from '.'
import { words as france } from './fr_fr'

/** Canadian French over the France text: plugiciel where France says plug-in, a game that roule,
 * and a dossier personnalisé. */
export const words: Words = {
  ...france,
  locale: 'fr-CA',
  summary: { ...france.summary, chosen: 'Dossier personnalisé' },
  install: {
    ...france.install,
    sub: 'Un petit plugiciel entre dans votre jeu et charge les écrans de cabine YestPlay chaque fois que vous conduisez : rien à activer dans le Gestionnaire de mods. Rien du jeu lui-même n’est modifié, et désinstaller YestPlay retire tout.',
    plugin: 'Plugiciel',
    banners: {
      ...france.install.banners,
      inUse: { title: 'Fermez le jeu', text: 'Le plugiciel est occupé' },
    },
    closeToInstall: {
      title: 'Fermez d’abord le jeu.',
      text: 'L’installation ne peut pas avancer pendant que le jeu roule.',
    },
    inUse: {
      title: 'Fermez d’abord le jeu.',
      text: 'Le fichier du plugiciel est en cours d’utilisation, impossible de le remplacer tant que le jeu roule.',
    },
    needsAdministrator: {
      title: 'L’autorisation d’administrateur est requise.',
      text: 'Votre jeu se trouve dans un dossier protégé. Windows demandera une fois, uniquement pour copier le plugiciel : choisissez Oui.',
    },
    declined: {
      title: 'L’autorisation a été refusée.',
      text: 'Sans elle, le plugiciel reste dehors. Réessayez et choisissez Oui.',
    },
    pluginFailed: 'L’installation du plugiciel a échoué.',
    noPlugin: 'Le plugiciel est absent de cette copie de YestPlay. Réinstaller YestPlay devrait régler cela.',
  },
}
