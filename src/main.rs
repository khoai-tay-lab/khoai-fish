#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod ui;

#[cfg(target_os = "linux")]
use khoai_fish::core;
use khoai_fish::platform;

#[cfg(target_os = "linux")]
fn run_daemon(args: &[String]) -> platform::Result<()> {
    use crate::{
        core::{
            circadian,
            config::{self, SpeciesConfig},
            daemon,
            types::Species,
            usage,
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
    use notify::{RecursiveMode, Watcher};
    use std::{
        sync::mpsc,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
        time::{Duration, Instant},
    };
    let mut config_path = config::config_path()?;
    let mut species_path = None;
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
            "--config" => config_path = path.into(),
            "--species" => species_path = Some(path.clone()),
            _ => return Err("Unknown option; use --help".into()),
        }
        i += 2;
    }
    if config_path.is_relative() {
        config_path = std::env::current_dir()?.join(config_path);
    }
    let _pid_guard = daemon::PidGuard::acquire()?;
    let mut app_config = config::load_or_create(&config_path)?;
    if let Some(path) = species_path {
        let species: Vec<Species> = serde_json::from_slice(&std::fs::read(path)?)?;
        if species.is_empty() {
            return Err("No species defined".into());
        }
        app_config.species = species.iter().map(SpeciesConfig::from).collect();
        for (index, item) in app_config.species.iter_mut().enumerate() {
            item.count = 75 / species.len() + usize::from(index < 75 % species.len());
        }
    }
    let (config, species, counts) = app_config.runtime();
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
    overlay.set_allowed_app_classes(&app_config.allowed_app_classes);
    overlay.set_paused(app_config.paused)?;
    let mut world =
        World::new_with_counts(config, species, &counts, desktop.clone(), overlay.bounds())?;
    world.enable_feeding = app_config.enable_feeding;
    world.enable_bubbles = app_config.enable_bubbles;
    world.enable_resize_ejection = app_config.enable_resize_ejection;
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
    world.set_preferred_folders(&app_config.priority_folders, &[]);
    world.set_usage_rules(
        app_config.prioritize_frequent_targets,
        &app_config.priority_keywords,
        &app_config.ignored_keywords,
    );
    let state_path = daemon::state_path()?;
    let scan_containers = || -> platform::Result<Vec<std::path::PathBuf>> {
        let mut paths = scan_desktop(&desktop)?;
        if let Some(home) = &home {
            paths.extend(scan_home_directories(home, &desktop)?);
        }
        Ok(paths)
    };
    world.set_containers(scan_containers()?);
    world.restore_state(&state_path)?;
    let (config_tx, config_rx) = mpsc::channel();
    let config_thread = std::thread::current();
    let mut config_watcher = notify::recommended_watcher(move |event| {
        let _ = config_tx.send(event);
        config_thread.unpark();
    })?;
    config_watcher.watch(
        config_path.parent().ok_or("Invalid config path")?,
        RecursiveMode::NonRecursive,
    )?;
    let config_filename = config_path
        .file_name()
        .ok_or("Invalid config path")?
        .to_os_string();
    let mut active_frame = Duration::from_secs_f64(1. / world.config.fps as f64);
    let idle_frame = Duration::from_millis(500);
    let mut previous = Instant::now();
    let mut active = None;
    let mut dirty = false;
    let mut last_scan = previous;
    let mut last_state_save = previous;
    let mut last_activity = previous;
    let mut last_usage_sample = previous - Duration::from_secs(5);
    let mut last_focused_window_id = None;
    let mut last_class_refresh = previous - Duration::from_secs(2);
    while !stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        let mut changed_config = false;
        while let Ok(event) = config_rx.try_recv() {
            if let Ok(event) = event {
                changed_config |= event
                    .paths
                    .iter()
                    .any(|path| path.file_name() == Some(config_filename.as_os_str()));
            }
        }
        if changed_config {
            match config::load_or_create(&config_path) {
                Ok(next) => {
                    if next.desktop_path != app_config.desktop_path {
                        overlay.set_paused(next.paused)?;
                        app_config.paused = next.paused;
                        eprintln!("khoai-fish: desktop path changes require a restart");
                    } else {
                        let (runtime, species, counts) = next.runtime();
                        let replacement = if next.species != app_config.species {
                            World::new_with_counts(
                                runtime,
                                species,
                                &counts,
                                desktop.clone(),
                                overlay.bounds(),
                            )
                            .map(Some)
                        } else {
                            Ok(None)
                        };
                        match replacement {
                            Ok(replacement) => {
                                if let Some(mut replacement) = replacement {
                                    replacement.inherit_usage(&world);
                                    replacement.set_virtual_home(home.clone());
                                    replacement.set_home_directory(user_home.clone());
                                    replacement.set_containers(scan_containers()?);
                                    world = replacement;
                                }
                                world.config.fps = next.fps;
                                world.config.cursor_flee_radius = next.cursor_flee_radius;
                                world.config.base_dive_probability = next.base_dive_probability;
                                world.enable_feeding = next.enable_feeding;
                                world.enable_bubbles = next.enable_bubbles;
                                world.enable_resize_ejection = next.enable_resize_ejection;
                                if !next.enable_feeding {
                                    world.food.clear();
                                    world.feeding_mode = false;
                                }
                                if !next.enable_bubbles {
                                    world.bubbles.clear();
                                }
                                let mut bookmarks = preferred.bookmarks.clone();
                                bookmarks.extend(next.priority_folders.iter().cloned());
                                world.set_preferred_folders(&bookmarks, &preferred.starred);
                                world.set_usage_rules(
                                    next.prioritize_frequent_targets,
                                    &next.priority_keywords,
                                    &next.ignored_keywords,
                                );
                                world.set_containers(scan_containers()?);
                                overlay.set_allowed_app_classes(&next.allowed_app_classes);
                                overlay.set_paused(next.paused)?;
                                active_frame = Duration::from_secs_f64(1. / next.fps as f64);
                                app_config = next;
                            }
                            Err(error) => eprintln!("khoai-fish: config reload failed: {error}"),
                        }
                    }
                }
                Err(error) => eprintln!("khoai-fish: config reload failed: {error}"),
            }
        }
        let elapsed = start.duration_since(previous).as_secs_f32();
        previous = start;
        if app_config.paused {
            if overlay.input()?.quit {
                break;
            }
            if last_state_save.elapsed() >= Duration::from_secs(15) {
                world.save_state_if_changed(&state_path)?;
                last_state_save = Instant::now();
            }
            std::thread::park_timeout(Duration::from_millis(50));
            continue;
        }
        world.advance_feeding(elapsed);
        let input = overlay.input()?;
        if input.quit {
            break;
        }
        for e in watcher.events()? {
            match e {
                FileEvent::Open(p) => {
                    if p.is_file() {
                        world.opened(&p);
                    }
                    let folder = if p.is_dir() {
                        p.as_path()
                    } else {
                        p.parent().unwrap_or(&desktop)
                    };
                    world.record_folder_usage(folder, usage::unix_time());
                }
                FileEvent::Modified(p) => {
                    let folder = if p.is_dir() {
                        p.as_path()
                    } else {
                        p.parent().unwrap_or(&desktop)
                    };
                    world.record_folder_usage(folder, usage::unix_time());
                    dirty = true;
                }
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
                let mut bookmarks = preferred.bookmarks.clone();
                bookmarks.extend(app_config.priority_folders.iter().cloned());
                world.set_preferred_folders(&bookmarks, &preferred.starred);
                world.set_containers(scan_containers()?);
                overlay.invalidate_inventory();
            }
        }
        if let Some(positions) = icon_poller.poll(&desktop, &world.containers, home.as_deref()) {
            world.set_desktop_icon_positions(positions);
        }
        if overlay.windows_due() || input.active_window_id != last_focused_window_id {
            let pools = overlay.windows(&desktop, &world.containers)?;
            let new_active = overlay.active_path()?;
            let classes = if last_class_refresh.elapsed() >= Duration::from_secs(2) {
                let mut classes = std::collections::HashMap::new();
                for pool in &pools {
                    if let Some(class) = overlay.class_for_window(pool.window_id)? {
                        classes.insert(pool.window_id, class);
                    }
                }
                last_class_refresh = start;
                Some(classes)
            } else {
                None
            };
            world.sync_pools(pools, overlay.bounds());
            if let Some(classes) = classes {
                world.set_window_classes(classes);
            }
            world.set_desktop_work_rect(overlay.desktop_work_rect());
            world.sync_visibility(overlay.stacking());
            if new_active != active {
                if let Some(p) = &new_active {
                    if p.is_file() {
                        if let Some(parent) = p.parent() {
                            world.record_folder_usage(parent, usage::unix_time());
                        }
                    }
                }
                active = new_active;
            }
        }
        if last_usage_sample.elapsed() >= Duration::from_secs(5)
            || input.active_window_id != last_focused_window_id
        {
            if let Some(id) = input.active_window_id {
                let folder = world
                    .pools
                    .iter()
                    .find(|pool| pool.window_id == id && pool.target_path != desktop)
                    .map(|pool| pool.target_path.clone());
                if let Some(path) = folder {
                    world.record_folder_usage(&path, usage::unix_time());
                }
                if let Some(class) = overlay.class_for_window(id)? {
                    world.record_app_usage(&class, usage::unix_time());
                }
            }
            last_usage_sample = start;
            last_focused_window_id = input.active_window_id;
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
        if last_state_save.elapsed() >= Duration::from_secs(15) {
            world.refresh_usage_weights();
            world.save_state_if_changed(&state_path)?;
            last_state_save = Instant::now();
        }
        overlay.render(&world)?;
        if overlay.has_visible_sprites() || world.needs_active_frame() {
            last_activity = start;
        }
        let frame = if last_activity.elapsed().as_secs_f32() < app_config.idle_sleep_secs {
            active_frame
        } else {
            idle_frame
        };
        if let Some(remaining) = frame.checked_sub(start.elapsed()) {
            std::thread::park_timeout(remaining);
        }
    }
    world.save_state(&state_path)?;
    Ok(())
}
#[cfg(target_os = "windows")]
fn run_daemon(args: &[String]) -> platform::Result<()> {
    use khoai_fish::{
        core::{
            circadian,
            config::{self, SpeciesConfig},
            daemon,
            types::Species,
            usage,
            world::World,
        },
        platform::{
            windows::{
                desktop_icons, is_shell_container, scan_desktop, WindowsOverlay, WindowsWatcher,
            },
            FileEvent, FileWatcher, OverlayRenderer, WindowTracker,
        },
    };
    use notify::{RecursiveMode, Watcher};
    use std::{
        path::PathBuf,
        sync::mpsc,
        time::{Duration, Instant},
    };

    let mut config_path = config::config_path()?;
    let mut species_path = None;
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
            "--config" => config_path = path.into(),
            "--species" => species_path = Some(path.clone()),
            _ => return Err("Unknown option; use --help".into()),
        }
        i += 2;
    }
    if config_path.is_relative() {
        config_path = std::env::current_dir()?.join(config_path);
    }
    let _pid_guard = daemon::PidGuard::acquire()?;
    let mut app_config = config::load_or_create(&config_path)?;
    if let Some(path) = species_path {
        let species: Vec<Species> = serde_json::from_slice(&std::fs::read(path)?)?;
        if species.is_empty() {
            return Err("No species defined".into());
        }
        app_config.species = species.iter().map(SpeciesConfig::from).collect();
        for (index, item) in app_config.species.iter_mut().enumerate() {
            item.count = 75 / species.len() + usize::from(index < 75 % species.len());
        }
    }
    let user_home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .ok_or("USERPROFILE is not set")?;
    let configured = PathBuf::from(&app_config.desktop_path);
    let desktop_path = if app_config.desktop_path == "~" {
        user_home.clone()
    } else if let Some(relative) = app_config
        .desktop_path
        .strip_prefix("~/")
        .or_else(|| app_config.desktop_path.strip_prefix("~\\"))
    {
        user_home.join(relative)
    } else if configured.is_relative() {
        user_home.join(configured)
    } else {
        configured
    };
    let desktop = desktop_path.canonicalize()?;
    if !desktop.is_dir() {
        return Err("desktop_path must be a directory".into());
    }
    let mut overlay = WindowsOverlay::new()?;
    overlay.set_debug_windows(debug_windows);
    overlay.set_allowed_app_classes(&app_config.allowed_app_classes);
    overlay.set_paused(app_config.paused);
    let (runtime, species, counts) = app_config.runtime();
    let mut world =
        World::new_with_counts(runtime, species, &counts, desktop.clone(), overlay.bounds())?;
    world.enable_feeding = app_config.enable_feeding;
    world.enable_bubbles = app_config.enable_bubbles;
    world.enable_resize_ejection = app_config.enable_resize_ejection;
    world.set_home_directory(user_home);
    world.set_preferred_folders(&app_config.priority_folders, &[]);
    world.set_usage_rules(
        app_config.prioritize_frequent_targets,
        &app_config.priority_keywords,
        &app_config.ignored_keywords,
    );
    let mut initial_paths = scan_desktop(&desktop)?;
    let initial_icons = desktop_icons(&desktop, &initial_paths);
    let mut shell_paths = Vec::new();
    if initial_icons.available {
        shell_paths = initial_icons.virtual_paths;
        initial_paths.extend(shell_paths.iter().cloned());
        overlay.set_shell_labels(initial_icons.labels);
    }
    world.set_containers(initial_paths);
    world.set_folder_identities(initial_icons.identities);
    if initial_icons.available {
        world.set_desktop_icon_positions(initial_icons.positions);
    }
    let state_path = daemon::state_path()?;
    world.restore_state(&state_path)?;
    overlay.install_shutdown_state(state_path.clone(), world.state_bytes()?);
    let mut watcher = WindowsWatcher::new(&desktop)?;
    let (config_tx, config_rx) = mpsc::channel();
    let mut config_watcher = notify::recommended_watcher(move |event| {
        let _ = config_tx.send(event);
    })?;
    config_watcher.watch(
        config_path.parent().ok_or("Invalid config path")?,
        RecursiveMode::NonRecursive,
    )?;
    let config_filename = config_path
        .file_name()
        .ok_or("Invalid config path")?
        .to_os_string();
    let mut previous = Instant::now();
    let mut last_scan = previous;
    let mut last_windows = previous - Duration::from_secs(1);
    let mut last_icons = previous - Duration::from_secs(10);
    let mut last_state_save = previous;
    let mut dirty = false;
    let mut active_shell_paths = Vec::new();
    let mut last_usage_sample = previous - Duration::from_secs(5);
    let mut last_focused_window_id = None;
    let mut last_class_refresh = previous - Duration::from_secs(2);
    loop {
        let start = Instant::now();
        let mut config_changed = false;
        while let Ok(event) = config_rx.try_recv() {
            if let Ok(event) = event {
                config_changed |= event
                    .paths
                    .iter()
                    .any(|path| path.file_name() == Some(config_filename.as_os_str()));
            }
        }
        if config_changed {
            match config::load_or_create(&config_path) {
                Ok(next) if next.desktop_path == app_config.desktop_path => {
                    if next.species != app_config.species {
                        let (runtime, species, counts) = next.runtime();
                        let mut replacement = World::new_with_counts(
                            runtime,
                            species,
                            &counts,
                            desktop.clone(),
                            overlay.bounds(),
                        )?;
                        replacement.inherit_usage(&world);
                        replacement.set_home_directory(
                            std::env::var_os("USERPROFILE")
                                .map(PathBuf::from)
                                .unwrap_or_else(|| desktop.clone()),
                        );
                        let mut paths = scan_desktop(&desktop)?;
                        paths.extend(shell_paths.iter().cloned());
                        paths.extend(active_shell_paths.iter().cloned());
                        replacement.set_containers(paths);
                        world = replacement;
                    }
                    world.config.fps = next.fps;
                    world.config.cursor_flee_radius = next.cursor_flee_radius;
                    world.config.base_dive_probability = next.base_dive_probability;
                    world.enable_feeding = next.enable_feeding;
                    world.enable_bubbles = next.enable_bubbles;
                    world.enable_resize_ejection = next.enable_resize_ejection;
                    if !next.enable_feeding {
                        world.food.clear();
                        world.feeding_mode = false;
                    }
                    if !next.enable_bubbles {
                        world.bubbles.clear();
                    }
                    world.set_preferred_folders(&next.priority_folders, &[]);
                    world.set_usage_rules(
                        next.prioritize_frequent_targets,
                        &next.priority_keywords,
                        &next.ignored_keywords,
                    );
                    overlay.set_allowed_app_classes(&next.allowed_app_classes);
                    overlay.set_paused(next.paused);
                    app_config = next;
                }
                Ok(_) => eprintln!("khoai-fish: desktop path changes require a restart"),
                Err(error) => eprintln!("khoai-fish: config reload failed: {error}"),
            }
        }
        if config_changed {
            overlay.update_shutdown_state(world.state_bytes()?);
        }
        let elapsed = start.duration_since(previous).as_secs_f32();
        previous = start;
        let input = overlay.input()?;
        if input.quit {
            break;
        }
        if app_config.paused {
            if last_state_save.elapsed() >= Duration::from_secs(15) {
                world.save_state_if_changed(&state_path)?;
                last_state_save = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        world.advance_feeding(elapsed);
        for event in watcher.events()? {
            match event {
                FileEvent::Open(path) => {
                    if path.is_file() {
                        world.opened(&path);
                    }
                    let folder = if path.is_dir() {
                        path.as_path()
                    } else {
                        path.parent().unwrap_or(&desktop)
                    };
                    world.record_folder_usage(folder, usage::unix_time());
                }
                FileEvent::Modified(path) => {
                    let folder = if path.is_dir() {
                        path.as_path()
                    } else {
                        path.parent().unwrap_or(&desktop)
                    };
                    world.record_folder_usage(folder, usage::unix_time());
                    dirty = true;
                }
                FileEvent::Removed(path) => {
                    world.removed(&path);
                    dirty = true;
                }
                FileEvent::Changed => dirty = true,
            }
        }
        if dirty && last_scan.elapsed() >= Duration::from_secs(1) {
            let mut paths = scan_desktop(&desktop)?;
            paths.extend(shell_paths.iter().cloned());
            paths.extend(active_shell_paths.iter().cloned());
            world.set_containers(paths);
            dirty = false;
            last_scan = start;
            last_icons = start - Duration::from_secs(10);
        }
        if last_icons.elapsed() >= Duration::from_secs(10) {
            let mut paths = scan_desktop(&desktop)?;
            let icons = desktop_icons(&desktop, &paths);
            if icons.available {
                shell_paths = icons.virtual_paths;
                paths.extend(shell_paths.iter().cloned());
                paths.extend(active_shell_paths.iter().cloned());
                world.set_containers(paths);
                world.set_folder_identities(icons.identities);
                overlay.set_shell_labels(icons.labels);
                world.set_desktop_icon_positions(icons.positions);
            }
            last_icons = start;
        }
        if last_windows.elapsed() >= Duration::from_millis(150)
            || input.active_window_id != last_focused_window_id
        {
            let pools = overlay.windows(&desktop, &world.containers)?;
            let classes = if last_class_refresh.elapsed() >= Duration::from_secs(2) {
                let mut classes = std::collections::HashMap::new();
                for pool in &pools {
                    if let Some(class) = overlay.class_for_window(pool.window_id) {
                        classes.insert(pool.window_id, class);
                    }
                }
                last_class_refresh = start;
                Some(classes)
            } else {
                None
            };
            let mut open_shell: Vec<_> = pools
                .iter()
                .filter(|pool| is_shell_container(&pool.target_path))
                .map(|pool| pool.target_path.clone())
                .collect();
            open_shell.sort();
            open_shell.dedup();
            if open_shell != active_shell_paths {
                active_shell_paths = open_shell;
                let mut paths = scan_desktop(&desktop)?;
                paths.extend(shell_paths.iter().cloned());
                paths.extend(active_shell_paths.iter().cloned());
                world.set_containers(paths);
            }
            world.sync_pools(pools, overlay.bounds());
            if let Some(classes) = classes {
                world.set_window_classes(classes);
            }
            world.sync_visibility(overlay.stacking());
            last_windows = start;
        }
        if last_usage_sample.elapsed() >= Duration::from_secs(5)
            || input.active_window_id != last_focused_window_id
        {
            if let Some(id) = input.active_window_id {
                let folder = world
                    .pools
                    .iter()
                    .find(|pool| pool.window_id == id && pool.target_path != desktop)
                    .map(|pool| pool.target_path.clone());
                if let Some(path) = folder {
                    world.record_folder_usage(&path, usage::unix_time());
                }
                if let Some(class) = overlay.class_for_window(id) {
                    world.record_app_usage(&class, usage::unix_time());
                }
            }
            last_usage_sample = start;
            last_focused_window_id = input.active_window_id;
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
        overlay.update_shutdown_state(world.state_bytes()?);
        if last_state_save.elapsed() >= Duration::from_secs(15) {
            world.refresh_usage_weights();
            world.save_state_if_changed(&state_path)?;
            last_state_save = Instant::now();
        }
        overlay.render(&world)?;
        let frame = Duration::from_secs_f64(1. / app_config.fps as f64);
        if let Some(remaining) = frame.checked_sub(start.elapsed()) {
            std::thread::sleep(remaining);
        }
    }
    world.save_state(&state_path)?;
    Ok(())
}
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn run_daemon(_args: &[String]) -> platform::Result<()> {
    Err("Only Linux X11 is currently implemented".into())
}

fn run() -> platform::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("Usage: khoai-fish [--daemon [--config PATH] [--species PATH] [--debug-windows]]\nRun without arguments to open the configuration window. Daemon mode supports Linux X11 and Windows.");
        return Ok(());
    }
    if args.is_empty() {
        return ui::run().map_err(|error| error.to_string().into());
    }
    let daemon_args = if args[0] == "--daemon" {
        &args[1..]
    } else {
        &args[..]
    };
    run_daemon(daemon_args)
}
fn main() {
    if let Err(e) = run() {
        eprintln!("khoai-fish: {e}");
        std::process::exit(1);
    }
}
