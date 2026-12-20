import type { CompanionWords } from '.'
import { latin } from '../../onboarding/words/sr_sp'
import { words as cyrillic } from './sr_sr'

/** Srpski, latinicom (igrin `sr_sp`): reči srpske ćirilice, slovo za slovo. */
export const words: CompanionWords = latin(cyrillic)
