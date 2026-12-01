/*
 * Preview → editor: when the page reports a double-click or a scroll, and
 * which file the content on its reading point comes from. Pure functions and a small
 * state machine with the time passed in, so they can be checked without a
 * browser; page.js does the DOM side.
 *
 * Scroll sync runs both ways, so without care the two sides push each other
 * back and forth (rubberbanding). The scroll gate holds the page's share of
 * the guards:
 *   1. Only the reader's input is sent: a scroll counts if a wheel, key or
 *      touch input came shortly before, while a pointer is held (dragging
 *      the scrollbar), or while the page has the keyboard focus (a browser
 *      extension that scrolls by script swallows the key event). A scroll
 *      the page makes itself is never sent.
 *   2. For `echoWindow` ms after a cursor event from the editor nothing is
 *      sent, and for `echoWindow` ms after a send the page follows no
 *      cursor event. A reader's input in that window is not lost: it goes
 *      out, or is followed, when the window ends.
 *   3. Sends are throttled to one per `throttle` ms; the last position of a
 *      window follows when it ends.
 * The editor's share (no echo of a move it was told to make, nothing to do
 * when the line is already visible) lives in the editor plugin.
 */
(function (root, factory) {
  if (typeof module === 'object' && module.exports) {
    module.exports = factory()
  } else {
    root.AdocPageSync = factory()
  }
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict'

  /**
   * A gate for the page's scroll reports. Times are milliseconds from any
   * monotonic clock. `onScroll` answers `send`, `later` (a trailing send is
   * due after `delay` ms, then call `onTimer`) or `drop`.
   */
  function createScrollGate(options) {
    var inputWindow = options.inputWindow
    var echoWindow = options.echoWindow
    var throttle = options.throttle
    var NEVER = -Infinity
    var lastInput = NEVER
    var pointerHeld = false
    var lastOwn = NEVER // the page's own scroll
    var lastCursor = NEVER // a cursor event from the editor
    var lastSent = NEVER
    var pending = false
    var leads = false // the page sent last; the editor has not moved since

    function quiet(now) {
      return now - lastOwn >= echoWindow && now - lastCursor >= echoWindow
    }

    function fromInput(now) {
      return pointerHeld || now - lastInput <= inputWindow
    }

    function fromReader(now, focused) {
      return focused === true || fromInput(now)
    }

    return {
      userInput: function (now) {
        lastInput = now
      },
      pointerDown: function (now) {
        pointerHeld = true
        lastInput = now
      },
      pointerUp: function (now) {
        pointerHeld = false
        lastInput = now
      },
      /** The page is about to scroll by itself. */
      ownScroll: function (now) {
        lastOwn = now
        pending = false
      },
      /** A cursor event from the editor arrived. */
      cursorEvent: function (now) {
        lastCursor = now
        leads = false
        pending = false
      },
      /** `focused`: whether the page has the keyboard focus. */
      onScroll: function (now, focused) {
        if (!quiet(now)) {
          // The page's own scroll never goes out. A reader's input after a
          // cursor event, or after the page's own scroll, is caught up when
          // the window ends; only an input event counts here, as a focused
          // page's own scroll has none.
          var ownScrolling = now - lastOwn < echoWindow && lastInput <= lastOwn
          if (ownScrolling || !fromInput(now)) return 'drop'
          pending = true
          return 'later'
        }
        if (!fromReader(now, focused)) return 'drop'
        if (now - lastSent >= throttle) {
          lastSent = now
          pending = false
          return 'send'
        }
        pending = true
        return 'later'
      },
      /** Milliseconds until the trailing send is due. */
      delay: function (now) {
        return Math.max(
          0,
          throttle - (now - lastSent),
          echoWindow - (now - lastCursor),
          echoWindow - (now - lastOwn)
        )
      },
      /**
       * The trailing timer is due: `send`, `drop`, or `later` when it fired
       * before the window ended (coarse browser clocks); then schedule it
       * again after `delay`. A cursor event or the page's own scroll in
       * between has cleared `pending` already, so it drops.
       */
      onTimer: function (now) {
        if (pending && !quiet(now)) return 'later'
        if (!pending) return 'drop'
        pending = false
        lastSent = now
        return 'send'
      },
      /** Whether a cursor event may scroll the page now. */
      followsCursor: function (now) {
        return now - lastSent >= echoWindow
      },
      /** The page posted a scroll report: from now on it leads. */
      reported: function () {
        leads = true
      },
      /**
       * Whether the page leads: it posted a report last and the editor
       * reported no cursor since. The editor reports no move it was made to do, so the
       * last cursor the page knows is stale then.
       */
      pageLeads: function () {
        return leads
      },
      /** Milliseconds until the page follows cursor events again. */
      followDelay: function (now) {
        return Math.max(0, echoWindow - (now - lastSent))
      },
    }
  }

  /**
   * The file of source index `src`: the shown file for `null`, else entry
   * `src` of the file table; `null` if the table has no such entry.
   */
  function fileOfSrc(table, shownFile, src) {
    if (src === null || src === undefined) return shownFile
    return typeof table[src] === 'string' ? table[src] : null
  }

  /**
   * The anchor at `viewportTop`, from `{line, src?, top}` entries in
   * document order: the last one that starts at or above it, so of nested
   * blocks the innermost. Above every anchor lies the document header
   * (title, attributes), which has none: `{line: 1}` of the shown file.
   */
  function topAnchor(entries, viewportTop) {
    var found = { line: 1 }
    for (var i = 0; i < entries.length; i++) {
      if (entries[i].top <= viewportTop) found = entries[i]
    }
    return found
  }

  /**
   * The files `src` includes, directly or through others, and `src` itself,
   * as a set (object keys) of source indices.
   */
  function includedFiles(includes, src) {
    var members = {}
    members[src] = true
    for (var grew = true, depth = 0; grew && depth <= 16; depth++) {
      grew = false
      ;(includes || []).forEach(function (inc) {
        if (members[inc.parent] && !members[inc.file]) {
          members[inc.file] = true
          grew = true
        }
      })
    }
    return members
  }

  /**
   * The line of the include directive in file `src` that content of file
   * `from` comes through, directly or nested; `null` if none does, or if
   * several do (a file included twice: the position decides, not the file).
   */
  function includeLineFor(includes, src, from) {
    var lines = {}
    ;(includes || []).forEach(function (inc) {
      if (inc.parent === src && includedFiles(includes, inc.file)[from]) lines[inc.line] = true
    })
    var found = Object.keys(lines)
    return found.length === 1 ? Number(found[0]) : null
  }

  /**
   * `{file, line}` for a double-click on an element whose nearest anchor is
   * `anchor` (`{line, src?}`, as scroll-map.js's `parseAnchorClass` reads
   * it), or `null` without an anchor or for a file the page does not show.
   */
  function clickTarget(anchor, table, shownFile) {
    if (anchor === null) return null
    var file = fileOfSrc(table, shownFile, anchor.src)
    return file === null ? null : { file: file, line: anchor.line }
  }

  /**
   * The file to name in the banner: the file of the `top` anchor when it is
   * not `activeFile`, else `null`.
   */
  function bannerFile(top, table, shownFile, activeFile) {
    if (top === null) return null
    var file = fileOfSrc(table, shownFile, top.src)
    return file !== null && file !== activeFile ? file : null
  }

  /**
   * Whether a page scrolled to `scrollY` with a viewport of `viewportHeight`
   * shows its end (`scrollHeight` high), allowing two pixels of rounding. A
   * page that does not scroll has none: its top is all there is to report.
   */
  function atEnd(scrollY, viewportHeight, scrollHeight) {
    return scrollHeight > viewportHeight && scrollY + viewportHeight >= scrollHeight - 2
  }

  /** The reading line, as a share of the viewport height from its top. */
  var READING_LINE = 0.25

  /**
   * Where a page scrolled to `scrollY` reads the `line` of its scroll
   * report, as client-Y `y`: on the reading line; at the top of the page
   * its top, the document start; at its end its bottom, the document end.
   * `cursor` says the editor's cursor should go to that line, which it does
   * at start and end. This is the report as it was before `place`
   * (`readPoint`) existed, for editors that put `line` at the top of their
   * window and do not read `place`.
   */
  function legacyReadingLine(scrollY, viewportHeight, scrollHeight) {
    if (atEnd(scrollY, viewportHeight, scrollHeight)) return { y: viewportHeight, cursor: true }
    if (scrollY <= 0) return { y: 0, cursor: true }
    return { y: viewportHeight * READING_LINE, cursor: false }
  }

  /**
   * The comfort band, as shares of the visible height from its top: a target
   * between them is comfortably in view. The editor uses the same band.
   */
  var BAND_TOP = 0.15
  var BAND_BOTTOM = 0.85

  /**
   * Where a page scrolled to `scrollY` reads the line of its report's
   * `place` (the reading ramp): `frac` is the share of the visible height (the viewport below
   * the toolbar, `barHeight` high) at which the reading point lies, and
   * `y` its client-Y. With `ramp` the smaller of the visible height and
   * half the scroll range, `frac` rises from 0 to 0.5 over the first
   * `ramp` pixels of scrolling, stays 0.5 in the middle and rises to 1 over
   * the last `ramp` pixels, without a step anywhere. The point lies
   * `frac` of the visible height below the toolbar at every position: at
   * the top of the page right below the toolbar, where the document header
   * reads as line 1; at its end the viewport's bottom, the document end. A
   * page that does not scroll reads its top only.
   */
  function readPoint(scrollY, viewportHeight, scrollHeight, barHeight) {
    if (atEnd(scrollY, viewportHeight, scrollHeight)) return { y: viewportHeight, frac: 1 }
    var range = scrollHeight - viewportHeight
    var visible = viewportHeight - barHeight
    if (scrollY <= 0 || range <= 0) return { y: barHeight, frac: 0 }
    var ramp = Math.min(visible, range / 2)
    var frac = 0.5
    if (scrollY < ramp) frac = (scrollY / ramp) * 0.5
    else if (scrollY > range - ramp) frac = Math.min(1, 0.5 + ((scrollY - (range - ramp)) / ramp) * 0.5)
    return { y: barHeight + frac * visible, frac: frac }
  }

  /**
   * Whether the reader jumped since the last report, for a page that stood
   * at scroll position `y` on load. A jump is a single scroll event that
   * moved the page by more than the viewport height (a TOC click, Home, a
   * far scrollbar drag); a page step by PageDown or Space, about 0.9 of
   * it, is none. Fast continuous scrolling (a fling, a held
   * PageDown) passes several viewport heights between two throttled reports
   * in many small events, and stays continuous. A jump stays one when more
   * scrolling follows before the report goes out.
   */
  function createMotionTracker(y) {
    var lastY = y
    var jumped = false
    return {
      /**
       * A scroll event moved the page to `y` in a viewport of
       * `viewportHeight` (`innerHeight`). `reader`: the scroll gate
       * took it for the reader's; any other scroll moves the position
       * without counting.
       */
      scrolled: function (y, viewportHeight, reader) {
        if (reader && Math.abs(y - lastY) > viewportHeight) jumped = true
        lastY = y
      },
      /**
       * The page stands at `y` and the editor knows it, or will not learn
       * of the scrolling before: a report went out, the page scrolled
       * itself, a new conversion arrived, the editor sent a cursor.
       */
      settle: function (y) {
        lastY = y
        jumped = false
      },
      /**
       * What the report's `place` carries besides its line: `{frac}`, a continuous
       * follow (the editor puts the line at that share of its window), or
       * `{jump: true}`. The top and the end of the page, `frac` 0 and 1,
       * are never a jump.
       */
      motion: function (frac) {
        return jumped && frac > 0 && frac < 1 ? { jump: true } : { frac: frac }
      },
      /**
       * The client-Y at which the report's `place` reads its line, for the
       * reading point `point` (`readPoint`) under a toolbar `barHeight`
       * high: on a jump 2 px below the top of the visible area (the same
       * slack as `atEnd`), where an anchor jump puts its target (the
       * reading point further down can lie in the next section already);
       * else the reading point.
       */
      placeY: function (point, barHeight) {
        return this.motion(point.frac).jump ? barHeight + 2 : point.y
      },
    }
  }

  /**
   * The line of the page's last scroll report that carried a `place`, by
   * `place.line` and file. A cursor on it is the editor answering that
   * report (a round trip), wherever the line starts: the page reports the
   * line under its reading point, rounded down, which can start far above
   * the point (an image, a table row). A cursor on another line or file
   * forgets it, and so do the page's own scroll, a reader's scroll that
   * sends no `place` (no report, or a report without one) and a switch to
   * another document (`forget`); a cursor on the same line again, as a
   * re-render follows it, does not.
   */
  function createReportedLine() {
    var last = null
    return {
      /** The page reported `place.line` `line` of `file`. */
      reported: function (file, line) {
        last = { file: file, line: line }
      },
      /** A cursor event for `line` of `file` arrived. */
      cursorOn: function (file, line) {
        if (last !== null && (last.file !== file || last.line !== line)) last = null
      },
      forget: function () {
        last = null
      },
      /** Whether `line` of `file` is the line the page reported last. */
      holds: function (file, line) {
        return last !== null && last.file === file && last.line === line
      },
    }
  }

  /** Whether `line` of the file with source index `src` is an include directive. */
  function isIncludeLine(includes, src, line) {
    return (includes || []).some(function (inc) {
      return inc.parent === src && inc.line === line
    })
  }

  /**
   * How the page follows a cursor on `line` (of `lastLine`) whose target
   * lies `targetY` below the top of the visible area (`visibleHeight` high,
   * below the toolbar), its line ending at `targetEndY`, on a page reading
   * at `pageFrac` (`readPoint`'s
   * `frac` at its current scroll position): `{action, by}`, the page
   * scrolls down by `by`. `reported`: the line is the one the page
   * reported last (`createReportedLine`), so the editor answers that
   * report. The comfort band reaches out to `pageFrac`, so
   * near the top or the end of the page a line the editor placed at that
   * fraction stays where it is when the editor steps on from it. In this
   * order:
   *   end      the last line: scroll to the end of the page (no `by`);
   *   include  an include directive: its chapter to the top, unless it
   *            starts between the top and the band's upper edge (`none`),
   *            or it is the reported line and in view;
   *   none     the reported line while any of it is in view
   *            (`reported: true`): a round trip is recognised by the line,
   *            not by its position, as the reported line can start far
   *            above the reading point (an image, a table row); else a
   *            target inside the comfort band stays where it is;
   *   edge     a visible target outside the band moves to the nearer band
   *            edge, no further: small cursor steps glide;
   *   jump     a target out of view goes to the editor's `frac` clamped
   *            into the band, the middle without one (`null`);
   *   snap     on a jump, the heading above the target (`headingY`, `null`
   *            without one) goes to the top instead, if the target then
   *            lies at or above the band's lower edge.
   * With `opening` (the first follow after the page opened) a target in
   * view that is not the reported line is placed like a jump too: the page
   * starts out looking like the editor, not wherever it happened to load.
   */
  function followAction(o) {
    if (o.line >= o.lastLine) return { action: 'end' }
    var upper = o.visibleHeight * BAND_TOP
    var lower = o.visibleHeight * BAND_BOTTOM
    var answered = o.reported === true && o.targetEndY > 0 && o.targetY < o.visibleHeight
    if (o.include && !answered) {
      return o.targetY >= 0 && o.targetY <= upper ? { action: 'none' } : { action: 'include', by: o.targetY }
    }
    if (answered) return { action: 'none', reported: true }
    var reachUp = o.visibleHeight * Math.min(BAND_TOP, o.pageFrac)
    var reachDown = o.visibleHeight * Math.max(BAND_BOTTOM, o.pageFrac)
    if (!o.opening && o.targetY >= reachUp && o.targetY <= reachDown) return { action: 'none' }
    if (!o.opening && o.targetY >= 0 && o.targetY < o.visibleHeight) {
      return { action: 'edge', by: o.targetY - (o.targetY < reachUp ? reachUp : reachDown) }
    }
    if (o.headingY !== null && o.headingY <= o.targetY && o.targetY - o.headingY <= lower) {
      return { action: 'snap', by: o.headingY }
    }
    var frac = o.frac === null ? 0.5 : Math.min(BAND_BOTTOM, Math.max(BAND_TOP, o.frac))
    return { action: 'jump', by: o.targetY - frac * o.visibleHeight }
  }

  /** Whether an anchor's class names a section container (`sectN`). */
  var SECTION_CLASS = /(^|\s)sect\d+(\s|$)/

  /**
   * Client-Y of the nearest section heading at or above client-Y `y`: the
   * top of the last section container among `entries` (`{top, what}`, in
   * document order, `what` the class) that starts there, of any file on
   * the page; `null` if none does.
   */
  function headingAbove(entries, y) {
    var found = null
    entries.forEach(function (entry) {
      if (entry.top <= y && SECTION_CLASS.test(String(entry.what))) found = entry.top
    })
    return found
  }

  /**
   * Where client-Y `y` lies against the content of the file with source index
   * `src` (an included chapter) and the files it includes: `above` its first
   * element, `below` its last one, or `null` inside it, or for a file without
   * content on the page. `entries` are `{line, src?, top}` in document order.
   */
  function chapterEdge(entries, includes, src, y) {
    var members = includedFiles(includes, src)
    var first = Infinity
    var last = -Infinity
    entries.forEach(function (entry) {
      if (entry.src === undefined || !members[entry.src]) return
      first = Math.min(first, entry.top)
      last = Math.max(last, entry.top)
    })
    if (first === Infinity) return null
    if (y < first) return 'above'
    var at = topAnchor(entries, y)
    return y > last && (at.src === undefined || !members[at.src]) ? 'below' : null
  }

  /** The last segment of a path, `/` or `\` separated. */
  function baseName(file) {
    var parts = String(file).split(/[\\/]/)
    return parts[parts.length - 1]
  }

  return {
    createScrollGate: createScrollGate,
    fileOfSrc: fileOfSrc,
    topAnchor: topAnchor,
    clickTarget: clickTarget,
    bannerFile: bannerFile,
    atEnd: atEnd,
    legacyReadingLine: legacyReadingLine,
    readPoint: readPoint,
    createMotionTracker: createMotionTracker,
    createReportedLine: createReportedLine,
    isIncludeLine: isIncludeLine,
    followAction: followAction,
    headingAbove: headingAbove,
    chapterEdge: chapterEdge,
    includedFiles: includedFiles,
    includeLineFor: includeLineFor,
    baseName: baseName,
  }
})
