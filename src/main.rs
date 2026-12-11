#![cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod core;
mod platform;

#[cfg(target_os = "linux")]
fn run() -> platform::Result<()> {
    use crate::{
        core::{
            circadian,
            types::{Config, Species},
            world::World,
        },
        platform::{
            linux::{
                ding_home_enabled, resolve_desktop_path, scan_desktop, scan_home_directories,
                DesktopWatcher, IconPoller, LinuxOverlay, PreferredFolders, PreferredPoller,
            },
            FileEvent, FileWatcher, OverlayRenderer, WindowTracker,
        },
    };
    use std::{
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
        time::{Duration, Instant},
    };
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help") {
        println!("khoai-fish [--config PATH] [--species PATH] [--debug-windows]\nRequires X11, SHAPE and an existing Desktop directory. Ctrl-C stops the aquarium.");
        return Ok(());
    }
    let mut config_text = include_str!("../assets/config.json").to_string();
    let mut species_text = include_str!("../assets/species.json").to_string();
    let mut debug_windows = false;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--debug-windows" {
            debug_windows = true;
            i += 1;
            continue;
        }
        let path = args.get(i + 1).ok_or("Expected a path after option")?;
        match args[i].as_str() {
            "--config" => config_text = std::fs::read_to_string(path)?,
            "--species" => species_text = std::fs::read_to_string(path)?,
            _ => return Err("Unknown option; use --help".into()),
        }
        i += 2;
    }
    let config: Config = serde_json::from_str(&config_text)?;
    config.validate()?;
    let species: Vec<Species> = serde_json::from_str(&species_text)?;
    let desktop = resolve_desktop_path(&config.desktop_path)?;
    let desktop = desktop
        .canonicalize()
        .map_err(|e| format!("Cannot access Desktop {}: {e}", desktop.display()))?;
    if !desktop.is_dir() {
        return Err("desktop_path must be a directory".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGINT, stop.clone())?;
    signal_hook::flag::register(signal_hook::consts::SIGTERM, stop.clone())?;
    let mut overlay = LinuxOverlay::new()?;
    overlay.set_debug_windows(debug_windows);
    let mut world = World::new(config, species, desktop.clone(), overlay.bounds())?;
    let home = if ding_home_enabled() {
        std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .and_then(|path| path.canonicalize().ok())
            .filter(|path| path.is_dir() && path != &desktop)
    } else {
        None
    };
    overlay.set_virtual_home(home.clone());
    world.set_virtual_home(home.clone());
    let mut watcher = DesktopWatcher::new_with_home(&desktop, home.as_deref())?;
    let mut icon_poller = IconPoller::new();
    let mut preferred_poller = PreferredPoller::new();
    let mut preferred = PreferredFolders::default();
    let user_home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| desktop.parent().map(std::path::Path::to_path_buf))
        .ok_or("Cannot resolve home directory")?;
    world.set_home_directory(
        user_home
            .canonicalize()
            .unwrap_or_else(|_| user_home.clone()),
    );
    let state_path = user_home.join(".local/state/khoai-fish/state.json");
    let scan_containers = || -> platform::Result<Vec<std::path::PathBuf>> {
        let mut paths = scan_desktop(&desktop)?;
        if let Some(home) = &home {
            paths.extend(scan_home_directories(home, &desktop)?);
        }
        Ok(paths)
    };
    world.set_containers(scan_containers()?);
    world.restore_state(&state_path)?;
    let active_frame = Duration::from_secs_f64((1. / world.config.fps as f64).max(0.05));
    let idle_frame = Duration::from_millis(500);
    let mut previous = Instant::now();
    let mut active = None;
    let mut dirty = false;
    let mut last_scan = previous;
    let mut last_state_save = previous;
    while !stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        let elapsed = start.duration_since(previous).as_secs_f32();
        previous = start;
        world.advance_feeding(elapsed);
        let input = overlay.input()?;
        if input.quit {
            break;
        }
        for e in watcher.events()? {
            match e {
                FileEvent::Open(p) => world.opened(&p),
                FileEvent::Removed(p) => {
                    world.removed(&p);
                    dirty = true;
                }
                FileEvent::Changed => dirty = true,
            }
        }
        if dirty && last_scan.elapsed() >= Duration::from_secs(1) {
            world.set_containers(scan_containers()?);
            overlay.invalidate_inventory();
            dirty = false;
            last_scan = start;
        }
        if let Some(next) = preferred_poller.poll(&user_home) {
            if next != preferred {
                preferred = next;
                world.set_preferred_folders(&preferred.bookmarks, &preferred.starred);
                world.set_containers(scan_containers()?);
                overlay.invalidate_inventory();
            }
        }
        if let Some(positions) = icon_poller.poll(&desktop, &world.containers, home.as_deref()) {
            world.set_desktop_icon_positions(positions);
        }
        if overlay.windows_due() {
            let pools = overlay.windows(&desktop, &world.containers)?;
            let new_active = overlay.active_path()?;
            world.sync_pools(pools, overlay.bounds());
            world.set_desktop_work_rect(overlay.desktop_work_rect());
            world.sync_visibility(overlay.stacking());
            if new_active != active {
                if let Some(p) = &new_active {
                    if p.is_file() {
                        world.opened(p);
                    }
                }
                active = new_active;
            }
        }
        world.set_active_interaction(input.active_window_id, input.cursor);
        for (x, y, time) in input.clicks {
            world.handle_click(x, y, time);
        }
        let hour = circadian::current_local_hour();
        let mut remaining = elapsed.min(0.5);
        while remaining > 0.00001 {
            let dt = remaining.min(0.1);
            world.step(dt, hour, input.cursor);
            remaining -= dt;
        }
        if last_state_save.elapsed() >= Duration::from_secs(60) {
            world.save_state_if_changed(&state_path)?;
            last_state_save = Instant::now();
        }
        overlay.render(&world)?;
        let frame = if overlay.has_visible_sprites() || world.needs_active_frame() {
            active_frame
        } else {
            idle_frame
        };
        if let Some(remaining) = frame.checked_sub(start.elapsed()) {
            std::thread::sleep(remaining);
        }
    }
    world.save_state_if_changed(&state_path)?;
    Ok(())
}
#[cfg(target_os = "windows")]
fn run() -> platform::Result<()> {
    platform::windows::WindowsOverlay::new().map(|_| ())
}
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn run() -> platform::Result<()> {
    Err("Only Linux X11 is currently implemented".into())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("khoai-fish: {e}");
        std::process::exit(1);
    }
}
