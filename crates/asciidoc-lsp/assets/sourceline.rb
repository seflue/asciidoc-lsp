# Asciidoctor extension for the preview: tags every block of the HTML with its
# source line and lists the files the document includes.
#
# - `data-line-N` is the line of the block in its own file.
# - `data-src-K` is added for blocks from an included file; K indexes the
#   file table in the page's `<script id="adoc-source-files">`.
# - In a reveal.js deck, whose converter puts no class on `<li>`, a list
#   item's text starts with an empty `<span>` that carries its markers.
# - `<script id="adoc-source-includes">` lists the includes as
#   `{parent, line, file}`: the directive stands on `line` (1-based) of file
#   `parent`, and pulls in `file`; both are file table indices, `parent` is
#   null for the main document.
#
# - Local image URLs become `files/<path below the workspace root>`, which the
#   preview server serves; the root comes in ASCIIDOC_LSP_ROOT. The output ends
#   with `<script id="adoc-image-files">`, a JSON array of those paths: the
#   server serves only files the shown document names there.
# - Diagram runs write their images to the folder in ASCIIDOC_LSP_GENERATED.
#   The image nodes the diagram processor creates (blocks and inline macros)
#   carry a role while converting; the postprocessor lists the `src` of each
#   marked image whose file is in that folder in
#   `<script id="adoc-generated-images">`, before the image list, and removes
#   the role. The server serves exactly those from that folder.
#   Their `src` ends in `?v=<digest of the file>`, so it changes with the
#   content even where the file name does not.
#
# - Embedded output drops what the standalone page does for `:toc: left|right`:
#   the toc div class (`toc-class`, default `toc2`) and the body classes
#   `<toc-class> toc-<toc-position>`. The toc div gets the class, and
#   `<script id="adoc-body-classes">` lists the body classes for the page,
#   `[]` when the standalone page would add none.
#
# - The preview's TOC choice comes in ASCIIDOC_LSP_TOC as JSON
#   `{mode, previous}`; see TocOverrideTreeprocessor. With it, the output
#   carries `<script id="adoc-toc">`, `{position, docToc}`: where the TOC went
#   and the document's own `:toc: left|right`. Without it, `toc` stays as the
#   document has it.
#
# - `<script id="adoc-page-title">` is the document title as a JSON string of
#   plain text, for the page's tab title; without a title, the file's base
#   name. It does not depend on `showtitle`.
#
# Loaded with `asciidoctor -r <this file>`.
require 'asciidoctor/extensions'
require 'cgi'
require 'digest'
require 'json'
require 'stringio'

# Asciidoctor #4907: a setext (underline) title that spans an include boundary
# shifts the line numbers after it. Turning setext titles off avoids that.
Asciidoctor::Compliance.underline_style_section_titles = false

# Unsaved editor buffers of included files. The LSP names a JSON file
# `{absolute path: text}` in ASCIIDOC_LSP_OVERLAY; for those paths, Asciidoctor
# reads the buffer text instead of the file. This sits below the include
# directive on purpose: Asciidoctor's own reader still resolves the target,
# applies `leveloffset`, `tags`, `lines`, nesting and cycle checks, and
# numbers the lines. An IncludeProcessor would have to redo all of that.
module AdocBufferOverlay
  # Canonical path, like the LSP's keys: Asciidoctor does not resolve
  # symlinks. A file that exists only in an editor buffer keeps its
  # expanded path.
  def self.canonical(path)
    File.realpath(path)
  rescue SystemCallError
    File.expand_path(path)
  end

  TEXTS = begin
    path = ENV['ASCIIDOC_LSP_OVERLAY']
    raw = path ? JSON.parse(File.read(path)) : {}
    raw.each_with_object({}) { |(file, text), map| map[canonical(file)] = text }
  rescue StandardError
    {}
  end

  def self.text_for(path)
    return nil if TEXTS.empty? || !(String === path || path.respond_to?(:to_path))
    TEXTS[canonical(path.to_s)]
  end

  def file?(path)
    AdocBufferOverlay.text_for(path) ? true : super
  end

  def open(path, *args, **kwargs, &block)
    text = AdocBufferOverlay.text_for(path)
    return super unless text
    io = StringIO.new(text.dup.force_encoding(Encoding::UTF_8))
    block ? block.call(io) : io
  end
end

File.singleton_class.prepend AdocBufferOverlay unless AdocBufferOverlay::TEXTS.empty?

# Every include that Asciidoctor resolved: where the directive stood and what
# it pulled in. Skipped and unresolved includes never reach `push_include`.
module AdocIncludes
  LIST = []

  # Hooks the reader at the moment it enters an included file. Then `@file`
  # is still the including file, and the directive line was already consumed,
  # so `@lineno` is one past it.
  module Recorder
    def push_include(data, file = nil, path = nil, lineno = 1, attributes = {})
      LIST << { parent: @file, line: @lineno - 1, file: file } if file && @file
      super
    end
  end
end
Asciidoctor::PreprocessorReader.prepend AdocIncludes::Recorder

# Marks the image node of every generated diagram with a role, so the
# postprocessor knows which images the run produced and under which
# `imagesdir` the converter wrote each one.
module AdocDiagramMark
  ROLE = 'adoc-lsp-generated'

  def create_image_block(*args)
    node = super
    node.add_role ROLE
    node
  end
end

# Lets a caller set the place the reader reports as its mark, for one call.
module AdocReaderMark
  def cursor_at_mark
    Thread.current[:adoc_lsp_mark] || super
  end

  def self.at(place)
    return yield unless place

    previous = Thread.current[:adoc_lsp_mark]
    Thread.current[:adoc_lsp_mark] = place
    begin
      yield
    ensure
      Thread.current[:adoc_lsp_mark] = previous
    end
  end
end
Asciidoctor::Reader.prepend AdocReaderMark

# Corrects two errors of asciidoctor-diagram's block and inline macros:
# - The gem reads a macro's source file before its own error handling, so a
#   missing file aborts the whole run. This logs the missing file the way the
#   gem logs a diagram that failed to render, and puts the message in the
#   macro's place.
# - The gem places its errors at the reader's mark. Inline macros run while
#   converting, when that mark is long past the paragraph; while an inline
#   macro runs, the mark is the start of its paragraph instead.
module AdocDiagramMacroErrors
  def process(parent, target, attributes)
    inline = is_a?(Asciidoctor::Extensions::InlineMacroProcessor)
    place = inline && parent.source_location
    AdocReaderMark.at(place) { super(parent, target, attributes) }
  rescue SystemCallError => e
    text = "Failed to generate image: #{e.message}"
    location = place || parent.document.reader.cursor_at_mark
    logger.error message_with_context(text, source_location: location)
    if inline
      create_inline(parent, :quoted, text, type: :monospaced)
    else
      Asciidoctor::Block.new(parent, :listing, source: text, attributes: attributes)
    end
  end

  def self.install
    %w[DiagramBlockMacroProcessor DiagramInlineMacroProcessor].each do |name|
      next unless Asciidoctor::Diagram.const_defined?(name)

      processor = Asciidoctor::Diagram.const_get(name)
      processor.prepend self unless processor.ancestors.include?(self)
    end
  end
end

class SourceLinePreprocessor < Asciidoctor::Extensions::Preprocessor
  # The CLI has no --sourcemap in 2.0.x; the extension API turns it on.
  def process(doc, reader)
    doc.sourcemap = true
    # The gem loads after this file, so its mixin can only be reached now;
    # before the first block is parsed.
    mixin = defined?(Asciidoctor::Diagram::DiagramProcessor) && Asciidoctor::Diagram::DiagramProcessor
    mixin.prepend AdocDiagramMark if mixin && !mixin.ancestors.include?(AdocDiagramMark)
    AdocIncludes::LIST.clear
    reader
  end
end

class SourceLineTreeprocessor < Asciidoctor::Extensions::Treeprocessor
  # The `[file, line]` of `node`. Asciidoctor parses the content of a `> `
  # quote from a reader of its own, which knows no file and counts from 1:
  # such a block lies before the block that holds it, or has no file where
  # that block has one. It takes the line in the holder's file instead.
  def place(node, loc, places)
    holder = node.parent
    holder = holder.parent while holder && !places.key?(holder)
    return [loc.file, loc.lineno] unless holder
    file, line = places[holder]
    fresh = (loc.file.nil? && !file.nil?) || (loc.file == file && loc.lineno < line)
    return [loc.file, loc.lineno] unless fresh
    [file, line + loc.lineno - 1]
  end

  # reveal.js `%step` list items become fragments, but the revealjs
  # converter writes no role on `<li>`: in a deck, an empty span with the
  # markers at the start of the item's text stands for the item. The text is
  # still source, so the span goes in through the pass macro.
  def mark_list_item(node, role)
    return unless node.is_a?(Asciidoctor::ListItem) && node.text?
    return unless %i[ulist olist].include? node.parent.context
    node.text = %(pass:[<span class="#{role}"></span>]#{node.instance_variable_get :@text})
  end

  def process(doc)
    docfile = doc.attr 'docfile'
    deck = doc.backend == 'revealjs'
    files = []
    places = {}
    doc.find_by(traverse_documents: true).each do |node|
      loc = node.source_location
      next unless loc && !node.is_a?(Asciidoctor::Document)
      places[node] = place(node, loc, places)
      loc_file, lineno = places[node]
      file = loc_file.to_s
      role = "data-line-#{lineno}"
      unless loc_file.nil? || file == docfile
        file = AdocBufferOverlay.canonical(file)
        idx = files.index(file) || (files << file).size - 1
        role = "data-src-#{idx} #{role}"
      end
      node.add_role role
      mark_list_item(node, role) if deck
    end
    main = AdocBufferOverlay.canonical(docfile.to_s)
    # A file that rendered nothing still gets an index, so its include is
    # listed; the page finds no content for it and adds no anchor.
    index_of = lambda do |path|
      path = AdocBufferOverlay.canonical(path.to_s)
      path == main ? nil : (files.index(path) || (files << path).size - 1)
    end
    includes = AdocIncludes::LIST.map do |inc|
      { 'parent' => index_of.call(inc[:parent]), 'line' => inc[:line],
        'file' => index_of.call(inc[:file]) }
    end
    doc.set_attr 'adoc-source-files', JSON.generate(files)
    doc.set_attr 'adoc-source-includes', JSON.generate(includes)
    nil
  end
end

class SourceFilesPostprocessor < Asciidoctor::Extensions::Postprocessor
  # The file table, index to path, as JSON next to the converted blocks.
  def process(doc, output)
    files = (doc.attr('adoc-source-files') || '[]').gsub('</', '<\/')
    includes = (doc.attr('adoc-source-includes') || '[]').gsub('</', '<\/')
    # "</" must not end the script element early.
    %(#{output}\n<script type="application/json" id="adoc-source-files">#{files}</script>\n) +
      %(<script type="application/json" id="adoc-source-includes">#{includes}</script>\n)
  end
end

# Sets or removes `toc` after parsing, so the preview's choice wins over the
# header and the config chain, which Asciidoctor has resolved by then.
#
# - `off`, `left`, `right`: exactly that.
# - `auto`: the `previous` placement if the document's own value is the same
#   as then (the TOC must not pop in while the writer types), else the
#   document's `:toc: left|right`, else a long document gets `left` and a
#   short one none. Long: more than one level-1 section and more than five of
#   level 2 or deeper, includes counted, level-0 parts not.
class TocOverrideTreeprocessor < Asciidoctor::Extensions::Treeprocessor
  POSITIONS = %w[off left right].freeze

  def process(doc)
    instruction = TocOverrideTreeprocessor.instruction
    return nil unless instruction
    doc_toc = document_toc(doc)
    position = position_for(instruction, doc_toc, doc)
    apply(doc, position)
    doc.set_attr 'adoc-toc', JSON.generate('position' => position, 'docToc' => doc_toc)
    nil
  end

  # The parsed ASCIIDOC_LSP_TOC, or nil without a usable one.
  def self.instruction
    raw = ENV['ASCIIDOC_LSP_TOC']
    return nil if raw.nil? || raw.empty?
    instruction = JSON.parse(raw)
    instruction.is_a?(Hash) ? instruction : nil
  rescue JSON::ParserError
    nil
  end

  private

  # `left` or `right` if the document asks for a sidebar, else nil. After
  # parsing, `:toc: left` reads as `toc=""` with `toc-position="left"`.
  def document_toc(doc)
    return nil unless doc.attr?('toc') && doc.attr?('toc-placement', 'auto')
    side = doc.attr 'toc-position'
    %w[left right].include?(side) ? side : nil
  end

  def position_for(instruction, doc_toc, doc)
    mode = instruction['mode']
    return mode if POSITIONS.include?(mode)
    previous = instruction['previous']
    if previous.is_a?(Hash) && previous['docToc'] == doc_toc &&
       POSITIONS.include?(previous['position'])
      return previous['position']
    end
    doc_toc || heuristic(doc)
  end

  def heuristic(doc)
    sections = doc.find_by(context: :section)
    level1 = sections.count { |section| section.level == 1 }
    deeper = sections.count { |section| section.level >= 2 }
    level1 > 1 && deeper > 5 ? 'left' : 'off'
  end

  # The attributes `save_attributes` derives from `:toc: left|right`; the
  # html5 converter reads them when it writes the output. `toclevels` stays.
  def apply(doc, position)
    if position == 'off'
      doc.remove_attr 'toc'
      return
    end
    doc.set_attr 'toc', ''
    doc.set_attr 'toc-placement', 'auto'
    doc.set_attr 'toc-position', position
    doc.set_attr 'toc-class', 'toc2' unless doc.attr? 'toc-class'
  end
end

# The `adoc-toc` report of TocOverrideTreeprocessor, if it ran.
class TocReportPostprocessor < Asciidoctor::Extensions::Postprocessor
  def process(doc, output)
    report = doc.attr 'adoc-toc'
    return output unless report
    # "</" must not end the script element early.
    %(#{output}\n<script type="application/json" id="adoc-toc">#{report.gsub('</', '<\/')}</script>\n)
  end
end

# The standalone page's body classes for a sidebar toc, which embedded output
# lacks (html5 converter, `convert_document`): the same condition decides.
# The toc div gets the `toc-class` the standalone page gives it; the embedded
# converter hardcodes `toc`. The list is JSON for the page, which sets them on
# its own body.
class TocLayoutPostprocessor < Asciidoctor::Extensions::Postprocessor
  TOC_DIV = /\A(<h1[^\n]*<\/h1>\n)?<div id="toc" class="toc">/

  def process(doc, output)
    classes = []
    if doc.sections? && doc.attr?('toc-class') && doc.attr?('toc') &&
       doc.attr?('toc-placement', 'auto')
      toc_class = doc.attr 'toc-class'
      escaped = toc_class.gsub('&', '&amp;').gsub('"', '&quot;').gsub('<', '&lt;').gsub('>', '&gt;')
      # Body classes only go with a rewritten div: a sidebar layout around an
      # inline toc would be worse than none.
      if output.match?(TOC_DIV)
        output = output.sub(TOC_DIV) { %(#{$1}<div id="toc" class="#{escaped}">) }
        classes = toc_class.split + ["toc-#{doc.attr 'toc-position', 'header'}"]
      end
    end
    # "</" must not end the script element early.
    json = JSON.generate(classes).gsub('</', '<\/')
    %(#{output}\n<script type="application/json" id="adoc-body-classes">#{json}</script>\n)
  end
end

# The document title as plain text: tags stripped, the entities that
# Asciidoctor writes decoded.
class PageTitlePostprocessor < Asciidoctor::Extensions::Postprocessor
  def process(doc, output)
    title = CGI.unescapeHTML(doc.doctitle(sanitize: true).to_s).strip
    title = doc.attr('docname').to_s if title.empty?
    # "</" must not end the script element early.
    json = JSON.generate(title).gsub('</', '<\/')
    %(#{output}\n<script type="application/json" id="adoc-page-title">#{json}</script>\n)
  end
end

# Rewrites the `src` of every `<img>` that names a local file below the
# workspace root. The page lives at `/<token>/`, so `images/a.png` would
# resolve there and `../images/a.png` would drop the token; `files/...` is
# relative to the page and goes through the server's file route.
#
# A deck whose `revealjsdir` folder holds no `dist/reveal.js` would show a
# blank page: it loads reveal.js from the CDN instead, and the deck notice
# (`adoc-deck-notice`, written by ImageSrcPostprocessor) tells the reader.
class DeckRevealDirTreeprocessor < Asciidoctor::Extensions::Treeprocessor
  CDN = 'https://cdn.jsdelivr.net/npm/reveal.js@6.0.2'
  NOTICE = 'adoc-lsp-deck-notice'

  def process(doc)
    return unless doc.backend == 'revealjs'
    value = doc.attr 'revealjsdir', 'reveal.js'
    return if value.start_with?('//') || value.match?(ImageSrcPostprocessor::SCHEME)
    # `~` is no home folder in a URL; keep expand_path from reading it so.
    value = "./#{value}" if value.start_with?('~')
    dir = File.expand_path(value, doc.base_dir)
    return if File.file?(File.join(dir, 'dist', 'reveal.js'))
    doc.set_attr 'revealjsdir', CDN
    doc.set_attr NOTICE, "reveal.js not found in #{dir}: the preview loads reveal.js 6.0.2 " \
                         'from cdn.jsdelivr.net. Point :revealjsdir: at your reveal.js copy.'
    nil
  end
end

# In a deck, slide media (`data-background-image`, `data-background-video`,
# `<video src>`) below the root go the same way. The deck's assets are the
# folders of `revealjsdir` and `docinfodir` and the file of `customcss`,
# resolved against the document's folder, also outside the root; every
# `href` and `src` that names a path in one of them, docinfo content
# included, becomes `assets/<n>/<path>`, `n` its index in the asset list.
class ImageSrcPostprocessor < Asciidoctor::Extensions::Postprocessor
  IMG_SRC = /(<img\b[^>]*?\ssrc=")([^"]*)(")/
  # At least two characters: `C:/` is a Windows path, not a scheme.
  SCHEME = /\A[a-zA-Z][a-zA-Z0-9+.\-]+:/
  # An image block up to the end of its content div, which is the first
  # `</div>`: an inline SVG without an `<img>` never takes the image of a
  # later block.
  IMAGE_BLOCK = %r{<div\b[^>]*?\sclass="imageblock[^"]*"[^>]*>(?:(?!</div>).)*}m
  # An inline image (`<span class="image ...">`) up to its closing `</span>`.
  IMAGE_INLINE = %r{<span\b[^>]*?\sclass="image[^"]*"[^>]*>(?:(?!</span>).)*}m
  MARKER = " #{AdocDiagramMark::ROLE}"
  # A deck's tags other than `<img>`, and their attributes that name a file.
  DECK_TAG = /<(?!img\b)([a-zA-Z][a-zA-Z0-9-]*)\b[^>]*>/
  DECK_URL = /(\s(href|src|data-background-image|data-background-video)=")([^"]*)(")/
  MEDIA = %w[data-background-image data-background-video].freeze

  def process(doc, output)
    root = ENV['ASCIIDOC_LSP_ROOT']
    return output if root.nil? || root.empty?
    roots = [File.expand_path(root), AdocBufferOverlay.canonical(root)].uniq
    base = File.expand_path(doc.base_dir)
    assets = doc.backend == 'revealjs' ? deck_assets(doc, base) : nil
    images = []
    generated = []
    generated_dir = ENV['ASCIIDOC_LSP_GENERATED']
    marked = []
    output = output.gsub(Regexp.union(IMAGE_BLOCK, IMAGE_INLINE)) do |block|
      next block unless block.include?(MARKER)
      src = block[IMG_SRC, 2]
      marked << src if src
      block.sub(MARKER, '')
    end
    rewritten = output.gsub(IMG_SRC) do
      head, src, tail = $1, $2, $3
      rel = relative_to_root(src, base, roots)
      images << rel if rel && rel.valid_encoding?
      version = ''
      if rel && rel.valid_encoding? && marked.include?(src) && generated_dir && !generated_dir.empty? &&
         File.file?(generated_file = File.join(generated_dir, File.basename(rel)))
        generated << rel
        # A named diagram keeps its file name when its source changes; the
        # page fetches an unchanged `src` only once, so the URL names the
        # content.
        version = "?v=#{Digest::SHA1.file(generated_file).hexdigest[0, 16]}"
      end
      next "#{head}files/#{encode(rel)}#{version}#{tail}" if rel
      asset = assets && asset_url(src, base, assets)
      asset ? "#{head}#{asset}#{tail}" : "#{head}#{src}#{tail}"
    end
    deck_list = ''
    if assets
      rewritten = rewrite_deck_urls(rewritten, base, roots, assets, images)
      # "</" must not end the script element early.
      deck_list = %(<script type="application/json" id="adoc-deck-assets">#{JSON.generate(assets).gsub('</', '<\/')}</script>\n)
      notice = doc.attr DeckRevealDirTreeprocessor::NOTICE
      # Before the lists, so it stays in the page the server serves.
      deck_list = %(<script type="application/json" id="adoc-deck-notice">#{JSON.generate(notice).gsub('</', '<\/')}</script>\n#{deck_list}) if notice
    end
    # Last in the output, so the server finds it by its end. "</" must not
    # end the script element early.
    json = JSON.generate(images.uniq).gsub('</', '<\/')
    generated_json = JSON.generate(generated.uniq).gsub('</', '<\/')
    list = generated.empty? ? '' : %(<script type="application/json" id="adoc-generated-images">#{generated_json}</script>\n)
    %(#{rewritten}#{deck_list}#{list}<script type="application/json" id="adoc-image-files">#{json}</script>\n)
  end

  private

  # The absolute paths of the deck's asset folders and file; URLs and unset
  # attributes name none. `revealjsdir` defaults to `reveal.js` and an empty
  # `customcss` to `asciidoctor-revealjs.css`, as in the converter.
  def deck_assets(doc, base)
    customcss = doc.attr 'customcss'
    customcss = 'asciidoctor-revealjs.css' if customcss&.empty?
    [doc.attr('revealjsdir', 'reveal.js'), customcss, doc.attr('docinfodir')].filter_map do |value|
      next nil if value.nil? || value.empty? || value.start_with?('//') || value.match?(SCHEME)
      # `~` is no home folder in a URL; keep expand_path from reading it so.
      value = "./#{value}" if value.start_with?('~')
      File.expand_path(value, base)
    end
  end

  # The deck's tags other than `<img>`: slide media below the root become
  # `files/...` and join `images`, the rest of their file attributes go to
  # the assets.
  def rewrite_deck_urls(output, base, roots, assets, images)
    output.gsub(DECK_TAG) do |tag|
      name = $1.downcase
      tag.gsub(DECK_URL) do
        head, attribute, src, tail = $1, $2, $3, $4
        if MEDIA.include?(attribute) || (attribute == 'src' && name == 'video')
          rel = relative_to_root(src, base, roots)
          if rel && rel.valid_encoding?
            images << rel
            next "#{head}files/#{encode(rel)}#{tail}"
          end
        end
        asset = asset_url(src, base, assets)
        asset ? "#{head}#{asset}#{tail}" : "#{head}#{src}#{tail}"
      end
    end
  end

  # `assets/<n>/<path>` for a `src` that names the asset file `n` or a path
  # in the asset folder `n`, the first that fits; nil otherwise.
  def asset_url(src, base, assets)
    return nil if src.empty? || src.start_with?('//') || src.match?(SCHEME)
    path = decode(src.gsub('&amp;', '&'))
    path = "./#{path}" if path.start_with?('~')
    full = File.expand_path(path, base)
    assets.each_with_index do |asset, index|
      return "assets/#{index}/#{encode(File.basename(asset))}" if full == asset && File.file?(asset)
      prefix = asset.end_with?('/') ? asset : "#{asset}/"
      return "assets/#{index}/#{encode(full[prefix.size..])}" if full.start_with?(prefix)
    end
    nil
  rescue ArgumentError, EncodingError
    # One odd target must not fail the whole conversion.
    nil
  end

  # The path of `src` below a root, or nil for URLs with a scheme, `//` URLs,
  # and files outside every root.
  def relative_to_root(src, base, roots)
    return nil if src.empty? || src.start_with?('//') || src.match?(SCHEME)
    # The converter escapes `&` in the attribute value.
    path = decode(src.gsub('&amp;', '&'))
    # `~` is no home folder in a URL; keep expand_path from reading it so.
    path = "./#{path}" if path.start_with?('~')
    full = File.expand_path(path, base)
    candidates = [full, AdocBufferOverlay.canonical(full)].uniq
    roots.each do |root|
      candidates.each do |candidate|
        prefix = root.end_with?('/') ? root : "#{root}/"
        return candidate[prefix.size..] if candidate.start_with?(prefix)
      end
    end
    nil
  rescue ArgumentError, EncodingError
    # One odd target must not fail the whole conversion.
    nil
  end

  def decode(text)
    text.b.gsub(/%([0-9A-Fa-f]{2})/n) { $1.hex.chr }.force_encoding(Encoding::UTF_8)
  end

  def encode(path)
    path.b.gsub(%r{[^A-Za-z0-9\-._~/]}n) { |char| format('%%%02X', char.ord) }
  end
end

Asciidoctor::Extensions.register do
  # A registry binds each processor's `process` when it activates its groups,
  # before any preprocessor runs. This group is registered before the gem's,
  # so the patch is in place when the gem's groups bind theirs.
  AdocDiagramMacroErrors.install if defined?(Asciidoctor::Diagram)
  preprocessor SourceLinePreprocessor
  treeprocessor SourceLineTreeprocessor
  treeprocessor TocOverrideTreeprocessor
  treeprocessor DeckRevealDirTreeprocessor
  postprocessor SourceFilesPostprocessor
  postprocessor TocLayoutPostprocessor
  postprocessor TocReportPostprocessor
  postprocessor PageTitlePostprocessor
  postprocessor ImageSrcPostprocessor
end
