import { expect, mock, test } from 'claude-code/testing'
import { parsePr, readyPrs } from '../hooks/register'

const ROW = (n: number, verdict: string) =>
  `#${n} abc1234 | feature/issue-${n} | CI pass | review clean | ready ${verdict} | merge MERGEABLE | owner w-${n}`

const PANE = {
  plugin: 'lead-board',
  component: 'Pane',
  requestId: 'lead-board',
  props: {
    title: 'PR board',
    isFocused: false,
    bodyColumns: 120,
    placement: 'dock',
    scroll: { offset: 0, bodyRows: 20 },
    view: {},
  },
} as const

test('readyPrs reads the verdict, and a blank verdict keeps the previous state', () => {
  const text = [ROW(1, 'PASS'), ROW(2, 'FAIL [ci]'), ROW(3, ''), 'overlap: x.rs #1 #2'].join('\n')
  expect([...readyPrs(text, new Set(['3']))]).toEqual(['1', '3'])
  expect([...readyPrs(text, new Set())]).toEqual(['1'])
  // owner text that says "| ready PASS" does not count
  expect([...readyPrs(ROW(4, 'FAIL').replace('w-4', 'w-4 | ready PASS'), new Set())]).toEqual([])
})

test('parsePr splits a row', () => {
  const p = parsePr(ROW(7, 'FAIL [ci review]'))
  expect(p.num).toBe('7')
  expect(p.branch).toBe('feature/issue-7')
  expect(p.isReady).toBe(false)
  expect(p.fails).toBe('ci review')
  expect(p.owner).toBe('w-7')
})

test('a PR flipping to PASS toasts once, and the pane shows it READY', async ($, on) => {
  const clock = mock.clock(on)
  let verdict = 'FAIL [ci]'
  const toasts: string[] = []
  on('command.register', () => ({ value: { command: 'board' } }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', (_, e) => ({
    value: { exitCode: 0, stdout: e.argv.includes('--inbox') ? '' : ROW(5, verdict) + '\n', stderr: '' },
  }))
  on('ui.toast', (_, e) => {
    toasts.push(e.text)
    return { value: undefined }
  })
  on('ui.status', () => ({ value: undefined }))

  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  await clock.settle()
  expect(toasts).toEqual([])

  verdict = 'PASS'
  await clock.advance(300_000)
  await clock.advance(300_000)
  expect(toasts).toEqual(['#5 ready'])

  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount({ ...PANE, surface })
    expect((await ui.find({ type: 'Text', text: /READY/ }))?.text).toBe(' READY ')
    await ui.unmount()
  }
})

test('a failing inbox read toasts once per run of failures and holds the status', async ($, on) => {
  const clock = mock.clock(on)
  let exitCode = 2
  const toasts: string[] = []
  let status: string | undefined
  on('command.register', () => ({ value: { command: 'board' } }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', (_, e) => ({
    value: e.argv.includes('--inbox')
      ? { exitCode, stdout: '', stderr: 'board: no state directory\n' }
      : { exitCode: 0, stdout: ROW(5, 'PASS') + '\n', stderr: '' },
  }))
  on('ui.toast', (_, e) => {
    toasts.push(e.text)
    return { value: undefined }
  })
  on('ui.status', (_, e) => {
    status = e.text
    return { value: undefined }
  })

  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  await clock.advance(60_000)
  await clock.advance(60_000)
  expect(toasts).toEqual(['inbox: failed (exit 2): board: no state directory'])
  expect(status).toBe('inbox: failed')

  exitCode = 0
  await clock.advance(60_000)
  expect(status).toContain('ready: #5')

  exitCode = 2
  await clock.advance(60_000)
  expect(toasts.length).toBe(2)
})

test('the system prompt tells the lead that the mod reads the inbox', async ($, on) => {
  const intro = { id: 'intro', text: 'x', scope: 'shared' } as const
  on('prompt.compose', () => ({ sections: [intro] }))

  const { sections } = await $.prompt.compose({
    model: 'm',
    promptModel: 'm',
    surfaces: ['terminal'],
    tools: [],
    outputStyle: null,
    traits: [],
  })
  expect(sections[0]).toEqual(intro)
  expect(sections[1]?.scope).toBe('session')
  expect(sections[1]?.text).toContain('board --inbox')
})

test('an undelivered inbox line falls back to a toast, without control bytes', async ($, on) => {
  const clock = mock.clock(on)
  const toasts: string[] = []
  on('command.register', () => ({ value: { command: 'board' } }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', (_, e) => ({
    value: { exitCode: 0, stdout: e.argv.includes('--inbox') ? 'w-1: done\u001b[2J\n' : '', stderr: '' },
  }))
  on('session.send', () => ({ isDelivered: false, reason: 'no session named lead' }))
  on('ui.toast', (_, e) => {
    toasts.push(e.text)
    return { value: undefined }
  })
  on('ui.status', () => ({ value: undefined }))

  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  await clock.advance(60_000)
  expect(toasts).toEqual(['lead-inbox: w-1: done [2J'])
})
