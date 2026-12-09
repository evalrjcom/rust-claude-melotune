//! Keyboard shortcuts (v1.3.0): key combinations as text, the user's changes,
//! and the file they are kept in. The window turns them into FLTK shortcuts.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

const MAX_BYTES: u64 = 64 * 1024;

/// Keys that can be bound besides single characters and F1..F12.
const NAMED: [&str; 7] = ["Delete", "Backspace", "Insert", "Home", "End", "PageUp", "PageDown"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// F1..F12.
    Function(u8),
    Named(&'static str),
}

/// A key with its modifiers. `ctrl` means Command on macOS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

impl Binding {
    /// Reads "Ctrl+Shift+S", "F5", "Delete". Space, Enter, Escape, Tab, arrows
    /// and unmodified digits have fixed meanings and are refused.
    pub fn parse(text: &str) -> Option<Binding> {
        let (mut ctrl, mut shift, mut alt) = (false, false, false);
        let mut rest = text.trim();
        loop {
            if let Some(r) = rest.strip_prefix("Ctrl+") {
                (ctrl, rest) = (true, r);
            } else if let Some(r) = rest.strip_prefix("Shift+") {
                (shift, rest) = (true, r);
            } else if let Some(r) = rest.strip_prefix("Alt+") {
                (alt, rest) = (true, r);
            } else {
                break;
            }
        }
        let mut chars = rest.chars();
        let key = match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_graphic() => Key::Char(c.to_ascii_lowercase()),
            _ => match rest.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
                Some(n @ 1..=12) => Key::Function(n),
                _ => Key::Named(NAMED.iter().find(|n| n.eq_ignore_ascii_case(rest))?),
            },
        };
        let digit = matches!(key, Key::Char(c) if c.is_ascii_digit());
        (!digit || ctrl || alt).then_some(Binding { ctrl, shift, alt, key })
    }
}

impl fmt::Display for Binding {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (on, name) in [(self.ctrl, "Ctrl+"), (self.shift, "Shift+"), (self.alt, "Alt+")] {
            if on {
                f.write_str(name)?;
            }
        }
        match &self.key {
            Key::Char(c) => write!(f, "{}", c.to_ascii_uppercase()),
            Key::Function(n) => write!(f, "F{n}"),
            Key::Named(n) => f.write_str(n),
        }
    }
}

/// The user's changes to the default shortcuts, by command name. `None` means
/// the command was left without a key.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Overrides(BTreeMap<String, Option<Binding>>);

impl Overrides {
    pub fn decode(text: &str) -> Overrides {
        let mut map = BTreeMap::new();
        for line in text.lines().take(500) {
            let Some((name, key)) = line.split_once('=') else { continue };
            if key.is_empty() {
                map.insert(name.to_string(), None);
            } else if let Some(b) = Binding::parse(key) {
                map.insert(name.to_string(), Some(b));
            }
        }
        Overrides(map)
    }

    pub fn encode(&self) -> String {
        self.0
            .iter()
            .map(|(n, b)| format!("{n}={}\n", b.as_ref().map(ToString::to_string).unwrap_or_default()))
            .collect()
    }

    /// A missing or unreadable file means no changes.
    pub fn load(path: &Path) -> Overrides {
        let mut text = String::new();
        let read = File::open(path).and_then(|f| f.take(MAX_BYTES).read_to_string(&mut text));
        match read {
            Ok(_) => Overrides::decode(&text),
            Err(_) => Overrides::default(),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::project::atomic_write(path, |f| f.write_all(self.encode().as_bytes()))
    }

    /// The key of a command: the user's choice, else `default`.
    pub fn binding(&self, name: &str, default: &str) -> Option<Binding> {
        match self.0.get(name) {
            Some(chosen) => chosen.clone(),
            None => Binding::parse(default),
        }
    }

    /// Gives `name` a key, taking it away from any other command in `all`
    /// (pairs of name and default key).
    pub fn assign(&mut self, name: &str, key: Option<Binding>, all: &[(&str, &str)]) {
        if let Some(key) = &key {
            for (other, default) in all {
                if *other != name && self.binding(other, default).as_ref() == Some(key) {
                    self.0.insert((*other).to_string(), None);
                }
            }
        }
        self.0.insert(name.to_string(), key);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}
