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
compositing manager. Native Wayland is not supported. Defaults are
embedded in the executable; to use edited assets explicitly:

```sh
./target/release/khoai-fish --config assets/config.json --species assets/species.json
```

The default is 75 fish at 30 FPS. Configuration accepts 50-100 fish and 1-120 FPS.
Species IDs must be unique; sprites must be printable ASCII, 1-10 characters.
Add species records to expand the aquarium (including 50 species). Speeds are
scaled by 25 to screen pixels per second. Stop with Ctrl-C or SIGTERM.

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
- Left-click feeds the tank under the pointer. XInput2 observes global clicks
  without grabbing the pointer. Tight sprite rectangles and visible non-Desktop
  window pools intercept input; empty desktop water passes clicks through.
  Pool rectangles capture clicks for feeding instead of the underlying application.
- Fish avoid the cursor, flock, chase and eat falling food, and bounce at screen
  boundaries. Food expires after 20 seconds and is capped at 256 pellets.

## Desktop integration limits

X11 does not provide a universal mapping from application windows to file paths
or desktop icon positions. Window matching uses full paths or unique basename
window titles; ambiguous matches are ignored. Applications that omit the path
and basename from their title cannot become tanks. Closed containers use a
bottom-edge portal, rather than the desktop's actual icon coordinates. The
filesystem inventory is capped at 10,000 entries; symlink directories are not
traversed. Window geometry and active-window changes are sampled every 100 ms;
filesystem inventory changes are coalesced for one second.

`notify` handles recursive filesystem changes. A separate nonblocking inotify
subscription handles `IN_OPEN`, which notify 6 does not subscribe to. Any process
opening a file can evacuate its fish, including indexers; Linux does not identify
an open as a human action. Fish never modify the files they inhabit. Raw click
positions use the latest pointer sample, so very fast movement can shift a food
drop by one frame. The overlay stays above applications, including unrelated
windows, and uses the X11 root rectangle as its screen boundary.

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
cargo test argb_frames_clear_old_pixels_without_bounding_shape -- --ignored
```
