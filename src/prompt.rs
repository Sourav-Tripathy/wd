//! Optional desktop-managed shortcut. The compositor can activate a normal
//! GTK window even when the X11 passive grab cannot see the focused browser.
use gtk4::{gio, glib, prelude::*};
use std::cell::Cell;

pub fn request() -> Result<(), glib::Error> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let args = (
        "lookup-selection",
        Vec::<glib::Variant>::new(),
        std::collections::HashMap::<String, glib::Variant>::new(),
    );
    bus.call_sync(
        Some(crate::health::APP),
        "/com/wd/daemon",
        "org.freedesktop.Application",
        "ActivateAction",
        Some(&args.to_variant()),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        2500,
        gio::Cancellable::NONE,
    )?;
    Ok(())
}

pub fn install(app: &gtk4::Application, lookup: impl Fn(String) + 'static) {
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title("wd — Look up a word")
        .default_width(380)
        .resizable(false)
        .hide_on_close(true)
        .build();
    let input = gtk4::Entry::builder()
        .placeholder_text("Type or paste a word, then press Enter")
        .max_length(160)
        .margin_start(16)
        .margin_end(16)
        .margin_top(16)
        .margin_bottom(16)
        .build();
    window.set_child(Some(&input));
    let action = gio::SimpleAction::new("lookup-selection", None);
    let entry = input.clone();
    let win = window.clone();
    action.connect_activate(move |_, _| {
        crate::health::update(|h| h.prompts += 1);
        entry.set_text("");
        win.present();
        entry.grab_focus();
    });
    app.add_action(&action);

    // Reading PRIMARY is focus-dependent under Wayland. Never silently send
    // a stale selection to Wiktionary or replace text the user has typed.
    let entry = input.clone();
    let pending = std::rc::Rc::new(Cell::new(0u64));
    window.connect_is_active_notify(move |win| {
        let generation = pending.get().wrapping_add(1);
        pending.set(generation);
        if !win.is_active() || !entry.text().is_empty() {
            return;
        }
        let pending = pending.clone();
        let entry = entry.clone();
        win.primary_clipboard()
            .read_text_async(gio::Cancellable::NONE, move |result| {
                if pending.get() != generation || !entry.text().is_empty() {
                    return;
                }
                if let Ok(Some(text)) = result {
                    if let Some(word) = prefill(&text) {
                        entry.set_text(word);
                        entry.select_region(0, -1);
                    }
                }
            });
    });
    let win = window.downgrade();
    input.connect_activate(move |entry| {
        let word = entry.text().trim().to_owned();
        if word.is_empty() {
            return;
        }
        if let Some(win) = win.upgrade() {
            win.close();
        }
        lookup(word);
    });
    let keys = gtk4::EventControllerKey::new();
    let win = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk4::gdk::Key::Escape {
            if let Some(win) = win.upgrade() {
                win.close();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    window.connect_hide(move |_| input.set_text(""));
}

fn prefill(s: &str) -> Option<&str> {
    let s = s.trim();
    (!s.is_empty()
        && s.chars().count() <= 160
        && !s.chars().any(char::is_control)
        && s.split_whitespace().count() <= 3)
        .then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_selections_only() {
        assert_eq!(prefill("  café au lait\n"), Some("café au lait"));
        for text in ["", "line\nbreak", "one two three four", &"字".repeat(161)] {
            assert_eq!(prefill(text), None);
        }
    }
}
