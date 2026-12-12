<div align="center">

<p align="center">
  <img src="https://capsule-render.vercel.app/api?type=transparent&height=120&color=gradient&text=KHOAI%20FISH&fontSize=60&fontAlignY=55" alt="KHOAI FISH" />
</p>

<p><strong>An ultra-lightweight desktop aquarium overlay and folder ecosystem for Linux and Windows.</strong></p>

<p>
  <a href="https://github.com/khoai-tay-lab/khoai-fish/releases"><img alt="Latest Release" src="https://img.shields.io/github/v/release/khoai-tay-lab/khoai-fish?label=version&style=flat-square&color=blue"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue?style=flat-square"></a>
  <img alt="Language: Rust" src="https://img.shields.io/badge/language-Rust-blue?style=flat-square">
  <img alt="Platform: Linux X11 | Windows" src="https://img.shields.io/badge/platform-Linux%20X11%20%7C%20Windows-blue?style=flat-square">
</p>

<p>
  <a href="#features">Features</a> &middot;
  <a href="#installation">Installation</a> &middot;
  <a href="#configuration--ui">Configuration &amp; UI</a> &middot;
  <a href="#cli--build-from-source">CLI &amp; Build from Source</a> &middot;
  <a href="#architecture--behavior">Architecture &amp; Behavior</a>
</p>

</div>

> **Platform status:** The aquarium daemon supports Linux X11 and Windows. The `--update` CLI option is not implemented; reinstall the latest release file to update. The UI's update button opens the release page.

## Features

| Area | What it does |
| --- | --- |
| Desktop aquarium | Animates fish on exposed wallpaper and in supported folder windows without intercepting mouse input. |
| Folder ecosystem | Tracks files and folders through depth four; fish dive, ascend, sleep in closed containers, and react to file opens. |
| Species | Ships 12 species with five archetypes, local-hour schedules, Unicode sprites, directional heads, and per-part RGBA colors. |
| Configuration | Shares one JSON file between the GUI and daemon modes of `khoai-fish`. Both platforms hot-reload saved changes. |
| Configuration app | Provides a live preview, window-class modes, priority folders, effects, autostart, and instant English/Vietnamese switching. |

Defaults: 75 fish at 30 FPS. Supported ranges: 1–1,000 fish and 1–120 FPS.

## Installation

### Prebuilt release files

Download the x86-64 files from [GitHub Releases](https://github.com/khoai-tay-lab/khoai-fish/releases). A release must be published before the `latest/download` links work.

| Platform | Unified executable |
| --- | --- |
| Linux X11 | [`khoai-fish-linux-x86_64`](https://github.com/khoai-tay-lab/khoai-fish/releases/latest/download/khoai-fish-linux-x86_64) |
| Windows | [`khoai-fish-windows-x86_64.exe`](https://github.com/khoai-tay-lab/khoai-fish/releases/latest/download/khoai-fish-windows-x86_64.exe) |

### Linux X11

Install the executable into `~/.local/bin` with one command:

```sh
mkdir -p "$HOME/.local/bin" && curl -fsSL https://github.com/khoai-tay-lab/khoai-fish/releases/latest/download/khoai-fish-linux-x86_64 -o "$HOME/.local/bin/khoai-fish" && chmod +x "$HOME/.local/bin/khoai-fish"
```

Run `~/.local/bin/khoai-fish` to open the configurator. **Start with session** is enabled by default for new configurations. Confirm **Save & Apply (Reset)** to write `~/.config/autostart/khoai-fish.desktop` and start the aquarium in daemon mode. For a foreground daemon run, use `~/.local/bin/khoai-fish --daemon`. Add `~/.local/bin` to `PATH` if desired.

A **full X11/Xorg session** is required, with X11 SHAPE, XInput2, an EWMH window manager, an existing Desktop directory, and a compositor for ARGB transparency. Wayland and XWayland sessions are rejected: X11 cannot enumerate native Wayland windows to clip the overlay safely. Changing `DISPLAY` or running only this app through XWayland does not solve that limit.

The Desktop path comes from `xdg-user-dir DESKTOP` when available, with `~/Desktop` as the fallback. The configured path must exist.

Run the install command again to replace the executable with the latest release. `khoai-fish --update` is not available.

### Windows

Download `khoai-fish-windows-x86_64.exe` and rename it to `khoai-fish.exe`. Double-click it to open the configuration window; its **EN / VI** switch changes language immediately. Confirm **Save & Apply (Reset)** to write the Windows configuration file. **Start with session** creates or removes `khoai-fish.bat` in the Windows Startup folder, which launches the same executable with `--daemon`.

Windows daemon mode creates a topmost transparent overlay across the virtual screen. It tracks visible Explorer windows and desktop icons when accessible, and watches the Desktop and configuration file for changes. To update the app, replace the downloaded file. The UI update button opens the release page; `--update` does not perform an update.

## Configuration & UI

### Visual configuration

The single `khoai-fish` executable opens the GUI by default and runs the aquarium only with `--daemon`. Daemon mode does not initialize the GUI.

| Tab | Controls |
| --- | --- |
| Aquarium & Species | Swimming preview; name, count, size, speed, archetype, active hours, head/body/tail glyphs, and RGBA colors. |
| Apps & Folders | Visible application windows with process and title labels, custom window classes, `FullWindow` or `TitlebarOnly` mode, priority folders, and recent-visit weighting. |
| Effects | FPS, idle delay, feeding, bubbles, resize ejection, cursor radius, and dive probability. |
| System & Update | Desktop path, session autostart, live Running/Paused/Stopped status, Save Config, Pause/Resume, Start/Stop Aquarium, and a link to the latest release. |

**VI / EN** switches the app language immediately. **Save Config** atomically writes JSON and hot-reloads the daemon without clearing fish state. **Pause/Resume** hides and freezes the aquarium or resumes it through the persisted `paused` setting. **Stop/Start Aquarium** saves configuration, then stops the daemon while preserving state or starts it again. **Save & Apply (Reset)** opens a bilingual confirmation dialog; confirming clears the persisted fish state and spawns a fresh population, while canceling leaves both files unchanged. Direct JSON edits hot-reload on both platforms through `notify`; species changes rebuild the population, while other settings apply without moving fish. Changing the Desktop path requires restarting the daemon. The UI always saves to the default location, even when the daemon uses a custom `--config` path.

### Direct JSON editing

The file is created with 12 default species and settings on first launch:

| Platform | Path |
| --- | --- |
| Linux | `~/.config/khoai-fish/config.json` |
| Windows | `%APPDATA%\khoai-fish\config.json` |

Edit and save this file directly to hot-reload a running aquarium. A corrupt or incompatible file is backed up before defaults are loaded. Top-level fields include `config_version`, `language` (`vi` or `en`), `fps`, `idle_sleep_secs`, `paused` (default `false`), `enable_feeding`, `enable_bubbles`, `enable_resize_ejection`, `species`, `allowed_app_classes`, `priority_folders`, `prioritize_frequent_targets` (default `true`), `priority_keywords`, `ignored_keywords`, `autostart`, `desktop_path`, `cursor_flee_radius`, and `base_dive_probability`.

`config_version` is currently `1`. Older files are migrated with missing fields filled from defaults; existing species, colors, glyphs, app classes, and priority folders are retained. If a file cannot be parsed or migrated, the app copies it to `config.json.bak` (or a numbered backup if one already exists), writes a default config, and shows a bilingual notice in the GUI.

Each species sets `name`, `count`, `archetype`, `scale`, `speed`, an `active_hours` pair, head/body/tail glyph strings, and RGBA head/body/tail/accent colors. Hours use local time: start inclusive, end exclusive, equal hours active all day, and overnight ranges supported. Scale is 0.5–2.0; speed is multiplied by 25 for screen pixels per second. The combined sprite is limited to 12 characters. Optional `extra_rows` and `flare_sprite` preserve legacy sprite detail. At least one species must use an archetype other than `PatrolPredator`. `allowed_app_classes` selects `FullWindow` or `TitlebarOnly` by class; `priority_folders` adds destinations beside detected bookmarks and starred folders.

Focused app windows and opened or modified folders update `last_visited_unix_secs` in `state.json`. Folder symlinks and directory shortcuts share a canonical folder identity with file-manager windows when their path can be resolved from the window title. The most recently visited target has weight 1.0; untouched targets have weight 0.1. Weight decays as `0.1 + 0.9 / (1 + elapsed_seconds / 1800)`. The map keeps the 64 most recent targets. Disabling `prioritize_frequent_targets` uses uniform weights. Legacy usage scores and keyword fields remain readable for older state and configuration files but do not affect migration weights.

### Behavior archetypes

| Archetype | Motion profile |
| --- | --- |
| `Schooling` | Strong cohesion and alignment, quick turns, strong cursor response. |
| `GracefulCruiser` | Gentle turns and light flocking; favors preferred folders. |
| `Territorial` | Holds a personal zone, avoids flocking, briefly flares near intruders. |
| `BottomDweller` | Stays near the bottom with modest flocking. |
| `PatrolPredator` | Weak flocking, occasional forward dashes; nearby prey move away. |

Glyphs stay upright while their positions tilt and undulate. The renderer selects left/right and pitched head glyphs from the fish's heading and mirrors directional tail glyphs, including Braille patterns. The UI preview uses the same heading and wave calculations.

## CLI & Build from Source

### Launch modes and daemon options

```text
khoai-fish
khoai-fish --daemon [--config PATH] [--species PATH] [--debug-windows]
```

| Option | Behavior |
| --- | --- |
| No arguments | Open the bilingual configuration GUI. |
| `--daemon` | Run the aquarium without opening the GUI. |
| `--config PATH` | Load and watch an alternate shared config file on Linux. |
| `--species PATH` | Load a legacy species JSON asset for this session; it does not overwrite the shared config. |
| `--debug-windows` | Log changing X11 window diagnostics to stderr. |
| `--help` | Show usage. |
| `--update` | Not implemented. Reinstall the latest release files instead. |

Example:

```sh
khoai-fish --daemon --debug-windows 2> /tmp/khoai-fish-windows.log
```

The diagnostic log includes window and frame IDs, stacking order, escaped `WM_CLASS` and titles, bounds, classification, visibility, hidden state, and workspace. It prints an initial snapshot and subsequent changes. `Desktop`, `AllowedFileManager`, and `Occluder` identify roles; `included=false` explains omissions. The overlay's own window ID is excluded. Titles are logged only with this flag. Stop a foreground aquarium with Ctrl-C or `SIGTERM`.

### Build on Linux

Install Rust and the X11/GTK development packages. On Debian or Ubuntu:

```sh
sudo apt-get update
sudo apt-get install -y libx11-dev libxrender-dev libxfixes-dev libgtk-3-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev
cargo test
cargo build --release
```

The output is `target/release/khoai-fish`. Regular unit tests do not open an overlay. Build the Windows executable natively with the MSVC Rust toolchain and Visual Studio C++ Build Tools, as the release workflow does on `windows-latest`:

```powershell
cargo test
cargo build --release
```

The output is `target\release\khoai-fish.exe`.

The ignored pixel-clearing tests require a composited X11 session:

```sh
cargo test platform::linux::tests -- --ignored --test-threads=1
```

## Architecture & Behavior

### Components and rendering

| Component | Responsibility |
| --- | --- |
| `src/core` | Species, circadian rules, flocking, food, folder ownership, shared configuration. |
| `src/platform` | Renderer, window tracker, and watcher traits with Linux X11 and Win32 implementations. |
| `src/ui.rs` | `eframe`/`egui` GUI with `rfd` folder selection. |
| `src/main.rs` | GUI/daemon dispatch, platform event loops, file watching, config reload, simulation steps, and state saves. |

Linux uses one 32-bit ARGB override-redirect window. XRender confirms alpha support and batches cached glyph masks by color. Each frame clears and copies only dirty sprite rectangles. Per-character geometric clip regions use a dedicated drawing GC; another GC clears and copies with `GXcopy` and all planes enabled. A final zero-alpha pass clears pixels outside exposed aquarium regions. The input shape is always empty; ARGB windows never use a bounding shape. Servers without an ARGB visual use a one-bit XShape fallback.

The tracker samples EWMH stacking and geometry, including frame extents, and resolves listed clients through their parent chain even if the frame has its own `WM_CLASS`. Root-tree children supply stacking when EWMH lists are empty and add unlisted panels or popups. Client and frame coordinates are translated to the root. Hidden, minimized, and other-workspace windows are excluded; an unset window type counts as `NORMAL`. Occlusion clips partially covered glyphs and food.

Folder pools use normal windows from Thunar, Nautilus (`org.gnome.Nautilus` included), Dolphin, Nemo, PCManFM, or Caja; class matching is case-insensitive. Eligible titles resolve to unambiguous directories under the configured Desktop; an ambiguous basename is ignored, while a `Desktop` title resolves to the root. Other applications occlude the Desktop unless explicitly allowed by class. Folder panes start 36 pixels below the client top edge, a fixed estimate rather than widget-level inspection. The overlay stays above clients but is transparent over occluding regions and uses the X11 root rectangle as its screen boundary.

### Folder ecosystem and state

- The Desktop is depth zero. Files and directories are tracked through depth four below it and inside visible Home entries. Symlink directories are not traversed. Inventory is capped at 10,000 nodes; changes are coalesced for one second.
- Top-level portals use `metadata::desktop-icon-position`, `metadata::nautilus-icon-position`, or `metadata::nemo-icon-position` if GIO provides coordinates. A background thread batches `gio info -a "metadata::*"` every two seconds. Otherwise portals use an 84-by-84 hitbox and a grid at `(48, 48 + index * 100)`. Open panes use a separate synthetic grid that tracks pane bounds and child lists.
- Fish choose among staying, diving, and ascending every 300 seconds, with staggered first decisions. Entering active hours gives folder residents a 90% chance to emerge onto the Desktop over the next two seconds; remaining residents receive periodic emergence checks. Active Desktop fish choose to remain there 90% of the time at each habitat decision. Outside active hours, Desktop fish favor shelter. Crowded Home folders favor children. A 15-second off-screen script uses the same choices.
- A fish seeking a child steers toward a visible portal. Contact retries use `base_dive_probability * 0.5^depth` per second, doubled outside active hours and capped at one. Open folders have top and left exit portals to their immediate parent. Transitions have a two-second cooldown.
- Fish in closed files or folders become dormant. Opening a folder wakes residents inside its pane; closing or minimizing makes them dormant unless another visible window shows the same folder. Closed-folder residents ascend one level at a time and reappear at a parent portal.
- A file-open notification evacuates residents of that file exactly one level with a burst velocity. Focusing a window or the Desktop does not evacuate folder or application residents. If the parent is closed, residents stay dormant. Fish never modify the files they inhabit.
- Overlapping open tanks transfer fish to the closest containing window center. Dragging moves residents, and ownership persists when tanks split. Flocking and food seeking span connected window chains; the Desktop does not connect otherwise separate windows.
- Population IDs, container membership, and positions are saved at `~/.local/state/khoai-fish/state.json` on Linux. Positions are not written each frame. The daemon saves changed membership during a session and flushes positions on graceful shutdown. Saved positions are restored when they still fit the current desktop or window bounds.

`notify` watches directories through depth three and detects children through depth four; registrations follow new and renamed directories. A separate nonblocking inotify subscription detects `IN_OPEN` because `notify` 6 does not subscribe to it. Indexers and other processes can trigger evacuation; the event does not prove a human opened the file.

### Feeding and interaction

Each left-click on exposed aquarium background drops food. The first or a slow click drops one pellet; clicks within 350 ms increase the burst by one per click, up to five. Desktop-icon and non-aquarium app clicks reset the burst. Clicks pass through the overlay. Hit tests exclude known file-manager item hitboxes, but their synthetic grid may differ from actual GTK icon positions. Rapid pointer movement can shift a food drop by one frame because clicks use the latest pointer sample.

Fish avoid the cursor, flock, chase food, and bounce at boundaries. Pellets burst in random directions and speeds, slow to a stop, remain in the clicked Desktop or folder pool, and move with its window. They disappear when eaten, when their window closes, or after 120 seconds. Fish ignore unreachable food and spread toward less crowded pellets. The food limit is 100 pellets; new food evicts the oldest first.

### Resource targets and tests

The release profile uses size-oriented optimization, LTO, one codegen unit, and stripping. Dormant fish skip movement and drawing; the loop sleeps between updates. Less than 20 MB process RAM and 1.5% CPU are **targets**, not guarantees. X server resources, compositor cost, desktop size, folder count, and hardware affect results.

A historical eight-second Linux X11 smoke run with 75 fish and an empty test Desktop ended cleanly on `SIGTERM`: 3,032 KB peak process RSS and 0.03 seconds total CPU time, about 0.4% of one core. It predates the ARGB renderer change and excludes X server and compositor usage. Measure the current release build for representative figures.

Regular tests cover depth decay, overnight schedules, persistent IDs, containment, overlapping-window ownership, feeding, evacuation, portal entry rolls, folder wake/sleep cycles, bounded scanning, rename watcher refresh, and Linux `IN_OPEN` delivery. Live appearance and pixel-clearing tests require X11.
