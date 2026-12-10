use super::*;
use crate::core::physics;
use notify::{
    event::{AccessKind, AccessMode},
    EventKind, RecommendedWatcher, RecursiveMode, Watcher,
};
use std::{
    collections::HashMap,
    path::Path,
    sync::mpsc::{self, Receiver},
};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        render::{self, ConnectionExt as _},
        shape::{self, ConnectionExt as _},
        xinput::{self, ConnectionExt as _},
        xproto::*,
        Event,
    },
    rust_connection::RustConnection,
};

struct ShapeFallback {
    pixmap: u32,
    gc: u32,
}

#[derive(Clone, Copy)]
struct TextBounds {
    left: i32,
    right: i32,
    ascent: i32,
    descent: i32,
}

// Clip before converting to X11's signed coordinates and unsigned extents.
fn input_rectangle(bounds: Rect, x: i64, y: i64, w: i64, h: i64) -> Option<Rectangle> {
    let right = (x + w).min(i64::from(bounds.w));
    let bottom = (y + h).min(i64::from(bounds.h));
    let left = x.max(0);
    let top = y.max(0);
    if right <= left || bottom <= top || left > i64::from(i16::MAX) || top > i64::from(i16::MAX) {
        return None;
    }
    Some(Rectangle {
        x: left as i16,
        y: top as i16,
        width: (right - left) as u16,
        height: (bottom - top) as u16,
    })
}

fn drawing_position(bounds: Rect, x: f32, y: f32) -> Option<(i16, i16)> {
    if !x.is_finite() || !y.is_finite() || bounds.w <= 0 || bounds.h <= 0 {
        return None;
    }
    let max_x = (bounds.w - 1).min(i32::from(i16::MAX)) as f32;
    let max_y = (bounds.h - 1).min(i32::from(i16::MAX)) as f32;
    Some((x.clamp(0., max_x) as i16, y.clamp(0., max_y) as i16))
}

pub struct LinuxOverlay {
    conn: RustConnection,
    root: u32,
    window: u32,
    colormap: u32,
    depth: u8,
    argb: bool,
    gc: u32,
    fallback: Option<ShapeFallback>,
    back_pixmap: u32,
    font: u32,
    text_bounds: HashMap<String, TextBounds>,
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
            return Err("X11 SHAPE extension is required for click-through input".into());
        }
        let screen = &conn.setup().roots[index];
        let root = screen.root;
        let bounds = Rect {
            x: 0,
            y: 0,
            w: screen.width_in_pixels as i32,
            h: screen.height_in_pixels as i32,
        };
        // Depth alone does not imply alpha. Confirm the visual's Render format.
        let formats = if conn
            .extension_information(render::X11_EXTENSION_NAME)?
            .is_some()
        {
            Some(conn.render_query_pict_formats()?.reply()?)
        } else {
            None
        };
        let argb_visual = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| &d.visuals)
            .find(|v| {
                v.class == VisualClass::TRUE_COLOR
                    && v.red_mask == 0x00ff0000
                    && v.green_mask == 0x0000ff00
                    && v.blue_mask == 0x000000ff
                    && formats.as_ref().is_some_and(|formats| {
                        formats
                            .screens
                            .get(index)
                            .into_iter()
                            .flat_map(|s| &s.depths)
                            .flat_map(|d| &d.visuals)
                            .any(|pv| {
                                pv.visual == v.visual_id
                                    && formats.formats.iter().any(|f| {
                                        f.id == pv.format
                                            && f.depth == 32
                                            && f.type_ == render::PictType::DIRECT
                                            && f.direct.alpha_shift == 24
                                            && f.direct.alpha_mask == 255
                                    })
                            })
                    })
            });
        let argb = argb_visual.is_some();
        let visual = argb_visual
            .or_else(|| {
                screen
                    .allowed_depths
                    .iter()
                    .flat_map(|d| &d.visuals)
                    .find(|v| {
                        v.visual_id == screen.root_visual && v.class == VisualClass::TRUE_COLOR
                    })
            })
            .ok_or("A TrueColor X11 visual is required")?;
        let depth = if argb { 32 } else { screen.root_depth };
        if argb {
            let selection = conn
                .intern_atom(false, format!("_NET_WM_CM_S{index}").as_bytes())?
                .reply()?
                .atom;
            if conn.get_selection_owner(selection)?.reply()?.owner == x11rb::NONE {
                return Err("ARGB overlay requires a running X11 compositing manager".into());
            }
        }
        let (red_mask, green_mask, blue_mask) =
            (visual.red_mask, visual.green_mask, visual.blue_mask);
        let window = conn.generate_id()?;
        let colormap = conn.generate_id()?;
        let gc = conn.generate_id()?;
        let back_pixmap = conn.generate_id()?;
        let font = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, colormap, root, visual.visual_id)?
            .check()?;
        conn.open_font(font, b"fixed")?.check()?;
        conn.create_window(
            depth,
            window,
            root,
            0,
            0,
            bounds.w as u16,
            bounds.h as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            visual.visual_id,
            &CreateWindowAux::new()
                .override_redirect(1)
                .border_pixel(0)
                .background_pixel(0)
                .colormap(colormap)
                .event_mask(EventMask::BUTTON_PRESS | EventMask::EXPOSURE),
        )?
        .check()?;
        conn.create_gc(
            gc,
            window,
            &CreateGCAux::new()
                .font(font)
                .foreground(0)
                .graphics_exposures(0),
        )?
        .check()?;
        conn.create_pixmap(depth, back_pixmap, window, bounds.w as u16, bounds.h as u16)?
            .check()?;
        let frame = [Rectangle {
            x: 0,
            y: 0,
            width: bounds.w as u16,
            height: bounds.h as u16,
        }];
        conn.poly_fill_rectangle(back_pixmap, gc, &frame)?;
        let fallback = if !argb {
            let pixmap = conn.generate_id()?;
            let mask_gc = conn.generate_id()?;
            conn.create_pixmap(1, pixmap, root, bounds.w as u16, bounds.h as u16)?
                .check()?;
            conn.create_gc(
                mask_gc,
                pixmap,
                &CreateGCAux::new().font(font).foreground(0).background(0),
            )?
            .check()?;
            conn.poly_fill_rectangle(pixmap, mask_gc, &frame)?;
            conn.shape_mask(shape::SO::SET, shape::SK::BOUNDING, window, 0, 0, pixmap)?;
            // Supply pixels newly exposed by a fallback shape change.
            conn.change_window_attributes(
                window,
                &ChangeWindowAttributesAux::new().background_pixmap(back_pixmap),
            )?;
            Some(ShapeFallback {
                pixmap,
                gc: mask_gc,
            })
        } else {
            None
        };
        conn.shape_rectangles(
            shape::SO::SET,
            shape::SK::INPUT,
            ClipOrdering::UNSORTED,
            window,
            0,
            0,
            &[],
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
            colormap,
            depth,
            argb,
            gc,
            fallback,
            back_pixmap,
            font,
            text_bounds: HashMap::new(),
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
        if self.argb {
            return 0xff000000 | (rgb & 0x00ffffff);
        }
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
    fn draw(&mut self, x: f32, y: f32, text: &str, color: u32) -> Result<Option<Rectangle>> {
        let Some((x, y)) = drawing_position(self.bounds, x, y) else {
            return Ok(None);
        };
        let metrics = if let Some(metrics) = self.text_bounds.get(text) {
            *metrics
        } else {
            let chars: Vec<_> = text
                .bytes()
                .map(|byte2| Char2b { byte1: 0, byte2 })
                .collect();
            let extents = self.conn.query_text_extents(self.font, &chars)?.reply()?;
            let metrics = TextBounds {
                left: extents.overall_left,
                right: extents.overall_right,
                ascent: i32::from(extents.overall_ascent),
                descent: i32::from(extents.overall_descent),
            };
            self.text_bounds.insert(text.to_owned(), metrics);
            metrics
        };
        self.conn
            .change_gc(self.gc, &ChangeGCAux::new().foreground(self.pixel(color)))?;
        let mut item = vec![text.len() as u8, 0];
        item.extend_from_slice(text.as_bytes());
        if let Some(mask) = &self.fallback {
            self.conn.poly_text8(mask.pixmap, mask.gc, x, y, &item)?;
        }
        self.conn
            .poly_text8(self.back_pixmap, self.gc, x, y, &item)?;
        Ok(input_rectangle(
            self.bounds,
            i64::from(x) + i64::from(metrics.left),
            i64::from(y) - i64::from(metrics.ascent),
            i64::from(metrics.right - metrics.left),
            i64::from(metrics.ascent + metrics.descent),
        ))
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
            self.conn.free_pixmap(self.back_pixmap)?;
            self.back_pixmap = self.conn.generate_id()?;
            // Root geometry can be depth 24 even when the overlay is ARGB32.
            self.conn.create_pixmap(
                self.depth,
                self.back_pixmap,
                self.window,
                g.width,
                g.height,
            )?;
            if let Some(mask) = &mut self.fallback {
                self.conn.free_pixmap(mask.pixmap)?;
                mask.pixmap = self.conn.generate_id()?;
                self.conn
                    .create_pixmap(1, mask.pixmap, self.root, g.width, g.height)?;
                self.conn.change_window_attributes(
                    self.window,
                    &ChangeWindowAttributesAux::new().background_pixmap(self.back_pixmap),
                )?;
            }
        }
        let frame = [Rectangle {
            x: 0,
            y: 0,
            width: self.bounds.w as u16,
            height: self.bounds.h as u16,
        }];
        // GXcopy writes zero alpha as well as zero RGB across the entire frame.
        self.conn
            .change_gc(self.gc, &ChangeGCAux::new().foreground(0))?;
        self.conn
            .poly_fill_rectangle(self.back_pixmap, self.gc, &frame)?;
        if let Some(mask) = &self.fallback {
            self.conn
                .change_gc(mask.gc, &ChangeGCAux::new().foreground(0))?;
            self.conn
                .poly_fill_rectangle(mask.pixmap, mask.gc, &frame)?;
            self.conn
                .change_gc(mask.gc, &ChangeGCAux::new().foreground(1))?;
        }
        let mut input = Vec::with_capacity(world.fish.len() + world.food.len() + world.pools.len());
        for f in world.fish.iter().filter(|f| !f.dormant) {
            let s = world.species.iter().find(|s| s.id == f.species_id).unwrap();
            if let Some(rect) = self.draw(f.screen_x, f.screen_y, physics::sprite(f, s), s.color)? {
                input.push(rect);
            }
        }
        for (i, p) in world.food.iter().enumerate() {
            if let Some(rect) = self.draw(p.x, p.y, [".", "o", "*"][i % 3], 0xffffff)? {
                input.push(rect);
            }
        }
        // Exclude the root Desktop, which would intercept every desktop click.
        for pool in world
            .pools
            .iter()
            .filter(|p| p.window_id != 0 && !p.is_minimized)
        {
            let r = pool.bounds;
            if let Some(rect) = input_rectangle(
                self.bounds,
                i64::from(r.x),
                i64::from(r.y),
                i64::from(r.w),
                i64::from(r.h),
            ) {
                input.push(rect);
            }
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
        if let Some(mask) = &self.fallback {
            self.conn.shape_mask(
                shape::SO::SET,
                shape::SK::BOUNDING,
                self.window,
                0,
                0,
                mask.pixmap,
            )?;
        }
        self.conn.shape_rectangles(
            shape::SO::SET,
            shape::SK::INPUT,
            ClipOrdering::UNSORTED,
            self.window,
            0,
            0,
            &input,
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
        if let Some(mask) = &self.fallback {
            let _ = self.conn.free_gc(mask.gc);
            let _ = self.conn.free_pixmap(mask.pixmap);
        }
        let _ = self.conn.free_pixmap(self.back_pixmap);
        let _ = self.conn.close_font(self.font);
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.free_colormap(self.colormap);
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
    fn drawing_coordinates_are_finite_and_in_range() {
        let screen = Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        assert_eq!(drawing_position(screen, -100., -1.), Some((0, 0)));
        assert_eq!(drawing_position(screen, 1920., 1080.), Some((1919, 1079)));
        assert_eq!(
            drawing_position(screen, f32::MAX, f32::MAX),
            Some((1919, 1079))
        );
        assert_eq!(drawing_position(screen, f32::NAN, 0.), None);
        assert_eq!(drawing_position(screen, 0., f32::INFINITY), None);
        let large = Rect {
            w: 65535,
            h: 65535,
            ..screen
        };
        assert_eq!(
            drawing_position(large, 50000., 50000.),
            Some((i16::MAX, i16::MAX))
        );
    }

    #[test]
    fn input_rectangles_clip_to_screen_without_wrapping() {
        let screen = Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let rect = |bounds, x, y, w, h| {
            input_rectangle(bounds, x, y, w, h).map(|r| (r.x, r.y, r.width, r.height))
        };
        assert_eq!(rect(screen, -10, -20, 30, 40), Some((0, 0, 20, 20)));
        assert_eq!(rect(screen, 1910, 1070, 50, 50), Some((1910, 1070, 10, 10)));
        assert_eq!(rect(screen, 1920, 1080, 10, 10), None);
        assert_eq!(rect(screen, -100, -100, 10, 10), None);
        assert_eq!(rect(screen, 0, 0, 0, 10), None);
        assert_eq!(
            rect(
                Rect {
                    w: 65535,
                    h: 65535,
                    ..screen
                },
                40000,
                0,
                10,
                10
            ),
            None
        );
    }

    #[test]
    #[ignore = "requires a live composited X11 display"]
    fn argb_frames_clear_old_pixels_without_bounding_shape() {
        let mut overlay = LinuxOverlay::new().unwrap();
        assert!(overlay.argb, "This regression test requires an ARGB visual");
        assert!(overlay.fallback.is_none());
        let mut world = World::new(
            serde_json::from_str(include_str!("../../assets/config.json")).unwrap(),
            serde_json::from_str(include_str!("../../assets/species.json")).unwrap(),
            "/tmp".into(),
            overlay.bounds,
        )
        .unwrap();
        for fish in &mut world.fish {
            fish.dormant = true;
        }
        world.fish[0].dormant = false;
        world.fish[0].screen_x = 50.;
        world.fish[0].screen_y = 50.;
        let expected = 0xff000000 | world.species[0].color;
        overlay.render(&world).unwrap();
        let pixels = |overlay: &LinuxOverlay| {
            let reply = overlay
                .conn
                .get_image(
                    ImageFormat::Z_PIXMAP,
                    overlay.back_pixmap,
                    40,
                    30,
                    80,
                    40,
                    u32::MAX,
                )
                .unwrap()
                .reply()
                .unwrap();
            assert_eq!(reply.depth, 32);
            reply
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| {
                    let bytes = [b[0], b[1], b[2], b[3]];
                    if overlay.conn.setup().image_byte_order == ImageOrder::LSB_FIRST {
                        u32::from_le_bytes(bytes)
                    } else {
                        u32::from_be_bytes(bytes)
                    }
                })
                .collect::<Vec<_>>()
        };
        let first = pixels(&overlay);
        assert!(first.contains(&expected));
        assert!(first.iter().all(|&p| p == 0 || p == expected));
        world.fish[0].screen_x = 200.;
        overlay.render(&world).unwrap();
        assert!(
            pixels(&overlay).iter().all(|&p| p == 0),
            "Old sprite pixels must become fully transparent"
        );
        let shape = overlay
            .conn
            .shape_query_extents(overlay.window)
            .unwrap()
            .reply()
            .unwrap();
        assert!(
            !shape.bounding_shaped,
            "ARGB windows must never use ShapeBounding"
        );
        for fish in &mut world.fish {
            fish.dormant = true;
        }
        overlay.render(&world).unwrap();
        let input = overlay
            .conn
            .shape_get_rectangles(overlay.window, shape::SK::INPUT)
            .unwrap()
            .reply()
            .unwrap();
        assert!(
            input.rectangles.is_empty(),
            "The root pool must not block desktop clicks"
        );
        overlay.input().unwrap();
    }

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
