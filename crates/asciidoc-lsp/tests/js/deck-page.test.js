// Tests for the pure functions of assets/preview/deck-page.js.
// Run with `just test-js` (Node's built-in runner, no npm packages).
//
// Loaded like deck-map.test.js: as a plain script in a context without
// `module` and without `window`, so it publishes `AdocDeckPage` on the
// global and wires nothing. Not covered: the wiring itself (toolbar, event
// stream, reveal.js events, storage, reloads).

'use strict'

const test = require('node:test')
const strict = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const vm = require('node:vm')

const SCRIPT = path.join(__dirname, '..', '..', 'assets', 'preview', 'deck-page.js')

const context = vm.createContext({})
vm.runInContext(fs.readFileSync(SCRIPT, 'utf8'), context, { filename: SCRIPT })
const page = context.AdocDeckPage

const assert = Object.assign(Object.create(strict), {
  deepEqual: (actual, expected, ...message) =>
    strict.deepEqual(JSON.parse(JSON.stringify(actual)), expected, ...message),
})

// --- receiver ----------------------------------------------------------------

test('the speaker view frames are receivers', () => {
  // As the notes plugin builds the frame URLs.
  assert.equal(page.isReceiver('?receiver&progress=false&controls=false&embedded=true'), true)
  assert.equal(page.isReceiver('?receiver'), true)
})

test('the deck itself is no receiver', () => {
  assert.equal(page.isReceiver(''), false)
  assert.equal(page.isReceiver('?notes'), false)
})

// --- html events ---------------------------------------------------------------

test('the first deck after loading is the one shown', () => {
  assert.equal(page.htmlAction(null, { deck: true, html: '<section>a</section>' }), 'adopt')
})

test('the deck shown again, as a reconnect replays it, keeps the page', () => {
  const stamp = page.htmlStamp('<section>a</section>')
  assert.equal(page.htmlAction(stamp, { deck: true, html: '<section>a</section>' }), 'keep')
})

test('a changed deck reloads the page', () => {
  const stamp = page.htmlStamp('<section>a</section>')
  assert.equal(page.htmlAction(stamp, { deck: true, html: '<section>b</section>' }), 'reload')
})

test('a page instead of a deck reloads, also before any deck was shown', () => {
  const stamp = page.htmlStamp('<section>a</section>')
  assert.equal(page.htmlAction(stamp, { deck: false, html: '<p>a</p>' }), 'reload')
  assert.equal(page.htmlAction(null, { deck: false, html: '<p>a</p>' }), 'reload')
})

test('stamps tell decks apart that differ in one character', () => {
  assert.notEqual(page.htmlStamp('<section>ab</section>'), page.htmlStamp('<section>ba</section>'))
  assert.notEqual(page.htmlStamp('x'), page.htmlStamp('xx'))
  assert.equal(page.htmlStamp('<section>a</section>'), page.htmlStamp('<section>a</section>'))
})

// --- place across a reload -------------------------------------------------------

test('a place survives the reload with slide, fragment and what the page knew', () => {
  const place = {
    h: 2, v: 1, f: 0, stamp: 'k1', leads: true, cursor: { file: '/d/deck.adoc', line: 7 },
  }
  assert.deepEqual(page.parsePlace(page.placeText(place)), place)
})

test('a slide without fragments has no fragment index after the reload', () => {
  const place = { h: 3, v: 0, stamp: 'k1', leads: false, cursor: null }
  assert.deepEqual(page.parsePlace(page.placeText(place)), place)
})

test('a missing or broken place is none', () => {
  assert.equal(page.parsePlace(null), null)
  assert.equal(page.parsePlace('{'), null)
  assert.equal(page.parsePlace('{"h":"1","v":0,"stamp":"k"}'), null)
  assert.equal(page.parsePlace('{"h":1,"v":-1,"stamp":"k"}'), null)
  assert.equal(page.parsePlace('[1,2]'), null)
})

test('a place with a broken cursor keeps the slide and drops the cursor', () => {
  assert.deepEqual(page.parsePlace('{"h":1,"v":0,"stamp":"k","leads":true,"cursor":{"line":"x"}}'), {
    h: 1, v: 0, stamp: 'k', leads: true, cursor: null,
  })
})

// --- cursor after a reload -------------------------------------------------------

const CURSOR = { file: '/d/deck.adoc', line: 7 }

test('the stale cursor a reload replays is not followed while the page led', () => {
  const restored = { h: 4, v: 0, stamp: 'k', leads: true, cursor: CURSOR }
  assert.equal(page.staleCursor(restored, { file: '/d/deck.adoc', line: 7 }), true)
})

test('a cursor that moved after the reload is followed', () => {
  const restored = { h: 4, v: 0, stamp: 'k', leads: true, cursor: CURSOR }
  assert.equal(page.staleCursor(restored, { file: '/d/deck.adoc', line: 8 }), false)
  assert.equal(page.staleCursor(restored, { file: '/d/other.adoc', line: 7 }), false)
})

test('the cursor is followed when the page followed it before the reload', () => {
  const restored = { h: 4, v: 0, stamp: 'k', leads: false, cursor: CURSOR }
  assert.equal(page.staleCursor(restored, CURSOR), false)
  assert.equal(page.staleCursor(null, CURSOR), false)
})

// --- the scroll look's query ---

test('the scroll look loads the deck with reveal.js scroll view, compact', () => {
  assert.equal(page.lookSearch('', 'scroll'), '?view=scroll&scrollLayout=compact')
  assert.equal(page.lookSearch('?view=scroll&scrollLayout=compact', 'scroll'), '?view=scroll&scrollLayout=compact')
})

test('every other look loads the deck without scroll view', () => {
  for (const look of ['slides', 'notes', 'overview']) {
    assert.equal(page.lookSearch('?view=scroll&scrollLayout=compact', look), '')
    assert.equal(page.lookSearch('', look), '')
  }
})

test('the scroll look keeps the query parameters that are not its own', () => {
  assert.equal(page.lookSearch('?a=1', 'scroll'), '?a=1&view=scroll&scrollLayout=compact')
  assert.equal(page.lookSearch('?a=1&view=scroll&scrollLayout=compact', 'slides'), '?a=1')
})

// --- toolbar settings --------------------------------------------------------------

test('the toolbar settings survive the reload', () => {
  const settings = { follow: false, scrollEditor: true, jump: false, look: 'overview' }
  assert.deepEqual(page.parseSettings(page.settingsText(settings)), settings)
})

test('the deck look is slides, notes, overview or scroll, slides when unknown', () => {
  const look = (text) => page.parseSettings(text).look
  assert.equal(look('{"look":"notes"}'), 'notes')
  assert.equal(look('{"look":"overview"}'), 'overview')
  assert.equal(look('{"look":"scroll"}'), 'scroll')
  assert.equal(look('{"look":"grid"}'), 'slides')
  assert.equal(look(null), 'slides')
})

test('without stored settings every switch is on, as on the document page', () => {
  const all = { follow: true, scrollEditor: true, jump: true, look: 'slides' }
  assert.deepEqual(page.parseSettings(null), all)
  assert.deepEqual(page.parseSettings('nonsense'), all)
  assert.deepEqual(page.parseSettings('{"follow":"no"}'), all)
  assert.deepEqual(page.parseSettings('{"follow":false}'), { follow: false, scrollEditor: true, jump: true, look: 'slides' })
})
