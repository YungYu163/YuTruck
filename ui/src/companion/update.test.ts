import { describe, expect, it, vi } from 'vitest'
import { noteLines } from './update'

// The app's line isn't there in a test (bridge.ts reads the page's address as it loads).
vi.mock('./bridge', () => ({ call: vi.fn(), on: vi.fn() }))

describe('noteLines', () => {
  it('takes the changelog’s list items, without their Markdown', () => {
    const notes = ['- Song lyrics on Now Playing.', '* **Fixed:** the map’s `zoom` on roundabouts.'].join('\n')
    expect(noteLines(notes)).toEqual(['Song lyrics on Now Playing.', 'Fixed: the map’s zoom on roundabouts.'])
  })

  it('leaves out what isn’t a list item: headings, blank lines, text between', () => {
    const notes = [
      '### Added',
      '',
      '- Song lyrics.',
      'Thanks to everyone who tried it.',
      '  - Indented, still one.',
    ].join('\r\n')
    expect(noteLines(notes)).toEqual(['Song lyrics.', 'Indented, still one.'])
  })

  it('joins an item the changelog wraps onto indented lines', () => {
    const notes = [
      '- With map mods, the route follows the mod’s own junctions and the',
      '  Maps app gives its turns there.',
      '- One line.',
    ].join('\r\n')
    expect(noteLines(notes)).toEqual([
      'With map mods, the route follows the mod’s own junctions and the Maps app gives its turns there.',
      'One line.',
    ])
  })

  it('has nothing for notes without a list', () => {
    expect(noteLines('')).toEqual([])
    expect(noteLines('First release.')).toEqual([])
  })
})

import { compareForkVersions, isNewerForkVersion } from './update'

describe('fork version comparison', () => {
  it('orders fork revisions', () => {
    expect(compareForkVersions('2.4.1-yux2004.2', '2.4.1-yux2004.1')).toBeGreaterThan(0)
    expect(isNewerForkVersion('2.4.2-yux2004.1', '2.4.1-yux2004.9')).toBe(true)
    expect(isNewerForkVersion('2.4.1-yux2004.1', '2.4.1-yux2004.1')).toBe(false)
    expect(isNewerForkVersion('2.4.1', '2.4.1-yux2004.1')).toBe(false)
  })
})

describe('upstream versions are never fork updates', () => {
  it('rejects upstream and malformed candidates', () => {
    expect(isNewerForkVersion('2.4.2', '2.4.1-yux2004.1')).toBe(false)
    expect(isNewerForkVersion('3.0.0', '2.4.1-yux2004.1')).toBe(false)
    expect(isNewerForkVersion('2.4.1-yux2004', '2.4.1-yux2004.1')).toBe(false)
    expect(isNewerForkVersion('v2.4.1-yux2004.2', '2.4.1-yux2004.1')).toBe(true)
  })
})

describe('fork version guard edges', () => {
  it('a fork candidate is not an update over an upstream install', () => {
    expect(isNewerForkVersion('2.4.1-yux2004.2', '2.4.1')).toBe(false)
    expect(isNewerForkVersion('2.4.1-yux2004.2', '99.0.0')).toBe(false)
  })

  it('orders huge and zero-padded components exactly', () => {
    expect(
      compareForkVersions('2.4.1-yux2004.10000000000000000001', '2.4.1-yux2004.10000000000000000000'),
    ).toBeGreaterThan(0)
    expect(compareForkVersions('02.04.01-yux2004.01', '2.4.1-yux2004.1')).toBe(0)
  })
})
