//! Telling the user that a reply needs them, ended or failed, through the terminal: the bell, or a
//! desktop notification the terminal shows (`OSC 9`, or `OSC 777` for the terminals that read that
//! one), as the setting `ui.notify` says. `ui.notify_needs_you`, `ui.notify_done` and `ui.notify_failed`
//! say which of the three are told.
//!
//! The full screen writes the sequence between two frames itself; the line display uses the setting
//! given to [configure] when it starts (or changes it), so a terminal card can tell without it.

use std::io::{IsTerminal, Write};
use std::sync::Mutex;

use crate::settings_spec::{NotifyStyle, UiSettings};

/// What happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// a tool waits for approval, or the model asks a question
    NeedsYou,
    Done,
    Failed,
}

/// The notification's title.
const TITLE: &str = "AInum";
/// The most characters of the text a notification carries.
const MAX_BODY: usize = 200;

/// [text] without control characters (an escape or a bell would end the sequence early), cut to [max].
fn clean(text: &str, max: usize) -> String {
    let one: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let one = one.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > max { format!("{}…", one.chars().take(max - 1).collect::<String>()) } else { one }
}

/// The bytes that tell the terminal, or None when [style] is off.
pub fn sequence(style: NotifyStyle, body: &str) -> Option<String> {
    let body = clean(body, MAX_BODY);
    match style {
        NotifyStyle::Off => None,
        NotifyStyle::Bell => Some("\x07".into()),
        NotifyStyle::Osc9 => Some(format!("\x1b]9;{TITLE}: {body}\x07")),
        // the fields are separated by `;`, so the text has none
        NotifyStyle::Osc777 => Some(format!("\x1b]777;notify;{TITLE};{}\x07", body.replace(';', ","))),
    }
}

/// The sequence for [event] under the settings [ui], or None when it is not to be told.
pub fn for_event(ui: &UiSettings, event: Event, body: &str) -> Option<String> {
    let on = match event {
        Event::NeedsYou => ui.notify_needs_you,
        Event::Done => ui.notify_done,
        Event::Failed => ui.notify_failed,
    };
    if on { sequence(ui.notify, body) } else { None }
}

/// The settings the line display tells with (None: nothing is told).
static CONFIGURED: Mutex<Option<UiSettings>> = Mutex::new(None);

/// The line display tells with [ui] from now on.
pub fn configure(ui: &UiSettings) {
    *CONFIGURED.lock().unwrap_or_else(|p| p.into_inner()) = Some(ui.clone());
}

/// The settings given to [configure] (None before that).
pub fn configured() -> Option<UiSettings> {
    CONFIGURED.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Writes [sequence] where the terminal reads it: standard output when it is a terminal, else standard
/// error when that is one; nothing otherwise (a pipe gets no escapes).
pub fn write(sequence: &str) {
    if std::io::stdout().is_terminal() {
        let mut out = std::io::stdout();
        let _ = out.write_all(sequence.as_bytes());
        let _ = out.flush();
    } else if std::io::stderr().is_terminal() {
        let mut err = std::io::stderr();
        let _ = err.write_all(sequence.as_bytes());
        let _ = err.flush();
    }
}

/// Tells [event] with the settings given to [configure] (nothing before that).
pub fn tell(event: Event, body: &str) {
    let ui = CONFIGURED.lock().unwrap_or_else(|p| p.into_inner()).clone();
    if let Some(seq) = ui.and_then(|ui| for_event(&ui, event, body)) {
        write(&seq);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_style_writes_its_sequence_and_the_text_cannot_end_it_early() {
        assert_eq!(sequence(NotifyStyle::Off, "x"), None);
        assert_eq!(sequence(NotifyStyle::Bell, "x").as_deref(), Some("\x07"));
        assert_eq!(sequence(NotifyStyle::Osc9, "done\x07\x1b]evil").as_deref(), Some("\x1b]9;AInum: done ]evil\x07"));
        assert_eq!(sequence(NotifyStyle::Osc777, "a;b").as_deref(), Some("\x1b]777;notify;AInum;a,b\x07"));
        let long = sequence(NotifyStyle::Osc9, &"x".repeat(500)).unwrap();
        assert!(long.chars().count() < 220 && long.contains('…'));
    }

    #[test]
    fn only_the_events_that_are_on_are_told() {
        let mut ui = UiSettings { notify: NotifyStyle::Bell, ..UiSettings::default() };
        assert!(for_event(&ui, Event::Done, "x").is_some());
        ui.notify_done = false;
        assert!(for_event(&ui, Event::Done, "x").is_none());
        assert!(for_event(&ui, Event::Failed, "x").is_some() && for_event(&ui, Event::NeedsYou, "x").is_some());
        assert!(for_event(&UiSettings::default(), Event::Failed, "x").is_none(), "off by default");
    }
}
