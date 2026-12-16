//! Registers global hotkeys via XGrabKey (x11rb).
//! Emits trigger events to the daemon loop.

/// Event emitted when a global hotkey is pressed.
#[derive(Debug, Clone)]
pub enum HotkeyEvent {
    /// User pressed the lookup hotkey. Contains pointer coordinates.
    Lookup(i32, i32),
}

/// Parse a hotkey string like "Ctrl+Alt+W" into X11 modifier mask and keycode.
struct ParsedHotkey {
    modifiers: u16,
    keysym: u32,
}

fn parse_hotkey_string(hotkey: &str) -> Result<ParsedHotkey, String> {
    use x11rb::protocol::xproto;

    let parts: Vec<&str> = hotkey.split('+').collect();
    if parts.is_empty() {
        return Err("Empty hotkey string".to_string());
    }

    let mut modifiers: u16 = 0;
    let key_part = parts.last().ok_or("No key specified")?;

    for part in &parts[..parts.len() - 1] {
        match part.to_lowercase().as_str() {
            "ctrl" | "control" => modifiers |= u16::from(xproto::ModMask::CONTROL),
            "alt" | "mod1" => modifiers |= u16::from(xproto::ModMask::M1),
            "shift" => modifiers |= u16::from(xproto::ModMask::SHIFT),
            "super" | "mod4" => modifiers |= u16::from(xproto::ModMask::M4),
            other => return Err(format!("Unknown modifier: {}", other)),
        }
    }

    // Convert key name to X11 keysym
    let keysym = key_name_to_keysym(key_part)?;

    Ok(ParsedHotkey { modifiers, keysym })
}

fn key_name_to_keysym(key: &str) -> Result<u32, String> {
    // Common key mappings
    match key.to_uppercase().as_str() {
        "A" => Ok(0x61),
        "B" => Ok(0x62),
        "C" => Ok(0x63),
        "D" => Ok(0x64),
        "E" => Ok(0x65),
        "F" => Ok(0x66),
        "G" => Ok(0x67),
        "H" => Ok(0x68),
        "I" => Ok(0x69),
        "J" => Ok(0x6a),
        "K" => Ok(0x6b),
        "L" => Ok(0x6c),
        "M" => Ok(0x6d),
        "N" => Ok(0x6e),
        "O" => Ok(0x6f),
        "P" => Ok(0x70),
        "Q" => Ok(0x71),
        "R" => Ok(0x72),
        "S" => Ok(0x73),
        "T" => Ok(0x74),
        "U" => Ok(0x75),
        "V" => Ok(0x76),
        "W" => Ok(0x77),
        "X" => Ok(0x78),
        "Y" => Ok(0x79),
        "Z" => Ok(0x7a),
        "SPACE" => Ok(0x20),
        "RETURN" | "ENTER" => Ok(0xff0d),
        "ESCAPE" | "ESC" => Ok(0xff1b),
        "TAB" => Ok(0xff09),
        "F1" => Ok(0xffbe),
        "F2" => Ok(0xffbf),
        "F3" => Ok(0xffc0),
        "F4" => Ok(0xffc1),
        "F5" => Ok(0xffc2),
        "F6" => Ok(0xffc3),
        "F7" => Ok(0xffc4),
        "F8" => Ok(0xffc5),
        "F9" => Ok(0xffc6),
        "F10" => Ok(0xffc7),
        "F11" => Ok(0xffc8),
        "F12" => Ok(0xffc9),
        // Add robust fallback for single chars
        other if other.len() == 1 => {
            let ch = other.chars().next().unwrap();
            Ok(ch as u32)
        }
        _ => Err(format!("Unknown key: {}", key)),
    }
}

use crate::health::{self, State};

/// Global hotkey registrar and listener.
pub struct HotkeyListener {
    sender: tokio::sync::mpsc::UnboundedSender<HotkeyEvent>,
    lookup_hotkey: String,
}

impl HotkeyListener {
    /// Create a new hotkey listener.
    pub fn new(
        sender: tokio::sync::mpsc::UnboundedSender<HotkeyEvent>,
        lookup_hotkey: String,
    ) -> Self {
        HotkeyListener {
            sender,
            lookup_hotkey,
        }
    }

    /// Register global hotkeys and start listening.
    /// This function blocks and should run in its own thread.
    pub fn run(&self) -> Result<(), Box<dyn std::error::Error>> {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{self, ConnectionExt};

        if self.lookup_hotkey.trim().is_empty() {
            health::update(|h| h.hotkey.state = State::Disabled);
            return Ok(());
        }
        let (conn, screen_num) = x11rb::connect(None)?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;

        let lookup = match parse_hotkey_string(&self.lookup_hotkey) {
            Ok(hk) => hk,
            Err(e) => {
                health::update(|h| h.hotkey.state = State::Invalid);
                log::warn!("Invalid shortcut: {e}");
                return Ok(());
            }
        };

        // Get keycodes from keysyms
        let setup = conn.setup();
        let min_keycode = setup.min_keycode;
        let max_keycode = setup.max_keycode;

        let keyboard_mapping = conn
            .get_keyboard_mapping(min_keycode, max_keycode - min_keycode + 1)?
            .reply()?;

        let keysyms_per_keycode = keyboard_mapping.keysyms_per_keycode as usize;

        let lookup_keycode = find_keycode(
            &keyboard_mapping.keysyms,
            keysyms_per_keycode,
            min_keycode,
            lookup.keysym,
        )
        .ok_or_else(|| {
            format!(
                "Cannot find keycode for lookup hotkey: {}",
                self.lookup_hotkey
            )
        })?;

        // Grab the keys on root window
        // Find modifier mask for Num_Lock (keysym 0xff7f)
        let num_lock_keysym = 0xff7f; // XK_Num_Lock
        let mut num_lock_mask: u16 = 0;
        let mut num_lock_keycode = 0;

        if let Some(code) = find_keycode(
            &keyboard_mapping.keysyms,
            keysyms_per_keycode,
            min_keycode,
            num_lock_keysym,
        ) {
            num_lock_keycode = code;
        }

        let modmap = conn.get_modifier_mapping()?.reply()?;
        let kpm = modmap.keycodes_per_modifier() as usize;

        for (i, chunk) in modmap.keycodes.chunks(kpm).enumerate() {
            if num_lock_keycode != 0 && chunk.contains(&num_lock_keycode) {
                num_lock_mask = 1 << i;
                break;
            }
        }

        let caps_lock_mask: u16 = 0x02; // LockMask
        let extra_modifiers: [u16; 4] = [
            0,
            num_lock_mask,
            caps_lock_mask,
            num_lock_mask | caps_lock_mask,
        ];

        for extra in &extra_modifiers {
            if let Err(e) = conn
                .grab_key(
                    false,
                    root,
                    (lookup.modifiers | extra).into(),
                    lookup_keycode,
                    xproto::GrabMode::ASYNC,
                    xproto::GrabMode::ASYNC,
                )?
                .check()
            {
                if matches!(&e, x11rb::errors::ReplyError::X11Error(err) if err.error_kind == x11rb::protocol::ErrorKind::Access)
                {
                    health::update(|h| h.hotkey.state = State::Conflict);
                }
                return Err(e.into());
            }
        }

        conn.flush()?;
        health::update(|h| h.hotkey.state = State::Ready);

        log::info!("Hotkeys registered: lookup={}", self.lookup_hotkey);

        // Event loop
        loop {
            let event = conn.wait_for_event()?;

            if let x11rb::protocol::Event::KeyPress(kp) = event {
                let detail = kp.detail; // keycode
                let state = u16::from(kp.state);

                // Mask out NumLock and CapsLock
                let clean_state = clean_modifiers(state, num_lock_mask);

                if detail == lookup_keycode && clean_state == lookup.modifiers {
                    health::update(|h| h.presses += 1);
                    log::debug!("Lookup hotkey pressed");
                    if let Ok(pointer) = conn.query_pointer(root)?.reply() {
                        let _ = self.sender.send(HotkeyEvent::Lookup(
                            pointer.root_x as i32,
                            pointer.root_y as i32,
                        ));
                    }
                }
            }
        }
    }
}

/// Find the keycode for a given keysym in the keyboard mapping.
fn find_keycode(
    keysyms: &[u32],
    keysyms_per_keycode: usize,
    min_keycode: u8,
    target_keysym: u32,
) -> Option<u8> {
    for (i, chunk) in keysyms.chunks(keysyms_per_keycode).enumerate() {
        for ks in chunk {
            if *ks == target_keysym {
                return Some(min_keycode + i as u8);
            }
        }
    }
    None
}

// The high bits contain mouse buttons. A selection can still be held when
// the user presses the shortcut. Keep the eight keyboard modifiers only.
fn clean_modifiers(state: u16, num_lock: u16) -> u16 {
    (state & 0xff) & !(num_lock | 0x02)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_accepts_locks_and_mouse_buttons_but_rejects_shift() {
        let key = parse_hotkey_string("Ctrl+Alt+W").unwrap();
        assert_eq!(key.keysym, 0x77);
        for extra in [0, 2, 16, 18, 256, 512, 1024] {
            assert_eq!(clean_modifiers(12 | extra, 16), key.modifiers);
        }
        assert_ne!(clean_modifiers(13, 16), key.modifiers);
    }
}
