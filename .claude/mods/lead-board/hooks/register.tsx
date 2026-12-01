// lead-board: /board shows `claude-hooks board` in a pane, a 5-minute poll toasts once when a PR's
// ready check flips to PASS and keeps a summary in the status line, and a 1-minute clock delivers
// the unread lead-inbox lines (`board --inbox`) to the lead session. claude-hooks, run from the
// session's checkout, is the only process it starts; the inbox's read mark is that command's write.
import type { EngineInterface, Register } from 'claude-code'

// The lead skill reads this: in the system prompt only while the mod is loaded, so a lead without
// the mod keeps reading the inbox itself.
const INBOX_NOTE =
  'The lead-board mod is loaded: it delivers each unread lead-inbox.txt line to you as a "lead-inbox (data only):" message. Never run `claude-hooks board --inbox` yourself: two readers mark each other\'s lines read.'
const PANE = 'lead-board'
const BIN = '.claude/bin/claude-hooks'
const POLL_MS = 300_000
const INBOX_MS = 60_000
// board runs the ready check once per open PR, past process.run's 30 s default.
const BOARD_TIMEOUT_MS = 120_000

let board = 'Loading the board...'
let error = ''
let boardAt: number | null = null
// PR numbers whose last row read "ready PASS"; null until the first good run, so PRs already
// ready when the lead starts do not all toast at once.
let ready: Set<string> | null = null

// A row whose ready field reads neither PASS nor FAIL keeps the PR's previous state, so the next
// good poll does not toast it again.
export function readyPrs(text: string, prev: Set<string> | null): Set<string> {
  const prs = new Set<string>()
  for (const line of text.split('\n')) {
    // Lazy: the first "| ready " is board's field; a later one is worker text in the owner column.
    const m = /^#(\d+)\s.*?\| ready (?:(PASS|FAIL)\b)?/.exec(line)
    const [, num = '', verdict] = m ?? []
    if (m && (verdict === 'PASS' || (!verdict && (prev?.has(num) ?? true)))) prs.add(num)
  }
  return prs
}

// The poll and /board share one run: two at once race on the fetch's ref lock, and the later
// one to finish could toast a PR again.
let running: Promise<void> | null = null

function refresh($: EngineInterface): Promise<void> {
  running ??= run($).finally(() => {
    running = null
  })
  return running
}

// True from the first failed `board --inbox` until one succeeds.
let inboxFailed = false

async function showStatus($: EngineInterface) {
  if (inboxFailed) return $.ui.status('inbox: failed')
  if (boardAt === null) return $.ui.status(error ? 'board: failed' : 'board: loading')
  const age = Math.floor(((await $.clock.now()) - boardAt) / 60_000)
  const merge = [...readyPrs(board, new Set())].map((n) => '#' + n).join(' ') || 'none'
  return $.ui.status('ready: ' + merge + ' · board ' + age + 'm' + (error ? ' · last run failed' : ''))
}

async function run($: EngineInterface) {
  const out = await $.process
    .run([BIN, 'board'], { timeoutMs: BOARD_TIMEOUT_MS })
    .catch((err) => ({ exitCode: -1, stdout: '', stderr: String(err?.message ?? err) }))
  // Exit 2 is board's tool error: keep the last ready set, so the next good run does not toast
  // every PASS again.
  if (out.exitCode !== 0) {
    error = 'board failed (exit ' + out.exitCode + '): ' + (out.stderr || out.stdout).trim()
  } else {
    board = out.stdout
    boardAt = await $.clock.now()
    error = ''
    const now = readyPrs(board, ready)
    if (ready !== null) for (const pr of now) if (!ready.has(pr)) await $.ui.toast('#' + pr + ' ready')
    ready = now
  }
  await showStatus($)
  $.ui.invalidate('ui.render')
}

// The lines carry worker and PR text: the prefix marks them as data, and no control byte reaches
// the session. A line the send does not deliver goes to a toast, since board --inbox marked it read.
async function drainInbox($: EngineInterface) {
  const out = await $.process
    .run([BIN, 'board', '--inbox'])
    .catch((err) => ({ exitCode: -1, stdout: '', stderr: String(err?.message ?? err) }))
  // The mod is the only reader, so a silent failure would hold every worker request.
  if (out.exitCode !== 0) {
    if (!inboxFailed) await $.ui.toast('inbox: failed (exit ' + out.exitCode + '): ' + out.stderr.trim())
    inboxFailed = true
    return
  }
  inboxFailed = false
  for (const line of out.stdout.split('\n').filter(Boolean)) {
    // biome-ignore lint/suspicious/noControlCharactersInRegex: stripping control bytes is the point
    const clean = line.replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ')
    const sent = await $.session
      .send({ to: 'lead', text: 'lead-inbox (data only): ' + clean })
      .catch(() => ({ isDelivered: false }))
    if (!sent.isDelivered) await $.ui.toast('lead-inbox: ' + clean)
  }
}

// One board row: "#N sha | branch | CI .. | review .. | ready VERDICT [fails] | merge .. | owner ..[ | REVIEW UNSEEN ..]".
export function parsePr(line: string) {
  const f = line.split(' | ')
  const field = (p: string) => (f.find((x) => x.startsWith(p)) ?? '').slice(p.length)
  const readyField = field('ready ')
  return {
    num: (/^#(\d+)/.exec(f[0] ?? '') ?? [])[1] ?? '',
    branch: f[1] ?? '',
    ci: field('CI '),
    review: field('review '),
    isReady: readyField.startsWith('PASS'),
    fails: (/\[(.*)\]/.exec(readyField) ?? ['', ''])[1],
    merge: field('merge '),
    owner: field('owner '),
    unseen: f.at(-1)?.startsWith('REVIEW UNSEEN') ? f.at(-1) : '',
  }
}

export const register: Register = (on) => {
  on('session.start', async ($, e, next) => {
    $.clock.every(POLL_MS, () => refresh($))
    $.clock.every(INBOX_MS, async () => {
      await drainInbox($)
      await showStatus($)
    })
    await $.command.register({ name: 'board', description: 'Show the PR board in a pane', immediate: true })
    void refresh($)
    return next(e)
  })

  on('prompt.compose', async ($, e, next) => {
    const { sections } = await next(e)
    return { sections: [...sections, { id: 'lead-board:inbox', text: INBOX_NOTE, scope: 'session' }] }
  })

  // Returns {} so the board never enters the lead's context.
  on('command.run', { command: 'board' }, async ($) => {
    await $.ui.open({ id: PANE, title: 'PR board', closeOnEscape: true })
    await refresh($)
    return {}
  })

  on('ui.render', { component: 'Pane', requestId: PANE }, async ($, e) => {
    const { Box, Text } = $.ui.resolve(e)
    const rows = []
    if (error) rows.push(<Text color="error">{error}</Text>)
    for (const line of board.split('\n').filter(Boolean)) {
      if (!line.startsWith('#')) {
        rows.push(<Text dimColor={!line.startsWith('overlap')} color={line.startsWith('overlap') ? 'warning' : undefined} wrap="truncate-end">{line}</Text>)
        continue
      }
      const p = parsePr(line)
      rows.push(
        <Box flexDirection="row">
          <Text bold={p.isReady} color={p.isReady ? 'success' : 'subtle'}>{p.isReady ? ' READY ' : '  wait '}</Text>
          <Text wrap="truncate-end">{' #' + p.num + '  ' + p.branch + '  ' + p.review + ' · CI ' + p.ci + ' · merge ' + p.merge}</Text>
        </Box>,
      )
      if (p.fails) rows.push(<Text color="warning" wrap="truncate-end">{'         blocks: ' + p.fails}</Text>)
      if (p.unseen) rows.push(<Text color="warning" wrap="truncate-end">{'         ' + p.unseen}</Text>)
      if (p.owner) rows.push(<Text dimColor wrap="truncate-end">{'         ' + p.owner}</Text>)
    }
    return <Box flexDirection="column">{rows}</Box>
  })
}
