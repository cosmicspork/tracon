import { describe, expect, test } from 'bun:test'
import { settingLine, settingName } from './channelSettings'

describe('a waiting channel setting', () => {
  test('is named by what its key says', () => {
    expect(settingName('manifest/instruction/style')).toBe('instruction style')
    expect(settingName('manifest/skill/a/b')).toBe('skill a/b')
    expect(settingName('grant/g-1')).toBe('grant g-1')
  })

  test('shows a manifest item by its first line, and a grant by what it allows', () => {
    expect(settingLine('manifest', { body: 'be brief\nalways' })).toBe('be brief')
    expect(settingLine('manifest', { body: '' })).toBe('(empty)')
    expect(settingLine('manifest', { body: 'x'.repeat(90) })).toBe(`${'x'.repeat(80)}…`)
    expect(settingLine('grant', { verdict: 'allow', action: 'fetch', target: 'https://docs.example/*' })).toBe(
      'allow fetch https://docs.example/*',
    )
    expect(settingLine('grant', null)).toBe('nothing')
  })
})
