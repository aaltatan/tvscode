//! Colour themes in VS Code's colour theme JSON format: `colors` for the workbench, `tokenColors`
//! (TextMate scopes) for the text, and `include` for a base theme. A VS Code theme file is
//! imported as it is.
//!
//! The built-in Dark+ and Light+ come from Code-OSS (MIT licence, copyright Microsoft). Keys a
//! theme leaves out fall back to VS Code's defaults for dark or light themes.

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::Value;

use crate::jsonc;

/// A colour, alpha already blended over the editor background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rgba(u8, u8, u8, u8);

/// The built-in themes: name, file, and the files it includes.
const BUILTIN: &[(&str, &str)] = &[
    (
        "Dark+",
        include_str!("../../../assets/themes/dark_plus.json"),
    ),
    (
        "Light+",
        include_str!("../../../assets/themes/light_plus.json"),
    ),
];

const BUILTIN_INCLUDES: &[(&str, &str)] = &[
    (
        "./dark_vs.json",
        include_str!("../../../assets/themes/dark_vs.json"),
    ),
    (
        "./light_vs.json",
        include_str!("../../../assets/themes/light_vs.json"),
    ),
];

/// VS Code's default colours (dark, light) for the keys tvscode draws with.
const DEFAULTS: &[(&str, &str, &str)] = &[
    ("editor.background", "#1e1e1e", "#ffffff"),
    ("editor.foreground", "#d4d4d4", "#000000"),
    ("editor.selectionBackground", "#264f78", "#add6ff"),
    ("editorLineNumber.foreground", "#858585", "#237893"),
    ("editorLineNumber.activeForeground", "#c6c6c6", "#0b216f"),
    ("editorIndentGuide.background1", "#404040", "#d3d3d3"),
    ("editorIndentGuide.activeBackground1", "#707070", "#939393"),
    ("editorBracketMatch.background", "#0064001a", "#0064001a"),
    ("editor.findMatchBackground", "#515c6a", "#a8ac94"),
    ("scrollbarSlider.background", "#79797966", "#64646466"),
    (
        "editorOverviewRuler.findMatchForeground",
        "#d186167e",
        "#d186167e",
    ),
    ("editorCursor.foreground", "#aeafad", "#000000"),
    (
        "editor.findMatchHighlightBackground",
        "#ea5c0055",
        "#ea5c0055",
    ),
    ("editorBracketHighlight.foreground1", "#ffd700", "#0431fa"),
    ("editorBracketHighlight.foreground2", "#da70d6", "#319331"),
    ("editorBracketHighlight.foreground3", "#179fff", "#7b3814"),
    ("editorWidget.background", "#252526", "#f3f3f3"),
    ("editorGroup.border", "#444444", "#e7e7e7"),
    ("editorGroupHeader.tabsBackground", "#252526", "#f3f3f3"),
    ("tab.activeForeground", "#ffffff", "#333333"),
    ("tab.inactiveBackground", "#2d2d2d", "#ececec"),
    ("tab.inactiveForeground", "#ffffff80", "#33333380"),
    ("sideBar.background", "#252526", "#f3f3f3"),
    ("sideBar.foreground", "#cccccc", "#616161"),
    ("descriptionForeground", "#ccccccb3", "#717171"),
    ("errorForeground", "#f48771", "#a1260d"),
    ("editorError.foreground", "#f14c4c", "#e51400"),
    ("editorWarning.foreground", "#cca700", "#bf8803"),
    ("editorInfo.foreground", "#3794ff", "#1a85ff"),
    ("editorSuggestWidget.background", "#252526", "#f3f3f3"),
    (
        "editorSuggestWidget.selectedBackground",
        "#04395e",
        "#0060c0",
    ),
    (
        "editorSuggestWidget.highlightForeground",
        "#2aaaff",
        "#0066bf",
    ),
    ("editorHoverWidget.background", "#252526", "#f3f3f3"),
    ("list.activeSelectionBackground", "#04395e", "#0060c0"),
    ("list.activeSelectionForeground", "#ffffff", "#ffffff"),
    ("list.inactiveSelectionBackground", "#37373d", "#e4e6f1"),
    ("list.highlightForeground", "#2aaaff", "#0066bf"),
    ("input.background", "#3c3c3c", "#ffffff"),
    ("input.foreground", "#cccccc", "#616161"),
    ("inputOption.activeBackground", "#2489db82", "#007fd433"),
    ("inputOption.activeForeground", "#ffffff", "#000000"),
    ("statusBar.background", "#007acc", "#007acc"),
    ("statusBar.foreground", "#ffffff", "#ffffff"),
    ("statusBar.noFolderBackground", "#68217a", "#68217a"),
];

/// tree-sitter capture names (most specific first) to the TextMate scope themes style.
const SCOPES: &[(&str, &str)] = &[
    ("comment", "comment"),
    ("string.escape", "constant.character.escape"),
    ("string.regexp", "string.regexp"),
    ("string.special.key", "variable.other.property"),
    ("string", "string"),
    ("character", "string"),
    ("escape", "constant.character.escape"),
    ("number", "constant.numeric"),
    ("float", "constant.numeric"),
    ("boolean", "constant.language"),
    ("constant.builtin", "constant.language"),
    ("constant.numeric", "constant.numeric"),
    ("constant", "variable.other.constant"),
    ("keyword.operator", "keyword.operator"),
    ("keyword.control", "keyword.control"),
    ("keyword.return", "keyword.control"),
    ("keyword.conditional", "keyword.control"),
    ("keyword.repeat", "keyword.control"),
    ("keyword.import", "keyword.control"),
    ("keyword.exception", "keyword.control"),
    ("keyword.directive", "keyword.control"),
    ("keyword.function", "storage.type"),
    ("keyword.type", "storage.type"),
    ("keyword.storage", "storage.modifier"),
    ("keyword.modifier", "storage.modifier"),
    ("keyword", "keyword"),
    ("conditional", "keyword.control"),
    ("repeat", "keyword.control"),
    ("include", "keyword.control"),
    ("exception", "keyword.control"),
    ("operator", "keyword.operator"),
    ("function.macro", "entity.name.function"),
    ("function.method", "entity.name.function"),
    ("function.builtin", "support.function"),
    ("function", "entity.name.function"),
    ("method", "entity.name.function"),
    ("constructor", "entity.name.type"),
    ("type.builtin", "entity.name.type"),
    ("type", "entity.name.type"),
    ("tag.attribute", "entity.other.attribute-name"),
    ("attribute", "entity.other.attribute-name"),
    ("tag", "entity.name.tag"),
    ("property", "variable.other.property"),
    ("field", "variable.other.property"),
    ("variable.parameter", "variable.parameter"),
    ("variable.builtin", "variable.language"),
    ("variable.member", "variable.other.property"),
    ("variable", "variable"),
    ("parameter", "variable.parameter"),
    ("label", "entity.name.label"),
    ("namespace", "entity.name.namespace"),
    ("module", "entity.name.namespace"),
    ("punctuation", "punctuation"),
    ("text.title", "markup.heading"),
    ("markup.heading", "markup.heading"),
    ("text.literal", "markup.inline.raw"),
    ("markup.raw", "markup.inline.raw"),
    ("text.uri", "markup.underline.link"),
    ("text.reference", "markup.underline.link"),
    ("markup.link", "markup.underline.link"),
    ("text.emphasis", "markup.italic"),
    ("markup.italic", "markup.italic"),
    ("text.strong", "markup.bold"),
    ("markup.bold", "markup.bold"),
    ("embedded", "meta.embedded"),
];

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: String,
    pub dark: bool,
    colors: HashMap<String, Rgba>,
    /// (TextMate scope selector, foreground), in file order: later rules win ties.
    rules: Vec<(String, Rgba)>,
    tokens: RefCell<HashMap<String, Option<Rgb>>>,
}

impl Default for Theme {
    fn default() -> Self {
        Self::builtin("Dark+").unwrap_or_else(|| Self {
            name: "Dark+".into(),
            dark: true,
            colors: HashMap::new(),
            rules: Vec::new(),
            tokens: RefCell::default(),
        })
    }
}

impl Theme {
    pub fn builtin_names() -> impl Iterator<Item = &'static str> {
        BUILTIN.iter().map(|(name, _)| *name)
    }

    pub fn builtin(name: &str) -> Option<Theme> {
        let (_, src) = BUILTIN.iter().find(|(n, _)| *n == name)?;

        Self::parse(src, &|path| {
            BUILTIN_INCLUDES
                .iter()
                .find(|(p, _)| *p == path)
                .map(|(_, s)| (*s).to_string())
        })
        .ok()
    }

    /// Parses a VS Code colour theme. `include` reads an included file by the path the theme
    /// gives (relative to the theme file).
    pub fn parse(src: &str, include: &dyn Fn(&str) -> Option<String>) -> Result<Theme, String> {
        let mut colors = HashMap::new();

        let mut rules = Vec::new();

        let mut name = None;

        // Base themes first, so the including theme's colours and rules come later and win.
        let mut chain = vec![jsonc::parse(src)?];

        while let Some(path) = chain.last().and_then(|v| v["include"].as_str()) {
            if chain.len() > 8 {
                return Err("include nests too deep".into());
            }

            let text = include(path).ok_or_else(|| format!("cannot read {path}"))?;

            chain.push(jsonc::parse(&text)?);
        }

        for value in chain.iter().rev() {
            name = value["name"].as_str().or(name);

            if let Some(map) = value["colors"].as_object() {
                for (key, v) in map {
                    if let Some(c) = v.as_str().and_then(parse_color) {
                        colors.insert(key.clone(), c);
                    }
                }
            }

            for rule in value["tokenColors"].as_array().into_iter().flatten() {
                add_rules(&mut rules, rule);
            }
        }

        let background = colors
            .get("editor.background")
            .copied()
            .unwrap_or(Rgba(0x1e, 0x1e, 0x1e, 0xff));

        let dark = luminance(background) < 0.5;

        Ok(Theme {
            name: name.unwrap_or("Unnamed").to_string(),
            dark,
            colors,
            rules,
            tokens: RefCell::default(),
        })
    }

    /// A workbench colour, from the theme or VS Code's default, blended over the background.
    pub fn color(&self, key: &str) -> Rgb {
        let raw = self.colors.get(key).copied().or_else(|| {
            DEFAULTS
                .iter()
                .find(|(k, ..)| *k == key)
                .and_then(|(_, dark, light)| parse_color(if self.dark { dark } else { light }))
        });

        let background = self.raw_background();

        blend(raw.unwrap_or(background), background)
    }

    /// Whether the theme or the defaults have `key`, for optional colours like the fourth
    /// bracket colour.
    pub fn has_color(&self, key: &str) -> bool {
        self.colors.get(key).is_some_and(|c| c.3 != 0) || DEFAULTS.iter().any(|(k, ..)| *k == key)
    }

    fn raw_background(&self) -> Rgba {
        self.colors
            .get("editor.background")
            .copied()
            .unwrap_or(if self.dark {
                Rgba(0x1e, 0x1e, 0x1e, 0xff)
            } else {
                Rgba(0xff, 0xff, 0xff, 0xff)
            })
    }

    /// The foreground for a highlight capture (`keyword`, `function.method`, ...). Bracket
    /// scopes (`bracket.N`) use the bracket pair colours. Cached per capture name.
    pub fn token(&self, capture: &str) -> Option<Rgb> {
        if let Some(found) = self.tokens.borrow().get(capture) {
            return *found;
        }

        let found = match capture.strip_prefix("bracket.") {
            Some(n) => self.bracket(n.parse().unwrap_or(1)),
            None => self.resolve(capture),
        };

        self.tokens.borrow_mut().insert(capture.to_string(), found);

        found
    }

    /// Bracket pair colour `level` (1-based), cycling through the colours the theme has.
    fn bracket(&self, level: usize) -> Option<Rgb> {
        let count = (1..=6)
            .take_while(|i| self.has_color(&format!("editorBracketHighlight.foreground{i}")))
            .count();

        (count > 0).then(|| {
            self.color(&format!(
                "editorBracketHighlight.foreground{}",
                (level - 1) % count + 1
            ))
        })
    }

    fn resolve(&self, capture: &str) -> Option<Rgb> {
        let scope = SCOPES
            .iter()
            .find(|(c, _)| capture == *c || capture.starts_with(&format!("{c}.")))
            .map(|(_, s)| *s)?;

        // The most specific selector that is a prefix of the scope; later rules win ties.
        let mut best: Option<(usize, Rgba)> = None;

        for (selector, color) in &self.rules {
            let matches = scope == selector || scope.starts_with(&format!("{selector}."));

            let specificity = selector.split('.').count();

            if matches && best.is_none_or(|(s, _)| specificity >= s) {
                best = Some((specificity, *color));
            }
        }

        best.map(|(_, c)| blend(c, self.raw_background()))
    }
}

/// Rules of one `tokenColors` entry. Descendant selectors (`a b`) are skipped: a capture has a
/// single scope, not a stack.
fn add_rules(rules: &mut Vec<(String, Rgba)>, rule: &Value) {
    let Some(color) = rule["settings"]["foreground"]
        .as_str()
        .and_then(parse_color)
    else {
        return;
    };

    let selectors: Vec<&str> = match &rule["scope"] {
        Value::String(s) => s.split(',').collect(),
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };

    for s in selectors {
        let s = s.trim();

        if !s.is_empty() && !s.contains(' ') {
            rules.push((s.to_string(), color));
        }
    }
}

/// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`.
fn parse_color(s: &str) -> Option<Rgba> {
    let hex = s.strip_prefix('#')?;

    let digit = |i: usize, len: usize| u8::from_str_radix(hex.get(i..i + len)?, 16).ok();

    match hex.len() {
        3 | 4 => {
            let d = |i| digit(i, 1).map(|v| v * 17);

            Some(Rgba(
                d(0)?,
                d(1)?,
                d(2)?,
                if hex.len() == 4 { d(3)? } else { 255 },
            ))
        }
        6 | 8 => Some(Rgba(
            digit(0, 2)?,
            digit(2, 2)?,
            digit(4, 2)?,
            if hex.len() == 8 { digit(6, 2)? } else { 255 },
        )),
        _ => None,
    }
}

fn blend(c: Rgba, background: Rgba) -> Rgb {
    let mix = |a: u8, b: u8| {
        ((u16::from(a) * u16::from(c.3) + u16::from(b) * (255 - u16::from(c.3))) / 255) as u8
    };

    Rgb(
        mix(c.0, background.0),
        mix(c.1, background.1),
        mix(c.2, background.2),
    )
}

fn luminance(c: Rgba) -> f32 {
    (0.299 * f32::from(c.0) + 0.587 * f32::from(c.1) + 0.114 * f32::from(c.2)) / 255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_themes_load_with_their_includes() {
        let dark = Theme::builtin("Dark+").unwrap();

        assert!(dark.dark);

        assert_eq!(dark.color("editor.background"), Rgb(0x1e, 0x1e, 0x1e));

        // Not in the file: VS Code's default.
        assert_eq!(dark.color("statusBar.background"), Rgb(0x00, 0x7a, 0xcc));

        // Dark+ keyword blue, control flow purple, function yellow, string orange, type teal.
        assert_eq!(dark.token("keyword"), Some(Rgb(0x56, 0x9c, 0xd6)));

        assert_eq!(dark.token("keyword.return"), Some(Rgb(0xc5, 0x86, 0xc0)));

        assert_eq!(dark.token("function.method"), Some(Rgb(0xdc, 0xdc, 0xaa)));

        assert_eq!(dark.token("string"), Some(Rgb(0xce, 0x91, 0x78)));

        assert_eq!(dark.token("type"), Some(Rgb(0x4e, 0xc9, 0xb0)));

        assert_eq!(dark.token("comment"), Some(Rgb(0x6a, 0x99, 0x55)));

        assert_eq!(dark.token("bracket.1"), Some(Rgb(0xff, 0xd7, 0x00)));

        assert_eq!(
            dark.token("bracket.4"),
            Some(Rgb(0xff, 0xd7, 0x00)),
            "three colours cycle"
        );

        let light = Theme::builtin("Light+").unwrap();

        assert!(!light.dark);

        assert_eq!(light.color("editor.background"), Rgb(0xff, 0xff, 0xff));

        assert_eq!(light.token("keyword"), Some(Rgb(0x00, 0x00, 0xff)));
    }

    #[test]
    fn imports_a_vs_code_theme_with_alpha_and_comments() {
        let src = r##"{
            // a user theme
            "name": "Mine",
            "include": "./base.json",
            "colors": { "editor.background": "#102030", "editor.selectionBackground": "#ffffff80", },
            "tokenColors": [
                { "scope": "keyword", "settings": { "foreground": "#ff0000" } },
                { "scope": ["keyword.control", "meta.x keyword"], "settings": { "foreground": "#00ff00" } },
            ]
        }"##;

        let base = r##"{ "tokenColors": [ { "scope": "keyword, string", "settings": { "foreground": "#0000ff" } } ] }"##;

        let theme = Theme::parse(src, &|p| (p == "./base.json").then(|| base.to_string())).unwrap();

        assert_eq!(theme.name, "Mine");

        assert!(theme.dark);

        assert_eq!(
            theme.color("editor.selectionBackground"),
            Rgb(0x87, 0x8f, 0x97)
        );

        assert_eq!(
            theme.token("keyword"),
            Some(Rgb(0xff, 0, 0)),
            "the including theme wins"
        );

        assert_eq!(theme.token("keyword.conditional"), Some(Rgb(0, 0xff, 0)));

        assert_eq!(theme.token("string"), Some(Rgb(0, 0, 0xff)));

        assert!(Theme::parse("{ \"include\": \"./missing.json\" }", &|_| None).is_err());
    }
}
