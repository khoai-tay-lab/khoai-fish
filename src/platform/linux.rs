use super::*;
use crate::core::physics;
use notify::{
    event::{AccessKind, AccessMode},
    EventKind, RecommendedWatcher, RecursiveMode, Watcher,
};
use std::{
    path::Path,
    sync::mpsc::{self, Receiver},
};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        shape::{self, ConnectionExt as _},
        xinput::{self, ConnectionExt as _},
        xproto::*,
        Event,
    },
    rust_connection::RustConnection,
    COPY_DEPTH_FROM_PARENT,
};

pub struct LinuxOverlay {
    conn: RustConnection,
    root: u32,
    window: u32,
    gc: u32,
    mask_pixmap: u32,
    back_pixmap: u32,
    background_pixel: u32,
    mask_gc: u32,
    font: u32,
    bounds: Rect,
    client_atom: u32,
    client_list_atom: u32,
    name_atom: u32,
    active_atom: u32,
    red_mask: u32,
    green_mask: u32,
    blue_mask: u32,
}
impl LinuxOverlay {
    pub fn new() -> Result<Self> {
        let (conn, index) = x11rb::connect(None)?;
        if conn
            .extension_information(shape::X11_EXTENSION_NAME)?
            .is_none()
        {
            return Err("X11 SHAPE extension is required".into());
        }
        let screen = &conn.setup().roots[index];
        let root = screen.root;
        let bounds = Rect {
            x: 0,
            y: 0,
            w: screen.width_in_pixels as i32,
            h: screen.height_in_pixels as i32,
        };
        let visual = screen
            .allowed_depths
            .iter()
            .flat_map(|d| &d.visuals)
            .find(|v| v.visual_id == screen.root_visual)
            .ok_or("Missing root visual")?;
        let (red_mask, green_mask, blue_mask) =
            (visual.red_mask, visual.green_mask, visual.blue_mask);
        if red_mask == 0 {
            return Err("A TrueColor X11 visual is required".into());
        }
        let window = conn.generate_id()?;
        let gc = conn.generate_id()?;
        let mask_pixmap = conn.generate_id()?;
        let back_pixmap = conn.generate_id()?;
        let background_pixel = screen.black_pixel;
        let mask_gc = conn.generate_id()?;
        let font = conn.generate_id()?;
        conn.open_font(font, b"fixed")?.check()?;
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            bounds.w as u16,
            bounds.h as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new()
                .override_redirect(1)
                .background_pixel(background_pixel)
                .event_mask(EventMask::BUTTON_PRESS | EventMask::EXPOSURE),
        )?
        .check()?;
        conn.create_gc(
            gc,
            window,
            &CreateGCAux::new().font(font).graphics_exposures(0),
        )?
        .check()?;
        conn.create_pixmap(1, mask_pixmap, root, bounds.w as u16, bounds.h as u16)?
            .check()?;
        conn.create_pixmap(
            screen.root_depth,
            back_pixmap,
            root,
            bounds.w as u16,
            bounds.h as u16,
        )?
        .check()?;
        // Newly exposed shape pixels also come from the completed color frame.
        conn.change_window_attributes(
            window,
            &ChangeWindowAttributesAux::new().background_pixmap(back_pixmap),
        )?
        .check()?;
        conn.create_gc(
            mask_gc,
            mask_pixmap,
            &CreateGCAux::new().font(font).foreground(0).background(0),
        )?
        .check()?;
        conn.poly_fill_rectangle(
            mask_pixmap,
            mask_gc,
            &[Rectangle {
                x: 0,
                y: 0,
                width: bounds.w as u16,
                height: bounds.h as u16,
            }],
        )?;
        conn.shape_mask(
            shape::SO::SET,
            shape::SK::BOUNDING,
            window,
            0,
            0,
            mask_pixmap,
        )?;
        conn.map_window(window)?;
        conn.xinput_xi_query_version(2, 0)?.reply()?;
        conn.xinput_xi_select_events(
            root,
            &[xinput::EventMask {
                deviceid: 1,
                mask: vec![xinput::XIEventMask::RAW_BUTTON_PRESS],
            }],
        )?
        .check()?;
        let atom =
            |name: &[u8]| -> Result<u32> { Ok(conn.intern_atom(false, name)?.reply()?.atom) };
        let client_atom = atom(b"_NET_CLIENT_LIST_STACKING")?;
        let client_list_atom = atom(b"_NET_CLIENT_LIST")?;
        let name_atom = atom(b"_NET_WM_NAME")?;
        let active_atom = atom(b"_NET_ACTIVE_WINDOW")?;
        conn.flush()?;
        Ok(Self {
            conn,
            root,
            window,
            gc,
            mask_pixmap,
            back_pixmap,
            background_pixel,
            mask_gc,
            font,
            bounds,
            client_atom,
            client_list_atom,
            name_atom,
            active_atom,
            red_mask,
            green_mask,
            blue_mask,
        })
    }
    fn pixel(&self, rgb: u32) -> u32 {
        let channel = |value: u32, mask: u32| {
            if mask == 0 {
                0
            } else {
                ((value * (mask >> mask.trailing_zeros()) + 127) / 255) << mask.trailing_zeros()
            }
        };
        channel((rgb >> 16) & 255, self.red_mask)
            | channel((rgb >> 8) & 255, self.green_mask)
            | channel(rgb & 255, self.blue_mask)
    }
    fn draw(&self, x: f32, y: f32, text: &str, color: u32) -> Result<()> {
        if x < 0. || y < 0. || x > i16::MAX as f32 || y > i16::MAX as f32 {
            return Ok(());
        }
        self.conn
            .change_gc(self.gc, &ChangeGCAux::new().foreground(self.pixel(color)))?;
        let mut item = vec![text.len() as u8, 0];
        item.extend_from_slice(text.as_bytes());
        self.conn
            .poly_text8(self.mask_pixmap, self.mask_gc, x as i16, y as i16, &item)?;
        self.conn
            .poly_text8(self.back_pixmap, self.gc, x as i16, y as i16, &item)?;
        Ok(())
    }
    pub fn active_path(&self, pools: &[WindowPool]) -> Result<Option<PathBuf>> {
        let reply = self
            .conn
            .get_property(false, self.root, self.active_atom, AtomEnum::WINDOW, 0, 1)?
            .reply()?;
        let id = reply.value32().and_then(|mut v| v.next()).unwrap_or(0);
        Ok(pools
            .iter()
            .find(|p| p.window_id == id as u64)
            .map(|p| p.target_path.clone()))
    }
}
impl OverlayRenderer for LinuxOverlay {
    fn bounds(&self) -> Rect {
        self.bounds
    }
    fn input(&mut self) -> Result<Input> {
        let mut input = Input::default();
        let p = self.conn.query_pointer(self.root)?.reply()?;
        input.cursor = (p.root_x as f32, p.root_y as f32);
        while let Some(e) = self.conn.poll_for_event()? {
            match e {
                Event::XinputRawButtonPress(e) if e.detail == 1 => input.clicks.push(input.cursor),
                Event::DestroyNotify(e) if e.window == self.window => input.quit = true,
                Event::Error(e) => return Err(format!("X11 protocol error: {e:?}").into()),
                _ => {}
            }
        }
        Ok(input)
    }
    fn render(&mut self, world: &World) -> Result<()> {
        let g = self.conn.get_geometry(self.root)?.reply()?;
        if g.width as i32 != self.bounds.w || g.height as i32 != self.bounds.h {
            self.bounds.w = g.width as i32;
            self.bounds.h = g.height as i32;
            self.conn.configure_window(
                self.window,
                &ConfigureWindowAux::new()
                    .width(g.width as u32)
                    .height(g.height as u32),
            )?;
            self.conn.free_pixmap(self.mask_pixmap)?;
            self.conn.free_pixmap(self.back_pixmap)?;
            self.mask_pixmap = self.conn.generate_id()?;
            self.back_pixmap = self.conn.generate_id()?;
            self.conn
                .create_pixmap(1, self.mask_pixmap, self.root, g.width, g.height)?;
            self.conn
                .create_pixmap(g.depth, self.back_pixmap, self.root, g.width, g.height)?;
            self.conn.change_window_attributes(
                self.window,
                &ChangeWindowAttributesAux::new().background_pixmap(self.back_pixmap),
            )?;
        }
        let frame = [Rectangle {
            x: 0,
            y: 0,
            width: self.bounds.w as u16,
            height: self.bounds.h as u16,
        }];
        self.conn
            .change_gc(self.mask_gc, &ChangeGCAux::new().foreground(0))?;
        self.conn
            .poly_fill_rectangle(self.mask_pixmap, self.mask_gc, &frame)?;
        self.conn.change_gc(
            self.gc,
            &ChangeGCAux::new().foreground(self.background_pixel),
        )?;
        self.conn
            .poly_fill_rectangle(self.back_pixmap, self.gc, &frame)?;
        self.conn
            .change_gc(self.mask_gc, &ChangeGCAux::new().foreground(1))?;

        for f in world.fish.iter().filter(|f| !f.dormant) {
            let s = world.species.iter().find(|s| s.id == f.species_id).unwrap();
            self.draw(f.screen_x, f.screen_y, physics::sprite(f, s), s.color)?;
        }
        for (i, p) in world.food.iter().enumerate() {
            self.draw(p.x, p.y, [".", "o", "*"][i % 3], 0xffffff)?;
        }

        self.conn.copy_area(
            self.back_pixmap,
            self.window,
            self.gc,
            0,
            0,
            0,
            0,
            self.bounds.w as u16,
            self.bounds.h as u16,
        )?;
        self.conn.shape_mask(
            shape::SO::SET,
            shape::SK::BOUNDING,
            self.window,
            0,
            0,
            self.mask_pixmap,
        )?;
        self.conn.shape_mask(
            shape::SO::SET,
            shape::SK::INPUT,
            self.window,
            0,
            0,
            self.mask_pixmap,
        )?;
        self.conn.configure_window(
            self.window,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        )?;
        self.conn.flush()?;
        Ok(())
    }
}
impl WindowTracker for LinuxOverlay {
    fn windows(&mut self, paths: &[PathBuf]) -> Result<Vec<WindowPool>> {
        let mut reply = self
            .conn
            .get_property(
                false,
                self.root,
                self.client_atom,
                AtomEnum::WINDOW,
                0,
                u32::MAX,
            )?
            .reply()?;
        if reply.value.is_empty() {
            reply = self
                .conn
                .get_property(
                    false,
                    self.root,
                    self.client_list_atom,
                    AtomEnum::WINDOW,
                    0,
                    u32::MAX,
                )?
                .reply()?;
        }
        let mut pools = Vec::new();
        for id in reply.value32().into_iter().flatten() {
            if id == self.window {
                continue;
            }
            let query = || -> Result<Option<WindowPool>> {
                let attrs = self.conn.get_window_attributes(id)?.reply()?;
                let mut title = self
                    .conn
                    .get_property(false, id, self.name_atom, AtomEnum::ANY, 0, 1024)?
                    .reply()?
                    .value;
                if title.is_empty() {
                    title = self
                        .conn
                        .get_property(false, id, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 1024)?
                        .reply()?
                        .value;
                }
                let title = String::from_utf8_lossy(&title);
                let full: Vec<_> = paths
                    .iter()
                    .filter(|p| title.contains(p.to_string_lossy().as_ref()))
                    .collect();
                let candidates = if full.is_empty() {
                    paths
                        .iter()
                        .filter(|p| {
                            p.file_name()
                                .and_then(|s| s.to_str())
                                .map(|name| {
                                    title.as_ref() == name
                                        || title.starts_with(&format!("{name} - "))
                                        || title.starts_with(&format!("{name} \u{2014} "))
                                })
                                .unwrap_or(false)
                        })
                        .collect::<Vec<_>>()
                } else {
                    // A nested full path also contains its ancestor names.
                    full.into_iter()
                        .max_by_key(|p| p.as_os_str().len())
                        .into_iter()
                        .collect()
                };
                if candidates.len() != 1 {
                    return Ok(None);
                }
                let geom = self.conn.get_geometry(id)?.reply()?;
                let pos = self
                    .conn
                    .translate_coordinates(id, self.root, 0, 0)?
                    .reply()?;
                Ok(Some(WindowPool {
                    window_id: id as u64,
                    target_path: candidates[0].clone(),
                    bounds: Rect {
                        x: pos.dst_x as i32,
                        y: pos.dst_y as i32,
                        w: geom.width as i32,
                        h: geom.height as i32,
                    },
                    is_minimized: attrs.map_state != MapState::VIEWABLE,
                }))
            };
            // Windows can disappear between EWMH enumeration and geometry lookup.
            if let Ok(Some(p)) = query() {
                pools.push(p);
            }
        }
        Ok(pools)
    }
}
impl Drop for LinuxOverlay {
    fn drop(&mut self) {
        let _ = self.conn.free_gc(self.gc);
        let _ = self.conn.free_gc(self.mask_gc);
        let _ = self.conn.free_pixmap(self.mask_pixmap);
        let _ = self.conn.free_pixmap(self.back_pixmap);
        let _ = self.conn.close_font(self.font);
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.flush();
    }
}
pub struct DesktopWatcher {
    _watcher: RecommendedWatcher,
    rx: Receiver<notify::Result<notify::Event>>,
    opens: inotify::Inotify,
    directories: std::collections::HashMap<inotify::WatchDescriptor, PathBuf>,
}
impl DesktopWatcher {
    pub fn new(path: &Path) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = tx.send(event);
        })?;
        watcher.watch(path, RecursiveMode::Recursive)?;
        let mut result = Self {
            _watcher: watcher,
            rx,
            opens: inotify::Inotify::init()?,
            directories: Default::default(),
        };
        result.watch_opens(path)?;
        Ok(result)
    }
    fn watch_opens(&mut self, root: &Path) -> Result<()> {
        let mut pending = vec![root.to_path_buf()];
        while let Some(path) = pending.pop() {
            if self.directories.len() >= 10000 {
                return Err("Desktop exceeds the 10000 directory watch limit".into());
            }
            if path.is_symlink() || !path.is_dir() {
                continue;
            }
            let wd = self.opens.add_watch(&path, inotify::WatchMask::OPEN)?;
            self.directories.insert(wd, path.clone());
            if let Ok(entries) = std::fs::read_dir(path) {
                for entry in entries.flatten() {
                    if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        pending.push(entry.path());
                    }
                }
            }
        }
        Ok(())
    }
}
impl FileWatcher for DesktopWatcher {
    fn events(&mut self) -> Result<Vec<FileEvent>> {
        let mut result = vec![];
        let pending: Vec<_> = self.rx.try_iter().take(1024).collect();
        for e in pending {
            let e = e?;
            match e.kind {
                EventKind::Access(AccessKind::Open(
                    AccessMode::Any | AccessMode::Read | AccessMode::Write | AccessMode::Execute,
                )) => result.extend(
                    e.paths
                        .into_iter()
                        .filter(|p| p.is_file())
                        .map(FileEvent::Open),
                ),
                EventKind::Remove(_) => result.extend(e.paths.into_iter().map(FileEvent::Removed)),
                EventKind::Create(_) | EventKind::Modify(_) => {
                    for p in &e.paths {
                        if p.is_dir() {
                            self.watch_opens(p)?;
                        }
                    }
                    result.push(FileEvent::Changed);
                }
                _ => {}
            }
        }
        // notify 6 does not subscribe to IN_OPEN, so observe it separately.
        let mut buffer = [0u8; 16384];
        match self.opens.read_events(&mut buffer) {
            Ok(events) => {
                for event in events {
                    if event.mask.contains(inotify::EventMask::Q_OVERFLOW) {
                        return Err("IN_OPEN queue overflow".into());
                    }
                    if event.mask.contains(inotify::EventMask::IGNORED) {
                        self.directories.remove(&event.wd);
                        continue;
                    }
                    if event.mask.contains(inotify::EventMask::OPEN)
                        && !event.mask.contains(inotify::EventMask::ISDIR)
                    {
                        if let (Some(dir), Some(name)) =
                            (self.directories.get(&event.wd), event.name)
                        {
                            result.push(FileEvent::Open(dir.join(name)));
                        }
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn observes_file_open() {
        let path = std::env::temp_dir().join(format!("khoai-fish-watch-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let file = path.join("food.txt");
        std::fs::write(&file, b"test").unwrap();
        let mut watcher = DesktopWatcher::new(&path).unwrap();
        let _handle = std::fs::File::open(&file).unwrap();
        let mut observed = false;
        for _ in 0..20 {
            if watcher
                .events()
                .unwrap()
                .iter()
                .any(|e| matches!(e,FileEvent::Open(p) if p==&file))
            {
                observed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        drop(watcher);
        std::fs::remove_dir_all(path).unwrap();
        assert!(
            observed,
            "IN_OPEN must cause evacuation even without a matching window title"
        );
    }
}
