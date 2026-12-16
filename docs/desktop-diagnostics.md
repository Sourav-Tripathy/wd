# Desktop diagnostics and experiment log

This is the working record for the first diagnostic build after 0.2.1. Keep the observations separate from the hypotheses. The same Ubuntu version can run different display sessions and individual apps can use different backends.

## Starting evidence

- Ubuntu 22.04 at home worked in the developer's test. Its login session and viewer backend were not measured.
- On Ubuntu 24.04.5 with GNOME 46 on Wayland, Evince and Codex appeared in the X11 window list. Highlighting text in Evince produced 11 popup attempts across three displays. All 11 logged a failed X11 window search even though definitions appeared. GNOME could place the native GTK window itself. A failed move does not prove the lookup failed.
- The Ctrl+Alt+W grab was free before wd started and occupied after startup for all four Num Lock and Caps Lock combinations. A shortcut press in Codex reached the daemon. Chrome and Edge were absent from the X11 window list and their shortcut attempts produced no matching log. Native Wayland focus is a likely explanation. The earlier Evince hotkey attempt is inconclusive because the initial logging filter omitted presses.
- On Ubuntu 26.04 the reported failure is still unclassified. The [Ubuntu release notes](https://documentation.ubuntu.com/release-notes/26.04/summary-for-lts-users/) confirm Papers replaced Evince and XWayland remains available. We inspected the [Ubuntu Papers 50.2 package](https://packages.ubuntu.com/resolute-updates/amd64/papers) and [Papers selection code](https://github.com/GNOME/papers/blob/50.2/libview/pps-view.c#L7346). The launcher uses `Exec=papers %U`. The viewer writes selected text to GTK's primary clipboard at the end of a drag. That alone does not establish that the X11 daemon receives the event.
- Before changes, an isolated Xvfb session with a private D-Bus and temporary home confirmed that 0.2.1 could patch the real launcher text and accept a GTK4 selection advertising the class `papers`. A generic GTK4 client was ignored. This was a simulated viewer on Ubuntu 24.04, not GNOME 50 or real Papers.

## What happens to a selected word

`PRIMARY` is the X11 selection most readers update when text is highlighted. `CLIPBOARD` is the independent selection normally updated by Copy. The primary monitor has no special relationship to either.

| Step | Xorg or an XWayland reader | Native Wayland app |
| --- | --- | --- |
| Reader publishes text | GTK or Qt owns X11 PRIMARY. | The toolkit offers text to the compositor. Whether XWayland can see a selection, its source and the text are three separate questions. |
| Automatic detection | XFixes notifies wd. wd checks the selection owner or active X11 window by class and process, then requests UTF8_STRING. | A proxy may have no matching class or process. The X11 watcher cannot reliably identify native windows. wd does not monitor all native Wayland selections. |
| Automatic filter | Accept trimmed, nonempty UTF-8 containing one to three whitespace-separated words. | Same filter only if a matching X11 event and usable text reach wd. |
| Built-in shortcut | XGrabKey delivers the configured chord. wd requests PRIMARY directly, without the viewer filter. | A successful X11 grab cannot guarantee delivery while a native app has focus. |
| Desktop shortcut | A desktop binding runs `wd --lookup-selection`. This asks the running GTK application to present a confirmation window. | Same action. After focus, GTK requests its primary selection. The user can replace, type or paste the text and confirm with Enter. Escape cancels. |
| Definition | Normalize the query, check local WordNet, then try Wiktionary for a miss. | Same lookup code. A confirmed word can be sent to Wiktionary on a local miss. |
| Popup | If the daemon itself uses X11, obtain the popup's own XID, measure the window, find the RandR monitor containing the cursor and request a move. Use the combined root as a fallback. | If the daemon uses native Wayland, present normally and leave placement to the compositor. This also applies when the reader uses XWayland. |

The viewer and the daemon can use different backends in the same login. Desktop launchers affect future launches. They do not migrate open windows. On Wayland with PDF automation enabled, wd looks for standard desktop entries for Papers, Evince and Okular. It requests X11 in the user copy under the XDG applications directory. A custom command, existing process, Flatpak or other packaging can bypass this path. A launcher request is evidence about configuration only.

### Reading the Rust code

1. `src/main.rs` routes the CLI before loading a writable default configuration. `wd doctor` is reserved. Use `wd --word doctor` for the dictionary entry.
2. `src/daemon.rs` registers the GTK application first so a second invocation cannot interfere with an existing daemon. It loads WordNet, starts two independent threads, and routes accepted selections and shortcut requests to lookup workers.
3. `src/selection.rs` subscribes to XFixes. A previous debug statement sliced long strings at byte 50, which could split a multibyte character and panic. The new path counts rejected text without logging its contents.
4. `src/hotkey.rs` checks the server response for each grab. Previously a flush could print success even when the server rejected a request. Only keyboard modifiers participate in matching. An empty shortcut disables the X11 grab.
5. `src/health.rs` holds the counters in memory. A failure on either listener retries with delays of 1, 2, 4, 8, 16 and then 30 seconds. Running successfully for 30 seconds resets the backoff. A conflict releases partial grabs when the connection drops. A disabled listener or a malformed shortcut does not spin. The process cannot recreate its own GTK display after that display dies. Restart the application in that case.
6. `src/doctor.rs` inspects the current shell's environment, disk configuration, a local WordNet sample, viewer processes, X11 classes and XFixes. It queries the live daemon on the session bus at `com.wd.daemon`, object `/com/wd/Diagnostics`, interface `com.wd.Diagnostics1`, method `Snapshot`. It does not start another daemon, grab keys, ask for selected text or submit a word to Wiktionary.
7. `src/prompt.rs` implements the optional desktop shortcut. It does not install a binding or change GNOME settings. Prefill is limited to short, single-line selections. The confirmation prevents automatic transmission of a stale selection.
8. `src/popup.rs` records window requests and GTK map signals separately. A map signal does not establish that a window was visible to a person. A checked X11 move request also does not prove the window manager honored the coordinates.

## Send a useful Ubuntu 26.04 report

Use a normal terminal in your graphical desktop as the same user who reads PDFs. Do not run the daemon or doctor with sudo.

1. If testing a fresh installation, save any custom configuration you want to keep. Remove the old package with `sudo apt purge wd` if it is installed, then install the [GitHub candidate](https://github.com/Sourav-Tripathy/wd/releases/tag/v0.3.0-rc.1) with `sudo apt install ./wd_0.3.0.rc.1-1_amd64.deb`. Purging the package does not clear per-user configuration, launchers or an already-running process. Do not delete personal launchers as a troubleshooting step.
2. Log out and back in. Open a selectable text PDF in Papers from the file manager. Keep it open. Run `wd --version` and `wd doctor`. Check the CLI and daemon versions match. If the daemon is absent, run `wd --daemon` in a separate terminal and note that manual launch was needed.
3. Run `wd doctor --watch 20 | tee wd-papers.txt`. During the interval, highlight one common word such as **dictionary** in Papers, release the mouse and wait. Do not press the hotkey in this interval. Note if a definition appeared and on which display.
4. Run `wd doctor --watch 20 | tee wd-browser.txt`. Highlight a common word on a normal browser page and press Ctrl+Alt+W once. Tell us the browser name. If it fails, try `wd --lookup-selection` separately and note whether a window opens, whether it prefills, and whether typing **dictionary** and confirming works.
5. If only Papers fails, close its windows after saving work. Run `GDK_BACKEND=x11 papers` in a terminal, open the same PDF, and repeat step 3 with a different report filename. This changes only that launch. If the command fails, include the error after removing private paths.
6. Review and share the reports and the observations. Reports include the OS, desktop, shortcut configuration, viewer identifiers, listener status and cumulative counts. They omit selected text, document paths, window titles, usernames, raw environment dumps and pointer coordinates. Avoid sharing unfiltered debug journals.

### Optional browser shortcut on GNOME

After recording the built-in shortcut test, add a custom shortcut in GNOME Settings under Keyboard. Choose a free combination such as Ctrl+Alt+D and set the command to `/usr/bin/wd --lookup-selection`. Keep the browser focused while highlighting one word and invoking the shortcut. If the prompt opens, first note whether it contains the right word. Paste or type the word if needed and press Enter. Use Escape to cancel. This test separates desktop shortcut delivery from permission to read the selection. Running the command manually in a terminal changes focus and can change PRIMARY.

To assign Ctrl+Alt+W to GNOME later, set `lookup_hotkey = ""` in `~/.config/wd/config.toml` and restart the daemon before reusing the chord. The candidate makes no changes to GNOME keyboard settings.

### How to locate the failure

Compare changes between the two snapshots **within the same daemon run**. Counters reset at startup. Ordinary selections in other applications can also increment PRIMARY changes.

| Observation | What to investigate next |
| --- | --- |
| No bus, no daemon, old daemon, or no reply | Check login autostart, the session user and which binary was started. A newer CLI on disk does not replace an old process. |
| X11 or XFixes unavailable, watcher retrying | Check the display connection and XWayland. A live GTK process alone cannot confirm worker health. |
| Papers process seen but no X11 class | Check the launch method. Native Wayland is a possibility, as are hidden or unclassified windows. Compare with the explicit X11 launch. |
| No PRIMARY change when selecting | Check whether the PDF has selectable text, whether the viewer publishes PRIMARY and whether X11 receives it. |
| PRIMARY increases while PDF matches stay flat | Check the viewer identity and active X11 window. The dictionary has not been queried yet. |
| PDF matches increase but accepted stays flat | Check empty or invalid conversion, long selections, and missing conversion replies. |
| Shortcut reports Conflict | Another X11 client held at least one variant. Close the conflicting app or choose another binding. wd retries. |
| Ready but shortcut presses stay flat | Check the focused application's backend and desktop shortcut conflicts. Compare a known X11 app with a native browser. |
| Presses increase with read failures | Delivery worked. Check selection availability and conversion. |
| Lookups increase without popup requests | Check failure counts and offline WordNet. A network fallback can still be pending. |
| Popup mapped without a visible result | Check compositor placement, workspaces, focus, monitor layout and timeout. Zero X11 moves is expected for a native Wayland popup. |

## How to repeat the headless experiments

On Ubuntu with a current Rust toolchain, install test prerequisites:

```sh
sudo apt install build-essential pkg-config libgtk-4-dev libdbus-1-dev wordnet-base xvfb xauth x11-utils dbus-daemon libxtst6 python3-gi gir1.2-gtk-4.0 weston
cargo build --locked
cargo test --locked
WD_TEST_WAYLAND=1 tests/headless.sh target/debug/wd
```

The shell harness creates an isolated HOME, XDG directories and private session bus. XTest input goes only to the disposable Xvfb server. The test holds a conflicting grab and releases it, publishes text from GTK clients with controlled classes, verifies the counters, checks redaction, and tests disabled listeners. It also starts a native GTK daemon on headless Weston before a separate Xvfb server appears, then removes and restarts that X server. These displays exercise recovery and popup backends independently. They do not recreate Mutter's actual Wayland-to-XWayland selection bridge.

The CI matrix uses Ubuntu 22.04 and 24.04. A real Ubuntu 26.04 GNOME session with Papers is still needed to confirm the user's original failure and any fix. Neither a successful build nor the simulated viewer by itself proves that combination works.

## Reproduction on the unmodified release

On 2026-12-16 we launched the installed 0.2.1 binary in a temporary home with the Ubuntu 26.04 Papers launcher, a private session bus and a headless native Wayland display. The configured X11 server did not exist at startup.

1. Both workers reported connection refused. GTK entered its event loop and the launcher was patched correctly.
2. We started Xvfb on the expected display and published the test word twice from a simulated Papers GTK4 process. The daemon process remained alive. No lookup occurred.
3. We restarted only the isolated daemon with the X server already available. Both workers connected, and the next identical selection reached lookup. The familiar X11 window-search warning appeared for the native Wayland popup.

This proves a startup order failure in 0.2.1 with a valid display address that becomes reachable later. It does not show that GNOME 50 or the affected Ubuntu 26.04 system hit this exact path. Retrying cannot invent a missing DISPLAY value or fix an incorrect authorization environment inherited at login.

## Packaging and upgrade notes

The candidate version is `0.3.0-rc.1`. Its Debian version uses `0.3.0~rc.1-1`, which sorts after 0.2.1 and before a final 0.3.0. The package depends on `wordnet-base`. The previous installation script checked for a `dict` subdirectory and downloaded XML even on this Ubuntu installation with the correct `index.*` and `data.*` pairs already directly under `/usr/share/wordnet`. The Rust parser does not read that XML. The new script leaves dictionary installation to apt. It does not remove any previously downloaded files or custom user data.

Desktop login still launches the daemon. A second launch exits if the session already has a primary instance. The diagnostic client distinguishes a missing bus, a missing daemon and a running daemon that cannot answer the new method. The report also checks whether an already-running portal advertises GlobalShortcuts. The optional desktop binding uses GNOME's custom command facility and requires no portal implementation.

## Candidate results, 2026-12-16

Local testing used Ubuntu 24.04.5 amd64 and Rust 1.93.1. The build tools and the disposable desktop servers were staged outside the repository. The installed desktop continued running 0.2.1. We used locked dependencies and built both debug and optimized binaries offline.

- `cargo fmt --check` and `cargo clippy --locked --offline --all-targets --all-features -- -D warnings` passed.
- `cargo test --locked --offline` passed all 24 tests. These include geometry calculations, shortcut handling and launcher changes.
- The seven checks below passed in all three runs, using the debug binary, the optimized binary and the executable extracted from the .deb.

| Experiment | Observed result |
| --- | --- |
| Hold the default X11 grab, start wd, then release it | Doctor reported Conflict. The grab became Ready without restarting wd. Starting a second daemon left the first one running. |
| Publish from a generic X11 client and then send Ctrl+Alt+W | Automatic lookups stayed at zero. One press produced one mapped popup and one X11 move request. |
| Publish a four-word selection with multibyte text, then individual words as Papers, Evince and Okular | The first selection was rejected. The three simulated readers all triggered lookups and mapped popups. |
| Run a timed report and submit the desktop prompt | The report contained two snapshots, four popup requests and four maps. It omitted the test word, private marker, window title and home path. Opening the prompt caused no lookup. Typing a word and pressing Enter produced the fifth popup. |
| Set PDF automation off and the shortcut to an empty string | Both listeners reported Disabled. |
| Start the native Wayland daemon before X11 is reachable | Both listeners recorded a failure and later became Ready. The test launcher requested X11. A simulated Papers selection produced a Wayland popup with zero X11 move attempts. |
| Stop X11 while the native Wayland daemon is running, then start it again | The watcher transitioned through Retrying. Both listeners returned to Ready, and a simulated Evince selection produced the second popup. |

### What the current three-display machine reported

We ran the candidate's read-only doctor against the existing desktop with the old daemon still running. Selected lines from that report follow.

```text
wd doctor 0.3.0-rc.1 | ubuntu 24.04
  wd 0.2.1-1
Desktop: ubuntu:GNOME | Session: wayland | DISPLAY set: true | WAYLAND_DISPLAY set: true
Offline WordNet sample lookup: passed
Default PDF handler: org.gnome.Evince.desktop
  org.gnome.Evince.desktop (user launcher): X11 requested
Viewer processes observed: none seen
X11 root: 5760x1200 (combined geometry)
X11 monitor layout: 1920x1200+0+0, 1920x1080+1920+0, 1920x1080+3840+0
XFixes: 5.0
Viewer classes visible on X11: evince
GlobalShortcuts portal: not advertised
Daemon: running without a reply. Check for an older daemon and restart it.
```

The first line identifies the CLI being executed. The indented wd line comes from the package database. The old daemon owned the bus name but did not expose the new method. The process scan saw no viewer even though X11 showed Evince. Process visibility can be restricted, so consider both observations. This desktop exposed three monitor rectangles and no GlobalShortcuts interface in the running portal's reply.

### Package checks and remaining coverage

The local candidate was assembled with `dpkg-deb` from the optimized build. Its amd64 executable requires glibc 2.39 or newer. Use this artifact for testing on Ubuntu 24.04 or 26.04 amd64. Build separately on Ubuntu 22.04 for that system. The release workflow builds on 22.04 with cargo-deb. GitHub Actions runs separately on pushes to main. The release workflow checks that a pushed version tag matches Cargo.toml, tests the optimized binary on private displays and uploads the binary, Debian package and SHA256SUMS. A tag such as `v0.3.0-rc.1` publishes a GitHub prerelease.

On this 24.04 host, APT's simulated install proposed upgrading wd alone. Debian version comparisons placed the candidate between 0.2.1-1 and 0.3.0-1. The package checksums passed and the extracted executable matched the optimized binary byte for byte. It loaded with the system libraries and printed the expected version without the build library path. To verify a downloaded copy, keep the checksum file beside it and run `sha256sum -c wd_0.3.0~rc.1-1_amd64.deb.sha256`.

No package was installed or purged during these tests. Real GNOME keyboard routing in Chrome and Edge, automatic selection in Ubuntu 26.04 Papers, prompt prefill across native applications, and visible popup placement across physical monitors still need a desktop test. Record the OS, session, package and daemon versions, the two timed reports and what appeared on screen when that test is done.

## Published candidate verification, 2026-12-16

[CI for d2c0fbb](https://github.com/Sourav-Tripathy/wd/actions/runs/49804429739) passed on Ubuntu 22.04 and 24.04, including the headless desktop checks. The annotated tag `v0.3.0-rc.1` triggered the [release workflow](https://github.com/Sourav-Tripathy/wd/actions/runs/49805397759). It tested the optimized build on Ubuntu 22.04 and published a prerelease with a binary, Debian package and checksum file.

We downloaded the published assets. Both SHA-256 hashes matched. The extracted package reports `wd 0.3.0-rc.1`, passed all seven headless scenarios on Ubuntu 24.04 and was accepted in an APT upgrade simulation. The installed version stayed at 0.2.1. A real Ubuntu 26.04 test is still outstanding.

GitHub changed the tilde in the package filename to a dot. The internal Debian version remains `0.3.0~rc.1-1`. For this prerelease only, download SHA256SUMS alongside the .deb and run the following command from that directory. It selects the package entry and adjusts the filename before checking the digest.

```sh
sed -n 's/~rc/.rc/p' SHA256SUMS | sha256sum -c -
```

The workflow now normalizes the filename before generating checksums for future releases.
