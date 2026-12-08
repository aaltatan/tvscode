//! Language server client: one process per server and folder, started on demand for the open
//! documents of its languages.
//!
//! The UI thread never touches a pipe. Messages go to a writer thread through a channel, and a
//! reader thread posts what the server sends as `Msg::Lsp`. A server that is slow, stuck or
//! dead only delays its own answers.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use std::{env, thread};

use editor_core::Rope;
use editor_core::editor::Marker;
use editor_core::lsp::{self, Diagnostic, Encoding, Pending, Position};
use serde_json::{Value, json};

use crate::app::{App, Msg};
use crate::tabs::DocId;

pub type ServerId = usize;

/// Larger files are not sent to servers, as VS Code does not sync them to extensions.
const MAX_SYNC_BYTES: usize = 50 * 1024 * 1024;

/// A server that crashes this often within the window is not restarted, as in VS Code's client.
const MAX_CRASHES: usize = 5;

const CRASH_WINDOW: Duration = Duration::from_secs(180);

/// The settings key for configuring servers.
pub const SETTING: &str = "tvscode.languageServers";

/// What runs a language's server: the first program found on `PATH`, with its arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub candidates: Vec<(String, Vec<String>)>,
    pub init: Value,
    pub settings: Value,
    /// Set in `settings.json`, so a missing program is reported.
    pub configured: bool,
}

impl Spec {
    /// Servers are shared by the languages and folder they serve: C and C++ use one clangd.
    fn key(&self) -> String {
        format!("{:?}", self.candidates)
    }
}

/// The built-in servers, used when installed.
fn default_candidates(language: &str) -> Option<Vec<(&'static str, &'static [&'static str])>> {
    Some(match language {
        "rust" => vec![("rust-analyzer", &[])],
        "go" => vec![("gopls", &[])],
        "c" | "cpp" => vec![("clangd", &[])],
        "python" => vec![("pyright-langserver", &["--stdio"]), ("pylsp", &[])],
        "javascript" | "javascriptreact" | "typescript" | "typescriptreact" => {
            vec![("typescript-language-server", &["--stdio"])]
        }
        _ => return None,
    })
}

/// The server for `language`: from `tvscode.languageServers`, else the built-in one. `false` or
/// `null` there turns a language's server off.
pub fn spec_for(settings: &editor_core::settings::Settings, language: &str) -> Option<Spec> {
    let configured = settings
        .get(SETTING, language)
        .and_then(|v| v.get(language))
        .cloned();

    match configured {
        Some(Value::Object(o)) => {
            let command = o.get("command")?.as_str()?.to_string();

            let args = o
                .get("args")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();

            Some(Spec {
                candidates: vec![(command, args)],
                init: o
                    .get("initializationOptions")
                    .cloned()
                    .unwrap_or(Value::Null),
                settings: o.get("settings").cloned().unwrap_or(Value::Null),
                configured: true,
            })
        }
        Some(_) => None,
        None => Some(Spec {
            candidates: default_candidates(language)?
                .into_iter()
                .map(|(c, a)| (c.to_string(), a.iter().map(|s| s.to_string()).collect()))
                .collect(),
            init: Value::Null,
            settings: Value::Null,
            configured: false,
        }),
    }
}

/// A message for the writer thread to serialise and send.
pub enum Outgoing {
    Json(Value),
    /// `didOpen`, or a full-text `didChange`: the text is turned into a string off the UI thread.
    Text {
        open: bool,
        uri: String,
        language: &'static str,
        version: i32,
        text: Rope,
    },
}

impl Outgoing {
    pub fn into_json(self) -> Value {
        match self {
            Outgoing::Json(v) => v,
            Outgoing::Text {
                open: true,
                uri,
                language,
                version,
                text,
            } => json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": { "textDocument": {
                    "uri": uri, "languageId": language, "version": version, "text": text.to_string(),
                } },
            }),
            Outgoing::Text {
                uri, version, text, ..
            } => json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": uri, "version": version },
                    "contentChanges": [{ "text": text.to_string() }],
                },
            }),
        }
    }
}

/// What a server's threads report.
pub enum Event {
    Message(Value),
    /// The process ended, or could not start.
    Exited(Result<(), String>),
}

/// Starts a server and moves its messages until it exits. Runs as a job.
pub struct Launch {
    pub server: ServerId,
    pub generation: u64,
    pub candidates: Vec<(String, Vec<String>)>,
    pub root: Option<PathBuf>,
    pub rx: Receiver<Outgoing>,
}

impl Launch {
    pub fn run(self, partial: &(dyn Fn(Msg) + Sync)) -> Msg {
        let (server, generation) = (self.server, self.generation);

        Msg::Lsp {
            server,
            generation,
            event: Event::Exited(self.pump(partial)),
        }
    }

    fn pump(self, partial: &(dyn Fn(Msg) + Sync)) -> Result<(), String> {
        let Some((program, args)) = self
            .candidates
            .iter()
            .find_map(|(c, a)| find_program(c).map(|p| (p, a)))
        else {
            let names: Vec<&str> = self.candidates.iter().map(|(c, _)| c.as_str()).collect();

            return Err(format!("{} not found", names.join(" or ")));
        };

        let mut command = Command::new(&program);

        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        if let Some(root) = &self.root {
            command.current_dir(root);
        }

        let mut child = command.spawn().map_err(|e| e.to_string())?;

        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();

            return Err("no pipes to the server".into());
        };

        let dead = AtomicBool::new(false);

        let (server, generation) = (self.server, self.generation);

        thread::scope(|s| {
            s.spawn(|| {
                let mut reader = BufReader::new(stdout);

                while let Ok(Some(msg)) = lsp::read_message(&mut reader) {
                    partial(Msg::Lsp {
                        server,
                        generation,
                        event: Event::Message(msg),
                    });
                }

                dead.store(true, Ordering::SeqCst);
            });

            let mut writer = BufWriter::new(stdin);

            while !dead.load(Ordering::SeqCst) {
                match self.rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(out) => {
                        if lsp::write_message(&mut writer, &out.into_json()).is_err() {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }

            // Closing stdin asks the server to stop; give it a moment, then end it.
            drop(writer);

            let until = Instant::now() + Duration::from_secs(2);

            while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
                thread::sleep(Duration::from_millis(50));
            }

            let _ = child.kill();

            let _ = child.wait();
        });

        Ok(())
    }
}

/// The full path of `name` on `PATH`, trying Windows' executable extensions.
fn find_program(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);

    if path.components().count() > 1 {
        return path.is_file().then(|| path.to_path_buf());
    }

    let exts: Vec<String> = if cfg!(windows) && path.extension().is_none() {
        env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .map(str::to_string)
            .collect()
    } else {
        vec![String::new()]
    };

    let dirs = env::var_os("PATH")?;

    env::split_paths(&dirs).find_map(|dir| {
        exts.iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|p| p.is_file())
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Starting,
    Ready,
    Stopping,
    Stopped,
}

pub struct Server {
    /// The program, for messages.
    pub name: String,
    key: String,
    pub root: Option<PathBuf>,
    spec: Spec,
    tx: Sender<Outgoing>,
    generation: u64,
    pub state: State,
    pub capabilities: Value,
    pub encoding: Encoding,
    crashes: Vec<Instant>,
    /// Work in progress, by token: what the server says it is doing.
    pub progress: BTreeMap<String, String>,
}

impl Server {
    fn send(&self, msg: Value) {
        let _ = self.tx.send(Outgoing::Json(msg));
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    /// Whether the server offers `capability`, e.g. `hoverProvider`.
    pub fn has(&self, capability: &str) -> bool {
        match &self.capabilities[capability] {
            Value::Bool(b) => *b,
            Value::Null => false,
            _ => true,
        }
    }

    /// `textDocumentSync` kind: 0 none, 1 full text, 2 incremental.
    fn sync_kind(&self) -> u64 {
        let sync = &self.capabilities["textDocumentSync"];

        sync.as_u64()
            .or_else(|| sync["change"].as_u64())
            .unwrap_or(0)
    }
}

/// A document open in a server.
pub struct Attached {
    pub server: ServerId,
    pub language: &'static str,
    pub path: PathBuf,
    pub version: i32,
}

/// Why a request was sent, to handle its answer.
pub enum Request {
    Initialize,
    Shutdown,
    Completion {
        doc: DocId,
        /// Where the word being completed starts.
        start: usize,
    },
    ResolveCompletion {
        doc: DocId,
        version: u64,
    },
    Hover {
        doc: DocId,
        version: u64,
        pos: usize,
    },
    Signature {
        doc: DocId,
        version: u64,
    },
    /// Definition and its kin: jump to one location, or list several.
    Locations {
        doc: DocId,
        title: &'static str,
    },
    References {
        doc: DocId,
    },
    PrepareRename {
        doc: DocId,
        version: u64,
        pos: usize,
    },
    Rename,
    CodeActions {
        doc: DocId,
        version: u64,
        auto: bool,
    },
    ResolveAction,
    Format {
        doc: DocId,
        version: u64,
    },
    Symbols {
        generation: u64,
    },
    /// Answers nobody waits for, e.g. `workspace/executeCommand`.
    Other,
}

#[derive(Default)]
pub struct Lsp {
    pub servers: Vec<Server>,
    next_id: i64,
    pub(crate) pending: HashMap<i64, (ServerId, Request)>,
    /// Published diagnostics by file and server.
    pub diagnostics: BTreeMap<PathBuf, BTreeMap<ServerId, Vec<Diagnostic>>>,
    pub attached: HashMap<DocId, Attached>,
    /// Documents with no server, and what they were checked as.
    skipped: HashMap<DocId, (&'static str, Option<PathBuf>)>,
}

impl Lsp {
    /// A file's diagnostics from every server, in a stable order: the order markers index into.
    pub fn file_diagnostics(&self, path: &Path) -> Vec<&Diagnostic> {
        self.diagnostics
            .get(path)
            .map(|by_server| by_server.values().flatten().collect())
            .unwrap_or_default()
    }

    /// Sends a request; its answer comes back to `App::lsp_response` with `purpose`.
    pub fn request(&mut self, server: ServerId, method: &str, params: Value, purpose: Request) {
        let Some(s) = self.servers.get(server) else {
            return;
        };

        self.next_id += 1;

        let id = self.next_id;

        s.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));

        self.pending.insert(id, (server, purpose));
    }

    pub fn notify(&self, server: ServerId, method: &str, params: Value) {
        if let Some(s) = self.servers.get(server) {
            s.notify(method, params);
        }
    }

    /// The ready server a document is open in.
    pub fn server_of(&self, doc: DocId) -> Option<(ServerId, &Server)> {
        let id = self.attached.get(&doc)?.server;

        let server = self.servers.get(id)?;

        (server.state == State::Ready).then_some((id, server))
    }

    /// Forgets that documents were checked, e.g. after the settings changed.
    pub fn recheck(&mut self) {
        self.skipped.clear();
    }

    /// Drops answers still awaited from a server, e.g. when it dies.
    fn forget(&mut self, server: ServerId) {
        self.pending.retain(|_, (s, _)| *s != server);
    }
}

fn initialize_params(root: Option<&Path>, spec: &Spec) -> Value {
    let root_uri = root.map(lsp::path_to_uri);

    let folders = root.map(|r| {
        json!([{
            "uri": lsp::path_to_uri(r),
            "name": r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        }])
    });

    json!({
        "processId": std::process::id(),
        "clientInfo": { "name": "tvscode", "version": env!("CARGO_PKG_VERSION") },
        "rootUri": root_uri,
        "rootPath": root.map(|r| r.to_string_lossy().into_owned()),
        "workspaceFolders": folders,
        "initializationOptions": spec.init,
        "capabilities": {
            "general": { "positionEncodings": ["utf-8", "utf-16"] },
            "workspace": {
                "configuration": true,
                "workspaceFolders": true,
                "applyEdit": true,
                "workspaceEdit": { "documentChanges": true },
                "symbol": {},
                "didChangeConfiguration": {},
            },
            "window": { "workDoneProgress": true, "showMessage": {} },
            "textDocument": {
                "synchronization": { "didSave": true },
                "publishDiagnostics": { "versionSupport": true },
                "completion": {
                    "completionItem": {
                        "snippetSupport": true,
                        "insertReplaceSupport": true,
                        "labelDetailsSupport": true,
                        "documentationFormat": ["plaintext", "markdown"],
                        "resolveSupport": { "properties": ["documentation", "detail", "additionalTextEdits"] },
                    },
                    "contextSupport": true,
                },
                "hover": { "contentFormat": ["plaintext", "markdown"] },
                "signatureHelp": {
                    "signatureInformation": {
                        "documentationFormat": ["plaintext", "markdown"],
                        "parameterInformation": { "labelOffsetSupport": true },
                        "activeParameterSupport": true,
                    },
                    "contextSupport": true,
                },
                "definition": { "linkSupport": true },
                "declaration": { "linkSupport": true },
                "typeDefinition": { "linkSupport": true },
                "implementation": { "linkSupport": true },
                "references": {},
                "rename": { "prepareSupport": true },
                "codeAction": {
                    "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [
                        "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                        "refactor.rewrite", "source", "source.organizeImports",
                    ] } },
                    "isPreferredSupport": true,
                    "dataSupport": true,
                    "resolveSupport": { "properties": ["edit"] },
                },
                "formatting": {},
                "rangeFormatting": {},
            },
        },
    })
}

/// A section of a server's `settings`, for `workspace/configuration`: `a.b` looks up `{a: {b}}`.
fn section(settings: &Value, name: Option<&str>) -> Value {
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return settings.clone();
    };

    name.split('.')
        .try_fold(settings, |v, key| v.get(key))
        .cloned()
        .unwrap_or(Value::Null)
}

impl App {
    /// Starts a server for `spec` in `root`. Its messages arrive once the process runs.
    fn start_server(&mut self, spec: Spec, root: Option<PathBuf>) -> ServerId {
        let id = self.lsp.servers.len();

        // `launch` gives the server its real channel.
        let (tx, _) = mpsc::channel();

        let name = spec
            .candidates
            .first()
            .map(|c| c.0.clone())
            .unwrap_or_default();

        let server = Server {
            name,
            key: spec.key(),
            root: root.clone(),
            spec,
            tx,
            generation: 0,
            state: State::Starting,
            capabilities: Value::Null,
            encoding: Encoding::Utf16,
            crashes: Vec::new(),
            progress: BTreeMap::new(),
        };

        self.lsp.servers.push(server);

        self.launch(id);

        id
    }

    /// Starts the process of server `id` and sends `initialize`, which waits in the channel until
    /// the process reads it.
    fn launch(&mut self, id: ServerId) {
        let Some(server) = self.lsp.servers.get_mut(id) else {
            return;
        };

        let (tx, rx) = mpsc::channel();

        server.tx = tx;

        server.generation += 1;

        server.state = State::Starting;

        server.capabilities = Value::Null;

        let launch = Launch {
            server: id,
            generation: server.generation,
            candidates: server.spec.candidates.clone(),
            root: server.root.clone(),
            rx,
        };

        let params = initialize_params(server.root.as_deref(), &server.spec);

        self.job(crate::app::Job::Server(launch));

        self.lsp
            .request(id, "initialize", params, Request::Initialize);
    }

    /// Keeps servers in step with the documents: opens new ones, sends edits, closes the gone.
    /// Runs after every command; costs a lookup per open document.
    pub(crate) fn lsp_update(&mut self) {
        let gone: Vec<DocId> = self
            .lsp
            .attached
            .iter()
            .filter(|(doc, a)| {
                self.docs.get(doc).is_none_or(|d| {
                    d.path.as_ref() != Some(&a.path) || d.editor.language().id != a.language
                })
            })
            .map(|(doc, _)| *doc)
            .collect();

        for doc in gone {
            self.lsp_close(doc);
        }

        self.lsp
            .skipped
            .retain(|doc, _| self.docs.contains_key(doc));

        let docs: Vec<DocId> = self.docs.keys().copied().collect();

        for doc in docs {
            if !self.lsp.attached.contains_key(&doc) {
                self.lsp_open(doc);
            }
        }

        self.lsp_flush();
    }

    /// Opens a document in its language's server, starting the server if needed.
    fn lsp_open(&mut self, doc: DocId) {
        let Some(d) = self.docs.get(&doc) else {
            return;
        };

        let language = d.editor.language().id;

        let path = d.path.clone();

        if d.loading
            || self
                .lsp
                .skipped
                .get(&doc)
                .is_some_and(|s| *s == (language, path.clone()))
        {
            return;
        }

        let too_big = d.editor.text().len_bytes() > MAX_SYNC_BYTES;

        let spec = path
            .as_ref()
            .filter(|_| !too_big)
            .and_then(|_| spec_for(&self.settings, language));

        let (Some(spec), Some(path)) = (spec, path) else {
            self.lsp.skipped.insert(doc, (language, d.path.clone()));

            return;
        };

        // The open folder when the file is in it, else the file's own folder.
        let root = self
            .explorer
            .root
            .clone()
            .filter(|r| path.starts_with(r))
            .or_else(|| path.parent().map(Path::to_path_buf));

        let key = spec.key();

        let found = self
            .lsp
            .servers
            .iter()
            .position(|s| s.key == key && s.root == root);

        let id = match found {
            Some(id) => id,
            None => self.start_server(spec, root),
        };

        let Some(server) = self.lsp.servers.get(id) else {
            return;
        };

        match server.state {
            // Opened once the server is ready.
            State::Starting => return,
            State::Stopping | State::Stopped => {
                self.lsp.skipped.insert(doc, (language, Some(path)));

                return;
            }
            State::Ready => {}
        }

        let encoding = server.encoding;

        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };

        let _ = server.tx.send(Outgoing::Text {
            open: true,
            uri: lsp::path_to_uri(&path),
            language,
            version: 1,
            text: d.editor.text().clone(),
        });

        d.editor.start_sync(encoding);

        self.lsp.attached.insert(
            doc,
            Attached {
                server: id,
                language,
                path: path.clone(),
                version: 1,
            },
        );

        self.show_markers(&path);
    }

    fn lsp_close(&mut self, doc: DocId) {
        let Some(a) = self.lsp.attached.remove(&doc) else {
            return;
        };

        if let Some(d) = self.docs.get_mut(&doc) {
            d.editor.stop_sync();
        }

        if let Some(server) = self.lsp.servers.get(a.server)
            && server.state == State::Ready
        {
            server.notify(
                "textDocument/didClose",
                json!({ "textDocument": { "uri": lsp::path_to_uri(&a.path) } }),
            );
        }
    }

    /// Sends each open document's edits since the last flush.
    pub(crate) fn lsp_flush(&mut self) {
        for (doc, a) in &mut self.lsp.attached {
            let Some(d) = self.docs.get_mut(doc) else {
                continue;
            };

            let pending = d.editor.take_sync();

            if pending == Pending::Nothing {
                continue;
            }

            let Some(server) = self.lsp.servers.get(a.server) else {
                continue;
            };

            let kind = server.sync_kind();

            if kind == 0 {
                continue;
            }

            a.version += 1;

            let uri = lsp::path_to_uri(&a.path);

            match pending {
                Pending::Changes(changes) if kind == 2 => {
                    let changes: Vec<Value> = changes.iter().map(|c| c.to_json()).collect();

                    server.notify(
                        "textDocument/didChange",
                        json!({
                            "textDocument": { "uri": uri, "version": a.version },
                            "contentChanges": changes,
                        }),
                    );
                }
                _ => {
                    let _ = server.tx.send(Outgoing::Text {
                        open: false,
                        uri,
                        language: a.language,
                        version: a.version,
                        text: d.editor.text().clone(),
                    });
                }
            }
        }
    }

    /// `textDocument/didSave`, after a save succeeded.
    pub(crate) fn lsp_saved(&mut self, doc: DocId) {
        self.lsp_flush();

        let Some(a) = self.lsp.attached.get(&doc) else {
            return;
        };

        if let Some(server) = self.lsp.servers.get(a.server) {
            let wants = &server.capabilities["textDocumentSync"]["save"];

            if !wants.is_null() && wants != &Value::Bool(false) {
                server.notify(
                    "textDocument/didSave",
                    json!({ "textDocument": { "uri": lsp::path_to_uri(&a.path) } }),
                );
            }
        }
    }

    /// Asks every server to stop, when quitting.
    pub(crate) fn lsp_shutdown(&mut self) {
        let ready: Vec<ServerId> = (0..self.lsp.servers.len())
            .filter(|&i| self.lsp.servers[i].state == State::Ready)
            .collect();

        for id in ready {
            self.lsp
                .request(id, "shutdown", Value::Null, Request::Shutdown);

            self.lsp.notify(id, "exit", Value::Null);

            self.lsp.servers[id].state = State::Stopping;
        }
    }

    /// Something a server's threads reported.
    pub(crate) fn lsp_event(&mut self, server: ServerId, generation: u64, event: Event) {
        if self
            .lsp
            .servers
            .get(server)
            .is_none_or(|s| s.generation != generation)
        {
            return;
        }

        match event {
            Event::Message(msg) => self.lsp_message(server, msg),
            Event::Exited(result) => self.lsp_exited(server, result),
        }
    }

    fn lsp_exited(&mut self, id: ServerId, result: Result<(), String>) {
        self.lsp.forget(id);

        let docs: Vec<DocId> = self
            .lsp
            .attached
            .iter()
            .filter(|(_, a)| a.server == id)
            .map(|(doc, _)| *doc)
            .collect();

        for doc in docs {
            self.lsp.attached.remove(&doc);

            if let Some(d) = self.docs.get_mut(&doc) {
                d.editor.stop_sync();
            }
        }

        // Its diagnostics would never be cleared.
        let paths: Vec<PathBuf> = self
            .lsp
            .diagnostics
            .iter_mut()
            .filter_map(|(path, by_server)| by_server.remove(&id).map(|_| path.clone()))
            .collect();

        self.lsp
            .diagnostics
            .retain(|_, by_server| !by_server.is_empty());

        for path in paths {
            self.show_markers(&path);
        }

        let Some(server) = self.lsp.servers.get_mut(id) else {
            return;
        };

        server.progress.clear();

        let was = server.state;

        server.state = State::Stopped;

        if let Err(e) = result {
            // A built-in server that is not installed is simply not used.
            if server.spec.configured {
                self.status = format!("Cannot start {}: {e}", server.name);
            }

            return;
        }

        if was == State::Stopping {
            return;
        }

        let now = Instant::now();

        server
            .crashes
            .retain(|t| now.duration_since(*t) < CRASH_WINDOW);

        server.crashes.push(now);

        if server.crashes.len() >= MAX_CRASHES {
            self.status = format!(
                "{} crashed {MAX_CRASHES} times in the last 3 minutes. It will not be restarted.",
                server.name
            );

            return;
        }

        self.status = format!("{} stopped; restarting it", server.name);

        self.launch(id);
    }

    fn lsp_message(&mut self, server: ServerId, msg: Value) {
        let method = msg["method"].as_str().map(str::to_string);

        match (method, msg.get("id").cloned()) {
            (Some(method), Some(id)) => {
                let reply = self.lsp_server_request(server, &method, &msg["params"]);

                if let Some(s) = self.lsp.servers.get(server) {
                    let mut out = json!({ "jsonrpc": "2.0", "id": id });

                    match reply {
                        Ok(result) => out["result"] = result,
                        Err((code, message)) => {
                            out["error"] = json!({ "code": code, "message": message })
                        }
                    }

                    s.send(out);
                }
            }
            (Some(method), None) => self.lsp_notification(server, &method, &msg["params"]),
            (None, Some(id)) => {
                let Some(id) = id.as_i64() else {
                    return;
                };

                let Some((from, purpose)) = self.lsp.pending.remove(&id) else {
                    return;
                };

                if let Some(error) = msg.get("error") {
                    // A request the server cancelled or gave up on is not worth a message.
                    let code = error["code"].as_i64().unwrap_or(0);

                    if !matches!(code, -32802..=-32800) && !matches!(purpose, Request::Other) {
                        let text = error["message"].as_str().unwrap_or("request failed");

                        let name = self.lsp.servers.get(from).map_or("", |s| s.name.as_str());

                        self.status = format!("{name}: {text}");
                    }

                    return;
                }

                let result = msg.get("result").cloned().unwrap_or(Value::Null);

                match purpose {
                    Request::Initialize => self.lsp_initialized(from, result),
                    purpose => self.lsp_response(from, purpose, result),
                }
            }
            (None, None) => {}
        }
    }

    fn lsp_initialized(&mut self, id: ServerId, result: Value) {
        let Some(server) = self.lsp.servers.get_mut(id) else {
            return;
        };

        server.capabilities = result["capabilities"].clone();

        server.encoding = Encoding::from_capabilities(&server.capabilities);

        server.state = State::Ready;

        server.notify("initialized", json!({}));

        if !server.spec.settings.is_null() {
            server.notify(
                "workspace/didChangeConfiguration",
                json!({ "settings": server.spec.settings }),
            );
        }

        // Documents waiting for this server open now.
        self.lsp.skipped.clear();

        self.lsp_update();
    }

    /// Answers a request from the server.
    fn lsp_server_request(
        &mut self,
        server: ServerId,
        method: &str,
        params: &Value,
    ) -> Result<Value, (i64, String)> {
        match method {
            "workspace/configuration" => {
                let settings = self
                    .lsp
                    .servers
                    .get(server)
                    .map_or(Value::Null, |s| s.spec.settings.clone());

                let items = params["items"].as_array().cloned().unwrap_or_default();

                Ok(Value::Array(
                    items
                        .iter()
                        .map(|i| section(&settings, i["section"].as_str()))
                        .collect(),
                ))
            }
            "workspace/applyEdit" => {
                let applied = self.apply_workspace_edit(server, &params["edit"]);

                Ok(json!({ "applied": applied }))
            }
            "workspace/workspaceFolders" => Ok(self
                .lsp
                .servers
                .get(server)
                .and_then(|s| s.root.as_deref())
                .map_or(
                    Value::Null,
                    |r| json!([{ "uri": lsp::path_to_uri(r), "name": r.to_string_lossy() }]),
                )),
            "window/workDoneProgress/create"
            | "client/registerCapability"
            | "client/unregisterCapability"
            | "window/showMessageRequest"
            | "window/showDocument"
            | "workspace/semanticTokens/refresh"
            | "workspace/inlayHint/refresh"
            | "workspace/inlineValue/refresh"
            | "workspace/codeLens/refresh"
            | "workspace/diagnostic/refresh"
            | "workspace/foldingRange/refresh" => Ok(Value::Null),
            _ => Err((-32601, format!("{method} is not supported"))),
        }
    }

    fn lsp_notification(&mut self, server: ServerId, method: &str, params: &Value) {
        match method {
            "textDocument/publishDiagnostics" => {
                let Some(path) = params["uri"].as_str().and_then(lsp::uri_to_path) else {
                    return;
                };

                let list: Vec<Diagnostic> = params["diagnostics"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Diagnostic::from_json).collect())
                    .unwrap_or_default();

                let path = self.open_path(&path).unwrap_or(path);

                let by_server = self.lsp.diagnostics.entry(path.clone()).or_default();

                if list.is_empty() {
                    by_server.remove(&server);
                } else {
                    by_server.insert(server, list);
                }

                if by_server.is_empty() {
                    self.lsp.diagnostics.remove(&path);
                }

                self.show_markers(&path);
            }
            "window/showMessage" => {
                // Errors and warnings; information and logs stay out of the way.
                if params["type"].as_u64().is_some_and(|t| t <= 2)
                    && let Some(text) = params["message"].as_str()
                {
                    let name = self.lsp.servers.get(server).map_or("", |s| s.name.as_str());

                    self.status = format!("{name}: {}", text.lines().next().unwrap_or_default());
                }
            }
            "$/progress" => {
                let Some(s) = self.lsp.servers.get_mut(server) else {
                    return;
                };

                let token = match &params["token"] {
                    Value::String(t) => t.clone(),
                    t => t.to_string(),
                };

                let value = &params["value"];

                match value["kind"].as_str() {
                    Some("end") => {
                        s.progress.remove(&token);
                    }
                    Some(kind) => {
                        let title = match (kind, s.progress.get(&token)) {
                            ("begin", _) | (_, None) => {
                                value["title"].as_str().unwrap_or_default().to_string()
                            }
                            (_, Some(t)) => t.split(" · ").next().unwrap_or_default().to_string(),
                        };

                        let message = value["message"].as_str().unwrap_or_default();

                        let text = if message.is_empty() {
                            title
                        } else {
                            format!("{title} · {message}")
                        };

                        s.progress.insert(token, text);
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }

    /// The path an open document uses for `path`: servers may spell it differently, e.g. the
    /// drive letter's case on Windows.
    fn open_path(&self, path: &Path) -> Option<PathBuf> {
        self.lsp
            .attached
            .values()
            .find(|a| {
                a.path == path
                    || cfg!(windows)
                        && a.path
                            .to_string_lossy()
                            .eq_ignore_ascii_case(&path.to_string_lossy())
            })
            .map(|a| a.path.clone())
    }

    /// Shows a file's diagnostics in its open document, if any.
    pub(crate) fn show_markers(&mut self, path: &Path) {
        let Some((doc, encoding)) =
            self.lsp
                .attached
                .iter()
                .find(|(_, a)| a.path == path)
                .map(|(doc, a)| {
                    let encoding = self
                        .lsp
                        .servers
                        .get(a.server)
                        .map_or(Encoding::Utf16, |s| s.encoding);

                    (*doc, encoding)
                })
        else {
            return;
        };

        let diagnostics: Vec<(Position, Position, u8)> = self
            .lsp
            .file_diagnostics(path)
            .iter()
            .map(|d| (d.start, d.end, d.severity))
            .collect();

        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };

        let rope = d.editor.text();

        let markers = diagnostics
            .iter()
            .enumerate()
            .map(|(index, &(start, end, severity))| Marker {
                start: lsp::offset(rope, start, encoding),
                end: lsp::offset(rope, end, encoding),
                severity,
                index,
            })
            .collect();

        d.editor.set_markers(markers);
    }

    /// What the status bar shows of server progress: the first piece of work in progress.
    pub fn lsp_progress(&self) -> Option<String> {
        self.lsp.servers.iter().find_map(|s| {
            s.progress
                .values()
                .next()
                .map(|p| format!("{}: {p}", s.name))
        })
    }

    /// Error and warning counts over all files, for the status bar.
    pub fn problem_counts(&self) -> (usize, usize) {
        let mut counts = (0, 0);

        for d in self
            .lsp
            .diagnostics
            .values()
            .flat_map(|m| m.values().flatten())
        {
            match d.severity {
                1 => counts.0 += 1,
                2 => counts.1 += 1,
                _ => {}
            }
        }

        counts
    }
}
