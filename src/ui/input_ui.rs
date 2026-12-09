//! Choosing the recording input, and the level meter (v1.2.0).

use super::audio::{self, Recorder, StartError};
use super::state::{LiveTake, CHORD_H, KEY_W, RULER_H};
use super::{alert, confirm, dialogs, App};
use fltk::{app, button, enums::Align, enums::Color, frame, menu, misc, prelude::*, window};
use melotune::input::{ChannelPick, Meter, Settings};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub fn load_settings() -> Settings {
    Settings::path().map_or_else(Settings::default, |p| Settings::load(&p))
}

/// Smoothed level and clip light.
#[derive(Default)]
pub struct MeterState {
    level: f32,
    clipped: usize,
    clip_until: Option<Instant>,
}

impl MeterState {
    /// Draws the current level into `bar`; `lead` starts the label.
    fn draw(&mut self, meter: &Meter, bar: &mut misc::Progress, lead: &str) {
        // Fast attack, slow release, so that peaks can be read.
        self.level = meter.take_peak().max(self.level * 0.85);
        if meter.clipped() > self.clipped {
            self.clipped = meter.clipped();
            self.clip_until = Some(Instant::now() + Duration::from_secs(2));
        }
        let db = 20.0 * self.level.max(1e-6).log10();
        let clip = self.clip_until.is_some_and(|t| t > Instant::now());
        bar.set_value(f64::from((db + 60.0) / 60.0).clamp(0.0, 1.0));
        bar.set_selection_color(if clip {
            Color::from_rgb(210, 60, 50)
        } else {
            Color::from_rgb(70, 160, 90)
        });
        let text = if clip { "CLIP - lower the gain".into() } else { format!("{:.0} dB", db.max(-60.0)) };
        bar.set_label(&format!("{lead}{text}"));
        bar.redraw();
    }
}

fn device_label(name: Option<&str>) -> String {
    match name {
        None => "System default".into(),
        Some(n) => audio::list_inputs().into_iter().find(|d| d.name == n).map_or(n.into(), |d| d.label),
    }
}

/// Characters that are menu syntax in FLTK.
fn menu_text(text: &str) -> String {
    text.replace(['/', '|', '&', '_', '\\'], " ")
}

impl App {
    pub(super) fn start_recording(&mut self) {
        let mut settings = self.input.clone();
        let mut result = Recorder::start(&settings, true);
        if let Err(StartError::Missing(name)) = &result {
            // Never switch microphones silently. The saved choice is kept.
            if !confirm(&format!("\"{name}\" is not connected. Record with the system default instead?")) {
                return;
            }
            settings = Settings::default();
            result = Recorder::start(&settings, true);
        }
        match result {
            Ok(r) => {
                let mut text = format!(
                    "{}, {} Hz, {}. Start when the meter shows REC; press Record to finish (10 min).",
                    device_label(settings.device.as_deref()),
                    r.rate,
                    settings.channel.fit(r.channels).label(),
                );
                if let Some(n) = &r.notice {
                    text = format!("Note: {n}. {text}");
                }
                self.meter = MeterState::default();
                self.recorder = Some(r);
                self.status(&text);
            }
            Err(StartError::Missing(name)) => alert(&format!("\"{name}\" is not connected.")),
            Err(StartError::Failed(e)) => alert(&format!("Cannot record: {e}")),
        }
    }

    /// Called on every timer tick.
    pub(super) fn watch_recording(&mut self) {
        let Some(r) = self.recorder.as_mut() else { return };
        if r.dead() {
            // Keeps what arrived before the device went away.
            if !self.busy {
                // Close the stream first: a dead one keeps the CPU busy.
                self.record();
                alert("The recording device stopped (unplugged?). The audio captured before that is kept.");
            }
            return;
        }
        if !self.busy {
            let seconds = r.seconds() as u64;
            let lead = format!("REC {}:{:02}  ", seconds / 60, seconds % 60);
            self.show_footer(true, false);
            let Some(r) = self.recorder.as_ref() else { return };
            if r.meter.frames() == 0 {
                // Some inputs take a second or two to deliver their first audio.
                self.progress.set_value(0.0);
                self.progress.set_label("WAIT - input is starting");
                self.progress.redraw();
            } else {
                self.meter.draw(&r.meter, &mut self.progress, &lead);
            }
        }
    }

    /// v1.4.0: draws the notes of a running take and moves the playhead.
    pub(super) fn show_take(&mut self) {
        let Some(r) = &self.recorder else {
            let mut s = self.state.borrow_mut();
            if s.take.take().is_some() {
                s.playhead = 0.0;
                drop(s);
                self.editor.redraw();
            }
            return;
        };
        let mut s = self.state.borrow_mut();
        let s = &mut *s;
        let hop = melotune::analysis::hop_size(r.rate) as f64 / f64::from(r.rate.max(1));
        if s.take.is_none() {
            s.scroll = 0.0;
            // An empty project is zoomed far out; get close enough to read.
            if s.project.tracks.is_empty() {
                (s.pps, s.row) = (110.0, 18.0);
            }
        }
        let take = s.take.get_or_insert_with(LiveTake::default);
        let fresh = r.pitches_since(take.frames);
        let first_note = take.notes.is_empty();
        melotune::analysis::grow_live_notes(&mut take.notes, take.frames, &fresh, s.project.a4);
        take.frames += fresh.len();
        take.hop = hop;
        take.seconds = r.seconds();
        s.playhead = take.seconds;
        let visible = f64::from((self.editor.w() - KEY_W).max(1)) / s.pps;
        if s.playhead > s.scroll + visible * 0.9 {
            s.scroll = (s.playhead - visible * 0.5).max(0.0);
        }
        // Bring the singer's range into view.
        if let Some(n) = take.notes.last() {
            let rows = (f64::from(self.editor.h() - RULER_H - CHORD_H) / s.row) as f32;
            if first_note || n.2 > s.top - 1.0 || n.2 < s.top - rows + 1.0 {
                s.top = (n.2 + rows / 2.0).clamp(12.0, 127.0);
            }
        }
        self.editor.redraw();
    }

    pub(super) fn hide_meter(&mut self) {
        self.progress.set_selection_color(Color::from_rgb(70, 120, 190));
        self.show_footer(false, false);
    }

    pub(super) fn audio_input(&mut self) {
        if self.recorder.is_some() {
            alert("Stop recording before changing the input.");
            return;
        }
        self.stop();
        let Some(settings) = input_dialog(&self.input) else { return };
        self.input = settings;
        match Settings::path().map(|p| self.input.save(&p)) {
            Some(Err(e)) => alert(&format!("The choice is used now but could not be saved: {e}")),
            _ => self.status(&format!("Recording input: {}", device_label(self.input.device.as_deref()))),
        }
    }
}

/// Fills the input and rate lists for a device.
struct Lists {
    channels: menu::Choice,
    rates: menu::Choice,
    picks: Vec<ChannelPick>,
    values: Vec<Option<u32>>,
}

impl Lists {
    fn fill(&mut self, device: Option<&str>, wanted: &Settings) {
        let probe = audio::probe(device);
        self.picks = ChannelPick::choices(probe.as_ref().map_or(2, |p| p.channels));
        self.channels.clear();
        for p in &self.picks {
            self.channels.add_choice(&p.label());
        }
        let at = self.picks.iter().position(|p| *p == wanted.channel);
        self.channels.set_value(at.unwrap_or(0) as i32);
        self.values = vec![None];
        self.values.extend(probe.map(|p| p.rates).unwrap_or_default().into_iter().map(Some));
        self.rates.clear();
        for v in &self.values {
            self.rates.add_choice(&v.map_or("Automatic".into(), |r| format!("{r} Hz")));
        }
        let at = self.values.iter().position(|v| *v == wanted.rate);
        self.rates.set_value(at.unwrap_or(0) as i32);
    }

    fn selected(&self, device: Option<String>) -> Settings {
        let pick = |i: i32| usize::try_from(i).unwrap_or(0);
        Settings {
            device,
            channel: self.picks.get(pick(self.channels.value())).copied().unwrap_or_default(),
            rate: self.values.get(pick(self.rates.value())).copied().flatten(),
        }
    }
}

fn fill_devices(choice: &mut menu::Choice, saved: Option<&str>) -> Vec<Option<String>> {
    let found = audio::list_inputs();
    let mut names = vec![None];
    choice.clear();
    choice.add_choice("System default");
    for d in found {
        choice.add_choice(&menu_text(&d.label));
        names.push(Some(d.name));
    }
    // A saved device that is unplugged stays selectable, so OK does not drop it.
    if let Some(saved) = saved.filter(|s| !names.iter().any(|n| n.as_deref() == Some(*s))) {
        choice.add_choice(&menu_text(&format!("{saved} (not connected)")));
        names.push(Some(saved.to_string()));
    }
    let at = names.iter().position(|n| n.as_deref() == saved);
    choice.set_value(at.unwrap_or(0) as i32);
    names
}

fn row(y: i32, title: &str) -> menu::Choice {
    let mut text = frame::Frame::new(10, y, 110, 26, None);
    text.set_label(title);
    text.set_align(Align::Left | Align::Inside);
    menu::Choice::new(125, y, 385, 26, None)
}

/// Modal input settings with a live meter; `None` when cancelled.
fn input_dialog(current: &Settings) -> Option<Settings> {
    let mut win = window::Window::default().with_size(520, 230).with_label("Audio input");
    dialogs::center(&mut win);
    win.make_modal(true);
    let mut device = row(12, "Device");
    let mut lists = Lists {
        channels: row(46, "Input"),
        rates: row(80, "Sample rate"),
        picks: Vec::new(),
        values: Vec::new(),
    };
    let mut bar = misc::Progress::new(125, 118, 385, 22, None);
    bar.set_minimum(0.0);
    bar.set_maximum(1.0);
    bar.set_label_size(12);
    let mut info = frame::Frame::new(10, 146, 500, 40, None);
    info.set_label_size(12);
    info.set_align(Align::Center | Align::Inside | Align::Wrap);
    let mut refresh = button::Button::new(10, 194, 90, 26, "Refresh");
    let mut cancel = button::Button::new(320, 194, 90, 26, "Cancel");
    let mut ok = button::ReturnButton::new(420, 194, 90, 26, "OK");
    win.end();
    win.show();

    // Callbacks only set flags; the loop below does the work.
    let flag = || Rc::new(Cell::new(false));
    let (new_device, restart, rescan, accepted) = (flag(), flag(), flag(), flag());
    let set = |f: &Rc<Cell<bool>>| {
        let f = f.clone();
        move || f.set(true)
    };
    let on = set(&new_device);
    device.set_callback(move |_| on());
    let on = set(&restart);
    lists.channels.set_callback(move |_| on());
    let on = set(&restart);
    lists.rates.set_callback(move |_| on());
    let on = set(&rescan);
    refresh.set_callback(move |_| on());
    let (a, mut w) = (accepted.clone(), win.clone());
    ok.set_callback(move |_| {
        a.set(true);
        w.hide();
    });
    let mut w = win.clone();
    cancel.set_callback(move |_| w.hide());

    let mut names = fill_devices(&mut device, current.device.as_deref());
    let mut wanted = current.clone();
    let mut test: Option<Recorder> = None;
    let mut meter = MeterState::default();
    let mut drawn = Instant::now();
    new_device.set(true);
    while win.shown() {
        let selected = |names: &[Option<String>], device: &menu::Choice| {
            usize::try_from(device.value()).ok().and_then(|i| names.get(i).cloned()).flatten()
        };
        if rescan.take() {
            // The device must be closed to be listed again.
            test = None;
            wanted = lists.selected(selected(&names, &device));
            names = fill_devices(&mut device, wanted.device.as_deref());
            new_device.set(true);
        }
        if new_device.take() {
            test = None;
            lists.fill(selected(&names, &device).as_deref(), &wanted);
            restart.set(true);
        }
        if restart.take() {
            test = None;
            wanted = lists.selected(selected(&names, &device));
            meter = MeterState::default();
            bar.set_value(0.0);
            bar.set_label("");
            match Recorder::start(&wanted, false) {
                Ok(r) => {
                    let note = r.notice.as_ref().map(|n| format!("Note: {n}.")).unwrap_or_default();
                    info.set_label(&format!("Speak or play to test: {} Hz. {note}", r.rate));
                    test = Some(r);
                }
                Err(StartError::Missing(_)) => info.set_label("This device is not connected."),
                Err(StartError::Failed(e)) => info.set_label(&format!("Cannot open: {e}")),
            }
            win.redraw();
        }
        if let Some(r) = test.as_mut() {
            if r.dead() {
                info.set_label("No audio is arriving from this device.");
                test = None;
            } else if drawn.elapsed() >= Duration::from_millis(40) {
                drawn = Instant::now();
                meter.draw(&r.meter, &mut bar, "");
            }
        }
        // Waits for events, but wakes often enough to move the meter. Queued
        // timer messages of the main window can make it return at once, so
        // the short sleep keeps this loop from spinning.
        let _ = app::wait_for(0.04);
        std::thread::sleep(Duration::from_millis(8));
        if app::should_program_quit() {
            break;
        }
    }
    drop(test);
    let result = accepted.get().then(|| {
        lists.selected(usize::try_from(device.value()).ok().and_then(|i| names.get(i).cloned()).flatten())
    });
    window::Window::delete(win);
    result
}
