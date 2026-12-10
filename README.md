# khoai-fish

A Rust 2021 ASCII aquarium overlay for Linux X11. The simulation is independent
of the desktop backend; Windows has an explicit, nonfunctional porting stub.

## Build and run

```sh
cargo check
cargo test
cargo build --release
./target/release/khoai-fish
```

Requires an X11 session with SHAPE, XInput2, an EWMH window manager, and an
existing `~/Desktop` directory. ARGB transparency requires a running X11
compositing manager. Wayland/XWayland sessions are rejected before an overlay is
created: X11 cannot enumerate native Wayland app windows, so an empty X11 window
list cannot safely be treated as exposed wallpaper. Use a full X11/Xorg desktop
session. Supporting Wayland requires a compositor-specific integration; changing
DISPLAY or forcing only this app through XWayland does not solve occlusion.
Defaults are
embedded in the executable; to use edited assets explicitly:

```sh
./target/release/khoai-fish --config assets/config.json --species assets/species.json
```

The default is 75 fish at 30 FPS. Configuration accepts 50-100 fish and 1-120 FPS.
Species IDs must be unique; sprites must be printable ASCII, 1-10 characters.
Add species records to expand the aquarium (including 50 species). Speeds are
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
WM frame has its own WM_CLASS. Glyph drawing uses per-sprite geometric clip
rectangles on a dedicated drawing GC; clearing and copying use a separate GC
with GXcopy and all planes enabled. Occlusion does not depend on the final
defensive zero-alpha pass.

## Behavior

- A fixed population retains its IDs throughout the process. Fish are never
  cloned; persistence does not imply saving across application restarts.
- Local system hours determine activity, including overnight schedules. Start
  is inclusive and end exclusive; equal hours mean active all day.
- Active fish swim toward a left-edge exit portal in open tanks and ascend
  through closed parents toward the Desktop. Inactive fish seek child tanks;
  each encounter has probability `base_dive_probability * 0.5^depth`, with a
  two-second cooldown between attempts.
- Closed files and folders are dormant tanks. Opening a folder reveals its
  residents. Opening a file evacuates residents to the nearest visible ancestor.
- Overlapping open tanks transfer ownership to the closest containing window
  center. Dragging windows moves their residents with them, preserving ownership
  when tanks separate. The Desktop does not connect otherwise separate windows.
- Fish appear only on exposed Desktop wallpaper and inside supported file
  manager panes. Desktop fish are clipped behind every visible application;
  folder fish are clipped to their pane and behind higher windows in the stack.
- Left-click feeds only exposed Desktop water or an unobstructed file manager
  pane. Rendering, input regions, and feeding share the same occlusion regions.
  Pane rectangles capture feeding clicks; clicks over other apps pass through.
- Fish avoid the cursor, flock, chase and eat falling food, and bounce at screen
  boundaries. Food expires after 20 seconds and is capped at 256 pellets.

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
The same rectangle subtraction clips entire glyphs, food, and input regions,
including partially covered sprites. Root-tree children supply stacking when EWMH lists are empty and add unlisted
panels/popups otherwise. Reparented clients are resolved through their frames;
both client and frame coordinates are translated to the root. Frame extents and
actual frame bounds cover titlebars and borders. A final zero-alpha pass clears
all pixels outside the union of exposed aquarium regions before presentation.

X11 does not expose universal desktop icon coordinates. Closed containers use a
bottom-edge portal instead. The inventory is capped at 10,000 entries; symlink
directories are not traversed. Filesystem changes are coalesced for one second.

`notify` handles recursive filesystem changes. A separate nonblocking inotify
subscription handles `IN_OPEN`, which notify 6 does not subscribe to. Any process
opening a file can evacuate its fish, including indexers; Linux does not identify
an open as a human action. Fish never modify the files they inhabit. Raw click
positions use the latest pointer sample, so very fast movement can shift a food
drop by one frame. The overlay window stays above clients, but pixels and input
regions over occluding applications remain transparent and click-through. It
uses the X11 root rectangle as its screen boundary.

## Structure and resource targets

`src/core` owns species, circadian rules, boids, food, and container ownership.
`src/platform` defines renderer, window tracker, and watcher traits. Linux uses
one 32-bit ARGB override-redirect window, a transparent color buffer, and the X11
fixed font. XRender confirms the visual's alpha channel. Each frame clears the
buffer to transparent zero, draws opaque glyphs, and copies the complete frame.
Only the input shape changes; the ARGB window never uses a bounding shape.
Servers without an ARGB visual use the one-bit XShape rendering fallback. Windows implements the same traits with explicit TODO errors.

The release profile optimizes for size and uses LTO, one codegen unit, and
stripping. Dormant fish skip movement and rendering; the frame loop sleeps
between updates. The <20 MB RAM and <1.5% CPU figures are targets, not portable
guarantees: X server resources, desktop size, directory count, and hardware
matter. Measure the release executable on the intended desktop, including X
server/compositor costs if those are part of the budget.

Tests cover depth decay, overnight schedules, persistent identities, screen
containment, overlapping-window ownership and splitting, feeding, evacuation,
and actual Linux `IN_OPEN` delivery. Live visual behavior requires a desktop
session; the regular tests do not open an overlay.

Before the ARGB renderer change, a local eight-second X11 smoke run with 75 fish and an empty test Desktop
completed cleanly on SIGTERM: 3,032 KB peak process RSS and 0.03 seconds total
CPU time (about 0.4% of one core). This short sample excludes X server/compositor
usage and is not a guarantee for other desktops or large filesystem trees.

To run the display-dependent ARGB pixel-clearing regression test:

```sh
cargo test platform::linux::tests -- --ignored --test-threads=1
```
