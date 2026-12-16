//! A read-only snapshot. No GTK initialization, PRIMARY conversion, grab,
//! launcher edits or dictionary network fallback are allowed here.
use crate::{
    config::Config,
    health::{self, Health, State},
    wordnet::WordNetIndex,
};
use gtk4::{gio, glib, prelude::*};
use std::{env, fs, path::Path, time::Duration};
use x11rb::{
    connection::Connection,
    protocol::{
        randr::ConnectionExt as _,
        xfixes::ConnectionExt as _,
        xproto::{AtomEnum, ConnectionExt as _},
    },
};

fn safe_id(value: &str) -> &str {
    if !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".:_+-~".contains(&c))
    {
        value
    } else {
        "unknown"
    }
}

fn os_info() -> String {
    let data = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let get = |key: &str| {
        data.lines()
            .find_map(|line| line.strip_prefix(key))
            .map(|s| safe_id(s.trim_matches('"')))
            .unwrap_or("unknown")
    };
    format!("{} {}", get("ID="), get("VERSION_ID="))
}

fn launcher(file: &Path, backend: &str) -> &'static str {
    match fs::read_to_string(file) {
        Ok(content) => {
            let main = content.lines().find_map(|s| s.strip_prefix("Exec="));
            if main.is_some_and(|cmd| cmd.split_whitespace().any(|s| s == backend)) {
                "X11 requested"
            } else {
                "no X11 request"
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "absent",
        Err(_) => "unreadable",
    }
}

fn viewers() {
    let default = gio::AppInfo::default_for_type("application/pdf", false).and_then(|i| i.id());
    println!(
        "Default PDF handler: {}",
        safe_id(default.as_deref().unwrap_or("unknown"))
    );
    let system = Path::new("/usr/share/applications");
    let Some(local) = dirs::data_dir().map(|p| p.join("applications")) else {
        return;
    };
    for &(file, backend) in crate::daemon::VIEWERS {
        let user = local.join(file);
        if user.exists() || system.join(file).exists() {
            println!("  {file} (user launcher): {}", launcher(&user, backend));
        }
    }
    let mut running = Vec::new();
    if let Ok(procs) = fs::read_dir("/proc") {
        for p in procs
            .flatten()
            .filter(|p| p.file_name().to_string_lossy().parse::<u32>().is_ok())
        {
            use std::os::unix::fs::MetadataExt;
            if !p
                .metadata()
                .is_ok_and(|m| m.uid() == unsafe { libc::getuid() })
            {
                continue;
            }
            if let Ok(comm) = fs::read_to_string(p.path().join("comm")) {
                let name = comm.trim().to_lowercase();
                if crate::selection::PDF_VIEWER_PROCESSES.contains(&name.as_str()) {
                    running.push(name);
                }
            }
        }
    }
    running.sort();
    running.dedup();
    println!("Viewer processes observed: {}", list(&running));
}

fn list(names: &[String]) -> String {
    if names.is_empty() {
        "none seen".into()
    } else {
        names.join(", ")
    }
}

// Read only class identifiers of top-level clients. Never request window titles.
fn x11() -> Result<(), Box<dyn std::error::Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let geom = conn.get_geometry(root)?.reply()?;
    println!(
        "X11 root: {}x{} (combined geometry)",
        geom.width, geom.height
    );
    if let Some(reply) = conn
        .randr_get_monitors(root, true)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
    {
        let layout: Vec<_> = reply
            .monitors
            .iter()
            .map(|m| format!("{}x{}{:+}{:+}", m.width, m.height, m.x, m.y))
            .collect();
        println!("X11 monitor layout: {}", list(&layout));
    }
    let v = conn.xfixes_query_version(5, 0)?.reply()?;
    println!("XFixes: {}.{}", v.major_version, v.minor_version);
    let atom = conn.intern_atom(true, b"_NET_CLIENT_LIST")?.reply()?.atom;
    let mut clients = Vec::new();
    if atom != 0 {
        let property = conn
            .get_property(false, root, atom, AtomEnum::WINDOW, 0, 4096)?
            .reply()?;
        clients.extend(property.value32().into_iter().flatten());
    }
    if clients.is_empty() {
        clients = conn.query_tree(root)?.reply()?.children;
    }
    let mut names = Vec::new();
    for id in clients {
        let Ok(prop) = conn
            .get_property(false, id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)?
            .reply()
        else {
            continue;
        };
        for part in prop.value.split(|&c| c == 0) {
            let class = String::from_utf8_lossy(part).to_lowercase();
            for &name in crate::selection::PDF_VIEWER_PROCESSES {
                if class.contains(name) {
                    names.push(name.to_string());
                }
            }
        }
    }
    names.sort();
    names.dedup();
    println!("Viewer classes visible on X11: {}", list(&names));
    Ok(())
}

fn call(
    bus: &gio::DBusConnection,
    name: &str,
    path: &str,
    interface: &str,
    method: &str,
    args: Option<&glib::Variant>,
) -> Option<glib::Variant> {
    bus.call_sync(
        Some(name),
        path,
        interface,
        method,
        args,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        1500,
        gio::Cancellable::NONE,
    )
    .ok()
}

fn snapshot(bus: &gio::DBusConnection) -> Option<(String, String, Health)> {
    let result = call(
        bus,
        health::APP,
        health::PATH,
        health::INTERFACE,
        "Snapshot",
        None,
    )?;
    let (json,) = result.get::<(String,)>()?;
    serde_json::from_str(&json).ok()
}

fn live(bus: &gio::DBusConnection) {
    let Some((version, backend, h)) = snapshot(bus) else {
        let owner = call(
            bus,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            Some(&(health::APP,).to_variant()),
        )
        .and_then(|v| v.get::<(bool,)>());
        println!(
            "Daemon: {}",
            match owner {
                Some((false,)) => "not running on this bus. Start wd --daemon or log in again.",
                Some((true,)) =>
                    "running without a reply. Check for an older daemon and restart it.",
                None => "session bus did not respond",
            }
        );
        return;
    };
    println!("Daemon: {} (GTK {})", safe_id(&version), safe_id(&backend));
    if version != env!("CARGO_PKG_VERSION") {
        println!("WARNING: daemon and CLI versions differ. Log out and back in.");
    }
    println!("Daemon WordNet loaded: {}", h.wordnet);
    println!(
        "Selection watcher: {:?} (failures {})",
        h.selection.state, h.selection.failures
    );
    println!(
        "X11 hotkey: {:?} (failures {})",
        h.hotkey.state, h.hotkey.failures
    );
    println!("Since daemon start:");
    println!(
        "  PRIMARY changes={} PDF matches={} accepted={} empty_or_invalid={} too_long={}",
        h.events, h.pdf, h.accepted, h.empty, h.too_long
    );
    println!("  Refused PDF conversions={}", h.conversion_errors);
    println!(
        "  Shortcut presses={} selection_read_failures={}",
        h.presses, h.read_failures
    );
    println!("  Desktop shortcut prompts={}", h.prompts);
    println!(
        "  Lookups={} failures={} popup_requests={} mapped={}",
        h.lookups, h.failed, h.presented, h.mapped
    );
    println!(
        "  X11 move requests={} move_failures={}",
        h.moves, h.move_failures
    );
    if h.hotkey.state == State::Conflict {
        println!("Another X11 client has reserved at least one shortcut variant.");
    }
    if h.selection.state == State::Ready && h.pdf == 0 {
        println!("No PDF matches yet. Keep a text PDF open and try selecting a single word.");
    }
    if h.pdf > 0 && h.accepted == 0 {
        println!("Viewer recognized but no usable text yet. Check PRIMARY conversion and selection length.");
    }
    if backend.contains("Wayland") {
        println!("Native Wayland popup placement is controlled by the compositor.");
    }
}

pub fn run(watch: Option<u64>) {
    println!("wd doctor {} | {}", env!("CARGO_PKG_VERSION"), os_info());
    if let Ok(output) = std::process::Command::new("dpkg-query")
        .args([
            "-W",
            "-f=${binary:Package} ${Version}\n",
            "gnome-shell",
            "papers",
            "evince",
            "xwayland",
            "wd",
        ])
        .output()
    {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            if let Some((pkg, version)) = line.split_once(' ') {
                println!("  {} {}", safe_id(pkg), safe_id(version));
            }
        }
    }
    let session = env::var("XDG_SESSION_TYPE").unwrap_or_default();
    println!(
        "Desktop: {} | Session: {} | DISPLAY set: {} | WAYLAND_DISPLAY set: {}",
        safe_id(&env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()),
        safe_id(&session),
        env::var_os("DISPLAY").is_some(),
        env::var_os("WAYLAND_DISPLAY").is_some()
    );
    if session == "wayland" {
        println!(
            "X11 grabs may miss native Wayland apps. A running viewer may be invisible to X11."
        );
    }
    match fs::read_to_string(Config::config_path()) {
        Ok(data) => match toml::from_str::<Config>(&data) {
            Ok(c) => println!(
                "Config: valid | PDF auto-trigger: {} | Shortcut: {}",
                c.pdf_auto_trigger,
                safe_id(&c.lookup_hotkey)
            ),
            Err(_) => println!("Config: invalid, using defaults"),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!("Config: absent, defaults apply")
        }
        Err(_) => println!("Config: unreadable"),
    }
    let offline = WordNetIndex::load(&Config::wordnet_dir())
        .ok()
        .and_then(|i| i.lookup("dictionary"))
        .is_some();
    println!(
        "Offline WordNet sample lookup: {}",
        if offline { "passed" } else { "unavailable" }
    );
    viewers();
    if x11().is_err() {
        println!("X11 or XFixes probe failed. The X11 watcher requires an accessible display.");
    }
    if env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() && env::var_os("XDG_RUNTIME_DIR").is_none()
    {
        println!("Daemon: session bus unavailable");
        return;
    }
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        println!("Daemon: session bus unavailable");
        return;
    };
    let portal = call(
        &bus,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.DBus.Introspectable",
        "Introspect",
        None,
    )
    .and_then(|v| v.get::<(String,)>());
    println!(
        "GlobalShortcuts portal: {}",
        match portal {
            Some((xml,)) if xml.contains("org.freedesktop.portal.GlobalShortcuts") =>
                "advertised (not used by X11 grab)",
            Some(_) => "not advertised",
            None => "unknown (no running portal reply)",
        }
    );
    live(&bus);
    if let Some(seconds) = watch {
        println!("Try the action being diagnosed. Sampling again in {seconds}s.");
        std::thread::sleep(Duration::from_secs(seconds));
        live(&bus);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_paths_and_control_characters() {
        for s in ["", "/home/alice", "line\nnext", "\x1b[0m"] {
            assert_eq!(safe_id(s), "unknown");
        }
        assert_eq!(safe_id("ubuntu:GNOME"), "ubuntu:GNOME");
    }
}
