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
            linux::{resolve_desktop_path, scan_desktop, DesktopWatcher, IconPoller, LinuxOverlay},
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
    let mut watcher = DesktopWatcher::new(&desktop)?;
    let mut icon_poller = IconPoller::new();
    world.set_containers(scan_desktop(&desktop)?);
    let frame = Duration::from_secs_f64(1. / world.config.fps as f64);
    let mut previous = Instant::now();
    let mut active = None;
    let mut dirty = false;
    let mut last_scan = previous;
    while !stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        let dt = start.duration_since(previous).as_secs_f32().min(0.1);
        previous = start;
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
            world.set_containers(scan_desktop(&desktop)?);
            overlay.invalidate_inventory();
            dirty = false;
            last_scan = start;
        }
        if let Some(positions) = icon_poller.poll(&desktop, &world.containers) {
            world.set_desktop_icon_positions(positions);
        }
        {
            let pools = overlay.windows(&desktop, &world.containers)?;
            let new_active = overlay.active_path()?;
            world.sync_pools(pools, overlay.bounds());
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
        for (x, y) in input.clicks {
            world.feed(x, y);
        }
        world.step(dt, circadian::current_local_hour(), input.cursor);
        overlay.render(&world)?;
        if let Some(remaining) = frame.checked_sub(start.elapsed()) {
            std::thread::sleep(remaining);
        }
    }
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
