//! The programs a document names for its diagrams, through attribute entries
//! such as `:d2: {docdir}/d2wrap`.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::anchor_scope::CatalogCache;
use crate::attributes::AttributeSource;
use crate::diagram_types::{self, DiagramType, Runtime, SERVER_URL};
use crate::paths::normalize_lexically;
use crate::reading::{read_in_order, ReadingVisitor};
use crate::types::{Diagnostic, DiagnosticKind, DiagramUse, DocumentModel};
use crate::workspace::{AttributeScope, Workspace};

/// Where the programs of diagrams are looked for: the `PATH`, and for Java
/// `JAVA_HOME`, as asciidoctor-diagram does.
#[derive(Debug, Clone, Default)]
pub struct ToolEnv {
    pub path: Option<OsString>,
    pub java_home: Option<PathBuf>,
    /// The `PATHEXT` of Windows: the extensions a program may carry.
    pub pathext: Option<String>,
}

/// The file names under which `program` may be found: itself, and where
/// `pathext` lists extensions (`.COM;.EXE`), with each of them.
fn names_to_try(program: &str, pathext: Option<&str>) -> Vec<String> {
    std::iter::once(program.to_string())
        .chain(
            pathext
                .into_iter()
                .flat_map(|extensions| extensions.split(';'))
                .filter(|extension| !extension.is_empty())
                .map(|extension| format!("{program}{extension}")),
        )
        .collect()
}

impl ToolEnv {
    /// The environment of this process.
    #[must_use]
    pub fn from_process() -> Self {
        Self {
            path: std::env::var_os("PATH"),
            java_home: std::env::var_os("JAVA_HOME").map(PathBuf::from),
            // Only Windows has extensions to try.
            pathext: cfg!(windows).then(|| {
                std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
            }),
        }
    }

    /// Whether `program` is found on the `PATH`; `java` also through
    /// `JAVA_HOME`.
    fn finds(&self, program: &str) -> bool {
        let names = names_to_try(program, self.pathext.as_deref());
        let in_dir = |dir: &Path| names.iter().any(|name| is_executable(&dir.join(name)));
        let in_java_home = program == "java"
            && self
                .java_home
                .as_ref()
                .is_some_and(|home| in_dir(&home.join("bin")));
        in_java_home
            || self.path.as_ref().is_some_and(|path| {
                std::env::split_paths(path)
                    .filter(|dir| !dir.as_os_str().is_empty())
                    .any(|dir| in_dir(&dir))
            })
    }
}

/// Whether `path` is a file the user can run: the executable bit on Unix,
/// existence elsewhere.
fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    metadata.is_file() && has_executable_bit(&metadata)
}

#[cfg(unix)]
fn has_executable_bit(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn has_executable_bit(_metadata: &std::fs::Metadata) -> bool {
    true
}

/// The file the program attribute entry `name` on `line` of `file` names, in
/// each top-level document that reads the line, each once. A document sets
/// `{docdir}` itself, so a shared section can name a different file in each.
///
/// Only an absolute value is a path: asciidoctor-diagram expands a relative
/// one against the working directory of the process, which is not known here.
#[must_use]
pub fn program_paths_at(
    workspace: &Workspace,
    file: &Path,
    line: usize,
    name: &str,
) -> Vec<PathBuf> {
    let file = workspace.indexed_path(file);
    let mut paths: Vec<PathBuf> = Vec::new();
    for scope in workspace.scopes_at(&file, line) {
        let entry = scope.definitions(name).find(|definition| {
            definition
                .source
                .as_ref()
                .is_some_and(|source| source.file == file && source.line == line)
        });
        let Some(value) = entry.and_then(|definition| definition.value.as_deref()) else {
            continue;
        };
        let path = PathBuf::from(value.trim());
        if path.is_absolute() && !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// The diagram blocks and macros of a top-level document in reading order.
struct UseWalk<'a> {
    found: Vec<(PathBuf, &'a DiagramUse)>,
}

impl<'a> ReadingVisitor<'a> for UseWalk<'a> {
    type Item = &'a DiagramUse;

    fn items(&self, _file: &Path, doc: &'a DocumentModel) -> Vec<(usize, Self::Item)> {
        doc.diagrams
            .iter()
            .map(|diagram| (diagram.line, diagram))
            .collect()
    }

    fn item(&mut self, _stack: &[PathBuf], file: &Path, item: Self::Item) {
        self.found.push((file.to_path_buf(), item));
    }
}

/// A diagram type is rendered by an HTTP server, not a local program, when
/// `server-url` resolves for it: the type's own, or the common one.
fn uses_server(scope: &AttributeScope<'_>, ty: &DiagramType) -> bool {
    [
        SERVER_URL.to_string(),
        format!("{}-{SERVER_URL}", ty.name),
        format!("diagram-{SERVER_URL}"),
    ]
    .iter()
    .any(|attribute| scope.value(attribute).is_some())
}

/// What is wrong with the program an entry names, `None` when it runs.
/// A relative value is not judged: asciidoctor-diagram expands it against the
/// working directory of its process.
fn check_program(value: &str) -> Option<(PathBuf, bool)> {
    let path = Path::new(value.trim());
    if !path.is_absolute() {
        return None;
    }
    let path = normalize_lexically(path);
    if !path.exists() {
        return Some((path, false));
    }
    (!is_executable(&path)).then_some((path, true))
}

/// The file of the workspace that the log of a run converting `document`
/// names: `named` is relative to the folder of `document`, as the log writes
/// it, or `<stdin>` for the document itself. `None` when the document does
/// not read that file.
#[must_use]
pub fn file_named_in_log(workspace: &Workspace, document: &Path, named: &str) -> Option<PathBuf> {
    let file = if named == "<stdin>" {
        document.to_path_buf()
    } else {
        let file = normalize_lexically(&document.parent()?.join(named));
        file.canonicalize().unwrap_or(file)
    };
    let file = workspace.indexed_path(&file);
    workspace
        .documents_read_by(document)
        .contains(&file)
        .then_some(file)
}

/// What renders a diagram of one type in one top-level document, at a place
/// of the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgramInUse {
    /// An HTTP server, through `server-url`.
    Server { url: String },
    /// The program an attribute entry names (as the value reads there); a
    /// relative value is as written.
    Attribute {
        attribute: String,
        value: String,
        source: Option<AttributeSource>,
    },
    /// An attribute names a program that cannot run: the gem uses `instead`
    /// without a word.
    Unusable {
        attribute: String,
        path: PathBuf,
        source: Option<AttributeSource>,
        instead: Box<ProgramInUse>,
    },
    /// The first of `programs` found on the `PATH`.
    Path { programs: &'static [&'static str] },
    /// Java, found through `JAVA_HOME` or the `PATH`.
    Java,
    /// Pure Ruby.
    Ruby,
}

/// What renders a diagram of type `ty` where `scope` stands: a server when
/// `server-url` is set, else the program an attribute names, else the
/// default of the type. Attributes are those in effect at the position of
/// the scope.
#[must_use]
pub fn program_in_use(scope: &AttributeScope<'_>, ty: &DiagramType) -> ProgramInUse {
    let server = [
        SERVER_URL.to_string(),
        format!("{}-{SERVER_URL}", ty.name),
        format!("diagram-{SERVER_URL}"),
    ]
    .iter()
    .find_map(|attribute| scope.value(attribute));
    if let Some(url) = server {
        return ProgramInUse::Server { url };
    }
    // The gem takes the first attribute that names a program that can run.
    let set = set_programs(scope, ty.main_attributes());
    let Some(first) = set.first() else {
        return ProgramInUse::default_of(ty);
    };
    let used = set
        .iter()
        .find(|program| program.problem.is_none())
        .map(|program| ProgramInUse::Attribute {
            attribute: program.attribute.to_string(),
            value: program.value.clone(),
            source: program.source.clone(),
        });
    match &first.problem {
        None => used.unwrap_or_else(|| ProgramInUse::default_of(ty)),
        Some((path, _)) => ProgramInUse::Unusable {
            attribute: first.attribute.to_string(),
            path: path.clone(),
            source: first.source.clone(),
            instead: Box::new(used.unwrap_or_else(|| ProgramInUse::default_of(ty))),
        },
    }
}

/// A program attribute that is set where a diagram stands.
struct SetProgram {
    attribute: &'static str,
    value: String,
    source: Option<AttributeSource>,
    /// What is wrong with it, see [`check_program`].
    problem: Option<(PathBuf, bool)>,
}

/// The attributes among `attributes` that are set at `scope`, in order.
fn set_programs(
    scope: &AttributeScope<'_>,
    attributes: impl Iterator<Item = &'static str>,
) -> Vec<SetProgram> {
    attributes
        .filter_map(|attribute| {
            let value = scope.value(attribute)?;
            Some(SetProgram {
                attribute,
                source: scope
                    .definition(attribute)
                    .and_then(|definition| definition.source),
                problem: check_program(&value),
                value,
            })
        })
        .collect()
}

impl ProgramInUse {
    /// What renders `ty` when nothing sets another program.
    #[must_use]
    pub fn default_of(ty: &DiagramType) -> Self {
        match ty.runtime {
            Runtime::Executable => Self::Path {
                programs: ty.programs,
            },
            Runtime::Java => Self::Java,
            Runtime::Ruby => Self::Ruby,
        }
    }
}

/// The tool diagnostics of every top-level document, for the diagram types it
/// uses: a program an attribute names that cannot run (the gem would use the
/// one on the `PATH` without a word), and a program missing on the `PATH` for
/// a type whose attribute is unset.
#[must_use]
pub fn collect(
    workspace: &Workspace,
    catalogs: &CatalogCache<'_>,
    tools: &ToolEnv,
) -> Vec<Diagnostic> {
    if workspace
        .documents()
        .values()
        .all(|document| document.diagrams.is_empty())
    {
        return Vec::new();
    }
    // The entry diagnostics, merged over the documents that read the entry.
    let mut entry_diagnostics: Vec<(Diagnostic, Vec<PathBuf>)> = Vec::new();
    let mut tool_diagnostics: Vec<Diagnostic> = Vec::new();
    for catalog in catalogs.all() {
        let root = catalog.document();
        let mut walk = UseWalk { found: Vec::new() };
        read_in_order(workspace, root, &mut walk);
        let mut warned: HashSet<&str> = HashSet::new();
        for (file, diagram) in &walk.found {
            let Some(ty) = diagram_types::find(&diagram.name) else {
                continue;
            };
            // The attributes as they stand at this block: that is what the
            // gem reads when it renders it.
            // Diagrams between the same two entries share one walk.
            let scopes = catalogs.reading_scopes(file, diagram.line, false);
            let Some(scope) = scopes.iter().find(|scope| scope.document() == root) else {
                continue;
            };
            if uses_server(scope, ty) {
                continue;
            }
            // A main attribute that cannot run gives way to a working one.
            let working = set_programs(scope, ty.main_attributes())
                .into_iter()
                .find(|program| program.problem.is_none())
                .map(|program| program.value);
            for program in set_programs(scope, ty.attributes.iter().copied()) {
                let (Some(source), Some((path, exists))) = (program.source, program.problem) else {
                    continue;
                };
                let fallback = match &working {
                    Some(value) if !ty.secondary_attributes.contains(&program.attribute) => {
                        value.trim().to_string()
                    }
                    _ => ty.fallback_for(program.attribute).to_string(),
                };
                let diagnostic = Diagnostic {
                    file: source.file,
                    line: source.line,
                    span: None,
                    kind: program_problem(program.attribute, path, exists, fallback),
                };
                match entry_diagnostics.iter_mut().find(|(d, _)| *d == diagnostic) {
                    Some((_, readers)) => readers.push(root.to_path_buf()),
                    None => entry_diagnostics.push((diagnostic, vec![root.to_path_buf()])),
                }
            }
            if warned.contains(ty.name)
                || ty
                    .main_attributes()
                    .any(|attribute| scope.value(attribute).is_some())
            {
                continue;
            }
            let missing = match ty.runtime {
                Runtime::Ruby => None,
                Runtime::Java => (!tools.finds("java")).then_some("java"),
                Runtime::Executable => (!ty.programs.iter().any(|program| tools.finds(program)))
                    .then(|| ty.programs.first().copied())
                    .flatten(),
            };
            if let Some(program) = missing {
                warned.insert(ty.name);
                let diagnostic = Diagnostic {
                    file: file.clone(),
                    line: diagram.line,
                    span: None,
                    kind: DiagnosticKind::DiagramToolNotOnPath {
                        diagram: ty.name.to_string(),
                        program: program.to_string(),
                    },
                };
                if !tool_diagnostics.contains(&diagnostic) {
                    tool_diagnostics.push(diagnostic);
                }
            }
        }
    }
    let mut diagnostics: Vec<Diagnostic> = entry_diagnostics
        .into_iter()
        .map(|(mut diagnostic, mut readers)| {
            readers.sort();
            readers.dedup();
            let several = catalogs.scopes_at(&diagnostic.file).len() > 1;
            if let DiagnosticKind::DiagramProgramMissing { documents, .. }
            | DiagnosticKind::DiagramProgramNotExecutable { documents, .. } =
                &mut diagnostic.kind
            {
                if several {
                    *documents = readers;
                }
            }
            diagnostic
        })
        .collect();
    diagnostics.extend(tool_diagnostics);
    diagnostics
}

/// The kind of an entry that names a program that cannot run.
fn program_problem(
    attribute: &str,
    path: PathBuf,
    exists: bool,
    fallback: String,
) -> DiagnosticKind {
    let attribute = attribute.to_string();
    if exists {
        DiagnosticKind::DiagramProgramNotExecutable {
            attribute,
            path,
            fallback,
            documents: Vec::new(),
        }
    } else {
        DiagnosticKind::DiagramProgramMissing {
            attribute,
            path,
            fallback,
            documents: Vec::new(),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::diagnostics::collect_diagnostics_with;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// A file of a test workspace: its path, content and whether it is
    /// executable.
    type File<'a> = (&'a str, &'a str, bool);

    /// A scanned workspace of `files`, and its canonical root.
    fn workspace(files: &[File<'_>]) -> (tempfile::TempDir, PathBuf, Workspace) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for (path, content, executable) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
            let mode = if *executable { 0o755 } else { 0o644 };
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        }
        let mut ws = Workspace::new(&root);
        ws.scan_workspace();
        (tmp, root, ws)
    }

    /// A `PATH` made of `dirs`, the `JAVA_HOME` unset.
    fn path_of(dirs: &[&Path]) -> ToolEnv {
        ToolEnv {
            path: Some(std::env::join_paths(dirs).unwrap()),
            ..ToolEnv::default()
        }
    }

    fn diagnostics(ws: &Workspace, root: &Path, tools: &ToolEnv) -> Vec<Diagnostic> {
        let mut all: Vec<Diagnostic> = collect_diagnostics_with(root, ws, tools)
            .into_values()
            .flatten()
            .filter(|diagnostic| {
                matches!(
                    diagnostic.kind,
                    DiagnosticKind::DiagramProgramMissing { .. }
                        | DiagnosticKind::DiagramProgramNotExecutable { .. }
                        | DiagnosticKind::DiagramToolNotOnPath { .. }
                )
            })
            .collect();
        all.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
        all
    }

    const D2_BLOCK: &str = "[d2]\n----\na -> b\n----\n";

    fn deck(attribute_line: &str) -> String {
        format!("= Deck\n{attribute_line}\n\n{D2_BLOCK}")
    }

    #[test]
    fn test_an_executable_wrapper_is_fine() {
        let (_tmp, root, ws) = workspace(&[
            ("deck.adoc", &deck(":d2: {docdir}/d2wrap"), false),
            ("d2wrap", "#!/bin/sh\n", true),
        ]);
        assert!(diagnostics(&ws, &root, &path_of(&[])).is_empty());
    }

    #[test]
    fn test_a_missing_wrapper_is_an_error_on_the_entry_line() {
        let (_tmp, root, ws) = workspace(&[("deck.adoc", &deck(":d2: {docdir}/d2wrap"), false)]);
        let found = diagnostics(&ws, &root, &path_of(&[]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].file, root.join("deck.adoc"));
        assert_eq!(found[0].line, 2);
        assert_eq!(
            found[0].kind,
            DiagnosticKind::DiagramProgramMissing {
                attribute: "d2".into(),
                path: root.join("d2wrap"),
                fallback: "d2".into(),
                documents: vec![],
            }
        );
        let message = found[0].kind.to_string();
        assert!(
            message.contains(&root.join("d2wrap").display().to_string()),
            "{message}"
        );
        assert!(message.contains("PATH"), "{message}");
    }

    #[test]
    fn test_a_wrapper_without_the_executable_bit_is_an_error() {
        let (_tmp, root, ws) = workspace(&[
            ("deck.adoc", &deck(":d2: {docdir}/d2wrap"), false),
            ("d2wrap", "#!/bin/sh\n", false),
        ]);
        let found = diagnostics(&ws, &root, &path_of(&[]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            matches!(
                &found[0].kind,
                DiagnosticKind::DiagramProgramNotExecutable { attribute, path, .. }
                    if attribute == "d2" && *path == root.join("d2wrap")
            ),
            "{found:?}"
        );
        assert_eq!(found[0].line, 2);
    }

    #[test]
    fn test_a_wrapper_is_judged_only_for_a_type_the_document_uses() {
        let (_tmp, root, ws) = workspace(&[(
            "deck.adoc",
            "= Deck\n:d2: {docdir}/d2wrap\n\n[mermaid]\n----\ngraph TD\n----\n",
            false,
        )]);
        let found = diagnostics(&ws, &root, &path_of(&[]));
        assert!(
            found
                .iter()
                .all(|d| !matches!(d.kind, DiagnosticKind::DiagramProgramMissing { .. })),
            "{found:?}"
        );
    }

    #[test]
    fn test_a_document_without_diagrams_gets_no_tool_diagnostic() {
        // Bad program entries in a document that has no diagram, beside a
        // document whose diagram needs no program.
        let (_tmp, root, ws) = workspace(&[
            (
                "plain.adoc",
                "= Plain\n:d2: {docdir}/absent\n:mmdc: {docdir}/absent\n\nText.\n",
                false,
            ),
            ("other.adoc", "= Other\n\n[qrcode]\n----\nx\n----\n", false),
        ]);
        assert!(diagnostics(&ws, &root, &path_of(&[])).is_empty());
    }

    #[test]
    fn test_an_unset_attribute_warns_on_the_first_block_of_the_type() {
        let source = format!("= Deck\n\n{D2_BLOCK}\n{D2_BLOCK}");
        let (_tmp, root, ws) = workspace(&[("deck.adoc", &source, false)]);
        let empty = tempfile::tempdir().unwrap();
        let found = diagnostics(&ws, &root, &path_of(&[empty.path()]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].line, 3);
        assert_eq!(
            found[0].kind,
            DiagnosticKind::DiagramToolNotOnPath {
                diagram: "d2".into(),
                program: "d2".into()
            }
        );
    }

    #[test]
    fn test_a_program_on_the_path_needs_no_warning() {
        let source = format!("= Deck\n\n{D2_BLOCK}");
        let (_tmp, root, ws) = workspace(&[
            ("deck.adoc", &source, false),
            ("bin/d2", "#!/bin/sh\n", true),
        ]);
        assert!(diagnostics(&ws, &root, &path_of(&[&root.join("bin")])).is_empty());
    }

    #[test]
    fn test_a_file_on_the_path_without_the_executable_bit_does_not_count() {
        let source = format!("= Deck\n\n{D2_BLOCK}");
        let (_tmp, root, ws) = workspace(&[
            ("deck.adoc", &source, false),
            ("bin/d2", "#!/bin/sh\n", false),
        ]);
        assert_eq!(
            diagnostics(&ws, &root, &path_of(&[&root.join("bin")])).len(),
            1
        );
    }

    #[test]
    fn test_a_diagram_macro_counts_as_use() {
        let (_tmp, root, ws) =
            workspace(&[("deck.adoc", "= Deck\n\nd2::diagrams/policy.d2[]\n", false)]);
        let found = diagnostics(&ws, &root, &path_of(&[]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].line, 3);
    }

    #[test]
    fn test_server_url_switches_the_checks_off() {
        let source =
            format!("= Deck\n:server-url: https://kroki.io\n:d2: {{docdir}}/absent\n\n{D2_BLOCK}");
        let (_tmp, root, ws) = workspace(&[("deck.adoc", &source, false)]);
        assert!(diagnostics(&ws, &root, &path_of(&[])).is_empty());
    }

    #[test]
    fn test_a_type_specific_server_url_switches_off_that_type_only() {
        let source = format!(
            "= Deck\n:mermaid-server-url: https://kroki.io\n\n{D2_BLOCK}\n[mermaid]\n----\ng\n----\n"
        );
        let (_tmp, root, ws) = workspace(&[("deck.adoc", &source, false)]);
        let found = diagnostics(&ws, &root, &path_of(&[]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(matches!(
            &found[0].kind,
            DiagnosticKind::DiagramToolNotOnPath { diagram, .. } if diagram == "d2"
        ));
    }

    #[test]
    fn test_java_types_are_checked_for_java() {
        let source = "= Deck\n\n[plantuml]\n----\n@startuml\n----\n";
        let (_tmp, root, ws) =
            workspace(&[("deck.adoc", source, false), ("jdk/bin/java", "", true)]);
        let found = diagnostics(&ws, &root, &path_of(&[]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].kind,
            DiagnosticKind::DiagramToolNotOnPath {
                diagram: "plantuml".into(),
                program: "java".into()
            }
        );
        assert!(found[0].kind.to_string().contains("java"));
        let with_path = path_of(&[&root.join("jdk/bin")]);
        assert!(diagnostics(&ws, &root, &with_path).is_empty());
        let with_home = ToolEnv {
            java_home: Some(root.join("jdk")),
            ..ToolEnv::default()
        };
        assert!(diagnostics(&ws, &root, &with_home).is_empty());
    }

    #[test]
    fn test_pure_ruby_types_need_nothing() {
        let source = "= Deck\n\n[qrcode]\n----\nhttps://example.org\n----\n";
        let (_tmp, root, ws) = workspace(&[("deck.adoc", source, false)]);
        assert!(diagnostics(&ws, &root, &path_of(&[])).is_empty());
    }

    #[test]
    fn test_a_shared_section_is_checked_for_each_top_level_document() {
        let section = format!(":d2: {{docdir}}/d2wrap\n\n{D2_BLOCK}");
        let (_tmp, root, ws) = workspace(&[
            ("a/book.adoc", "= A\n\ninclude::../shared.adoc[]\n", false),
            ("b/book.adoc", "= B\n\ninclude::../shared.adoc[]\n", false),
            ("shared.adoc", &section, false),
            ("a/d2wrap", "#!/bin/sh\n", true),
        ]);
        let found = diagnostics(&ws, &root, &path_of(&[]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].file, root.join("shared.adoc"));
        assert_eq!(found[0].line, 1);
        assert_eq!(
            found[0].kind,
            DiagnosticKind::DiagramProgramMissing {
                attribute: "d2".into(),
                path: root.join("b/d2wrap"),
                fallback: "d2".into(),
                documents: vec![root.join("b/book.adoc")],
            }
        );
    }

    #[test]
    fn test_a_relative_program_is_not_judged() {
        let (_tmp, root, ws) = workspace(&[("deck.adoc", &deck(":d2: bin/d2wrap"), false)]);
        assert!(diagnostics(&ws, &root, &path_of(&[])).is_empty());
    }

    #[test]
    fn test_program_names_carry_the_extensions_of_pathext() {
        assert_eq!(names_to_try("d2", None), ["d2"]);
        assert_eq!(
            names_to_try("d2", Some(".COM;.EXE;;.CMD")),
            ["d2", "d2.COM", "d2.EXE", "d2.CMD"]
        );
    }

    #[test]
    fn test_a_program_is_found_through_pathext() {
        let source = format!("= Deck\n\n{D2_BLOCK}");
        let (_tmp, root, ws) = workspace(&[
            ("deck.adoc", &source, false),
            ("bin/d2.EXE", "", true),
            ("jdk/bin/java.EXE", "", true),
        ]);
        let tools = ToolEnv {
            pathext: Some(".EXE".into()),
            ..path_of(&[&root.join("bin")])
        };
        assert!(diagnostics(&ws, &root, &tools).is_empty());
        assert_eq!(
            diagnostics(&ws, &root, &path_of(&[&root.join("bin")])).len(),
            1
        );
    }

    #[test]
    fn test_java_is_found_in_java_home_through_pathext() {
        let source = "= Deck\n\n[plantuml]\n----\n@startuml\n----\n";
        let (_tmp, root, ws) =
            workspace(&[("deck.adoc", source, false), ("jdk/bin/java.EXE", "", true)]);
        let tools = ToolEnv {
            java_home: Some(root.join("jdk")),
            pathext: Some(".EXE".into()),
            ..ToolEnv::default()
        };
        assert!(diagnostics(&ws, &root, &tools).is_empty());
    }

    #[test]
    fn test_an_unset_entry_brings_back_the_path_check_and_is_no_error() {
        let source = format!("= Deck\n:d2: {{docdir}}/d2wrap\n:d2!:\n\n{D2_BLOCK}");
        let (_tmp, root, ws) = workspace(&[("deck.adoc", &source, false)]);
        let empty = tempfile::tempdir().unwrap();
        let found = diagnostics(&ws, &root, &path_of(&[empty.path()]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(matches!(
            found[0].kind,
            DiagnosticKind::DiagramToolNotOnPath { .. }
        ));
    }

    #[test]
    fn test_an_entry_after_the_only_block_does_not_hide_the_path_check() {
        let source = format!("= Deck\n\n{D2_BLOCK}\n:d2: {{docdir}}/d2wrap\n");
        let (_tmp, root, ws) = workspace(&[
            ("deck.adoc", &source, false),
            ("d2wrap", "#!/bin/sh\n", true),
        ]);
        let empty = tempfile::tempdir().unwrap();
        let found = diagnostics(&ws, &root, &path_of(&[empty.path()]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(matches!(
            found[0].kind,
            DiagnosticKind::DiagramToolNotOnPath { .. }
        ));
    }

    #[test]
    fn test_a_missing_wrapper_set_after_the_only_block_is_not_judged() {
        let source = format!("= Deck\n\n{D2_BLOCK}\n:d2: {{docdir}}/d2wrap\n");
        let (_tmp, root, ws) = workspace(&[("deck.adoc", &source, false)]);
        let found = diagnostics(&ws, &root, &path_of(&[]));
        assert!(
            found
                .iter()
                .all(|d| matches!(d.kind, DiagnosticKind::DiagramToolNotOnPath { .. })),
            "{found:?}"
        );
    }

    #[test]
    fn test_an_entry_between_two_blocks_is_judged_for_the_second() {
        let source = format!("= Deck\n\n{D2_BLOCK}\n:d2: {{docdir}}/d2wrap\n\n{D2_BLOCK}");
        let (_tmp, root, ws) = workspace(&[("deck.adoc", &source, false)]);
        let found = diagnostics(&ws, &root, &path_of(&[]));
        assert!(
            found
                .iter()
                .any(|d| matches!(d.kind, DiagnosticKind::DiagramProgramMissing { .. })),
            "{found:?}"
        );
    }

    #[test]
    fn test_a_secondary_program_attribute_leaves_the_main_program_checked() {
        let tikz = "= Deck\n:pdf2svg: {docdir}/pdf2svg\n\n[tikz]\n----\n\\draw;\n----\n";
        let vega = "= Deck\n:vl2vg: {docdir}/vl2vg\n\n[vega]\n----\n{}\n----\n";
        for source in [tikz, vega] {
            let (_tmp, root, ws) = workspace(&[
                ("deck.adoc", source, false),
                ("pdf2svg", "", true),
                ("vl2vg", "", true),
            ]);
            let found = diagnostics(&ws, &root, &path_of(&[]));
            assert_eq!(found.len(), 1, "{source}: {found:?}");
            assert!(matches!(
                found[0].kind,
                DiagnosticKind::DiagramToolNotOnPath { .. }
            ));
        }
    }

    #[test]
    fn test_an_attribute_of_the_main_program_switches_the_path_check_off() {
        let source = "= Deck\n:pdflatex: {docdir}/pdflatex\n\n[tikz]\n----\n\\draw;\n----\n";
        let (_tmp, root, ws) = workspace(&[("deck.adoc", source, false), ("pdflatex", "", true)]);
        assert!(diagnostics(&ws, &root, &path_of(&[])).is_empty());
    }

    #[test]
    fn test_the_diagnostics_pass_reads_each_catalog_once() {
        let source = format!("= Deck\n\n{D2_BLOCK}");
        let (_tmp, root, ws) = workspace(&[
            ("deck.adoc", &source, false),
            ("plain.adoc", "= Plain\n", false),
        ]);
        let before = ws.catalog_builds();
        let _ = collect_diagnostics_with(&root, &ws, &path_of(&[]));
        // One catalog per top-level document.
        assert_eq!(ws.catalog_builds() - before, 2);
    }

    #[test]
    fn test_only_windows_tries_extensions_in_the_process_environment() {
        assert_eq!(ToolEnv::from_process().pathext.is_some(), cfg!(windows));
    }
    #[test]
    fn test_the_error_on_a_secondary_program_names_its_own_fallback() {
        let tikz = "= Deck\n:pdf2svg: {docdir}/pdf2svg\n\n[tikz]\n----\n\\draw;\n----\n";
        let vega = "= Deck\n:vg2png: {docdir}/vg2png\n\n[vega]\n----\n{}\n----\n";
        for (source, attribute) in [(tikz, "pdf2svg"), (vega, "vg2png")] {
            let (_tmp, root, ws) = workspace(&[("deck.adoc", source, false)]);
            let found = diagnostics(&ws, &root, &path_of(&[]));
            let problem = found
                .iter()
                .find_map(|d| match &d.kind {
                    DiagnosticKind::DiagramProgramMissing { fallback, .. } => Some(fallback),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{found:?}"));
            assert_eq!(problem, attribute);
        }
    }
    #[test]
    fn test_a_broken_first_attribute_does_not_hide_a_working_second_one() {
        let source = "= Deck\n:graphvizdot: {docdir}/old-dot\n:dot: {docdir}/dot\n\n[graphviz]\n----\ndigraph {}\n----\n";
        let (_tmp, root, ws) = workspace(&[("deck.adoc", source, false), ("dot", "", true)]);
        let found = diagnostics(&ws, &root, &path_of(&[]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].line, 2);
        let DiagnosticKind::DiagramProgramMissing { fallback, .. } = &found[0].kind else {
            panic!("{found:?}");
        };
        assert_eq!(*fallback, root.join("dot").display().to_string());
        let message = found[0].kind.to_string();
        assert!(!message.contains("PATH"), "{message}");
    }
    #[test]
    fn test_a_secondary_attribute_of_vegalite_leaves_its_main_program_checked() {
        let source = "= Deck\n:vg2svg: {docdir}/vg2svg\n\n[vegalite]\n----\n{}\n----\n";
        let (_tmp, root, ws) = workspace(&[("deck.adoc", source, false), ("vg2svg", "", true)]);
        let found = diagnostics(&ws, &root, &path_of(&[]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].kind,
            DiagnosticKind::DiagramToolNotOnPath {
                diagram: "vegalite".into(),
                program: "vl2vg".into()
            }
        );
    }

    #[test]
    fn test_vega_never_reads_the_vega_lite_program() {
        let source = "= Deck\n:vl2vg: {docdir}/missing\n:vg2svg: {docdir}/vg2svg\n\n[vega]\n----\n{}\n----\n";
        let (_tmp, root, ws) = workspace(&[("deck.adoc", source, false), ("vg2svg", "", true)]);
        assert!(diagnostics(&ws, &root, &path_of(&[])).is_empty());
    }
    #[test]
    fn test_diagrams_between_the_same_entries_share_one_scope_walk() {
        let source =
            format!("= Deck\n:d2: {{docdir}}/d2wrap\n\n{D2_BLOCK}\n{D2_BLOCK}\n{D2_BLOCK}");
        let (_tmp, root, ws) = workspace(&[("deck.adoc", &source, false), ("d2wrap", "", true)]);
        let before = ws.scope_walks();
        let _ = collect_diagnostics_with(&root, &ws, &path_of(&[]));
        assert_eq!(ws.scope_walks() - before, 1);
    }

    #[test]
    fn test_an_entry_between_diagrams_starts_another_scope_walk() {
        let source =
            format!("= Deck\n\n{D2_BLOCK}\n:d2: {{docdir}}/d2wrap\n\n{D2_BLOCK}\n{D2_BLOCK}");
        let (_tmp, root, ws) = workspace(&[("deck.adoc", &source, false), ("d2wrap", "", true)]);
        let before = ws.scope_walks();
        let _ = collect_diagnostics_with(&root, &ws, &path_of(&[]));
        assert_eq!(ws.scope_walks() - before, 2);
    }
}
