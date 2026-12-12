# khoai-fish

A Rust 2021 aquarium overlay for Linux X11. The simulation is independent
of the desktop backend; Windows has an explicit, nonfunctional porting stub.

## Build and run

```sh
cargo check
cargo test
cargo build --release
./target/release/khoai-fish
./target/release/khoai-fish-ui
```

Requires an X11 session with SHAPE, XInput2, an EWMH window manager, and an
existing Desktop directory. The default Desktop location comes from
`xdg-user-dir DESKTOP`, with `~/Desktop` as a fallback. ARGB transparency requires a running X11
compositing manager. Wayland/XWayland sessions are rejected before an overlay is
created: X11 cannot enumerate native Wayland app windows, so an empty X11 window
list cannot safely be treated as exposed wallpaper. Use a full X11/Xorg desktop
session. Supporting Wayland requires a compositor-specific integration; changing
DISPLAY or forcing only this app through XWayland does not solve occlusion.
The daemon and UI share `~/.config/khoai-fish/config.json` on Linux or
`%APPDATA%\khoai-fish\config.json` on Windows. The first launch creates the
file with the default 12 species and settings. The UI has live species previews,
English and Vietnamese labels, app window modes, priority folders, effects,
autostart, and a link to the latest release. Save & Apply writes the file
atomically; a running Linux aquarium reloads it automatically. The daemon keeps
the GUI code out of its process. Run the UI from the same directory as the
daemon binary if you want to enable autostart.

The `--config` option selects another shared config file. `--species` still
accepts a legacy species asset for a session:

```sh
./target/release/khoai-fish --species assets/species.json
```

The default is 75 fish at 30 FPS. Configuration accepts 1-1000 fish and 1-120 FPS.
Species IDs must be unique. Each species has a right-facing Unicode `sprite`,
optional `extra_rows`, per-glyph `roles`, a `behavior` archetype, and a
`visual_scale`. The renderer waves and tilts glyph positions while keeping each
glyph upright. Add species records to expand the aquarium. Speeds are
scaled by 25 to screen pixels per second. Stop with Ctrl-C or SIGTERM.

## Window diagnostics

```sh
./target/release/khoai-fish --debug-windows 2> /tmp/khoai-fish-windows.log
```

The flag logs detected window IDs, frame IDs, stacking order, escaped WM_CLASS
and title, screen bounds, classification, visibility, hidden state, and workspace.
It prints a snapshot at startup and logs entries again only when they change.
`Desktop`, `AllowedFileManager`, and `Occluder` identify each window's role;
`included=false` explains windows omitted from the visible scene. The overlay's
own excluded ID is logged in the snapshot header. Titles are included only when
this flag is enabled. The log is useful when reproducing issues on another WM.

Known EWMH clients are resolved directly through their parent chain even if the
WM frame has its own WM_CLASS. Glyph drawing uses per-character geometric clip
rectangles on a dedicated drawing GC; clearing and copying use a separate GC
with GXcopy and all planes enabled. Occlusion does not depend on the final
defensive zero-alpha pass.

## Behavior

- A fixed population retains its IDs. Container membership is saved across
  restarts without writing fish positions each frame.
- Local system hours determine activity, including overnight schedules. Start
  is inclusive and end exclusive; equal hours mean active all day.
- Files and directories are tracked to depth four below the Desktop and inside
  visible Home entries. Top-level
  portals use GIO icon-position metadata when present and an 84 by 84 hitbox;
  missing positions fall back to a left-column grid. Open folder panes use a
  deterministic grid for their children.
- Fish choose a habitat goal every 300 seconds, with staggered first decisions.
  Desktop fish usually stay during active hours and seek shelter off-hours.
  Folder fish choose among staying, diving, and ascending using depth-scaled
  weights. Crowded Home folders favor diving into visible children; the
  15-second off-screen script uses the same three-way choice. A fish seeking a
  child steers toward a visible portal and
  retries on contact using `base_dive_probability * 0.5^depth` per second,
  doubled outside active hours and capped at one.
- Fish entering closed files or folders become dormant. Opening a folder wakes
  all its residents inside its content pane. Closing or minimizing it makes
  them dormant again, unless another visible window displays that same folder.
- Open folders have top and left exit portals to their immediate parent. Fish
  with an ascent goal steer toward them; residents of closed folders ascend one
  level at a time and reappear at the parent portal. Container transitions have
  a two-second cooldown.
- File-open notifications or a unique active-window file-title match evacuate
  every resident exactly one level to its parent with a burst velocity. If the
  parent is closed, residents stay dormant there until it opens.
- Overlapping open tanks transfer ownership to the closest containing window
  center. Dragging windows moves their residents with them, preserving ownership
  when tanks separate. Flocking and food seeking span connected window chains.
  The Desktop does not connect otherwise separate windows.
- Fish appear only on exposed Desktop wallpaper and inside supported file
  manager panes. Desktop fish are clipped behind every visible application;
  folder fish are clipped to their pane and behind higher windows in the stack.
- Two left-clicks within 400 ms and 16 pixels on exposed aquarium background
  launch five food pellets. Further clicks launch one pellet each until 1.8
  seconds of inactivity. Desktop icon and other-app clicks cancel feeding.
  The overlay input shape stays empty, so all clicks reach the underlying app.
- Fish avoid the cursor, flock, chase and eat falling food, and bounce at screen
  boundaries. Pellets remain in the clicked Desktop or folder window, move with
  that window, and vanish at its floor, on close, or after 20 seconds. Fish
  ignore food they cannot reach in time and spread toward less crowded pellets.
  Food is capped at 256 pellets.

## Desktop integration limits

Folder pools require a normal window with a matching WM_CLASS: Thunar,
Nautilus (including org.gnome.Nautilus), Dolphin, Nemo, PCManFM, or Caja.
Matching is case-insensitive. Only directory paths under the configured Desktop
are eligible; a "Desktop" title resolves to the root Desktop path. Ambiguous
basename titles are ignored. Editors and other applications remain occluders,
even if their title matches a folder. Desktop-type surfaces remain the depth-zero
base tank. Missing window types default to NORMAL. Hidden, minimized, and other-workspace
windows are excluded.

The tracker samples EWMH stacking and geometry each frame, including frame
extents for occlusion. Folder panes begin 36 pixels below the client top edge.
This is a fixed inset, not widget-level inspection of each file manager's UI.
The same rectangle subtraction clips entire glyphs and food,
including partially covered sprites. Root-tree children supply stacking when EWMH lists are empty and add unlisted
panels/popups otherwise. Reparented clients are resolved through their frames;
both client and frame coordinates are translated to the root. Frame extents and
actual frame bounds cover titlebars and borders. A final zero-alpha pass clears
all pixels outside the union of exposed aquarium regions before presentation.

The app batches `gio info -a "metadata::*"` requests for top-level Desktop
items every two seconds on a background thread. It reads
`metadata::desktop-icon-position`, `metadata::nautilus-icon-position`, and
`metadata::nemo-icon-position` when they contain `x,y` coordinates. Some desktop
icon managers do not publish positions through GIO; those items use the fallback
grid at `(48, 48 + index * 100)`. Open folder panes use a separate grid because
X11 does not expose file-view icon positions. Grid placement changes with the
pane bounds or child list. The inventory
reports an error above 10,000 nodes; symlink directories are not traversed.
The Desktop is depth zero, its direct children depth one, and nodes beyond depth
four are excluded. Filesystem inventory changes are coalesced for one second.
File manager item hitboxes use a synthetic grid because X11 does not expose
positions of icons drawn inside GTK file views. Feeding hit tests exclude those
known hitboxes; actual icon positions can differ. Clicks always pass through.

`notify` watches individual directories through depth three, detecting children
through depth four. Watch registrations follow new and renamed directories. A separate nonblocking inotify
subscription handles `IN_OPEN`, which notify 6 does not subscribe to. Any process
opening a file can evacuate its fish, including indexers; Linux does not identify
an open as a human action. Fish never modify the files they inhabit. Raw click
positions use the latest pointer sample, so very fast movement can shift a food
drop by one frame. The overlay window stays above clients, but its input shape
is always empty and pixels over occluding applications remain transparent. It
uses the X11 root rectangle as its screen boundary.

## Structure and resource targets

`src/core` owns species, circadian rules, boids, food, and container ownership.
`src/platform` defines renderer, window tracker, and watcher traits. Linux uses
one 32-bit ARGB override-redirect window and a transparent color buffer. XRender
confirms the visual's alpha channel and batches cached glyph masks by color.
Each frame clears and copies only dirty sprite rectangles.
The input shape remains empty; the ARGB window never uses a bounding shape.
Servers without an ARGB visual use the one-bit XShape rendering fallback. Windows implements the same traits with explicit TODO errors.

The release profile optimizes for size and uses LTO, one codegen unit, and
stripping. Dormant fish skip movement and rendering; the frame loop sleeps
between updates. The <20 MB RAM and <1.5% CPU figures are targets, not portable
guarantees: X server resources, desktop size, directory count, and hardware
matter. Measure the release executable on the intended desktop, including X
server/compositor costs if those are part of the budget.

Tests cover depth decay, overnight schedules, persistent identities, screen
containment, overlapping-window ownership and splitting, feeding, evacuation,
portal entry rolls, folder wake/sleep cycles, one-level file evacuation, bounded
filesystem scanning, rename watcher refresh, and actual Linux `IN_OPEN` delivery. Live visual behavior requires a desktop
session; the regular tests do not open an overlay.

Before the ARGB renderer change, a local eight-second X11 smoke run with 75 fish and an empty test Desktop
completed cleanly on SIGTERM: 3,032 KB peak process RSS and 0.03 seconds total
CPU time (about 0.4% of one core). This short sample excludes X server/compositor
usage and is not a guarantee for other desktops or large filesystem trees.

To run the display-dependent ARGB pixel-clearing regression test:

```sh
cargo test platform::linux::tests -- --ignored --test-threads=1
```
