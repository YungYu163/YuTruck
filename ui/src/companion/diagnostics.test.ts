import { describe, expect, it } from 'vitest'
import { diagnosticReport, redactPrivatePaths } from './diagnostics'

describe('diagnostics report', () => {
  it('redacts the Windows account folder', () => {
    expect(redactPrivatePaths(String.raw`C:\Users\ricky\Documents\WestPlay\logs\app.log`)).toBe(
      String.raw`%USERPROFILE%\Documents\WestPlay\logs\app.log`,
    )
  })

  it('includes map/settings state and recent errors without sign-in details', () => {
    const report = diagnosticReport({
      version: '2.4.1-yux2004.1',
      state: 'live',
      status: null,
      games: [
        {
          kind: 'ets2',
          dir: String.raw`C:\Users\ricky\Steam\ETS2`,
          foundBy: 'steam',
          version: '1.62',
          tested: true,
          dlcs: 3,
        },
      ],
      settings: null,
      appLog: String.raw`C:\Users\ricky\Documents\WestPlay\logs\app.log`,
      userAgent: 'Windows test',
      now: new Date('2026-12-17T12:00:00Z'),
      errors: [{ at: '2026-12-17T11:59:00Z', message: 'Error: page failed' }],
    })
    expect(report).toContain('Generated: 2026-12-17T12:00:00.000Z')
    expect(report).toContain('%USERPROFILE%\\Steam\\ETS2')
    expect(report).toContain('Recent companion errors:')
    expect(report).toContain('Error: page failed')
    expect(report).not.toContain('ricky')
    expect(report.toLowerCase()).not.toContain('signed in')
  })
})

describe('redaction edge cases', () => {
  it('handles spaced names, forward slashes and UNC paths', () => {
    expect(redactPrivatePaths(String.raw`C:\Users\John Smith\Documents\app.log`)).toBe(
      String.raw`%USERPROFILE%\Documents\app.log`,
    )
    expect(redactPrivatePaths('C:/Users/ricky/Documents/app.log')).toBe('%USERPROFILE%/Documents/app.log')
    expect(redactPrivatePaths(String.raw`\\server\share\Users\ricky\app.log`)).toBe(String.raw`%USERPROFILE%\app.log`)
  })
})

describe('redaction leaks closed in sprint 3', () => {
  it('redacts UNC homes however they are written', () => {
    expect(redactPrivatePaths(String.raw`\\server\Users\ricky\app.log`)).toBe(String.raw`%USERPROFILE%\app.log`)
    expect(redactPrivatePaths(String.raw`\\?\UNC\server\share\Users\ricky\app.log`)).toBe(
      String.raw`%USERPROFILE%\app.log`,
    )
    expect(redactPrivatePaths('//server/share/Users/ricky/app.log')).toBe('%USERPROFILE%/app.log')
  })

  it('redacts a Users folder wherever it sits in a path', () => {
    expect(redactPrivatePaths(String.raw`\Users\ricky\app.log`)).toBe(String.raw`\Users\<redacted>\app.log`)
    expect(redactPrivatePaths(String.raw`Users\ricky\app.log`)).toBe(String.raw`Users\<redacted>\app.log`)
    expect(redactPrivatePaths(String.raw`D:\Games\Users\ricky\app.log`)).toBe(
      String.raw`D:\Games\Users\<redacted>\app.log`,
    )
    expect(redactPrivatePaths(String.raw`C:Users\ricky\app.log`)).toBe(String.raw`%USERPROFILE%\app.log`)
  })

  it('leaves ordinary text and non-home paths alone', () => {
    expect(redactPrivatePaths('failed for Users of the app')).toBe('failed for Users of the app')
    expect(redactPrivatePaths(String.raw`C:\Program Files\Steam\steam.exe`)).toBe(
      String.raw`C:\Program Files\Steam\steam.exe`,
    )
  })
})
