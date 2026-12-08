//! Language features over the server client: completion, hover, signature help, problems
//! navigation, go to definition and references, rename, code actions, formatting and workspace
//! symbols. Requests go out from commands; answers arrive as messages and are dropped when the
//! text or cursor moved on in the meantime.

use std::path::PathBuf;

use editor_core::Change;
use editor_core::lsp::{self, Encoding, Location, Position};
use editor_core::snippet::Snippet;
use editor_core::words::{self, Class};
use serde_json::{Value, json};

use crate::app::{App, Focus, Job, SideView};
use crate::locations::{Reference, Row, Target};
use crate::lsp::{Request, ServerId};
use crate::quick_input::{Accept, QuickInput};
use crate::tabs::DocId;

/// Rows the suggest widget shows at most.
pub const SUGGEST_ROWS: usize = 12;

/// A completion item, reduced to what is shown and inserted.
#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    pub detail: String,
    pub kind: u64,
    filter: String,
    sort: String,
    insert: String,
    snippet: bool,
    /// Where the item's own range starts, when it has one; else the word is replaced.
    start: Option<usize>,
    /// Chars after the cursor the item replaces.
    after: usize,
    additional: Vec<Value>,
    command: Option<Value>,
    raw: Value,
}

/// The suggest widget.
#[derive(Clone, Debug)]
pub struct Suggest {
    pub doc: DocId,
    /// Where the completed word starts.
    pub start: usize,
    pub items: Vec<Item>,
    /// Indices of the items that match the typed word, best first.
    pub shown: Vec<usize>,
    pub selected: usize,
    pub top: usize,
    incomplete: bool,
    /// The server asked; `None` for a snippet tabstop's choices.
    server: Option<ServerId>,
    /// Choices replace their tabstop: chars after the cursor up to its end.
    choice_end: Option<usize>,
}

impl Suggest {
    pub fn selected_item(&self) -> Option<&Item> {
        self.items.get(*self.shown.get(self.selected)?)
    }

    /// Filters and sorts the items by `word`, keeping the selected item when it still matches.
    fn filter(&mut self, word: &str) {
        let previous = self.shown.get(self.selected).copied();

        let lower = word.to_lowercase();

        let mut scored: Vec<(u8, &str, &str, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let score = score(&item.filter, word, &lower)?;

                Some((score, item.sort.as_str(), item.label.as_str(), i))
            })
            .collect();

        scored.sort();

        self.shown = scored.into_iter().map(|(.., i)| i).collect();

        self.selected = previous
            .filter(|_| !word.is_empty())
            .and_then(|p| self.shown.iter().position(|&i| i == p))
            .unwrap_or(0);

        self.top = self.top.min(self.selected);
    }
}

/// How well `filter` matches the typed `word`: lower is better, `None` for no match. The word's
/// chars must appear in order, the first at the start or at a word boundary, as in VS Code.
fn score(filter: &str, word: &str, lower: &str) -> Option<u8> {
    if word.is_empty() {
        return Some(0);
    }

    if filter.starts_with(word) {
        return Some(0);
    }

    let filter_lower = filter.to_lowercase();

    if filter_lower.starts_with(lower) {
        return Some(1);
    }

    let chars: Vec<char> = filter.chars().collect();

    let lowers: Vec<char> = filter_lower.chars().collect();

    let mut wanted = lower.chars();

    let first = wanted.next()?;

    // The first char at a boundary: after `_` or a separator, or an upper-case letter.
    let start = (0..chars.len()).find(|&i| {
        lowers[i] == first
            && (i == 0
                || chars[i].is_uppercase() && !chars[i - 1].is_uppercase()
                || !chars[i - 1].is_alphanumeric())
    })?;

    let mut at = start + 1;

    for c in wanted {
        at += lowers[at..].iter().position(|&l| l == c)? + 1;
    }

    Some(2)
}

/// Hover, or a problem's message from marker navigation.
#[derive(Clone, Debug)]
pub struct Popup {
    pub doc: DocId,
    pub lines: Vec<String>,
    /// Where it points.
    pub anchor: usize,
    /// A problem's severity colours its first line.
    pub severity: Option<lsp::Severity>,
    pub marker: bool,
    /// The text version and cursor it was shown for; either changing closes it.
    at: (u64, usize),
}

/// Signature help: the call's signatures and which one and which parameter are active.
#[derive(Clone, Debug)]
pub struct Signature {
    pub doc: DocId,
    pub signatures: Vec<Value>,
    pub active: usize,
    active_parameter: Option<u64>,
    at: (u64, usize),
}

impl Signature {
    /// The active signature's label, the active parameter's char range in it, and the first line
    /// of its documentation.
    pub fn shown(&self) -> (String, Option<(usize, usize)>, String) {
        let s = &self.signatures[self.active.min(self.signatures.len() - 1)];

        let label = s["label"].as_str().unwrap_or_default().to_string();

        let index = s["activeParameter"].as_u64().or(self.active_parameter);

        let range = index
            .and_then(|i| s["parameters"].get(i as usize))
            .and_then(|p| match &p["label"] {
                Value::String(name) => {
                    let byte = label.find(name.as_str())?;

                    let start = label[..byte].chars().count();

                    Some((start, start + name.chars().count()))
                }
                // Offsets into the label, in UTF-16 units.
                Value::Array(a) => {
                    let (a, b) = (a.first()?.as_u64()?, a.get(1)?.as_u64()?);

                    Some((
                        crate::locations::char_col(&label, a as u32, Encoding::Utf16),
                        crate::locations::char_col(&label, b as u32, Encoding::Utf16),
                    ))
                }
                _ => None,
            });

        let doc = lsp::hover_text(&s["documentation"]);

        let doc = doc.lines().next().unwrap_or_default().to_string();

        (label, range, doc)
    }
}

#[derive(Default)]
pub struct Assist {
    pub suggest: Option<Suggest>,
    pub popup: Option<Popup>,
    pub signature: Option<Signature>,
    /// Code actions offered, for the quick pick's answer.
    actions: Vec<(ServerId, Value)>,
    symbols_generation: u64,
    /// The workspace symbol query last sent.
    symbols_query: Option<String>,
}

/// The one-letter label of a completion kind.
pub fn kind_letter(kind: u64) -> &'static str {
    match kind {
        2..=4 => "ƒ",
        5 | 10 => "□",
        6 => "𝑥",
        7 | 8 | 22 => "◇",
        9 => "{}",
        13 | 20 => "∈",
        14 => "k",
        15 => "⧉",
        21 => "π",
        25 => "τ",
        _ => "·",
    }
}

/// Where a completion's own range starts, and how many chars after the cursor it covers.
fn item_range(
    edit: &Value,
    rope: &editor_core::Rope,
    encoding: Encoding,
    at: usize,
) -> Option<(usize, usize)> {
    // Insert-replace edits are inserted, as VS Code's default `editor.suggest.insertMode`.
    let range = if edit.get("insert").is_some() {
        &edit["insert"]
    } else if edit.get("range").is_some() {
        &edit["range"]
    } else {
        edit
    };

    let (start, end) = lsp::range_from_json(range)?;

    let start = lsp::offset(rope, start, encoding);

    let end = lsp::offset(rope, end, encoding);

    Some((start.min(at), end.saturating_sub(at)))
}

impl App {
    /// The server for a feature in the active document: ready and offering `capability`.
    fn feature(&mut self, capability: &str) -> Option<(DocId, ServerId, Encoding)> {
        let doc = self.active_doc()?;

        let (id, server) = self.lsp.server_of(doc)?;

        if !server.has(capability) {
            return None;
        }

        let encoding = server.encoding;

        // The server must have the text the request's positions refer to.
        self.lsp_flush();

        Some((doc, id, encoding))
    }

    /// `{ textDocument, position }` at the primary cursor.
    fn position_params(&self, doc: DocId, encoding: Encoding) -> Option<(Value, usize)> {
        let d = self.docs.get(&doc)?;

        let path = d.path.as_ref()?;

        let head = d.editor.selection().primary().head;

        let position = lsp::position(d.editor.text(), head, encoding);

        Some((
            json!({
                "textDocument": { "uri": lsp::path_to_uri(path) },
                "position": position.to_json(),
            }),
            head,
        ))
    }

    /// The active document's text version and primary cursor.
    fn cursor_state(&self, doc: DocId) -> Option<(u64, usize)> {
        let d = self.docs.get(&doc)?;

        Some((d.editor.version(), d.editor.selection().primary().head))
    }

    /// After every command: closes what the command made stale, and asks for completions and
    /// signature help as typing calls for them.
    pub(crate) fn assist_after(&mut self, command: &str) {
        let doc = self.active_doc();

        let state = doc.and_then(|d| self.cursor_state(d));

        let typed = command == "type"
            && self.focus == Focus::Editor
            && self.quick_input.is_none()
            && self.picker.is_none();

        if let Some(p) = &self.assist.popup
            && (Some(p.doc) != doc || Some(p.at) != state)
        {
            self.assist.popup = None;
        }

        let before = doc
            .filter(|_| typed)
            .and_then(|d| self.docs.get(&d))
            .and_then(|d| d.editor.char_before_cursor());

        self.update_suggest(typed, before);

        self.update_signature(typed, before);

        self.offer_choices();
    }

    fn trigger_chars(&self, doc: DocId, provider: &str, key: &str) -> Vec<String> {
        self.lsp
            .server_of(doc)
            .and_then(|(_, s)| s.capabilities[provider][key].as_array().cloned())
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn update_suggest(&mut self, typed: bool, before: Option<char>) {
        let doc = self.active_doc();

        let trigger = before.zip(doc).is_some_and(|(c, d)| {
            self.trigger_chars(d, "completionProvider", "triggerCharacters")
                .iter()
                .any(|t| t.ends_with(c))
        });

        if let Some(s) = &self.assist.suggest {
            let still = doc == Some(s.doc) && self.refilter();

            if !still {
                self.assist.suggest = None;
            }
        }

        let visible = self.assist.suggest.is_some();

        let incomplete = self.assist.suggest.as_ref().is_some_and(|s| s.incomplete);

        if !typed {
            return;
        }

        if trigger {
            self.request_completion(2, before);
        } else if visible && incomplete {
            self.request_completion(3, None);
        } else if !visible && before.is_some_and(|c| words::class(c) == Class::Regular) {
            // `editor.quickSuggestions`: typing a word asks for completions.
            self.request_completion(1, None);
        }
    }

    /// Filters the widget by the word typed since it opened. False when the cursor left the word.
    fn refilter(&mut self) -> bool {
        let Some(s) = &self.assist.suggest else {
            return false;
        };

        let Some(d) = self.docs.get(&s.doc) else {
            return false;
        };

        let editor = &d.editor;

        let head = editor.selection().primary().head;

        let text = editor.text();

        if head < s.start || text.char_to_line(head) != text.char_to_line(s.start) {
            return false;
        }

        let word: String = text.slice(s.start..head).chars().collect();

        if s.choice_end.is_none() && word.chars().any(|c| words::class(c) != Class::Regular) {
            return false;
        }

        let Some(s) = &mut self.assist.suggest else {
            return false;
        };

        s.filter(&word);

        !s.shown.is_empty()
    }

    /// `editor.action.triggerSuggest` (kind 1), a trigger character (2), or typing into an
    /// incomplete list (3).
    pub(crate) fn request_completion(&mut self, kind: u8, character: Option<char>) {
        let Some((doc, server, encoding)) = self.feature("completionProvider") else {
            return;
        };

        let Some((mut params, _)) = self.position_params(doc, encoding) else {
            return;
        };

        let start = match self.docs.get(&doc) {
            Some(d) => d.editor.word_before_cursor().0,
            None => return,
        };

        params["context"] = match character {
            Some(c) => json!({ "triggerKind": kind, "triggerCharacter": c.to_string() }),
            None => json!({ "triggerKind": kind }),
        };

        self.lsp.request(
            server,
            "textDocument/completion",
            params,
            Request::Completion { doc, start },
        );
    }

    fn completion_arrived(&mut self, server: ServerId, doc: DocId, start: usize, result: Value) {
        if self.active_doc() != Some(doc) || self.focus != Focus::Editor {
            return;
        }

        let Some(d) = self.docs.get(&doc) else {
            return;
        };

        let editor = &d.editor;

        let head = editor.selection().primary().head;

        let rope = editor.text();

        if head < start || rope.char_to_line(head) != rope.char_to_line(start) {
            return;
        }

        let encoding = self
            .lsp
            .servers
            .get(server)
            .map_or(Encoding::Utf16, |s| s.encoding);

        let (list, incomplete, defaults) = match &result {
            Value::Array(items) => (items.clone(), false, Value::Null),
            Value::Object(o) => (
                o.get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                o.get("isIncomplete")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                o.get("itemDefaults").cloned().unwrap_or(Value::Null),
            ),
            _ => (Vec::new(), false, Value::Null),
        };

        let items: Vec<Item> = list
            .into_iter()
            .map(|raw| {
                let label = raw["label"].as_str().unwrap_or_default().to_string();

                let edit = raw.get("textEdit").cloned().or_else(|| {
                    defaults
                        .get("editRange")
                        .map(|r| json!({ "range": r, "newText": Value::Null }))
                });

                let range = edit
                    .as_ref()
                    .and_then(|e| item_range(e, rope, encoding, head));

                let insert = edit
                    .as_ref()
                    .and_then(|e| e["newText"].as_str())
                    .or_else(|| raw["textEditText"].as_str())
                    .or_else(|| raw["insertText"].as_str())
                    .unwrap_or(&label)
                    .to_string();

                let format = raw["insertTextFormat"]
                    .as_u64()
                    .or_else(|| defaults["insertTextFormat"].as_u64());

                let detail = raw["labelDetails"]["detail"]
                    .as_str()
                    .or_else(|| raw["detail"].as_str())
                    .unwrap_or_default()
                    .to_string();

                Item {
                    filter: raw["filterText"].as_str().unwrap_or(&label).to_string(),
                    sort: raw["sortText"].as_str().unwrap_or(&label).to_string(),
                    detail,
                    kind: raw["kind"].as_u64().unwrap_or(1),
                    insert,
                    snippet: format == Some(2),
                    start: range.map(|r| r.0),
                    after: range.map_or(0, |r| r.1),
                    additional: raw["additionalTextEdits"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default(),
                    command: raw.get("command").cloned(),
                    label,
                    raw,
                }
            })
            .collect();

        // The word starts where the items' ranges do.
        let start = items
            .iter()
            .find_map(|i| i.start)
            .unwrap_or(start)
            .min(head);

        self.assist.suggest = Some(Suggest {
            doc,
            start,
            items,
            shown: Vec::new(),
            selected: 0,
            top: 0,
            incomplete,
            server: Some(server),
            choice_end: None,
        });

        if !self.refilter() {
            self.assist.suggest = None;
        }
    }

    /// A snippet tabstop with choices shows them in the suggest widget.
    fn offer_choices(&mut self) {
        let Some(doc) = self.active_doc() else {
            return;
        };

        let Some(editor) = self.docs.get(&doc).map(|d| &d.editor) else {
            return;
        };

        let Some((choices, (start, end))) = editor.snippet_choices() else {
            return;
        };

        let head = editor.selection().primary().head;

        if self
            .assist
            .suggest
            .as_ref()
            .is_some_and(|s| s.choice_end.is_some())
            || head != end
        {
            return;
        }

        let items = choices
            .iter()
            .map(|c| Item {
                label: c.clone(),
                detail: String::new(),
                kind: 12,
                filter: c.clone(),
                sort: String::new(),
                insert: c.clone(),
                snippet: false,
                start: Some(start),
                after: 0,
                additional: Vec::new(),
                command: None,
                raw: Value::Null,
            })
            .collect::<Vec<_>>();

        let shown = (0..items.len()).collect();

        self.assist.suggest = Some(Suggest {
            doc,
            start,
            items,
            shown,
            selected: 0,
            top: 0,
            incomplete: false,
            server: None,
            choice_end: Some(end),
        });
    }

    /// `selectNextSuggestion` and kin; wraps like VS Code's list.
    pub fn suggest_move(&mut self, by: isize) {
        if let Some(s) = &mut self.assist.suggest {
            let n = s.shown.len() as isize;

            if n == 0 {
                return;
            }

            s.selected = if by.abs() == 1 {
                (s.selected as isize + by).rem_euclid(n) as usize
            } else {
                (s.selected as isize + by).clamp(0, n - 1) as usize
            };
        }
    }

    pub fn hide_suggest(&mut self) {
        self.assist.suggest = None;
    }

    /// `acceptSelectedSuggestion`: inserts the item at every cursor, as a snippet when it is one,
    /// with its additional edits in the same undo step.
    pub fn accept_suggestion(&mut self) {
        let Some(s) = self.assist.suggest.take() else {
            return;
        };

        let Some(item) = s.selected_item().cloned() else {
            return;
        };

        let encoding = s
            .server
            .and_then(|id| self.lsp.servers.get(id))
            .map_or(Encoding::Utf16, |s| s.encoding);

        let variables = self.snippet_variables(s.doc);

        let Some(editor) = self.docs.get_mut(&s.doc).map(|d| &mut d.editor) else {
            return;
        };

        let head = editor.selection().primary().head;

        let start = item.start.unwrap_or(s.start).min(head);

        let after = match s.choice_end {
            Some(end) => end.saturating_sub(head),
            None => item.after,
        };

        let snippet = if item.snippet {
            Snippet::parse(&item.insert)
        } else {
            Snippet::text(&item.insert)
        };

        let extra: Vec<Change> = item
            .additional
            .iter()
            .filter_map(|e| lsp::text_edit(editor.text(), e, encoding))
            .collect();

        if let Err(e) = editor.insert_snippet(&snippet, (head - start, after), &variables, extra) {
            self.status = e;

            return;
        }

        let version = editor.version();

        let Some(server) = s.server else {
            return;
        };

        // Servers may add imports only when the item is resolved.
        let resolve = self.lsp.servers.get(server).is_some_and(|srv| {
            srv.capabilities["completionProvider"]["resolveProvider"].as_bool() == Some(true)
        });

        if resolve && item.additional.is_empty() {
            self.lsp_flush();

            self.lsp.request(
                server,
                "completionItem/resolve",
                item.raw.clone(),
                Request::ResolveCompletion {
                    doc: s.doc,
                    version,
                },
            );
        }

        if let Some(command) = item.command {
            self.run_server_command(server, &command);
        }
    }

    fn completion_resolved(&mut self, server: ServerId, doc: DocId, version: u64, result: Value) {
        let edits = result["additionalTextEdits"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        if edits.is_empty() {
            return;
        }

        let encoding = self
            .lsp
            .servers
            .get(server)
            .map_or(Encoding::Utf16, |s| s.encoding);

        let Some(editor) = self.docs.get_mut(&doc).map(|d| &mut d.editor) else {
            return;
        };

        if editor.version() != version {
            return;
        }

        let changes = edits
            .iter()
            .filter_map(|e| lsp::text_edit(editor.text(), e, encoding))
            .collect();

        if let Err(e) = editor.edit(changes) {
            self.status = e;
        }
    }

    /// A command from a completion or code action: the editor's own when it has one, else the
    /// server's.
    fn run_server_command(&mut self, server: ServerId, command: &Value) {
        let Some(id) = command["command"].as_str() else {
            return;
        };

        match id {
            "editor.action.triggerParameterHints" => {
                self.pending_command = Some("editor.action.triggerParameterHints")
            }
            "editor.action.triggerSuggest" => {
                self.pending_command = Some("editor.action.triggerSuggest")
            }
            _ => {
                let mut params = json!({ "command": id });

                if let Some(args) = command.get("arguments") {
                    params["arguments"] = args.clone();
                }

                self.lsp
                    .request(server, "workspace/executeCommand", params, Request::Other);
            }
        }
    }

    /// Snippet variables that need more than the editor: the file, the folder, the clipboard,
    /// dates and random values.
    pub(crate) fn snippet_variables(&self, doc: DocId) -> impl Fn(&str) -> Option<String> + use<> {
        let path = self.docs.get(&doc).and_then(|d| d.path.clone());

        let root = self.explorer.root.clone();

        let clipboard = self.clipboard.as_ref().map(|c| c.text.clone());

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());

        move |name: &str| {
            let file = path.as_ref();

            let name_of =
                |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().into_owned());

            Some(match name {
                "TM_FILENAME" => name_of(file?)?,
                "TM_FILENAME_BASE" => file?.file_stem()?.to_string_lossy().into_owned(),
                "TM_DIRECTORY" => file?.parent()?.to_string_lossy().into_owned(),
                "TM_FILEPATH" => file?.to_string_lossy().into_owned(),
                "RELATIVE_FILEPATH" => file?
                    .strip_prefix(root.as_ref()?)
                    .ok()?
                    .to_string_lossy()
                    .into_owned(),
                "WORKSPACE_NAME" => name_of(root.as_ref()?)?,
                "WORKSPACE_FOLDER" => root.as_ref()?.to_string_lossy().into_owned(),
                "CLIPBOARD" => clipboard.clone()?,
                "CURSOR_INDEX" => "0".into(),
                "CURSOR_NUMBER" => "1".into(),
                name => return date_variable(name, now).or_else(|| random_variable(name)),
            })
        }
    }

    // --- Signature help ---

    fn update_signature(&mut self, typed: bool, before: Option<char>) {
        let doc = self.active_doc();

        let state = doc.and_then(|d| self.cursor_state(d));

        let visible = match &self.assist.signature {
            Some(s) if Some(s.doc) != doc => {
                self.assist.signature = None;

                false
            }
            Some(_) => true,
            None => false,
        };

        let trigger = typed
            && before.zip(doc).is_some_and(|(c, d)| {
                let mut chars = self.trigger_chars(d, "signatureHelpProvider", "triggerCharacters");

                if visible {
                    chars.extend(self.trigger_chars(
                        d,
                        "signatureHelpProvider",
                        "retriggerCharacters",
                    ));
                }

                chars.iter().any(|t| t.ends_with(c))
            });

        // While shown, it follows the cursor: the server says when it left the call.
        let moved = visible && self.assist.signature.as_ref().map(|s| s.at) != state;

        if trigger || moved {
            self.request_signature(if trigger { 2 } else { 3 }, before.filter(|_| trigger));
        }
    }

    /// `editor.action.triggerParameterHints`.
    pub fn request_signature(&mut self, kind: u8, character: Option<char>) {
        let Some((doc, server, encoding)) = self.feature("signatureHelpProvider") else {
            return;
        };

        let Some((mut params, _)) = self.position_params(doc, encoding) else {
            return;
        };

        let mut context =
            json!({ "triggerKind": kind, "isRetrigger": self.assist.signature.is_some() });

        if let Some(c) = character {
            context["triggerCharacter"] = json!(c.to_string());
        }

        params["context"] = context;

        let Some((version, _)) = self.cursor_state(doc) else {
            return;
        };

        self.lsp.request(
            server,
            "textDocument/signatureHelp",
            params,
            Request::Signature { doc, version },
        );
    }

    fn signature_arrived(&mut self, doc: DocId, version: u64, result: Value) {
        let state = self.cursor_state(doc);

        if self.active_doc() != Some(doc) || state.map(|s| s.0) != Some(version) {
            return;
        }

        let signatures = result["signatures"].as_array().cloned().unwrap_or_default();

        if signatures.is_empty() {
            self.assist.signature = None;

            return;
        }

        let active = result["activeSignature"].as_u64().unwrap_or(0) as usize;

        self.assist.signature = Some(Signature {
            doc,
            active: active.min(signatures.len() - 1),
            signatures,
            active_parameter: result["activeParameter"].as_u64(),
            at: state.unwrap_or_default(),
        });
    }

    /// `showNextParameterHint` and `showPrevParameterHint`, wrapping.
    pub fn signature_step(&mut self, by: isize) {
        if let Some(s) = &mut self.assist.signature {
            let n = s.signatures.len() as isize;

            s.active = (s.active as isize + by).rem_euclid(n.max(1)) as usize;
        }
    }

    // --- Hover and problems ---

    /// `editor.action.showHover`: the problems at the cursor right away, then the server's hover.
    pub fn show_hover(&mut self) {
        let Some(doc) = self.active_doc() else {
            return;
        };

        let Some(state) = self.cursor_state(doc) else {
            return;
        };

        let lines = self.marker_lines(doc, state.1);

        self.assist.popup = (!lines.is_empty()).then_some(Popup {
            doc,
            lines,
            anchor: state.1,
            severity: None,
            marker: false,
            at: state,
        });

        let Some((doc, server, encoding)) = self.feature("hoverProvider") else {
            return;
        };

        let Some((params, pos)) = self.position_params(doc, encoding) else {
            return;
        };

        self.lsp.request(
            server,
            "textDocument/hover",
            params,
            Request::Hover {
                doc,
                version: state.0,
                pos,
            },
        );
    }

    /// The messages of the problems at `pos`.
    fn marker_lines(&self, doc: DocId, pos: usize) -> Vec<String> {
        let Some(d) = self.docs.get(&doc) else {
            return Vec::new();
        };

        let Some(path) = &d.path else {
            return Vec::new();
        };

        let diagnostics = self.lsp.file_diagnostics(path);

        d.editor
            .markers()
            .iter()
            .filter(|m| m.start <= pos && pos <= m.end.max(m.start + 1))
            .filter_map(|m| diagnostics.get(m.index))
            .map(|d| d.label())
            .collect()
    }

    fn hover_arrived(&mut self, doc: DocId, version: u64, pos: usize, result: Value) {
        let state = self.cursor_state(doc);

        if self.active_doc() != Some(doc) || state != Some((version, pos)) {
            return;
        }

        let text = lsp::hover_text(&result["contents"]);

        if text.trim().is_empty() {
            if self.assist.popup.is_none() {
                self.status = "No hover information".into();
            }

            return;
        }

        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();

        if let Some(p) = &self.assist.popup
            && p.doc == doc
        {
            lines.push("---".into());

            lines.extend(p.lines.iter().cloned());
        }

        self.assist.popup = Some(Popup {
            doc,
            lines,
            anchor: pos,
            severity: None,
            marker: false,
            at: (version, pos),
        });
    }

    pub fn hide_popup(&mut self) {
        self.assist.popup = None;
    }

    /// `editor.action.marker.next` and kin: the next problem in this file, or with `in_files` in
    /// the next file that has one. Shows its message.
    pub fn goto_marker(&mut self, forward: bool, in_files: bool) {
        let here = self.active_doc().and_then(|doc| {
            let d = self.docs.get(&doc)?;

            Some((doc, d.path.clone()?, d.editor.selection().primary().head))
        });

        let markers_of = |app: &App, doc: DocId| -> Vec<(usize, u8, usize)> {
            app.docs.get(&doc).map_or(Vec::new(), |d| {
                d.editor
                    .markers()
                    .iter()
                    .filter(|m| m.severity <= 3)
                    .map(|m| (m.start, m.severity, m.index))
                    .collect()
            })
        };

        if let Some((doc, _, head)) = &here {
            let markers = markers_of(self, *doc);

            let next = if forward {
                markers.iter().find(|m| m.0 > *head)
            } else {
                markers.iter().rev().find(|m| m.0 < *head)
            };

            let wrapped = if forward {
                markers.first()
            } else {
                markers.last()
            };

            let target = next.or(if in_files { None } else { wrapped }).copied();

            if let Some((pos, severity, index)) = target {
                self.show_marker(*doc, pos, severity, index);

                return;
            }
        }

        if !in_files {
            return;
        }

        // The next file with problems, after this one, wrapping.
        let files: Vec<PathBuf> = self
            .lsp
            .diagnostics
            .iter()
            .filter(|(_, by)| by.values().flatten().any(|d| d.severity <= 3))
            .map(|(p, _)| p.clone())
            .collect();

        if files.is_empty() {
            return;
        }

        let current = here.as_ref().map(|h| &h.1);

        let index = current.and_then(|c| files.iter().position(|f| f == c));

        let n = files.len();

        let next = match (index, forward) {
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
            (None, true) => 0,
            (None, false) => n - 1,
        };

        let path = files[next].clone();

        // In this file again: start from its edge.
        if Some(&path) == current
            && let Some((doc, _, _)) = here
        {
            let markers = markers_of(self, doc);

            let edge = if forward {
                markers.first()
            } else {
                markers.last()
            };

            if let Some(&(pos, severity, index)) = edge {
                self.show_marker(doc, pos, severity, index);
            }

            return;
        }

        let list = self.lsp.file_diagnostics(&path);

        let mut shown: Vec<(usize, &lsp::Diagnostic)> = list
            .iter()
            .enumerate()
            .filter(|(_, d)| d.severity <= 3)
            .map(|(i, d)| (i, *d))
            .collect();

        shown.sort_by_key(|(_, d)| d.start);

        let Some(&(_, d)) = (if forward { shown.first() } else { shown.last() }) else {
            return;
        };

        let start = d.start;

        let encoding = self.encoding_for(&path);

        self.goto_position(path, start, encoding);
    }

    fn show_marker(&mut self, doc: DocId, pos: usize, severity: u8, index: usize) {
        self.record_location(true);

        if let Some(editor) = self.docs.get_mut(&doc).map(|d| &mut d.editor) {
            editor.select_ranges(&[(pos, pos)]);
        }

        self.record_location(true);

        let message = self
            .docs
            .get(&doc)
            .and_then(|d| d.path.as_ref())
            .and_then(|p| {
                self.lsp
                    .file_diagnostics(p)
                    .get(index)
                    .map(|d| (d.label(), d.message.clone()))
            });

        let Some((label, message)) = message else {
            return;
        };

        let mut lines = vec![label];

        lines.extend(message.lines().skip(1).map(str::to_string));

        let at = self.cursor_state(doc).unwrap_or_default();

        self.assist.popup = Some(Popup {
            doc,
            lines,
            anchor: pos,
            severity: Some(severity),
            marker: true,
            at,
        });
    }

    /// The position encoding of the server that published diagnostics for `path`.
    fn encoding_for(&self, path: &std::path::Path) -> Encoding {
        self.lsp
            .diagnostics
            .get(path)
            .and_then(|by| by.keys().next())
            .and_then(|s| self.lsp.servers.get(*s))
            .map_or(Encoding::Utf16, |s| s.encoding)
    }

    // --- Going places ---

    /// Opens `path` with the cursor at a server position, once the file has loaded.
    pub(crate) fn goto_position(&mut self, path: PathBuf, position: Position, encoding: Encoding) {
        self.record_location(true);

        self.open_file(path, false, true);

        if let Some(doc) = self.active_doc() {
            self.pending_position = Some((doc, position, encoding));

            self.reveal_position();
        }
    }

    /// Places the cursor for `goto_position` once its document has loaded.
    pub(crate) fn reveal_position(&mut self) {
        let Some((doc, position, encoding)) = self.pending_position else {
            return;
        };

        if self.docs.get(&doc).is_none_or(|d| d.loading) || self.active_doc() != Some(doc) {
            return;
        }

        self.pending_position = None;

        if let Some(editor) = self.active_editor_mut() {
            let pos = lsp::offset(editor.text(), position, encoding);

            editor.select_ranges(&[(pos, pos)]);

            center(editor);
        }

        self.record_location(true);
    }

    /// Opens a list row's target.
    pub fn open_target(&mut self, target: Target, focus_editor: bool) {
        let focus = self.focus;

        match target {
            Target::Char(doc, pos) => {
                let path = self.docs.get(&doc).and_then(|d| d.path.clone());

                if let Some(path) = path {
                    self.record_location(true);

                    self.open_file(path, false, true);

                    if let Some(editor) = self.docs.get_mut(&doc).map(|d| &mut d.editor) {
                        editor.select_ranges(&[(pos, pos)]);

                        center(editor);
                    }

                    self.record_location(true);
                }
            }
            Target::Position(path, position, encoding) => {
                self.goto_position(path, position, encoding)
            }
        }

        if !focus_editor {
            self.focus = focus;
        }
    }

    /// Definition, declaration, type definition and implementation.
    pub fn request_locations(
        &mut self,
        method: &'static str,
        capability: &str,
        title: &'static str,
    ) {
        let Some((doc, server, encoding)) = self.feature(capability) else {
            self.status = format!("No {} found", title.to_lowercase());

            return;
        };

        let Some((params, _)) = self.position_params(doc, encoding) else {
            return;
        };

        self.lsp
            .request(server, method, params, Request::Locations { doc, title });
    }

    /// `editor.action.goToReferences` and `references-view.findReferences`.
    pub fn request_references(&mut self) {
        let Some((doc, server, encoding)) = self.feature("referencesProvider") else {
            self.status = "No references found".into();

            return;
        };

        let Some((mut params, _)) = self.position_params(doc, encoding) else {
            return;
        };

        params["context"] = json!({ "includeDeclaration": true });

        self.lsp.request(
            server,
            "textDocument/references",
            params,
            Request::References { doc },
        );
    }

    fn locations_arrived(
        &mut self,
        server: ServerId,
        title: &'static str,
        result: Value,
        list: bool,
    ) {
        let encoding = self
            .lsp
            .servers
            .get(server)
            .map_or(Encoding::Utf16, |s| s.encoding);

        let locations: Vec<(PathBuf, Location)> = Location::list(&result)
            .into_iter()
            .filter_map(|l| Some((lsp::uri_to_path(&l.uri)?, l)))
            .collect();

        match locations.as_slice() {
            [] => self.status = format!("No {} found", title.to_lowercase()),
            [(path, l)] if !list => self.goto_position(path.clone(), l.start, encoding),
            _ => self.show_references(title, locations, encoding),
        }
    }

    /// Fills the References view and shows it. Lines of files that are not open are read off
    /// the UI thread.
    fn show_references(
        &mut self,
        title: &str,
        locations: Vec<(PathBuf, Location)>,
        encoding: Encoding,
    ) {
        let mut items: Vec<Reference> = locations
            .into_iter()
            .map(|(path, l)| Reference {
                path,
                start: l.start,
                end: l.end,
                encoding,
                line: None,
            })
            .collect();

        // Grouped by file, in the order files first appear.
        let mut order: Vec<PathBuf> = Vec::new();

        for r in &items {
            if !order.contains(&r.path) {
                order.push(r.path.clone());
            }
        }

        items.sort_by_key(|r| (order.iter().position(|p| *p == r.path), r.start));

        let count = items.len();

        self.references.generation += 1;

        let wanted: Vec<(PathBuf, Vec<u32>)> = order
            .iter()
            .filter(|p| self.doc_of(p).is_none())
            .map(|p| {
                let lines = items
                    .iter()
                    .filter(|r| r.path == *p)
                    .map(|r| r.start.line)
                    .collect();

                (p.clone(), lines)
            })
            .collect();

        self.references.title = format!("{title}: {count} results in {} files", order.len());

        self.references.items = items;

        self.references.view = Default::default();

        if !wanted.is_empty() {
            self.job(Job::ReadLines {
                generation: self.references.generation,
                wanted,
            });
        }

        self.sidebar_visible = true;

        self.side_view = SideView::References;

        self.focus = Focus::List;

        // The first result is selected, past its file's row.
        self.references.view.cursor = 1;
    }

    pub(crate) fn lines_read(&mut self, generation: u64, lines: Vec<(PathBuf, u32, String)>) {
        if generation != self.references.generation {
            return;
        }

        for r in &mut self.references.items {
            if let Some((.., text)) = lines
                .iter()
                .find(|(p, l, _)| *p == r.path && *l == r.start.line)
            {
                r.line = Some(text.clone());
            }
        }
    }

    /// `references-view.next` and `prev`: opens the next result, keeping focus in the editor.
    pub fn reference_step(&mut self, forward: bool) {
        let rows = self.reference_rows();

        let n = rows.len();

        if n == 0 {
            return;
        }

        let mut i = self.references.view.cursor;

        for _ in 0..n {
            i = if forward {
                (i + 1) % n
            } else {
                (i + n - 1) % n
            };

            if let Row::Item { target, .. } = &rows[i] {
                self.references.view.cursor = i;

                self.open_target(target.clone(), true);

                return;
            }
        }
    }

    // --- Rename ---

    /// `editor.action.rename`: asks the server what can be renamed, then for the new name.
    pub fn start_rename(&mut self) {
        let Some((doc, server, encoding)) = self.feature("renameProvider") else {
            self.status = "No result.".into();

            return;
        };

        let Some((params, pos)) = self.position_params(doc, encoding) else {
            return;
        };

        let prepare = self.lsp.servers.get(server).is_some_and(|s| {
            s.capabilities["renameProvider"]["prepareProvider"].as_bool() == Some(true)
        });

        let Some((version, _)) = self.cursor_state(doc) else {
            return;
        };

        if prepare {
            self.lsp.request(
                server,
                "textDocument/prepareRename",
                params,
                Request::PrepareRename { doc, version, pos },
            );
        } else {
            let word = self
                .docs
                .get(&doc)
                .and_then(|d| d.editor.word_range_at(pos))
                .map(|r| (r.0, r.1));

            self.ask_new_name(doc, pos, word, None);
        }
    }

    fn ask_new_name(
        &mut self,
        doc: DocId,
        pos: usize,
        range: Option<(usize, usize)>,
        placeholder: Option<String>,
    ) {
        let Some(editor) = self.docs.get(&doc).map(|d| &d.editor) else {
            return;
        };

        let current = placeholder
            .or_else(|| range.map(|(a, b)| editor.text().slice(a..b).to_string()))
            .unwrap_or_default();

        if current.is_empty() {
            self.status = "The element can't be renamed.".into();

            return;
        }

        let len = current.chars().count();

        self.quick_input = Some(QuickInput::text(
            "Rename symbol (Enter to rename)".into(),
            &current,
            (0, len),
            Accept::RenameSymbol(doc, pos),
        ));
    }

    fn prepare_rename_arrived(
        &mut self,
        server: ServerId,
        doc: DocId,
        version: u64,
        pos: usize,
        result: Value,
    ) {
        if self.cursor_state(doc).map(|s| s.0) != Some(version) {
            return;
        }

        let encoding = self
            .lsp
            .servers
            .get(server)
            .map_or(Encoding::Utf16, |s| s.encoding);

        let Some(editor) = self.docs.get(&doc).map(|d| &d.editor) else {
            return;
        };

        let range_of = |v: &Value| {
            lsp::range_from_json(v).map(|(a, b)| {
                (
                    lsp::offset(editor.text(), a, encoding),
                    lsp::offset(editor.text(), b, encoding),
                )
            })
        };

        let (range, placeholder) = match &result {
            Value::Null => {
                self.status = "The element can't be renamed.".into();

                return;
            }
            v if v.get("range").is_some() => (
                range_of(&v["range"]),
                v["placeholder"].as_str().map(str::to_string),
            ),
            v if v.get("defaultBehavior").is_some() => (editor.word_range_at(pos), None),
            v => (range_of(v), None),
        };

        self.ask_new_name(doc, pos, range, placeholder);
    }

    /// The new name was entered.
    pub(crate) fn rename_to(&mut self, doc: DocId, pos: usize, name: String) {
        if name.trim().is_empty() {
            return;
        }

        let Some((id, server)) = self.lsp.server_of(doc) else {
            return;
        };

        let encoding = server.encoding;

        self.lsp_flush();

        let Some(d) = self.docs.get(&doc) else {
            return;
        };

        let Some(path) = &d.path else {
            return;
        };

        let params = json!({
            "textDocument": { "uri": lsp::path_to_uri(path) },
            "position": lsp::position(d.editor.text(), pos, encoding).to_json(),
            "newName": name,
        });

        self.lsp
            .request(id, "textDocument/rename", params, Request::Rename);
    }

    // --- Code actions and formatting ---

    /// `editor.action.quickFix`, and with `auto` `editor.action.autoFix`, which applies the
    /// preferred fix without asking.
    pub fn request_code_actions(&mut self, auto: bool) {
        let Some((doc, server, encoding)) = self.feature("codeActionProvider") else {
            self.status = "No code actions available".into();

            return;
        };

        let Some(d) = self.docs.get(&doc) else {
            return;
        };

        let Some(path) = &d.path else {
            return;
        };

        let editor = &d.editor;

        let primary = editor.selection().primary();

        let rope = editor.text();

        let (start, end) = (primary.start(), primary.end());

        let diagnostics = self.lsp.file_diagnostics(path);

        let near: Vec<Value> = editor
            .markers()
            .iter()
            .filter(|m| m.start <= end && start <= m.end)
            .filter_map(|m| diagnostics.get(m.index).map(|d| d.raw.clone()))
            .collect();

        let mut context = json!({ "diagnostics": near, "triggerKind": 1 });

        if auto {
            context["only"] = json!(["quickfix"]);
        }

        let params = json!({
            "textDocument": { "uri": lsp::path_to_uri(path) },
            "range": lsp::range_json(lsp::position(rope, start, encoding), lsp::position(rope, end, encoding)),
            "context": context,
        });

        let version = editor.version();

        self.lsp.request(
            server,
            "textDocument/codeAction",
            params,
            Request::CodeActions { doc, version, auto },
        );
    }

    fn code_actions_arrived(
        &mut self,
        server: ServerId,
        doc: DocId,
        version: u64,
        auto: bool,
        result: Value,
    ) {
        if self.cursor_state(doc).map(|s| s.0) != Some(version) {
            return;
        }

        let actions: Vec<Value> = result
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a.get("disabled").is_none())
            .collect();

        if actions.is_empty() {
            self.status = "No code actions available".into();

            return;
        }

        if auto {
            let preferred = actions
                .iter()
                .find(|a| a["isPreferred"].as_bool() == Some(true))
                .or_else(|| (actions.len() == 1).then(|| &actions[0]));

            match preferred {
                Some(a) => self.run_code_action(server, a.clone()),
                None => self.status = "No auto fixes available".into(),
            }

            return;
        }

        let titles: Vec<String> = actions
            .iter()
            .map(|a| a["title"].as_str().unwrap_or_default().to_string())
            .collect();

        self.assist.actions = actions.into_iter().map(|a| (server, a)).collect();

        self.quick_input = Some(QuickInput::pick(
            "Code Actions".into(),
            titles.iter().map(String::as_str).collect(),
            Accept::CodeAction,
        ));
    }

    /// A code action was chosen.
    pub(crate) fn code_action_chosen(&mut self, index: usize) {
        let actions = std::mem::take(&mut self.assist.actions);

        if let Some((server, action)) = actions.into_iter().nth(index) {
            self.run_code_action(server, action);
        }
    }

    fn run_code_action(&mut self, server: ServerId, action: Value) {
        // A bare `Command`.
        if action["command"].is_string() {
            self.run_server_command(server, &action);

            return;
        }

        let resolvable = self.lsp.servers.get(server).is_some_and(|s| {
            s.capabilities["codeActionProvider"]["resolveProvider"].as_bool() == Some(true)
        });

        if action.get("edit").is_none() && resolvable {
            self.lsp
                .request(server, "codeAction/resolve", action, Request::ResolveAction);

            return;
        }

        self.code_action_resolved(server, action);
    }

    fn code_action_resolved(&mut self, server: ServerId, action: Value) {
        if let Some(edit) = action.get("edit") {
            self.apply_workspace_edit(server, edit);
        }

        if let Some(command) = action.get("command") {
            self.run_server_command(server, command);
        }
    }

    /// `editor.action.formatDocument`, and with `selection` `formatSelection`.
    pub fn request_format(&mut self, selection: bool) {
        let capability = if selection {
            "documentRangeFormattingProvider"
        } else {
            "documentFormattingProvider"
        };

        let Some((doc, server, encoding)) = self.feature(capability) else {
            let language = self.active_editor().map_or("", |e| e.language().name());

            self.status = format!("There is no formatter for '{language}' files installed.");

            return;
        };

        let Some(d) = self.docs.get(&doc) else {
            return;
        };

        let Some(path) = &d.path else {
            return;
        };

        let editor = &d.editor;

        let mut params = json!({
            "textDocument": { "uri": lsp::path_to_uri(path) },
            "options": { "tabSize": editor.tab_size, "insertSpaces": editor.insert_spaces },
        });

        let method = if selection {
            let r = editor.selection().primary();

            let rope = editor.text();

            params["range"] = lsp::range_json(
                lsp::position(rope, r.start(), encoding),
                lsp::position(rope, r.end(), encoding),
            );

            "textDocument/rangeFormatting"
        } else {
            "textDocument/formatting"
        };

        let version = editor.version();

        self.lsp
            .request(server, method, params, Request::Format { doc, version });
    }

    fn format_arrived(&mut self, server: ServerId, doc: DocId, version: u64, result: Value) {
        let encoding = self
            .lsp
            .servers
            .get(server)
            .map_or(Encoding::Utf16, |s| s.encoding);

        let Some(editor) = self.docs.get_mut(&doc).map(|d| &mut d.editor) else {
            return;
        };

        if editor.version() != version {
            return;
        }

        let changes: Vec<Change> = result
            .as_array()
            .map(|edits| {
                edits
                    .iter()
                    .filter_map(|e| lsp::text_edit(editor.text(), e, encoding))
                    .collect()
            })
            .unwrap_or_default();

        if let Err(e) = editor.edit(changes) {
            self.status = e;
        }
    }

    /// Applies a `WorkspaceEdit`: open documents are edited as one undo step each; other files
    /// are changed on disk off the UI thread, as VS Code's Search replace does.
    pub(crate) fn apply_workspace_edit(&mut self, server: ServerId, edit: &Value) -> bool {
        let encoding = self
            .lsp
            .servers
            .get(server)
            .map_or(Encoding::Utf16, |s| s.encoding);

        let mut files: Vec<(PathBuf, Vec<Value>)> = Vec::new();

        let mut ops = Vec::new();

        if let Some(changes) = edit["changes"].as_object() {
            for (uri, edits) in changes {
                if let (Some(path), Some(edits)) = (lsp::uri_to_path(uri), edits.as_array()) {
                    files.push((path, edits.clone()));
                }
            }
        }

        for change in edit["documentChanges"].as_array().into_iter().flatten() {
            let path_of = |key: &str| change[key].as_str().and_then(lsp::uri_to_path);

            match change["kind"].as_str() {
                Some("create") => ops.extend(path_of("uri").map(crate::app::FsOp::NewFile)),
                Some("rename") => {
                    if let (Some(from), Some(to)) = (path_of("oldUri"), path_of("newUri")) {
                        ops.push(crate::app::FsOp::Rename(from, to));
                    }
                }
                Some("delete") => ops.extend(path_of("uri").map(crate::app::FsOp::Delete)),
                _ => {
                    let uri = change["textDocument"]["uri"].as_str();

                    if let (Some(path), Some(edits)) =
                        (uri.and_then(lsp::uri_to_path), change["edits"].as_array())
                    {
                        files.push((path, edits.clone()));
                    }
                }
            }
        }

        let mut closed = Vec::new();

        for (path, edits) in files {
            let path = self.lsp_path(&path);

            match self.doc_of(&path).and_then(|doc| self.docs.get_mut(&doc)) {
                Some(d) => {
                    let changes = edits
                        .iter()
                        .filter_map(|e| lsp::text_edit(d.editor.text(), e, encoding))
                        .collect();

                    if let Err(e) = d.editor.edit(changes) {
                        self.status = e;

                        return false;
                    }
                }
                None => closed.push((path, edits)),
            }
        }

        if !closed.is_empty() {
            self.job(Job::EditFiles {
                files: closed,
                encoding,
            });
        }

        for op in ops {
            self.job(Job::Fs(op));
        }

        true
    }

    /// An open document's spelling of a server's path.
    fn lsp_path(&self, path: &std::path::Path) -> PathBuf {
        self.docs
            .values()
            .filter_map(|d| d.path.as_ref())
            .find(|p| {
                *p == path
                    || cfg!(windows)
                        && p.to_string_lossy()
                            .eq_ignore_ascii_case(&path.to_string_lossy())
            })
            .cloned()
            .unwrap_or_else(|| path.to_path_buf())
    }

    // --- Workspace symbols ---

    /// Asks for workspace symbols when the `#` picker's query changed.
    pub(crate) fn request_workspace_symbols(&mut self) {
        let Some(query) = self.picker.as_ref().and_then(|p| p.workspace_query()) else {
            return;
        };

        if self.assist.symbols_query.as_ref() == Some(&query) {
            return;
        }

        // The active document's server, else any that offers symbols.
        let server = self
            .active_doc()
            .and_then(|d| self.lsp.server_of(d))
            .filter(|(_, s)| s.has("workspaceSymbolProvider"))
            .map(|(id, _)| id)
            .or_else(|| {
                self.lsp.servers.iter().position(|s| {
                    s.state == crate::lsp::State::Ready && s.has("workspaceSymbolProvider")
                })
            });

        let Some(server) = server else {
            if let Some(p) = &mut self.picker {
                p.set_workspace_symbols(Vec::new());
            }

            return;
        };

        self.lsp_flush();

        self.assist.symbols_query = Some(query.clone());

        self.assist.symbols_generation += 1;

        let generation = self.assist.symbols_generation;

        self.lsp.request(
            server,
            "workspace/symbol",
            json!({ "query": query }),
            Request::Symbols { generation },
        );
    }

    fn workspace_symbols_arrived(&mut self, server: ServerId, generation: u64, result: Value) {
        if generation != self.assist.symbols_generation {
            return;
        }

        let encoding = self
            .lsp
            .servers
            .get(server)
            .map_or(Encoding::Utf16, |s| s.encoding);

        let root = self.explorer.root.clone();

        let entries = result
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| {
                let name = s["name"].as_str()?.to_string();

                let location = &s["location"];

                let path = lsp::uri_to_path(location["uri"].as_str()?)?;

                // A `WorkspaceSymbol` may leave the range to be resolved; its start is the file's.
                let start =
                    lsp::range_from_json(&location["range"]).map_or(Position::default(), |r| r.0);

                let (file, dir) = crate::locations::file_label(&path, root.as_deref());

                let container = s["containerName"].as_str().unwrap_or_default();

                let detail = [container, &file, &dir]
                    .iter()
                    .filter(|p| !p.is_empty())
                    .copied()
                    .collect::<Vec<_>>()
                    .join("  ");

                Some((
                    name,
                    detail,
                    crate::picker::Pick::Position(path, start, encoding),
                ))
            })
            .collect();

        if let Some(p) = &mut self.picker {
            p.set_workspace_symbols(entries);
        }
    }

    /// Clears a sent query, e.g. when the picker closes.
    pub(crate) fn forget_symbols(&mut self) {
        self.assist.symbols_query = None;
    }

    // --- Answers ---

    /// An answer to a request, by why it was sent.
    pub(crate) fn lsp_response(&mut self, server: ServerId, purpose: Request, result: Value) {
        match purpose {
            Request::Completion { doc, start } => {
                self.completion_arrived(server, doc, start, result)
            }
            Request::ResolveCompletion { doc, version } => {
                self.completion_resolved(server, doc, version, result)
            }
            Request::Hover { doc, version, pos } => self.hover_arrived(doc, version, pos, result),
            Request::Signature { doc, version } => self.signature_arrived(doc, version, result),
            Request::Locations { title, .. } => {
                self.locations_arrived(server, title, result, false)
            }
            Request::References { .. } => {
                self.locations_arrived(server, "References", result, true)
            }
            Request::PrepareRename { doc, version, pos } => {
                self.prepare_rename_arrived(server, doc, version, pos, result)
            }
            Request::Rename => {
                if !result.is_null() {
                    self.apply_workspace_edit(server, &result);
                }
            }
            Request::CodeActions { doc, version, auto } => {
                self.code_actions_arrived(server, doc, version, auto, result)
            }
            Request::ResolveAction => self.code_action_resolved(server, result),
            Request::Format { doc, version } => self.format_arrived(server, doc, version, result),
            Request::Symbols { generation } => {
                self.workspace_symbols_arrived(server, generation, result)
            }
            Request::Initialize | Request::Shutdown | Request::Other => {}
        }
    }
}

/// Scrolls so the cursor is in the middle of the view, as VS Code reveals a jump target.
fn center(editor: &mut editor_core::Editor) {
    let line = editor
        .text()
        .char_to_line(editor.selection().primary().head);

    editor.view.top = line.saturating_sub(editor.view.height / 2);

    editor.view.top_row = 0;
}

/// Date variables in UTC: `CURRENT_YEAR` and the like.
///
/// shortcut: UTC rather than local time, which needs the OS time zone database; use a time
/// crate if local dates in snippets matter.
fn date_variable(name: &str, now: u64) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];

    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];

    let days = (now / 86_400) as i64;

    let secs = now % 86_400;

    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;

    let era = z.div_euclid(146_097);

    let doe = z.rem_euclid(146_097);

    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;

    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);

    let mp = (5 * doy + 2) / 153;

    let day = doy - (153 * mp + 2) / 5 + 1;

    let month = if mp < 10 { mp + 3 } else { mp - 9 };

    let year = yoe + era * 400 + i64::from(month <= 2);

    let weekday = (days + 4).rem_euclid(7) as usize;

    let month_name = MONTHS[(month - 1) as usize];

    Some(match name {
        "CURRENT_YEAR" => year.to_string(),
        "CURRENT_YEAR_SHORT" => format!("{:02}", year % 100),
        "CURRENT_MONTH" => format!("{month:02}"),
        "CURRENT_MONTH_NAME" => month_name.into(),
        "CURRENT_MONTH_NAME_SHORT" => month_name[..3].into(),
        "CURRENT_DATE" => format!("{day:02}"),
        "CURRENT_DAY_NAME" => DAYS[weekday].into(),
        "CURRENT_DAY_NAME_SHORT" => DAYS[weekday][..3].into(),
        "CURRENT_HOUR" => format!("{:02}", secs / 3600),
        "CURRENT_MINUTE" => format!("{:02}", secs / 60 % 60),
        "CURRENT_SECOND" => format!("{:02}", secs % 60),
        "CURRENT_SECONDS_UNIX" => now.to_string(),
        "CURRENT_TIMEZONE_OFFSET" => "Z".into(),
        _ => return None,
    })
}

/// `RANDOM`, `RANDOM_HEX` and `UUID`, from the standard library's random hasher seeds.
fn random_variable(name: &str) -> Option<String> {
    use std::hash::{BuildHasher, RandomState};

    let random = || RandomState::new().hash_one(std::time::Instant::now());

    Some(match name {
        "RANDOM" => format!("{:06}", random() % 1_000_000),
        "RANDOM_HEX" => format!("{:06x}", random() & 0xff_ffff),
        "UUID" => {
            let (a, b) = (random(), random());

            format!(
                "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
                a >> 32,
                (a >> 16) & 0xffff,
                a & 0xfff,
                (b >> 48) & 0x3fff | 0x8000,
                b & 0xffff_ffff_ffff
            )
        }
        _ => return None,
    })
}

impl App {
    /// Context keys of language features, the suggest widget and snippets.
    pub(crate) fn assist_context(
        &self,
        ctx: &mut editor_core::ContextKeys,
        text_focus: bool,
        list_focus: bool,
    ) {
        let doc = self.active_doc();

        if let Some((_, server)) = doc.and_then(|d| self.lsp.server_of(d)) {
            for (key, capability) in [
                ("editorHasCompletionItemProvider", "completionProvider"),
                ("editorHasSignatureHelpProvider", "signatureHelpProvider"),
                ("editorHasHoverProvider", "hoverProvider"),
                ("editorHasDefinitionProvider", "definitionProvider"),
                ("editorHasDeclarationProvider", "declarationProvider"),
                ("editorHasTypeDefinitionProvider", "typeDefinitionProvider"),
                ("editorHasImplementationProvider", "implementationProvider"),
                ("editorHasReferenceProvider", "referencesProvider"),
                ("editorHasRenameProvider", "renameProvider"),
                ("editorHasCodeActionsProvider", "codeActionProvider"),
                (
                    "editorHasDocumentFormattingProvider",
                    "documentFormattingProvider",
                ),
                (
                    "editorHasDocumentSelectionFormattingProvider",
                    "documentRangeFormattingProvider",
                ),
            ] {
                ctx.set(key, server.has(capability));
            }

            if server.has("codeActionProvider") {
                ctx.set("supportedCodeAction", "quickfix refactor source");
            }
        }

        if let Some(editor) = doc.and_then(|d| self.docs.get(&d)).map(|d| &d.editor) {
            ctx.set("inSnippetMode", editor.in_snippet());

            ctx.set("hasNextTabstop", editor.has_next_tabstop());

            ctx.set("hasPrevTabstop", editor.has_prev_tabstop());

            ctx.set("inSnippetChoice", editor.snippet_choices().is_some());
        }

        let suggest = self
            .assist
            .suggest
            .as_ref()
            .filter(|s| text_focus && Some(s.doc) == doc);

        ctx.set("suggestWidgetVisible", suggest.is_some());

        ctx.set(
            "suggestWidgetMultipleSuggestions",
            suggest.is_some_and(|s| s.shown.len() > 1),
        );

        ctx.set(
            "suggestWidgetHasFocusedSuggestion",
            suggest.is_some_and(|s| !s.shown.is_empty()),
        );

        ctx.set("suggestionMakesTextEdit", suggest.is_some());

        // VS Code's default `editor.acceptSuggestionOnEnter: on`.
        ctx.set("acceptSuggestionOnEnter", true);

        let signature = self.assist.signature.as_ref().filter(|_| text_focus);

        ctx.set("parameterHintsVisible", signature.is_some());

        ctx.set(
            "parameterHintsMultipleSignatures",
            signature.is_some_and(|s| s.signatures.len() > 1),
        );

        let popup = self.assist.popup.as_ref().filter(|_| text_focus);

        ctx.set("editorHoverVisible", popup.is_some_and(|p| !p.marker));

        ctx.set("markersNavigationVisible", popup.is_some_and(|p| p.marker));

        let problems = self.sidebar_visible && self.side_view == SideView::Problems;

        ctx.set("problemsVisibility", problems);

        ctx.set("problemFocus", list_focus && problems);

        ctx.set(
            "reference-list.hasResult",
            !self.references.items.is_empty(),
        );

        ctx.set(
            "references-view.canNavigate",
            !self.references.items.is_empty(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores() {
        let s = |f: &str, w: &str| score(f, w, &w.to_lowercase());

        assert_eq!(s("print", "pr"), Some(0));

        assert_eq!(s("Print", "pr"), Some(1));

        assert_eq!(s("eprintln", "pl"), None);

        assert_eq!(s("to_string", "ts"), Some(2));

        assert_eq!(s("getValue", "gv"), Some(2));

        assert_eq!(s("abc", "x"), None);
    }

    #[test]
    fn dates() {
        // 2024-02-29 13:05:09 UTC, a Thursday.
        let t = 1_709_211_909;

        assert_eq!(date_variable("CURRENT_YEAR", t).as_deref(), Some("2024"));

        assert_eq!(date_variable("CURRENT_MONTH", t).as_deref(), Some("02"));

        assert_eq!(date_variable("CURRENT_DATE", t).as_deref(), Some("29"));

        assert_eq!(
            date_variable("CURRENT_DAY_NAME", t).as_deref(),
            Some("Thursday")
        );

        assert_eq!(date_variable("CURRENT_HOUR", t).as_deref(), Some("13"));

        assert_eq!(random_variable("UUID").map(|u| u.len()), Some(36));
    }
}
