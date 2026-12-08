//! v1.3.0: keyboard shortcuts with a searchable command list, and the custom
//! scale editor.

use super::dialogs::center;
use fltk::enums::{Align, CallbackTrigger, Event, Key, Shortcut};
use fltk::{app, browser, button, frame, input, prelude::*, valuator, window};
use melotune::music::{Scale, ScaleKind, NOTE_NAMES};
use melotune::shortcuts::{self, Binding, Overrides};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

const NAMED: [(&str, Key); 7] = [
    ("Delete", Key::Delete),
    ("Backspace", Key::BackSpace),
    ("Insert", Key::Insert),
    ("Home", Key::Home),
    ("End", Key::End),
    ("PageUp", Key::PageUp),
    ("PageDown", Key::PageDown),
];

fn file() -> Option<PathBuf> {
    Some(melotune::recovery::data_dir()?.join("shortcuts.cfg"))
}

pub fn load() -> Overrides {
    file().map(|p| Overrides::load(&p)).unwrap_or_default()
}

/// The FLTK form of a binding; "Ctrl" is Command on macOS.
pub fn to_fltk(binding: Option<Binding>) -> Shortcut {
    let Some(b) = binding else { return Shortcut::None };
    let mut s = match b.key {
        shortcuts::Key::Char(c) => Shortcut::from_char(c),
        shortcuts::Key::Function(n) => Shortcut::from_key(Key::from_i32(Key::F1.bits() + i32::from(n) - 1)),
        shortcuts::Key::Named(name) => {
            NAMED.iter().find(|k| k.0 == name).map_or(Shortcut::None, |k| Shortcut::from_key(k.1))
        }
    };
    for (on, bit) in [(b.ctrl, Shortcut::Command), (b.shift, Shortcut::Shift), (b.alt, Shortcut::Alt)] {
        if on {
            s |= bit;
        }
    }
    s
}

/// The binding for the key being pressed, if it can be used.
fn pressed() -> Option<Binding> {
    let key = app::event_key();
    let code = key.bits();
    let name = if (0x21..0x7f).contains(&code) {
        char::from(code as u8).to_string()
    } else if (Key::F1.bits()..=Key::F12.bits()).contains(&code) {
        format!("F{}", code - Key::F1.bits() + 1)
    } else {
        NAMED.iter().find(|k| k.1 == key)?.0.to_string()
    };
    let state = app::event_state();
    let mut text = String::new();
    for (on, prefix) in [
        (state.contains(Shortcut::Command), "Ctrl+"),
        (state.contains(Shortcut::Shift), "Shift+"),
        (state.contains(Shortcut::Alt), "Alt+"),
    ] {
        if on {
            text.push_str(prefix);
        }
    }
    text.push_str(&name);
    Binding::parse(&text)
}

fn run_modal(win: &window::Window) {
    while win.shown() {
        if !app::wait() {
            break;
        }
    }
}

/// Waits for a key combination; Escape or closing the window gives `None`.
fn capture(command: &str) -> Option<Binding> {
    let mut win = window::Window::default().with_size(420, 110).with_label("Set key");
    center(&mut win);
    win.make_modal(true);
    let mut text = frame::Frame::new(10, 10, 400, 90, None);
    text.set_label(&format!(
        "Press the new key for\n{}\n\nSpace, arrows and plain digits are fixed. Esc cancels.",
        command.replace('@', "@@")
    ));
    win.end();
    let chosen = Rc::new(RefCell::new(None));
    let c = chosen.clone();
    win.handle(move |w, ev| {
        if ev != Event::KeyDown && ev != Event::Shortcut {
            return false;
        }
        if app::event_key() == Key::Escape {
            w.hide();
        } else if let Some(b) = pressed() {
            *c.borrow_mut() = Some(b);
            w.hide();
        }
        true
    });
    win.show();
    run_modal(&win);
    window::Window::delete(win);
    let result = chosen.borrow_mut().take();
    result
}

/// A command as listed: its menu path and its default key.
pub struct Command {
    pub name: String,
    pub default: &'static str,
}

#[derive(Clone, Copy)]
enum Action {
    Run,
    Set,
    Clear,
    Reset,
}

/// Shows the command list. Keys changed here are saved at once. Returns the
/// index of a command the user asked to run.
pub fn search(commands: &[Command], keys: &mut Overrides) -> Option<usize> {
    let all: Vec<(&str, &str)> = commands.iter().map(|c| (c.name.as_str(), c.default)).collect();
    let mut win = window::Window::default().with_size(560, 480).with_label("Commands and shortcuts");
    center(&mut win);
    win.make_modal(true);
    let mut filter = input::Input::new(70, 10, 480, 26, "Search");
    filter.set_trigger(CallbackTrigger::Changed);
    let mut list = browser::HoldBrowser::new(10, 44, 540, 388, None);
    list.set_column_widths(&[380, 150]);
    list.set_column_char('\t');
    let action = Rc::new(Cell::new(None));
    for (i, (label, what)) in [
        ("Run", Action::Run),
        ("Set key...", Action::Set),
        ("Clear key", Action::Clear),
        ("Reset all", Action::Reset),
    ]
    .into_iter()
    .enumerate()
    {
        let mut b = button::Button::new(10 + i as i32 * 108, 442, 100, 28, None);
        b.set_label(label);
        let a = action.clone();
        b.set_callback(move |_| a.set(Some(what)));
    }
    let mut close = button::Button::new(450, 442, 100, 28, "Close");
    let mut w = win.clone();
    close.set_callback(move |_| w.hide());
    let changed = Rc::new(Cell::new(true));
    let c = changed.clone();
    filter.set_callback(move |_| c.set(true));
    win.end();
    win.show();
    let _ = filter.take_focus();
    // Row of the list -> index into `commands`.
    let mut shown: Vec<usize> = Vec::new();
    let mut result = None;
    while win.shown() {
        if changed.replace(false) {
            let selected =
                (list.value() > 0).then(|| shown.get(list.value() as usize - 1).copied()).flatten();
            let wanted = filter.value().to_lowercase();
            list.clear();
            shown.clear();
            for (i, c) in commands.iter().enumerate() {
                let key = keys.binding(&c.name, c.default).map(|b| b.to_string()).unwrap_or_default();
                let haystack = format!("{} {key}", c.name).to_lowercase();
                if wanted.split_whitespace().all(|word| haystack.contains(word)) {
                    // "@." ends FLTK's formatting codes, so names show as written.
                    list.add(&format!("@.{}\t@.{key}", c.name.replace('/', " > ")));
                    shown.push(i);
                    if selected == Some(i) {
                        list.select(shown.len() as i32);
                    }
                }
            }
            if list.value() == 0 && !shown.is_empty() {
                list.select(1);
            }
            list.redraw();
        }
        if !app::wait() {
            break;
        }
        let Some(what) = action.take() else { continue };
        let index = (list.value() > 0).then(|| shown.get(list.value() as usize - 1).copied()).flatten();
        match (what, index) {
            (Action::Run, Some(i)) => {
                result = Some(i);
                win.hide();
            }
            (Action::Set, Some(i)) => {
                if let Some(b) = capture(&commands[i].name.replace('/', " > ")) {
                    keys.assign(&commands[i].name, Some(b), &all);
                    save(keys);
                    changed.set(true);
                }
            }
            (Action::Clear, Some(i)) => {
                keys.assign(&commands[i].name, None, &all);
                save(keys);
                changed.set(true);
            }
            (Action::Reset, _) => {
                keys.clear();
                save(keys);
                changed.set(true);
            }
            _ => {}
        }
    }
    window::Window::delete(win);
    result
}

fn save(keys: &Overrides) {
    let result = match file() {
        Some(path) => keys.save(&path).map_err(|e| e.to_string()),
        None => Err("no settings folder on this system".to_string()),
    };
    if let Err(e) = result {
        super::alert(&format!("The shortcuts could not be saved: {e}"));
    }
}

/// Edits which of the 12 degrees belong to the scale and how each is tuned.
pub fn custom_scale(current: Scale) -> Option<Scale> {
    let mut win = window::Window::default().with_size(340, 12 * 28 + 92).with_label("Custom scale");
    center(&mut win);
    win.make_modal(true);
    let mut title = frame::Frame::new(10, 6, 320, 22, None);
    title.set_label(&format!(
        "Notes in the scale on {}, offset in cents",
        NOTE_NAMES[usize::from(current.root % 12)]
    ));
    title.set_align(Align::Left | Align::Inside);
    // Start from whatever is in use, so a preset can be adjusted.
    let cents = if current.kind == ScaleKind::Custom { current.offsets } else { current.tuning.cents() };
    let rows: Vec<(button::CheckButton, valuator::ValueInput)> = (0..12u8)
        .map(|d| {
            let y = 32 + i32::from(d) * 28;
            let mut on = button::CheckButton::new(20, y, 120, 24, None);
            on.set_label(NOTE_NAMES[usize::from((current.root + d) % 12)]);
            on.set_value(current.has(d));
            let mut off = valuator::ValueInput::new(200, y, 90, 24, None);
            off.set_bounds(-100.0, 100.0);
            off.set_step(1.0, 10);
            off.set_soft(false);
            off.set_value((f64::from(cents[usize::from(d)]) * 10.0).round() / 10.0);
            (on, off)
        })
        .collect();
    let bottom = 12 * 28 + 44;
    let mut cancel = button::Button::new(140, bottom, 90, 28, "Cancel");
    let mut ok = button::ReturnButton::new(240, bottom, 90, 28, "OK");
    win.end();
    win.show();
    let accepted = Rc::new(Cell::new(false));
    let a = accepted.clone();
    let mut w = win.clone();
    ok.set_callback(move |_| {
        a.set(true);
        w.hide();
    });
    let mut w = win.clone();
    cancel.set_callback(move |_| w.hide());
    run_modal(&win);
    let result = accepted.get().then(|| {
        let mut scale = Scale { kind: ScaleKind::Custom, degrees: 0, ..current };
        for (d, (on, off)) in rows.iter().enumerate() {
            if on.value() {
                scale.degrees |= 1 << d;
            }
            let v = off.value() as f32;
            scale.offsets[d] = if v.is_finite() { v.clamp(-100.0, 100.0) } else { 0.0 };
        }
        scale
    });
    window::Window::delete(win);
    // v1.3.1: say why nothing happens instead of ignoring OK.
    if result.is_some_and(|s| s.degrees == 0) {
        super::alert("A scale needs at least one note. Nothing was changed.");
    }
    result.filter(|s| s.degrees != 0)
}
