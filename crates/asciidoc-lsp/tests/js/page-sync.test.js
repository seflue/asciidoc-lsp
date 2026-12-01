// Tests for the pure functions of assets/preview/page-sync.js.
// Run with `just test-js` (Node's built-in runner, no npm packages).
//
// Loaded like scroll-map.test.js: as a plain script in a context without
// `module`, so it publishes `AdocPageSync` on the global. Not covered: the
// DOM wiring in page.js (event listeners, timers, fetch).

'use strict'

const test = require('node:test')
const strict = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const vm = require('node:vm')

const SCRIPT = path.join(__dirname, '..', '..', 'assets', 'preview', 'page-sync.js')

const context = vm.createContext({})
vm.runInContext(fs.readFileSync(SCRIPT, 'utf8'), context, { filename: SCRIPT })
const sync = context.AdocPageSync

const assert = Object.assign(Object.create(strict), {
  deepEqual: (actual, expected, ...message) =>
    strict.deepEqual(JSON.parse(JSON.stringify(actual)), expected, ...message),
})

const MAIN = '/book/main.adoc'
const CHAPTER = '/book/chapter.adoc'
const TABLE = [CHAPTER]

// --- scroll gate -----------------------------------------------------------

function gate() {
  return sync.createScrollGate({ inputWindow: 600, echoWindow: 250, throttle: 100 })
}

test('a scroll without a user input before it is not sent', () => {
  const g = gate()
  assert.equal(g.onScroll(1000), 'drop')
})

test('a scroll right after a user input is sent', () => {
  const g = gate()
  g.userInput(1000)
  assert.equal(g.onScroll(1010), 'send')
})

test('a scroll long after the last user input is not sent', () => {
  const g = gate()
  g.userInput(1000)
  assert.equal(g.onScroll(1700), 'drop')
})

test('a held pointer (scrollbar drag) counts as input until it is released', () => {
  const g = gate()
  g.pointerDown(1000)
  assert.equal(g.onScroll(3000), 'send')
  g.pointerUp(3100)
  assert.equal(g.onScroll(3900), 'drop')
})

test('the page scrolling itself is never sent, even during user input', () => {
  const g = gate()
  g.userInput(1000)
  g.ownScroll(1010)
  assert.equal(g.onScroll(1020), 'drop')
  assert.equal(g.onScroll(1200), 'drop')
  assert.equal(g.onScroll(1270), 'send')
})

test('a reader scroll shortly after a cursor event waits for the echo window, then goes out', () => {
  const g = gate()
  g.cursorEvent(1000)
  g.userInput(1010)
  assert.equal(g.onScroll(1100), 'later')
  assert.equal(g.delay(1100), 150)
  assert.equal(g.onTimer(1250), 'send')
})

test('a reader input after the page followed the cursor is caught up after the window', () => {
  // G in the editor: the page follows at once, then the reader wheels.
  const g = gate()
  g.cursorEvent(1000)
  g.ownScroll(1000)
  assert.equal(g.onScroll(1005), 'drop', 'the follow scroll itself')
  g.userInput(1100)
  assert.equal(g.onScroll(1110), 'later')
  assert.equal(g.delay(1110), 140)
  assert.equal(g.onTimer(1250), 'send')
})

test('a trailing send whose timer fires a hair early waits instead of getting lost', () => {
  // Browsers coarsen the clock: the timer for delay 150 may read 1249.9.
  const g = gate()
  g.cursorEvent(1000)
  g.userInput(1010)
  assert.equal(g.onScroll(1100), 'later')
  assert.equal(g.onTimer(1249.9), 'later')
  assert.equal(g.delay(1249.9) > 0, true)
  assert.equal(g.onTimer(1250), 'send')
})

test('a focused-page scroll without input inside the echo window is dropped, not caught up', () => {
  // The page's own follow scroll while it has the focus must never go out.
  const g = gate()
  g.ownScroll(1000)
  assert.equal(g.onScroll(1010, true), 'drop')
  assert.equal(g.onTimer(1300), 'drop')
})

test('sends are throttled, and the last position follows after the window', () => {
  const g = gate()
  g.userInput(1000)
  assert.equal(g.onScroll(1000), 'send')
  assert.equal(g.onScroll(1030), 'later')
  assert.equal(g.onScroll(1060), 'later')
  assert.equal(g.delay(1060), 40)
  assert.equal(g.onTimer(1100), 'send')
  assert.equal(g.onTimer(1100), 'drop', 'one trailing send per window')
})

test('a trailing send is dropped if the editor moved in the meantime', () => {
  const g = gate()
  g.userInput(1000)
  g.onScroll(1000)
  g.onScroll(1050)
  g.cursorEvent(1080)
  assert.equal(g.onTimer(1100), 'drop')
})

test('the page follows no cursor shortly after it sent a scroll, and says when it will again', () => {
  const g = gate()
  assert.equal(g.followsCursor(1000), true)
  assert.equal(g.followDelay(1000), 0)
  g.userInput(1000)
  g.onScroll(1000)
  assert.equal(g.followsCursor(1100), false)
  assert.equal(g.followDelay(1100), 150)
  assert.equal(g.followsCursor(1260), true)
})

// --- files and anchors -------------------------------------------------------

test('a source index names the shown file or a file table entry', () => {
  assert.equal(sync.fileOfSrc(TABLE, MAIN, null), MAIN)
  assert.equal(sync.fileOfSrc(TABLE, MAIN, 0), CHAPTER)
  assert.equal(sync.fileOfSrc(TABLE, MAIN, 5), null)
})

test('the top anchor is the last one that starts at or above the viewport top', () => {
  const entries = [
    { line: 1, top: -900, bottom: 400 }, // section of the main file
    { line: 3, src: 0, top: -300, bottom: -10 },
    { line: 7, src: 0, top: -5, bottom: 120 },
    { line: 9, top: 130, bottom: 200 },
  ]
  assert.deepEqual(sync.topAnchor(entries, 0), { line: 7, src: 0, top: -5, bottom: 120 })
})

test('without an anchor above the viewport top, the header of the shown file is on top', () => {
  // The document title and header carry no anchor.
  const entries = [{ line: 4, src: 0, top: 50, bottom: 80 }]
  assert.deepEqual(sync.topAnchor(entries, 0), { line: 1 })
  assert.deepEqual(sync.topAnchor([], 0), { line: 1 })
})

test('included content stands for the include directive it comes through', () => {
  // main includes 0 at line 7 and 1 at line 9; 0 includes 2 at line 4.
  const includes = [
    { parent: null, line: 7, file: 0 },
    { parent: null, line: 9, file: 1 },
    { parent: 0, line: 4, file: 2 },
  ]
  assert.equal(sync.includeLineFor(includes, null, 0), 7)
  assert.equal(sync.includeLineFor(includes, null, 2), 7, 'through a nested include')
  assert.equal(sync.includeLineFor(includes, 0, 2), 4)
  assert.equal(sync.includeLineFor(includes, null, 1), 9)
  assert.equal(sync.includeLineFor(includes, 1, 2), null, 'not included there')
  const twice = includes.concat([{ parent: null, line: 11, file: 0 }])
  assert.equal(sync.includeLineFor(twice, null, 0), null, 'ambiguous: included twice')
})

test('a double-click target names its file and line', () => {
  assert.deepEqual(sync.clickTarget({ line: 12 }, TABLE, MAIN), { file: MAIN, line: 12 })
  assert.deepEqual(sync.clickTarget({ line: 3, src: 0 }, TABLE, MAIN), {
    file: CHAPTER,
    line: 3,
  })
  assert.equal(sync.clickTarget(null, TABLE, MAIN), null)
  assert.equal(sync.clickTarget({ line: 3, src: 4 }, TABLE, MAIN), null)
})

test('the banner names the top file when it is not the active one', () => {
  const top = { line: 3, src: 0 }
  assert.equal(sync.bannerFile(top, TABLE, MAIN, MAIN), CHAPTER)
  assert.equal(sync.bannerFile(top, TABLE, MAIN, CHAPTER), null)
  assert.equal(sync.bannerFile({ line: 2 }, TABLE, MAIN, MAIN), null)
  assert.equal(sync.bannerFile({ line: 2 }, TABLE, MAIN, CHAPTER), MAIN)
  assert.equal(sync.bannerFile(null, TABLE, MAIN, MAIN), null)
})

test('the banner shows the file name, not the path', () => {
  assert.equal(sync.baseName('/book/chapters/chapter-03.adoc'), 'chapter-03.adoc')
  assert.equal(sync.baseName('C:\\book\\ch.adoc'), 'ch.adoc')
})

// --- end of the page -----------------------------------------------------------

test('the page is at its end when the viewport reaches the bottom', () => {
  assert.equal(sync.atEnd(1200, 800, 2000), true)
  assert.equal(sync.atEnd(1199, 800, 2000), true, 'a pixel of rounding')
  assert.equal(sync.atEnd(1100, 800, 2000), false)
  assert.equal(sync.atEnd(0, 800, 600), false, 'a page that does not scroll has no end to report')
})

// --- reading line --------------------------------------------------------------

// The report's `line`, as before the placement existed: editors that do not
// know `place` put it at the top of their window.

test('the report\'s line is read on the reading line, a quarter down', () => {
  assert.deepEqual(sync.legacyReadingLine(500, 800, 4000), { y: 200, cursor: false })
})

test('at its top the report\'s line is the document start, with the cursor', () => {
  assert.deepEqual(sync.legacyReadingLine(0, 800, 4000), { y: 0, cursor: true })
})

test('at its end the report\'s line is the document end, with the cursor', () => {
  assert.deepEqual(sync.legacyReadingLine(3200, 800, 4000), { y: 800, cursor: true })
})

// --- reading ramp --------------------------------------------------------------

// A viewport of 800 with a toolbar of 40: 760 visible. A page of 4000 scrolls
// 3200, so the ramps are 760 long at either end.

test('at its top the page reads the document start, at fraction 0, right below the toolbar', () => {
  assert.deepEqual(sync.readPoint(0, 800, 4000, 40), { y: 40, frac: 0 })
})

test('the reading point rises from the top to the middle over the first ramp', () => {
  assert.deepEqual(sync.readPoint(190, 800, 4000, 40), { y: 135, frac: 0.125 })
  assert.deepEqual(sync.readPoint(380, 800, 4000, 40), { y: 230, frac: 0.25 })
  assert.deepEqual(sync.readPoint(760, 800, 4000, 40), { y: 420, frac: 0.5 })
})

test('in the middle of the page the reading point is the middle of the visible height', () => {
  assert.deepEqual(sync.readPoint(1500, 800, 4000, 40), { y: 420, frac: 0.5 })
  assert.deepEqual(sync.readPoint(2440, 800, 4000, 40), { y: 420, frac: 0.5 })
})

test('the reading point sinks to the bottom over the last ramp', () => {
  assert.deepEqual(sync.readPoint(2820, 800, 4000, 40), { y: 610, frac: 0.75 })
})

test('at its end the page reads the document end, at fraction 1', () => {
  assert.deepEqual(sync.readPoint(3200, 800, 4000, 40), { y: 800, frac: 1 })
  assert.deepEqual(sync.readPoint(3199, 800, 4000, 40), { y: 800, frac: 1 }, 'a pixel of rounding')
})

test('the ramp has no step at its borders', () => {
  const frac = (scrollY) => sync.readPoint(scrollY, 800, 4000, 40).frac
  assert.equal(Math.abs(frac(759) - frac(760)) < 0.001, true)
  assert.equal(Math.abs(frac(2440) - frac(2441)) < 0.001, true)
  assert.equal(frac(1) < 0.001, true)
  assert.equal(frac(3197) > 0.99, true)
})

test('the reading point leaves the top of the page without a step', () => {
  const y = (scrollY) => sync.readPoint(scrollY, 800, 4000, 40).y
  assert.equal(y(0), 40)
  assert.equal(Math.abs(y(1) - y(0)) < 1, true)
  assert.equal(Math.abs(y(759) - y(760)) < 1, true)
  assert.equal(Math.abs(y(2440) - y(2441)) < 1, true)
  assert.equal(Math.abs(y(3196) - y(3197)) < 1, true)
})

test('on a page shorter than two screens the ramps take half the scroll range each', () => {
  // 1000 high: 200 to scroll, ramps of 100.
  assert.equal(sync.readPoint(50, 800, 1000, 40).frac, 0.25)
  assert.equal(sync.readPoint(100, 800, 1000, 40).frac, 0.5)
  assert.equal(sync.readPoint(150, 800, 1000, 40).frac, 0.75)
  assert.equal(sync.readPoint(200, 800, 1000, 40).frac, 1)
})

test('a page that does not scroll reads its top only', () => {
  assert.deepEqual(sync.readPoint(0, 800, 600, 40), { y: 40, frac: 0 })
})

// --- jump detection --------------------------------------------------------------

// A viewport height (innerHeight) of 760. The tracker starts where the page
// stood on load.

test('a single scroll of up to one viewport height is a continuous follow with the fraction', () => {
  const t = sync.createMotionTracker(1000)
  t.scrolled(1760, 760, true)
  assert.deepEqual(t.motion(0.5), { frac: 0.5 })
  t.scrolled(1000, 760, true)
  assert.deepEqual(t.motion(0.5), { frac: 0.5 }, 'upwards too')
})

test('a single scroll of more than one viewport height is a jump', () => {
  const t = sync.createMotionTracker(1000)
  t.scrolled(1761, 760, true)
  assert.deepEqual(t.motion(0.5), { jump: true })
  const up = sync.createMotionTracker(2000)
  up.scrolled(500, 760, true)
  assert.deepEqual(up.motion(0.33), { jump: true }, 'upwards too')
})

test('a page step by PageDown or Space is never a jump', () => {
  // A step is about 0.9 of the viewport: more than the visible height below
  // a 100px toolbar (660), less than the viewport.
  const t = sync.createMotionTracker(1000)
  t.scrolled(1684, 760, true)
  assert.deepEqual(t.motion(0.5), { frac: 0.5 })
})

test('fast continuous scrolling stays continuous, however far it goes between reports', () => {
  const t = sync.createMotionTracker(0)
  for (let y = 700; y <= 4200; y += 700) t.scrolled(y, 760, true)
  assert.deepEqual(t.motion(0.5), { frac: 0.5 })
})

test('a jump followed by more scrolling before the report is still a jump', () => {
  const t = sync.createMotionTracker(0)
  t.scrolled(2000, 760, true)
  t.scrolled(2050, 760, true)
  t.scrolled(2100, 760, true)
  assert.deepEqual(t.motion(0.5), { jump: true })
})

test('after a report the next one counts afresh', () => {
  const t = sync.createMotionTracker(0)
  t.scrolled(2000, 760, true)
  t.settle(2000)
  t.scrolled(2100, 760, true)
  assert.deepEqual(t.motion(0.5), { frac: 0.5 })
})

test('the top and the end of the page are never a jump', () => {
  const t = sync.createMotionTracker(3000)
  t.scrolled(0, 760, true)
  assert.deepEqual(t.motion(0), { frac: 0 })
  t.scrolled(3200, 760, true)
  assert.deepEqual(t.motion(1), { frac: 1 })
})

test('the page\'s own scrolls are not the reader\'s jump', () => {
  const t = sync.createMotionTracker(0)
  // The page scrolls itself (a follow, a new conversion) and its scroll
  // event arrives afterwards; the reader then scrolls a little.
  t.settle(3000)
  t.scrolled(3000, 760, false)
  t.scrolled(3100, 760, true)
  assert.deepEqual(t.motion(0.5), { frac: 0.5 })
  // A scroll that is not the reader's (the browser clamping a page of
  // another height) moves the position without counting.
  t.scrolled(500, 760, false)
  t.scrolled(600, 760, true)
  assert.deepEqual(t.motion(0.5), { frac: 0.5 })
})

test('a page reloaded far down starts from where it stands', () => {
  const t = sync.createMotionTracker(2500)
  t.scrolled(2600, 760, true)
  assert.deepEqual(t.motion(0.5), { frac: 0.5 })
})

test('a jump reads its line at the top of the visible area, a follow at the reading point', () => {
  // A TOC click or an anchor jump puts its target right below the toolbar
  // (40 high); the reading point lies further down, in a short section
  // possibly already in the next one. The jump reads 2 px below the
  // toolbar, the same slack as `atEnd`.
  const t = sync.createMotionTracker(1000)
  t.scrolled(1100, 760, true)
  assert.equal(t.placeY({ y: 420, frac: 0.5 }, 40), 420)
  t.scrolled(3000, 760, true)
  assert.equal(t.placeY({ y: 420, frac: 0.5 }, 40), 42)
  assert.equal(t.placeY({ y: 800, frac: 1 }, 40), 800, 'the end of the page is no jump')
})

// --- the line the page reported --------------------------------------------------

test('a cursor on the line the page reported last, in the same file, is that line', () => {
  const m = sync.createReportedLine()
  assert.equal(m.holds(MAIN, 12), false, 'nothing reported yet')
  m.reported(MAIN, 12)
  m.cursorOn(MAIN, 12)
  assert.equal(m.holds(MAIN, 12), true)
  m.cursorOn(MAIN, 12)
  assert.equal(m.holds(MAIN, 12), true, 'a cursor on the same line again, after a re-render too')
  assert.equal(m.holds(CHAPTER, 12), false, 'another file')
})

test('a cursor on another line or file forgets the reported line', () => {
  const m = sync.createReportedLine()
  m.reported(MAIN, 12)
  m.cursorOn(MAIN, 13)
  assert.equal(m.holds(MAIN, 12), false)
  m.reported(MAIN, 12)
  m.cursorOn(CHAPTER, 12)
  assert.equal(m.holds(MAIN, 12), false)
})

test('the page\'s own scroll, a reader\'s scroll without place or a switch to another document forgets the reported line', () => {
  const m = sync.createReportedLine()
  m.reported(MAIN, 12)
  m.forget()
  assert.equal(m.holds(MAIN, 12), false)
})

test('a later report replaces the line', () => {
  const m = sync.createReportedLine()
  m.reported(MAIN, 12)
  m.reported(MAIN, 20)
  assert.equal(m.holds(MAIN, 12), false)
  assert.equal(m.holds(MAIN, 20), true)
})

test('an include directive line is one of the file\'s own include table entries', () => {
  const includes = [
    { parent: null, line: 10, file: 0 },
    { parent: 0, line: 4, file: 1 },
  ]
  assert.equal(sync.isIncludeLine(includes, null, 10), true)
  assert.equal(sync.isIncludeLine(includes, null, 4), false)
  assert.equal(sync.isIncludeLine(includes, 0, 4), true)
  assert.equal(sync.isIncludeLine(includes, 0, 10), false)
})

// --- following the cursor --------------------------------------------------------

// A visible height of 800 below the toolbar: the comfort band runs from 120
// to 680. `targetY` and `headingY` count from the top of the visible area;
// `by` is how far the page scrolls.

function follow(o) {
  return sync.followAction(Object.assign(
    { line: 7, lastLine: 20, include: false, visibleHeight: 800, frac: null, headingY: null, pageFrac: 0.5 },
    { targetEndY: o.targetY },
    o
  ))
}

test('a cursor on the last line takes the page to its end', () => {
  assert.deepEqual(follow({ line: 20, targetY: 300 }), { action: 'end' })
})

test('a cursor on an include directive brings its chapter to the top unless it starts above the band', () => {
  const at = (targetY) => follow({ include: true, targetY: targetY })
  assert.deepEqual(at(0), { action: 'none' })
  assert.deepEqual(at(120), { action: 'none' })
  assert.deepEqual(at(121), { action: 'include', by: 121 })
  assert.deepEqual(at(-40), { action: 'include', by: -40 })
  assert.deepEqual(at(900), { action: 'include', by: 900 })
})

test('a target inside the comfort band keeps the page still', () => {
  for (const targetY of [120, 400, 680]) {
    assert.deepEqual(follow({ targetY: targetY, frac: 0.9, headingY: 0 }), { action: 'none' })
  }
})

test('a visible target outside the band scrolls only as far as the nearer band edge', () => {
  assert.deepEqual(follow({ targetY: 50 }), { action: 'edge', by: -70 })
  assert.deepEqual(follow({ targetY: 0 }), { action: 'edge', by: -120 })
  assert.deepEqual(follow({ targetY: 700 }), { action: 'edge', by: 20 })
  assert.deepEqual(follow({ targetY: 799, headingY: 600 }), { action: 'edge', by: 119 }, 'no heading snap')
})

test('near the top or the end of the page the band reaches out to the page\'s reading fraction', () => {
  // At fraction 0.05 the band runs from 40, at 0.95 down to 760.
  assert.deepEqual(follow({ pageFrac: 0.05, targetY: 40 }), { action: 'none' })
  assert.deepEqual(follow({ pageFrac: 0.05, targetY: 20 }), { action: 'edge', by: -20 })
  assert.deepEqual(follow({ pageFrac: 0.95, targetY: 760 }), { action: 'none' })
  assert.deepEqual(follow({ pageFrac: 0.95, targetY: 790 }), { action: 'edge', by: 30 })
  assert.deepEqual(follow({ pageFrac: 0, targetY: 0 }), { action: 'none' }, 'the top of the page')
})

test('a cursor on the line the page reported keeps the page still while the line is in view', () => {
  // The page reports the line under its reading point, rounded down: it can
  // start far above the point, above the visible area even, or end below
  // the band.
  assert.deepEqual(follow({ reported: true, targetY: -300, targetEndY: 500 }), { action: 'none', reported: true })
  assert.deepEqual(follow({ reported: true, targetY: 30, targetEndY: 50 }), { action: 'none', reported: true })
  assert.deepEqual(follow({ reported: true, targetY: 750, targetEndY: 790 }), { action: 'none', reported: true })
  assert.deepEqual(follow({ reported: true, targetY: 900, targetEndY: 950 }), { action: 'jump', by: 500 }, 'out of view below')
  assert.deepEqual(follow({ reported: true, targetY: -100, targetEndY: 0 }), { action: 'jump', by: -500 }, 'out of view above')
})

test('a reported include directive keeps the page still, unreported it shows its chapter', () => {
  assert.deepEqual(follow({ include: true, reported: true, targetY: 300, targetEndY: 400 }), { action: 'none', reported: true })
  assert.deepEqual(follow({ include: true, targetY: 300, targetEndY: 400 }), { action: 'include', by: 300 })
  assert.deepEqual(follow({ include: true, reported: true, targetY: 900, targetEndY: 950 }), { action: 'include', by: 900 }, 'out of view')
})

test('the reported line keeps the page still on the first follow too', () => {
  assert.deepEqual(follow({ opening: true, reported: true, targetY: 50, targetEndY: 90, frac: 0.5 }), { action: 'none', reported: true })
})

test('a target out of view jumps to the editor\'s fraction, clamped into the band', () => {
  assert.deepEqual(follow({ targetY: 2000, frac: 0.3 }), { action: 'jump', by: 1760 })
  assert.deepEqual(follow({ targetY: 2000, frac: 0.05 }), { action: 'jump', by: 1880 })
  assert.deepEqual(follow({ targetY: 2000, frac: 0.95 }), { action: 'jump', by: 1320 })
  assert.deepEqual(follow({ targetY: -500, frac: 0.5 }), { action: 'jump', by: -900 })
})

test('without the editor\'s fraction a jump centres the target', () => {
  assert.deepEqual(follow({ targetY: 2000 }), { action: 'jump', by: 1600 })
  assert.deepEqual(follow({ targetY: -1 }), { action: 'jump', by: -401 })
})

test('a jump snaps the heading above to the top when the target stays inside the band', () => {
  assert.deepEqual(follow({ targetY: 2000, frac: 0.3, headingY: 1500 }), { action: 'snap', by: 1500 })
  assert.deepEqual(follow({ targetY: 2000, frac: 0.3, headingY: 1320 }), { action: 'snap', by: 1320 }, 'on the band edge')
  assert.deepEqual(follow({ targetY: 2000, frac: 0.3, headingY: 1319 }), { action: 'jump', by: 1760 }, 'too long a section')
  assert.deepEqual(follow({ targetY: -500, headingY: -500 }), { action: 'snap', by: -500 }, 'on the heading itself')
})

test('the first follow after the page opened places the target like a jump, even in view', () => {
  assert.deepEqual(follow({ opening: true, targetY: 400, frac: 0.3 }), { action: 'jump', by: 160 })
  assert.deepEqual(follow({ opening: true, targetY: 50, frac: 0.95 }), { action: 'jump', by: -630 })
  assert.deepEqual(follow({ opening: true, targetY: 400 }), { action: 'jump', by: 0 }, 'centred without a fraction')
  assert.deepEqual(follow({ opening: true, targetY: 400, frac: 0.3, headingY: 100 }), { action: 'snap', by: 100 })
})

test('the first follow keeps the end and the include rule', () => {
  assert.deepEqual(follow({ opening: true, line: 20, targetY: 300 }), { action: 'end' })
  assert.deepEqual(follow({ opening: true, include: true, targetY: 60 }), { action: 'none' })
})

test('the heading above a target is the nearest section container at or above it, of any file', () => {
  const entries = [
    { line: 5, top: 100, what: 'sect1 data-line-5' },
    { line: 7, top: 150, what: 'paragraph data-line-7' },
    { line: 3, src: 0, top: 300, what: 'sect2 data-src-0 data-line-3' },
    { line: 9, top: 310, what: 'sectionbody data-line-9' },
    { line: 11, top: 400, what: 'sect1 data-line-11' },
  ]
  assert.equal(sync.headingAbove(entries, 320), 300)
  assert.equal(sync.headingAbove(entries, 300), 300)
  assert.equal(sync.headingAbove(entries, 299), 100)
  assert.equal(sync.headingAbove(entries, 50), null)
})

// --- round trip over chapter boundaries -----------------------------------------

{
  const MAP = path.join(__dirname, '..', '..', 'assets', 'preview', 'scroll-map.js')
  vm.runInContext(fs.readFileSync(MAP, 'utf8'), context, { filename: MAP })
  const map = context.AdocScrollMap

  // An overview file of 13 lines: preamble on line 5, chapters included on
  // lines 7, 9 and 11 (file 0, 1, 2), each rendered 1000 px high, one block
  // per 100 px, chapter 0 starting at 200. Page coordinates (scrollY 0).
  const includes = [7, 9, 11].map((line, file) => ({ parent: null, line: line, file: file }))
  const pageEntries = [{ line: 5, top: 100, bottom: 200 }]
  for (let file = 0; file < 3; file++) {
    for (let block = 0; block < 10; block++) {
      const top = 200 + file * 1000 + block * 100
      pageEntries.push({ line: 1 + block * 3, src: file, top: top, bottom: top + 100 })
    }
  }
  const LINES = 13
  const VIEWPORT = 800
  const PAGE_HEIGHT = 3300
  const anchorsAt = (scrollY) =>
    map.withSentinel(
      map.withPageTop(
        map.fileAnchorsWithIncludes(
          pageEntries.map((e) => Object.assign({}, e, { top: e.top - scrollY, bottom: e.bottom - scrollY })),
          includes,
          null
        ),
        scrollY
      ),
      LINES,
      PAGE_HEIGHT - scrollY
    )
  const reportAt = (scrollY) => {
    const point = sync.readPoint(scrollY, VIEWPORT, PAGE_HEIGHT, 0)
    return Math.max(1, Math.floor(map.sourceLineAtViewportTop(anchorsAt(scrollY), point.y)))
  }

  test('a cursor on an include directive shows its chapter, and the page reports it back', () => {
    // The last chapter cannot reach the top: the page ends first. Its end is
    // covered by the last line, see below.
    for (const line of [7, 9]) {
      const scrollY = map.scrollTopForLine(anchorsAt(0), 0, line)
      assert.equal(reportAt(scrollY), line, `chapter at line ${line}`)
    }
  })

  test('a chapter becomes current when its start crosses the reading point, both ways', () => {
    // Chapter 1 (line 9) starts at 1200; from scrollY 800 on, the reading
    // point is the middle of the viewport, 400 below scrollY.
    assert.equal(reportAt(799), 7)
    assert.equal(reportAt(800), 9)
    assert.equal(reportAt(801), 9)
    assert.equal(reportAt(799), 7, 'scrolling back up')
  })

  test('at its top the page reports line 1 when the header reaches below the toolbar', () => {
    // A header (title, attributes) 150 px high above the first block, on
    // line 4, under a toolbar of 40: the reading point lies in the header.
    const own = [{ line: 4, top: 150 }, { line: 8, top: 300 }]
    const point = sync.readPoint(0, VIEWPORT, PAGE_HEIGHT, 40)
    assert.equal(Math.floor(map.sourceLineAtViewportTop(map.withPageTop(own, 0), point.y)), 1)
  })

  // A plain document under a toolbar of 40, 800 high (760 visible): a
  // header, then line 2 + 3k at 150 + 100k, 4000 px high (ramps of 760).
  // `tall` has a line per block, line 2 + k, and stretches line 8 (k = 6)
  // to 900 px, an image. The page reports
  // the line on its reading point (`place.line`); the editor puts it at the
  // page's fraction and, after the reader's next key, reports a cursor.
  const plain = (tall) => {
    const own = []
    for (let k = 0; k < 38; k++) own.push({ line: 2 + (tall ? 1 : 3) * k, top: 150 + 100 * k + (tall && k > 6 ? 800 : 0) })
    return (scrollY) => map.withPageTop(own.map((a) => ({ line: a.line, top: a.top - scrollY })), scrollY)
  }
  const placedAt = (at, scrollY) => {
    const point = sync.readPoint(scrollY, 800, 4000, 40)
    return { point: point, line: Math.max(1, Math.floor(map.sourceLineAtViewportTop(at(scrollY), point.y))) }
  }
  const followAt = (at, scrollY, line, reported) => {
    const top = map.scrollTopForLine(at(scrollY), scrollY, line)
    const end = map.scrollTopForLine(at(scrollY), scrollY, line + 1)
    return sync.followAction({
      line: line, lastLine: 200, include: false, visibleHeight: 760,
      targetY: top - scrollY - 40, targetEndY: end - scrollY - 40,
      frac: sync.readPoint(scrollY, 800, 4000, 40).frac, headingY: null,
      pageFrac: sync.readPoint(scrollY, 800, 4000, 40).frac, reported: reported,
    })
  }

  test('a line the page reported near its top or end, placed there by the editor, keeps the page still', () => {
    const at = plain(false)
    for (const scrollY of [76, 3124]) {
      const memory = sync.createReportedLine()
      const { point, line } = placedAt(at, scrollY)
      memory.reported(MAIN, line)
      memory.cursorOn(MAIN, line)
      assert.deepEqual(
        followAt(at, scrollY, line, memory.holds(MAIN, line)), { action: 'none', reported: true },
        `fraction ${point.frac}, line ${line}`
      )
    }
  })

  test('a tall line the page reported mid-page keeps the page still, though it starts far above', () => {
    // At scrollY 900 the reading point lies at page Y 1320, inside the
    // image (750 to 1650), whose top is above the visible area.
    const at = plain(true)
    const memory = sync.createReportedLine()
    const { point, line } = placedAt(at, 900)
    assert.equal(point.frac, 0.5)
    assert.equal(line, 8)
    memory.reported(MAIN, line)
    memory.cursorOn(MAIN, line)
    assert.deepEqual(followAt(at, 900, line, memory.holds(MAIN, line)), { action: 'none', reported: true })
    assert.deepEqual(followAt(at, 900, line, false), { action: 'jump', by: -570 }, 'by its position alone')
  })

  test('after the reported line the cursor on another line follows the band rules again', () => {
    const at = plain(true)
    const memory = sync.createReportedLine()
    memory.reported(MAIN, 8)
    memory.cursorOn(MAIN, 9)
    // Line 9 starts below the band, in view.
    assert.deepEqual(followAt(at, 900, 9, memory.holds(MAIN, 9)), { action: 'edge', by: 64 })
    memory.cursorOn(MAIN, 8)
    assert.deepEqual(followAt(at, 900, 8, memory.holds(MAIN, 8)), { action: 'jump', by: -570 }, 'back on it')
  })

  test('after the page scrolled itself the reported line is just a line', () => {
    const at = plain(true)
    const memory = sync.createReportedLine()
    memory.reported(MAIN, 8)
    memory.forget()
    memory.cursorOn(MAIN, 8)
    assert.deepEqual(followAt(at, 900, 8, memory.holds(MAIN, 8)), { action: 'jump', by: -570 })
  })

  test('the top and the end of the page report the first and last line', () => {
    assert.equal(reportAt(0), 1)
    assert.equal(reportAt(PAGE_HEIGHT - VIEWPORT), LINES)
  })

  // The report's `line` on the reading line, as before the placement.
  const lineAt = (scrollY) => {
    const point = sync.legacyReadingLine(scrollY, VIEWPORT, PAGE_HEIGHT)
    return Math.max(1, Math.floor(map.sourceLineAtViewportTop(anchorsAt(scrollY), point.y)))
  }

  test('the report\'s line changes chapter where its start crosses the reading line, both ways', () => {
    // Chapter 1 (line 9) starts at 1200; the reading line is 200 below scrollY.
    assert.equal(lineAt(999), 7)
    assert.equal(lineAt(1000), 9)
    assert.equal(lineAt(1001), 9)
    assert.equal(lineAt(999), 7, 'scrolling back up')
  })

  test('the report\'s line is the first and last line at the top and the end of the page', () => {
    assert.equal(lineAt(0), 1)
    assert.equal(lineAt(PAGE_HEIGHT - VIEWPORT), LINES)
  })
}

// --- focus ---------------------------------------------------------------------

test('a scroll while the page has the focus counts as the reader\'s, without an input event', () => {
  // A key handler of a browser extension (Surfingkeys j/k) swallows the key
  // and scrolls by script: the page sees the scroll only.
  const g = gate()
  assert.equal(g.onScroll(1000, true), 'send')
  assert.equal(g.onScroll(2000, false), 'drop', 'without the focus it needs an input event')
})

test('the focus does not lift the echo window or the page\'s own scroll', () => {
  const g = gate()
  g.cursorEvent(1000)
  assert.equal(g.onScroll(1100, true), 'drop')
  g.ownScroll(2000)
  assert.equal(g.onScroll(2100, true), 'drop')
})

// --- edges of a chapter --------------------------------------------------------

test('a reading point outside the editor\'s chapter lies above or below it', () => {
  // Main preamble, chapter 0 (which includes file 2), chapter 1.
  const entries = [
    { line: 5, top: 0 },
    { line: 1, src: 0, top: 100 },
    { line: 1, src: 2, top: 200 },
    { line: 9, src: 0, top: 300 },
    { line: 1, src: 1, top: 400 },
  ]
  const includes = [
    { parent: null, line: 7, file: 0 },
    { parent: 0, line: 4, file: 2 },
    { parent: null, line: 9, file: 1 },
  ]
  assert.equal(sync.chapterEdge(entries, includes, 0, 50), 'above')
  assert.equal(sync.chapterEdge(entries, includes, 0, 150), null)
  assert.equal(sync.chapterEdge(entries, includes, 0, 250), null, 'its own include')
  assert.equal(sync.chapterEdge(entries, includes, 0, 450), 'below')
  assert.equal(sync.chapterEdge(entries, includes, 1, 350), 'above')
  assert.equal(sync.chapterEdge(entries, includes, 5, 350), null, 'a file the page does not show')
})

// --- who leads ---------------------------------------------------------------------

test('after the page posted a report, it leads until the editor reports a cursor of its own', () => {
  // The editor reports no move it was made to do, so the last cursor the
  // page knows is stale while it leads: following it would jump back.
  const g = gate()
  assert.equal(g.pageLeads(), false)
  g.userInput(1000)
  assert.equal(g.onScroll(1000), 'send')
  assert.equal(g.pageLeads(), false, 'a send the page did not post does not lead')
  g.reported()
  assert.equal(g.pageLeads(), true)
  g.cursorEvent(2000)
  assert.equal(g.pageLeads(), false)
})
