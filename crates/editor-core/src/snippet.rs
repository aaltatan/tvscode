//! VS Code's snippet syntax: tabstops, placeholders, choices, variables and transforms.
//!
//! Text that does not parse as snippet syntax is kept as written, as VS Code does.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;

/// A parsed snippet.
#[derive(Clone, Debug)]
pub struct Snippet {
    nodes: Vec<Node>,
}

#[derive(Clone, Debug)]
enum Node {
    Text(String),
    Tabstop {
        index: u32,
        /// A placeholder's default text, which may hold more tabstops.
        children: Vec<Node>,
        choices: Option<Vec<String>>,
        transform: Option<Transform>,
    },
    Variable {
        name: String,
        default: Option<Vec<Node>>,
        transform: Option<Transform>,
    },
}

/// `/regex/format/flags`.
#[derive(Clone, Debug)]
pub struct Transform {
    regex: Regex,
    format: Vec<Format>,
    global: bool,
}

#[derive(Clone, Debug)]
enum Format {
    Text(String),
    Group(usize),
    Case(usize, String),
    /// `${1:+if}`, `${1:-else}`, `${1:?if:else}` and `${1:else}`.
    Conditional(usize, String, String),
}

impl Transform {
    /// Applies the transform to `value`, as VS Code's `Transform.resolve`.
    pub fn apply(&self, value: &str) -> String {
        let mut out = String::new();

        let mut last = 0;

        for caps in self.regex.captures_iter(value) {
            let Some(whole) = caps.get(0) else {
                continue;
            };

            out.push_str(&value[last..whole.start()]);

            for item in &self.format {
                let group = |i: &usize| caps.get(*i).map_or("", |m| m.as_str());

                match item {
                    Format::Text(t) => out.push_str(t),
                    Format::Group(i) => out.push_str(group(i)),
                    Format::Case(i, case) => out.push_str(&change_case(group(i), case)),
                    Format::Conditional(i, then, otherwise) => {
                        out.push_str(if group(i).is_empty() { otherwise } else { then })
                    }
                }
            }

            last = whole.end();

            if !self.global {
                break;
            }
        }

        out.push_str(&value[last..]);

        out
    }
}

fn change_case(s: &str, case: &str) -> String {
    let words = || {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
    };

    let capitalize = |w: &str| {
        let mut chars = w.chars();

        chars.next().map_or(String::new(), |c| {
            c.to_uppercase().chain(chars.as_str().chars()).collect()
        })
    };

    match case {
        "upcase" => s.to_uppercase(),
        "downcase" => s.to_lowercase(),
        "capitalize" => capitalize(s),
        "pascalcase" => words().map(|w| capitalize(&w.to_lowercase())).collect(),
        "camelcase" => {
            let pascal: String = words().map(|w| capitalize(&w.to_lowercase())).collect();

            let mut chars = pascal.chars();

            chars.next().map_or(String::new(), |c| {
                c.to_lowercase().chain(chars.as_str().chars()).collect()
            })
        }
        _ => s.to_string(),
    }
}

/// A snippet expanded for one insertion point.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expanded {
    pub text: String,
    /// Char ranges within `text` of each tabstop, by index. `$0` is the final cursor.
    pub stops: BTreeMap<u32, Vec<(usize, usize)>>,
    /// Choices offered at a tabstop.
    pub choices: BTreeMap<u32, Vec<String>>,
    /// Tabstop occurrences with a transform: the index and the occurrence's place in `stops`.
    pub transformed: BTreeSet<(u32, usize)>,
}

/// How expanded text fits where it goes: the line's indentation after each line break, one
/// indent unit for each tab, and the document's line ending.
pub struct Whitespace<'a> {
    pub indent: &'a str,
    pub tab: &'a str,
    pub eol: &'a str,
}

impl Snippet {
    pub fn parse(source: &str) -> Self {
        let chars: Vec<char> = source.chars().collect();

        let mut parser = Parser { chars, pos: 0 };

        Self {
            nodes: parser.nodes(&[]),
        }
    }

    /// Plain text, inserted as written: a completion that is not a snippet.
    pub fn text(text: &str) -> Self {
        Self {
            nodes: vec![Node::Text(text.to_string())],
        }
    }

    /// The tabstop transforms, applied to a tabstop's text when the cursor leaves it.
    pub fn transforms(&self) -> BTreeMap<u32, Transform> {
        let mut out = BTreeMap::new();

        collect_transforms(&self.nodes, &mut out);

        out
    }

    /// Whether inserting this snippet needs a snippet session: it has a tabstop other than `$0`.
    pub fn has_placeholders(&self) -> bool {
        fn any(nodes: &[Node]) -> bool {
            nodes.iter().any(|n| match n {
                Node::Tabstop {
                    index, children, ..
                } => *index > 0 || any(children),
                Node::Variable { default, .. } => default.as_deref().is_some_and(any),
                Node::Text(_) => false,
            })
        }

        any(&self.nodes)
    }

    /// Expands the snippet. `variable` resolves variable names; an unknown variable without a
    /// default becomes a placeholder holding its name, as in VS Code.
    pub fn expand(&self, variable: &dyn Fn(&str) -> Option<String>, ws: &Whitespace) -> Expanded {
        // Every occurrence of a tabstop shows the text of the first one that has a placeholder.
        let mut defaults: BTreeMap<u32, Vec<Node>> = BTreeMap::new();

        collect_defaults(&self.nodes, &mut defaults);

        let mut max = 0;

        max_index(&self.nodes, &mut max);

        let mut out = Emitter {
            text: String::new(),
            len: 0,
            expanded: Expanded::default(),
            defaults,
            variable,
            ws,
            next_index: max + 1,
            depth: 0,
        };

        out.nodes(&self.nodes);

        let mut expanded = out.expanded;

        expanded.text = out.text;

        // Without `$0`, the final cursor goes at the end.
        expanded
            .stops
            .entry(0)
            .or_insert_with(|| vec![(out.len, out.len)]);

        expanded
    }
}

fn collect_transforms(nodes: &[Node], out: &mut BTreeMap<u32, Transform>) {
    for node in nodes {
        match node {
            Node::Tabstop {
                index,
                children,
                transform,
                ..
            } => {
                if let Some(t) = transform {
                    out.entry(*index).or_insert_with(|| t.clone());
                }

                collect_transforms(children, out);
            }
            Node::Variable {
                default: Some(d), ..
            } => collect_transforms(d, out),
            _ => {}
        }
    }
}

fn collect_defaults(nodes: &[Node], out: &mut BTreeMap<u32, Vec<Node>>) {
    for node in nodes {
        match node {
            Node::Tabstop {
                index,
                children,
                choices,
                ..
            } => {
                if !out.contains_key(index) {
                    if let Some(first) = choices.as_ref().and_then(|c| c.first()) {
                        out.insert(*index, vec![Node::Text(first.clone())]);
                    } else if !children.is_empty() {
                        out.insert(*index, children.clone());
                    }
                }

                collect_defaults(children, out);
            }
            Node::Variable {
                default: Some(d), ..
            } => collect_defaults(d, out),
            _ => {}
        }
    }
}

fn max_index(nodes: &[Node], max: &mut u32) {
    for node in nodes {
        match node {
            Node::Tabstop {
                index, children, ..
            } => {
                *max = (*max).max(*index);

                max_index(children, max);
            }
            Node::Variable {
                default: Some(d), ..
            } => max_index(d, max),
            _ => {}
        }
    }
}

struct Emitter<'a> {
    text: String,
    /// `text`'s length in chars.
    len: usize,
    expanded: Expanded,
    defaults: BTreeMap<u32, Vec<Node>>,
    variable: &'a dyn Fn(&str) -> Option<String>,
    ws: &'a Whitespace<'a>,
    next_index: u32,
    /// Placeholders nest; a tabstop's default is not expanded inside itself.
    depth: usize,
}

impl Emitter<'_> {
    fn push_raw(&mut self, s: &str) {
        self.text.push_str(s);

        self.len += s.chars().count();
    }

    /// Snippet text, with whitespace fitted to where it goes.
    fn push_text(&mut self, s: &str) {
        let mut first = true;

        for line in s.split('\n') {
            if !first {
                let eol = self.ws.eol;

                let indent = self.ws.indent;

                self.push_raw(eol);

                self.push_raw(indent);
            }

            first = false;

            let line = line.strip_suffix('\r').unwrap_or(line);

            let line = line.replace('\t', self.ws.tab);

            self.push_raw(&line);
        }
    }

    fn nodes(&mut self, nodes: &[Node]) {
        for node in nodes {
            self.node(node);
        }
    }

    fn node(&mut self, node: &Node) {
        match node {
            Node::Text(t) => self.push_text(t),
            Node::Tabstop {
                index,
                choices,
                transform,
                ..
            } => {
                let start = self.len;

                // Nested defaults stop at a sane depth, e.g. for `${1:${1:x}}`.
                if self.depth < 8
                    && let Some(children) = self.defaults.get(index).cloned()
                {
                    self.depth += 1;

                    self.nodes(&children);

                    self.depth -= 1;
                }

                let end = self.len;

                let ranges = self.expanded.stops.entry(*index).or_default();

                ranges.push((start, end));

                if transform.is_some() {
                    let nth = ranges.len() - 1;

                    self.expanded.transformed.insert((*index, nth));
                }

                if let Some(c) = choices {
                    self.expanded.choices.entry(*index).or_insert(c.clone());
                }
            }
            Node::Variable {
                name,
                default,
                transform,
            } => match (self.variable)(name) {
                Some(value) => {
                    let value = transform
                        .as_ref()
                        .map_or(value.clone(), |t| t.apply(&value));

                    self.push_raw(&value);
                }
                None => match default {
                    Some(d) => self.nodes(d),
                    None => {
                        let start = self.len;

                        self.push_raw(name);

                        let index = self.next_index;

                        self.next_index += 1;

                        self.expanded
                            .stops
                            .entry(index)
                            .or_default()
                            .push((start, self.len));
                    }
                },
            },
        }
    }
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;

            true
        } else {
            false
        }
    }

    /// Nodes up to one of `stop` (not consumed) or the end.
    fn nodes(&mut self, stop: &[char]) -> Vec<Node> {
        let mut nodes = Vec::new();

        let mut text = String::new();

        while let Some(c) = self.peek() {
            if stop.contains(&c) {
                break;
            }

            if c == '\\' {
                self.pos += 1;

                match self.peek() {
                    // `\$`, `\}` and `\\` escape; other backslashes are text.
                    Some(n @ ('$' | '}' | '\\')) => {
                        text.push(n);

                        self.pos += 1;
                    }
                    _ => text.push('\\'),
                }

                continue;
            }

            if c == '$' {
                let start = self.pos;

                if let Some(node) = self.dollar() {
                    if !text.is_empty() {
                        nodes.push(Node::Text(std::mem::take(&mut text)));
                    }

                    nodes.push(node);
                } else {
                    // Not snippet syntax: the `$` is text.
                    self.pos = start + 1;

                    text.push('$');
                }

                continue;
            }

            text.push(c);

            self.pos += 1;
        }

        if !text.is_empty() {
            nodes.push(Node::Text(text));
        }

        nodes
    }

    fn int(&mut self) -> Option<u32> {
        let start = self.pos;

        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }

        self.chars[start..self.pos]
            .iter()
            .collect::<String>()
            .parse()
            .ok()
    }

    fn name(&mut self) -> Option<String> {
        let start = self.pos;

        if !self
            .peek()
            .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        {
            return None;
        }

        while self
            .peek()
            .is_some_and(|c| c == '_' || c.is_ascii_alphanumeric())
        {
            self.pos += 1;
        }

        Some(self.chars[start..self.pos].iter().collect())
    }

    /// A `$...` construct at the cursor, or `None` (cursor unspecified) when it is not one.
    fn dollar(&mut self) -> Option<Node> {
        self.pos += 1;

        if let Some(index) = self.int() {
            return Some(Node::Tabstop {
                index,
                children: Vec::new(),
                choices: None,
                transform: None,
            });
        }

        if let Some(name) = self.name() {
            return Some(Node::Variable {
                name,
                default: None,
                transform: None,
            });
        }

        if !self.eat('{') {
            return None;
        }

        if let Some(index) = self.int() {
            if self.eat('}') {
                return Some(Node::Tabstop {
                    index,
                    children: Vec::new(),
                    choices: None,
                    transform: None,
                });
            }

            if self.eat(':') {
                let children = self.nodes(&['}']);

                return self.eat('}').then_some(Node::Tabstop {
                    index,
                    children,
                    choices: None,
                    transform: None,
                });
            }

            if self.eat('|') {
                let choices = self.choices()?;

                return Some(Node::Tabstop {
                    index,
                    children: Vec::new(),
                    choices: Some(choices),
                    transform: None,
                });
            }

            if self.peek() == Some('/') {
                let transform = self.transform()?;

                return Some(Node::Tabstop {
                    index,
                    children: Vec::new(),
                    choices: None,
                    transform: Some(transform),
                });
            }

            return None;
        }

        let name = self.name()?;

        if self.eat('}') {
            return Some(Node::Variable {
                name,
                default: None,
                transform: None,
            });
        }

        if self.eat(':') {
            let default = self.nodes(&['}']);

            return self.eat('}').then_some(Node::Variable {
                name,
                default: Some(default),
                transform: None,
            });
        }

        if self.peek() == Some('/') {
            let transform = self.transform()?;

            return Some(Node::Variable {
                name,
                default: None,
                transform: Some(transform),
            });
        }

        None
    }

    /// `a,b,c|}` after `${1|`.
    fn choices(&mut self) -> Option<Vec<String>> {
        let mut choices = Vec::new();

        let mut current = String::new();

        loop {
            let c = self.peek()?;

            self.pos += 1;

            match c {
                '\\' => {
                    let n = self.peek()?;

                    if matches!(n, ',' | '|' | '\\' | '$' | '}') {
                        current.push(n);

                        self.pos += 1;
                    } else {
                        current.push('\\');
                    }
                }
                ',' => choices.push(std::mem::take(&mut current)),
                '|' => {
                    if !self.eat('}') {
                        return None;
                    }

                    choices.push(current);

                    return Some(choices);
                }
                c => current.push(c),
            }
        }
    }

    /// Text up to an unescaped `/`, which is consumed. Escaped `/` loses its backslash.
    fn until_slash(&mut self) -> Option<String> {
        let mut out = String::new();

        loop {
            let c = self.peek()?;

            self.pos += 1;

            match c {
                '\\' if self.peek() == Some('/') => {
                    out.push('/');

                    self.pos += 1;
                }
                '/' => return Some(out),
                c => out.push(c),
            }
        }
    }

    /// `/regex/format/flags}`.
    fn transform(&mut self) -> Option<Transform> {
        self.pos += 1;

        let regex = self.until_slash()?;

        let format = self.format()?;

        let mut flags = String::new();

        loop {
            let c = self.peek()?;

            self.pos += 1;

            if c == '}' {
                break;
            }

            flags.push(c);
        }

        let mut builder = regex::RegexBuilder::new(&regex);

        builder.case_insensitive(flags.contains('i'));

        builder.multi_line(flags.contains('m'));

        Some(Transform {
            regex: builder.build().ok()?,
            format,
            global: flags.contains('g'),
        })
    }

    /// Format items up to the `/` that ends them, which is consumed.
    fn format(&mut self) -> Option<Vec<Format>> {
        let mut items = Vec::new();

        let mut text = String::new();

        loop {
            let c = self.peek()?;

            if c == '/' {
                self.pos += 1;

                break;
            }

            if c == '\\' {
                self.pos += 1;

                let n = self.peek()?;

                match n {
                    '/' | '$' | '\\' | '}' => text.push(n),
                    'n' => text.push('\n'),
                    't' => text.push('\t'),
                    n => {
                        text.push('\\');

                        text.push(n);
                    }
                }

                self.pos += 1;

                continue;
            }

            if c == '$' {
                let start = self.pos;

                if let Some(item) = self.format_item() {
                    if !text.is_empty() {
                        items.push(Format::Text(std::mem::take(&mut text)));
                    }

                    items.push(item);

                    continue;
                }

                self.pos = start;
            }

            text.push(c);

            self.pos += 1;
        }

        if !text.is_empty() {
            items.push(Format::Text(text));
        }

        Some(items)
    }

    fn format_item(&mut self) -> Option<Format> {
        self.pos += 1;

        if let Some(i) = self.int() {
            return Some(Format::Group(i as usize));
        }

        if !self.eat('{') {
            return None;
        }

        let i = self.int()? as usize;

        if self.eat('}') {
            return Some(Format::Group(i));
        }

        if !self.eat(':') {
            return None;
        }

        let text_until = |p: &mut Parser, stops: &[char]| -> Option<String> {
            let mut out = String::new();

            loop {
                let c = p.peek()?;

                if stops.contains(&c) {
                    return Some(out);
                }

                p.pos += 1;

                if c == '\\'
                    && let Some(n) = p.peek()
                {
                    out.push(n);

                    p.pos += 1;

                    continue;
                }

                out.push(c);
            }
        };

        let item = match self.peek()? {
            '/' => {
                self.pos += 1;

                Format::Case(i, self.name()?)
            }
            '+' => {
                self.pos += 1;

                Format::Conditional(i, text_until(self, &['}'])?, String::new())
            }
            '-' => {
                self.pos += 1;

                Format::Conditional(i, String::new(), text_until(self, &['}'])?)
            }
            '?' => {
                self.pos += 1;

                let then = text_until(self, &[':'])?;

                self.pos += 1;

                Format::Conditional(i, then, text_until(self, &['}'])?)
            }
            _ => Format::Conditional(i, String::new(), text_until(self, &['}'])?),
        };

        self.eat('}').then_some(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Whitespace = Whitespace {
        indent: "",
        tab: "\t",
        eol: "\n",
    };

    fn expand(s: &str) -> Expanded {
        let vars = |name: &str| match name {
            "TM_FILENAME" => Some("main.rs".to_string()),
            "EMPTY" => Some(String::new()),
            _ => None,
        };

        Snippet::parse(s).expand(&vars, &PLAIN)
    }

    /// The text with each tabstop range marked `[n:...]`, for readable expectations.
    fn marked(s: &str) -> String {
        let e = expand(s);

        let ranges: Vec<(u32, usize, usize)> = e
            .stops
            .iter()
            .flat_map(|(i, r)| r.iter().map(move |&(a, b)| (*i, a, b)))
            .collect();

        let chars: Vec<char> = e.text.chars().collect();

        let mut out = String::new();

        for i in 0..=chars.len() {
            let mut ends: Vec<_> = ranges.iter().filter(|r| r.2 == i && r.1 < r.2).collect();

            // Inner ranges close first.
            ends.sort_by_key(|r| std::cmp::Reverse(r.1));

            out.push_str(&"]".repeat(ends.len()));

            for r in ranges.iter().filter(|r| r.1 == i && r.2 == i) {
                out.push_str(&format!("[{}:]", r.0));
            }

            let mut opens: Vec<_> = ranges.iter().filter(|r| r.1 == i && r.2 > i).collect();

            // Outer ranges open first.
            opens.sort_by_key(|r| std::cmp::Reverse(r.2));

            for r in opens {
                out.push_str(&format!("[{}:", r.0));
            }

            if let Some(c) = chars.get(i) {
                out.push(*c);
            }
        }

        out
    }

    #[test]
    fn expansion_table() {
        let cases = [
            ("plain", "plain[0:]"),
            ("a$1b$0", "a[1:]b[0:]"),
            ("${1:one} ${2:two}", "[1:one] [2:two][0:]"),
            ("${1:x} $1", "[1:x] [1:x][0:]"),
            ("${1:a ${2:b}}", "[1:a [2:b]][0:]"),
            ("${1|yes,no|}", "[1:yes][0:]"),
            ("$TM_FILENAME", "main.rs[0:]"),
            ("${TM_FILENAME/(.*)\\..*/$1/}", "main[0:]"),
            ("${UNKNOWN:def}", "def[0:]"),
            ("$UNKNOWN", "[1:UNKNOWN][0:]"),
            ("\\$1 \\} \\\\", "$1 } \\[0:]"),
            ("$ ${ x", "$ ${ x[0:]"),
            ("${1:unclosed", "${1:unclosed[0:]"),
            ("${TM_FILENAME/(.)/${1:/upcase}/}", "Main.rs[0:]"),
            ("${TM_FILENAME/(z)?/${1:?Z:none}/}", "nonemain.rs[0:]"),
            ("${TM_FILENAME/[a-z]/X/g}", "XXXX.XX[0:]"),
        ];

        for (source, expected) in cases {
            assert_eq!(marked(source), expected, "{source}");
        }
    }

    #[test]
    fn whitespace_fits_the_line() {
        let ws = Whitespace {
            indent: "    ",
            tab: "  ",
            eol: "\r\n",
        };

        let e = Snippet::parse("if {\n\t$0\n}").expand(&|_| None, &ws);

        assert_eq!(e.text, "if {\r\n      \r\n    }");

        assert_eq!(e.stops[&0], vec![(12, 12)]);
    }

    #[test]
    fn choices_and_cases() {
        let e = expand("${1|a\\,b,c|}");

        assert_eq!(e.choices[&1], vec!["a,b".to_string(), "c".to_string()]);

        assert_eq!(change_case("foo_bar baz", "camelcase"), "fooBarBaz");

        assert_eq!(change_case("foo_bar", "pascalcase"), "FooBar");

        assert!(!Snippet::parse("a$0").has_placeholders());

        assert!(Snippet::parse("${1:a}").has_placeholders());
    }
}
