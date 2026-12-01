/*
 * The preview page: receives server-sent events, patches the document into
 * the page and keeps it scrolled to the editor's cursor line.
 *
 * Events (`events` route, all data is one line of JSON):
 *   html          {file, lineCount, html}  new converted document
 *   cursor        {file, line, frac?}      cursor line, 1-based source line
 *                                          (the server added 1 to the LSP line);
 *                                          `frac` the cursor's height in the
 *                                          editor's window, 0 top to 1 bottom
 *   convert-error {message}                the conversion failed
 *   debug         {enabled}                the debug log was switched; while
 *                                          it is on, `cursor` carries `seq` and
 *                                          the page reports on each event
 *                                          (`POST debug`, see scroll-debug.js)
 *   toc           {mode}                   the preview's TOC choice: auto, off,
 *                                          left or right; sets the select only,
 *                                          the layout comes with the next html
 * An `html` event with `deck: true` is a deck, which the server now serves
 * at the page URL: the page reloads to show it (deck-page.js). One with a
 * `notice` is a wanted deck shown as a page; the banner shows why.
 * In `html`, `file` is the converted document: the top-level document in
 * whole-document mode, else the active file. In `cursor`, `file` is the file
 * the editor is in, which can be one the shown document includes. The page
 * maps it through the file table (`<script id="adoc-source-files">` in the
 * HTML): the shown document's own anchors have no `data-src-K`, an included
 * file's have its index K. The include table (`<script
 * id="adoc-source-includes">`) lets a cursor on an `include::` line scroll to
 * the included content. A cursor in a file that the shown document does
 * not contain is kept and applied once HTML that contains it has arrived.
 *
 * Preview → editor: a double-click on a block sends `POST click {file,
 * line}`, scrolling by the reader sends `POST scroll {file, line, cursor,
 * place}`. `line` and `cursor` are what they were before `place`
 * existed, the source line on the reading line a quarter down the page
 * (see page-sync.js `legacyReadingLine`), for editors that put it at the
 * top of their window. `place` holds the source line on the reading
 * point, which the reading ramp moves from the top of the page through the
 * middle of the viewport to its bottom (see `readPoint`), with `frac`, the
 * reading point's share of the visible height, for a continuous scroll, or
 * `jump: true` for a jump (see `createMotionTracker`; a chapter edge is
 * always one), whose line lies 2 px below the top of the visible area instead,
 * where an anchor jump puts its target. A banner names the file on the
 * reading point when it is not the editor's.
 * What counts as the reader's scroll, and when the page keeps still, is
 * page-sync.js's scroll gate. The TOC select
 * sends `POST toc {mode}` and shows what the last `toc` event says, so page
 * and editor never disagree.
 *
 * Mapping logic lives in scroll-map.js and page-sync.js; this file only
 * touches the DOM.
 */
(function () {
  'use strict'

  var maps = window.AdocScrollMap
  var sync = window.AdocPageSync
  var debug = window.AdocScrollDebug
  var content = document.getElementById('content')
  var followBox = document.getElementById('follow')
  var jumpBox = document.getElementById('jump')
  var scrollEditorBox = document.getElementById('scroll-editor')
  var statusEl = document.getElementById('preview-status')
  var banner = document.getElementById('preview-banner')
  var sourceBanner = document.getElementById('preview-source')
  var sourceText = document.getElementById('preview-source-text')
  var sourceOpen = document.getElementById('preview-source-open')
  var debugBox = document.getElementById('preview-debug')
  var toolbar = document.getElementById('preview-toolbar')
  var tocSelect = document.getElementById('toc-mode')

  var gate = sync.createScrollGate({ inputWindow: 600, echoWindow: 250, throttle: 100 })
  var trailingTimer = null
  var followTimer = null
  var bannerFrame = null
  var bannerTarget = null // {file, line} the banner's button opens

  var shownFile = null // file of the HTML in the page
  var lineCount = 0 // lines of that file, for the end sentinel
  // A line past any file: the editor clamps it to the file's last line.
  var END_OF_FILE = 2147483647
  var fileTable = [] // included files of the shown document, index = K
  var includeTable = [] // its include directives: {parent, line, file}
  var cursor = null // last cursor event: {file, line[, frac][, seq]}
  // Whether the reader jumped since the last report: it counts from where
  // the page stands on load, after a report, after the page's own scrolls
  // and after a cursor event.
  var tracker = sync.createMotionTracker(window.scrollY)
  // The line of the last scroll report: a cursor on it answers that report.
  // A reader's scroll that sends no `place` forgets it.
  var reportedLine = sync.createReportedLine()
  var opened = false // the page has followed a cursor since it loaded or switched documents
  var baseBodyClass = document.body.className // what the page itself puts on its body
  var tocMode = tocSelect.value // the mode of the last `toc` event

  function followOn() {
    return followBox.checked
  }

  /** `null`: the cursor is in the shown file; K: in included file K; `undefined`: not shown. */
  function cursorSrc() {
    if (cursor === null || shownFile === null) return undefined
    return maps.srcForFile(fileTable, shownFile, cursor.file)
  }

  function cursorApplies() {
    return cursorSrc() !== undefined
  }

  function now() {
    return performance.now()
  }

  /** The file the editor is in: the last cursor's, else the shown one. */
  function activeFile() {
    return cursor === null ? shownFile : cursor.file
  }

  /** Height of the toolbar fixed over the top of the page. */
  function barHeight() {
    return toolbar.offsetHeight
  }

  /** Height of the page below the toolbar. */
  function visibleHeight() {
    return window.innerHeight - barHeight()
  }

  /**
   * Scroll the page by itself; the scroll gate does not report it, it is
   * no jump of the reader's, and the line the page reported last is no
   * longer where the editor put it.
   */
  function scrollPage(top) {
    gate.ownScroll(now())
    window.scroll(0, Math.max(0, top))
    tracker.settle(window.scrollY)
    reportedLine.forget()
  }

  /** Tell the server about a page action; the page needs no answer. */
  function post(route, body) {
    fetch(route, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    }).catch(function () {})
  }

  function readFileTable() {
    var script = document.getElementById('adoc-source-files')
    fileTable = maps.parseFileTable(script ? script.textContent : '[]')
    var includes = document.getElementById('adoc-source-includes')
    includeTable = maps.parseIncludeTable(includes ? includes.textContent : '[]')
  }

  /**
   * Body classes of the standalone page (`toc2 toc-left` for a sidebar toc):
   * the sidebar is laid out by the stylesheet through them.
   */
  function applyBodyClasses() {
    var script = document.getElementById('adoc-body-classes')
    document.body.className = maps.bodyClassName(baseBodyClass, script ? script.textContent : '[]')
  }

  /** The tab title: the document title, set as text. */
  function applyTitle() {
    var script = document.getElementById('adoc-page-title')
    document.title = maps.pageTitle(script ? script.textContent : '""')
  }

  /**
   * Anchors of one file (`src`: `null` for the shown file, else K) with their
   * current client-Y, ready for the mapping functions. Only the shown file
   * gets the end sentinel: the page knows no line count for an included one.
   */
  function anchors(src, entries) {
    var own = maps.fileAnchorsWithIncludes(entries || rawEntries(), includeTable, src)
    if (src !== null) return own
    return maps.withSentinel(
      maps.withPageTop(own, window.scrollY),
      lineCount,
      content.getBoundingClientRect().bottom
    )
  }

  /** Every anchor of the page with its current client-Y, in document order. */
  function rawEntries() {
    var entries = []
    var elements = content.querySelectorAll(maps.ANCHOR_SELECTOR)
    for (var i = 0; i < elements.length; i++) {
      var parsed = maps.parseAnchorClass(elements[i].className)
      if (parsed === null) continue
      var rect = elements[i].getBoundingClientRect()
      parsed.top = rect.top
      parsed.bottom = rect.bottom
      parsed.what = elements[i].className
      entries.push(parsed)
    }
    return entries
  }

  /** Scroll so that source line `line` is at the top of the page. */
  function pinToLine(line) {
    var top = maps.scrollTopForLine(anchors(null), window.scrollY, line)
    if (top !== undefined) scrollPage(top)
  }

  /** The `seq` of the last cursor event, 0 before the first. */
  function lastSeq() {
    return cursor !== null && typeof cursor.seq === 'number' ? cursor.seq : 0
  }

  var reporter = debug.createReporter({
    post: post,
    show: function (text) { debugBox.textContent = text },
  })
  var sendDebug = reporter.send

  /** Report on the cursor event: `info` adds what `revealCursor` saw. */
  function debugReveal(info) {
    if (!reporter.enabled() || cursor === null) return
    sendDebug(debug.revealReport({
      seq: lastSeq(),
      file: cursor.file,
      line: cursor.line,
      src: info.src,
      skipped: info.skipped,
      anchors: info.anchors,
      entries: info.entries,
      scrollBefore: info.scrollBefore === undefined ? window.scrollY : info.scrollBefore,
      scrollAfter: window.scrollY,
      viewport: window.innerHeight,
      target: info.target,
      action: info.action,
      opening: info.opening,
      frac: cursor.frac,
    }))
  }

  /**
   * Bring the cursor line into view, unless it is already comfortably there
   * (page-sync.js `followAction`), or it is the line the page reported
   * last: small steps glide along the comfort band,
   * a jump places the line at the editor's height or snaps its section
   * heading to the top. The first follow after the page loaded, or after it
   * switched to another document, places the line like a jump even when it
   * is in view; a new conversion of the same document follows the cursor
   * like a step.
   */
  function revealCursor() {
    if (!cursorApplies()) return debugReveal({ skipped: 'not-shown' })
    // While the page leads, the editor is where the page put it, not at the
    // last cursor it reported.
    if (gate.pageLeads()) return debugReveal({ src: cursorSrc(), skipped: 'page-leads' })
    var src = cursorSrc()
    var before = window.scrollY
    var entries = rawEntries()
    var list = anchors(src, entries)
    var top = maps.scrollTopForLine(list, before, cursor.line)
    if (top === undefined) return debugReveal({ src: src, skipped: 'no-anchors' })
    var end = maps.scrollTopForLine(list, before, cursor.line + 1)
    // The toolbar covers the top of the page: target and heading count from
    // below it.
    var bar = barHeight()
    var heading = sync.headingAbove(entries, top - before)
    var opening = !opened
    var placement = sync.followAction({
      line: cursor.line,
      // The end of the page is the end of the shown file only.
      lastLine: src === null && lineCount > 0 ? lineCount : Infinity,
      include: sync.isIncludeLine(includeTable, src, cursor.line),
      // The editor answers the page's last report: the page keeps still.
      reported: reportedLine.holds(cursor.file, cursor.line),
      targetY: top - before - bar,
      targetEndY: end - before - bar,
      visibleHeight: visibleHeight(),
      // The band reaches out to where the page reads now.
      pageFrac: readingPoint().frac,
      frac: typeof cursor.frac === 'number' ? cursor.frac : null,
      headingY: heading === null ? null : heading - bar,
      opening: opening,
    })
    opened = true
    if (placement.action === 'end') scrollPage(document.documentElement.scrollHeight - window.innerHeight)
    else if (placement.action !== 'none') scrollPage(before + placement.by)
    debugReveal({
      src: src, anchors: list, entries: entries, scrollBefore: before, target: top,
      // Keeping still for the reported line reads apart from the band's none.
      action: placement.reported ? 'reported' : placement.action,
      opening: opening,
    })
  }

  /** The page's reading point at its current scroll position (see `readPoint`). */
  function readingPoint() {
    return sync.readPoint(
      window.scrollY, window.innerHeight, document.documentElement.scrollHeight, barHeight()
    )
  }

  /**
   * The page's reading point, the anchor there and the page's anchors, read
   * once: the scroll report's `place` and the banner agree on it.
   */
  function reading() {
    var point = readingPoint()
    var entries = rawEntries()
    return { point: point, entries: entries, anchor: sync.topAnchor(entries, point.y) }
  }

  function report(body) {
    post('scroll', body)
    gate.reported()
    if (body.place) reportedLine.reported(body.file, body.place.line)
    tracker.settle(window.scrollY)
    sendDebug(debug.scrollReport({
      seq: lastSeq(), file: body.file, line: body.line, cursor: body.cursor,
      place: body.place, scrollY: window.scrollY,
    }))
  }

  /**
   * The source line at client-Y `y` in the editor's file `src`, among the
   * page's blocks `entries`: if the block there is that file's, or comes
   * from a file it includes, directly or through others; then the line is
   * that of its `include::` directive, and the editor's cursor goes there
   * (`cursor`). Outside the editor's chapter: the chapter's first or last
   * line, with the cursor, as an `edge`. `null` when there is none.
   */
  function lineAt(entries, src, y) {
    var anchor = sync.topAnchor(entries, y)
    var topSrc = anchor.src === undefined ? null : anchor.src
    if (!sync.includedFiles(includeTable, src)[topSrc]) {
      var side = src === null ? null : sync.chapterEdge(entries, includeTable, src, y)
      if (side === 'above') return { line: 1, cursor: true, edge: true }
      if (side === 'below') return { line: END_OF_FILE, cursor: true, edge: true }
      return null
    }
    // Included content stands for its include directive; elsewhere the line
    // whose region holds the point (rounded down).
    var through = topSrc === src ? null : sync.includeLineFor(includeTable, src, topSrc)
    var line = through !== null ? through : maps.sourceLineAtViewportTop(anchors(src), y)
    if (line === null) return null
    return { line: Math.max(1, Math.floor(line)), cursor: topSrc !== src, edge: false }
  }

  /**
   * Report the page's position to the editor's file (see `lineAt`). `line`
   * and `cursor` come from the reading line, as before `place` existed;
   * the cursor goes along at the top and the end of the page as well.
   * `place` comes from the reading point: a chapter edge as a jump,
   * elsewhere with the reading point's `frac` or, after a far move, as a
   * jump read 2 px below the top of the visible area (`placeY`). Without a `line`
   * nothing goes out.
   */
  function sendScroll() {
    // The reader scrolled away from the reported line; `report` keeps the
    // new one when a `place` goes out.
    reportedLine.forget()
    var file = activeFile()
    if (file === null) return
    var src = maps.srcForFile(fileTable, shownFile, file)
    if (src === undefined) return
    var at = reading()
    var height = document.documentElement.scrollHeight
    var legacyPoint = sync.legacyReadingLine(window.scrollY, window.innerHeight, height)
    var legacyLine = lineAt(at.entries, src, legacyPoint.y)
    if (legacyLine === null) return
    var body = { file: file, line: legacyLine.line, cursor: legacyLine.cursor || legacyPoint.cursor }
    var placeLine = lineAt(at.entries, src, at.point.y)
    if (placeLine !== null && placeLine.edge) body.place = { line: placeLine.line, jump: true }
    else if (placeLine !== null) {
      // A jump reads its line 2 px below the top of the visible area instead.
      var y = tracker.placeY(at.point, barHeight())
      if (y !== at.point.y) placeLine = lineAt(at.entries, src, y)
      if (placeLine !== null) {
        body.place = Object.assign({ line: placeLine.line }, tracker.motion(at.point.frac))
      }
    }
    report(body)
  }

  function onPageScroll() {
    scheduleBanner()
    if (!scrollEditorBox.checked) {
      // Nothing goes out: the reader scrolled away from the reported line.
      reportedLine.forget()
      return tracker.scrolled(window.scrollY, window.innerHeight, false)
    }
    var verdict = gate.onScroll(now(), document.hasFocus())
    tracker.scrolled(window.scrollY, window.innerHeight, verdict !== 'drop')
    if (verdict === 'send') sendScroll()
    else if (verdict === 'later' && trailingTimer === null) scheduleTrailing()
  }

  function scheduleTrailing() {
    trailingTimer = setTimeout(function () {
      trailingTimer = null
      var verdict = gate.onTimer(now())
      if (verdict === 'send') sendScroll()
      else if (verdict === 'later') scheduleTrailing()
    }, gate.delay(now()))
  }

  /** Show the banner when the top of the page comes from another file. */
  function updateBanner() {
    bannerFrame = null
    var top = reading().anchor
    var file = sync.bannerFile(top, fileTable, shownFile, activeFile())
    if (file === null) {
      bannerTarget = null
      sourceBanner.hidden = true
      return
    }
    bannerTarget = { file: file, line: top.line }
    sourceText.textContent = 'This section comes from ' + sync.baseName(file)
    sourceBanner.hidden = false
  }

  function scheduleBanner() {
    if (bannerFrame === null) bannerFrame = requestAnimationFrame(updateBanner)
  }

  function patch(html) {
    var next = content.cloneNode(false)
    next.innerHTML = html
    if (typeof window.morphdom === 'function') {
      window.morphdom(content, next, { childrenOnly: true })
    } else {
      content.innerHTML = html
    }
  }

  function showError(message) {
    banner.textContent = message
    banner.hidden = message === null
  }

  function onHtml(message) {
    if (message.deck === true) {
      location.reload()
      return
    }
    // Without a cursor to follow, keep the line at the top of the page where
    // it is, even if the content above it changes height.
    // The line of another document says nothing about the new one.
    // While the page leads, the cursor it knows is stale: keep the line too.
    var following = followOn() && cursorApplies() && !gate.pageLeads()
    var keepLine =
      following || message.file !== shownFile ? null : maps.sourceLineAtViewportTop(anchors(null), 0)
    var scrollBefore = window.scrollY
    // A page of another height moves the scroll position by itself (the
    // browser clamps it): that scroll is not the reader's.
    gate.ownScroll(now())
    patch(message.html)
    tracker.settle(window.scrollY)
    // Another document opens like the page: its first follow is a jump.
    if (message.file !== shownFile) {
      opened = false
      reportedLine.forget()
    }
    shownFile = message.file
    lineCount = message.lineCount
    readFileTable()
    applyBodyClasses()
    applyTitle()
    // A deck that fell back to the page says why where errors show.
    showError(typeof message.notice === 'string' ? message.notice : null)
    if (following) revealCursor()
    else if (keepLine !== null) pinToLine(keepLine)
    sendDebug(debug.htmlReport({
      seq: lastSeq(), file: message.file, following: following, keepLine: keepLine,
      scrollBefore: scrollBefore, scrollAfter: window.scrollY,
    }))
    scheduleBanner()
  }

  function onCursor(message) {
    var time = now()
    gate.cursorEvent(time)
    // The editor moved on: a jump the reader made before is no longer news,
    // even when the follow below keeps the page still.
    tracker.settle(window.scrollY)
    reportedLine.cursorOn(message.file, message.line)
    cursor = message
    clearTimeout(followTimer)
    if (followOn()) {
      // Right after the page reported a scroll, wait for the echo window to
      // end, then follow: the editor reports no move it was made to do, so
      // what arrives is the reader's own move and must not be lost.
      if (gate.followsCursor(time)) revealCursor()
      else {
        debugReveal({ src: cursorSrc(), skipped: 'deferred' })
        followTimer = setTimeout(function () {
          if (followOn()) revealCursor()
        }, gate.followDelay(time))
      }
    } else debugReveal({ src: cursorSrc(), skipped: 'follow-off' })
    scheduleBanner()
  }

  function listen(source, name, handler) {
    source.addEventListener(name, function (event) {
      var message
      try {
        message = JSON.parse(event.data)
      } catch (error) {
        return
      }
      handler(message)
    })
  }

  followBox.addEventListener('change', function () {
    if (followOn()) revealCursor()
  })

  function onInput() {
    gate.userInput(now())
  }
  var passive = { passive: true }
  window.addEventListener('wheel', onInput, passive)
  window.addEventListener('keydown', onInput)
  window.addEventListener('touchstart', onInput, passive)
  window.addEventListener('touchmove', onInput, passive)
  window.addEventListener('pointerdown', function () {
    gate.pointerDown(now())
  })
  window.addEventListener('pointerup', function () {
    gate.pointerUp(now())
  })
  window.addEventListener('pointercancel', function () {
    gate.pointerUp(now())
  })
  window.addEventListener('scroll', onPageScroll, passive)

  content.addEventListener('dblclick', function (event) {
    if (!jumpBox.checked || !(event.target instanceof Element)) return
    // A link keeps its own meaning.
    if (event.target.closest('a')) return
    var anchor = event.target.closest(maps.ANCHOR_SELECTOR)
    if (anchor === null) return
    var target = sync.clickTarget(maps.parseAnchorClass(anchor.className), fileTable, shownFile)
    if (target === null) return
    var selection = window.getSelection()
    if (selection) selection.removeAllRanges()
    post('click', target)
  })

  tocSelect.addEventListener('change', function () {
    var chosen = tocSelect.value
    // The select shows the server's mode; its `toc` event brings the choice.
    tocSelect.value = tocMode
    post('toc', { mode: chosen })
  })

  sourceOpen.addEventListener('click', function () {
    if (bannerTarget !== null) post('click', bannerTarget)
  })

  var source = new EventSource('events')
  source.onopen = function () {
    statusEl.textContent = ''
  }
  source.onerror = function () {
    statusEl.textContent = 'Disconnected, retrying...'
  }
  listen(source, 'html', onHtml)
  listen(source, 'cursor', onCursor)
  listen(source, 'convert-error', function (message) {
    showError(message.message)
  })
  listen(source, 'toc', function (message) {
    tocMode = message.mode
    tocSelect.value = tocMode
  })
  listen(source, 'debug', function (message) {
    reporter.switchTo(message.enabled)
    debugBox.hidden = !reporter.enabled()
  })
})()
