// Browser tests of the deck preview: the LSP binary converts a deck, a real
// Chromium loads the page with a real reveal.js, and the tests drive both
// ends the way an editor and a reader do. Run with `just test-e2e`.
//
// Needs: ASCIIDOC_LSP_BIN (the target sets it), asciidoctor with the
// asciidoctor-revealjs gem, and Chromium at CHROMIUM (default
// /usr/bin/chromium). reveal.js comes from this folder's node_modules.
//
// Fixture tests/fixtures/deck_e2e: title slide h0, "First slide" h1 (line 4),
// "Second slide" h2 (line 8), sections/steps.adoc with "Steps" h3 (a %step
// list, items on lines 4-6) and "After steps" h4 (line 8) with notes.

'use strict'

const test = require('node:test')
const strict = require('node:assert/strict')
const { spawn } = require('node:child_process')
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const { chromium } = require('playwright-core')

const BIN = process.env.ASCIIDOC_LSP_BIN
const CHROMIUM = process.env.CHROMIUM || '/usr/bin/chromium'
const FIXTURE = path.join(__dirname, '..', '..', '..', '..', 'tests', 'fixtures', 'deck_e2e')
const REVEAL = path.join(__dirname, 'node_modules', 'reveal.js')
const WAIT = 15000

/** A copy of the fixture in a fresh folder, with or without reveal.js. */
function workspace(withReveal) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'deck-e2e-'))
  fs.cpSync(FIXTURE, dir, { recursive: true })
  if (withReveal) fs.symlinkSync(REVEAL, path.join(dir, 'reveal.js'))
  return fs.realpathSync(dir)
}

/** The LSP over stdio, answering the server's requests emptily. */
class Lsp {
  constructor() {
    this.process = spawn(BIN, [], { stdio: ['pipe', 'pipe', 'ignore'] })
    this.buffer = Buffer.alloc(0)
    this.nextId = 1
    this.pending = new Map()
    this.waiters = []
    this.process.stdout.on('data', (data) => this.receive(data))
  }

  send(message) {
    const body = Buffer.from(JSON.stringify(Object.assign({ jsonrpc: '2.0' }, message)))
    this.process.stdin.write(`Content-Length: ${body.length}\r\n\r\n`)
    this.process.stdin.write(body)
  }

  request(method, params) {
    const id = this.nextId++
    this.send({ id, method, params })
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }))
  }

  notify(method, params) {
    this.send({ method, params })
  }

  /** The next notification `method` from the server. */
  next(method) {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`no ${method} within ${WAIT} ms`)), WAIT)
      this.waiters.push({ method, resolve: (params) => { clearTimeout(timer); resolve(params) } })
    })
  }

  receive(data) {
    this.buffer = Buffer.concat([this.buffer, data])
    for (;;) {
      const end = this.buffer.indexOf('\r\n\r\n')
      if (end < 0) return
      const length = Number(/Content-Length: (\d+)/i.exec(this.buffer.subarray(0, end).toString())[1])
      if (this.buffer.length < end + 4 + length) return
      const message = JSON.parse(this.buffer.subarray(end + 4, end + 4 + length).toString())
      this.buffer = this.buffer.subarray(end + 4 + length)
      this.dispatch(message)
    }
  }

  dispatch(message) {
    if (message.id !== undefined && message.method) {
      const result = message.method === 'workspace/configuration' ? message.params.items.map(() => null) : null
      this.send({ id: message.id, result })
    } else if (message.id !== undefined) {
      const call = this.pending.get(message.id)
      this.pending.delete(message.id)
      if (call) message.error ? call.reject(new Error(JSON.stringify(message.error))) : call.resolve(message.result)
    } else {
      const at = this.waiters.findIndex((waiter) => waiter.method === message.method)
      if (at >= 0) this.waiters.splice(at, 1)[0].resolve(message.params)
    }
  }

  stop() {
    this.process.kill()
  }
}

const uri = (file) => 'file://' + file

/** Start the LSP on `root`, open `deck.adoc`'s preview in Chromium. */
async function open(root) {
  const lsp = new Lsp()
  await lsp.request('initialize', {
    processId: process.pid,
    rootUri: uri(root),
    workspaceFolders: [{ uri: uri(root), name: 'deck' }],
    capabilities: { window: { showDocument: { support: true } } },
  })
  lsp.notify('initialized', {})
  const deck = path.join(root, 'deck.adoc')
  lsp.notify('textDocument/didOpen', {
    textDocument: { uri: uri(deck), languageId: 'asciidoc', version: 1, text: fs.readFileSync(deck, 'utf8') },
  })
  const { url } = await lsp.request('workspace/executeCommand', {
    command: 'asciidoc.preview.open',
    arguments: [uri(deck)],
  })
  const browser = await chromium.launch({ executablePath: CHROMIUM, args: ['--no-sandbox'] })
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } })
  const problems = []
  page.on('pageerror', (error) => problems.push(String(error)))
  page.on('response', (response) => {
    if (response.status() >= 400 && !response.url().endsWith('/favicon.ico')) {
      problems.push(`${response.status()} ${response.url()}`)
    }
  })
  await page.goto(url)
  return { lsp, browser, page, problems, deck }
}

async function close(session) {
  await session.browser.close()
  session.lsp.stop()
}

/**
 * Poll `check(arg)` in the page until it returns true. Not
 * `page.waitForFunction`: that evaluates a string, which the pages' CSP
 * (rightly) forbids. A check that throws, or runs into a reload, counts as
 * false.
 */
async function until(page, check, arg, what) {
  const end = Date.now() + WAIT
  let last
  while (Date.now() < end) {
    try {
      last = await page.evaluate(check, arg)
      if (last === true) return
    } catch (error) {
      last = String(error)
    }
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  throw new Error(`timed out waiting for ${what}; last: ${JSON.stringify(last)}`)
}

/** Wait until the page is the deck and reveal.js is ready. */
function deckReady(page) {
  return until(page, () => Boolean(window.Reveal && window.Reveal.isReady()), null, 'reveal.js ready')
}

function indices(page) {
  return page.evaluate(() => window.Reveal.getIndices())
}

/** Wait until the deck shows slide `h` (and fragment `f`, if given). */
function shows(page, h, f) {
  return until(
    page,
    ([h, f]) => {
      const at = window.Reveal.getIndices()
      return at.h === h && (f === undefined || at.f === f) ? true : at
    },
    [h, f],
    `slide ${h}${f === undefined ? '' : ` fragment ${f}`}`
  )
}

test('the deck preview', async (t) => {
  strict.ok(BIN, 'ASCIIDOC_LSP_BIN names the LSP binary')
  const root = workspace(true)
  const session = await open(root)
  const { lsp, page, problems, deck } = session
  const steps = path.join(root, 'sections', 'steps.adoc')
  const cursor = (file, line) => lsp.notify('asciidoc/cursorMoved', { uri: uri(file), line: line - 1 })
  try {
    await t.test('renders as reveal.js slides with no errors', async () => {
      await deckReady(page)
      strict.equal(await page.locator('.reveal .slides > section').count(), 5)
      strict.deepEqual(problems, [])
    })

    await t.test('follows the cursor to its slide', async () => {
      cursor(deck, 8)
      await shows(page, 2)
    })

    await t.test('takes an include line to the first slide it includes', async () => {
      cursor(deck, 12)
      await shows(page, 3)
    })

    await t.test('reveals the steps up to the cursor in an included file', async () => {
      cursor(steps, 6)
      await shows(page, 3, 2)
    })

    await t.test('moves the editor when the reader goes on', async () => {
      const reveal = lsp.next('asciidoc/revealLine')
      await page.keyboard.press('ArrowRight')
      await shows(page, 4)
      strict.deepEqual(await reveal, { uri: uri(steps), line: 7, cursor: true, place: { line: 7, jump: true } })
    })

    await t.test('moves the editor through the steps', async () => {
      const reveal = lsp.next('asciidoc/revealLine')
      await page.keyboard.press('ArrowLeft')
      await shows(page, 3, 2)
      strict.deepEqual(await reveal, { uri: uri(steps), line: 5, cursor: true, place: { line: 5, jump: true } })
    })

    await t.test('reloads on a change and comes back to the same slide', async () => {
      const before = await indices(page)
      const reloaded = page.waitForEvent('load', { timeout: WAIT })
      const text = fs.readFileSync(steps, 'utf8').replace('Done', 'Done again')
      lsp.notify('textDocument/didOpen', {
        textDocument: { uri: uri(steps), languageId: 'asciidoc', version: 2, text },
      })
      await reloaded
      await deckReady(page)
      await until(page, () => document.body.innerText.includes('Done again'), null, 'the changed text')
      await shows(page, before.h, before.f)
      strict.deepEqual(problems, [])
    })
  } finally {
    await close(session)
    fs.rmSync(root, { recursive: true, force: true })
  }
})

test('the deck views: slides, notes and overview', async (t) => {
  const root = workspace(true)
  const session = await open(root)
  const { lsp, page, problems, deck } = session
  const cursor = (file, line) => lsp.notify('asciidoc/cursorMoved', { uri: uri(file), line: line - 1 })
  const isOverview = () => page.evaluate(() => window.Reveal.isOverview())
  const notesShown = () =>
    page.evaluate(() => {
      const notes = document.querySelector('.reveal .speaker-notes')
      return notes !== null && getComputedStyle(notes).display !== 'none' ? notes.innerText : null
    })
  try {
    await deckReady(page)

    await t.test('the overview shows on choice and follows the cursor', async () => {
      await page.selectOption('#adoc-deck-look', 'overview')
      await until(page, () => window.Reveal.isOverview(), null, 'the overview')
      cursor(deck, 8)
      await shows(page, 2)
      strict.equal(await isOverview(), true)
    })

    await t.test('a click in the overview moves the editor and stays there', async () => {
      const reveal = lsp.next('asciidoc/revealLine')
      await page.locator('.reveal .slides > section').nth(4).click()
      await shows(page, 4)
      // Slide 4 comes from steps.adoc: the editor's deck.adoc reports its include line.
      strict.deepEqual(await reveal, { uri: uri(deck), line: 11, cursor: true, place: { line: 11, jump: true } })
      strict.equal(await isOverview(), true)
    })

    await t.test('the overview survives a reload', async () => {
      const reloaded = page.waitForEvent('load', { timeout: WAIT })
      const text = fs.readFileSync(deck, 'utf8').replace('Content one', 'Content uno')
      lsp.notify('textDocument/didChange', {
        textDocument: { uri: uri(deck), version: 2 },
        contentChanges: [{ text }],
      })
      await reloaded
      await deckReady(page)
      await until(page, () => window.Reveal.isOverview(), null, 'the overview after the reload')
      strict.equal((await indices(page)).h, 4)
    })

    await t.test('the notes view shows the slide with its notes', async () => {
      await page.selectOption('#adoc-deck-look', 'notes')
      await until(page, () => !window.Reveal.isOverview(), null, 'the overview gone')
      strict.match(await notesShown(), /Speaker note for after steps/)
    })

    await t.test('the slides view hides the notes', async () => {
      await page.selectOption('#adoc-deck-look', 'slides')
      strict.equal(await notesShown(), null)
    })

    await t.test("reveal.js's own overview key keeps the toolbar in step", async () => {
      await page.locator('.reveal').click()
      await page.keyboard.press('Escape')
      await until(page, () => window.Reveal.isOverview(), null, 'the overview by key')
      strict.equal(await page.inputValue('#adoc-deck-look'), 'overview')
      await page.keyboard.press('Escape')
      await until(page, () => !window.Reveal.isOverview(), null, 'the overview closed by key')
      strict.equal(await page.inputValue('#adoc-deck-look'), 'slides')
    })

    strict.deepEqual(problems, [])
  } finally {
    await close(session)
    fs.rmSync(root, { recursive: true, force: true })
  }
})

/** Wait for the server to reveal `line` (0-based) of `file` in the editor. */
async function revealed(lsp, file, line) {
  for (;;) {
    const reveal = await lsp.next('asciidoc/revealLine')
    if (reveal.uri === uri(file) && reveal.line === line) return reveal
  }
}

test('the number keys and the scroll view', async (t) => {
  const root = workspace(true)
  const session = await open(root)
  const { lsp, page, problems, deck } = session
  const cursor = (file, line) => lsp.notify('asciidoc/cursorMoved', { uri: uri(file), line: line - 1 })
  const look = () => page.inputValue('#adoc-deck-look')
  try {
    await deckReady(page)

    await t.test('the Show select names the key of each view', async () => {
      const options = await page.locator('#adoc-deck-look option').allTextContents()
      strict.deepEqual(options, ['1 Slides', '2 Notes', '3 Overview', '4 Scroll'])
      const hint = await page.locator('#adoc-deck-look').evaluate((select) => select.parentElement.title)
      strict.match(hint, /1-4/)
    })

    await t.test("reveal.js's key help lists the view keys", async () => {
      await page.locator('.reveal').click()
      await page.keyboard.press('Shift+Slash')
      await until(page, () => /Show scroll/.test(document.body.innerText), null, 'the key help')
      await page.keyboard.press('Escape')
    })

    await t.test('the keys 3, 2 and 1 switch to overview, notes and slides', async () => {
      await page.keyboard.press('3')
      await until(page, () => window.Reveal.isOverview(), null, 'the overview by key 3')
      strict.equal(await look(), 'overview')
      await page.keyboard.press('2')
      await until(page, () => !window.Reveal.isOverview(), null, 'the overview gone by key 2')
      strict.equal(await look(), 'notes')
      await page.keyboard.press('1')
      strict.equal(await look(), 'slides')
    })

    await t.test('key 4 shows all slides one below the other, at the same slide', async () => {
      cursor(deck, 8)
      await shows(page, 2)
      const reloaded = page.waitForEvent('load', { timeout: WAIT })
      await page.keyboard.press('4')
      await reloaded
      await deckReady(page)
      strict.match(page.url(), /\?view=scroll&scrollLayout=compact/)
      strict.equal(await page.evaluate(() => window.Reveal.isScrollView()), true)
      strict.equal(await page.locator('.reveal .scroll-page').count(), 5)
      strict.equal(await look(), 'scroll')
      await shows(page, 2)
    })

    await t.test('the cursor scrolls the slides to its slide', async () => {
      cursor(deck, 4)
      await shows(page, 1)
    })

    await t.test('the cursor in an included file scrolls to its last slide', async () => {
      cursor(path.join(root, 'sections', 'steps.adoc'), 10)
      await shows(page, 4)
      cursor(deck, 4)
      await shows(page, 1)
    })

    await t.test('scrolling moves the editor', async () => {
      const reveal = revealed(lsp, deck, 11)
      await page.mouse.move(400, 400)
      for (let i = 0; i < 20; i++) await page.mouse.wheel(0, 400)
      await shows(page, 4)
      // The last slide comes from steps.adoc: deck.adoc reports its include line.
      const sent = await reveal
      strict.equal(sent.cursor, true)
      strict.deepEqual(sent.place, { line: sent.line, jump: true })
    })

    await t.test('the scroll view survives a reload, at the same slide', async () => {
      const reloaded = page.waitForEvent('load', { timeout: WAIT })
      const text = fs.readFileSync(deck, 'utf8').replace('Content one', 'Content uno')
      lsp.notify('textDocument/didChange', {
        textDocument: { uri: uri(deck), version: 2 },
        contentChanges: [{ text }],
      })
      await reloaded
      await deckReady(page)
      strict.equal(await page.evaluate(() => window.Reveal.isScrollView()), true)
      await shows(page, 4)
    })

    await t.test('key 1 leaves the scroll view', async () => {
      const reloaded = page.waitForEvent('load', { timeout: WAIT })
      await page.keyboard.press('1')
      await reloaded
      await deckReady(page)
      strict.doesNotMatch(page.url(), /view=scroll/)
      strict.equal(await page.evaluate(() => window.Reveal.isScrollView()), false)
      strict.equal(await look(), 'slides')
    })

    strict.deepEqual(problems, [])
  } finally {
    await close(session)
    fs.rmSync(root, { recursive: true, force: true })
  }
})

test('a deck without its reveal.js copy says why', async () => {
  const root = workspace(false)
  const session = await open(root)
  try {
    const notice = session.page.locator('#adoc-deck-notice-text')
    await notice.waitFor({ timeout: WAIT })
    const text = await notice.textContent()
    strict.match(text, /reveal\.js not found in .*reveal\.js/)
    strict.match(text, /:revealjsdir:/)
  } finally {
    await close(session)
    fs.rmSync(root, { recursive: true, force: true })
  }
})
