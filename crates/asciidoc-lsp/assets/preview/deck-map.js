/*
 * Line <-> reveal.js indices (h, v, f) for the deck view's sync. Pure
 * functions over a slide outline, so they can be checked without a browser;
 * deck-page.js does the DOM side.
 *
 * Lines are 1-based SOURCE lines, the N of `data-line-N`, as in
 * scroll-map.js. `src` is `null` for the main file and K for file K of the
 * page's file table (`data-src-K`).
 *
 * The outline is an array of slides in deck order, `{h, v, items}`. `items`
 * are the slide's marked elements and fragments in DOM order, `{line, src}`
 * plus `fragment: true` and `index` (the `data-fragment-index`, or `null`)
 * for a fragment. A fragment without a marker, such as a list item, takes
 * the line of the first marked element inside it (sourceline.rb puts one at
 * the start of a list item's text), else of its nearest marked ancestor in
 * the slide, the slide `<section>` included. Lines without a marker of
 * their own (a `.notes` aside, a heading below level 2) fall to the last
 * item before them, which is in the enclosing slide. The title slide has
 * no marker and no items; the header lines before the first item map to it.
 */
(function (root, factory) {
  if (typeof module === 'object' && module.exports) {
    module.exports = factory()
  } else {
    root.AdocDeckMap = factory()
  }
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict'

  /**
   * The `{line, src}` of a class attribute's `data-line-N` and `data-src-K`
   * classes (`src` null without the latter), or `null` without a
   * `data-line-N` class. The classes sourceline.rb writes; scroll-map.js
   * reads the same ones.
   */
  function markerOf(className) {
    var line = null
    var src = null
    var classes = String(className || '').split(/\s+/)
    for (var i = 0; i < classes.length; i++) {
      var lineMatch = /^data-line-(\d+)$/.exec(classes[i])
      if (lineMatch) line = parseInt(lineMatch[1], 10)
      var srcMatch = /^data-src-(\d+)$/.exec(classes[i])
      if (srcMatch) src = parseInt(srcMatch[1], 10)
    }
    return line === null ? null : { line: line, src: src }
  }

  function hasClass(className, name) {
    return String(className || '').split(/\s+/).indexOf(name) >= 0
  }

  function isSection(element) {
    return String(element.tagName || '').toUpperCase() === 'SECTION'
  }

  /**
   * The outline of a deck from its top-level slide `<section>`s (the children
   * of `.reveal .slides`). An element needs `tagName`, `className`,
   * `children` and `getAttribute`, as a DOM element has them. A top-level
   * section with sections inside is a vertical stack: its own wrapper is no
   * slide, each inner section is one.
   */
  function outlineFromSections(sections) {
    var slides = []
    Array.prototype.forEach.call(sections, function (section, h) {
      var inner = Array.prototype.filter.call(section.children || [], isSection)
      if (inner.length === 0) {
        slides.push({ h: h, v: 0, items: slideItems(section) })
        return
      }
      inner.forEach(function (slide, v) {
        slides.push({ h: h, v: v, items: slideItems(slide) })
      })
    })
    return slides
  }

  /**
   * The outline of the slide `<section>`s of reveal.js's scroll view, which
   * puts every slide on a page of its own and drops the stacks: the place
   * of each is in its `data-index-h` and `data-index-v`.
   */
  function outlineFromScrollSlides(slides) {
    var outline = []
    Array.prototype.forEach.call(slides, function (slide) {
      var h = parseInt(slide.getAttribute('data-index-h'), 10)
      var v = parseInt(slide.getAttribute('data-index-v'), 10)
      if (isNaN(h) || isNaN(v)) return
      outline.push({ h: h, v: v, items: slideItems(slide) })
    })
    return outline
  }

  /** The marker of the first marked element below `element`, or `null`. */
  function innerMarker(element) {
    var children = element.children || []
    for (var i = 0; i < children.length; i++) {
      var marker = markerOf(children[i].className) || innerMarker(children[i])
      if (marker) return marker
    }
    return null
  }

  /** The items of one slide `<section>`, in DOM order. */
  function slideItems(section) {
    var items = []
    function visit(element, inherited) {
      var own = markerOf(element.className)
      var place = own || inherited
      var fragment = hasClass(element.className, 'fragment')
      if (own || fragment) {
        // A list item has no marker of its own; the one in its text stands
        // for it.
        var at = own || (fragment && innerMarker(element)) || place
        var item = { line: at ? at.line : null, src: at ? at.src : null }
        if (fragment) {
          var index = element.getAttribute('data-fragment-index')
          item.fragment = true
          item.index = index === null || !/^\d+$/.test(index) ? null : parseInt(index, 10)
        }
        items.push(item)
      }
      Array.prototype.forEach.call(element.children || [], function (child) {
        visit(child, place)
      })
    }
    visit(section, null)
    return items
  }

  /**
   * The entries of all slides in deck order: `{slide, item, line, src,
   * fragment}`, `slide` and `item` the indices into the outline.
   */
  function entriesOf(outline) {
    var entries = []
    outline.forEach(function (slide, s) {
      slide.items.forEach(function (item, i) {
        if (item.line === null) return
        entries.push({ slide: s, item: i, line: item.line, src: item.src })
      })
    })
    return entries
  }

  /**
   * The positions in `entries` of file `src`'s entries, for its first
   * occurrence: lines never fall within one file, so for an included file
   * the run stops where its lines fall back on a later slide (its next
   * occurrence starts there). Entries whose line falls on the slide of the
   * entry before, such as a fragment a script added to a list, which takes
   * the list's line, and entries of the main file whose line falls are
   * dropped.
   */
  function fileRun(entries, src) {
    var run = []
    var last = 0
    for (var i = 0; i < entries.length; i++) {
      if (entries[i].src !== src) continue
      if (entries[i].line < last) {
        var sameSlide = entries[i].slide === entries[run[run.length - 1]].slide
        if (src !== null && !sameSlide) break
        continue
      }
      run.push(i)
      last = entries[i].line
    }
    return run
  }

  /** `file` and the files it includes, directly or deeper. */
  function family(includes, file) {
    var files = [file]
    for (var k = 0; k < files.length; k++) {
      includes.forEach(function (inc) {
        if (inc.parent === files[k] && files.indexOf(inc.file) < 0) files.push(inc.file)
      })
    }
    return files
  }

  /**
   * `{first, last}`, the positions in `entries` of the content an include of
   * `file` rendered: the first unbroken run of entries of the file and the
   * files it includes. `null` if it rendered nothing.
   */
  function includeExtent(entries, includes, file) {
    var files = family(includes, file)
    var first = -1
    var last = -1
    for (var i = 0; i < entries.length; i++) {
      var inside = files.indexOf(entries[i].src) >= 0
      if (inside && first < 0) first = i
      if (!inside && first >= 0) break
      if (inside) last = i
    }
    return first < 0 ? null : { first: first, last: last }
  }

  /**
   * The position in `entries` that `line` of file `src` stands at: the last
   * entry of the file at or before the line. An include directive of the
   * file stands for its content: the directive's own line for where the
   * content starts, a line after it for where it ends. `-1` for a main-file
   * line before every entry, which is the document header. A line of an
   * included file before its content maps to where the content starts, and
   * a file that rendered nothing maps through its directive. `null` when the
   * deck shows nothing of the file.
   */
  function positionForLine(entries, includes, src, line, depth) {
    var position = -1
    var at = 0
    fileRun(entries, src).forEach(function (i) {
      if (entries[i].line > line) return
      position = i
      at = entries[i].line
    })
    includes
      .filter(function (inc) { return inc.parent === src && inc.line <= line && inc.line > at })
      .sort(function (a, b) { return a.line - b.line })
      .forEach(function (inc) {
        var extent = includeExtent(entries, includes, inc.file)
        if (!extent) return
        position = inc.line === line ? extent.first : extent.last
        at = inc.line
      })
    if (position >= 0 || src === null) return position
    var own = includeExtent(entries, includes, src)
    if (own) return own.first
    var directive = includes.filter(function (inc) { return inc.file === src })[0]
    if (!directive || depth > 16) return null
    return positionForLine(entries, includes, directive.parent, directive.line, depth + 1)
  }

  /**
   * The reveal.js fragment index of each fragment of a slide, by reveal.js's
   * own rule (`Fragments.sort`): fragments with a `data-fragment-index` come
   * first, grouped and ordered by it, the others follow one by one in DOM
   * order; the groups are then numbered from 0 without gaps. Returns an array
   * parallel to `items`, `undefined` for items that are no fragment.
   */
  function fragmentIndices(items) {
    var ordered = []
    var unordered = []
    items.forEach(function (item, i) {
      if (!item.fragment) return
      if (item.index === null || item.index === undefined) {
        unordered.push([i])
        return
      }
      if (!ordered[item.index]) ordered[item.index] = []
      ordered[item.index].push(i)
    })
    var result = items.map(function () { return undefined })
    var next = 0
    ordered.concat(unordered).forEach(function (group) {
      group.forEach(function (i) { result[i] = next })
      next++
    })
    return result
  }

  /**
   * `{h, v, f}` for `Reveal.slide` from `line` of file `src` (`null` for the
   * main file), or `null` when the deck shows nothing of that file. `f` is
   * the fragment index of the last fragment at or before the line, `-1` when
   * the slide has fragments but none is at or before it (all hidden), and
   * absent when the slide has no fragments: `Reveal.slide` then leaves the
   * fragments alone, and `Reveal.getIndices` reports `f` the same way.
   * `includes` is the page's include table, `{parent, line, file}`.
   */
  function indicesForLine(outline, includes, src, line) {
    if (outline.length === 0) return null
    var entries = entriesOf(outline)
    var position = positionForLine(entries, includes || [], src, line, 0)
    if (position === null) return null
    var s = position < 0 ? 0 : entries[position].slide
    var limit = position < 0 ? -1 : entries[position].item
    var slide = outline[s]
    var result = { h: slide.h, v: slide.v }
    var indices = fragmentIndices(slide.items)
    var hasFragments = false
    var f = -1
    slide.items.forEach(function (item, i) {
      if (!item.fragment) return
      hasFragments = true
      if (i <= limit) f = indices[i]
    })
    if (hasFragments) result.f = f
    return result
  }

  /**
   * `{src, line}` in the source for reveal.js indices `{h, v, f}`, as
   * `Reveal.getIndices` reports them: the first block of fragment index `f`
   * when `f` is 0 or more, else the slide's own line. The title slide has no
   * line of its own and maps to line 1 of the main file, the document title.
   * `null` for indices the outline has no slide for.
   */
  function sourceForIndices(outline, indices) {
    var slide = outline.filter(function (candidate) {
      return candidate.h === indices.h && candidate.v === (indices.v || 0)
    })[0]
    if (!slide) return null
    var f = indices.f
    var fragments = fragmentIndices(slide.items)
    var items = slide.items.filter(function (item) { return item.line !== null })
    if (typeof f === 'number' && f >= 0) {
      var shown = slide.items.filter(function (item, i) {
        return fragments[i] === f && item.line !== null
      })
      if (shown.length) items = shown
    }
    if (items.length === 0) return { src: null, line: 1 }
    return { src: items[0].src, line: items[0].line }
  }

  return {
    outlineFromSections: outlineFromSections,
    outlineFromScrollSlides: outlineFromScrollSlides,
    indicesForLine: indicesForLine,
    sourceForIndices: sourceForIndices,
  }
})
