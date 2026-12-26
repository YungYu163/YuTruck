import type { Words } from '.'
import { words as american } from './en_us'

/** British English: American English's words, with British punctuation where they differ (single quotes,
 * the full stop outside them). */
export const words: Words = {
  ...american,
  locale: 'en-GB',
  launch: {
    ...american.launch,
    steps: [
      {
        title: 'Launch the game',
        text: 'Choose OK when ‘Request to use advanced SDK features detected’ pops up — that prompt comes from YuTruck.',
      },
      american.launch.steps[1],
      american.launch.steps[2],
    ],
  },
}
