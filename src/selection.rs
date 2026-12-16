//! X11 PRIMARY selection watcher via x11rb.
//! Emits word events when selection changes in a PDF viewer.

use crate::health::{self, State};

/// Known PDF viewer window class names.
pub const PDF_VIEWER_CLASSES: &[&str] = &[
    "evince",
    "Evince",
    "okular",
    "Okular",
    "papers",
    "Papers",
    "org.gnome.Evince",
    "org.gnome.Papers",
    "org.kde.okular",
    "atril",
    "Atril",
    "xreader",
    "Xreader",
];

/// Known PDF viewer process names for _NET_WM_PID fallback.
pub const PDF_VIEWER_PROCESSES: &[&str] = &[
    "evince", "okular", "epdfview", "mupdf", "zathura", "qpdfview", "papers", "atril", "xreader",
];

/// Event emitted when a word is selected in a PDF viewer.
#[derive(Debug, Clone)]
pub struct SelectionEvent {
    pub text: String,
    pub x: i32,
    pub y: i32,
}

/// X11 PRIMARY selection watcher.
///
/// Uses XFixes to monitor selection changes, checks if the source window
/// belongs to a known PDF viewer, and sends selected text through a channel.
pub struct SelectionWatcher {
    sender: tokio::sync::mpsc::UnboundedSender<SelectionEvent>,
    pdf_auto_trigger: bool,
}

impl SelectionWatcher {
    /// Create a new selection watcher.
    pub fn new(
        sender: tokio::sync::mpsc::UnboundedSender<SelectionEvent>,
        pdf_auto_trigger: bool,
    ) -> Self {
        SelectionWatcher {
            sender,
            pdf_auto_trigger,
        }
    }

    /// Start watching for X11 PRIMARY selection changes.
    ///
    /// This function blocks and runs in its own thread.
    /// It connects to the X11 display, registers for XFixesSelectionNotify
    /// events on the PRIMARY selection, and monitors for changes.
    pub fn run(&self) -> Result<(), Box<dyn std::error::Error>> {
        if !self.pdf_auto_trigger {
            health::update(|h| h.selection.state = State::Disabled);
            log::info!("PDF auto-trigger disabled, selection watcher not started");
            return Ok(());
        }

        use x11rb::connection::Connection;
        use x11rb::protocol::xfixes::{self, ConnectionExt as XFixesExt};
        use x11rb::protocol::xproto::{self, ConnectionExt};

        let (conn, screen_num) = x11rb::connect(None)?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;

        // Query XFixes extension and get its event base
        let xfixes_info = conn.xfixes_query_version(5, 0)?.reply()?;
        let _ = xfixes_info; // version confirmed

        // Get extension info for event-base arithmetic
        let ext_info = conn.query_extension(b"XFIXES")?.reply()?;
        // XFixes SelectionNotify is event_base + 0
        let xfixes_selection_notify_type = ext_info.first_event;

        // Get PRIMARY atom
        let primary_atom = xproto::AtomEnum::PRIMARY;

        // Create a window to receive selection events
        let event_window = conn.generate_id()?;
        conn.create_window(
            0,
            event_window,
            root,
            0,
            0,
            1,
            1,
            0,
            xproto::WindowClass::INPUT_ONLY,
            0,
            &xproto::CreateWindowAux::new(),
        )?
        .check()?;

        // Register for selection change notifications
        conn.xfixes_select_selection_input(
            event_window,
            primary_atom.into(),
            xfixes::SelectionEventMask::SET_SELECTION_OWNER
                | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY
                | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE,
        )?
        .check()?;

        conn.flush()?;
        health::update(|h| h.selection.state = State::Ready);

        log::info!("Selection watcher started, monitoring PRIMARY selection");

        // UTF8_STRING atom for selection conversion
        let utf8_string = conn.intern_atom(false, b"UTF8_STRING")?.reply()?.atom;
        let wd_sel = conn.intern_atom(false, b"WD_SELECTION")?.reply()?.atom;

        // Event loop
        loop {
            let event = conn.wait_for_event()?;

            // Check for XFixes SelectionNotify events
            let event_type = event.response_type() & 0x7f;
            log::debug!("X11 event received: type={}", event_type);

            // XFixes selection notify event type (first_event + 0)
            if event_type == xfixes_selection_notify_type {
                log::debug!("XFixes SelectionNotify received");
                // Read the selection owner window
                let selection_owner = conn
                    .get_selection_owner(primary_atom.into())?
                    .reply()?
                    .owner;

                if selection_owner == 0 {
                    continue;
                }
                health::update(|h| h.events += 1);

                // Wayland proxy clipboard windows might not have WM_CLASS or PID.
                // Thus, we also check the active window!
                let active_window_atom = conn
                    .intern_atom(false, b"_NET_ACTIVE_WINDOW")?
                    .reply()?
                    .atom;
                let active_window = match conn
                    .get_property(false, root, active_window_atom, xproto::AtomEnum::ANY, 0, 1)?
                    .reply()
                {
                    Ok(prop) => prop.value32().and_then(|mut iter| iter.next()).unwrap_or(0),
                    Err(_) => 0,
                };

                let is_pdf = (selection_owner != 0
                    && self.is_pdf_viewer_window(&conn, selection_owner))
                    || (active_window != 0 && self.is_pdf_viewer_window(&conn, active_window));

                if !is_pdf {
                    log::debug!(
                        "Neither selection owner nor active window is a PDF viewer, skipping"
                    );
                    continue;
                }

                health::update(|h| h.pdf += 1);
                // Request the selection content
                conn.convert_selection(
                    event_window,
                    primary_atom.into(),
                    utf8_string,
                    wd_sel,
                    x11rb::CURRENT_TIME,
                )?;
                conn.flush()?;
            }

            // Handle SelectionNotify (response to convert_selection)
            if let x11rb::protocol::Event::SelectionNotify(notify) = event {
                if notify.requestor != event_window
                    || notify.selection != u32::from(primary_atom)
                    || notify.target != utf8_string
                {
                    continue;
                }
                if notify.property != wd_sel {
                    health::update(|h| h.conversion_errors += 1);
                    continue;
                }
                // Read only the property for this successful conversion.
                let prop = conn
                    .get_property(true, event_window, wd_sel, utf8_string, 0, 1024 * 1024)?
                    .reply()?;

                let Ok(text) = String::from_utf8(prop.value) else {
                    health::update(|h| h.empty += 1);
                    continue;
                };
                let text = text.trim();
                if text.is_empty() {
                    health::update(|h| h.empty += 1);
                } else if text.split_whitespace().nth(3).is_some() {
                    // No slicing by byte index: a multibyte character can cross byte 50.
                    health::update(|h| h.too_long += 1);
                } else {
                    let pointer = conn.query_pointer(root)?.reply()?;
                    health::update(|h| h.accepted += 1);
                    let _ = self.sender.send(SelectionEvent {
                        text: text.to_owned(),
                        x: pointer.root_x as i32,
                        y: pointer.root_y as i32,
                    });
                }
            }
        }
    }

    /// Check if a window belongs to a known PDF viewer by examining WM_CLASS,
    /// traversing up the window tree since the selection owner might be a child window.
    fn is_pdf_viewer_window(
        &self,
        conn: &impl x11rb::protocol::xproto::ConnectionExt,
        window: u32,
    ) -> bool {
        let wm_class_atom = match conn.intern_atom(false, b"WM_CLASS") {
            Ok(cookie) => match cookie.reply() {
                Ok(reply) => reply.atom,
                Err(_) => return false,
            },
            Err(_) => return false,
        };

        let mut current_window = window;

        // Traverse up the window tree
        for depth in 0..10 {
            if current_window == 0 {
                break;
            }

            let prop = match conn.get_property(
                false,
                current_window,
                wm_class_atom,
                x11rb::protocol::xproto::AtomEnum::ANY,
                0,
                1024,
            ) {
                Ok(cookie) => match cookie.reply() {
                    Ok(prop) => prop,
                    Err(e) => {
                        log::debug!("get_property reply error at depth {}: {:?}", depth, e);
                        break;
                    }
                },
                Err(e) => {
                    log::debug!("get_property error at depth {}: {:?}", depth, e);
                    break;
                }
            };

            if !prop.value.is_empty() {
                // WM_CLASS is two null-terminated strings: instance\0class\0
                // We must split on null bytes, not treat as a single UTF-8 string
                let segments: Vec<&[u8]> = prop.value.split(|&b| b == 0).collect();
                for seg in &segments {
                    if seg.is_empty() {
                        continue;
                    }
                    let seg_str = String::from_utf8_lossy(seg).to_lowercase();
                    log::debug!(
                        "WM_CLASS segment found on win {}: {:?}",
                        current_window,
                        seg_str
                    );
                    for class_name in PDF_VIEWER_CLASSES {
                        if seg_str.contains(&class_name.to_lowercase()) {
                            log::debug!("PDF viewer detected: {:?}", seg_str);
                            return true;
                        }
                    }
                }
                log::debug!("WM_CLASS found on win {} but no match.", current_window);
            }

            // Try parent window
            match conn.query_tree(current_window) {
                Ok(cookie) => match cookie.reply() {
                    Ok(tree) => {
                        if tree.parent == current_window
                            || tree.parent == 0
                            || tree.parent == tree.root
                        {
                            log::debug!("Reached root/null at depth {}. Treating as Wayland proxy window, proceeding to fallback.", depth);
                            break;
                        }
                        log::debug!(
                            "WM_CLASS empty/mismatched on win {}, trying parent: {}",
                            current_window,
                            tree.parent
                        );
                        current_window = tree.parent;
                    }
                    Err(e) => {
                        log::debug!("query_tree reply error: {:?}", e);
                        break;
                    }
                },
                Err(e) => {
                    log::debug!("query_tree error: {:?}", e);
                    break;
                }
            }
        }

        // --- Stage 2: _NET_WM_PID fallback for XWayland proxy windows ---
        log::debug!("WM_CLASS traversal exhausted without finding an identity. Trying _NET_WM_PID fallback.");

        let net_wm_pid_atom = match conn.intern_atom(false, b"_NET_WM_PID") {
            Ok(cookie) => match cookie.reply() {
                Ok(reply) => reply.atom,
                Err(_) => return false,
            },
            Err(_) => return false,
        };

        let mut current_window = window; // Restart from original selection owner window

        for depth in 0..10 {
            if current_window == 0 {
                break;
            }

            let prop = match conn.get_property(
                false,
                current_window,
                net_wm_pid_atom,
                x11rb::protocol::xproto::AtomEnum::ANY,
                0,
                1,
            ) {
                Ok(cookie) => match cookie.reply() {
                    Ok(prop) => prop,
                    Err(e) => {
                        log::debug!(
                            "_NET_WM_PID get_property reply error at depth {}: {:?}",
                            depth,
                            e
                        );
                        break;
                    }
                },
                Err(e) => {
                    log::debug!("_NET_WM_PID get_property error at depth {}: {:?}", depth, e);
                    break;
                }
            };

            if let Some(mut iter) = prop.value32() {
                if let Some(pid) = iter.next() {
                    log::debug!("_NET_WM_PID found on win {}: {}", current_window, pid);
                    let comm_path = format!("/proc/{}/comm", pid);
                    if let Ok(comm) = std::fs::read_to_string(&comm_path) {
                        let comm = comm.trim().to_lowercase();
                        log::debug!("Process name for PID {}: {}", pid, comm);
                        for process_name in PDF_VIEWER_PROCESSES {
                            if comm == *process_name {
                                log::debug!(
                                    "PDF viewer process detected via _NET_WM_PID: {:?}",
                                    comm
                                );
                                return true;
                            }
                        }
                        log::debug!("Process name {} did not match any known PDF viewer. Continuing to parent.", comm);
                    } else {
                        log::debug!("Failed to read {}", comm_path);
                    }
                }
            }

            // _NET_WM_PID not found or not matched, try parent window
            match conn.query_tree(current_window) {
                Ok(cookie) => match cookie.reply() {
                    Ok(tree) => {
                        if tree.parent == current_window
                            || tree.parent == 0
                            || tree.parent == tree.root
                        {
                            log::debug!(
                                "Reached root/null at depth {} trying to find _NET_WM_PID.",
                                depth
                            );
                            break;
                        }
                        log::debug!(
                            "_NET_WM_PID empty/mismatched on win {}, trying parent: {}",
                            current_window,
                            tree.parent
                        );
                        current_window = tree.parent;
                    }
                    Err(e) => {
                        log::debug!("query_tree reply error for _NET_WM_PID: {:?}", e);
                        break;
                    }
                },
                Err(e) => {
                    log::debug!("query_tree error for _NET_WM_PID: {:?}", e);
                    break;
                }
            }
        }

        false
    }
}

pub fn pointer_position() -> Option<(i32, i32)> {
    use x11rb::{connection::Connection, protocol::xproto::ConnectionExt};
    let (conn, num) = x11rb::connect(None).ok()?;
    let reply = conn
        .query_pointer(conn.setup().roots[num].root)
        .ok()?
        .reply()
        .ok()?;
    Some((reply.root_x.into(), reply.root_y.into()))
}

/// Read the current X11 PRIMARY selection text.
pub fn read_primary_selection() -> Result<String, Box<dyn std::error::Error>> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{self, ConnectionExt};

    let (conn, screen_num) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;

    let utf8_string = conn.intern_atom(false, b"UTF8_STRING")?.reply()?.atom;
    let wd_sel = conn.intern_atom(false, b"WD_SEL_READ")?.reply()?.atom;

    // Create a temporary window
    let window = conn.generate_id()?;
    conn.create_window(
        0,
        window,
        root,
        0,
        0,
        1,
        1,
        0,
        xproto::WindowClass::INPUT_ONLY,
        0,
        &xproto::CreateWindowAux::new(),
    )?;

    // Request selection conversion
    conn.convert_selection(
        window,
        xproto::AtomEnum::PRIMARY.into(),
        utf8_string,
        wd_sel,
        x11rb::CURRENT_TIME,
    )?;
    conn.flush()?;

    // Wait for SelectionNotify with timeout
    let mut wait_time = 0;
    loop {
        if let Some(event) = conn.poll_for_event()? {
            if let x11rb::protocol::Event::SelectionNotify(reply) = event {
                if reply.requestor == window && reply.target == utf8_string {
                    if reply.property != wd_sel {
                        return Err("PRIMARY conversion refused".into());
                    }
                    break;
                }
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(10));
            wait_time += 10;
            if wait_time > 1000 {
                return Err("Timeout waiting for SelectionNotify".into());
            }
        }
    }

    // Read the property
    let prop = conn
        .get_property(true, window, wd_sel, utf8_string, 0, 1024 * 1024)?
        .reply()?;

    conn.destroy_window(window)?;
    conn.flush()?;

    let text =
        String::from_utf8(prop.value).map_err(|e| format!("Invalid UTF-8 in selection: {}", e))?;

    Ok(text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pdf_viewer_classes_include_papers() {
        assert!(PDF_VIEWER_CLASSES.contains(&"papers"));
        assert!(PDF_VIEWER_CLASSES.contains(&"Papers"));
        assert!(PDF_VIEWER_CLASSES.contains(&"org.gnome.Papers"));
        assert!(PDF_VIEWER_CLASSES.contains(&"evince"));
        assert!(PDF_VIEWER_CLASSES.contains(&"okular"));
    }

    #[test]
    fn test_pdf_viewer_processes_include_papers() {
        assert!(PDF_VIEWER_PROCESSES.contains(&"papers"));
        assert!(PDF_VIEWER_PROCESSES.contains(&"evince"));
        assert!(PDF_VIEWER_PROCESSES.contains(&"okular"));
    }
}
