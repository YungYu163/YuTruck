import type { Strings } from '.'
import { strings as polish } from './pl_pl'

/** Silesian rides on the Polish text for now: its readers read Polish, and guessed Silesian would
 * serve them worse than honest Polish until a native speaker can write it. Polish dates and numbers. */
export const strings: Strings = { ...polish, locale: 'pl-PL' }
