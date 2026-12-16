# wd

A lightweight word-lookup daemon and CLI tool for Linux.

## Project History

This project started purely for personal convenience. As someone who reads a lot of digital books and PDFs on my laptop, I wanted a tool that would automatically display definitions for highlighted words *without* needing to press manual keyboard shortcuts or interrupt my reading flow.

As a beginner to Rust, I built this tool side-by-side with AI assistants. Because this is a learning journey and a hobby project, simplicity is a core value here. I hope others find it useful, and I will try to address every issue or feature request that comes along!

## Features

- **CLI mode** — Type `wd <word>` and get a clean, formatted definition instantly
- **Daemon mode** — Runs silently in the background:
  - Auto-detects text selection in PDF viewers (Papers/Evince/Okular) and shows a popup
  - X11 shortcut (`Ctrl+Alt+W`) for the current selection, plus an optional desktop shortcut for native Wayland apps
- **Offline-first** — Uses a local WordNet database via instant memory mappings (`mmap`) with automatic Wiktionary fallback
- **Lightweight** — Under 4 MB RAM at idle, zero CPU between lookups

## Preview

### PDF Auto-Lookup & Popup
![PDF Popup Demo](assets/pdf_demo.png)

### CLI Mode
![CLI Demo](assets/cli_demo.png)

## Install

### From source

```bash
# Install build dependencies
sudo apt install libgtk-4-dev libdbus-1-dev wordnet-base

# Build
cargo build --release

# Install binary
sudo cp target/release/wd /usr/bin/wd

# Configure desktop autostart (starts automatically upon desktop login)
mkdir -p ~/.config/autostart
cp debian/wd.desktop ~/.config/autostart/

# Or run the daemon immediately in the background
wd --daemon &
```

### From .deb package

```bash
sudo apt install ./wd_*.deb
```

### WordNet data

wd works best with WordNet installed locally:

```bash
sudo apt install wordnet-base
```

The Debian package depends on `wordnet-base`. A source build without a usable WordNet index falls back to Wiktionary.

## Usage

### CLI

```bash
# Look up a word
wd think

# Output:
# think  (verb)
#
#   1. Judge or regard; look upon; judge.
#
#      "She thinks he is a saint"
#
#   2. Expect, believe, or suppose.
#
#      "I thought to find her in a bad state"
#
#   3. Use or exercise the mind or one's power of reason.
#
#      "Think before you speak"
#
# [WordNet]
```

### Daemon

```bash
# Start the daemon in background
wd --daemon &

# When installed via package or autostart desktop entry,
# the daemon starts automatically every time you log in to your desktop.
```

## Diagnose desktop integration

After an upgrade, log out and back in so the new daemon owns the session. Open a text PDF and run:

```bash
wd doctor --watch 20
```

Highlight one word in the PDF during the 20 seconds. Run the command again for a separate shortcut test in another app. The two snapshots report listener state, viewer visibility, selection delivery, lookups and popup mapping. They omit selected text, file names and window titles. Review the report before sharing. Use `wd doctor` for a single snapshot and `wd --word doctor` to look up the word itself.

See the [desktop data flow, experiments and Ubuntu 26.04 test guide](docs/desktop-diagnostics.md).

## Native Wayland shortcut

If a browser doesn't deliver Ctrl+Alt+W to X11, assign a desktop custom shortcut such as Ctrl+Alt+D to `/usr/bin/wd --lookup-selection` in GNOME Settings → Keyboard → Custom Shortcuts. This opens a small GTK window in the running daemon. Confirm the suggested text with Enter or paste/type a word. Escape cancels. The window only attempts to read the primary selection after gaining focus. Nothing is looked up until you confirm. To use Ctrl+Alt+W for this instead, set `lookup_hotkey = ""` and restart the daemon before assigning it in Settings.

## Hotkeys

| Hotkey | Action |
|--------|--------|
| `Ctrl+Alt+W` | Look up the current text selection |
| `Escape` | Dismiss the popup |

## Configuration

Edit `~/.config/wd/config.toml` (created with helpful defaults on first run):

```toml
# General settings
lookup_hotkey = "Ctrl+Alt+W"
pdf_auto_trigger = true
popup_timeout_ms = 0
popup_font_size = 13
max_definitions = 3

# Theme presets: "dark" (default), "light", "sepia", "nord"
theme = "dark"

# Optional: Override individual colors with HEX or CSS color names
# popup_bg_color = "#1e1e2e"       # Window background
# popup_text_color = "#bac2de"     # Definition description text
# popup_header_color = "#cdd6f4"   # Word header title
# popup_accent_color = "#89b4fa"   # Numbering (1., 2., 3.)
# popup_border_color = "#45475a"   # Outline border
# popup_example_color = "#6c7086"  # Example sentences & grammar label
```

> **Contrast Guarantee:** If you choose a light or sepia background, `wd` automatically verifies and enforces high-contrast readability for the text even if you leave the default text color.

## Lookup Resolution

1. Normalise input (lowercase, strip punctuation, trim)
2. Check local WordNet index (including morphological variants)
3. If not found, silently query Wiktionary REST API
4. Source label (`[WordNet]` or `[Wiktionary]`) shown in output

## Desktop behavior

- PDF automation and the built-in shortcut use X11. On Wayland, the daemon requests XWayland through per-user launchers for standard Papers, Evince and Okular installations when PDF auto-trigger is enabled. Reopen the viewer from the desktop after first launch. Existing processes or alternative launchers may use a different backend.
- X11 popup placement uses the cursor monitor when RandR is available. Native Wayland windows are placed by the compositor.
- GNOME can deliver a desktop-managed shortcut even when an X11 grab misses a browser keypress. Selection availability still depends on the source application and compositor.

## Contributing

Contributions are incredibly welcome! If you enjoy system-level Rust programming, feel free to dive in and open a PR. Since this is a learning project, please write precise reasons in your PR or code comments explaining your changes.

**Open Issues you can help solve:**
- **Native Wayland Selection Watcher:** Implement a Wayland-native text selection monitor (e.g., using the `wlr-data-control` protocol) to replace the current `XFixes` dependency. 
- **Wayland Global Hotkeys:** Support Wayland global shortcuts (e.g., via the `xdg-desktop-portal` `GlobalShortcuts` interface) instead of X11-specific global keyboard grabs.
- **GTK4 Notification Placement:** Find a clean, native approach to placing GTK4 popup windows precisely at the cursor coordinates within a strict Wayland environment (perhaps via the GTK Layer Shell).
- **PDF Annotation Support:** Introduce PDF annotations via a robust backend like `libpoppler` to embed dictionary metadata directly into the underlying `.pdf` files, systematically bypassing the unsupported D-Bus viewer APIs we previously relied on.

## License

MIT
