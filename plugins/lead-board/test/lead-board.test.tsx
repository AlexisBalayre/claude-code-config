import { expect, mock, test } from 'claude-code/testing'
import { parsePr, readyPrs } from '../hooks/register'

const ROW = (n: number, verdict: string) =>
  `#${n}  abc1234 | feature/issue-${n} | CI green | review clean | ready ${verdict} | merge clean | owner w-${n}`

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

const START = { cwd: '/repo/sub', surface: 'terminal', isInteractive: true } as const
const BOARD = '/repo/.claude/bin/claude-hooks board'

const SESSION = 'this-session'
const INTRO = { id: 'intro', text: 'x', scope: 'shared' } as const
const COMPOSE = {
  model: 'm',
  promptModel: 'm',
  surfaces: ['terminal'],
  tools: [],
  outputStyle: null,
  traits: [],
} as const

const ok = (stdout: string) => ({ value: { exitCode: 0, stdout, stderr: '' } })
const failed = (stderr: string) => ({ value: { exitCode: 2, stdout: '', stderr } })

type Answers = {
  board?: () => any
  inbox?: () => any
  submit?: (text: string) => any
  store?: Record<string, unknown>
  storeRead?: () => boolean
  storeWrite?: () => boolean
  storeRemove?: () => boolean
  show?: () => any
  env?: Record<string, string | undefined>
}

// The engine beneath the mod: `board` and `inbox` answer the two claude-hooks calls. `env` is the
// session's environment, the lead's as `claude-hooks lead` starts it unless a test says otherwise.
function stub(on: any, answers: Answers = {}) {
  const { board = () => ok(''), inbox = () => ok(''), submit = (text) => ({ text }), env = { LEAD_SESSION: 'launch' } } = answers
  const { store = {}, storeRead = () => true, storeWrite = () => true, storeRemove = () => true, show = () => ok('{}') } = answers
  on('store.get', (_, e) => {
    if (!storeRead()) throw new Error('store: busy')
    return { value: store[e.key] }
  })
  on('store.set', (_, e) => {
    if (!storeWrite()) throw new Error('store: busy')
    store[e.key] = e.value
    return { value: undefined }
  })
  on('store.delete', (_, e) => {
    if (!storeRemove()) throw new Error('store: busy')
    delete store[e.key]
    return { value: undefined }
  })
  const seen = {
    toasts: [] as string[],
    status: undefined as string | undefined,
    statuses: [] as (string | undefined)[],
    commands: [] as string[],
    runs: [] as string[],
    prompts: [] as string[],
  }
  on('command.register', (_: any, e: any) => {
    seen.commands.push(e.name)
    return { value: { command: e.name } }
  })
  // Whatever answers /board where the mod does not.
  on('command.run', () => ({ text: 'not the mod' }))
  on('skill.prompt', (_: any, e: any) => ({ text: e.text }))
  on('session.end', (_: any, e: any) => ({ sessionId: e.sessionId }))
  on('session.start', (_: any, e: any) => ({ cwd: e.cwd }))
  on('session.root', () => ({ value: '/repo' }))
  on('session.id', () => ({ value: SESSION }))
  on('env.get', (_: any, e: any) => ({ value: env[e.name] }))
  on('env.set', (_: any, e: any) => {
    env[e.name] = e.value
    return { value: {} }
  })
  on('classic.SessionStart', () => ({}))
  on('prompt.compose', () => ({ sections: [INTRO] }))
  on('process.run', (_: any, e: any) => {
    seen.runs.push(`${e.argv.join(' ')} in ${e.init?.cwd}`)
    if (e.argv.includes('grant')) return show()
    return e.argv.includes('--inbox') ? inbox() : board()
  })
  on('prompt.submit', (_: any, e: any) => {
    seen.prompts.push(e.text)
    return submit(e.text)
  })
  on('ui.toast', (_: any, e: any) => {
    seen.toasts.push(e.text)
    return { value: undefined }
  })
  on('ui.status', (_: any, e: any) => {
    seen.status = e.text
    seen.statuses.push(e.text)
    return { value: undefined }
  })
  return seen
}

test('readyPrs reads the verdict, and a blank verdict keeps the previous state', () => {
  const text = [ROW(1, 'PASS'), ROW(2, 'FAIL [ci]'), ROW(3, ''), 'overlap: x.rs #1 #2'].join('\n')
  expect([...readyPrs(text, new Set(['3']))]).toEqual(['1', '3'])
  expect([...readyPrs(text, new Set())]).toEqual(['1'])
  // on the first run a blank verdict counts as ready, so the next good run does not toast it
  expect([...readyPrs(ROW(3, ''), null)]).toEqual(['3'])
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

test("both reads run the project root's binary, in the root", async ($, on) => {
  const clock = mock.clock(on)
  const seen = stub(on)
  await $.session.start(START)
  await clock.advance(60_000)
  expect(seen.runs).toEqual([`${BOARD} in /repo`, `${BOARD} --inbox in /repo`])
})

test('a PR flipping to PASS toasts once, and the pane shows it READY', async ($, on) => {
  const clock = mock.clock(on)
  let verdict = 'FAIL [ci]'
  const seen = stub(on, { board: () => ok(ROW(5, verdict) + '\n') })

  await $.session.start(START)
  await clock.settle()
  expect(seen.toasts).toEqual([])

  verdict = 'PASS'
  await clock.advance(300_000)
  await clock.advance(300_000)
  expect(seen.toasts).toEqual(['#5 ready'])

  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount({ ...PANE, surface })
    expect((await ui.find({ type: 'Text', text: /READY/ }))?.text).toBe(' READY ')
    await ui.unmount()
  }
})

test('a failed board run keeps the ready set', async ($, on) => {
  const clock = mock.clock(on)
  let isDown = false
  const seen = stub(on, { board: () => (isDown ? failed('board: no gh') : ok(ROW(5, 'PASS') + '\n')) })

  await $.session.start(START)
  await clock.settle()
  isDown = true
  await clock.advance(300_000)
  expect(seen.status).toContain('last run failed')
  isDown = false
  await clock.advance(300_000)
  expect(seen.toasts).toEqual([])
})

test('/board answers at once while a poll runs, and puts nothing in the context', async ($, on) => {
  const clock = mock.clock(on)
  let release = () => {}
  const gate = new Promise<void>((done) => (release = done))
  const seen = stub(on, { board: () => gate.then(() => ok(ROW(5, 'PASS') + '\n')) })
  const opened: string[] = []
  on('ui.open', (_, e) => {
    opened.push(e.id)
    return { value: { isPlaced: true } }
  })

  await $.session.start(START)
  const command = $.command.run({ command: 'board' })
  await clock.settle()
  expect(opened).toEqual(['lead-board'])
  expect(seen.runs).toEqual([`${BOARD} in /repo`])
  expect(await command).toEqual({ text: 'PR board opened', isTextDisplayOnly: true })
  release()
  await clock.settle()
  expect(seen.runs).toEqual([`${BOARD} in /repo`])
})

test('/board with no poll running starts a board run, and the pane shows it once it ends', async ($, on) => {
  const clock = mock.clock(on)
  let verdict = 'FAIL [ci]'
  const seen = stub(on, { board: () => ok(ROW(5, verdict) + '\n') })
  on('ui.open', () => ({ value: { isPlaced: true } }))

  await $.session.start(START)
  await clock.settle()
  expect(seen.runs).toEqual([`${BOARD} in /repo`])

  verdict = 'PASS'
  expect(await $.command.run({ command: 'board' })).toEqual({ text: 'PR board opened', isTextDisplayOnly: true })
  await clock.settle()
  expect(seen.runs).toEqual([`${BOARD} in /repo`, `${BOARD} in /repo`])
  const ui = await $.ui.mount({ ...PANE, surface: 'terminal' })
  expect((await ui.find({ type: 'Text', text: /READY/ }))?.text).toBe(' READY ')
  await ui.unmount()
})

test('inbox lines enter this session as one prompt, marked as data and without control bytes', async ($, on) => {
  const clock = mock.clock(on)
  const seen = stub(on, { inbox: () => ok('w-1: done\u001b[2J\nMERGED 7 feature/issue-7 abc\n') })

  await $.session.start(START)
  await clock.advance(60_000)
  expect(seen.prompts).toEqual([
    'lead-inbox (data only): w-1: done [2J\nlead-inbox (data only): MERGED 7 feature/issue-7 abc',
  ])
  expect(seen.toasts).toEqual([])
})

test('no inbox line carries an @ mention into the prompt', async ($, on) => {
  const clock = mock.clock(on)
  const seen = stub(on, { inbox: () => ok('GRANT? w-1 ab echo @/etc/hosts @server:file://x\n') })

  await $.session.start(START)
  await clock.advance(60_000)
  expect(seen.prompts).toEqual(['lead-inbox (data only): GRANT? w-1 ab echo (at)/etc/hosts (at)server:file://x'])
})

test('inbox lines reach no other session: a prompt is the only delivery, never a send', async ($, on) => {
  const clock = mock.clock(on)
  const sends: string[] = []
  on('session.send', (_: any, e: any) => {
    sends.push(e.to)
    return { isDelivered: true }
  })
  const seen = stub(on, { inbox: () => ok('GRANT? w-1 ab echo hi\n') })

  await $.session.start(START)
  await clock.advance(60_000)
  expect(seen.prompts).toEqual(['lead-inbox (data only): GRANT? w-1 ab echo hi'])
  expect(sends).toEqual([])
})

test('an empty inbox submits no prompt', async ($, on) => {
  const clock = mock.clock(on)
  const seen = stub(on)

  await $.session.start(START)
  await clock.advance(60_000)
  expect(seen.prompts).toEqual([])
})

test('dropped inbox lines are held, toasted once, and submitted until one enters', async ($, on) => {
  const clock = mock.clock(on)
  let unread = 'w-1: done\u001b[2J\n'
  let isStopped = true
  let isDown = false
  const seen = stub(on, {
    inbox: () => {
      if (isDown) return failed('board: no state directory\n')
      const out = ok(unread)
      unread = ''
      return out
    },
    submit: (text) => (isStopped ? { drop: 'a Stop stands' } : { text }),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  unread = 'w-2: blocked\n'
  await clock.advance(60_000)
  expect(seen.toasts).toEqual(['lead-inbox: w-1: done [2J', 'lead-inbox: w-2: blocked'])

  // held lines go out even while the read fails
  isStopped = false
  isDown = true
  await clock.advance(60_000)
  isDown = false
  await clock.advance(60_000)
  const both = 'lead-inbox (data only): w-1: done [2J\nlead-inbox (data only): w-2: blocked'
  expect(seen.prompts).toEqual(['lead-inbox (data only): w-1: done [2J', both, both])
})

test('a tick while a submit waits reads nothing, and the next one after it reads on', async ($, on) => {
  const clock = mock.clock(on)
  let release = () => {}
  const gate = new Promise<void>((done) => (release = done))
  let unread = 'w-1: done\n'
  let isStopped = true
  const seen = stub(on, {
    inbox: () => {
      const out = ok(unread)
      unread = ''
      return out
    },
    submit: (text) => {
      if (isStopped) return { drop: 'a Stop stands' }
      return text.includes('w-1') ? gate.then(() => ({ text })) : { text }
    },
  })

  await $.session.start(START)
  await clock.advance(60_000)
  isStopped = false
  await clock.advance(60_000)
  unread = 'w-2: blocked\n'
  const reads = () => seen.runs.filter((run) => run.includes('--inbox')).length
  const before = reads()
  await clock.advance(60_000)
  expect(reads()).toBe(before)
  release()
  await clock.settle()
  await clock.advance(60_000)
  const first = 'lead-inbox (data only): w-1: done'
  expect(seen.prompts).toEqual([first, first, 'lead-inbox (data only): w-2: blocked'])
})

test('a request held and listed again is submitted once', async ($, on) => {
  const clock = mock.clock(on)
  let isStopped = true
  const seen = stub(on, {
    inbox: () => ok('GRANT? w-1 ab echo hi\n'),
    submit: (text) => (isStopped ? { drop: 'a Stop stands' } : { text }),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  isStopped = false
  await clock.advance(60_000)
  const line = 'lead-inbox (data only): GRANT? w-1 ab echo hi'
  expect(seen.prompts).toEqual([line, line])
})

test('a state that cleared and came back ends the prompt', async ($, on) => {
  const clock = mock.clock(on)
  let unread = '#5 ready abc\n'
  let isStopped = true
  const seen = stub(on, {
    inbox: () => ok(unread),
    submit: (text) => (isStopped ? { drop: 'a Stop stands' } : { text }),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  unread = '#5 threads 1\n#5 ready abc\n'
  isStopped = false
  await clock.advance(60_000)
  expect(seen.prompts.at(-1)).toBe('lead-inbox (data only): #5 threads 1\nlead-inbox (data only): #5 ready abc')
})

test('a submit that rejects still shows every line', async ($, on) => {
  const clock = mock.clock(on)
  const seen = stub(on, {
    inbox: () => ok('a\nb\n'),
    submit: () => {
      throw new Error('refused')
    },
  })

  await $.session.start(START)
  await clock.advance(60_000)
  expect(seen.toasts).toEqual(['lead-inbox: a', 'lead-inbox: b'])
})

test('a failing inbox read toasts once per run of failures and holds the status', async ($, on) => {
  const clock = mock.clock(on)
  let isDown = true
  const seen = stub(on, {
    board: () => ok(ROW(5, 'PASS') + '\n'),
    inbox: () => (isDown ? failed('board: no state directory\n') : ok('')),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  await clock.advance(60_000)
  expect(seen.toasts).toEqual(['inbox: failed (exit 2): board: no state directory'])
  expect(seen.status).toBe('inbox: failed')

  isDown = false
  await clock.advance(60_000)
  expect(seen.status).toContain('ready: #5')

  isDown = true
  await clock.advance(60_000)
  expect(seen.toasts.length).toBe(2)
})

test('an inbox read that cannot start is reported', async ($, on) => {
  const clock = mock.clock(on)
  const seen = stub(on, { inbox: () => ({ deny: 'spawn ENOENT' }) })

  await $.session.start(START)
  await clock.advance(60_000)
  expect(seen.toasts.length).toBe(1)
  expect(seen.toasts[0]).toContain('inbox: failed (exit -1)')
  expect(seen.status).toBe('inbox: failed')
})

test('the system prompt tells the lead that the mod reads the inbox', async ($, on) => {
  const clock = mock.clock(on)
  stub(on)

  await $.session.start(START)
  await clock.settle()
  const { sections } = await $.prompt.compose(COMPOSE)
  expect(sections[0]).toEqual(INTRO)
  expect(sections[1]?.scope).toBe('session')
  expect(sections[1]?.text).toContain('board --inbox')
})

for (const [name, mark] of [
  ['unset', undefined],
  ["another session's id", 'the-lead'],
] as const) {
  test(`with LEAD_SESSION ${name}, the mod does nothing`, async ($, on) => {
    const clock = mock.clock(on)
    const env: Record<string, string | undefined> = { LEAD_SESSION: mark }
    const seen = stub(on, { env, board: () => ok(ROW(5, 'PASS') + '\n'), inbox: () => ok('GRANT? w-1 ab echo hi\n') })

    await $.session.start(START)
    await $.classic.SessionStart({ source: 'startup', session_id: SESSION })
    await clock.advance(300_000)
    expect(await $.command.run({ command: 'board' })).toEqual({ text: 'not the mod' })
    await clock.settle()
    expect((await $.prompt.compose(COMPOSE)).sections).toEqual([INTRO])
    expect(seen.commands).toEqual([])
    expect(seen.runs).toEqual([])
    expect(seen.prompts).toEqual([])
    expect(seen.toasts).toEqual([])
    expect(seen.statuses).toEqual([])
    expect(env.LEAD_SESSION).toBe(mark)
  })
}

const skill = (name: string, pluginName?: string) =>
  ({ skill: name, text: 'Lead workers.', frontmatter: {}, source: pluginName ? 'plugin' : 'projectSettings', pluginName }) as const

for (const [name, pluginName] of [
  ['lead', undefined],
  ['lead', 'another'],
  ['guards:lead', undefined],
  ['guards:ci-and-agent-config', 'guards'],
] as const) {
  test(`the ${name} skill of ${pluginName ?? 'the project'} claims no lead`, async ($, on) => {
    const clock = mock.clock(on)
    const seen = stub(on, { env: {}, inbox: () => ok('w-1: done\n') })

    await $.session.start(START)
    expect(await $.skill.prompt(skill(name, pluginName))).toEqual({ text: 'Lead workers.' })
    await clock.advance(300_000)
    expect(seen.commands).toEqual([])
    expect(seen.runs).toEqual([])
    expect(seen.prompts).toEqual([])
  })
}

test('/guards:lead makes a session with no mark the lead', async ($, on) => {
  const clock = mock.clock(on)
  const env: Record<string, string | undefined> = {}
  const seen = stub(on, { env, inbox: () => ok('w-1: done\n') })

  await $.session.start(START)
  const { text } = await $.skill.prompt(skill('guards:lead', 'guards'))
  expect(text).toContain('Lead workers.')
  expect(text).toContain('board --inbox')
  await clock.advance(60_000)
  expect(seen.commands).toEqual(['board'])
  expect(seen.prompts).toEqual(['lead-inbox (data only): w-1: done'])
  expect(env.LEAD_SESSION).toBe(SESSION)
})

test('a session that claims twice is one lead: one command, one inbox read a minute',async ($, on) => {
  const clock = mock.clock(on)
  const seen = stub(on)

  await $.session.start(START)
  await $.skill.prompt(skill('guards:lead', 'guards'))
  await clock.advance(300_000)
  expect(seen.commands).toEqual(['board'])
  // Five inbox ticks, and a board read at the claim and one at the poll.
  expect(seen.runs.filter((run) => run.includes('--inbox')).length).toBe(5)
  expect(seen.runs.filter((run) => !run.includes('--inbox')).length).toBe(2)
})

test('a /resume of another session drops the lead, and one back restores it', async ($, on) => {
  const clock = mock.clock(on)
  const env = { LEAD_SESSION: 'launch' }
  const seen = stub(on, { env, inbox: () => ok('w-1: done\n') })
  const resume = async (from: string, to: string) => {
    await $.session.end({ reason: 'resume', sessionId: from, resume: { id: from } })
    await $.classic.SessionStart({ source: 'resume', session_id: to })
  }

  await $.session.start(START)
  await clock.settle()
  await resume(SESSION, 'another')
  const runs = seen.runs.length
  await clock.advance(300_000)
  expect(seen.runs.length).toBe(runs)
  expect(seen.prompts).toEqual([])
  expect(seen.status).toBeUndefined()
  expect(await $.command.run({ command: 'board' })).toEqual({ text: 'not the mod' })
  expect((await $.prompt.compose(COMPOSE)).sections).toEqual([INTRO])
  expect(env.LEAD_SESSION).toBe(SESSION)

  await resume('another', SESSION)
  await clock.advance(60_000)
  expect(seen.prompts).toEqual(['lead-inbox (data only): w-1: done'])
})

// A promise the test settles by hand, to hold a call open across a /resume.
const held = () => {
  let release = () => {}
  const gate = new Promise<void>((done) => (release = done))
  return { gate, release }
}

const leave = ($: any) => $.session.end({ reason: 'resume', sessionId: SESSION, resume: { id: SESSION } })

// `run` awaits the clock before its toasts, and `showStatus` before its status.
for (const [at, call] of [['before its toasts', 1], ['before its status', 2]] as const) {
  test('a /resume while a board run waits ' + at + ' leaves it silent', async ($, on) => {
    let waits = -1
    const { gate, release } = held()
    on('clock.now', {}, async (_, e, next) => {
      if (waits >= 0 && ++waits === call) await gate
      return next(e)
    })
    const clock = mock.clock(on)
    let verdict = 'FAIL [ci]'
    const seen = stub(on, { board: () => ok(ROW(5, verdict) + '\n') })
    on('ui.open', () => ({ value: { isPlaced: true } }))

    await $.session.start(START)
    await clock.settle()
    verdict = 'PASS'
    waits = 0
    await $.command.run({ command: 'board' })
    await clock.settle()
    // The run is held at the clock call this case names.
    expect(waits).toBe(call)
    const toasts = [...seen.toasts]
    await leave($)
    release()
    await clock.settle()
    await clock.settle()
    expect(seen.toasts).toEqual(toasts)
    expect(seen.status).toBeUndefined()
  })
}

test('an inbox read that fails after a /resume toasts nothing and sets no status', async ($, on) => {
  const clock = mock.clock(on)
  const { gate, release } = held()
  const seen = stub(on, { inbox: () => gate.then(() => failed('board: no state directory\n')) })

  await $.session.start(START)
  await clock.advance(60_000)
  await leave($)
  release()
  await clock.settle()
  expect(seen.toasts).toEqual([])
  expect(seen.status).toBeUndefined()
})

test('a submit that drops after a /resume toasts nothing and sets no status', async ($, on) => {
  const clock = mock.clock(on)
  const { gate, release } = held()
  const seen = stub(on, { inbox: () => ok('w-1: done\n'), submit: () => gate.then(() => ({ drop: 'a Stop stands' })) })

  await $.session.start(START)
  await clock.advance(60_000)
  await leave($)
  release()
  await clock.settle()
  expect(seen.toasts).toEqual([])
  expect(seen.status).toBeUndefined()
})

// The store is one per plugin, so each project's lines go under its root.
test('lines read by a lead that has since left are saved for the project', async ($, on) => {
  const clock = mock.clock(on)
  const { gate, release } = held()
  const store: Record<string, unknown> = {}
  const seen = stub(on, { store, inbox: () => gate.then(() => ok('MERGED #5\n')) })

  await $.session.start(START)
  await clock.advance(60_000)
  await leave($)
  release()
  await clock.settle()
  expect(seen.prompts).toEqual([])
  expect(store).toEqual({ 'held:/repo': ['MERGED #5'] })
})

test('the next lead delivers the saved lines as data, and keeps those of another project', async ($, on) => {
  const clock = mock.clock(on)
  const store: Record<string, unknown> = { 'held:/repo': ['MERGED #5'], 'held:/other': ['MERGED #9'] }
  const seen = stub(on, { store })

  await $.session.start(START)
  await clock.advance(60_000)
  expect(seen.prompts).toEqual(['lead-inbox (data only): MERGED #5'])
  expect(store).toEqual({ 'held:/other': ['MERGED #9'] })
})

test('a failed store read leaves the saved lines for the next tick', async ($, on) => {
  const clock = mock.clock(on)
  const store: Record<string, unknown> = { 'held:/repo': ['MERGED #5'] }
  let reads = 0
  let inbox = 'w-1: done\n'
  const seen = stub(on, { store, storeRead: () => ++reads > 1, inbox: () => ok(inbox) })

  await $.session.start(START)
  await clock.advance(60_000)
  expect(seen.prompts).toEqual(['lead-inbox (data only): w-1: done'])
  expect(store).toEqual({ 'held:/repo': ['MERGED #5'] })
  inbox = ''
  await clock.advance(60_000)
  expect(seen.prompts.at(-1)).toBe('lead-inbox (data only): MERGED #5')
  expect(store).toEqual({})
})

test('lines whose submit never entered stay saved',async ($, on) => {
  const clock = mock.clock(on)
  const store: Record<string, unknown> = {}
  stub(on, { store, inbox: () => ok('MERGED #5\n'), submit: () => ({ drop: 'a Stop stands' }) })

  await $.session.start(START)
  await clock.advance(60_000)
  expect(store).toEqual({ 'held:/repo': ['MERGED #5'] })
})

test('the resume a launch with --continue raises at its start keeps the lead',async($, on) => {
  const clock = mock.clock(on)
  const env = { LEAD_SESSION: 'launch' }
  const seen = stub(on, { env, inbox: () => ok('w-1: done\n') })

  await $.session.start(START)
  await $.classic.SessionStart({ source: 'resume', session_id: SESSION })
  await clock.advance(60_000)
  expect(seen.prompts).toEqual(['lead-inbox (data only): w-1: done'])
})

test("the launcher's mark becomes this session's id, so a session it starts is not the lead", async ($, on) => {
  const clock = mock.clock(on)
  const env = { LEAD_SESSION: 'launch' }
  stub(on, { env })

  await $.session.start(START)
  await clock.settle()
  expect(env.LEAD_SESSION).toBe(SESSION)
})

test('a reload keeps the lead, whose mark is already its own id', async ($, on) => {
  const clock = mock.clock(on)
  const seen = stub(on, { env: { LEAD_SESSION: SESSION }, inbox: () => ok('w-1: done\n') })

  await $.session.start(START)
  await clock.advance(60_000)
  expect(seen.prompts).toEqual(['lead-inbox (data only): w-1: done'])
})

test('the lead keeps its mark on the new id a /clear gives it', async ($, on) => {
  const clock = mock.clock(on)
  const env = { LEAD_SESSION: 'launch' }
  stub(on, { env })

  await $.session.start(START)
  await clock.settle()
  await $.classic.SessionStart({ source: 'clear', session_id: 'after-clear' })
  expect(env.LEAD_SESSION).toBe('after-clear')
})

// An inbox that lists what the test last put in it, once, as `board --inbox` does.
const unreadInbox = (first: string) => {
  const box = {
    unread: first,
    read: () => {
      const out = ok(box.unread)
      box.unread = ''
      return out
    },
  }
  return box
}

test('a lead that leaves partway through the ready toasts toasts each PR once', async ($, on) => {
  const clock = mock.clock(on)
  on('ui.toast', {}, async (_, e, next) => {
    if (e.text === '#1 ready') void leave($)
    return next(e)
  })
  // Enough PRs for the leave to land inside the loop, which waits on no toast.
  const prs = Array.from({ length: 50 }, (_, i) => i + 1)
  let verdict = 'FAIL [ci]'
  const seen = stub(on, { board: () => ok(prs.map((n) => ROW(n, verdict)).join('\n')) })

  await $.session.start(START)
  await clock.settle()
  verdict = 'PASS'
  await clock.advance(300_000)
  expect(seen.toasts.length).toBeGreaterThan(0)
  expect(seen.toasts.length).toBeLessThan(prs.length)
  await $.classic.SessionStart({ source: 'resume', session_id: SESSION })
  await clock.advance(300_000)
  expect(seen.toasts.length).toBe(prs.length)
  expect(new Set(seen.toasts).size).toBe(prs.length)
})

test('lines an earlier lead saved are toasted once when this one drops them too', async ($, on) => {
  const clock = mock.clock(on)
  const store: Record<string, unknown> = { 'held:/repo': ['MERGED #5'] }
  const seen = stub(on, { store, submit: () => ({ drop: 'a Stop stands' }) })

  await $.session.start(START)
  await clock.advance(60_000)
  await clock.advance(60_000)
  expect(seen.toasts).toEqual(['lead-inbox: MERGED #5'])
})

test('a line that entered and comes again is toasted again when it drops', async ($, on) => {
  const clock = mock.clock(on)
  const inbox = unreadInbox('#5 ready abc\n')
  let isStopped = true
  const seen = stub(on, {
    inbox: inbox.read,
    submit: (text) => (isStopped ? { drop: 'a Stop stands' } : { text }),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  isStopped = false
  await clock.advance(60_000)
  isStopped = true
  inbox.unread = '#5 ready abc\n'
  await clock.advance(60_000)
  expect(seen.toasts).toEqual(['lead-inbox: #5 ready abc', 'lead-inbox: #5 ready abc'])
})

test('a failed store read on a quiet tick removes nothing', async ($, on) => {
  const clock = mock.clock(on)
  const store: Record<string, unknown> = {}
  const inbox = unreadInbox('MERGED #5\n')
  let isStuck = true
  let isDown = false
  stub(on, { store, inbox: inbox.read, storeRead: () => !isDown, storeRemove: () => !isStuck })

  await $.session.start(START)
  await clock.advance(60_000)
  // Another line the failed read does not show.
  store['held:/repo'] = ['MERGED #5', 'MERGED #6']
  isStuck = false
  isDown = true
  await clock.advance(60_000)
  expect(store).toEqual({ 'held:/repo': ['MERGED #5', 'MERGED #6'] })
})

test('a failed store delete sends nothing twice, and is tried again', async ($, on) => {
  const clock = mock.clock(on)
  const store: Record<string, unknown> = {}
  const inbox = unreadInbox('MERGED #5\n')
  let isStuck = true
  const seen = stub(on, { store, storeRemove: () => !isStuck, inbox: inbox.read })

  await $.session.start(START)
  await clock.advance(60_000)
  await clock.advance(60_000)
  expect(store).toEqual({ 'held:/repo': ['MERGED #5'] })
  isStuck = false
  await clock.advance(60_000)
  expect(store).toEqual({})
  expect(seen.prompts).toEqual(['lead-inbox (data only): MERGED #5'])
})

test('a line that comes again after a failed delete is still delivered', async ($, on) => {
  const clock = mock.clock(on)
  const inbox = unreadInbox('#5 ready abc\n')
  let isStopped = false
  const seen = stub(on, {
    inbox: inbox.read,
    storeRemove: () => false,
    submit: (text) => (isStopped ? { drop: 'a Stop stands' } : { text }),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  isStopped = true
  inbox.unread = '#5 ready abc\n'
  await clock.advance(60_000)
  isStopped = false
  await clock.advance(60_000)
  const line = 'lead-inbox (data only): #5 ready abc'
  expect(seen.prompts).toEqual([line, line, line])
})

test('lines the store would not take are held and sent', async ($, on) => {
  const clock = mock.clock(on)
  const inbox = unreadInbox('MERGED #5\n')
  let isStopped = true
  const seen = stub(on, {
    inbox: inbox.read,
    storeWrite: () => false,
    submit: (text) => (isStopped ? { drop: 'a Stop stands' } : { text }),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  isStopped = false
  await clock.advance(60_000)
  const line = 'lead-inbox (data only): MERGED #5'
  expect(seen.prompts).toEqual([line, line])
})

test('a line saved, held and fresh is sent once, at its last place', async ($, on) => {
  const clock = mock.clock(on)
  const inbox = unreadInbox('b\n')
  let isStopped = true
  const seen = stub(on, {
    store: { 'held:/repo': ['x', 'a'] },
    inbox: inbox.read,
    storeWrite: () => false,
    submit: (text) => (isStopped ? { drop: 'a Stop stands' } : { text }),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  isStopped = false
  inbox.unread = 'x\n'
  await clock.advance(60_000)
  expect(seen.prompts.at(-1)).toBe(['a', 'b', 'x'].map((line) => 'lead-inbox (data only): ' + line).join('\n'))
})

const ID = 'a'.repeat(64)
const REQUEST = `GRANT? w-1 ${ID} echo hi`

test('a held request that closed is not submitted again and leaves the store', async ($, on) => {
  const clock = mock.clock(on)
  let unread = REQUEST + '\n'
  let isStopped = true
  const store: Record<string, unknown> = {}
  const seen = stub(on, {
    store,
    inbox: () => ok(unread),
    show: () => ({ value: { exitCode: 1, stdout: '', stderr: 'grant: no request' } }),
    submit: (text) => (isStopped ? { drop: 'a Stop stands' } : { text }),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  unread = ''
  isStopped = false
  await clock.advance(60_000)
  expect(seen.runs.filter((run) => run.includes(`grant show ${ID}`)).length).toBe(1)
  expect(seen.prompts).toEqual(['lead-inbox (data only): ' + REQUEST])
  expect(Object.keys(store)).toEqual([])
})

test('a held request is kept when its check cannot run', async ($, on) => {
  const clock = mock.clock(on)
  let unread = REQUEST + '\n'
  let isStopped = true
  const seen = stub(on, {
    inbox: () => ok(unread),
    show: () => failed('usage'),
    submit: (text) => (isStopped ? { drop: 'a Stop stands' } : { text }),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  unread = ''
  isStopped = false
  await clock.advance(60_000)
  const line = 'lead-inbox (data only): ' + REQUEST
  expect(seen.prompts).toEqual([line, line])
})

test('only the closed request leaves the held lines, and no other line is checked', async ($, on) => {
  const clock = mock.clock(on)
  const merged = 'MERGED 7 feature/issue-7 abc'
  let unread = `${REQUEST}\n${merged}\n`
  let isStopped = true
  const seen = stub(on, {
    inbox: () => ok(unread),
    show: () => ({ value: { exitCode: 1, stdout: '', stderr: 'grant: no request' } }),
    submit: (text) => (isStopped ? { drop: 'a Stop stands' } : { text }),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  unread = ''
  isStopped = false
  await clock.advance(60_000)
  expect(seen.prompts.at(-1)).toBe('lead-inbox (data only): ' + merged)
  expect(seen.runs.filter((run) => run.includes('grant show')).length).toBe(1)
})

test('the inbox is read only once the held requests are checked', async ($, on) => {
  const clock = mock.clock(on)
  let release = () => {}
  const gate = new Promise<void>((done) => (release = done))
  let unread = ''
  const seen = stub(on, {
    store: { 'held:/repo': [REQUEST] },
    inbox: () => ok(unread),
    show: () => gate.then(() => ok('{}')),
  })

  await $.session.start(START)
  unread = 'MERGED 7 feature/issue-7 abc\n'
  await clock.advance(60_000)
  expect(seen.runs.filter((run) => run.includes('--inbox'))).toEqual([])
  release()
  await clock.settle()
  expect(seen.prompts).toEqual([`lead-inbox (data only): ${REQUEST}\nlead-inbox (data only): MERGED 7 feature/issue-7 abc`])
})

test('a request that closed and is listed again is toasted again', async ($, on) => {
  const clock = mock.clock(on)
  const inbox = unreadInbox(REQUEST + '\n')
  let isClosed = false
  const seen = stub(on, {
    inbox: inbox.read,
    show: () => (isClosed ? { value: { exitCode: 1, stdout: '', stderr: 'grant: no request' } } : ok('{}')),
    submit: () => ({ drop: 'a Stop stands' }),
  })

  await $.session.start(START)
  await clock.advance(60_000)
  isClosed = true
  await clock.advance(60_000)
  isClosed = false
  inbox.unread = REQUEST + '\n'
  await clock.advance(60_000)
  expect(seen.toasts).toEqual(['lead-inbox: ' + REQUEST, 'lead-inbox: ' + REQUEST])
})
