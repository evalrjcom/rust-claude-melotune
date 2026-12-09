//! Small modal forms used by macros, scale, tempo, chord and sound editors.

use fltk::{app, button, enums::Align, frame, input, menu, prelude::*, valuator, window};

pub fn center(win: &mut window::Window) {
    let (sw, sh) = app::screen_size();
    win.set_pos(((sw as i32 - win.w()) / 2).max(0), ((sh as i32 - win.h()) / 2).max(0));
}

pub enum Field {
    Slider {
        label: &'static str,
        min: f64,
        max: f64,
        step: f64,
        value: f64,
    },
    Choice {
        label: &'static str,
        options: Vec<String>,
        value: usize,
    },
    /// v1.4.0: a typed number, for values a slider cannot hit exactly.
    Number {
        label: &'static str,
        min: f64,
        max: f64,
        value: f64,
    },
}

enum Control {
    Slider(valuator::HorValueSlider),
    Choice(menu::Choice),
    Number(input::FloatInput, f64, f64, f64),
}

/// Shows a modal form; returns the values (choice index or slider value), or
/// `None` when cancelled.
pub fn form(title: &str, fields: &[Field]) -> Option<Vec<f64>> {
    let height = fields.len() as i32 * 32 + 56;
    let mut win = window::Window::default().with_size(460, height).with_label(title);
    center(&mut win);
    win.make_modal(true);
    let mut controls = Vec::new();
    for (i, f) in fields.iter().enumerate() {
        let y = 10 + i as i32 * 32;
        let label = match f {
            Field::Slider { label, .. } | Field::Choice { label, .. } | Field::Number { label, .. } => *label,
        };
        let mut text = frame::Frame::new(10, y, 150, 24, None);
        text.set_label(label);
        text.set_align(Align::Left | Align::Inside);
        controls.push(match f {
            Field::Slider { min, max, step, value, .. } => {
                let mut s = valuator::HorValueSlider::new(165, y, 285, 24, None);
                s.set_bounds(*min, *max);
                s.set_step(*step, 1);
                s.set_value(*value);
                Control::Slider(s)
            }
            Field::Choice { options, value, .. } => {
                let mut c = menu::Choice::new(165, y, 285, 24, None);
                for o in options {
                    // These characters are menu syntax in FLTK.
                    c.add_choice(&o.replace(['/', '|', '&', '_', '\\'], " "));
                }
                c.set_value(*value as i32);
                Control::Choice(c)
            }
            Field::Number { min, max, value, .. } => {
                let mut n = input::FloatInput::new(165, y, 285, 24, None);
                n.set_value(&value.to_string());
                n.set_maximum_size(8);
                Control::Number(n, *min, *max, *value)
            }
        });
    }
    let mut cancel = button::Button::new(260, height - 36, 90, 26, "Cancel");
    let mut ok = button::ReturnButton::new(360, height - 36, 90, 26, "OK");
    win.end();
    win.show();
    // The first typed number starts selected, ready to be overwritten.
    if let Some(Control::Number(n, ..)) = controls.first_mut() {
        let _ = n.take_focus();
        let end = n.value().len() as i32;
        let _ = n.set_position(end);
        let _ = n.set_mark(0);
    }
    let accepted = std::rc::Rc::new(std::cell::Cell::new(false));
    let a = accepted.clone();
    let mut w = win.clone();
    ok.set_callback(move |_| {
        a.set(true);
        w.hide();
    });
    let mut w = win.clone();
    cancel.set_callback(move |_| w.hide());
    while win.shown() {
        if !app::wait() {
            break;
        }
    }
    let result = accepted.get().then(|| {
        controls
            .iter()
            .map(|c| match c {
                Control::Slider(s) => s.value(),
                Control::Choice(c) => f64::from(c.value().max(0)),
                // Anything unreadable keeps the default.
                Control::Number(n, min, max, value) => {
                    let typed = n.value().trim().parse::<f64>().ok().filter(|v| v.is_finite());
                    typed.map_or(*value, |v| v.clamp(*min, *max))
                }
            })
            .collect()
    });
    window::Window::delete(win);
    result
}
