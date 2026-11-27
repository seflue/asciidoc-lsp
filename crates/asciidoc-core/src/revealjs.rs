//! What the server knows about the asciidoctor-revealjs converter (6.x): its
//! document attributes, slide attributes, roles and options, and which
//! documents are decks.

use crate::builtin_attributes::{builtin_attribute, BuiltinValues};
use crate::pdf_header::{PdfHeader, REVEALJS};
use crate::workspace::Workspace;
use std::path::Path;

/// One name of the converter with what it does and, for a document
/// attribute, its default and the values it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevealEntry {
    pub name: &'static str,
    pub description: &'static str,
    pub default: Option<&'static str>,
    pub values: BuiltinValues,
}

impl RevealEntry {
    /// The fixed values of the entry; empty unless it takes a choice.
    #[must_use]
    pub fn choices(&self) -> &'static [&'static str] {
        match self.values {
            BuiltinValues::Choices(choices) => choices,
            BuiltinValues::None | BuiltinValues::Example(_) => &[],
        }
    }
}

const BOOLEAN: BuiltinValues = BuiltinValues::Choices(&["true", "false"]);
const TRANSITIONS: BuiltinValues =
    BuiltinValues::Choices(&["none", "fade", "slide", "convex", "concave", "zoom"]);
const SPEEDS: BuiltinValues = BuiltinValues::Choices(&["default", "fast", "slow"]);
const NULLABLE: BuiltinValues = BuiltinValues::Choices(&["null", "true", "false"]);

const fn doc(
    name: &'static str,
    default: &'static str,
    description: &'static str,
    values: BuiltinValues,
) -> RevealEntry {
    RevealEntry {
        name,
        description,
        default: Some(default),
        values,
    }
}

const fn plain(name: &'static str, description: &'static str) -> RevealEntry {
    RevealEntry {
        name,
        description,
        default: None,
        values: BuiltinValues::None,
    }
}

const fn slide(
    name: &'static str,
    description: &'static str,
    values: BuiltinValues,
) -> RevealEntry {
    RevealEntry {
        name,
        description,
        default: None,
        values,
    }
}

/// The document attributes of the converter, in the order completion offers
/// them. Names are lower case; Asciidoctor reads attribute names without
/// regard to case.
pub const DOCUMENT_ATTRIBUTES: &[RevealEntry] = &[
    doc(
        "revealjs_theme",
        "black",
        "reveal.js theme",
        BuiltinValues::Choices(&[
            "beige",
            "black",
            "black-contrast",
            "blood",
            "dracula",
            "league",
            "moon",
            "night",
            "serif",
            "simple",
            "sky",
            "solarized",
            "white",
            "white-contrast",
        ]),
    ),
    RevealEntry {
        name: "revealjs_customtheme",
        description: "Path or URL of a custom theme stylesheet, used instead of revealjs_theme",
        default: None,
        values: BuiltinValues::Example("theme/custom.css"),
    },
    doc(
        "revealjsdir",
        "reveal.js",
        "Location of the reveal.js distribution, a relative path or a URL",
        BuiltinValues::Example("../reveal.js"),
    ),
    doc(
        "revealjs_controls",
        "true",
        "Show the navigation arrows",
        BOOLEAN,
    ),
    doc(
        "revealjs_controlstutorial",
        "true",
        "Hint that shows how to navigate",
        BOOLEAN,
    ),
    doc(
        "revealjs_controlslayout",
        "bottom-right",
        "Where the navigation arrows sit",
        BuiltinValues::Choices(&["edges", "bottom-right"]),
    ),
    doc(
        "revealjs_controlsbackarrows",
        "faded",
        "How the back arrows show",
        BuiltinValues::Choices(&["faded", "hidden", "visible"]),
    ),
    doc(
        "revealjs_progress",
        "true",
        "Show the progress bar",
        BOOLEAN,
    ),
    doc(
        "revealjs_slidenumber",
        "false",
        "Show the slide number; the value picks its format",
        BuiltinValues::Choices(&["true", "false", "h.v", "h/v", "c", "c/t"]),
    ),
    doc(
        "revealjs_showslidenumber",
        "all",
        "Contexts in which the slide number shows",
        BuiltinValues::Choices(&["all", "speaker", "print"]),
    ),
    doc(
        "revealjs_hash",
        "false",
        "Put the slide position in the URL hash",
        BOOLEAN,
    ),
    doc(
        "revealjs_history",
        "false",
        "Push each slide change to the browser history",
        BOOLEAN,
    ),
    doc(
        "revealjs_keyboard",
        "true",
        "Enable keyboard shortcuts",
        BOOLEAN,
    ),
    doc(
        "revealjs_overview",
        "true",
        "Enable the slide overview",
        BOOLEAN,
    ),
    doc(
        "revealjs_disablelayout",
        "false",
        "Turn off reveal.js scaling and centering",
        BOOLEAN,
    ),
    doc(
        "revealjs_center",
        "true",
        "Center slides vertically",
        BOOLEAN,
    ),
    doc("revealjs_touch", "true", "Enable touch navigation", BOOLEAN),
    doc("revealjs_loop", "false", "Loop the presentation", BOOLEAN),
    doc(
        "revealjs_rtl",
        "false",
        "Right-to-left presentation direction",
        BOOLEAN,
    ),
    doc(
        "revealjs_navigationmode",
        "default",
        "How the arrow keys move through the slides",
        BuiltinValues::Choices(&["default", "linear", "grid"]),
    ),
    doc(
        "revealjs_shuffle",
        "false",
        "Randomize the slide order on load",
        BOOLEAN,
    ),
    doc(
        "revealjs_fragments",
        "true",
        "Enable fragments (step-wise reveal)",
        BOOLEAN,
    ),
    doc(
        "revealjs_fragmentinurl",
        "false",
        "Put the fragment in the URL",
        BOOLEAN,
    ),
    doc(
        "revealjs_embedded",
        "false",
        "Embed the deck in a page element instead of the full viewport",
        BOOLEAN,
    ),
    doc(
        "revealjs_help",
        "true",
        "Enable the help overlay (?)",
        BOOLEAN,
    ),
    doc(
        "revealjs_shownotes",
        "false",
        "Show the speaker notes to all viewers",
        BOOLEAN,
    ),
    doc(
        "revealjs_autoplaymedia",
        "null",
        "Autoplay embedded media: null leaves it to data-autoplay",
        NULLABLE,
    ),
    doc(
        "revealjs_preloadiframes",
        "null",
        "Preload iframes: null leaves it to data-preload",
        NULLABLE,
    ),
    doc(
        "revealjs_autoslide",
        "0",
        "Milliseconds before the next slide; 0 turns it off",
        BuiltinValues::Example("5000"),
    ),
    doc(
        "revealjs_autoslidestoppable",
        "true",
        "Stop auto-sliding on user input",
        BOOLEAN,
    ),
    doc(
        "revealjs_autoslidemethod",
        "Reveal.navigateNext",
        "JavaScript function that advances auto-sliding",
        BuiltinValues::Example("Reveal.navigateNext"),
    ),
    doc(
        "revealjs_defaulttiming",
        "120",
        "Seconds per slide for the speaker view timer",
        BuiltinValues::Example("120"),
    ),
    doc(
        "revealjs_totaltime",
        "0",
        "Total time in seconds for the speaker view timer",
        BuiltinValues::Example("1800"),
    ),
    doc(
        "revealjs_minimumtimeperslide",
        "0",
        "Minimum seconds per slide for the speaker view timer",
        BuiltinValues::Example("30"),
    ),
    doc(
        "revealjs_mousewheel",
        "false",
        "Navigate with the mouse wheel",
        BOOLEAN,
    ),
    doc(
        "revealjs_hideinactivecursor",
        "true",
        "Hide the cursor after a pause",
        BOOLEAN,
    ),
    doc(
        "revealjs_hidecursortime",
        "5000",
        "Milliseconds of inactivity before the cursor hides",
        BuiltinValues::Example("5000"),
    ),
    doc(
        "revealjs_hideaddressbar",
        "true",
        "Hide the address bar on mobile devices",
        BOOLEAN,
    ),
    doc(
        "revealjs_previewlinks",
        "false",
        "Open links in an iframe overlay",
        BOOLEAN,
    ),
    doc(
        "revealjs_transition",
        "slide",
        "Transition between slides",
        TRANSITIONS,
    ),
    doc(
        "revealjs_transitionspeed",
        "default",
        "Speed of the slide transition",
        SPEEDS,
    ),
    doc(
        "revealjs_backgroundtransition",
        "fade",
        "Transition between slide backgrounds",
        TRANSITIONS,
    ),
    doc(
        "revealjs_viewdistance",
        "3",
        "Number of slides away from the current one that stay visible",
        BuiltinValues::Example("3"),
    ),
    doc(
        "revealjs_mobileviewdistance",
        "3",
        "The same for mobile devices",
        BuiltinValues::Example("3"),
    ),
    doc(
        "revealjs_parallaxbackgroundimage",
        "",
        "Parallax background image",
        BuiltinValues::Example("images/background.jpg"),
    ),
    doc(
        "revealjs_parallaxbackgroundsize",
        "",
        "Size of the parallax background image, in CSS syntax",
        BuiltinValues::Example("2100px 900px"),
    ),
    doc(
        "revealjs_parallaxbackgroundhorizontal",
        "null",
        "Pixels the parallax background moves per horizontal slide",
        BuiltinValues::Example("200"),
    ),
    doc(
        "revealjs_parallaxbackgroundvertical",
        "null",
        "Pixels the parallax background moves per vertical slide",
        BuiltinValues::Example("50"),
    ),
    doc(
        "revealjs_display",
        "block",
        "CSS display mode of the slides",
        BuiltinValues::Example("block"),
    ),
    doc(
        "revealjs_width",
        "960",
        "Width of the slide area in pixels",
        BuiltinValues::Example("1280"),
    ),
    doc(
        "revealjs_height",
        "700",
        "Height of the slide area in pixels",
        BuiltinValues::Example("720"),
    ),
    doc(
        "revealjs_margin",
        "0.1",
        "Factor of the display size left empty around the content",
        BuiltinValues::Example("0.1"),
    ),
    doc(
        "revealjs_minscale",
        "0.2",
        "Smallest scale the content shrinks to",
        BuiltinValues::Example("0.2"),
    ),
    doc(
        "revealjs_maxscale",
        "1.5",
        "Largest scale the content grows to",
        BuiltinValues::Example("1.5"),
    ),
    doc(
        "revealjs_pdfseparatefragments",
        "true",
        "Print each fragment on its own PDF page",
        BOOLEAN,
    ),
    doc(
        "revealjs_pdfmaxpagesperslide",
        "1",
        "Maximum PDF pages per slide",
        BuiltinValues::Example("1"),
    ),
    RevealEntry {
        name: "revealjs_plugin_zoom",
        description: "The zoom plugin; `disabled` turns it off",
        default: None,
        values: BuiltinValues::Choices(&["disabled"]),
    },
    RevealEntry {
        name: "revealjs_plugin_notes",
        description: "The speaker notes plugin; `disabled` turns it off",
        default: None,
        values: BuiltinValues::Choices(&["disabled"]),
    },
    RevealEntry {
        name: "revealjs_plugin_search",
        description: "The search plugin; `enabled` turns it on",
        default: None,
        values: BuiltinValues::Choices(&["enabled"]),
    },
    RevealEntry {
        name: "customcss",
        description: "Stylesheet linked after the theme; empty means asciidoctor-revealjs.css",
        default: None,
        values: BuiltinValues::Example("theme/custom.css"),
    },
    RevealEntry {
        name: "highlightjs-theme",
        description: "highlight.js theme stylesheet for source blocks",
        default: None,
        values: BuiltinValues::Example("highlight/monokai.css"),
    },
    RevealEntry {
        name: "highlightjsdir",
        description: "Location of highlight.js, instead of the CDN",
        default: None,
        values: BuiltinValues::Example("highlight"),
    },
    RevealEntry {
        name: "highlightjs-languages",
        description: "Comma-separated languages highlight.js loads",
        default: None,
        values: BuiltinValues::Example("yaml,rust"),
    },
    RevealEntry {
        name: "mathjaxdir",
        description: "Location of MathJax, instead of the CDN",
        default: None,
        values: BuiltinValues::Example("mathjax/es5"),
    },
    RevealEntry {
        name: "font-awesome-version",
        description: "Font Awesome version loaded for icons",
        default: None,
        values: BuiltinValues::Example("6.5.1"),
    },
    RevealEntry {
        name: "iconfont-cdn",
        description: "URL of the icon font stylesheet, instead of the default CDN",
        default: None,
        values: BuiltinValues::Example("https://cdn.example.org/fontawesome/css/all.css"),
    },
    plain(
        "title-slide-transition",
        "Transition of the title slide, as slide attribute transition",
    ),
    plain(
        "title-slide-transition-speed",
        "Transition speed of the title slide",
    ),
    plain(
        "title-slide-background",
        "Background of the title slide, any CSS background value",
    ),
    plain(
        "title-slide-background-gradient",
        "Gradient background of the title slide",
    ),
    plain(
        "title-slide-background-size",
        "Background size of the title slide",
    ),
    plain(
        "title-slide-background-image",
        "Background image of the title slide; imagesdir applies",
    ),
    plain(
        "title-slide-background-video",
        "Background video of the title slide",
    ),
    plain(
        "title-slide-background-video-loop",
        "Loop the background video of the title slide",
    ),
    plain(
        "title-slide-background-video-muted",
        "Mute the background video of the title slide",
    ),
    plain(
        "title-slide-background-opacity",
        "Background opacity of the title slide, 0 to 1",
    ),
    plain(
        "title-slide-background-iframe",
        "Background iframe of the title slide",
    ),
    plain(
        "title-slide-background-color",
        "Background color of the title slide",
    ),
    plain(
        "title-slide-background-repeat",
        "Background repeat of the title slide",
    ),
    plain(
        "title-slide-background-position",
        "Background position of the title slide",
    ),
    plain(
        "title-slide-background-transition",
        "Background transition of the title slide",
    ),
];

/// The attributes of a block attribute line that the converter maps to the
/// slide (`[background-color=...]` on a section becomes
/// `data-background-color`).
pub const SLIDE_ATTRIBUTES: &[RevealEntry] = &[
    slide(
        "background-color",
        "Background color of the slide, any CSS color",
        BuiltinValues::Example("#ff0000"),
    ),
    slide(
        "background-image",
        "Background image of the slide; imagesdir applies. Default size: cover, position: center, repeat: no-repeat",
        BuiltinValues::Example("image.png"),
    ),
    slide(
        "background-size",
        "Size of the background image. Default: cover",
        BuiltinValues::Example("cover"),
    ),
    slide(
        "background-position",
        "Position of the background image. Default: center",
        BuiltinValues::Example("center"),
    ),
    slide(
        "background-repeat",
        "Repeat of the background image. Default: no-repeat",
        BuiltinValues::Example("no-repeat"),
    ),
    slide(
        "background-opacity",
        "Opacity of the background image or video, 0 to 1. Default: 1",
        BuiltinValues::Example("0.5"),
    ),
    slide(
        "background-gradient",
        "Background gradient of the slide, any CSS gradient",
        BuiltinValues::Example("linear-gradient(to bottom, #283b95, #17b2c3)"),
    ),
    slide(
        "background-video",
        "Background video of the slide",
        BuiltinValues::Example("video.mp4"),
    ),
    slide(
        "background-video-loop",
        "Loop the background video",
        BuiltinValues::None,
    ),
    slide(
        "background-video-muted",
        "Mute the background video",
        BuiltinValues::None,
    ),
    slide(
        "background-iframe",
        "Web page shown as the slide background",
        BuiltinValues::Example("https://example.org"),
    ),
    slide(
        "background-transition",
        "Transition of the slide background",
        TRANSITIONS,
    ),
    slide(
        "transition",
        "Transition of this slide; also <style>-in and <style>-out",
        TRANSITIONS,
    ),
    slide(
        "transition-speed",
        "Speed of the transition of this slide",
        SPEEDS,
    ),
    slide(
        "state",
        "Class that reveal.js sets on the viewport while the slide shows",
        BuiltinValues::Example("make-it-pop"),
    ),
    slide(
        "autoslide",
        "Milliseconds before auto-sliding moves on from this slide",
        BuiltinValues::Example("5000"),
    ),
    slide(
        "auto-animate",
        "Animate the change from the previous slide",
        BuiltinValues::None,
    ),
    slide(
        "auto-animate-easing",
        "Easing of the auto-animation",
        BuiltinValues::Example("ease-in-out"),
    ),
    slide(
        "auto-animate-unmatched",
        "Whether unmatched elements animate",
        BOOLEAN,
    ),
    slide(
        "auto-animate-duration",
        "Duration of the auto-animation in seconds",
        BuiltinValues::Example("1.0"),
    ),
    slide(
        "auto-animate-id",
        "Id that pairs slides for auto-animation",
        BuiltinValues::Example("group"),
    ),
    slide(
        "auto-animate-restart",
        "Start a new auto-animation group at this slide",
        BuiltinValues::None,
    ),
    slide(
        "step",
        "Position of the block in the fragment order (becomes data-fragment-index)",
        BuiltinValues::Example("1"),
    ),
];

/// Roles with a meaning for the converter or reveal.js.
pub const ROLES: &[RevealEntry] = &[
    plain(
        "notes",
        "Speaker notes: the block is not shown on the slide",
    ),
    plain("aside", "Speaker notes, same as notes"),
    plain("speaker", "Speaker notes, same as notes"),
    plain(
        "step",
        "Reveal the block or inline text step by step (a fragment)",
    ),
    plain("fade-out", "Fragment style: fades out"),
    plain("fade-up", "Fragment style: fades in while sliding up"),
    plain("fade-down", "Fragment style: fades in while sliding down"),
    plain("fade-left", "Fragment style: fades in while sliding left"),
    plain("fade-right", "Fragment style: fades in while sliding right"),
    plain("fade-in-then-out", "Fragment style: fades in, then out"),
    plain(
        "fade-in-then-semi-out",
        "Fragment style: fades in, then to half",
    ),
    plain("grow", "Fragment style: grows"),
    plain("shrink", "Fragment style: shrinks"),
    plain("strike", "Fragment style: strikes through"),
    plain("highlight-red", "Fragment style: turns red"),
    plain("highlight-green", "Fragment style: turns green"),
    plain("highlight-blue", "Fragment style: turns blue"),
    plain(
        "highlight-current-red",
        "Fragment style: red while it is the current fragment",
    ),
    plain(
        "highlight-current-green",
        "Fragment style: green while it is the current fragment",
    ),
    plain(
        "highlight-current-blue",
        "Fragment style: blue while it is the current fragment",
    ),
    plain(
        "current-visible",
        "Fragment style: visible only while it is the current fragment",
    ),
    plain("semi-fade-out", "Fragment style: fades out to half"),
    plain("custom", "Fragment style: none, for your own CSS"),
    plain(
        "stretch",
        "Stretch the block to the free height of the slide (works when nested)",
    ),
    plain(
        "r-stack",
        "Layer the children of an open block on top of each other",
    ),
    plain("r-hstack", "Lay out the children of an open block in a row"),
    plain(
        "r-vstack",
        "Lay out the children of an open block in a column",
    ),
    plain(
        "r-fit-text",
        "Make the text as large as possible without overflowing the slide",
    ),
    plain(
        "r-stretch",
        "Stretch a direct child of the slide; rarely works, use stretch",
    ),
    plain("r-frame", "Draw a frame around the element"),
    plain(
        "columns",
        "Slide role: lay out the column blocks side by side",
    ),
    plain("column", "Block role: one column of a columns slide"),
    plain("wrap", "Slide role: let the columns wrap"),
    plain("is-vcentered", "Slide role: center the columns vertically"),
    plain("is-full", "Column width: full"),
    plain("is-four-fifths", "Column width: four fifths"),
    plain("is-three-quarters", "Column width: three quarters"),
    plain("is-two-thirds", "Column width: two thirds"),
    plain("is-three-fifths", "Column width: three fifths"),
    plain("is-half", "Column width: half"),
    plain("is-two-fifths", "Column width: two fifths"),
    plain("is-one-third", "Column width: one third"),
    plain("is-one-quarter", "Column width: one quarter"),
    plain("is-one-fifth", "Column width: one fifth"),
    plain("has-text-left", "Align the text of a column to the left"),
    plain("has-text-right", "Align the text of a column to the right"),
    plain("has-text-justified", "Justify the text of a column"),
    plain(
        "background",
        "Slide role: with a color role, use its background color as the slide background",
    ),
    plain("canvas", "Same as background"),
    plain("right", "Align the block to the right"),
    plain("text-left", "Align the text to the left"),
    plain("text-right", "Align the text to the right"),
    plain("text-center", "Center the text"),
    plain("text-justify", "Justify the text"),
    plain("small", "On a paragraph: set it as <small> text"),
];

/// Options with a meaning for the converter.
pub const OPTIONS: &[RevealEntry] = &[
    plain(
        "step",
        "Reveal the block step by step; not supported on description lists",
    ),
    plain(
        "rowstep",
        "Table: reveal each body row step by step; the header stays visible",
    ),
    plain(
        "notitle",
        "Section: hide the slide title but keep its id for linking",
    ),
    plain(
        "conceal",
        "Section: hide the slide title but keep its id for linking",
    ),
    plain(
        "loop",
        "Section: loop the background video. Video: loop the playback",
    ),
    plain(
        "muted",
        "Section: mute the background video. Video: mute the sound",
    ),
    plain(
        "auto-animate",
        "Section: animate the change from the previous slide",
    ),
    plain(
        "auto-animate-restart",
        "Section: start a new auto-animation group",
    ),
    plain(
        "collapsible",
        "Example block: render it as a collapsible <details>",
    ),
    plain("open", "Collapsible example block: start expanded"),
    plain("linenums", "Source block: show line numbers"),
    plain(
        "trim",
        "Source block: remove the whitespace around the code (data-trim)",
    ),
    plain("autoplay", "Video: start playing automatically"),
    plain("nocontrols", "Video: hide the controls"),
    plain("nofullscreen", "Video: disable fullscreen"),
];

fn find(table: &'static [RevealEntry], name: &str) -> Option<&'static RevealEntry> {
    table.iter().find(|entry| entry.name == name)
}

/// The document attribute `name`, matched ASCII case-insensitively.
#[must_use]
pub fn document_attribute(name: &str) -> Option<&'static RevealEntry> {
    DOCUMENT_ATTRIBUTES
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(name))
}

/// The document attribute `name` of the built-in catalog or, failing that,
/// of the converter, matched ASCII case-insensitively. A built-in attribute
/// has no default here.
#[must_use]
pub fn catalog_document_attribute(name: &str) -> Option<RevealEntry> {
    builtin_attribute(name)
        .map(|attribute| RevealEntry {
            name: attribute.name,
            description: attribute.description,
            default: None,
            values: attribute.values,
        })
        .or_else(|| document_attribute(name).copied())
}

/// The slide attribute `name`.
#[must_use]
pub fn slide_attribute(name: &str) -> Option<&'static RevealEntry> {
    find(SLIDE_ATTRIBUTES, name)
}

/// The role `name`.
#[must_use]
pub fn role(name: &str) -> Option<&'static RevealEntry> {
    find(ROLES, name)
}

/// The option `name`.
#[must_use]
pub fn option(name: &str) -> Option<&'static RevealEntry> {
    find(OPTIONS, name)
}

/// Hover text of an entry: the description, the default and the values.
#[must_use]
pub fn describe(entry: &RevealEntry) -> String {
    let mut parts = vec![entry.description.to_string()];
    if let Some(default) = entry.default {
        let shown = if default.is_empty() { "empty" } else { default };
        parts.push(format!("Default: {shown}"));
    }
    let choices = entry.choices();
    if !choices.is_empty() {
        parts.push(format!("Values: {}", choices.join(", ")));
    }
    parts.join("\n\n")
}

/// Whether `document` is a deck: a top-level document whose header sets a
/// `revealjs_*` attribute. The header is read as a reveal.js build reads it,
/// with the files it includes and its conditionals; an entry in a branch the
/// build may skip does not count.
#[must_use]
pub fn is_deck_document(workspace: &Workspace, document: &Path) -> bool {
    let document = workspace.indexed_path(document);
    workspace.documents().contains_key(&document)
        && PdfHeader::read_for(workspace, &document, &REVEALJS).sets_prefix("revealjs_")
}

/// Whether `file` is part of a deck: a top-level document that reads it is
/// a deck. A file no document includes is its own top-level document.
#[must_use]
pub fn is_in_deck(workspace: &Workspace, file: &Path) -> bool {
    let file = workspace.indexed_path(file);
    workspace
        .top_level_documents_or_self(&file)
        .iter()
        .any(|top| is_deck_document(workspace, top))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn workspace(files: &[(&str, &str)]) -> (tempfile::TempDir, Workspace) {
        let tmp = tempfile::tempdir().unwrap();
        for (path, content) in files {
            let path = tmp.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
        }
        let mut ws = Workspace::new(tmp.path());
        ws.scan_workspace();
        (tmp, ws)
    }

    fn in_deck(files: &[(&str, &str)], file: &str) -> bool {
        let (tmp, ws) = workspace(files);
        is_in_deck(&ws, &tmp.path().join(file).canonicalize().unwrap())
    }

    #[test]
    fn test_catalog_names_are_unique() {
        for table in [DOCUMENT_ATTRIBUTES, SLIDE_ATTRIBUTES, ROLES, OPTIONS] {
            let mut names = std::collections::HashSet::new();
            for entry in table {
                assert!(names.insert(entry.name), "duplicate {}", entry.name);
            }
        }
    }

    #[test]
    fn test_document_attribute_lookup_ignores_case_and_carries_values() {
        let entry = document_attribute("revealjs_slideNumber").unwrap();
        assert_eq!(entry.name, "revealjs_slidenumber");
        assert_eq!(entry.default, Some("false"));
        assert!(entry.choices().contains(&"c/t"));
        assert_eq!(document_attribute("revealjs_nothing"), None);
    }

    #[test]
    fn test_catalog_lookup_finds_builtin_before_converter_attributes() {
        let toc = catalog_document_attribute("TOC").unwrap();
        assert_eq!(toc.name, "toc");
        assert_eq!(toc.default, None);
        assert_eq!(toc.choices(), ["auto", "left", "right", "preamble"]);
        let theme = catalog_document_attribute("revealjs_Theme").unwrap();
        assert_eq!(theme.default, Some("black"));
        assert_eq!(catalog_document_attribute("myattr"), None);
    }

    #[test]
    fn test_section_file_two_includes_below_a_deck_is_in_the_deck() {
        let files = [
            (
                "deck.adoc",
                "= Deck\n:revealjs_theme: white\n\ninclude::a.adoc[]\n",
            ),
            ("a.adoc", "== A\n\ninclude::sub/b.adoc[]\n"),
            ("sub/b.adoc", "== B\n"),
        ];
        assert!(in_deck(&files, "a.adoc"));
        assert!(in_deck(&files, "sub/b.adoc"));
    }

    #[test]
    fn test_section_file_two_includes_below_a_plain_document_is_not_in_a_deck() {
        let files = [
            ("doc.adoc", "= Doc\n\ninclude::a.adoc[]\n"),
            ("a.adoc", "== A\n\ninclude::sub/b.adoc[]\n"),
            ("sub/b.adoc", "== B\n"),
        ];
        assert!(!in_deck(&files, "sub/b.adoc"));
    }

    #[test]
    fn test_theme_choices_are_the_reveal_themes() {
        let theme = document_attribute("revealjs_theme").unwrap();
        assert_eq!(theme.choices().len(), 14);
        assert!(theme.choices().contains(&"white-contrast"));
    }

    #[test]
    fn test_roles_and_options_are_found_by_exact_name() {
        assert!(role("notes").is_some());
        assert!(role("r-fit-text").is_some());
        assert!(option("conceal").is_some());
        assert!(option("notes").is_none());
        assert!(slide_attribute("background-image").is_some());
    }

    #[test]
    fn test_describe_shows_default_and_values() {
        let text = describe(document_attribute("revealjs_transition").unwrap());
        assert_eq!(
            text,
            "Transition between slides\n\nDefault: slide\n\nValues: none, fade, slide, convex, concave, zoom"
        );
        assert_eq!(
            describe(role("notes").unwrap()),
            role("notes").unwrap().description
        );
    }

    #[test]
    fn test_deck_document_sets_a_revealjs_attribute_in_its_header() {
        assert!(in_deck(
            &[("deck.adoc", "= Deck\n:revealjs_theme: white\n\n== One\n")],
            "deck.adoc"
        ));
    }

    #[test]
    fn test_deck_header_attribute_before_the_title_counts() {
        assert!(in_deck(
            &[("deck.adoc", ":revealjs_theme: white\n= Deck\n")],
            "deck.adoc"
        ));
    }

    #[test]
    fn test_plain_document_is_no_deck() {
        assert!(!in_deck(
            &[("doc.adoc", "= Doc\n:toc: left\n\n== One\n")],
            "doc.adoc"
        ));
    }

    #[test]
    fn test_revealjs_attribute_in_the_body_does_not_make_a_deck() {
        assert!(!in_deck(
            &[("doc.adoc", "= Doc\n\n:revealjs_theme: white\n")],
            "doc.adoc"
        ));
    }

    #[test]
    fn test_unset_revealjs_attribute_does_not_make_a_deck() {
        assert!(!in_deck(
            &[("doc.adoc", "= Doc\n:revealjs_theme!:\n")],
            "doc.adoc"
        ));
    }

    #[test]
    fn test_section_file_read_by_a_deck_is_in_the_deck() {
        let files = [
            (
                "deck.adoc",
                "= Deck\n:revealjs_theme: white\n\ninclude::sections/one.adoc[]\n",
            ),
            ("sections/one.adoc", "== One\n\ntext\n"),
        ];
        assert!(in_deck(&files, "sections/one.adoc"));
    }

    #[test]
    fn test_section_file_read_by_a_plain_document_is_not_in_a_deck() {
        let files = [
            ("doc.adoc", "= Doc\n\ninclude::sections/one.adoc[]\n"),
            ("sections/one.adoc", "== One\n\ntext\n"),
        ];
        assert!(!in_deck(&files, "sections/one.adoc"));
    }

    #[test]
    fn test_file_in_a_deck_and_a_plain_document_is_in_a_deck() {
        let files = [
            (
                "deck.adoc",
                "= Deck\n:revealjs_theme: white\n\ninclude::one.adoc[]\n",
            ),
            ("doc.adoc", "= Doc\n\ninclude::one.adoc[]\n"),
            ("one.adoc", "== One\n"),
        ];
        assert!(in_deck(&files, "one.adoc"));
    }

    #[test]
    fn test_revealjs_attribute_in_a_file_the_header_includes_makes_a_deck() {
        let files = [
            (
                "deck.adoc",
                "= Deck\ninclude::settings.adoc[]\n\ninclude::sections/one.adoc[]\n",
            ),
            ("settings.adoc", ":icons: font\n:revealjs_theme: white\n"),
            ("sections/one.adoc", "== One\n"),
        ];
        assert!(in_deck(&files, "deck.adoc"));
        assert!(in_deck(&files, "sections/one.adoc"));
    }

    #[test]
    fn test_editing_the_included_settings_away_ends_the_deck() {
        let (tmp, mut ws) = workspace(&[
            (
                "deck.adoc",
                "= Deck\ninclude::settings.adoc[]\n\ninclude::one.adoc[]\n",
            ),
            ("settings.adoc", ":revealjs_theme: white\n"),
            ("one.adoc", "== One\n"),
        ]);
        let one = tmp.path().join("one.adoc").canonicalize().unwrap();
        assert!(is_in_deck(&ws, &one));
        let settings = tmp.path().join("settings.adoc").canonicalize().unwrap();
        let overrides = std::collections::HashMap::from([(
            settings.clone(),
            std::sync::Arc::new(":toc: white\n".to_owned()),
        )]);
        ws.update_file(&settings, &overrides);
        assert!(!is_in_deck(&ws, &one));
    }

    #[test]
    fn test_revealjs_attribute_in_a_file_the_body_includes_does_not_make_a_deck() {
        let files = [
            ("doc.adoc", "= Doc\n\ninclude::settings.adoc[]\n"),
            ("settings.adoc", ":revealjs_theme: white\n"),
        ];
        assert!(!in_deck(&files, "doc.adoc"));
    }

    #[test]
    fn test_revealjs_attribute_for_the_reveal_backend_only_makes_a_deck() {
        let deck = "= Deck\nifdef::backend-revealjs[]\n:revealjs_theme: white\nendif::[]\n";
        assert!(in_deck(&[("deck.adoc", deck)], "deck.adoc"));
        let pdf = "= Doc\nifdef::backend-pdf[]\n:revealjs_theme: white\nendif::[]\n";
        assert!(!in_deck(&[("doc.adoc", pdf)], "doc.adoc"));
    }

    #[test]
    fn test_revealjs_attribute_under_an_unknown_condition_does_not_make_a_deck() {
        let doc = "= Doc\nifdef::slides[]\n:revealjs_theme: white\nendif::[]\n";
        assert!(!in_deck(&[("doc.adoc", doc)], "doc.adoc"));
    }

    #[test]
    fn test_file_outside_the_workspace_model_is_no_deck() {
        let (tmp, ws) = workspace(&[("deck.adoc", "= Deck\n:revealjs_theme: white\n")]);
        assert!(!is_in_deck(&ws, &tmp.path().join("missing.adoc")));
    }
}
