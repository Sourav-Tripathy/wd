//! Daemon mode handler. Initialises X11, GTK4, hotkeys, enters event loop.

use crate::config::Config;
use crate::hotkey::{HotkeyEvent, HotkeyListener};
use crate::popup;
use crate::selection::{self, SelectionEvent, SelectionWatcher};
use crate::wordnet::WordNetIndex;
use crate::{health, lookup};

use gtk4::glib;
use gtk4::prelude::*;
use std::sync::Arc;

/// Register the single GTK instance before starting the two supervised X11
/// connections. The GTK main loop owns windows and serves live diagnostics.
pub fn run(config: &Config) {
    let app = gtk4::Application::builder()
        .application_id(health::APP)
        .build();
    app.connect_startup(|app| {
        if let Err(e) = health::export(app) {
            log::warn!("Cannot publish daemon diagnostics: {e}");
        }
    });
    // Register before grabbing keys or writing launchers. A second invocation
    // must not compete with the primary daemon for its own shortcut.
    if let Err(e) = app.register(gtk4::gio::Cancellable::NONE) {
        log::error!("Could not register GTK application: {e}");
        return;
    }
    if app.is_remote() {
        eprintln!("wd daemon already running. Use wd doctor to inspect it.");
        return;
    }
    if config.pdf_auto_trigger {
        setup_wayland_pdf_compatibility();
    }

    let _rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = _rt.enter();

    let config_arc = Arc::new(config.clone());
    log::info!("Starting wd daemon...");

    // Load WordNet index
    let wordnet_dir = Config::wordnet_dir();
    let wordnet = match WordNetIndex::load(&wordnet_dir) {
        Ok(idx) => {
            health::update(|h| h.wordnet = true);
            log::info!("WordNet index loaded successfully");
            Arc::new(idx)
        }
        Err(e) => {
            log::warn!("WordNet not available: {}. Will use Wiktionary only.", e);
            Arc::new(WordNetIndex::new())
        }
    };

    // Create async event channels that wake up the GTK main loop (fixes 100% CPU bug)
    let (selection_tx, mut selection_rx) = tokio::sync::mpsc::unbounded_channel::<SelectionEvent>();
    let (hotkey_tx, mut hotkey_rx) = tokio::sync::mpsc::unbounded_channel::<HotkeyEvent>();

    // Start X11 selection watcher in its own thread
    let sel_config = config.pdf_auto_trigger;
    let sel_tx = selection_tx.clone();
    std::thread::spawn(move || {
        let watcher = SelectionWatcher::new(sel_tx, sel_config);
        health::supervise("Selection watcher", |h| &mut h.selection, || watcher.run());
    });

    // Start hotkey listener in its own thread
    let lookup_hotkey = config.lookup_hotkey.clone();
    let hk_tx = hotkey_tx.clone();
    std::thread::spawn(move || {
        let listener = HotkeyListener::new(hk_tx, lookup_hotkey);
        health::supervise("Hotkey listener", |h| &mut h.hotkey, || listener.run());
    });

    // Initialise GTK4 application
    app.connect_activate(move |app| {
        log::info!("GTK4 application activated, entering event loop");
        // GTK4 requires holding the application alive for daemons that don't immediately open a window.
        // std::mem::forget ensures the hold is never dropped until process exit.
        std::mem::forget(app.hold());
    });

    let prompt_app = app.downgrade();
    let prompt_wordnet = wordnet.clone();
    let prompt_config = config_arc.clone();
    crate::prompt::install(&app, move |word| {
        if let Some(app) = prompt_app.upgrade() {
            let (x, y) = selection::pointer_position().unwrap_or((0, 0));
            handle_lookup(
                &app,
                word,
                prompt_wordnet.clone(),
                prompt_config.clone(),
                x,
                y,
            );
        }
    });

    // Process events from selection watcher
    let app_clone = app.clone();
    let wordnet_sel = wordnet.clone();
    let config_sel = config_arc.clone();
    glib::MainContext::default().spawn_local(async move {
        while let Some(event) = selection_rx.recv().await {
            handle_lookup(
                &app_clone,
                event.text,
                wordnet_sel.clone(),
                config_sel.clone(),
                event.x,
                event.y,
            );
        }
    });

    // Process events from hotkey listener
    let app_clone = app.clone();
    let wordnet_hk = wordnet.clone();
    let config_hk = config_arc.clone();
    glib::MainContext::default().spawn_local(async move {
        while let Some(event) = hotkey_rx.recv().await {
            match event {
                HotkeyEvent::Lookup(x, y) => {
                    // Never block GTK (including the doctor endpoint) while
                    // waiting for an external application to convert PRIMARY.
                    let selected =
                        tokio::task::spawn_blocking(|| selection::read_primary_selection().ok())
                            .await;
                    match selected {
                        Ok(Some(text)) if !text.is_empty() => {
                            handle_lookup(
                                &app_clone,
                                text,
                                wordnet_hk.clone(),
                                config_hk.clone(),
                                x,
                                y,
                            );
                        }
                        _ => {
                            health::update(|h| h.read_failures += 1);
                            log::debug!("Hotkey selection empty or unreadable");
                        }
                    }
                }
            }
        }
    });

    // Handle SIGINT/SIGTERM for clean shutdown using GTK's main-thread signal handler
    let app_for_sigint = app.clone();
    glib::unix_signal_add_local(libc::SIGINT, move || {
        log::info!("Received SIGINT, shutting down...");
        app_for_sigint.quit();
        glib::ControlFlow::Break
    });
    let app_for_sigterm = app.clone();
    glib::unix_signal_add_local(libc::SIGTERM, move || {
        log::info!("Received SIGTERM, shutting down...");
        app_for_sigterm.quit();
        glib::ControlFlow::Break
    });

    app.run_with_args::<String>(&[]);
}

/// Handle a word lookup and show the popup.
fn handle_lookup(
    app: &gtk4::Application,
    word: String,
    wordnet: Arc<WordNetIndex>,
    config: Arc<Config>,
    x: i32,
    y: i32,
) {
    let app = app.clone();
    glib::MainContext::default().spawn_local(async move {
        health::update(|h| h.lookups += 1);

        let config_lookup = config.clone();
        let result =
            tokio::task::spawn_blocking(move || lookup::lookup(&word, &wordnet, &config_lookup))
                .await;

        match result {
            Ok(Ok(definitions)) => {
                popup::show(&app, definitions, &config, x, y);
            }
            Ok(Err(e)) => {
                health::update(|h| h.failed += 1);
                // Optionally show a not-found notification
                if let Err(notify_err) = notify_rust::Notification::new()
                    .summary("wd")
                    .body(&format!("{}", e))
                    .timeout(3000)
                    .show()
                {
                    log::debug!("Failed to show notification: {}", notify_err);
                }
            }
            Err(_) => {
                health::update(|h| h.failed += 1);
                log::error!("Lookup task failed");
            }
        }
    });
}

/// Helper to patch an Exec line in a .desktop file to prefix it with an environment variable.
fn patch_exec_command(content: &str, target_cmd: &str, env_prefix: &str) -> Option<String> {
    let mut modified = false;
    let mut lines = Vec::new();

    for line in content.lines() {
        if let Some(exec_val) = line.strip_prefix("Exec=") {
            let trimmed = exec_val.trim_start();
            let matches_binary = trimmed == target_cmd
                || trimmed.starts_with(&format!("{} ", target_cmd))
                || trimmed == format!("/usr/bin/{}", target_cmd)
                || trimmed.starts_with(&format!("/usr/bin/{} ", target_cmd));

            if matches_binary {
                lines.push(format!("Exec=env {} {}", env_prefix, trimmed));
                modified = true;
                continue;
            }
        }
        lines.push(line.to_string());
    }

    if modified {
        let mut result = lines.join("\n");
        if content.ends_with('\n') {
            result.push('\n');
        }
        Some(result)
    } else {
        None
    }
}

fn apply_desktop_override(
    system_desktop: &std::path::Path,
    local_desktop: &std::path::Path,
    target_cmd: &str,
    env_prefix: &str,
    viewer_name: &str,
) {
    let source_path = if local_desktop.exists() {
        local_desktop
    } else if system_desktop.exists() {
        system_desktop
    } else {
        return;
    };

    if let Ok(content) = std::fs::read_to_string(source_path) {
        if let Some(updated) = patch_exec_command(&content, target_cmd, env_prefix) {
            log::info!(
                "Wayland detected. Writing {} desktop override for XWayland.",
                viewer_name
            );
            if let Err(e) = std::fs::write(local_desktop, updated) {
                log::warn!(
                    "Failed to write local {} desktop override: {}",
                    viewer_name,
                    e
                );
            }
        }
    }
}

// (desktop file, requested backend). Doctor inspects exactly these launchers.
pub const VIEWERS: &[(&str, &str)] = &[
    ("org.gnome.Papers.desktop", "GDK_BACKEND=x11"),
    ("papers.desktop", "GDK_BACKEND=x11"),
    ("org.gnome.Evince.desktop", "GDK_BACKEND=x11"),
    ("org.kde.okular.desktop", "QT_QPA_PLATFORM=xcb"),
];

fn setup_wayland_pdf_compatibility() {
    if std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland") {
        let Some(local_apps_dir) = dirs::data_dir().map(|p| p.join("applications")) else {
            return;
        };
        if let Err(e) = std::fs::create_dir_all(&local_apps_dir) {
            log::warn!("Cannot create local applications directory: {e}");
            return;
        }
        for &(filename, backend) in VIEWERS {
            let name = filename
                .trim_end_matches(".desktop")
                .rsplit('.')
                .next()
                .unwrap_or_default();
            apply_desktop_override(
                &std::path::Path::new("/usr/share/applications").join(filename),
                &local_apps_dir.join(filename),
                &name.to_lowercase(),
                backend,
                name,
            );
        }
        // Refresh desktop associations in the same XDG data directory.
        if let Ok(status) = std::process::Command::new("update-desktop-database")
            .arg(&local_apps_dir)
            .status()
        {
            if !status.success() {
                log::debug!("update-desktop-database exited with non-zero status.");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_patch_exec_command_papers() {
        let input = "[Desktop Entry]\nName=Papers\nExec=papers %U\nType=Application\n";
        let patched = patch_exec_command(input, "papers", "GDK_BACKEND=x11").unwrap();
        assert_eq!(
            patched,
            "[Desktop Entry]\nName=Papers\nExec=env GDK_BACKEND=x11 papers %U\nType=Application\n"
        );
    }

    #[test]
    fn test_patch_exec_command_usr_bin() {
        let input = "[Desktop Entry]\nName=Papers\nExec=/usr/bin/papers %U\nType=Application\n";
        let patched = patch_exec_command(input, "papers", "GDK_BACKEND=x11").unwrap();
        assert_eq!(
            patched,
            "[Desktop Entry]\nName=Papers\nExec=env GDK_BACKEND=x11 /usr/bin/papers %U\nType=Application\n"
        );
    }

    #[test]
    fn test_patch_exec_command_already_patched() {
        let input =
            "[Desktop Entry]\nName=Papers\nExec=env GDK_BACKEND=x11 papers %U\nType=Application\n";
        assert!(patch_exec_command(input, "papers", "GDK_BACKEND=x11").is_none());
    }

    #[test]
    fn patches_both_papers_entries_without_touching_other_commands() {
        let input="[Desktop Entry]\nTryExec=papers\nExec=papers %U\n[Desktop Action new-window]\nExec=env GDK_BACKEND=x11 papers\n";
        let output = patch_exec_command(input, "papers", "GDK_BACKEND=x11").unwrap();
        assert_eq!(output.matches("Exec=env GDK_BACKEND=x11 papers").count(), 2);
        assert!(output.contains("TryExec=papers"));
        assert!(patch_exec_command(&output, "papers", "GDK_BACKEND=x11").is_none());
    }

    #[test]
    fn test_patch_exec_command_unmatched() {
        let input = "[Desktop Entry]\nName=Text Editor\nExec=gedit %U\nType=Application\n";
        assert!(patch_exec_command(input, "papers", "GDK_BACKEND=x11").is_none());
    }
}
