//! Where a diagram that failed to render in the preview stands in the
//! source: the diagnostic that shows it on the block.

use std::path::{Path, PathBuf};

use asciidoc_core::diagram_tools::file_named_in_log;
use asciidoc_core::workspace::Workspace;

use crate::preview_converter::RenderError;

/// A render error placed in a file of the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RenderDiagnostic {
    pub file: PathBuf,
    /// 1-based.
    pub line: usize,
    pub message: String,
}

/// Place each of `errors`, from a run that converted `document`.
///
/// The log names a file relative to the folder of `document` and the line
/// where the diagram opens: the delimiter line of a block, the line of a
/// macro. An error lands on the attribute line or the macro line of the
/// diagram there. One that names no such place (no file, line 0, as the log
/// has it where the reader has no position), a file the document does not
/// read or a line that opens no diagram lands on the first line of
/// `document`: the preview shows it, so the writer sees it.
pub(crate) fn place(
    document: &Path,
    errors: &[RenderError],
    workspace: Option<&Workspace>,
) -> Vec<RenderDiagnostic> {
    errors
        .iter()
        .map(|error| {
            let (file, line) =
                locate(document, error, workspace).unwrap_or_else(|| (document.to_path_buf(), 1));
            RenderDiagnostic {
                file,
                line,
                message: error.message.clone(),
            }
        })
        .collect()
}

/// The file and line of the diagram `error` names, when the document reads
/// that file and a diagram opens on that line.
fn locate(
    document: &Path,
    error: &RenderError,
    workspace: Option<&Workspace>,
) -> Option<(PathBuf, usize)> {
    let named = error.file.as_deref()?;
    let line = error.line.filter(|line| *line > 0)?;
    let workspace = workspace?;
    let file = file_named_in_log(workspace, document, named)?;
    let diagram = workspace
        .documents()
        .get(&file)?
        .diagrams
        .iter()
        .find(|diagram| diagram.opener == line)?;
    Some((file, diagram.line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview_converter::{
        AsciidoctorConverter, Convert as _, ConvertRequest, DeckInstruction,
    };
    use crate::test_support::scanned;

    fn error(file: Option<&str>, line: Option<usize>) -> RenderError {
        RenderError {
            file: file.map(str::to_owned),
            line,
            message: "Failed to generate image: boom".to_owned(),
        }
    }

    /// A deck that includes `sections/login.adoc`, which opens a diagram
    /// block on line 1 (delimiter on 2) and a macro on line 6.
    fn deck() -> (tempfile::TempDir, Workspace, Vec<PathBuf>) {
        scanned(&[
            (
                "deck.adoc",
                "= Deck\n\n[d2,a]\n----\nx\n----\n\ninclude::sections/login.adoc[]\n\nd2::x.d2[]\n",
            ),
            (
                "sections/login.adoc",
                "[d2,login]\n----\ny\n----\n\nd2::y.d2[]\n",
            ),
            ("other.adoc", "[d2]\n----\nz\n----\n"),
        ])
    }

    fn placed(errors: &[RenderError]) -> Vec<(PathBuf, usize)> {
        let (_tmp, ws, paths) = deck();
        let strip = |file: PathBuf| {
            file.strip_prefix(paths[0].parent().unwrap())
                .map(Path::to_path_buf)
                .unwrap()
        };
        place(&paths[0], errors, Some(&ws))
            .into_iter()
            .map(|d| (strip(d.file), d.line))
            .collect()
    }

    #[test]
    fn test_an_error_lands_on_the_attribute_line_of_its_block() {
        assert_eq!(
            placed(&[error(Some("deck.adoc"), Some(4))]),
            [(PathBuf::from("deck.adoc"), 3)]
        );
    }

    #[test]
    fn test_an_error_lands_on_the_line_of_its_macro() {
        assert_eq!(
            placed(&[error(Some("deck.adoc"), Some(10))]),
            [(PathBuf::from("deck.adoc"), 10)]
        );
    }

    #[test]
    fn test_an_error_in_an_included_file_lands_in_that_file() {
        assert_eq!(
            placed(&[
                error(Some("sections/login.adoc"), Some(2)),
                error(Some("sections/login.adoc"), Some(6)),
            ]),
            [
                (PathBuf::from("sections/login.adoc"), 1),
                (PathBuf::from("sections/login.adoc"), 6),
            ]
        );
    }

    #[test]
    fn test_an_error_that_cannot_be_placed_lands_on_the_first_line_of_the_document() {
        let first_line = [(PathBuf::from("deck.adoc"), 1)];
        // No place, line 0, a line that opens no diagram, a file the
        // document does not read, a file that is no document.
        for unplaced in [
            error(None, None),
            error(Some("diagrams/login.d2"), Some(0)),
            error(Some("deck.adoc"), Some(5)),
            error(Some("other.adoc"), Some(2)),
            error(Some("diagrams/login.d2"), Some(1)),
        ] {
            assert_eq!(placed(&[unplaced.clone()]), first_line, "{unplaced:?}");
        }
    }

    #[test]
    fn test_stdin_names_the_document() {
        assert_eq!(
            placed(&[error(Some("<stdin>"), Some(4))]),
            [(PathBuf::from("deck.adoc"), 3)]
        );
    }

    #[test]
    fn test_the_message_is_kept() {
        let (_tmp, ws, paths) = deck();
        let placed = place(&paths[0], &[error(None, None)], Some(&ws));
        assert_eq!(placed[0].message, "Failed to generate image: boom");
    }

    #[test]
    fn test_without_a_workspace_everything_lands_on_the_document() {
        let document = PathBuf::from("/x/deck.adoc");
        let placed = place(&document, &[error(Some("deck.adoc"), Some(4))], None);
        assert_eq!((placed[0].file.clone(), placed[0].line), (document, 1));
    }

    /// Render `name` of the fixture `diagram_blocks` with the gem and place
    /// what the run logged.
    async fn render_and_place(name: &str) -> (PathBuf, Vec<RenderDiagnostic>) {
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = Workspace::new(&root);
        ws.scan_workspace();
        let mut converter = AsciidoctorConverter::new().unwrap().with_root(root.clone());
        assert!(converter.enable_gems(true).await.unwrap().diagrams);
        let file = root.join(name);
        converter
            .convert(&ConvertRequest {
                text: std::fs::read_to_string(&file).unwrap(),
                file: file.clone(),
                attributes: Vec::new(),
                overlay: Vec::new(),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        let errors = converter.take_render_errors(&file);
        let placed = place(&file, &errors, Some(&ws));
        let relative = placed
            .into_iter()
            .map(|d| RenderDiagnostic {
                file: d.file.strip_prefix(&root).unwrap().to_path_buf(),
                ..d
            })
            .collect();
        (root, relative)
    }

    fn diagrams_available() -> bool {
        crate::test_support::gem_available("asciidoctor-diagram")
    }

    #[tokio::test]
    async fn test_a_failing_block_in_the_document_is_placed_on_it() {
        if !diagrams_available() {
            return;
        }
        let (_, placed) = render_and_place("failing.adoc").await;
        assert_eq!(placed.len(), 1, "{placed:?}");
        assert_eq!(placed[0].file, PathBuf::from("failing.adoc"));
        assert_eq!(placed[0].line, 4);
        assert!(placed[0].message.contains("fake-d2 refuses this source"));
    }

    #[tokio::test]
    async fn test_a_failing_block_in_an_included_file_is_placed_in_that_file() {
        if !diagrams_available() {
            return;
        }
        let (_, placed) = render_and_place("failing_included.adoc").await;
        assert_eq!(placed.len(), 1, "{placed:?}");
        assert_eq!(placed[0].file, PathBuf::from("sections/failing.adoc"));
        assert_eq!(placed[0].line, 1);
    }

    #[tokio::test]
    async fn test_a_failing_macro_is_placed_on_its_line() {
        if !diagrams_available() {
            return;
        }
        let (_, placed) = render_and_place("failing_macro.adoc").await;
        assert_eq!(placed.len(), 1, "{placed:?}");
        assert_eq!(placed[0].file, PathBuf::from("failing_macro.adoc"));
        assert_eq!(placed[0].line, 4);
    }

    /// A block whose source is an `include::` of the diagram file is logged
    /// at the block, not at the diagram file (the source-line extension sets
    /// the location), so it is placed like any other block.
    #[tokio::test]
    async fn test_a_block_that_includes_its_source_is_placed_on_the_block() {
        if !diagrams_available() {
            return;
        }
        let (_, placed) = render_and_place("failing_file.adoc").await;
        assert_eq!(placed.len(), 1, "{placed:?}");
        assert_eq!(placed[0].file, PathBuf::from("sections/failing_file.adoc"));
        assert_eq!(placed[0].line, 1);
    }
}
