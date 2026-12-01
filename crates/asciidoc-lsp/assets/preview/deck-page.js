/*
 * The deck view: the preview server inserts this script into the deck it
 * serves at the page URL, after reveal.js and its initialisation, and after
 * scroll-map.js (file table, anchors), page-sync.js (scroll gate, click
 * target) and deck-map.js (line <-> slide).
 *
 * It lays a toolbar over the deck: the Show select (slides, slides with
 * notes, the overview, all slides in reveal.js's scroll view; keys 1-4, kept
 * across reloads, in step with reveal.js's own overview keys), Follow
 * cursor, Scroll editor with deck and Double-click jumps. The switches keep their state across
 * reloads in sessionStorage.
 *
 * Editor -> deck: a `cursor` event moves the deck to the slide and fragment
 * of the cursor's line (`Reveal.slide`). Deck -> editor: on `slidechanged`,
 * `fragmentshown` and `fragmenthidden` the page sends `POST scroll {file,
 * line, cursor: true, place: {line, jump: true}}` with the source line of
 * the slide or fragment shown in both,
 * and a double-click on a block sends `POST click {file, line}`. The scroll
 * gate of page-sync.js keeps a cursor-driven move from going back out as a
 * report: the deck moving by itself counts as the page's own scroll.
 *
 * Every `html` event that brings another deck, or a page, reloads: the
 * server serves the latest at the page URL. Before the reload the page
 * records where the deck stands (`Reveal.getIndices`) and returns there
 * after it. The speaker view loads the page URL in frames with `?receiver`;
 * those run none of this.
 *
 * The first part is pure functions, published as AdocDeckPage so Node can
 * check them; the second part wires them in a browser.
 */
(function (root, factory) {
  if (typeof module === 'object' && module.exports) {
    module.exports = factory()
  } else {
    root.AdocDeckPage = factory()
  }
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict'

  /**
   * Whether a page with the query `search` is a frame of the speaker view.
   * The notes plugin's own test: its URLs carry `receiver`.
   */
  function isReceiver(search) {
    return /receiver/i.test(String(search || ''))
  }

  /** A short text that tells two HTML texts apart: length and a 32-bit hash. */
  function htmlStamp(html) {
    var text = String(html)
    var hash = 5381
    for (var i = 0; i < text.length; i++) {
      hash = ((hash * 33) ^ text.charCodeAt(i)) >>> 0
    }
    return text.length.toString(36) + '.' + hash.toString(36)
  }

  /**
   * What the deck page does with an `html` event, `shownStamp` the stamp of
   * the deck it shows (`null` while it does not know): `reload` for a page
   * or another deck, `adopt` for the first deck after loading without a
   * known stamp (the event stream replays the one the page was served
   * with), `keep` for the deck shown.
   */
  function htmlAction(shownStamp, message) {
    if (message.deck !== true) return 'reload'
    if (shownStamp === null) return 'adopt'
    return htmlStamp(message.html) === shownStamp ? 'keep' : 'reload'
  }

  function isIndex(value) {
    return typeof value === 'number' && Number.isInteger(value) && value >= 0
  }

  /**
   * The JSON text of a place across a reload: `{h, v, f?, stamp, leads,
   * cursor}`, the reveal.js indices (`f` absent on a slide without
   * fragments, -1 with all hidden), the stamp of the deck loaded next,
   * whether the page led (page-sync.js `pageLeads`) and the last cursor
   * `{file, line}` or `null`.
   */
  function placeText(place) {
    return JSON.stringify(place)
  }

  /** The place in `text`, as `placeText` wrote it; `null` if it is none. */
  function parsePlace(text) {
    if (typeof text !== 'string') return null
    var data
    try {
      data = JSON.parse(text)
    } catch (error) {
      return null
    }
    if (data === null || typeof data !== 'object' || Array.isArray(data)) return null
    if (!isIndex(data.h) || !isIndex(data.v) || typeof data.stamp !== 'string') return null
    var place = { h: data.h, v: data.v }
    if (typeof data.f === 'number' && Number.isInteger(data.f) && data.f >= -1) place.f = data.f
    place.stamp = data.stamp
    place.leads = data.leads === true
    var cursor = data.cursor
    place.cursor =
      cursor !== null && typeof cursor === 'object' && typeof cursor.file === 'string' &&
      isIndex(cursor.line)
        ? { file: cursor.file, line: cursor.line }
        : null
    return place
  }

  /**
   * Whether `cursor`, the first cursor event after a reload that returned
   * to `restored` (or `null`), is the stale one the event stream replays:
   * the page led before the reload, so the editor is where the page put it
   * and not at the last cursor it reported, which is this one.
   */
  function staleCursor(restored, cursor) {
    if (restored === null || !restored.leads || restored.cursor === null) return false
    return restored.cursor.file === cursor.file && restored.cursor.line === cursor.line
  }

  var SWITCHES = ['follow', 'scrollEditor', 'jump']
  /**
   * How the deck shows: as slides, slides with their notes, the overview, or
   * all slides one below the other (reveal.js's scroll view).
   */
  var LOOKS = ['slides', 'notes', 'overview', 'scroll']

  // reveal.js reads its config from the query, and takes the scroll view
  // only at the start: the scroll look is a page loaded with this query.
  var SCROLL_QUERY = [['view', 'scroll'], ['scrollLayout', 'compact']]

  /**
   * The query (`search`, as `location.search`) a page with `look` loads with:
   * `search` with the scroll view's parameters for the scroll look and
   * without them for every other.
   */
  function lookSearch(search, look) {
    var own = SCROLL_QUERY.map(function (pair) {
      return pair[0]
    })
    var kept = String(search || '')
      .replace(/^\?/, '')
      .split('&')
      .filter(function (part) {
        return part !== '' && own.indexOf(part.split('=')[0]) < 0
      })
    if (look === 'scroll') {
      SCROLL_QUERY.forEach(function (pair) {
        kept.push(pair[0] + '=' + pair[1])
      })
    }
    return kept.length === 0 ? '' : '?' + kept.join('&')
  }

  /** The JSON text of the toolbar settings `{follow, scrollEditor, jump, look}`. */
  function settingsText(settings) {
    return JSON.stringify(settings)
  }

  /**
   * The settings in `text`, as `settingsText` wrote them; a switch that is
   * missing or no boolean is on, as on the document page, and an unknown
   * look is `slides`.
   */
  function parseSettings(text) {
    var data = null
    if (typeof text === 'string') {
      try {
        data = JSON.parse(text)
      } catch (error) {
        data = null
      }
    }
    var settings = {}
    SWITCHES.forEach(function (name) {
      var value = data !== null && typeof data === 'object' ? data[name] : undefined
      settings[name] = typeof value === 'boolean' ? value : true
    })
    var look = data !== null && typeof data === 'object' ? data.look : undefined
    settings.look = LOOKS.indexOf(look) >= 0 ? look : 'slides'
    return settings
  }

  return {
    isReceiver: isReceiver,
    htmlStamp: htmlStamp,
    htmlAction: htmlAction,
    placeText: placeText,
    parsePlace: parsePlace,
    staleCursor: staleCursor,
    settingsText: settingsText,
    parseSettings: parseSettings,
    lookSearch: lookSearch,
  }
})
;(function () {
  'use strict'

  if (typeof window === 'undefined' || typeof document === 'undefined') return
  var page = window.AdocDeckPage
  if (page.isReceiver(window.location.search)) return
  var Reveal = window.Reveal
  var maps = window.AdocScrollMap
  var sync = window.AdocPageSync
  var deckMap = window.AdocDeckMap
  if (!Reveal || !maps || !sync || !deckMap) return

  var PLACE_KEY = 'adoc-deck-place'
  var SETTINGS_KEY = 'adoc-deck-settings'

  // Storage can be missing or refuse (private mode, blocked site data).
  function load(key) {
    try {
      return window.sessionStorage.getItem(key)
    } catch (error) {
      return null
    }
  }

  function save(key, text) {
    try {
      window.sessionStorage.setItem(key, text)
    } catch (error) {
      return
    }
  }

  function forget(key) {
    try {
      window.sessionStorage.removeItem(key)
    } catch (error) {
      return
    }
  }

  var STYLE =
    '#adoc-deck-toolbar { position: fixed; top: 0; left: 0; z-index: 1000; display: flex;' +
    ' align-items: center; gap: 1em; padding: 0.25em 0.8em; font: 12px/1.4 sans-serif;' +
    ' color: #555; background: rgba(248, 248, 247, 0.92); border: solid #e7e7e9;' +
    ' border-width: 0 1px 1px 0; border-bottom-right-radius: 4px; opacity: 0.4; }' +
    '#adoc-deck-toolbar:hover, #adoc-deck-toolbar:focus-within { opacity: 1; }' +
    '#adoc-deck-toolbar label { display: inline-flex; align-items: center; gap: 0.35em;' +
    ' margin: 0; font: inherit; color: inherit; cursor: pointer; text-transform: none; }' +
    '#adoc-deck-toolbar input, #adoc-deck-toolbar select { margin: 0; font: inherit; }' +
    '#adoc-deck-toolbar.adoc-deck-noticed { opacity: 1; }' +
    // The notes panel is light; a dark theme's text colour must not reach it.
    '.reveal .speaker-notes, .reveal .speaker-notes * { color: #222 !important; }' +
    '.reveal .speaker-notes { padding-top: 3em; }' +
    '#adoc-deck-notice-text { color: #7a2518; white-space: normal; }'

  var settings = page.parseSettings(load(SETTINGS_KEY))
  // The scroll look needs a page loaded with its query, the others one without.
  var lookQuery = page.lookSearch(window.location.search, settings.look)
  if (lookQuery !== window.location.search) {
    window.location.replace(window.location.pathname + lookQuery + window.location.hash)
    return
  }
  var bar = document.createElement('div')
  bar.id = 'adoc-deck-toolbar'

  function blurAfter(element) {
    // reveal.js ignores keys while an input has the focus: give the keys
    // back to the deck.
    element.addEventListener('change', function () {
      element.blur()
    })
  }

  function addSwitch(name, text) {
    var label = document.createElement('label')
    var box = document.createElement('input')
    box.type = 'checkbox'
    box.checked = settings[name]
    label.appendChild(box)
    label.appendChild(document.createTextNode(' ' + text))
    bar.appendChild(label)
    box.addEventListener('change', function () {
      settings[name] = box.checked
      save(SETTINGS_KEY, page.settingsText(settings))
    })
    blurAfter(box)
    return box
  }

  var lookLabel = document.createElement('label')
  lookLabel.appendChild(document.createTextNode('Show '))
  var lookSelect = document.createElement('select')
  lookSelect.id = 'adoc-deck-look'
  // Each look has its number key, shown next to its name.
  var LOOK_NAMES = [['slides', 'Slides'], ['notes', 'Notes'], ['overview', 'Overview'], ['scroll', 'Scroll']]
  LOOK_NAMES.forEach(function (option, index) {
    var element = document.createElement('option')
    element.value = option[0]
    element.textContent = index + 1 + ' ' + option[1]
    lookSelect.appendChild(element)
  })
  lookLabel.title = 'Keys 1-4 switch the view; ? lists every key'
  lookSelect.value = settings.look
  lookLabel.appendChild(lookSelect)
  bar.appendChild(lookLabel)
  blurAfter(lookSelect)
  var followBox = addSwitch('follow', 'Follow cursor')
  var scrollEditorBox = addSwitch('scrollEditor', 'Scroll editor with deck')
  var jumpBox = addSwitch('jump', 'Double-click jumps to editor')
  // Why the deck runs on a stand-in (reveal.js from the CDN), set as text.
  var noticeScript = document.getElementById('adoc-deck-notice')
  if (noticeScript !== null) {
    var notice = document.createElement('span')
    notice.id = 'adoc-deck-notice-text'
    try {
      notice.textContent = JSON.parse(noticeScript.textContent)
    } catch (error) {
      notice.textContent = ''
    }
    bar.appendChild(notice)
    bar.className = 'adoc-deck-noticed'
  }
  var style = document.createElement('style')
  style.textContent = STYLE
  document.head.appendChild(style)
  document.body.appendChild(bar)

  var gate = sync.createScrollGate({ inputWindow: 600, echoWindow: 250, throttle: 100 })
  var trailingTimer = null
  var followTimer = null

  function readTable(id, parse) {
    var script = document.getElementById(id)
    return parse(script ? script.textContent : '[]')
  }
  var fileTable = readTable('adoc-source-files', maps.parseFileTable)
  var includeTable = readTable('adoc-source-includes', maps.parseIncludeTable)

  var restored = page.parsePlace(load(PLACE_KEY))
  forget(PLACE_KEY)
  var replayed = restored // the place the first cursor event is checked against
  var shownStamp = restored === null ? null : restored.stamp
  var shownFile = null // file of the deck shown, from its html event
  var cursor = null // last cursor event: {file, line}
  var cursorStale = false // it is the stale one a reload replayed
  var outline = null // the slide outline, once reveal.js is ready

  function now() {
    return performance.now()
  }

  /** Tell the server about a page action; the page needs no answer. */
  function post(route, body) {
    fetch(route, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    }).catch(function () {})
  }

  /** Move the deck by itself; the scroll gate does not report it. */
  function moveDeck(h, v, f) {
    gate.ownScroll(now())
    // In its scroll view, reveal.js 6.0.2 scrolls to a slide that follows
    // fragments short of it, onto the last fragment before: scroll to the
    // slide's page instead, where no fragment of it is asked for.
    if (Reveal.isScrollView() && !(typeof f === 'number' && f >= 0)) {
      var slide = document.querySelector(
        '.reveal .scroll-page section[data-index-h="' + h + '"][data-index-v="' + v + '"]'
      )
      var scrollPage = slide === null ? null : slide.closest('.scroll-page')
      if (scrollPage !== null) {
        Reveal.getViewportElement().scrollTop = scrollPage.offsetTop
        return
      }
    }
    Reveal.slide(h, v, f)
  }

  /** Show the slide and fragment of the cursor's line. */
  function revealCursor() {
    if (outline === null || cursor === null || shownFile === null || cursorStale) return
    // While the page leads, the editor is where the page put it, not at the
    // last cursor it reported.
    if (gate.pageLeads()) return
    var src = maps.srcForFile(fileTable, shownFile, cursor.file)
    if (src === undefined) return
    var at = deckMap.indicesForLine(outline, includeTable, src, cursor.line)
    if (at !== null) moveDeck(at.h, at.v, at.f)
  }

  /**
   * Report the source line of the slide or fragment shown in the editor's
   * file. Content of a file it includes stands for its `include::`
   * directive; a slide from outside its chapter is not reported, as the
   * editor only moves within its file.
   */
  function sendScroll() {
    if (outline === null || shownFile === null) return
    var file = cursor === null ? shownFile : cursor.file
    var src = maps.srcForFile(fileTable, shownFile, file)
    if (src === undefined) return
    var at = deckMap.sourceForIndices(outline, Reveal.getIndices())
    if (at === null || !sync.includedFiles(includeTable, src)[at.src]) return
    var line = at.src === src ? at.line : sync.includeLineFor(includeTable, src, at.src)
    if (line === null) return
    // A slide or fragment change is a jump for the editor, never a
    // continuous follow.
    post('scroll', { file: file, line: line, cursor: true, place: { line: line, jump: true } })
    gate.reported()
  }

  function onDeckMoved() {
    if (!scrollEditorBox.checked) return
    var verdict = gate.onScroll(now(), document.hasFocus())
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

  // The look the overview returns to: slides or notes.
  var flatLook = settings.look === 'overview' ? 'slides' : settings.look

  function setLook(look) {
    settings.look = look
    if (look !== 'overview') flatLook = look
    lookSelect.value = look
    save(SETTINGS_KEY, page.settingsText(settings))
  }

  /**
   * Show the deck as `look`: at once, or for the scroll look and back from
   * it by loading the page again, at the same place.
   */
  function chooseLook(look) {
    if (look === settings.look) return
    var reload = (look === 'scroll') !== (settings.look === 'scroll')
    setLook(look)
    if (!reload) {
      applyLook()
      return
    }
    var place = shownStamp === null ? null : currentPlace(shownStamp)
    if (place !== null) save(PLACE_KEY, page.placeText(place))
    var query = page.lookSearch(window.location.search, look)
    window.location.replace(window.location.pathname + query + window.location.hash)
  }

  /** Show the deck as `settings.look` says; the overview keeps the notes choice. */
  function applyLook() {
    Reveal.configure({ showNotes: flatLook === 'notes' })
    var overview = settings.look === 'overview'
    // reveal.js closes the overview even when it is not open, by going
    // back to the slide it opened at: in the scroll view, the first.
    if (Reveal.isOverview() !== overview) Reveal.toggleOverview(overview)
  }

  /**
   * A click on a slide in the overview: go there and stay in the overview,
   * where reveal.js would leave it. The editor follows as for any move.
   */
  function onOverviewClick(event) {
    if (!Reveal.isOverview() || !(event.target instanceof Element)) return
    var slide = event.target.closest('.reveal .slides section')
    if (slide === null) return
    // A vertical stack's wrapper: its first slide.
    var first = slide.querySelector('section')
    if (first !== null) slide = first
    event.stopPropagation()
    event.preventDefault()
    gate.userInput(now())
    var at = Reveal.getIndices(slide)
    Reveal.slide(at.h, at.v)
  }

  /** Where the deck stands, for the page loaded next with deck `stamp`. */
  function currentPlace(stamp) {
    var place
    if (outline !== null) {
      var at = Reveal.getIndices()
      place = { h: at.h, v: at.v || 0 }
      if (typeof at.f === 'number') place.f = at.f
    } else if (restored !== null) {
      // reveal.js is not ready yet: the place this page was to return to.
      place = { h: restored.h, v: restored.v }
      if (restored.f !== undefined) place.f = restored.f
    } else return null
    place.stamp = stamp
    place.leads = gate.pageLeads()
    place.cursor = cursor === null ? null : { file: cursor.file, line: cursor.line }
    return place
  }

  function onHtml(message) {
    var action = page.htmlAction(shownStamp, message)
    if (action === 'adopt') shownStamp = page.htmlStamp(message.html)
    if (action !== 'reload') {
      shownFile = message.file
      return
    }
    var place = message.deck === true ? currentPlace(page.htmlStamp(message.html)) : null
    if (place !== null) save(PLACE_KEY, page.placeText(place))
    location.reload()
  }

  function onCursor(message) {
    var time = now()
    gate.cursorEvent(time)
    cursor = message
    cursorStale = page.staleCursor(replayed, message)
    replayed = null
    clearTimeout(followTimer)
    if (!followBox.checked) return
    // Right after the page reported, wait for the echo window to end, then
    // follow, as the document page does.
    if (gate.followsCursor(time)) revealCursor()
    else {
      followTimer = setTimeout(function () {
        if (followBox.checked) revealCursor()
      }, gate.followDelay(time))
    }
  }

  function onReady() {
    if (outline !== null) return
    // The scroll view puts each slide on a page of its own.
    outline = Reveal.isScrollView()
      ? deckMap.outlineFromScrollSlides(document.querySelectorAll('.reveal .scroll-page section[data-index-h]'))
      : deckMap.outlineFromSections(document.querySelectorAll('.reveal .slides > section'))
    if (restored !== null) moveDeck(restored.h, restored.v, restored.f)
    if (followBox.checked) revealCursor()
    applyLook()
  }

  followBox.addEventListener('change', function () {
    if (followBox.checked) revealCursor()
  })

  // Capture: reveal.js moves on the same key or pointer event, and the gate
  // must know about the input before the move is reported.
  function onInput() {
    gate.userInput(now())
  }
  var capture = { capture: true, passive: true }
  window.addEventListener('wheel', onInput, capture)
  window.addEventListener('keydown', onInput, true)
  window.addEventListener('touchstart', onInput, capture)
  window.addEventListener('touchmove', onInput, capture)
  window.addEventListener('pointerdown', function () {
    gate.pointerDown(now())
  }, true)
  window.addEventListener('pointerup', function () {
    gate.pointerUp(now())
  }, true)
  window.addEventListener('pointercancel', function () {
    gate.pointerUp(now())
  }, true)

  document.addEventListener('dblclick', function (event) {
    if (!jumpBox.checked || !(event.target instanceof Element)) return
    if (bar.contains(event.target) || event.target.closest('a')) return
    var anchor = event.target.closest(maps.ANCHOR_SELECTOR)
    if (anchor === null) return
    var target = sync.clickTarget(maps.parseAnchorClass(anchor.className), fileTable, shownFile)
    if (target === null) return
    var selection = window.getSelection()
    if (selection) selection.removeAllRanges()
    post('click', target)
  })

  lookSelect.addEventListener('change', function () {
    chooseLook(lookSelect.value)
  })
  // The number keys, listed in reveal.js's own key help (?).
  LOOK_NAMES.forEach(function (option, index) {
    var key = String(index + 1)
    Reveal.addKeyBinding(
      { keyCode: 49 + index, key: key, description: 'Show ' + option[1].toLowerCase() },
      function () {
        chooseLook(option[0])
      }
    )
  })
  // Capture, before reveal.js's own click handler on the slide.
  document.addEventListener('click', onOverviewClick, true)
  // reveal.js's own keys (Esc, O) open and close the overview too.
  Reveal.on('overviewshown', function () {
    if (settings.look !== 'overview') setLook('overview')
  })
  Reveal.on('overviewhidden', function () {
    if (settings.look === 'overview') setLook(flatLook)
  })

  Reveal.on('slidechanged', onDeckMoved)
  Reveal.on('fragmentshown', onDeckMoved)
  Reveal.on('fragmenthidden', onDeckMoved)
  Reveal.on('ready', onReady)
  if (typeof Reveal.isReady === 'function' && Reveal.isReady()) onReady()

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

  var source = new EventSource('events')
  listen(source, 'html', onHtml)
  listen(source, 'cursor', onCursor)
})()
