// Tests for the pure functions of assets/preview/deck-map.js.
// Run with `just test-js` (Node's built-in runner, no npm packages).
//
// Loaded like scroll-map.test.js: as a plain script in a context without
// `module`, so it publishes `AdocDeckMap` on the global. Elements are plain
// objects with the fields the outline reads from a DOM element. Not covered:
// deck-page.js and everything that touches reveal.js or the DOM.

'use strict'

const test = require('node:test')
const strict = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const vm = require('node:vm')

const SCRIPT = path.join(__dirname, '..', '..', 'assets', 'preview', 'deck-map.js')

const context = vm.createContext({})
vm.runInContext(fs.readFileSync(SCRIPT, 'utf8'), context, { filename: SCRIPT })
const map = context.AdocDeckMap

// Objects built inside the vm context have that realm's prototypes, which
// deepStrictEqual rejects; compare plain copies.
const assert = Object.assign(Object.create(strict), {
  deepEqual: (actual, expected, ...message) =>
    strict.deepEqual(JSON.parse(JSON.stringify(actual)), expected, ...message),
})

/** A DOM-like element: tag name, class attribute, other attributes, children. */
function el(tagName, className, children, attributes) {
  const attrs = attributes || {}
  return {
    tagName: tagName.toUpperCase(),
    className: className,
    children: children || [],
    getAttribute: (name) => (name in attrs ? attrs[name] : null),
  }
}

// The deck of tests/fixtures/deck_slides as asciidoctor-revealjs 6.0.1
// writes it with sourceline.rb, slides element `<div class="slides">`:
//
//   1 = Deck Title             title slide, no marker
//   2 include::header.adoc[]   attributes only, renders nothing
//   4 == First                 data-line-4
//   6 Plain text.              data-line-6
//   8 [%step]
//   9 * one                    ulist data-line-9, <li class="fragment">
//  10 * two                    with an empty <span class="data-line-N">
//  11 * three                  first in the item's <p>
//  13 [.notes]                 <aside class="notes">, no marker
//  15 Speaker note.            data-line-15 inside the aside
//  18 == Second                data-line-18, in a bare vertical wrapper
//  20 image::...               data-line-20
//  22 === Second Down          data-line-22
//  24 Vertical text.           data-line-24
//  26 include::slides/more.adoc[]
//     more.adoc 1 == Third     data-src-0 data-line-1
//     more.adoc 3 From ...     data-src-0 data-line-3
const FIXTURE_SECTIONS = [
  el('section', 'title', [el('h1', '')], { 'data-state': 'title' }),
  el('section', 'data-line-4', [
    el('h2', ''),
    el('div', 'slide-content', [
      el('div', 'paragraph data-line-6', [el('p', '')]),
      el('div', 'ulist data-line-9', [el('ul', '', [
        el('li', 'fragment', [el('p', '', [el('span', 'data-line-9')])]),
        el('li', 'fragment', [el('p', '', [el('span', 'data-line-10')])]),
        el('li', 'fragment', [el('p', '', [el('span', 'data-line-11')])]),
      ])]),
      el('aside', 'notes', [el('div', 'paragraph data-line-15', [el('p', '')])]),
    ]),
  ]),
  el('section', '', [
    el('section', 'data-line-18', [
      el('h2', ''),
      el('div', 'slide-content', [el('div', 'imageblock data-line-20', [el('img', '')])]),
    ]),
    el('section', 'data-line-22', [
      el('h2', ''),
      el('div', 'slide-content', [el('div', 'paragraph data-line-24', [el('p', '')])]),
    ]),
  ]),
  el('section', 'data-src-0 data-line-1', [
    el('h2', ''),
    el('div', 'slide-content', [el('div', 'paragraph data-src-0 data-line-3', [el('p', '')])]),
  ]),
]

test('script publishes AdocDeckMap on the global like in the browser', () => {
  assert.equal(typeof map, 'object')
  for (const name of ['outlineFromSections', 'outlineFromScrollSlides', 'indicesForLine', 'sourceForIndices']) {
    assert.equal(typeof map[name], 'function', name)
  }
})

// reveal.js's scroll view: every slide on its own page, the stacks gone,
// its place kept in data-index-h and data-index-v.
function scrollSlides(sections) {
  const slides = []
  sections.forEach((section, h) => {
    const inner = section.children.filter((child) => child.tagName === 'SECTION')
    const flat = inner.length === 0 ? [section] : inner
    flat.forEach((slide, v) => {
      const attrs = { 'data-index-h': String(h), 'data-index-v': String(v) }
      // In place: the outline refers to the slide elements themselves.
      const getAttribute = slide.getAttribute
      slide.getAttribute = (name) => (name in attrs ? attrs[name] : getAttribute(name))
      slides.push(slide)
    })
  })
  return slides
}

test("the scroll view's slides give the outline their stacks give", () => {
  assert.deepEqual(
    map.outlineFromScrollSlides(scrollSlides(FIXTURE_SECTIONS)),
    JSON.parse(JSON.stringify(map.outlineFromSections(FIXTURE_SECTIONS)))
  )
})

test('a line in a horizontal slide maps to that slide', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.deepEqual(map.indicesForLine(outline, [], null, 4), { h: 1, v: 0, f: -1 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 6), { h: 1, v: 0, f: -1 })
})

test('header lines map to the title slide, which has no fragments', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.deepEqual(map.indicesForLine(outline, [], null, 1), { h: 0, v: 0 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 3), { h: 0, v: 0 })
})

test('lines of vertical slides map to their stack and position in it', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.deepEqual(map.indicesForLine(outline, [], null, 18), { h: 2, v: 0 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 20), { h: 2, v: 0 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 22), { h: 2, v: 1 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 25), { h: 2, v: 1 })
})

test('a line in a .notes block maps to its slide, past the fragments before it', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  // [.notes] at 13 has no marker, its paragraph at 15 has one.
  assert.deepEqual(map.indicesForLine(outline, [], null, 13), { h: 1, v: 0, f: 2 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 15), { h: 1, v: 0, f: 2 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 16), { h: 1, v: 0, f: 2 })
})

// A slide of %step paragraphs: each block is a fragment with its own marker.
//   1 == Steps   3 [%step] para   6 [%step] para   9 [%step] para
function stepSlide(attributes) {
  const attrs = attributes || [{}, {}, {}]
  return [el('section', 'data-line-1', [
    el('h2', ''),
    el('div', 'slide-content', [
      el('div', 'paragraph fragment data-line-4', [el('p', '')], attrs[0]),
      el('div', 'paragraph fragment data-line-7', [el('p', '')], attrs[1]),
      el('div', 'paragraph fragment data-line-10', [el('p', '')], attrs[2]),
    ]),
  ])]
}

test('%step fragments without an index reveal up to the one at or before the cursor', () => {
  const outline = map.outlineFromSections(stepSlide())
  assert.deepEqual(map.indicesForLine(outline, [], null, 1), { h: 0, v: 0, f: -1 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 3), { h: 0, v: 0, f: -1 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 4), { h: 0, v: 0, f: 0 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 8), { h: 0, v: 0, f: 1 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 10), { h: 0, v: 0, f: 2 })
})

test('data-fragment-index orders fragments first, the others follow in DOM order', () => {
  // [step=2], none, [step=1]: reveal.js shows the third block first, then
  // the first, then the second.
  const outline = map.outlineFromSections(stepSlide([
    { 'data-fragment-index': '2' }, {}, { 'data-fragment-index': '1' },
  ]))
  assert.deepEqual(map.indicesForLine(outline, [], null, 4), { h: 0, v: 0, f: 1 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 7), { h: 0, v: 0, f: 2 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 10), { h: 0, v: 0, f: 0 })
})

test('fragments with the same data-fragment-index share one step', () => {
  const outline = map.outlineFromSections(stepSlide([
    { 'data-fragment-index': '1' }, { 'data-fragment-index': '1' }, {},
  ]))
  assert.deepEqual(map.indicesForLine(outline, [], null, 4), { h: 0, v: 0, f: 0 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 7), { h: 0, v: 0, f: 0 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 10), { h: 0, v: 0, f: 1 })
})

test('a list item fragment takes the line of the marker in its text', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.deepEqual(map.indicesForLine(outline, [], null, 8), { h: 1, v: 0, f: -1 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 9), { h: 1, v: 0, f: 0 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 10), { h: 1, v: 0, f: 1 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 11), { h: 1, v: 0, f: 2 })
  assert.deepEqual(map.sourceForIndices(outline, { h: 1, v: 0, f: 0 }), { src: null, line: 9 })
  assert.deepEqual(map.sourceForIndices(outline, { h: 1, v: 0, f: 1 }), { src: null, line: 10 })
  assert.deepEqual(map.sourceForIndices(outline, { h: 1, v: 0, f: 2 }), { src: null, line: 11 })
})

test('a fragment without any marker in it takes the line of its list', () => {
  const outline = map.outlineFromSections([el('section', 'data-line-1', [
    el('div', 'ulist data-line-4', [el('ul', '', [
      el('li', 'fragment', [el('p', '')]),
      el('li', 'fragment', [el('p', '')]),
    ])]),
  ])])
  assert.deepEqual(map.indicesForLine(outline, [], null, 5), { h: 0, v: 0, f: 1 })
  assert.deepEqual(map.sourceForIndices(outline, { h: 0, v: 0, f: 1 }), { src: null, line: 4 })
})

test('list items with a marker of their own map one by one', () => {
  const outline = map.outlineFromSections([el('section', 'data-line-1', [
    el('div', 'ulist data-line-4', [el('ul', '', [
      el('li', 'fragment data-line-4'),
      el('li', 'fragment data-line-5'),
      el('li', 'fragment data-line-6'),
    ])]),
  ])])
  assert.deepEqual(map.indicesForLine(outline, [], null, 3), { h: 0, v: 0, f: -1 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 4), { h: 0, v: 0, f: 0 })
  assert.deepEqual(map.indicesForLine(outline, [], null, 6), { h: 0, v: 0, f: 2 })
})

// The fixture's include table: header.adoc (file 1) on line 2, more.adoc
// (file 0) on line 26.
const FIXTURE_INCLUDES = [
  { parent: null, line: 2, file: 1 },
  { parent: null, line: 26, file: 0 },
]

// An included file whose list ends in a fragment a script added (the
// slidekit's spotlight step): it has no marker and takes the list's line,
// which falls behind the items before it on the same slide.
test('a fragment that falls back on its slide does not end an included file', () => {
  const outline = map.outlineFromSections([
    el('section', 'data-src-0 data-line-2', [
      el('div', 'olist data-src-0 data-line-10', [
        el('ol', '', [
          el('li', 'fragment', [el('p', '', [el('span', 'data-src-0 data-line-10')])], { 'data-fragment-index': '0' }),
          el('li', 'fragment', [el('p', '', [el('span', 'data-src-0 data-line-12')])], { 'data-fragment-index': '1' }),
        ]),
        el('span', 'fragment spot-end', [], { 'data-fragment-index': '2' }),
      ]),
    ]),
    el('section', 'data-src-0 data-line-15', [el('div', 'listingblock data-src-0 data-line-18')]),
  ])
  const includes = [{ parent: null, line: 3, file: 0 }]
  assert.deepEqual(map.indicesForLine(outline, includes, 0, 12), { h: 0, v: 0, f: 1 })
  assert.deepEqual(map.indicesForLine(outline, includes, 0, 15), { h: 1, v: 0 })
  assert.deepEqual(map.indicesForLine(outline, includes, 0, 20), { h: 1, v: 0 })
})

test('lines of an included file map to the slides of its content', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.deepEqual(map.indicesForLine(outline, FIXTURE_INCLUDES, 0, 1), { h: 3, v: 0 })
  assert.deepEqual(map.indicesForLine(outline, FIXTURE_INCLUDES, 0, 4), { h: 3, v: 0 })
})

test('an include directive maps to the slide its content starts on', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.deepEqual(map.indicesForLine(outline, FIXTURE_INCLUDES, null, 26), { h: 3, v: 0 })
  assert.deepEqual(map.indicesForLine(outline, FIXTURE_INCLUDES, null, 27), { h: 3, v: 0 })
})

test('an included file that renders nothing maps through its directive', () => {
  // header.adoc holds attributes only; its directive stands in the header.
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.deepEqual(map.indicesForLine(outline, FIXTURE_INCLUDES, 1, 2), { h: 0, v: 0 })
  assert.deepEqual(map.indicesForLine(outline, FIXTURE_INCLUDES, null, 2), { h: 0, v: 0 })
})

test('a file the deck does not show maps nowhere', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.equal(map.indicesForLine(outline, FIXTURE_INCLUDES, 7, 1), null)
  assert.equal(map.indicesForLine([], [], null, 1), null)
})

// --- deck -> source --------------------------------------------------------

test('a slide maps to its section line, the title slide to the first line', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.deepEqual(map.sourceForIndices(outline, { h: 0, v: 0 }), { src: null, line: 1 })
  assert.deepEqual(map.sourceForIndices(outline, { h: 1, v: 0 }), { src: null, line: 4 })
  assert.deepEqual(map.sourceForIndices(outline, { h: 1, v: 0, f: -1 }), { src: null, line: 4 })
})

test('vertical slides map to their own section lines', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.deepEqual(map.sourceForIndices(outline, { h: 2, v: 0 }), { src: null, line: 18 })
  assert.deepEqual(map.sourceForIndices(outline, { h: 2, v: 1 }), { src: null, line: 22 })
})

test('a slide from an included file maps to that file', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.deepEqual(map.sourceForIndices(outline, { h: 3, v: 0 }), { src: 0, line: 1 })
})

test('a shown fragment maps to its own line', () => {
  const outline = map.outlineFromSections(stepSlide())
  assert.deepEqual(map.sourceForIndices(outline, { h: 0, v: 0, f: 0 }), { src: null, line: 4 })
  assert.deepEqual(map.sourceForIndices(outline, { h: 0, v: 0, f: 2 }), { src: null, line: 10 })
})

test('a fragment index counts in reveal.js order, a shared one maps to its first block', () => {
  const ordered = map.outlineFromSections(stepSlide([
    { 'data-fragment-index': '2' }, {}, { 'data-fragment-index': '1' },
  ]))
  assert.deepEqual(map.sourceForIndices(ordered, { h: 0, v: 0, f: 0 }), { src: null, line: 10 })
  assert.deepEqual(map.sourceForIndices(ordered, { h: 0, v: 0, f: 1 }), { src: null, line: 4 })
  assert.deepEqual(map.sourceForIndices(ordered, { h: 0, v: 0, f: 2 }), { src: null, line: 7 })
  const shared = map.outlineFromSections(stepSlide([
    { 'data-fragment-index': '1' }, { 'data-fragment-index': '1' }, {},
  ]))
  assert.deepEqual(map.sourceForIndices(shared, { h: 0, v: 0, f: 0 }), { src: null, line: 4 })
  assert.deepEqual(map.sourceForIndices(shared, { h: 0, v: 0, f: 1 }), { src: null, line: 10 })
})

test('indices the deck does not have map nowhere', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  assert.equal(map.sourceForIndices(outline, { h: 9, v: 0 }), null)
  assert.equal(map.sourceForIndices(outline, { h: 2, v: 5 }), null)
})

test('a line and the indices it maps to map back to the line', () => {
  const outline = map.outlineFromSections(FIXTURE_SECTIONS)
  for (const [src, line] of [[null, 4], [null, 18], [null, 22], [0, 1]]) {
    const indices = map.indicesForLine(outline, FIXTURE_INCLUDES, src, line)
    assert.deepEqual(map.sourceForIndices(outline, indices), { src, line }, `${src}:${line}`)
  }
})
