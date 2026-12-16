//! GTK4 popup window. Receives Definition, renders near cursor,
//! handles dismiss and annotation hotkey.

use crate::config::Config;
use crate::types::Definition;
use gtk4::prelude::*;
use gtk4::{
    gdk, glib, Application, ApplicationWindow, Box as GtkBox, CssProvider, Label, Orientation,
    ScrolledWindow,
};

thread_local! {
    static ACTIVE_WINDOW: std::cell::RefCell<Option<ApplicationWindow>> = const { std::cell::RefCell::new(None) };
    static CSS_PROVIDER: std::cell::RefCell<Option<CssProvider>> = const { std::cell::RefCell::new(None) };
}

fn parse_hex_color(color: &str) -> Option<(u8, u8, u8)> {
    let c = color.trim().strip_prefix('#').unwrap_or(color.trim());
    if !c.is_ascii() {
        return None;
    }
    if c.len() == 6 {
        let r = u8::from_str_radix(&c[0..2], 16).ok()?;
        let g = u8::from_str_radix(&c[2..4], 16).ok()?;
        let b = u8::from_str_radix(&c[4..6], 16).ok()?;
        Some((r, g, b))
    } else if c.len() == 3 {
        let r = u8::from_str_radix(&c[0..1], 16).ok()?;
        let g = u8::from_str_radix(&c[1..2], 16).ok()?;
        let b = u8::from_str_radix(&c[2..3], 16).ok()?;
        Some((r * 17, g * 17, b * 17))
    } else {
        match color.to_lowercase().as_str() {
            "white" => Some((255, 255, 255)),
            "black" => Some((0, 0, 0)),
            _ => None,
        }
    }
}

fn relative_luminance(r: u8, g: u8, b: u8) -> f64 {
    fn srgb_to_linear(v: u8) -> f64 {
        let val = (v as f64) / 255.0;
        if val <= 0.04045 {
            val / 12.92
        } else {
            ((val + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * srgb_to_linear(r) + 0.7152 * srgb_to_linear(g) + 0.0722 * srgb_to_linear(b)
}

fn contrast_ratio(l1: f64, l2: f64) -> f64 {
    let (bright, dark) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
    (bright + 0.05) / (dark + 0.05)
}

/// Ensures the text color has adequate contrast against the background color.
/// If contrast is insufficient (< 3.0:1), automatically selects a high-contrast text color.
pub fn ensure_contrast(text_color: &str, bg_color: &str) -> String {
    if let (Some((tr, tg, tb)), Some((br, bg, bb))) =
        (parse_hex_color(text_color), parse_hex_color(bg_color))
    {
        let text_lum = relative_luminance(tr, tg, tb);
        let bg_lum = relative_luminance(br, bg, bb);
        let ratio = contrast_ratio(text_lum, bg_lum);
        if ratio < 3.0 {
            if bg_lum > 0.4 {
                "#1f2328".to_string()
            } else {
                "#f0f6fc".to_string()
            }
        } else {
            text_color.to_string()
        }
    } else {
        text_color.to_string()
    }
}

fn generate_css(config: &Config) -> String {
    let font_size = config.popup_font_size;
    let bg_color = config.bg_color();
    let text_color = ensure_contrast(config.text_color(), bg_color);
    let header_color = ensure_contrast(config.header_color(), bg_color);
    let accent_color = config.accent_color();
    let border_color = config.border_color();
    let example_color = config.example_color();

    format!(
        r#"
        window {{
            background-color: {bg_color};
            border-radius: 12px;
            border: 1px solid {border_color};
        }}
        .popup-container {{
            padding: 16px;
        }}
        .word-header {{
            color: {header_color};
            font-size: {h_size}pt;
            font-weight: bold;
        }}
        .pos-label {{
            color: {example_color};
            font-size: {font_size}pt;
            font-style: italic;
        }}
        .definition-text {{
            color: {text_color};
            font-size: {font_size}pt;
        }}
        .example-text {{
            color: {example_color};
            font-size: {ex_size}pt;
            font-style: italic;
        }}
        .source-label {{
            color: {example_color};
            font-size: {src_size}pt;
        }}
        .sense-number {{
            color: {accent_color};
            font-size: {font_size}pt;
            font-weight: bold;
        }}
        "#,
        bg_color = bg_color,
        border_color = border_color,
        header_color = header_color,
        h_size = font_size + 2,
        example_color = example_color,
        text_color = text_color,
        font_size = font_size,
        ex_size = font_size.saturating_sub(1),
        src_size = font_size.saturating_sub(2),
        accent_color = accent_color,
    )
}

/// Show a popup window near the cursor with the given definitions.
pub fn show(app: &Application, definitions: Vec<Definition>, config: &Config, x: i32, y: i32) {
    let timeout_ms = config.popup_timeout_ms;

    // Close the previous window if any to prevent task list accumulation
    ACTIVE_WINDOW.with(|active| {
        let old = active.borrow_mut().take();
        if let Some(old_window) = old {
            old_window.close();
        }
    });

    let window = ApplicationWindow::builder()
        .application(app)
        .title("wd")
        .default_width(380)
        .default_height(200)
        .decorated(false)
        .resizable(false)
        .build();

    // Store the new window reference
    ACTIVE_WINDOW.with(|active| {
        *active.borrow_mut() = Some(window.clone());
    });

    // Clear reference when the window is destroyed
    window.connect_destroy(move |destroyed| {
        ACTIVE_WINDOW.with(|active| {
            let mut borrow = active.borrow_mut();
            if let Some(ref current) = *borrow {
                if current == destroyed {
                    *borrow = None;
                }
            }
        });
    });

    // Load or update CSS provider with current config colors
    CSS_PROVIDER.with(|cell| {
        let mut opt = cell.borrow_mut();
        let provider = opt.get_or_insert_with(|| {
            let p = CssProvider::new();
            if let Some(display) = gdk::Display::default() {
                gtk4::style_context_add_provider_for_display(
                    &display,
                    &p,
                    gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            p
        });
        provider.load_from_data(&generate_css(config));
    });

    // Build content
    let container = GtkBox::new(Orientation::Vertical, 8);
    container.add_css_class("popup-container");

    for def in definitions {
        // Word header
        let header_box = GtkBox::new(Orientation::Horizontal, 8);
        let word_label = Label::new(Some(&def.word));
        word_label.add_css_class("word-header");
        header_box.append(&word_label);

        let pos_label = Label::new(Some(&format!("({})", def.pos)));
        pos_label.add_css_class("pos-label");
        header_box.append(&pos_label);

        container.append(&header_box);

        // Senses
        for (i, sense) in def.senses.iter().enumerate() {
            let sense_box = GtkBox::new(Orientation::Horizontal, 4);
            sense_box.set_margin_start(8);

            let num_label = Label::new(Some(&format!("{}.", i + 1)));
            num_label.add_css_class("sense-number");
            sense_box.append(&num_label);

            let def_label = Label::new(Some(&sense.definition));
            def_label.add_css_class("definition-text");
            def_label.set_wrap(true);
            def_label.set_xalign(0.0);
            def_label.set_hexpand(true);
            sense_box.append(&def_label);

            container.append(&sense_box);

            if let Some(ref example) = sense.example {
                let ex_label = Label::new(Some(&format!("\"{}\"", example)));
                ex_label.add_css_class("example-text");
                ex_label.set_wrap(true);
                ex_label.set_xalign(0.0);
                ex_label.set_margin_start(24);
                container.append(&ex_label);
            }
        }

        // Source label
        let source_label = Label::new(Some(&format!("[{}]", def.source)));
        source_label.add_css_class("source-label");
        source_label.set_xalign(1.0);
        source_label.set_margin_top(4);
        container.append(&source_label);
    }

    // Scrolled window for long definitions
    let scrolled = ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .max_content_height(400)
        .child(&container)
        .build();

    window.set_child(Some(&scrolled));

    // Escape key to dismiss
    let event_controller = gtk4::EventControllerKey::new();
    let window_clone = window.downgrade();
    event_controller.connect_key_pressed(move |_, keyval, _, _| {
        if keyval == gdk::Key::Escape {
            if let Some(win) = window_clone.upgrade() {
                win.close();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(event_controller);

    // Auto-dismiss timeout
    if timeout_ms > 0 {
        let window_clone = window.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(timeout_ms), move || {
            window_clone.close();
        });
    }

    window.connect_map(move |window| {
        crate::health::update(|h| h.mapped += 1);
        // Native Wayland toplevels are placed by the compositor. Searching
        // the X11 window tree here could move an unrelated window named wd.
        let Some(surface) = window
            .surface()
            .and_then(|s| s.downcast::<gdk4_x11::X11Surface>().ok())
        else {
            return;
        };
        let xid = surface.xid() as u32;
        surface.display().flush();
        let weak = window.downgrade();
        glib::idle_add_local_once(move || {
            if !weak.upgrade().is_some_and(|w| w.is_mapped()) {
                return;
            }
            match position_window(xid, x, y) {
                Ok(()) => crate::health::update(|h| h.moves += 1),
                Err(_) => {
                    crate::health::update(|h| h.move_failures += 1);
                    log::warn!("X11 popup move failed. Leaving the window visible.");
                }
            }
        });
    });
    crate::health::update(|h| h.presented += 1);
    window.present();
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Bounds {
    fn contains(self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
    fn place(self, cx: i32, cy: i32, w: i32, h: i32) -> (i32, i32) {
        let above = cy - h - 15;
        let y = if above < self.y { cy + 20 } else { above };
        (
            (cx - w / 2).clamp(self.x, self.x + (self.width - w).max(0)),
            y.clamp(self.y, self.y + (self.height - h).max(0)),
        )
    }
}

fn position_window(window: u32, cx: i32, cy: i32) -> Result<(), Box<dyn std::error::Error>> {
    use x11rb::connection::Connection;
    use x11rb::protocol::{
        randr::ConnectionExt as _,
        xproto::{ConfigureWindowAux, ConnectionExt as _},
    };
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let geom = conn.get_geometry(window)?.reply()?;
    // All measurements come from the same X server, in root pixels, including
    // on scaled displays. RandR 1.5 can be absent on older/nested servers.
    let monitor = conn
        .randr_get_monitors(root, true)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| {
            r.monitors
                .into_iter()
                .map(|m| Bounds {
                    x: m.x.into(),
                    y: m.y.into(),
                    width: m.width.into(),
                    height: m.height.into(),
                })
                .find(|m| m.contains(cx, cy))
        });
    let bounds = match monitor {
        Some(m) => m,
        None => {
            let g = conn.get_geometry(root)?.reply()?;
            Bounds {
                x: 0,
                y: 0,
                width: g.width.into(),
                height: g.height.into(),
            }
        }
    };
    let (x, y) = bounds.place(cx, cy, geom.width.into(), geom.height.into());
    conn.configure_window(window, &ConfigureWindowAux::new().x(x).y(y))?
        .check()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_stays_on_the_selected_monitor() {
        let right = Bounds {
            x: 3840,
            y: 0,
            width: 1920,
            height: 1080,
        };
        assert!(right.contains(3840, 0));
        assert!(!right.contains(3839, 0));
        assert!(!right.contains(5760, 100));
        assert_eq!(right.place(3850, 500, 380, 200), (3840, 285));
        assert_eq!(right.place(5759, 60, 380, 200), (5380, 80));
        let offset = Bounds {
            x: -900,
            y: 300,
            width: 900,
            height: 600,
        };
        assert_eq!(offset.place(-500, 310, 380, 200), (-690, 330));
        assert_eq!(offset.place(-2, 860, 2000, 1000), (-900, 300));
    }

    #[test]
    fn test_ensure_contrast_preserves_good_contrast() {
        // Light text on dark background
        let text = ensure_contrast("#ffffff", "#1e1e2e");
        assert_eq!(text, "#ffffff");

        // Dark text on light background
        let text = ensure_contrast("#000000", "#ffffff");
        assert_eq!(text, "#000000");
    }

    #[test]
    fn test_ensure_contrast_fixes_poor_contrast() {
        // Light text on white background -> adapt to dark
        let text = ensure_contrast("#ffffff", "#ffffff");
        assert_eq!(text, "#1f2328");

        // Dark text on dark background -> adapt to light
        let text = ensure_contrast("#111111", "#1e1e2e");
        assert_eq!(text, "#f0f6fc");
    }

    #[test]
    fn test_generate_css_includes_custom_colors() {
        let config = Config {
            popup_bg_color: Some("#282828".to_string()),
            popup_text_color: Some("#ebdbb2".to_string()),
            popup_border_color: Some("#504945".to_string()),
            ..Default::default()
        };

        let css = generate_css(&config);
        assert!(css.contains("background-color: #282828;"));
        assert!(css.contains("color: #ebdbb2;"));
        assert!(css.contains("border: 1px solid #504945;"));
    }

    #[test]
    fn test_generate_css_sepia_preset() {
        let config = Config {
            theme: "sepia".to_string(),
            ..Default::default()
        };

        let css = generate_css(&config);
        assert!(css.contains("background-color: #fbf0d9;"));
        assert!(css.contains("color: #433422;"));
    }
}
