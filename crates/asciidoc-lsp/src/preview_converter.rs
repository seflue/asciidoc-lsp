//! `AsciiDoc` to HTML for the preview: shells out to Asciidoctor with the
//! source-line extension, debounced, one run at a time, latest request wins.
//!
//! [`spawn`] starts the worker: send [`ConvertRequest`]s through the
//! [`ConvertHandle`], read finished [`ConvertOutcome`]s from the receiver.
//! A request that arrives while a run is under way kills that run. Each
//! request gets a generation number, which its [`ConvertOutcome`] carries; an
//! outcome can still be queued when a newer request arrives, so a consumer
//! drops outcomes for which [`ConvertOutcome::is_stale`] holds.

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::mpsc;

/// The Ruby extension, written next to a run as a file for `-r`.
const EXTENSION: &str = include_str!("../assets/sourceline.rb");

/// Environment variable that names the overlay file for the Ruby extension.
const OVERLAY_ENV: &str = "ASCIIDOC_LSP_OVERLAY";

/// Environment variable that names the workspace root for the Ruby extension:
/// image URLs below it become `files/<path>`.
const ROOT_ENV: &str = "ASCIIDOC_LSP_ROOT";

/// Environment variable that carries the [`TocInstruction`] as JSON for the
/// Ruby extension.
const TOC_ENV: &str = "ASCIIDOC_LSP_TOC";

/// Environment variable that names the folder of generated images for the
/// Ruby extension.
const GENERATED_ENV: &str = "ASCIIDOC_LSP_GENERATED";

/// How long the worker waits for further requests before it converts.
pub const DEBOUNCE: Duration = Duration::from_millis(300);

/// Why a conversion produced no HTML.
#[derive(Debug, thiserror::Error)]
pub enum ConvertError {
    /// The `asciidoctor` executable is not on the `PATH`.
    #[error("`{program}` not found; install Asciidoctor (for example `gem install asciidoctor`)")]
    AsciidoctorMissing { program: String },
    /// Starting or talking to the process failed.
    #[error("running Asciidoctor failed: {0}")]
    Io(#[from] io::Error),
    /// Asciidoctor exited with an error.
    #[error("Asciidoctor exited with {status}: {stderr}")]
    Failed { status: String, stderr: String },
    /// The output was not UTF-8.
    #[error("Asciidoctor wrote output that is not UTF-8")]
    InvalidOutput,
    /// A standalone page from Asciidoctor held no embedded stylesheet.
    #[error("Asciidoctor's page has no embedded stylesheet")]
    StylesheetMissing,
}

/// A diagram that asciidoctor-diagram failed to render, as the gem logged it:
/// `asciidoctor: ERROR: <file>: line N: Failed to generate image: …`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderError {
    /// The file as the log names it, relative to the folder of the shown
    /// document; `None` when the line names no place.
    pub file: Option<String>,
    /// The line in `file`, as the log counts it.
    pub line: Option<usize>,
    /// What follows the place, `Failed to generate image: …`, with the lines
    /// the tool's own message runs on over.
    pub message: String,
}

/// The render errors in the log `stderr` of an Asciidoctor run. A log entry
/// starts at a line `asciidoctor: <level>: ` and runs on until the next one,
/// since a tool's message may span several lines.
fn parse_render_errors(stderr: &str) -> Vec<RenderError> {
    let mut entries: Vec<Vec<&str>> = Vec::new();
    for line in stderr.lines() {
        if line.starts_with("asciidoctor: ") {
            entries.push(vec![line]);
        } else if let Some(entry) = entries.last_mut() {
            entry.push(line);
        }
    }
    entries
        .into_iter()
        .filter_map(|entry| {
            let first = entry.first()?.strip_prefix("asciidoctor: ERROR: ")?;
            let (file, line, head) = split_place(first);
            let message = std::iter::once(head)
                .chain(entry.iter().skip(1).copied())
                .collect::<Vec<_>>()
                .join("\n");
            let message = message.trim_end().to_owned();
            message
                .starts_with("Failed to generate image")
                .then_some(RenderError {
                    file,
                    line,
                    message,
                })
        })
        .collect()
}

/// `<file>: line N: rest` as file, line and rest; a text without that place
/// is all rest.
fn split_place(text: &str) -> (Option<String>, Option<usize>, &str) {
    let place = text.split_once(": line ").and_then(|(file, rest)| {
        let (number, message) = rest.split_once(": ")?;
        Some((file, number.parse::<usize>().ok()?, message))
    });
    match place {
        Some((file, line, message)) => (Some(file.to_owned()), Some(line), message),
        None => (None, None, text),
    }
}

/// One document state to convert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertRequest {
    /// Absolute path of the document: `docfile`, and `-B` is its folder.
    pub file: PathBuf,
    /// The buffer text, which may differ from the file on disk.
    pub text: String,
    /// `-a name=value` pairs, for example from
    /// `AttributeRegistry::config_attributes`.
    pub attributes: Vec<(String, String)>,
    /// Texts of included files that differ from the disk (unsaved buffers),
    /// by absolute path. Asciidoctor reads these instead of the file, with
    /// all include semantics (`leveloffset`, `tags`, `lines`, nesting).
    pub overlay: Vec<(PathBuf, String)>,
    /// How the preview overrides `toc`; `None` leaves it to the document.
    pub toc: Option<TocInstruction>,
    /// Whether to render the document as a reveal.js deck.
    pub deck: DeckInstruction,
}

/// What decides the backend of a conversion: whether the document is a
/// deck (`asciidoc_core::revealjs::is_deck_document`). A deck shows only as
/// a deck, a document only as a page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeckInstruction {
    /// The document sets a `revealjs_*` attribute in its header.
    pub detected: bool,
}

impl DeckInstruction {
    /// Whether the conversion should be a deck, given the gem loads.
    #[must_use]
    pub fn wants_deck(self) -> bool {
        self.detected
    }
}

/// What the page shows when a deck is wanted but the gem does not load.
const DECK_UNAVAILABLE: &str = "The deck view needs the asciidoctor-revealjs gem \
     (install it with `gem install asciidoctor-revealjs`); showing the document view";

/// The preview's choice for the table of contents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TocMode {
    /// The document's `:toc: left|right`, else left for a long document and
    /// none for a short one.
    #[default]
    Auto,
    Off,
    Left,
    Right,
}

/// A side of the page for a sidebar TOC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TocSide {
    Left,
    Right,
}

/// Where the TOC of a conversion went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TocPosition {
    Off,
    Left,
    Right,
}

/// Where a conversion put the TOC, as the extension reports it in
/// `<script id="adoc-toc">`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TocPlacement {
    pub position: TocPosition,
    /// The document's own `:toc: left|right`, if it has one.
    #[serde(rename = "docToc")]
    pub doc_toc: Option<TocSide>,
}

/// What the extension gets in [`TOC_ENV`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct TocInstruction {
    pub mode: TocMode,
    /// In `auto` mode, the placement of the last conversion of the same
    /// file: the extension keeps it while the document's own value stays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<TocPlacement>,
}

/// The result for one request.
#[derive(Debug)]
pub struct ConvertOutcome {
    /// The generation of the request, as counted by the [`ConvertHandle`].
    pub generation: u64,
    /// The document the request named.
    pub file: PathBuf,
    /// The embedded HTML, or the standalone reveal.js page when [`Self::deck`]
    /// holds, with `data-line-N` / `data-src-K` classes and the file table in
    /// `<script id="adoc-source-files">`, or why not.
    pub result: Result<String, ConvertError>,
    /// Whether the run rendered a deck.
    pub deck: bool,
    /// A note for the page: a deck was wanted, but the run rendered the
    /// document page because the asciidoctor-revealjs gem does not load.
    pub notice: Option<String>,
    /// Where the run left generated images, see [`Convert::generated_images`].
    pub generated_images: Option<PathBuf>,
    /// The diagrams the run failed to render, see
    /// [`Convert::take_render_errors`].
    pub render_errors: Vec<RenderError>,
}

impl ConvertOutcome {
    /// Whether a newer request than this outcome's has been made, given the
    /// counter from [`ConvertHandle::latest_generation`].
    #[must_use]
    pub fn is_stale(&self, latest: &AtomicU64) -> bool {
        self.generation < latest.load(Ordering::SeqCst)
    }
}

/// Something that converts one request. Dropping the returned future must
/// abort the run: that is how a newer request cancels an older one.
pub trait Convert: Send + Sync + 'static {
    fn convert(
        &self,
        request: &ConvertRequest,
    ) -> impl Future<Output = Result<String, ConvertError>> + Send;

    /// The folder where conversions of `file` leave the images they
    /// generate (diagrams), if they do.
    fn generated_images(&self, _file: &Path) -> Option<PathBuf> {
        None
    }

    /// The diagrams the last run for `file` failed to render, taken from
    /// what the run logged; a second call finds none.
    fn take_render_errors(&self, _file: &Path) -> Vec<RenderError> {
        Vec::new()
    }

    /// Whether a request that wants a deck gets one; without, it gets the
    /// document page.
    fn renders_decks(&self) -> bool {
        false
    }
}

/// Sends requests to the worker. The worker ends when the last handle is
/// dropped.
#[derive(Debug, Clone)]
pub struct ConvertHandle {
    requests: mpsc::UnboundedSender<(u64, ConvertRequest)>,
    latest: Arc<AtomicU64>,
}

impl ConvertHandle {
    /// Queue `request`; it replaces any request not yet converted. Returns
    /// `false` if the worker has ended.
    pub fn request(&self, request: ConvertRequest) -> bool {
        let generation = self.latest.fetch_add(1, Ordering::SeqCst) + 1;
        self.requests.send((generation, request)).is_ok()
    }

    /// The generation of the newest request made so far; outcomes with a
    /// smaller generation are stale.
    #[must_use]
    pub fn latest_generation(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.latest)
    }
}

/// Start the worker on the current tokio runtime.
pub fn spawn<C: Convert>(
    converter: C,
    debounce: Duration,
) -> (ConvertHandle, mpsc::UnboundedReceiver<ConvertOutcome>) {
    let (requests, request_rx) = mpsc::unbounded_channel();
    let (outcome_tx, outcomes) = mpsc::unbounded_channel();
    tokio::spawn(run(converter, debounce, request_rx, outcome_tx));
    (
        ConvertHandle {
            requests,
            latest: Arc::new(AtomicU64::new(0)),
        },
        outcomes,
    )
}

async fn run<C: Convert>(
    converter: C,
    debounce: Duration,
    mut requests: mpsc::UnboundedReceiver<(u64, ConvertRequest)>,
    outcomes: mpsc::UnboundedSender<ConvertOutcome>,
) {
    let mut carried = None;
    loop {
        let (mut generation, mut request) = match carried.take() {
            Some(request) => request,
            None => match requests.recv().await {
                Some(request) => request,
                None => return,
            },
        };
        // Wait until requests stop coming.
        loop {
            tokio::select! {
                newer = requests.recv() => match newer {
                    Some(newer) => (generation, request) = newer,
                    None => return,
                },
                () = tokio::time::sleep(debounce) => break,
            }
        }
        let result = {
            let run = converter.convert(&request);
            tokio::pin!(run);
            tokio::select! {
                biased;
                newer = requests.recv() => match newer {
                    // Leaving the select drops `run`, which kills the process.
                    Some(newer) => {
                        carried = Some(newer);
                        continue;
                    }
                    None => return,
                },
                result = &mut run => result,
            }
        };
        // A request that came in as the run finished makes the result stale.
        if let Ok(newer) = requests.try_recv() {
            carried = Some(newer);
            continue;
        }
        let wanted = request.deck.wants_deck();
        let deck = wanted && converter.renders_decks();
        let outcome = ConvertOutcome {
            generation,
            deck,
            notice: (wanted && !deck).then(|| DECK_UNAVAILABLE.to_owned()),
            generated_images: converter.generated_images(&request.file),
            render_errors: converter.take_render_errors(&request.file),
            file: request.file,
            result,
        };
        if outcomes.send(outcome).is_err() {
            return;
        }
    }
}

/// A file in a private temporary folder that is removed on drop: the
/// extension file for `-r`, or the overlay of one run.
#[derive(Debug)]
struct PrivateFile {
    dir: PathBuf,
    file: PathBuf,
}

/// A new folder in the temp directory that only the current user can enter.
fn private_dir() -> io::Result<PathBuf> {
    let base = std::env::temp_dir();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let mut last_error = io::Error::other("no free folder name");
    for attempt in 0..8 {
        let dir = base.join(format!(
            "asciidoc-lsp-{}-{stamp}-{attempt}",
            std::process::id()
        ));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last_error = error,
            Err(error) => return Err(error),
        }
    }
    Err(last_error)
}

/// Write `content` to `file` for the current user only.
fn write_private(file: &Path, content: &str) -> io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)?.write_all(content.as_bytes())
}

impl PrivateFile {
    /// Write `content` to `name` in a new private folder.
    fn write(name: &str, content: &str) -> io::Result<Self> {
        let dir = private_dir()?;
        let file = dir.join(name);
        if let Err(error) = write_private(&file, content) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(error);
        }
        Ok(Self { dir, file })
    }
}

impl Drop for PrivateFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The overlay of one run as a JSON file `{absolute path: text}`. The
/// extension reads it from the environment variable [`OVERLAY_ENV`], so no
/// path or text reaches the command line or the document's attributes.
fn overlay_file(entries: &[(PathBuf, String)]) -> io::Result<PrivateFile> {
    let map: serde_json::Map<String, serde_json::Value> = entries
        .iter()
        .map(|(path, text)| {
            (
                path.to_string_lossy().into_owned(),
                serde_json::Value::String(text.clone()),
            )
        })
        .collect();
    let json = serde_json::to_string(&map).map_err(io::Error::other)?;
    PrivateFile::write("overlay.json", &json)
}

/// The failure of an Asciidoctor run that ended unsuccessfully.
fn run_failed(output: &std::process::Output) -> ConvertError {
    ConvertError::Failed {
        status: output.status.to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    }
}

/// The folder that diagram runs write into, owned for the life of the
/// converter and removed on drop. Keeps generated images and the gem's cache
/// out of the user's project.
#[derive(Debug)]
struct DiagramOutput {
    dir: PathBuf,
}

impl DiagramOutput {
    /// The folder of one top-level document.
    fn folder_of(&self, file: &Path) -> PathBuf {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        file.hash(&mut hasher);
        self.dir.join(format!("{:016x}", hasher.finish()))
    }
}

impl Drop for DiagramOutput {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Which gems [`AsciidoctorConverter::enable_gems`] enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GemsLoaded {
    /// asciidoctor-diagram, when it was wanted.
    pub diagrams: bool,
    /// asciidoctor-revealjs.
    pub decks: bool,
}

/// Converts with the `asciidoctor` executable.
#[derive(Debug)]
pub struct AsciidoctorConverter {
    program: String,
    extension: PrivateFile,
    root: Option<PathBuf>,
    /// Set once [`Self::enable_gems`] found asciidoctor-diagram.
    diagrams: Option<DiagramOutput>,
    /// Set once [`Self::enable_gems`] found asciidoctor-revealjs.
    decks: bool,
    /// What the last run of each document logged as render errors, until
    /// [`Convert::take_render_errors`] takes it.
    render_errors: std::sync::Mutex<std::collections::HashMap<PathBuf, Vec<RenderError>>>,
}

impl AsciidoctorConverter {
    /// A converter that runs `asciidoctor` from the `PATH`.
    ///
    /// # Errors
    /// [`ConvertError::Io`] if the extension file cannot be written.
    pub fn new() -> Result<Self, ConvertError> {
        Self::with_program("asciidoctor")
    }

    /// A converter that runs `program`.
    ///
    /// # Errors
    /// [`ConvertError::Io`] if the extension file cannot be written.
    pub fn with_program(program: &str) -> Result<Self, ConvertError> {
        Ok(Self {
            program: program.to_owned(),
            extension: PrivateFile::write("sourceline.rb", EXTENSION)?,
            root: None,
            diagrams: None,
            decks: false,
            render_errors: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    /// Point local image URLs of the output at `files/<path below root>`,
    /// which the preview server serves from `root`.
    #[must_use]
    pub fn with_root(mut self, root: PathBuf) -> Self {
        self.root = Some(root);
        self
    }

    /// Whether Asciidoctor loads `gem`. `--version` returns before `-r` is
    /// evaluated, so the probe converts an empty document instead.
    async fn loads(&self, gem: &str) -> bool {
        Command::new(&self.program)
            .args(["-r", gem, "-o", "-", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status()
            .await
            .is_ok_and(|status| status.success())
    }

    /// Render diagrams from now on if `diagrams` and the asciidoctor-diagram
    /// gem loads, and render requests that want a deck as decks if the
    /// asciidoctor-revealjs gem loads. Both probes run at once. Returns which
    /// gems it enabled.
    ///
    /// # Errors
    /// [`ConvertError::Io`] if the diagram output folder cannot be made.
    pub async fn enable_gems(&mut self, diagrams: bool) -> Result<GemsLoaded, ConvertError> {
        let (diagrams, decks) = tokio::join!(
            async { diagrams && self.loads("asciidoctor-diagram").await },
            self.loads("asciidoctor-revealjs"),
        );
        if diagrams {
            self.diagrams = Some(DiagramOutput {
                dir: private_dir()?,
            });
        }
        self.decks = decks;
        Ok(GemsLoaded { diagrams, decks })
    }

    /// Asciidoctor's default stylesheet, taken from the standalone page of an
    /// empty document (the CLI embeds it there), so no gem path is needed.
    ///
    /// # Errors
    /// [`ConvertError::AsciidoctorMissing`] if the program is not found;
    /// other [`ConvertError`]s if the run fails or the page has no stylesheet.
    pub async fn default_stylesheet(&self) -> Result<String, ConvertError> {
        let output = Command::new(&self.program)
            .args(["-o", "-", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|error| self.spawn_error(error))?;
        if !output.status.success() {
            return Err(run_failed(&output));
        }
        let page = String::from_utf8(output.stdout).map_err(|_| ConvertError::InvalidOutput)?;
        extract_stylesheet(&page).ok_or(ConvertError::StylesheetMissing)
    }

    /// A failure to start the program: it is missing, or the start failed.
    fn spawn_error(&self, error: io::Error) -> ConvertError {
        if error.kind() == io::ErrorKind::NotFound {
            ConvertError::AsciidoctorMissing {
                program: self.program.clone(),
            }
        } else {
            ConvertError::Io(error)
        }
    }

    fn command(
        &self,
        request: &ConvertRequest,
        overlay: Option<&Path>,
        diagram_dir: Option<&Path>,
    ) -> Command {
        let base_dir = request.file.parent().unwrap_or(Path::new("."));
        let mut command = Command::new(&self.program);
        command.arg("-r").arg(&self.extension.file);
        // Hard sets: a header `:imagesoutdir:` cannot send files back into
        // the project. Without them the gem writes below the working
        // directory of the process.
        if let Some(dir) = diagram_dir {
            command
                .args(["-r", "asciidoctor-diagram", "-a"])
                .arg(format!("imagesoutdir={}", dir.display()))
                .arg("-a")
                .arg(format!(
                    "diagram-cachedir={}",
                    dir.join(".asciidoctor").join("diagram").display()
                ))
                .env(GENERATED_ENV, dir);
        }
        // A deck is the standalone page: embedded output (`-s`) has no
        // reveal.js shell, stylesheets or initialisation.
        if request.deck.wants_deck() && self.decks {
            command.args(["-r", "asciidoctor-revealjs", "-b", "revealjs"]);
        } else {
            command.args(["-s", "-a", "showtitle@"]);
        }
        command
            .arg("-B")
            .arg(base_dir)
            .arg("-a")
            .arg(format!("docfile={}", request.file.display()));
        // Stdin input leaves these unset, a file input derives them.
        if let Some(stem) = request.file.file_stem() {
            command
                .arg("-a")
                .arg(format!("docname={}", stem.to_string_lossy()));
        }
        if let Some(extension) = request.file.extension() {
            command
                .arg("-a")
                .arg(format!("docfilesuffix=.{}", extension.to_string_lossy()));
        }
        // The trailing `@` makes each a soft set, so the document header can
        // still override a config value; a plain `-a` locks the attribute.
        for (name, value) in &request.attributes {
            command.arg("-a").arg(format!("{name}={value}@"));
        }
        if let Some(overlay) = overlay {
            command.env(OVERLAY_ENV, overlay);
        }
        if let Some(root) = &self.root {
            command.env(ROOT_ENV, root);
        }
        if let Some(toc) = &request.toc {
            if let Ok(json) = serde_json::to_string(toc) {
                command.env(TOC_ENV, json);
            }
        }
        command
            .args(["-o", "-", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command
    }
}

impl Convert for AsciidoctorConverter {
    async fn convert(&self, request: &ConvertRequest) -> Result<String, ConvertError> {
        // Held until the run ends or its future is dropped.
        let overlay = if request.overlay.is_empty() {
            None
        } else {
            Some(overlay_file(&request.overlay)?)
        };
        let diagram_dir = self.generated_images(&request.file);
        if let Some(dir) = &diagram_dir {
            std::fs::create_dir_all(dir)?;
        }
        let mut child = self
            .command(
                request,
                overlay.as_ref().map(|overlay| overlay.file.as_path()),
                diagram_dir.as_deref(),
            )
            .spawn()
            .map_err(|error| self.spawn_error(error))?;
        let stdin = child.stdin.take();
        let text = request.text.as_bytes();
        let write = async {
            let Some(mut stdin) = stdin else {
                return Ok(());
            };
            match stdin.write_all(text).await {
                // The process may exit before it reads everything; its exit
                // status says why.
                Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(error),
                _ => Ok(()),
            }
        };
        let (written, output) = tokio::join!(write, child.wait_with_output());
        let output = output?;
        if !output.status.success() {
            return Err(run_failed(&output));
        }
        // The gem logs a failed diagram and goes on: the exit status is 0.
        if let Ok(mut errors) = self.render_errors.lock() {
            errors.insert(
                request.file.clone(),
                parse_render_errors(&String::from_utf8_lossy(&output.stderr)),
            );
        }
        written?;
        String::from_utf8(output.stdout).map_err(|_| ConvertError::InvalidOutput)
    }

    fn generated_images(&self, file: &Path) -> Option<PathBuf> {
        self.diagrams.as_ref().map(|output| output.folder_of(file))
    }

    fn renders_decks(&self) -> bool {
        self.decks
    }

    fn take_render_errors(&self, file: &Path) -> Vec<RenderError> {
        self.render_errors
            .lock()
            .ok()
            .and_then(|mut errors| errors.remove(file))
            .unwrap_or_default()
    }
}

/// The content of the first `<style>` element of a standalone page.
fn extract_stylesheet(page: &str) -> Option<String> {
    let start = page.find("<style>")? + "<style>".len();
    let length = page[start..].find("</style>")?;
    Some(page[start..start + length].trim().to_owned())
}

/// Whether a real Asciidoctor is installed, for tests that need one. A test
/// that finds none skips itself, unless `ASCIIDOC_LSP_REQUIRE_ASCIIDOCTOR` is
/// set: then the missing Asciidoctor fails the test, so CI cannot pass
/// without having run it.
#[cfg(test)]
pub(crate) fn asciidoctor_available() -> bool {
    let available = std::process::Command::new("asciidoctor")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());
    if !available {
        assert!(
            std::env::var_os("ASCIIDOC_LSP_REQUIRE_ASCIIDOCTOR").is_none(),
            "asciidoctor is not on the PATH, but ASCIIDOC_LSP_REQUIRE_ASCIIDOCTOR is set"
        );
        eprintln!("skipped: asciidoctor is not on the PATH");
    }
    available
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// Converts to the request text after `delay`; counts finished and
    /// aborted runs.
    struct Fake {
        delay: Duration,
        finished: Arc<AtomicUsize>,
        started: Arc<AtomicUsize>,
    }

    impl Convert for Fake {
        async fn convert(&self, request: &ConvertRequest) -> Result<String, ConvertError> {
            self.started.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            self.finished.fetch_add(1, Ordering::SeqCst);
            Ok(request.text.clone())
        }
    }

    #[test]
    fn extracts_the_first_style_element() {
        let page = "<head><link rel=x>\n<style>\nbody { margin: 0 }\n</style>\n<style>b</style>";
        assert_eq!(
            extract_stylesheet(page).as_deref(),
            Some("body { margin: 0 }")
        );
        assert_eq!(extract_stylesheet("<p>no style</p>"), None);
    }

    fn request(text: &str) -> ConvertRequest {
        ConvertRequest {
            file: PathBuf::from("/doc.adoc"),
            text: text.to_owned(),
            attributes: Vec::new(),
            overlay: Vec::new(),
            toc: None,
            deck: DeckInstruction::default(),
        }
    }

    fn fake(delay: Duration) -> (Fake, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let started = Arc::new(AtomicUsize::new(0));
        let finished = Arc::new(AtomicUsize::new(0));
        let fake = Fake {
            delay,
            finished: finished.clone(),
            started: started.clone(),
        };
        (fake, started, finished)
    }

    /// Lets the worker task run until it waits again; time stays put.
    async fn settle() {
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
    }

    async fn next_html(outcomes: &mut mpsc::UnboundedReceiver<ConvertOutcome>) -> String {
        let outcome = tokio::time::timeout(Duration::from_secs(5), outcomes.recv())
            .await
            .unwrap()
            .unwrap();
        outcome.result.unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn test_burst_within_debounce_converts_only_the_last() {
        let (fake, started, _) = fake(Duration::from_millis(1));
        let (handle, mut outcomes) = spawn(fake, Duration::from_millis(60));
        handle.request(request("a"));
        handle.request(request("b"));
        handle.request(request("c"));
        settle().await;
        tokio::time::advance(Duration::from_millis(59)).await;
        settle().await;
        assert_eq!(started.load(Ordering::SeqCst), 0);
        tokio::time::advance(Duration::from_millis(1)).await;
        settle().await;
        assert_eq!(started.load(Ordering::SeqCst), 1);
        assert_eq!(next_html(&mut outcomes).await, "c");
        assert_eq!(started.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn test_requests_spread_over_time_reset_the_debounce() {
        let (fake, started, _) = fake(Duration::from_millis(1));
        let (handle, mut outcomes) = spawn(fake, Duration::from_millis(150));
        // Each gap is shorter than the debounce, the whole burst is longer.
        for text in ["a", "b", "c", "d"] {
            handle.request(request(text));
            settle().await;
            tokio::time::advance(Duration::from_millis(80)).await;
            settle().await;
        }
        assert_eq!(started.load(Ordering::SeqCst), 0);
        // 80 ms after the last request: 70 ms are still missing.
        tokio::time::advance(Duration::from_millis(69)).await;
        settle().await;
        assert_eq!(started.load(Ordering::SeqCst), 0);
        tokio::time::advance(Duration::from_millis(1)).await;
        settle().await;
        assert_eq!(started.load(Ordering::SeqCst), 1);
        assert_eq!(next_html(&mut outcomes).await, "d");
        assert_eq!(started.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn test_outcome_generation_marks_stale_results() {
        let (fake, _, _) = fake(Duration::from_millis(1));
        let (handle, mut outcomes) = spawn(fake, Duration::from_millis(10));
        let latest = handle.latest_generation();
        handle.request(request("a"));
        let outcome = outcomes.recv().await.unwrap();
        assert_eq!(outcome.generation, 1);
        assert!(!outcome.is_stale(&latest));
        handle.request(request("b"));
        assert!(outcome.is_stale(&latest));
    }

    #[test]
    fn test_command_sets_config_attributes_softly_and_docname() {
        let converter = AsciidoctorConverter::with_program("asciidoctor").unwrap();
        let mut request = request("= T");
        request.file = PathBuf::from("/work/guide.adoc");
        request.attributes = vec![("toc".to_owned(), "left".to_owned())];
        let command = converter.command(&request, None, None);
        let args: Vec<String> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        for expected in [
            "toc=left@",
            "docname=guide",
            "docfilesuffix=.adoc",
            "docfile=/work/guide.adoc",
        ] {
            assert!(
                args.iter().any(|arg| arg == expected),
                "{expected}: {args:?}"
            );
        }
    }

    #[tokio::test]
    async fn test_header_attribute_overrides_config_attribute() {
        if !asciidoctor_available() {
            return;
        }
        let converter = AsciidoctorConverter::new().unwrap();
        let mut request = request("= T\n:foo: header\n\n{foo} {docname}\n");
        request.file = PathBuf::from("/work/guide.adoc");
        request.attributes = vec![("foo".to_owned(), "config".to_owned())];
        let html = converter.convert(&request).await.unwrap();
        assert!(html.contains("header guide"), "{html}");
    }

    #[tokio::test(start_paused = true)]
    async fn test_newer_request_aborts_the_running_conversion() {
        let (fake, started, finished) = fake(Duration::from_millis(400));
        let (handle, mut outcomes) = spawn(fake, Duration::from_millis(10));
        handle.request(request("old"));
        settle().await;
        tokio::time::advance(Duration::from_millis(10)).await;
        settle().await;
        // The old run started; 100 ms into its 400 ms a newer request comes.
        assert_eq!(started.load(Ordering::SeqCst), 1);
        tokio::time::advance(Duration::from_millis(100)).await;
        settle().await;
        handle.request(request("new"));
        assert_eq!(next_html(&mut outcomes).await, "new");
        assert_eq!(started.load(Ordering::SeqCst), 2);
        assert_eq!(finished.load(Ordering::SeqCst), 1);
        assert!(outcomes.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn test_worker_ends_when_handle_is_dropped() {
        let (fake, _, _) = fake(Duration::from_millis(1));
        let (handle, mut outcomes) = spawn(fake, Duration::from_millis(10));
        drop(handle);
        assert!(outcomes.recv().await.is_none());
    }

    #[tokio::test]
    async fn test_missing_asciidoctor_is_a_typed_error() {
        let converter = AsciidoctorConverter::with_program("asciidoctor-does-not-exist").unwrap();
        let error = converter.convert(&request("= T")).await.unwrap_err();
        assert!(matches!(error, ConvertError::AsciidoctorMissing { .. }));
        assert!(error.to_string().contains("install Asciidoctor"));
    }

    #[tokio::test]
    async fn test_failing_process_reports_status_and_stderr() {
        // `false` ignores its arguments and exits 1.
        let converter = AsciidoctorConverter::with_program("false").unwrap();
        let error = converter.convert(&request("= T")).await.unwrap_err();
        assert!(matches!(error, ConvertError::Failed { .. }));
    }

    #[tokio::test]
    async fn test_nested_include_html_carries_source_lines_and_file_table() {
        if !asciidoctor_available() {
            return;
        }
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/nested_include")
            .canonicalize()
            .unwrap();
        let file = dir.join("index.adoc");
        let converter = AsciidoctorConverter::new().unwrap();
        let html = converter
            .convert(&ConvertRequest {
                text: std::fs::read_to_string(&file).unwrap(),
                file,
                attributes: Vec::new(),
                overlay: Vec::new(),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        // A block of the main file has a line but no `data-src`.
        assert!(html.contains(r#"class="paragraph data-line-5""#), "{html}");
        // A block of inner.adoc (file 1) after two nested includes: its own
        // line, not the line of the include that pulled it in.
        assert!(
            html.contains(r#"class="paragraph data-src-1 data-line-3""#),
            "{html}"
        );
        assert!(html.contains("data-src-0"), "{html}");
        assert!(html.contains(r#"id="adoc-source-files""#), "{html}");
        assert!(html.contains("mid.adoc"), "{html}");
    }

    #[tokio::test]
    async fn test_markdown_quote_content_keeps_the_line_of_the_quote() {
        if !asciidoctor_available() {
            return;
        }
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/markdown_quote")
            .canonicalize()
            .unwrap();
        let file = dir.join("index.adoc");
        let converter = AsciidoctorConverter::new().unwrap();
        let html = converter
            .convert(&ConvertRequest {
                text: std::fs::read_to_string(&file).unwrap(),
                file,
                attributes: Vec::new(),
                overlay: Vec::new(),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        // Asciidoctor parses a `> ` quote from a reader of its own, which
        // knows no file and counts from 1; the content takes the quote's
        // place instead of line 1 of the main file.
        assert!(html.contains(r#"class="paragraph data-line-5""#), "{html}");
        assert!(
            html.contains(r#"class="paragraph data-src-0 data-line-5""#),
            "{html}"
        );
        assert!(
            html.contains(r#"class="paragraph data-src-0 data-line-8""#),
            "{html}"
        );
        // Also inside an AsciiDoc table cell and a list item.
        assert!(
            html.contains(r#"class="paragraph data-src-0 data-line-15""#),
            "{html}"
        );
        assert!(
            html.contains(r#"class="paragraph data-src-0 data-line-20""#),
            "{html}"
        );
    }

    #[tokio::test]
    async fn test_nested_include_html_lists_the_includes() {
        if !asciidoctor_available() {
            return;
        }
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/nested_include")
            .canonicalize()
            .unwrap();
        let file = dir.join("index.adoc");
        let html = AsciidoctorConverter::new()
            .unwrap()
            .convert(&ConvertRequest {
                text: std::fs::read_to_string(&file).unwrap(),
                file,
                attributes: Vec::new(),
                overlay: Vec::new(),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        let script = |id: &str| {
            let open = format!(r#"<script type="application/json" id="{id}">"#);
            let start = html.find(&open).unwrap() + open.len();
            let end = start + html[start..].find("</script>").unwrap();
            serde_json::from_str::<serde_json::Value>(&html[start..end]).unwrap()
        };
        let files = script("adoc-source-files");
        assert_eq!(files.as_array().unwrap().len(), 2, "{html}");
        // mid.adoc is file 0, inner.adoc file 1. The main file is `null`;
        // the directives stand on line 3 of index.adoc and of mid.adoc.
        assert_eq!(
            script("adoc-source-includes"),
            serde_json::json!([
                {"parent": null, "line": 3, "file": 0},
                {"parent": 0, "line": 3, "file": 1},
            ]),
            "{html}"
        );
    }

    #[tokio::test]
    async fn test_include_table_covers_option_and_conditional_includes() {
        if !asciidoctor_available() {
            return;
        }
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/include_table")
            .canonicalize()
            .unwrap();
        let file = dir.join("index.adoc");
        let html = AsciidoctorConverter::new()
            .unwrap()
            .convert(&ConvertRequest {
                text: std::fs::read_to_string(&file).unwrap(),
                file,
                attributes: Vec::new(),
                overlay: Vec::new(),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        let script = |id: &str| {
            let open = format!(r#"<script type="application/json" id="{id}">"#);
            let start = html.find(&open).unwrap() + open.len();
            let end = start + html[start..].find("</script>").unwrap();
            serde_json::from_str::<serde_json::Value>(&html[start..end]).unwrap()
        };
        // offset (leveloffset), tagged (tags=), lines (lines=) and guarded
        // (inside ifdef) are files 0 to 3; each directive is on its own line
        // of index.adoc, the guarded one below its `ifdef` line.
        assert_eq!(
            script("adoc-source-includes"),
            serde_json::json!([
                {"parent": null, "line": 4, "file": 0},
                {"parent": null, "line": 6, "file": 1},
                {"parent": null, "line": 8, "file": 2},
                {"parent": null, "line": 11, "file": 3},
            ]),
            "{html}"
        );
        // The blocks carry the lines of the selected part of their file.
        assert!(html.contains("sect1 data-src-0 data-line-1"), "{html}");
        assert!(html.contains("paragraph data-src-1 data-line-4"), "{html}");
        assert!(html.contains("paragraph data-src-2 data-line-3"), "{html}");
        assert!(html.contains("paragraph data-src-3 data-line-1"), "{html}");
    }

    /// Convert `text` as `/doc.adoc` without a workspace root.
    async fn convert_plain(text: &str) -> String {
        AsciidoctorConverter::new()
            .unwrap()
            .convert(&request(text))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn test_document_title_is_shown() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_plain("= The Title\n\n== Section\n\nText.\n").await;
        assert!(html.contains("<h1>The Title</h1>"), "{html}");
    }

    #[tokio::test]
    async fn test_document_can_hide_its_title() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_plain("= The Title\n:!showtitle:\n\nText.\n").await;
        assert!(!html.contains("<h1"), "{html}");
    }

    /// The `adoc-body-classes` table: the classes the page puts on its body.
    fn body_classes(html: &str) -> serde_json::Value {
        let open = r#"<script type="application/json" id="adoc-body-classes">"#;
        let start = html
            .find(open)
            .unwrap_or_else(|| panic!("no table: {html}"))
            + open.len();
        let end = start + html[start..].find("</script>").unwrap();
        serde_json::from_str(&html[start..end]).unwrap()
    }

    /// The `adoc-page-title` table: the document title as plain text.
    fn page_title(html: &str) -> String {
        let open = r#"<script type="application/json" id="adoc-page-title">"#;
        let start = html
            .find(open)
            .unwrap_or_else(|| panic!("no table: {html}"))
            + open.len();
        let end = start + html[start..].find("</script>").unwrap();
        serde_json::from_str(&html[start..end]).unwrap()
    }

    #[tokio::test]
    async fn test_page_title_is_the_plain_document_title() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_plain("= The *Bold* & \"Quoted\" Title\n\nText.\n").await;
        assert_eq!(page_title(&html), "The Bold & \"Quoted\" Title");
    }

    #[tokio::test]
    async fn test_page_title_ignores_showtitle() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_plain("= Hidden\n:!showtitle:\n\nText.\n").await;
        assert_eq!(page_title(&html), "Hidden");
    }

    #[tokio::test]
    async fn test_page_title_falls_back_to_the_file_name() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_plain("Text without a title.\n").await;
        assert_eq!(page_title(&html), "doc");
    }

    #[tokio::test]
    async fn test_toc_left_is_a_sidebar() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_plain("= T\n:toc: left\n\n== A\n\nText.\n").await;
        assert!(html.contains(r#"<div id="toc" class="toc2">"#), "{html}");
        assert_eq!(body_classes(&html), serde_json::json!(["toc2", "toc-left"]));
    }

    #[tokio::test]
    async fn test_toc_right_is_a_sidebar() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_plain("= T\n:toc: right\n\n== A\n\nText.\n").await;
        assert!(html.contains(r#"<div id="toc" class="toc2">"#), "{html}");
        assert_eq!(
            body_classes(&html),
            serde_json::json!(["toc2", "toc-right"])
        );
    }

    #[tokio::test]
    async fn test_toc_class_attribute_names_the_toc_class() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_plain("= T\n:toc: left\n:toc-class: side\n\n== A\n\nText.\n").await;
        assert!(html.contains(r#"<div id="toc" class="side">"#), "{html}");
        assert_eq!(body_classes(&html), serde_json::json!(["side", "toc-left"]));
    }

    #[tokio::test]
    async fn test_toc_class_with_several_classes_reaches_the_body() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_plain("= T\n:toc: left\n:toc-class: toc2 wide\n\n== A\n\nText.\n").await;
        assert!(
            html.contains(r#"<div id="toc" class="toc2 wide">"#),
            "{html}"
        );
        assert_eq!(
            body_classes(&html),
            serde_json::json!(["toc2", "wide", "toc-left"])
        );
    }

    #[tokio::test]
    async fn test_sidebar_toc_without_a_title_is_rewritten() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_plain("= T\n:!showtitle:\n:toc: left\n\n== A\n\nText.\n").await;
        assert!(html.starts_with(r#"<div id="toc" class="toc2">"#), "{html}");
        assert_eq!(body_classes(&html), serde_json::json!(["toc2", "toc-left"]));
    }

    #[tokio::test]
    async fn test_no_body_classes_when_the_toc_div_is_not_rewritten() {
        if !asciidoctor_available() {
            return;
        }
        // The manpage embedded output puts lines before the toc div.
        let html = convert_plain(
            "= t(1)\n:doctype: manpage\n:toc: left\n\n== NAME\n\nt - x\n\n== SYNOPSIS\n\nt\n",
        )
        .await;
        assert!(!html.contains(r#"class="toc2""#), "{html}");
        assert_eq!(body_classes(&html), serde_json::json!([]), "{html}");
    }

    #[tokio::test]
    async fn test_toc_auto_keeps_the_inline_toc() {
        if !asciidoctor_available() {
            return;
        }
        for header in [":toc:", ":toc: auto", ":toc: preamble", ":toc: macro"] {
            let html = convert_plain(&format!("= T\n{header}\n\n== A\n\nText.\n")).await;
            assert!(!html.contains("toc2"), "{header}: {html}");
            assert_eq!(body_classes(&html), serde_json::json!([]), "{header}");
        }
        let html = convert_plain("= T\n:toc:\n\n== A\n\nText.\n").await;
        assert!(html.contains(r#"<div id="toc" class="toc">"#), "{html}");
    }

    /// Convert `text` as `/doc.adoc` with the preview's TOC `mode`.
    async fn convert_toc(text: &str, mode: TocMode, previous: Option<TocPlacement>) -> String {
        let mut request = request(text);
        request.toc = Some(TocInstruction { mode, previous });
        AsciidoctorConverter::new()
            .unwrap()
            .convert(&request)
            .await
            .unwrap()
    }

    /// The `adoc-toc` report: where the conversion put the TOC.
    fn toc_report(html: &str) -> serde_json::Value {
        let open = r#"<script type="application/json" id="adoc-toc">"#;
        let start = html
            .find(open)
            .unwrap_or_else(|| panic!("no report: {html}"))
            + open.len();
        let end = start + html[start..].find("</script>").unwrap();
        serde_json::from_str(&html[start..end]).unwrap()
    }

    #[tokio::test]
    async fn test_toc_off_removes_the_documents_sidebar() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_toc("= T\n:toc: left\n\n== A\n\nText.\n", TocMode::Off, None).await;
        assert!(!html.contains(r#"id="toc""#), "{html}");
        assert_eq!(body_classes(&html), serde_json::json!([]));
        assert_eq!(
            toc_report(&html),
            serde_json::json!({"position": "off", "docToc": "left"})
        );
    }

    /// A document with `header` lines, `chapters` level-1 sections and
    /// `subsections` level-2 sections, all in the first chapter.
    fn outline(header: &str, chapters: usize, subsections: usize) -> String {
        let mut text = format!("= T\n{header}\n\n");
        for chapter in 0..chapters {
            let _ = write!(text, "== C{chapter}\n\nText.\n\n");
            if chapter == 0 {
                for sub in 0..subsections {
                    let _ = write!(text, "=== S{sub}\n\nText.\n\n");
                }
            }
        }
        text
    }

    /// The side of the sidebar the page gets, from the body classes;
    /// `None` without a sidebar.
    fn sidebar(html: &str) -> Option<&'static str> {
        let classes = body_classes(html);
        let classes = classes.as_array().unwrap();
        if classes.iter().any(|class| class == "toc-left") {
            Some("left")
        } else if classes.iter().any(|class| class == "toc-right") {
            Some("right")
        } else {
            None
        }
    }

    #[tokio::test]
    async fn test_toc_auto_takes_the_documents_sidebar() {
        if !asciidoctor_available() {
            return;
        }
        // Short documents: the author's choice wins over the length.
        for (header, side) in [(":toc: left", "left"), (":toc: right", "right")] {
            let html = convert_toc(&outline(header, 1, 0), TocMode::Auto, None).await;
            assert_eq!(sidebar(&html), Some(side), "{header}: {html}");
            assert_eq!(
                toc_report(&html),
                serde_json::json!({"position": side, "docToc": side})
            );
        }
    }

    #[tokio::test]
    async fn test_toc_auto_sidebar_from_the_config_chain() {
        if !asciidoctor_available() {
            return;
        }
        let mut request = request(&outline("", 1, 0));
        request.attributes = vec![("toc".to_owned(), "right".to_owned())];
        request.toc = Some(TocInstruction {
            mode: TocMode::Auto,
            previous: None,
        });
        let html = AsciidoctorConverter::new()
            .unwrap()
            .convert(&request)
            .await
            .unwrap();
        assert_eq!(sidebar(&html), Some("right"), "{html}");
    }

    #[tokio::test]
    async fn test_toc_auto_without_a_sidebar_value_decides_by_length() {
        if !asciidoctor_available() {
            return;
        }
        // Pinned: a short document with an empty `:toc:` gets no TOC, and
        // `:toc!:` does not hide the TOC of a long one.
        for header in [
            "",
            ":toc:",
            ":toc: auto",
            ":toc: preamble",
            ":toc: macro",
            ":toc!:",
        ] {
            let short = convert_toc(&outline(header, 2, 5), TocMode::Auto, None).await;
            assert_eq!(sidebar(&short), None, "{header}: {short}");
            assert!(!short.contains(r#"id="toc""#), "{header}: {short}");
            assert_eq!(
                toc_report(&short),
                serde_json::json!({"position": "off", "docToc": null}),
                "{header}"
            );
            let long = convert_toc(&outline(header, 2, 6), TocMode::Auto, None).await;
            assert_eq!(sidebar(&long), Some("left"), "{header}: {long}");
        }
    }

    #[tokio::test]
    async fn test_toc_heuristic_needs_more_than_one_chapter_and_five_subsections() {
        if !asciidoctor_available() {
            return;
        }
        for (chapters, subsections, side) in [
            (2, 6, Some("left")),
            (1, 6, None),
            (2, 5, None),
            (7, 0, None),
        ] {
            let html = convert_toc(&outline("", chapters, subsections), TocMode::Auto, None).await;
            assert_eq!(sidebar(&html), side, "{chapters}/{subsections}: {html}");
        }
    }

    #[tokio::test]
    async fn test_toc_heuristic_does_not_count_parts() {
        if !asciidoctor_available() {
            return;
        }
        // Pinned: two parts around one chapter are still one chapter.
        let mut text = String::from("= B\n:doctype: book\n\n= P1\n\n== C\n\n");
        for sub in 0..6 {
            let _ = write!(text, "=== S{sub}\n\nText.\n\n");
        }
        text.push_str("= P2\n\nText.\n");
        let html = convert_toc(&text, TocMode::Auto, None).await;
        assert_eq!(sidebar(&html), None, "{html}");
    }

    #[tokio::test]
    async fn test_toc_heuristic_counts_the_sections_of_included_files() {
        if !asciidoctor_available() {
            return;
        }
        // Committed fixture `tests/fixtures/preview_toc_includes`: the book
        // has no section of its own, its two chapters have three each.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/preview_toc_includes")
            .canonicalize()
            .unwrap();
        let convert = |name: &str| {
            let file = dir.join(name);
            let text = std::fs::read_to_string(&file).unwrap();
            async move {
                AsciidoctorConverter::new()
                    .unwrap()
                    .convert(&ConvertRequest {
                        file,
                        text,
                        attributes: Vec::new(),
                        overlay: Vec::new(),
                        toc: Some(TocInstruction {
                            mode: TocMode::Auto,
                            previous: None,
                        }),
                        deck: DeckInstruction::default(),
                    })
                    .await
                    .unwrap()
            }
        };
        let book = convert("book.adoc").await;
        assert_eq!(sidebar(&book), Some("left"), "{book}");
        // A chapter on its own is short.
        let chapter = convert("one.adoc").await;
        assert_eq!(sidebar(&chapter), None, "{chapter}");
    }

    fn placement(position: TocPosition, doc_toc: Option<TocSide>) -> Option<TocPlacement> {
        Some(TocPlacement { position, doc_toc })
    }

    #[tokio::test]
    async fn test_toc_auto_keeps_the_previous_placement_while_the_document_value_stays() {
        if !asciidoctor_available() {
            return;
        }
        // Pinned: the sixth subsection does not make the TOC pop in, and
        // removing one does not make it go.
        let html = convert_toc(
            &outline("", 2, 6),
            TocMode::Auto,
            placement(TocPosition::Off, None),
        )
        .await;
        assert_eq!(sidebar(&html), None, "{html}");
        let html = convert_toc(
            &outline("", 1, 0),
            TocMode::Auto,
            placement(TocPosition::Left, None),
        )
        .await;
        assert_eq!(sidebar(&html), Some("left"), "{html}");
        let html = convert_toc(
            &outline(":toc: left", 1, 0),
            TocMode::Auto,
            placement(TocPosition::Right, Some(TocSide::Left)),
        )
        .await;
        assert_eq!(sidebar(&html), Some("right"), "{html}");
    }

    #[tokio::test]
    async fn test_toc_auto_decides_again_when_the_document_value_changed() {
        if !asciidoctor_available() {
            return;
        }
        let html = convert_toc(
            &outline(":toc: right", 1, 0),
            TocMode::Auto,
            placement(TocPosition::Off, None),
        )
        .await;
        assert_eq!(sidebar(&html), Some("right"), "{html}");
        let html = convert_toc(
            &outline("", 2, 6),
            TocMode::Auto,
            placement(TocPosition::Right, Some(TocSide::Right)),
        )
        .await;
        assert_eq!(sidebar(&html), Some("left"), "{html}");
    }

    #[tokio::test]
    async fn test_toc_off_left_right_override_every_document_value() {
        if !asciidoctor_available() {
            return;
        }
        let headers = [
            "",
            ":toc:",
            ":toc: left",
            ":toc: right",
            ":toc: preamble",
            ":toc: macro",
            ":toc!:",
        ];
        for header in headers {
            // A preamble and a toc macro, so `preamble` and `macro` have a
            // place to put a TOC.
            let text = format!("= T\n{header}\n\nPreamble.\n\ntoc::[]\n\n== A\n\nText.\n");
            for (mode, side) in [
                (TocMode::Off, None),
                (TocMode::Left, Some("left")),
                (TocMode::Right, Some("right")),
            ] {
                let html = convert_toc(&text, mode, None).await;
                assert_eq!(sidebar(&html), side, "{header} {mode:?}: {html}");
                let tocs = html.matches(r#"id="toc""#).count();
                assert_eq!(
                    tocs,
                    usize::from(side.is_some()),
                    "{header} {mode:?}: {html}"
                );
                if side.is_some() {
                    assert!(html.contains(r#"<div id="toc" class="toc2">"#), "{html}");
                }
            }
        }
    }

    #[tokio::test]
    async fn test_toc_override_keeps_toc_class_and_toclevels() {
        if !asciidoctor_available() {
            return;
        }
        let text = "= T\n:toc:\n:toc-class: side\n:toclevels: 1\n\n== A\n\n=== Deep\n\nText.\n";
        let html = convert_toc(text, TocMode::Right, None).await;
        assert!(html.contains(r#"<div id="toc" class="side">"#), "{html}");
        assert_eq!(
            body_classes(&html),
            serde_json::json!(["side", "toc-right"])
        );
        assert!(!html.contains("#_deep"), "{html}");
    }

    #[tokio::test]
    async fn test_toc_choice_without_sections_renders_no_toc() {
        if !asciidoctor_available() {
            return;
        }
        for mode in [TocMode::Auto, TocMode::Off, TocMode::Left, TocMode::Right] {
            let html = convert_toc("= T\n:toc: left\n\nText.\n", mode, None).await;
            assert!(!html.contains(r#"id="toc""#), "{mode:?}: {html}");
            assert_eq!(body_classes(&html), serde_json::json!([]), "{mode:?}");
        }
    }

    #[test]
    fn test_toc_instruction_on_the_wire() {
        let instruction = TocInstruction {
            mode: TocMode::Auto,
            previous: placement(TocPosition::Off, Some(TocSide::Right)),
        };
        assert_eq!(
            serde_json::to_value(instruction).unwrap(),
            serde_json::json!({"mode": "auto", "previous": {"position": "off", "docToc": "right"}})
        );
        let instruction = TocInstruction {
            mode: TocMode::Left,
            previous: None,
        };
        assert_eq!(
            serde_json::to_value(instruction).unwrap(),
            serde_json::json!({"mode": "left"})
        );
    }

    /// Convert `text` as `file` with `root` as the workspace root.
    async fn convert_with_root(root: &Path, file: PathBuf, text: &str) -> String {
        AsciidoctorConverter::new()
            .unwrap()
            .with_root(root.to_owned())
            .convert(&ConvertRequest {
                file,
                text: text.to_owned(),
                attributes: Vec::new(),
                overlay: Vec::new(),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap()
    }

    /// Convert fixture document `name` of `dir` with diagrams enabled, or
    /// disabled when `diagrams` is false. The root is `dir`.
    async fn convert_diagram_doc(dir: &Path, name: &str, diagrams: bool) -> String {
        let (html, _) = convert_diagram_doc_in(dir, name, diagrams).await;
        html
    }

    /// Like [`convert_diagram_doc`], also returning the converter.
    async fn convert_diagram_doc_in(
        dir: &Path,
        name: &str,
        diagrams: bool,
    ) -> (String, AsciidoctorConverter) {
        let root = dir.canonicalize().unwrap();
        let mut converter = AsciidoctorConverter::new().unwrap().with_root(root.clone());
        if diagrams {
            assert!(converter.enable_gems(true).await.unwrap().diagrams);
        }
        let file = root.join(name);
        let html = converter
            .convert(&ConvertRequest {
                text: std::fs::read_to_string(&file).unwrap(),
                file,
                attributes: Vec::new(),
                overlay: Vec::new(),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        (html, converter)
    }

    fn diagrams_available() -> bool {
        crate::test_support::gem_available("asciidoctor-diagram")
    }

    /// Every path below `dir`, sorted.
    fn tree(dir: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![dir.to_owned()];
        while let Some(folder) = pending.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path.clone());
                }
                found.push(path);
            }
        }
        found.sort();
        found
    }

    #[tokio::test]
    async fn test_diagram_block_renders_through_the_wrapper_named_by_the_header() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let html = convert_diagram_doc(tmp.path(), "inline.adoc", true).await;
        assert!(html.contains("fake-d2-wrapper"), "{html}");
        assert!(html.contains("inline-block-source"), "{html}");
        // `opts=inline`: the SVG is in the page, and the role styles it.
        assert!(html.contains("<svg"), "{html}");
        assert!(html.contains("spotlight"), "{html}");
        assert!(!html.contains("<img"), "{html}");
        assert!(!html.contains("adoc-lsp-generated"), "{html}");
    }

    #[tokio::test]
    async fn test_diagram_block_macro_renders() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let html = convert_diagram_doc(tmp.path(), "macro.adoc", true).await;
        assert!(html.contains("fake-d2-wrapper"), "{html}");
        assert!(!html.contains("Failed to generate image"), "{html}");
        assert!(html.contains("policy-macro-source"), "{html}");
        assert!(!html.contains("adoc-lsp-generated"), "{html}");
    }

    #[tokio::test]
    async fn test_include_inside_a_diagram_block_resolves_beside_the_including_file() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let html = convert_diagram_doc(tmp.path(), "included.adoc", true).await;
        assert!(html.contains("fake-d2-wrapper"), "{html}");
        assert!(!html.contains("Failed to generate image"), "{html}");
        assert!(html.contains("login-included-source"), "{html}");
    }

    #[tokio::test]
    async fn test_diagram_without_inline_is_an_image_served_from_the_output_folder() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let (html, converter) = convert_diagram_doc_in(tmp.path(), "image.adoc", true).await;
        assert!(html.contains(r#"src="files/flow.svg?v="#), "{html}");
        assert!(html.contains(r#"["flow.svg"]"#), "{html}");
        assert!(
            html.contains(r#"id="adoc-generated-images">["flow.svg"]"#),
            "{html}"
        );
        assert!(!html.contains("adoc-lsp-generated"), "{html}");
        let folder = converter
            .generated_images(&tmp.path().canonicalize().unwrap().join("image.adoc"))
            .unwrap();
        assert!(folder.join("flow.svg").is_file());
    }

    /// A named diagram keeps its file name when its source changes, so the
    /// `src` must change with the content: the page morphs in the new HTML
    /// and the browser fetches an `<img>` again only for a new `src`.
    #[tokio::test]
    async fn test_a_named_diagram_gets_a_new_url_when_its_content_changes() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let root = tmp.path().canonicalize().unwrap();
        let mut converter = AsciidoctorConverter::new().unwrap().with_root(root.clone());
        assert!(converter.enable_gems(true).await.unwrap().diagrams);
        let file = root.join("image.adoc");
        let original = std::fs::read_to_string(&file).unwrap();
        let src_for = |text: String| {
            let request = ConvertRequest {
                text,
                file: file.clone(),
                attributes: Vec::new(),
                overlay: Vec::new(),
                toc: None,
                deck: DeckInstruction::default(),
            };
            let converter = &converter;
            async move {
                let html = converter.convert(&request).await.unwrap();
                let start = html.find(r#"src="files/flow.svg"#).expect(&html) + 5;
                let end = start + html[start..].find('"').unwrap();
                html[start..end].to_owned()
            }
        };
        let first = src_for(original.clone()).await;
        let again = src_for(original.clone()).await;
        let changed = src_for(original.replace("done", "finished")).await;
        assert_eq!(first, again, "same content, same URL");
        assert_ne!(first, changed, "new content, same URL");
    }

    #[tokio::test]
    async fn test_an_inline_diagram_macro_is_listed_like_a_block() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let html = convert_diagram_doc(tmp.path(), "inline_macro.adoc", true).await;
        assert!(html.contains(r#"src="files/block-macro.svg?v="#), "{html}");
        assert!(html.contains(r#"src="files/inline-macro.svg?v="#), "{html}");
        assert!(
            html.contains(r#"id="adoc-generated-images">["block-macro.svg","inline-macro.svg"]"#),
            "{html}"
        );
        assert!(!html.contains("adoc-lsp-generated"), "{html}");
    }

    #[tokio::test]
    async fn test_diagrams_under_a_reassigned_imagesdir_are_listed_with_their_own_urls() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let html = convert_diagram_doc(tmp.path(), "reassigned.adoc", true).await;
        assert!(html.contains(r#"src="files/one/first.svg?v="#), "{html}");
        assert!(
            html.contains(r#"src="files/two/deep/second.svg?v="#),
            "{html}"
        );
        // The real image of the same file name as a diagram is not listed.
        assert!(html.contains(r#"src="files/two/deep/first.svg""#), "{html}");
        assert!(
            html.contains(r#"id="adoc-generated-images">["one/first.svg","two/deep/second.svg"]"#),
            "{html}"
        );
        assert!(!html.contains("adoc-lsp-generated"), "{html}");
    }

    #[tokio::test]
    async fn test_rendering_diagrams_writes_only_into_the_output_folder() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let before = tree(tmp.path());
        // Where a run without the redirect would write.
        let cwd = std::env::current_dir().unwrap();
        let strays = [cwd.join(".asciidoctor"), cwd.join("flow.svg")];
        let stray_before: Vec<bool> = strays.iter().map(|path| path.exists()).collect();
        for name in ["inline.adoc", "macro.adoc", "included.adoc", "image.adoc"] {
            let (_, converter) = convert_diagram_doc_in(tmp.path(), name, true).await;
            let folder = converter
                .generated_images(&tmp.path().canonicalize().unwrap().join(name))
                .unwrap();
            assert!(
                !tree(&folder.join(".asciidoctor/diagram")).is_empty(),
                "{name}: no cache files in the output folder"
            );
            if name == "image.adoc" {
                assert!(folder.join("flow.svg").is_file());
            }
        }
        assert_eq!(tree(tmp.path()), before);
        let stray_after: Vec<bool> = strays.iter().map(|path| path.exists()).collect();
        assert_eq!(stray_after, stray_before);
    }

    #[tokio::test]
    async fn test_an_unchanged_diagram_is_not_rendered_again() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let calls = tmp.path().join("calls.log");
        std::fs::write(&calls, "").unwrap();
        let (_, converter) = convert_diagram_doc_in(tmp.path(), "image.adoc", true).await;
        let file = tmp.path().canonicalize().unwrap().join("image.adoc");
        let request = ConvertRequest {
            text: std::fs::read_to_string(&file).unwrap(),
            file,
            attributes: Vec::new(),
            overlay: Vec::new(),
            toc: None,
            deck: DeckInstruction::default(),
        };
        converter.convert(&request).await.unwrap();
        assert_eq!(std::fs::read_to_string(&calls).unwrap().lines().count(), 1);
        let changed = ConvertRequest {
            text: request.text.replace("image-block", "other-block"),
            ..request
        };
        converter.convert(&changed).await.unwrap();
        assert_eq!(std::fs::read_to_string(&calls).unwrap().lines().count(), 2);
    }

    #[tokio::test]
    async fn test_a_failing_diagram_is_a_listing_with_the_message() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let html = convert_diagram_doc(tmp.path(), "failing.adoc", true).await;
        assert!(html.contains("Failed to generate image"), "{html}");
        assert!(html.contains("fake-d2 refuses this source"), "{html}");
        assert!(html.contains("after the diagram"), "{html}");
    }

    #[tokio::test]
    async fn test_a_broken_wrapper_path_falls_back_to_the_tool_on_the_path() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let html = convert_diagram_doc(tmp.path(), "broken_wrapper.adoc", true).await;
        // The gem skips a non-executable attribute value silently; whatever
        // the tool on the PATH does, the wrapper did not run.
        assert!(!html.contains("fake-d2-wrapper"), "{html}");
    }

    /// The SVG that the real `d2` draws from `source` with `args` placed
    /// before the paths, or `None` when it fails (no `d2`, no TALA).
    fn d2_render(source: &Path, args: &[&str]) -> Option<String> {
        let out = tempfile::NamedTempFile::with_suffix(".svg").unwrap();
        let status = std::process::Command::new("d2")
            .args(args)
            .arg(source)
            .arg(out.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .ok()?;
        status
            .success()
            .then(|| std::fs::read_to_string(out.path()).unwrap())
    }

    /// Position and size of every node box D2 drew in `html`, sorted, so two
    /// layouts compare equal exactly when they place the boxes alike. Quote
    /// style and attribute order do not matter: the preview writes an inline
    /// SVG back with single quotes.
    fn d2_boxes(html: &str) -> Vec<String> {
        let html = html.replace('\'', "\"");
        let mut boxes: Vec<String> = html
            .split("<rect ")
            .skip(1)
            .map(|rest| &rest[..rest.find('>').unwrap_or(rest.len())])
            .filter(|tag| tag.contains("stroke-B1"))
            .map(|tag| {
                ["x", "y", "width", "height"]
                    .map(|name| {
                        let key = format!(" {name}=\"");
                        let tag = format!(" {tag}");
                        tag.find(&key).map_or(String::new(), |at| {
                            let value = &tag[at + key.len()..];
                            value[..value.find('"').unwrap()].to_owned()
                        })
                    })
                    .join(",")
            })
            .collect();
        boxes.sort();
        boxes
    }

    /// The direct TALA and dagre layouts of the layout fixture, or `None`
    /// when this machine has no `d2` with TALA.
    fn tala_and_dagre(dir: &Path) -> Option<(Vec<String>, Vec<String>)> {
        let source = dir.join("layout.d2");
        let Some(tala) = d2_render(&source, &["--layout=tala", "--tala-seeds=1"]) else {
            eprintln!("skipped: no d2 with the TALA layout engine");
            return None;
        };
        let dagre = d2_render(&source, &["--layout=dagre"]).unwrap();
        let (tala, dagre) = (d2_boxes(&tala), d2_boxes(&dagre));
        assert!(!tala.is_empty());
        assert_ne!(tala, dagre, "the fixture must tell the engines apart");
        Some((tala, dagre))
    }

    #[tokio::test]
    async fn test_a_wrapper_named_by_the_header_sets_the_layout_engine() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_layout");
        let Some((tala, dagre)) = tala_and_dagre(tmp.path()) else {
            return;
        };
        let html = convert_diagram_doc(tmp.path(), "wrapped.adoc", true).await;
        let preview = d2_boxes(&html);
        assert_eq!(preview, tala, "{html}");
        assert_ne!(preview, dagre);
    }

    #[tokio::test]
    async fn test_a_wrapper_that_is_not_executable_leaves_the_default_layout() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_layout");
        let Some((tala, _)) = tala_and_dagre(tmp.path()) else {
            return;
        };
        let default = d2_boxes(&d2_render(&tmp.path().join("layout.d2"), &[]).unwrap());
        let html = convert_diagram_doc(tmp.path(), "unwrapped.adoc", true).await;
        let preview = d2_boxes(&html);
        assert!(!preview.is_empty(), "{html}");
        // The gem skips the wrapper silently and runs the `d2` on the PATH.
        assert_eq!(preview, default, "{html}");
        assert_ne!(preview, tala);
    }

    #[tokio::test]
    async fn test_diagrams_stay_listings_until_enabled() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let html = convert_diagram_doc(tmp.path(), "inline.adoc", false).await;
        assert!(!html.contains("fake-d2-wrapper"), "{html}");
        assert!(html.contains("inline-block-source"), "{html}");
        assert!(html.contains("listingblock"), "{html}");
    }

    #[tokio::test]
    async fn test_without_the_gem_diagrams_stay_listings_and_the_preview_works() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        // Behaves like Asciidoctor on a machine without the gem.
        let program = tmp.path().join("asciidoctor-without-gem");
        std::fs::write(
            &program,
            "#!/bin/bash\nfor arg in \"$@\"; do\n  [ \"$arg\" = asciidoctor-diagram ] && exit 1\ndone\nexec asciidoctor \"$@\"\n",
        )
        .unwrap();
        std::fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut converter = AsciidoctorConverter::with_program(program.to_str().unwrap())
            .unwrap()
            .with_root(root.clone());
        assert!(!converter.enable_gems(true).await.unwrap().diagrams);
        let file = root.join("inline.adoc");
        let html = converter
            .convert(&ConvertRequest {
                text: std::fs::read_to_string(&file).unwrap(),
                file,
                attributes: Vec::new(),
                overlay: Vec::new(),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        assert!(html.contains("inline-block-source"), "{html}");
        assert!(!html.contains("fake-d2-wrapper"), "{html}");
    }

    #[tokio::test]
    async fn test_local_images_point_at_the_files_route() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("chapters")).unwrap();
        let chapter = root.join("chapters/ch1.adoc");
        let text = "image::../images/block.png[Block]\n\n\
                    image::../images/my pic.png[Spaced]\n\n\
                    Inline image:../images/inline.png[Inline] here.\n\n\
                    image::https://example.org/remote.png[Remote]\n\n\
                    image::data:image/png;base64,AAAA[Data]\n\n\
                    image:://cdn.example.org/proto.png[Proto]\n\n\
                    image::../../outside.png[Outside]\n";
        let html = convert_with_root(&root, chapter, text).await;
        assert!(html.contains(r#"src="files/images/block.png""#), "{html}");
        assert!(html.contains(r#"src="files/images/inline.png""#), "{html}");
        assert!(
            html.contains(r#"src="files/images/my%20pic.png""#),
            "{html}"
        );
        assert!(
            html.contains(r#"src="https://example.org/remote.png""#),
            "{html}"
        );
        assert!(
            html.contains(r#"src="data:image/png;base64,AAAA""#),
            "{html}"
        );
        assert!(
            html.contains(r#"src="//cdn.example.org/proto.png""#),
            "{html}"
        );
        // Outside the root: left alone, it will not be found.
        assert!(html.contains(r#"src="../../outside.png""#), "{html}");
        // The list at the end names the rewritten images, decoded, and no
        // others.
        assert!(
            html.ends_with(
                "id=\"adoc-image-files\">[\"images/block.png\",\"images/my pic.png\",\"images/inline.png\"]</script>\n"
            ),
            "{html}"
        );
    }

    #[tokio::test]
    async fn test_images_follow_imagesdir_relative_and_absolute() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let book = root.join("book/book.adoc");
        std::fs::create_dir_all(root.join("book")).unwrap();
        let relative = ":imagesdir: ../pics\n\nimage::a.png[]\n";
        let html = convert_with_root(&root, book.clone(), relative).await;
        assert!(html.contains(r#"src="files/pics/a.png""#), "{html}");
        let absolute = format!(":imagesdir: {}/abs\n\nimage::b.png[]\n", root.display());
        let html = convert_with_root(&root, book, &absolute).await;
        assert!(html.contains(r#"src="files/abs/b.png""#), "{html}");
    }

    #[tokio::test]
    async fn test_tilde_image_targets_are_plain_relative_paths() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let text = "image::~draft.png[One]\n\nimage::~/home.png[Two]\n\nimage::~nosuchuser_x/a.png[Three]\n";
        let html = convert_with_root(&root, root.join("doc.adoc"), text).await;
        assert!(html.contains(r#"src="files/~draft.png""#), "{html}");
        assert!(html.contains(r#"src="files/~/home.png""#), "{html}");
        assert!(
            html.contains(r#"src="files/~nosuchuser_x/a.png""#),
            "{html}"
        );
    }

    #[tokio::test]
    async fn test_non_ascii_text_with_percent_escapes_does_not_abort_the_conversion() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let text = "image::Bild-\u{e4}%C3%A4.png[Mixed]\n\nimage::ok.png[Ok]\n";
        let html = convert_with_root(&root, root.join("doc.adoc"), text).await;
        assert!(html.contains(r#"src="files/ok.png""#), "{html}");
        assert!(html.contains("Mixed"), "{html}");
    }

    #[tokio::test]
    async fn test_a_drive_letter_is_not_a_url_scheme() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        // On Linux `C:/x` is a relative folder below the base directory, so a
        // rewrite shows that the drive letter was taken as a path.
        let text = ":imagesdir: C:/x\n\nimage::img.png[Drive]\n";
        let html = convert_with_root(&root, root.join("doc.adoc"), text).await;
        assert!(html.contains(r#"src="files/C%3A/x/img.png""#), "{html}");
        // A two-letter scheme still is a URL.
        let html =
            convert_with_root(&root, root.join("doc.adoc"), "image::ab://x/y.png[Url]\n").await;
        assert!(html.contains(r#"src="ab://x/y.png""#), "{html}");
    }

    #[tokio::test]
    async fn test_without_a_root_image_urls_stay_as_they_are() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("doc.adoc");
        let html = AsciidoctorConverter::new()
            .unwrap()
            .convert(&ConvertRequest {
                file,
                text: "image::images/a.png[]\n".to_owned(),
                attributes: Vec::new(),
                overlay: Vec::new(),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        assert!(html.contains(r#"src="images/a.png""#), "{html}");
    }

    /// A chapter tree where the overlay replaces what is on disk.
    fn write_book(dir: &Path) {
        std::fs::create_dir_all(dir.join("chapters/sub")).unwrap();
        let files = [
            (
                "book.adoc",
                "= Book\n\ninclude::chapters/one.adoc[leveloffset=+1]\n\n\
                 include::chapters/two.adoc[tag=keep]\n\n\
                 include::chapters/three.adoc[lines=2..3]\n",
            ),
            (
                "chapters/one.adoc",
                "= One\n\ndisk text\n\ninclude::sub/inner.adoc[]\n",
            ),
            ("chapters/sub/inner.adoc", "disk inner\n"),
            (
                "chapters/two.adoc",
                "// tag::keep[]\ndisk kept\n// end::keep[]\n\ndisk dropped\n",
            ),
            ("chapters/three.adoc", "disk l1\n\ndisk l3\n\ndisk l5\n"),
        ];
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    fn overlay_of(dir: &Path, entries: &[(&str, &str)]) -> Vec<(PathBuf, String)> {
        entries
            .iter()
            .map(|(name, text)| (dir.join(name), (*text).to_owned()))
            .collect()
    }

    #[tokio::test]
    async fn test_overlay_replaces_included_files_and_keeps_include_semantics() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        write_book(&dir);
        let file = dir.join("book.adoc");
        let overlay = overlay_of(
            &dir,
            &[
                // The nested include is relative to this file's folder.
                (
                    "chapters/one.adoc",
                    "= One\n\nunsaved text\n\ninclude::sub/inner.adoc[]\n",
                ),
                ("chapters/sub/inner.adoc", "unsaved inner\n"),
                (
                    "chapters/two.adoc",
                    "// tag::keep[]\nunsaved kept\n// end::keep[]\n\nunsaved dropped\n",
                ),
                (
                    "chapters/three.adoc",
                    "unsaved l1\n\nunsaved l3\n\nunsaved l5\n",
                ),
            ],
        );
        let converter = AsciidoctorConverter::new().unwrap();
        let html = converter
            .convert(&ConvertRequest {
                text: std::fs::read_to_string(&file).unwrap(),
                file,
                attributes: Vec::new(),
                overlay,
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        assert!(!html.contains("disk"), "{html}");
        assert!(html.contains("unsaved text"), "{html}");
        assert!(html.contains("unsaved inner"), "{html}");
        // leveloffset=+1 turns the chapter title into a section title.
        assert!(html.contains("<h2"), "{html}");
        assert!(html.contains("unsaved kept"), "{html}");
        assert!(!html.contains("unsaved dropped"), "{html}");
        // lines=2..3 selects the blank line and the third line.
        assert!(html.contains("unsaved l3"), "{html}");
        assert!(!html.contains("unsaved l1"), "{html}");
        assert!(!html.contains("unsaved l5"), "{html}");
    }

    #[tokio::test]
    async fn test_overlay_file_that_is_not_on_disk_can_be_included() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let converter = AsciidoctorConverter::new().unwrap();
        let html = converter
            .convert(&ConvertRequest {
                file: dir.join("book.adoc"),
                text: "= Book\n\ninclude::fresh.adoc[]\n".to_owned(),
                attributes: Vec::new(),
                overlay: overlay_of(&dir, &[("fresh.adoc", "only in the buffer\n")]),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        assert!(html.contains("only in the buffer"), "{html}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_overlay_matches_an_include_through_a_symlinked_folder() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        std::fs::create_dir(dir.join("real")).unwrap();
        std::fs::write(dir.join("real/ch.adoc"), "disk text\n").unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("shared")).unwrap();
        let converter = AsciidoctorConverter::new().unwrap();
        // The LSP keys the overlay by the canonical path.
        let html = converter
            .convert(&ConvertRequest {
                file: dir.join("book.adoc"),
                text: "= Book\n\ninclude::shared/ch.adoc[]\n".to_owned(),
                attributes: Vec::new(),
                overlay: overlay_of(&dir, &[("real/ch.adoc", "unsaved text\n")]),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        assert!(html.contains("unsaved text"), "{html}");
        // The file table names the canonical path too.
        assert!(
            html.contains(&dir.join("real/ch.adoc").display().to_string()),
            "{html}"
        );
    }

    #[tokio::test]
    async fn test_without_overlay_includes_come_from_disk() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        write_book(&dir);
        let file = dir.join("book.adoc");
        let converter = AsciidoctorConverter::new().unwrap();
        let html = converter
            .convert(&ConvertRequest {
                text: std::fs::read_to_string(&file).unwrap(),
                file,
                attributes: Vec::new(),
                overlay: Vec::new(),
                toc: None,
                deck: DeckInstruction::default(),
            })
            .await
            .unwrap();
        assert!(html.contains("disk text"), "{html}");
        assert!(html.contains("disk inner"), "{html}");
    }

    #[cfg(unix)]
    #[test]
    fn test_overlay_file_is_private_and_removed_on_drop() {
        use std::os::unix::fs::PermissionsExt;
        let overlay = overlay_file(&[(PathBuf::from("/a.adoc"), "x".to_owned())]).unwrap();
        let dir = overlay.dir.clone();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&overlay.file), 0o600);
        let json = std::fs::read_to_string(&overlay.file).unwrap();
        assert_eq!(json, r#"{"/a.adoc":"x"}"#);
        drop(overlay);
        assert!(!dir.exists());
    }
    fn render_error(file: Option<&str>, line: Option<usize>, message: &str) -> RenderError {
        RenderError {
            file: file.map(str::to_owned),
            line,
            message: message.to_owned(),
        }
    }

    #[test]
    fn test_render_errors_are_read_from_the_log_lines_of_the_gem() {
        let stderr = "asciidoctor: ERROR: sections/login.adoc: line 4: Failed to generate image: \
                      d2 failed: bad source\n\n";
        assert_eq!(
            parse_render_errors(stderr),
            [render_error(
                Some("sections/login.adoc"),
                Some(4),
                "Failed to generate image: d2 failed: bad source"
            )]
        );
    }

    #[test]
    fn test_a_render_error_runs_on_over_the_following_lines() {
        let stderr = "asciidoctor: ERROR: a.adoc: line 9: Failed to generate image: d2 failed:\n\
                      err: unexpected token\n  at line 3\n\nasciidoctor: ERROR: b.adoc: line 2: \
                      Failed to generate image: second\n";
        assert_eq!(
            parse_render_errors(stderr),
            [
                render_error(
                    Some("a.adoc"),
                    Some(9),
                    "Failed to generate image: d2 failed:\nerr: unexpected token\n  at line 3"
                ),
                render_error(Some("b.adoc"), Some(2), "Failed to generate image: second"),
            ]
        );
    }

    #[test]
    fn test_a_render_error_without_a_location_has_none() {
        let stderr = "asciidoctor: ERROR: Failed to generate image: no tool\n";
        assert_eq!(
            parse_render_errors(stderr),
            [render_error(
                None,
                None,
                "Failed to generate image: no tool"
            )]
        );
    }

    #[test]
    fn test_other_log_lines_are_not_render_errors() {
        let stderr = "asciidoctor: WARNING: a.adoc: line 3: section title out of sequence\n\
                      asciidoctor: ERROR: a.adoc: line 5: include file not found: x\n";
        assert!(parse_render_errors(stderr).is_empty());
    }

    #[tokio::test]
    async fn test_a_failing_diagram_leaves_a_render_error_at_its_block() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let (_, converter) = convert_diagram_doc_in(tmp.path(), "failing.adoc", true).await;
        let file = tmp.path().canonicalize().unwrap().join("failing.adoc");
        let errors = converter.take_render_errors(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].file.as_deref(), Some("failing.adoc"));
        assert_eq!(errors[0].line, Some(5));
        assert!(
            errors[0].message.contains("fake-d2 refuses this source"),
            "{errors:?}"
        );
        assert!(converter.take_render_errors(&file).is_empty(), "taken once");
    }

    #[tokio::test]
    async fn test_a_failing_inline_diagram_leaves_a_render_error_at_its_paragraph() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let (_, converter) = convert_diagram_doc_in(tmp.path(), "failing_inline.adoc", true).await;
        let file = tmp
            .path()
            .canonicalize()
            .unwrap()
            .join("failing_inline.adoc");
        let errors = converter.take_render_errors(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].line, Some(4), "{errors:?}");
        assert!(
            errors[0].message.contains("fake-d2 refuses this source"),
            "{errors:?}"
        );
    }

    #[tokio::test]
    async fn test_a_missing_diagram_file_is_a_render_error_and_the_rest_converts() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let (html, converter) = convert_diagram_doc_in(tmp.path(), "missing_file.adoc", true).await;
        assert!(html.contains("before the macro"), "{html}");
        assert!(html.contains("stays in its paragraph"), "{html}");
        assert!(html.contains("after the macro"), "{html}");
        assert!(html.contains("Failed to generate image"), "{html}");
        let file = tmp.path().canonicalize().unwrap().join("missing_file.adoc");
        let errors = converter.take_render_errors(&file);
        let lines: Vec<_> = errors.iter().map(|error| error.line).collect();
        assert_eq!(lines, [Some(6), Some(8)], "{errors:?}");
        assert!(errors[0].message.contains("missing.d2"), "{errors:?}");
        assert!(errors[1].message.contains("file.d2"), "{errors:?}");
    }

    #[tokio::test]
    async fn test_a_successful_run_leaves_no_render_error() {
        if !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let (_, converter) = convert_diagram_doc_in(tmp.path(), "image.adoc", true).await;
        let file = tmp.path().canonicalize().unwrap().join("image.adoc");
        assert!(converter.take_render_errors(&file).is_empty());
    }

    fn revealjs_available() -> bool {
        crate::test_support::gem_available("asciidoctor-revealjs")
    }

    /// The request for `deck.adoc` of the `deck_slides` fixture in `root`.
    fn deck_request(root: &Path, deck: DeckInstruction) -> ConvertRequest {
        let file = root.join("deck.adoc");
        ConvertRequest {
            text: std::fs::read_to_string(&file).unwrap(),
            file,
            attributes: Vec::new(),
            overlay: Vec::new(),
            toc: None,
            deck,
        }
    }

    /// The outcome of one run of `converter` on `request`, through the worker.
    async fn outcome_of<C: Convert>(converter: C, request: ConvertRequest) -> ConvertOutcome {
        let (handle, mut outcomes) = spawn(converter, Duration::from_millis(1));
        handle.request(request);
        tokio::time::timeout(Duration::from_secs(30), outcomes.recv())
            .await
            .unwrap()
            .unwrap()
    }

    /// A deck converter for `root`, with the revealjs gem enabled.
    async fn deck_converter(root: &Path) -> AsciidoctorConverter {
        let mut converter = AsciidoctorConverter::new()
            .unwrap()
            .with_root(root.to_owned());
        assert!(converter.enable_gems(false).await.unwrap().decks);
        converter
    }

    const DETECTED: DeckInstruction = DeckInstruction { detected: true };

    #[tokio::test]
    async fn test_a_detected_deck_renders_as_a_standalone_reveal_js_page() {
        if !revealjs_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("deck_slides");
        let root = tmp.path().canonicalize().unwrap();
        let converter = deck_converter(&root).await;
        let outcome = outcome_of(converter, deck_request(&root, DETECTED)).await;
        assert!(outcome.deck);
        assert_eq!(outcome.notice, None);
        let html = outcome.result.unwrap();
        // Standalone: the page shell with reveal.js and its initialisation,
        // which `-s` would drop.
        assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
        assert!(
            html.contains(r#"<div class="reveal"><div class="slides">"#),
            "{html}"
        );
        assert!(html.contains("Reveal.initialize"), "{html}");
        // The theme from the included header, in `revealjsdir`.
        assert!(html.contains("assets/0/dist/theme/white.css"), "{html}");
        assert!(html.contains(r#"<aside class="notes">"#), "{html}");
        assert!(html.contains(r#"<li class="fragment">"#), "{html}");
    }

    #[tokio::test]
    async fn test_deck_slides_carry_their_source_lines() {
        if !revealjs_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("deck_slides");
        let root = tmp.path().canonicalize().unwrap();
        let converter = deck_converter(&root).await;
        let html = outcome_of(converter, deck_request(&root, DETECTED))
            .await
            .result
            .unwrap();
        assert!(
            html.contains(r#"<section id="_first" class="data-line-4">"#),
            "{html}"
        );
        assert!(
            html.contains(r#"<section id="_second" class="data-line-18">"#),
            "{html}"
        );
        // The vertical slide below `Second`.
        assert!(
            html.contains(r#"<section id="_second_down" class="data-line-22">"#),
            "{html}"
        );
        // A slide from an included file, with its file table index.
        assert!(
            html.contains(r#"<section id="_third" class="data-src-0 data-line-1">"#),
            "{html}"
        );
        assert!(html.contains("paragraph data-line-6"), "{html}");
    }

    #[tokio::test]
    async fn test_deck_list_items_carry_their_source_lines_in_their_text() {
        if !revealjs_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("deck_slides");
        let root = tmp.path().canonicalize().unwrap();
        let converter = deck_converter(&root).await;
        let html = outcome_of(converter, deck_request(&root, DETECTED))
            .await
            .result
            .unwrap();
        // The converter writes no role on `<li>`: each `%step` item of
        // lines 9 to 11 carries its line in an empty span instead.
        for (line, text) in [(9, "one"), (10, "two"), (11, "three")] {
            let item = format!(
                r#"<li class="fragment"><p><span class="data-line-{line}"></span>{text}</p>"#
            );
            assert!(html.contains(&item), "{item} in {html}");
        }
    }

    #[tokio::test]
    async fn test_the_tables_of_the_extension_follow_a_standalone_deck() {
        if !revealjs_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("deck_slides");
        let root = tmp.path().canonicalize().unwrap();
        let converter = deck_converter(&root).await;
        let mut request = deck_request(&root, DETECTED);
        request.toc = Some(TocInstruction {
            mode: TocMode::Auto,
            previous: None,
        });
        let html = outcome_of(converter, request).await.result.unwrap();
        let script = |id: &str| {
            let open = format!(r#"<script type="application/json" id="{id}">"#);
            let start = html.find(&open).unwrap_or_else(|| panic!("{id}: {html}")) + open.len();
            let end = start + html[start..].find("</script>").unwrap();
            serde_json::from_str::<serde_json::Value>(&html[start..end]).unwrap()
        };
        assert_eq!(
            script("adoc-source-files"),
            serde_json::json!([
                root.join("slides/more.adoc").display().to_string(),
                root.join("header.adoc").display().to_string(),
            ])
        );
        // The header include renders no block, so it comes last.
        assert_eq!(
            script("adoc-source-includes"),
            serde_json::json!([
                {"parent": null, "line": 2, "file": 1},
                {"parent": null, "line": 26, "file": 0},
            ])
        );
        assert_eq!(page_title(&html), "Deck Title");
        assert_eq!(
            toc_report(&html),
            serde_json::json!({"position": "off", "docToc": null})
        );
        assert!(html.contains(r#"src="files/images/pic.png""#), "{html}");
        // Still last, where the server looks for it.
        assert!(
            html.ends_with(
                "<script type=\"application/json\" id=\"adoc-image-files\">[\"images/pic.png\"]</script>\n"
            ),
            "{html}"
        );
    }

    #[tokio::test]
    async fn test_a_deck_without_its_reveal_js_copy_loads_reveal_js_from_the_cdn() {
        if !revealjs_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("deck_assets");
        let outer = tmp.path().canonicalize().unwrap();
        std::fs::remove_dir_all(outer.join("reveal.js")).unwrap();
        let html = deck_assets_outcome(&outer, DETECTED).await.result.unwrap();
        let cdn = "https://cdn.jsdelivr.net/npm/reveal.js@6.0.2";
        assert!(
            html.contains(&format!(r#"<script src="{cdn}/dist/reveal.js"></script>"#)),
            "{html}"
        );
        assert!(!html.contains("assets/0/dist"), "{html}");
        // The page says why, naming the folder the deck asked for.
        let notice = html
            .split(r#"<script type="application/json" id="adoc-deck-notice">"#)
            .nth(1)
            .and_then(|rest| rest.split("</script>").next())
            .unwrap();
        let notice: String = serde_json::from_str(notice).unwrap();
        assert!(
            notice.contains(&outer.join("reveal.js").display().to_string()),
            "{notice}"
        );
        assert!(notice.contains("revealjsdir"), "{notice}");
        // The remaining assets keep their indices' order without reveal.js.
        assert!(html.contains(r#"href="assets/0/custom.css""#), "{html}");
    }

    /// The outcome of `deck.adoc` of the `deck_assets` fixture in `outer`,
    /// whose workspace root is `outer/ws`, converted as `deck` says.
    async fn deck_assets_outcome(outer: &Path, deck: DeckInstruction) -> ConvertOutcome {
        let root = outer.join("ws");
        outcome_of(deck_converter(&root).await, deck_request(&root, deck)).await
    }

    #[tokio::test]
    async fn test_a_deck_links_its_assets_through_the_server_and_lists_them() {
        if !revealjs_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("deck_assets");
        let outer = tmp.path().canonicalize().unwrap();
        let html = deck_assets_outcome(&outer, DETECTED).await.result.unwrap();
        for rewritten in [
            r#"<link rel="stylesheet" href="assets/0/dist/reset.css">"#,
            r#"<link rel="stylesheet" href="assets/0/dist/reveal.css">"#,
            r#"<link rel="stylesheet" href="assets/0/dist/theme/white.css" id="theme">"#,
            r#"<script src="assets/0/dist/reveal.js"></script>"#,
            r#"<script src="assets/0/dist/plugin/notes.js"></script>"#,
            // `customcss` is its own entry, though `docinfodir` holds it.
            r#"<link rel="stylesheet" href="assets/1/custom.css">"#,
            // From the docinfo.
            r#"<link rel="stylesheet" href="assets/2/extra.css">"#,
            r#"<script src="assets/2/deck.js"></script>"#,
            // An image outside the root but in an asset folder.
            r#"<img src="assets/0/dist/logo.png" alt="Logo">"#,
            // Below the root, the way images go.
            r#"<section id="_background" class="data-line-9" data-background-image="files/images/bg.png">"#,
            r#"<section id="_video" class="data-line-14" data-background-video="files/media/clip.mp4">"#,
            r#"<video src="files/media/clip.mp4""#,
            // Outside the root and every asset: as written.
            r#"<a href="../secret.txt">Secret</a>"#,
        ] {
            assert!(html.contains(rewritten), "{rewritten}: {html}");
        }
        let assets = serde_json::to_string(&[
            outer.join("reveal.js"),
            outer.join("theme/custom.css"),
            outer.join("theme"),
        ])
        .unwrap();
        assert!(
            html.ends_with(&format!(
                "<script type=\"application/json\" id=\"adoc-deck-assets\">{assets}</script>\n\
                 <script type=\"application/json\" id=\"adoc-image-files\">\
                 [\"images/bg.png\",\"media/clip.mp4\"]</script>\n"
            )),
            "{html}"
        );
    }

    #[tokio::test]
    async fn test_the_page_of_a_document_names_no_deck_assets() {
        if !revealjs_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("deck_assets");
        let outer = tmp.path().canonicalize().unwrap();
        let html = deck_assets_outcome(&outer, DeckInstruction::default())
            .await
            .result
            .unwrap();
        assert!(!html.contains("adoc-deck-assets"), "{html}");
        assert!(!html.contains("assets/"), "{html}");
        assert!(html.contains(r#"<a href="../secret.txt">"#), "{html}");
        assert!(!html.contains("files/media"), "{html}");
    }

    #[tokio::test]
    async fn test_a_deck_renders_its_diagrams() {
        if !revealjs_available() || !diagrams_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("diagram_blocks");
        let root = tmp.path().canonicalize().unwrap();
        let mut converter = deck_converter(&root).await;
        assert!(converter.enable_gems(true).await.unwrap().diagrams);
        let file = root.join("image.adoc");
        let request = ConvertRequest {
            text: std::fs::read_to_string(&file).unwrap(),
            file,
            attributes: Vec::new(),
            overlay: Vec::new(),
            toc: None,
            deck: DETECTED,
        };
        let outcome = outcome_of(converter, request).await;
        assert!(outcome.deck);
        let html = outcome.result.unwrap();
        assert!(html.contains("Reveal.initialize"), "{html}");
        assert!(html.contains(r#"src="files/flow.svg?v="#), "{html}");
        assert!(
            html.contains(r#"id="adoc-generated-images">["flow.svg"]"#),
            "{html}"
        );
        assert!(!html.contains("adoc-lsp-generated"), "{html}");
    }

    #[tokio::test]
    async fn test_a_document_that_is_no_deck_renders_as_a_page() {
        if !revealjs_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("deck_slides");
        let root = tmp.path().canonicalize().unwrap();
        let outcome = outcome_of(
            deck_converter(&root).await,
            deck_request(&root, DeckInstruction::default()),
        )
        .await;
        assert!(!outcome.deck);
        assert_eq!(outcome.notice, None);
        let html = outcome.result.unwrap();
        // Embedded html5, as for any document.
        assert!(!html.contains("<!DOCTYPE"), "{html}");
        assert!(!html.contains("Reveal"), "{html}");
        assert!(
            html.contains(r#"<div class="sect1 data-line-4">"#),
            "{html}"
        );
        // List item markers belong to the deck only.
        assert!(!html.contains("<span class=\"data-line-"), "{html}");
    }

    #[tokio::test]
    async fn test_without_the_revealjs_gem_a_deck_falls_back_to_the_page_with_a_notice() {
        if !asciidoctor_available() {
            return;
        }
        let tmp = crate::test_support::fixture_copy("deck_slides");
        // Behaves like Asciidoctor on a machine without the gem.
        let program = tmp.path().join("asciidoctor-without-gem");
        std::fs::write(
            &program,
            "#!/bin/bash\nfor arg in \"$@\"; do\n  [ \"$arg\" = asciidoctor-revealjs ] && exit 1\ndone\nexec asciidoctor \"$@\"\n",
        )
        .unwrap();
        std::fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut converter = AsciidoctorConverter::with_program(program.to_str().unwrap())
            .unwrap()
            .with_root(root.clone());
        assert!(!converter.enable_gems(false).await.unwrap().decks);
        let outcome = outcome_of(converter, deck_request(&root, DETECTED)).await;
        assert!(!outcome.deck);
        let notice = outcome.notice.unwrap();
        assert!(notice.contains("asciidoctor-revealjs"), "{notice}");
        let html = outcome.result.unwrap();
        assert!(
            html.contains(r#"<div class="sect1 data-line-4">"#),
            "{html}"
        );
    }

    #[tokio::test]
    async fn test_enable_gems_enables_what_loads_and_only_wanted_diagrams() {
        if !revealjs_available() || !crate::test_support::gem_available("asciidoctor-diagram") {
            return;
        }
        let mut converter = AsciidoctorConverter::new().unwrap();
        let loaded = converter.enable_gems(true).await.unwrap();
        assert_eq!(
            loaded,
            GemsLoaded {
                diagrams: true,
                decks: true
            }
        );
        assert!(converter.diagrams.is_some());
        assert!(converter.renders_decks());
        let mut converter = AsciidoctorConverter::new().unwrap();
        let loaded = converter.enable_gems(false).await.unwrap();
        assert!(!loaded.diagrams);
        assert!(converter.diagrams.is_none());
        assert!(converter.renders_decks());
    }
}
