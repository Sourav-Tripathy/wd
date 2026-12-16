//! Live, process-local counters. Never store words, window titles or file names.
use gtk4::{gio, glib, prelude::*};
use serde::{Deserialize, Serialize};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const APP: &str = "com.wd.daemon";
pub const PATH: &str = "/com/wd/Diagnostics";
pub const INTERFACE: &str = "com.wd.Diagnostics1";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum State {
    #[default]
    Starting,
    Disabled,
    Ready,
    Retrying,
    Conflict,
    Invalid,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub struct Worker {
    pub state: State,
    pub failures: u64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub struct Health {
    pub selection: Worker,
    pub hotkey: Worker,
    pub wordnet: bool,
    pub events: u64,
    pub pdf: u64,
    pub accepted: u64,
    pub conversion_errors: u64,
    pub empty: u64,
    pub too_long: u64,
    pub presses: u64,
    pub prompts: u64,
    pub read_failures: u64,
    pub lookups: u64,
    pub failed: u64,
    pub presented: u64,
    pub mapped: u64,
    pub moves: u64,
    pub move_failures: u64,
}

static LIVE: LazyLock<Mutex<Health>> = LazyLock::new(|| Mutex::new(Health::default()));

pub fn update(f: impl FnOnce(&mut Health)) {
    f(&mut LIVE.lock().unwrap_or_else(|e| e.into_inner()));
}

// Keep the two X11 connections independent. An invalid shortcut needs a config
// change, whereas a disconnected display or a competing grab can recover.
pub fn supervise(
    name: &str,
    worker: fn(&mut Health) -> &mut Worker,
    mut run: impl FnMut() -> Result<(), Box<dyn std::error::Error>>,
) {
    let mut delay = 1;
    loop {
        let started = Instant::now();
        update(|h| worker(h).state = State::Starting);
        if run().is_ok() {
            return;
        }
        if started.elapsed() >= Duration::from_secs(30) {
            delay = 1;
        }
        update(|h| {
            let w = worker(h);
            w.failures += 1;
            if w.state != State::Conflict {
                w.state = State::Retrying;
            }
            log::warn!("{name} unavailable ({:?}), retrying in {delay}s", w.state);
        });
        std::thread::sleep(Duration::from_secs(delay));
        delay = (delay * 2).min(30);
    }
}

/// Export on the existing GTK application bus name. Only the primary daemon
/// gets the startup signal, so a second launch cannot replace its report.
pub fn export(app: &gtk4::Application) -> Result<(), glib::Error> {
    let Some(bus) = app.dbus_connection() else {
        log::warn!("No session bus for diagnostics");
        return Ok(());
    };
    let xml = format!(
        r#"<node><interface name="{INTERFACE}">
      <method name="Snapshot"><arg type="s" direction="out"/></method>
    </interface></node>"#
    );
    let node = gio::DBusNodeInfo::for_xml(&xml)?;
    let iface = node.lookup_interface(INTERFACE).expect("static interface");
    let backend = gtk4::gdk::Display::default()
        .map(|d| d.type_().name().to_string())
        .unwrap_or_default();
    bus.register_object(
        PATH,
        &iface,
        move |_, _, _, _, _, _, invocation| {
            let snapshot = *LIVE.lock().unwrap_or_else(|e| e.into_inner());
            let json = serde_json::to_string(&(env!("CARGO_PKG_VERSION"), &backend, snapshot))
                .expect("diagnostics contain only plain values");
            invocation.return_value(Some(&(json,).to_variant()));
        },
        |_, _, _, _, _| ().to_variant(),
        |_, _, _, _, _, _| false,
    )?;
    Ok(())
}
