//! The diagram types asciidoctor-diagram registers, each with the document
//! attributes that name its program and the programs it falls back to on the
//! `PATH`. Source: the asciidoctor-diagram research note.

/// What a diagram type needs on the machine that renders it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    /// A program found through one of the attributes, else on the `PATH`.
    Executable,
    /// A Java helper process. Java is found through `JAVA_HOME` or the
    /// `PATH`, never through an attribute.
    Java,
    /// Pure Ruby: nothing local is needed.
    Ruby,
}

/// One diagram type: the name of its block style and block macro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagramType {
    pub name: &'static str,
    /// The attributes that name the program, any of which the gem reads.
    /// For a Java type, the attribute of an optional native program.
    pub attributes: &'static [&'static str],
    /// What the gem tries on the `PATH` when no attribute names a working
    /// program: any of these will do. Where a type runs several programs,
    /// only its main one is listed. Empty for Ruby and Java types.
    pub programs: &'static [&'static str],
    pub runtime: Runtime,
    /// Those of `attributes` that name a program besides the main one: the
    /// type renders with the main program from the `PATH` without them.
    pub secondary_attributes: &'static [&'static str],
    /// Whether the type also has a block form (`[d2]`); `meme` is a block
    /// macro only.
    pub block: bool,
}

const fn tool(
    name: &'static str,
    attributes: &'static [&'static str],
    programs: &'static [&'static str],
) -> DiagramType {
    DiagramType {
        name,
        attributes,
        programs,
        runtime: Runtime::Executable,
        secondary_attributes: &[],
        block: true,
    }
}

const fn java(name: &'static str, attributes: &'static [&'static str]) -> DiagramType {
    DiagramType {
        name,
        attributes,
        programs: &[],
        runtime: Runtime::Java,
        secondary_attributes: &[],
        block: true,
    }
}

const fn ruby(name: &'static str) -> DiagramType {
    DiagramType {
        name,
        attributes: &[],
        programs: &[],
        runtime: Runtime::Ruby,
        secondary_attributes: &[],
        block: true,
    }
}

/// Every registered name, in the order completion offers them.
pub const DIAGRAM_TYPES: &[DiagramType] = &[
    tool("a2s", &["a2s"], &["a2s"]),
    tool("actdiag", &["actdiag"], &["actdiag", "actdiag3"]),
    ruby("bookland"),
    tool("blockdiag", &["blockdiag"], &["blockdiag", "blockdiag3"]),
    tool("bpmn", &["bpmn-js"], &["bpmn-js"]),
    tool("bytefield", &["bytefield-svg"], &["bytefield-svg"]),
    ruby("codabar"),
    ruby("code25"),
    ruby("code25iata"),
    ruby("code25interleaved"),
    ruby("code39"),
    ruby("code93"),
    ruby("code128"),
    ruby("code128a"),
    ruby("code128b"),
    ruby("code128c"),
    tool("d2", &["d2"], &["d2"]),
    tool("dbml", &["dbml-renderer"], &["dbml-renderer"]),
    tool("diagrams", &["diagrams-python"], &["python3", "python"]),
    java("ditaa", &[]),
    tool("dpic", &["dpic"], &["dpic"]),
    ruby("ean8"),
    ruby("ean13"),
    tool("erd", &["erd"], &["erd", "erd-go"]),
    tool("gnuplot", &["gnuplot"], &["gnuplot"]),
    tool("goat", &["goat"], &["goat"]),
    ruby("gs1_128"),
    tool("graphviz", &["graphvizdot", "dot"], &["dot"]),
    tool("graphviz_py", &["graphviz-py"], &["graphviz-py"]),
    tool("lilypond", &["lilypond"], &["lilypond"]),
    DiagramType {
        block: false,
        ..tool("meme", &["magick", "convert"], &["magick", "convert"])
    },
    tool("mermaid", &["mmdc"], &["mmdc"]),
    tool("msc", &["mscgen"], &["mscgen", "mscgen_js"]),
    tool("nomnoml", &["nomnoml"], &["nomnoml"]),
    tool("nwdiag", &["nwdiag"], &["nwdiag", "nwdiag3"]),
    tool("oxdraw", &["oxdraw"], &["oxdraw"]),
    tool(
        "packetdiag",
        &["packetdiag"],
        &["packetdiag", "packetdiag3"],
    ),
    tool("penrose", &["roger"], &["roger"]),
    tool("pikchr", &["pikchr"], &["pikchr"]),
    tool("pintora", &["pintora"], &["pintora"]),
    java("plantuml", &["plantuml-native"]),
    ruby("qrcode"),
    tool("rackdiag", &["rackdiag"], &["rackdiag", "rackdiag3"]),
    java("salt", &["plantuml-native"]),
    tool("seqdiag", &["seqdiag"], &["seqdiag", "seqdiag3"]),
    tool("shaape", &["shaape"], &["shaape"]),
    tool("smcat", &["smcat"], &["smcat"]),
    java("structurizr", &[]),
    tool("svgbob", &["svgbob"], &["svgbob", "svgbob_cli"]),
    tool("symbolator", &["symbolator"], &["symbolator"]),
    java("syntrax", &["syntrax"]),
    tool("tape", &["vhs"], &["vhs"]),
    DiagramType {
        secondary_attributes: &["pdf2svg"],
        ..tool("tikz", &["pdflatex", "pdf2svg"], &["pdflatex"])
    },
    tool("umlet", &["umlet"], &["umlet"]),
    ruby("upca"),
    // Vega reads no `vl2vg`: that converts Vega-Lite only.
    tool("vega", &["vg2svg", "vg2png"], &["vg2svg"]),
    DiagramType {
        secondary_attributes: &["vg2svg", "vg2png"],
        ..tool("vegalite", &["vl2vg", "vg2svg", "vg2png"], &["vl2vg"])
    },
    tool("wavedrom", &["wavedrom"], &["wavedrom-cli", "wavedrom"]),
];

/// The attribute that switches a block to an HTTP server (Kroki, `PlantUML`
/// server): the gem then runs no local tool.
pub const SERVER_URL: &str = "server-url";

/// The type registered under `name`, as written in a block style or before
/// the `::` of a block macro. Asciidoctor reads both case-sensitively.
#[must_use]
pub fn find(name: &str) -> Option<&'static DiagramType> {
    DIAGRAM_TYPES.iter().find(|ty| ty.name == name)
}

/// The type registered under `name` as a block style, so not a macro-only
/// type.
#[must_use]
pub fn find_block(name: &str) -> Option<&'static DiagramType> {
    find(name).filter(|ty| ty.block)
}

/// Whether `attribute` names the program of some diagram type. Attribute
/// names are case-insensitive.
#[must_use]
pub fn is_program_attribute(attribute: &str) -> bool {
    DIAGRAM_TYPES.iter().any(|ty| {
        ty.attributes
            .iter()
            .any(|name| name.eq_ignore_ascii_case(attribute))
    })
}

impl DiagramType {
    /// What the gem uses when `attribute` names no program that can run: the
    /// command of that attribute on the `PATH`. An attribute is named after
    /// its command, bar three aliases; a Java type falls back to Java.
    #[must_use]
    pub fn fallback_for(&self, attribute: &'static str) -> &'static str {
        match (self.runtime, attribute) {
            (Runtime::Java, _) => "java",
            (_, "graphvizdot") => "dot",
            (_, "diagrams-python") => "python3",
            (_, "wavedrom") => "wavedrom-cli",
            (_, other) => other,
        }
    }

    /// The attributes that name the main program.
    pub fn main_attributes(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.attributes
            .iter()
            .copied()
            .filter(|attribute| !self.secondary_attributes.contains(attribute))
    }

    /// A short line for hover and completion: what the type renders with.
    #[must_use]
    pub fn describe(&self) -> String {
        match self.runtime {
            Runtime::Ruby => format!("{} diagram, rendered in Ruby", self.name),
            Runtime::Java => match self.attributes.first() {
                Some(attribute) => format!(
                    "{} diagram, rendered with Java (or the program of `:{attribute}:`)",
                    self.name
                ),
                None => format!("{} diagram, rendered with Java", self.name),
            },
            Runtime::Executable => {
                let attributes: Vec<String> = self
                    .attributes
                    .iter()
                    .map(|attribute| format!("`:{attribute}:`"))
                    .collect();
                let programs: Vec<String> = self
                    .programs
                    .iter()
                    .map(|program| format!("`{program}`"))
                    .collect();
                format!(
                    "{} diagram, rendered with {} (program set by {})",
                    self.name,
                    programs.join(" or "),
                    attributes.join(" or ")
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_names_are_unique() {
        let mut names: Vec<&str> = DIAGRAM_TYPES.iter().map(|ty| ty.name).collect();
        names.sort_unstable();
        let total = names.len();
        names.dedup();
        assert_eq!(names.len(), total);
    }

    #[test]
    fn test_d2_attribute_is_its_own_name() {
        let d2 = find("d2").unwrap();
        assert_eq!(d2.attributes, ["d2"]);
        assert_eq!(d2.programs, ["d2"]);
        assert_eq!(d2.runtime, Runtime::Executable);
    }

    #[test]
    fn test_attribute_names_that_differ_from_the_type() {
        let attributes = |name: &str| find(name).unwrap().attributes;
        assert_eq!(attributes("graphviz"), ["graphvizdot", "dot"]);
        assert_eq!(attributes("mermaid"), ["mmdc"]);
        assert_eq!(attributes("msc"), ["mscgen"]);
        assert_eq!(attributes("penrose"), ["roger"]);
        assert_eq!(attributes("vega"), ["vg2svg", "vg2png"]);
        assert_eq!(attributes("vegalite"), ["vl2vg", "vg2svg", "vg2png"]);
        assert_eq!(attributes("tikz"), ["pdflatex", "pdf2svg"]);
        assert_eq!(attributes("diagrams"), ["diagrams-python"]);
    }

    #[test]
    fn test_vhs_registers_as_tape_and_reads_the_vhs_attribute() {
        assert!(find("vhs").is_none());
        assert_eq!(find("tape").unwrap().attributes, ["vhs"]);
    }

    #[test]
    fn test_java_types() {
        for name in ["plantuml", "salt", "ditaa", "structurizr", "syntrax"] {
            assert_eq!(find(name).unwrap().runtime, Runtime::Java, "{name}");
        }
    }

    #[test]
    fn test_barcodes_need_nothing_local() {
        assert_eq!(find("qrcode").unwrap().runtime, Runtime::Ruby);
        assert!(find("qrcode").unwrap().programs.is_empty());
    }

    #[test]
    fn test_meme_has_no_block_form() {
        assert!(find("meme").is_some());
        assert!(find_block("meme").is_none());
        assert!(find_block("d2").is_some());
    }

    #[test]
    fn test_lookup_is_case_sensitive_and_rejects_other_styles() {
        assert!(find("D2").is_none());
        assert!(find("source").is_none());
    }
    #[test]
    fn test_every_name_of_the_research_note_is_registered() {
        let names = "a2s bookland codabar code25 code25iata code25interleaved code39 code93 \
            code128 code128a code128b code128c ean8 ean13 gs1_128 qrcode upca blockdiag seqdiag \
            actdiag nwdiag rackdiag packetdiag bpmn bytefield d2 dbml diagrams ditaa dpic erd \
            goat gnuplot graphviz graphviz_py lilypond meme mermaid msc nomnoml oxdraw penrose \
            pikchr pintora plantuml salt shaape smcat structurizr svgbob symbolator syntrax tikz \
            umlet vega vegalite tape wavedrom";
        let missing: Vec<&str> = names
            .split_whitespace()
            .filter(|n| find(n).is_none())
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn test_graphviz_py_reads_the_graphviz_py_attribute() {
        assert_eq!(find("graphviz_py").unwrap().attributes, ["graphviz-py"]);
    }

    #[test]
    fn test_secondary_attributes_are_no_main_program() {
        let main = |name: &str| -> Vec<&str> { find(name).unwrap().main_attributes().collect() };
        assert_eq!(main("tikz"), ["pdflatex"]);
        assert_eq!(main("vega"), ["vg2svg", "vg2png"]);
        assert_eq!(main("vegalite"), ["vl2vg"]);
        assert_eq!(main("graphviz"), ["graphvizdot", "dot"]);
        assert_eq!(main("d2"), ["d2"]);
    }
    /// What the research note says of each registered name: attributes,
    /// programs tried on the `PATH` (main ones only), the attributes that
    /// name a secondary program, runtime, block form.
    type Expected = (
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
        &'static [&'static str],
        Runtime,
        bool,
    );

    const NOTE: &[Expected] = &[
        ("a2s", &["a2s"], &["a2s"], &[], Runtime::Executable, true),
        (
            "actdiag",
            &["actdiag"],
            &["actdiag", "actdiag3"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "blockdiag",
            &["blockdiag"],
            &["blockdiag", "blockdiag3"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "nwdiag",
            &["nwdiag"],
            &["nwdiag", "nwdiag3"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "packetdiag",
            &["packetdiag"],
            &["packetdiag", "packetdiag3"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "rackdiag",
            &["rackdiag"],
            &["rackdiag", "rackdiag3"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "seqdiag",
            &["seqdiag"],
            &["seqdiag", "seqdiag3"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "bpmn",
            &["bpmn-js"],
            &["bpmn-js"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "bytefield",
            &["bytefield-svg"],
            &["bytefield-svg"],
            &[],
            Runtime::Executable,
            true,
        ),
        ("d2", &["d2"], &["d2"], &[], Runtime::Executable, true),
        (
            "dbml",
            &["dbml-renderer"],
            &["dbml-renderer"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "diagrams",
            &["diagrams-python"],
            &["python3", "python"],
            &[],
            Runtime::Executable,
            true,
        ),
        ("ditaa", &[], &[], &[], Runtime::Java, true),
        ("dpic", &["dpic"], &["dpic"], &[], Runtime::Executable, true),
        (
            "erd",
            &["erd"],
            &["erd", "erd-go"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "gnuplot",
            &["gnuplot"],
            &["gnuplot"],
            &[],
            Runtime::Executable,
            true,
        ),
        ("goat", &["goat"], &["goat"], &[], Runtime::Executable, true),
        (
            "graphviz",
            &["graphvizdot", "dot"],
            &["dot"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "graphviz_py",
            &["graphviz-py"],
            &["graphviz-py"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "lilypond",
            &["lilypond"],
            &["lilypond"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "meme",
            &["magick", "convert"],
            &["magick", "convert"],
            &[],
            Runtime::Executable,
            false,
        ),
        (
            "mermaid",
            &["mmdc"],
            &["mmdc"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "msc",
            &["mscgen"],
            &["mscgen", "mscgen_js"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "nomnoml",
            &["nomnoml"],
            &["nomnoml"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "oxdraw",
            &["oxdraw"],
            &["oxdraw"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "penrose",
            &["roger"],
            &["roger"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "pikchr",
            &["pikchr"],
            &["pikchr"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "pintora",
            &["pintora"],
            &["pintora"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "plantuml",
            &["plantuml-native"],
            &[],
            &[],
            Runtime::Java,
            true,
        ),
        ("salt", &["plantuml-native"], &[], &[], Runtime::Java, true),
        (
            "shaape",
            &["shaape"],
            &["shaape"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "smcat",
            &["smcat"],
            &["smcat"],
            &[],
            Runtime::Executable,
            true,
        ),
        ("structurizr", &[], &[], &[], Runtime::Java, true),
        (
            "svgbob",
            &["svgbob"],
            &["svgbob", "svgbob_cli"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "symbolator",
            &["symbolator"],
            &["symbolator"],
            &[],
            Runtime::Executable,
            true,
        ),
        ("syntrax", &["syntrax"], &[], &[], Runtime::Java, true),
        ("tape", &["vhs"], &["vhs"], &[], Runtime::Executable, true),
        (
            "tikz",
            &["pdflatex", "pdf2svg"],
            &["pdflatex"],
            &["pdf2svg"],
            Runtime::Executable,
            true,
        ),
        (
            "umlet",
            &["umlet"],
            &["umlet"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "vega",
            &["vg2svg", "vg2png"],
            &["vg2svg"],
            &[],
            Runtime::Executable,
            true,
        ),
        (
            "vegalite",
            &["vl2vg", "vg2svg", "vg2png"],
            &["vl2vg"],
            &["vg2svg", "vg2png"],
            Runtime::Executable,
            true,
        ),
        (
            "wavedrom",
            &["wavedrom"],
            &["wavedrom-cli", "wavedrom"],
            &[],
            Runtime::Executable,
            true,
        ),
    ];

    /// The 16 barcode names: Ruby, nothing local.
    const BARCODES: &[&str] = &[
        "bookland",
        "codabar",
        "code25",
        "code25iata",
        "code25interleaved",
        "code39",
        "code93",
        "code128",
        "code128a",
        "code128b",
        "code128c",
        "ean8",
        "ean13",
        "gs1_128",
        "qrcode",
        "upca",
    ];

    #[test]
    fn test_the_table_is_the_research_note_in_both_directions() {
        let mut expected: Vec<Expected> = NOTE.to_vec();
        expected.extend(
            BARCODES
                .iter()
                .map(|name| (*name, &[][..], &[][..], &[][..], Runtime::Ruby, true)),
        );
        let mut found: Vec<Expected> = DIAGRAM_TYPES
            .iter()
            .map(|ty| {
                (
                    ty.name,
                    ty.attributes,
                    ty.programs,
                    ty.secondary_attributes,
                    ty.runtime,
                    ty.block,
                )
            })
            .collect();
        expected.sort_by_key(|entry| entry.0);
        found.sort_by_key(|entry| entry.0);
        let missing: Vec<&str> = expected
            .iter()
            .filter(|entry| !found.contains(entry))
            .map(|entry| entry.0)
            .collect();
        let extra: Vec<&str> = found
            .iter()
            .filter(|entry| !expected.contains(entry))
            .map(|entry| entry.0)
            .collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "not as in the note: {missing:?}; not in the note: {extra:?}"
        );
    }

    #[test]
    fn test_describe_names_the_programs_and_attributes() {
        assert_eq!(
            find("msc").unwrap().describe(),
            "msc diagram, rendered with `mscgen` or `mscgen_js` (program set by `:mscgen:`)"
        );
        assert_eq!(
            find("salt").unwrap().describe(),
            "salt diagram, rendered with Java (or the program of `:plantuml-native:`)"
        );
        assert_eq!(
            find("ditaa").unwrap().describe(),
            "ditaa diagram, rendered with Java"
        );
        assert_eq!(
            find("qrcode").unwrap().describe(),
            "qrcode diagram, rendered in Ruby"
        );
    }
}
