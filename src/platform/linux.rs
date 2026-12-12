use super::*;
use crate::core::config::{AllowedAppClass, WindowMode};
use crate::core::sprite::{head_glyph, mirrored_glyph, visual_heading, wave_anchor_offset};
#[cfg(test)]
use crate::core::sprite::{rotated_offset, MAX_VISUAL_SLOPE};
use crate::core::types::{Fish, Species};
use crate::core::usage;
use crate::core::world::{
    intersection, ScreenWindow, MAX_CONTAINER_DEPTH, RECENT_COLLECTION, STARRED_COLLECTION,
};
use crate::platform::AppWindowInfo;
use notify::{
    event::{AccessKind, AccessMode},
    EventKind, RecommendedWatcher, RecursiveMode, Watcher,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    process::Command,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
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

struct RenderBatch {
    glyphset: u32,
    dst_picture: u32,
    argb_format: u32,
    raster_pixmap: u32,
    raster_gc: u32,
    uploaded: [bool; 128],
    uploaded_procedural: HashSet<u32>,
    sources: HashMap<u32, u32>,
    queued: Vec<(u32, i16, i16, u32)>,
    commands: Vec<u8>,
}

struct GlyphRaster {
    width: u16,
    height: u16,
    data: Vec<u8>,
}

#[derive(Clone, Copy)]
struct PlacedGlyph {
    x: i16,
    y: i16,
    glyph_id: u32,
    color: u32,
    rect: Rect,
}

#[derive(Clone, Copy)]
struct TextBounds {
    left: i32,
    right: i32,
    ascent: i32,
    descent: i32,
}

fn rect_union(a: Rect, b: Rect) -> Rect {
    let right = (a.x + a.w).max(b.x + b.w);
    let bottom = (a.y + a.h).max(b.y + b.h);
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect {
        x,
        y,
        w: right - x,
        h: bottom - y,
    }
}

fn workarea_rect(values: &[u32], workspace: usize, screen: Rect) -> Rect {
    let offset = workspace.saturating_mul(4);
    let Some(chunk) = values.get(offset..offset.saturating_add(4)) else {
        return screen;
    };
    let candidate = Rect {
        x: chunk[0] as i32,
        y: chunk[1] as i32,
        w: chunk[2].min(i32::MAX as u32) as i32,
        h: chunk[3].min(i32::MAX as u32) as i32,
    };
    intersection(candidate, screen).unwrap_or(screen)
}

fn strut_rects(values: &[u32], screen: Rect) -> Vec<Rect> {
    if values.len() < 12 {
        return Vec::new();
    }
    let [left, right, top, bottom] =
        [values[0], values[1], values[2], values[3]].map(|n| n.min(i32::MAX as u32) as i32);
    let end_x = screen.x + screen.w;
    let end_y = screen.y + screen.h;
    let candidates = [
        Rect {
            x: screen.x,
            y: values[4] as i32,
            w: left,
            h: (values[5] as i32)
                .saturating_sub(values[4] as i32)
                .saturating_add(1),
        },
        Rect {
            x: end_x - right,
            y: values[6] as i32,
            w: right,
            h: (values[7] as i32)
                .saturating_sub(values[6] as i32)
                .saturating_add(1),
        },
        Rect {
            x: values[8] as i32,
            y: screen.y,
            w: (values[9] as i32)
                .saturating_sub(values[8] as i32)
                .saturating_add(1),
            h: top,
        },
        Rect {
            x: values[10] as i32,
            y: end_y - bottom,
            w: (values[11] as i32)
                .saturating_sub(values[10] as i32)
                .saturating_add(1),
            h: bottom,
        },
    ];
    candidates
        .into_iter()
        .filter_map(|r| intersection(r, screen))
        .collect()
}

fn largest_unblocked_rect(work: Rect, blockers: &[Rect]) -> Rect {
    let mut free = vec![work];
    for &blocker in blockers {
        let mut next = Vec::new();
        for rect in free {
            if let Some(hit) = intersection(rect, blocker) {
                let right = rect.x + rect.w;
                let bottom = rect.y + rect.h;
                next.extend(
                    [
                        Rect {
                            x: rect.x,
                            y: rect.y,
                            w: rect.w,
                            h: hit.y - rect.y,
                        },
                        Rect {
                            x: rect.x,
                            y: hit.y + hit.h,
                            w: rect.w,
                            h: bottom - hit.y - hit.h,
                        },
                        Rect {
                            x: rect.x,
                            y: hit.y,
                            w: hit.x - rect.x,
                            h: hit.h,
                        },
                        Rect {
                            x: hit.x + hit.w,
                            y: hit.y,
                            w: right - hit.x - hit.w,
                            h: hit.h,
                        },
                    ]
                    .into_iter()
                    .filter(|r| r.w > 0 && r.h > 0),
                );
            } else {
                next.push(rect);
            }
        }
        free = next;
    }
    free.into_iter()
        .max_by_key(|r| i64::from(r.w) * i64::from(r.h))
        .unwrap_or(work)
}

fn padded_dirty(screen: Rect, rect: Rect) -> Option<Rect> {
    intersection(
        screen,
        Rect {
            x: rect.x - 4,
            y: rect.y - 4,
            w: rect.w + 8,
            h: rect.h + 8,
        },
    )
}

fn merge_dirty(rects: &mut Vec<Rect>) {
    let mut index = 0;
    while index < rects.len() {
        let mut next = index + 1;
        while next < rects.len() {
            let a = rects[index];
            let b = rects[next];
            if a.x <= b.x + b.w && b.x <= a.x + a.w && a.y <= b.y + b.h && b.y <= a.y + a.h {
                rects[index] = rect_union(a, b);
                rects.swap_remove(next);
                next = index + 1;
            } else {
                next += 1;
            }
        }
        index += 1;
    }
}

fn scale_bucket(scale: f32) -> u8 {
    if scale < 0.875 {
        0
    } else if scale < 1.2 {
        1
    } else {
        2
    }
}

fn bucket_scale(bucket: u8) -> f32 {
    [0.75, 1., 1.45][bucket as usize]
}

fn procedural_glyph_id(glyph: char, bucket: u8) -> u32 {
    0x110000 + (u32::from(bucket) << 21) + glyph as u32
}

fn procedural_ink(glyph: char, x: f32, y: f32) -> bool {
    let near = |value: f32, target: f32, width: f32| (value - target).abs() < width;
    if (0x2800..=0x28ff).contains(&(glyph as u32)) {
        let bits = glyph as u32 - 0x2800;
        for (bit, cx, cy) in [
            (0, -0.45, -0.72),
            (1, -0.45, -0.24),
            (2, -0.45, 0.24),
            (6, -0.45, 0.72),
            (3, 0.45, -0.72),
            (4, 0.45, -0.24),
            (5, 0.45, 0.24),
            (7, 0.45, 0.72),
        ] {
            if bits & (1 << bit) != 0 && (x - cx).powi(2) + (y - cy).powi(2) < 0.07 {
                return true;
            }
        }
        return false;
    }
    match glyph {
        '◢' => x + y > -0.25 && x < 0.85 && y < 0.85,
        '◣' => -x + y > -0.25 && x > -0.85 && y < 0.85,
        '◥' => x - y > -0.25 && x < 0.85 && y > -0.85,
        '◤' => -x - y > -0.25 && x > -0.85 && y > -0.85,
        '◈' => (x.abs() + y.abs() < 0.95) && (x.abs() + y.abs() > 0.35),
        '▶' => x > -0.8 && x < 0.85 - y.abs() * 1.6,
        '◀' => x < 0.8 && x > -0.85 + y.abs() * 1.6,
        '❯' | '>' => near(x, 0.6 - y.abs() * 1.15, 0.19),
        '❮' | '<' => near(x, -0.6 + y.abs() * 1.15, 0.19),
        '≈' => {
            near(y, -0.34 + (x * 5.).sin() * 0.15, 0.15)
                || near(y, 0.34 + (x * 5.).sin() * 0.15, 0.15)
        }
        '•' | '*' => x * x + y * y < 0.33,
        '·' | '.' => x * x + y * y < 0.12,
        '°' => {
            let r = x * x + y * y;
            r > 0.14 && r < 0.35
        }
        '▰' => x.abs() < 0.85 && y.abs() < 0.55,
        '-' => y.abs() < 0.14,
        '=' => near(y, -0.28, 0.13) || near(y, 0.28, 0.13),
        '/' => (x + y).abs() < 0.18,
        '\\' => (x - y).abs() < 0.18,
        '(' => (x + 0.35 + 0.25 * y * y).abs() < 0.16,
        ')' => (x - 0.35 - 0.25 * y * y).abs() < 0.16,
        _ => x.abs() < 0.6 && y.abs() < 0.6,
    }
}

fn make_glyph_raster(glyph: char, bucket: u8) -> GlyphRaster {
    let side = (12. * bucket_scale(bucket)).round() as u16;
    let stride = usize::from(side).div_ceil(4) * 4;
    let mut data = vec![0; stride * usize::from(side)];
    for py in 0..usize::from(side) {
        for px in 0..usize::from(side) {
            let mut coverage = 0_u16;
            for sy in 0..3 {
                for sx in 0..3 {
                    let x = ((px as f32 + (sx as f32 + 0.5) / 3.) / side as f32) * 2. - 1.;
                    let y = ((py as f32 + (sy as f32 + 0.5) / 3.) / side as f32) * 2. - 1.;
                    coverage += u16::from(procedural_ink(glyph, x, y));
                }
            }
            data[py * stride + px] = (coverage * 255 / 9) as u8;
        }
    }
    GlyphRaster {
        width: side,
        height: side,
        data,
    }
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

fn observes_feeding_click(button: u32) -> bool {
    button == 1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StackedClient {
    window: u32,
    frame: u32,
}

fn merge_stacking(ewmh: &[u32], tree: &[StackedClient]) -> Vec<StackedClient> {
    if ewmh.is_empty() {
        return tree.to_vec();
    }
    let mut result: Vec<_> = ewmh
        .iter()
        .filter_map(|id| tree.iter().find(|c| c.window == *id).copied())
        .collect();
    // Preserve EWMH order, inserting unlisted panels/popups at their root-tree level.
    for (index, &candidate) in tree.iter().enumerate() {
        if result.iter().any(|c| c.window == candidate.window) {
            continue;
        }
        let before = result
            .iter()
            .position(|c| {
                tree.iter()
                    .position(|t| t.window == c.window)
                    .is_some_and(|i| i > index)
            })
            .unwrap_or(result.len());
        result.insert(before, candidate);
    }
    result
}

fn vanished_window(error: &(dyn std::error::Error + 'static)) -> bool {
    matches!(error.downcast_ref::<x11rb::errors::ReplyError>(), Some(x11rb::errors::ReplyError::X11Error(e))
        if e.error_kind == x11rb::protocol::ErrorKind::Window || e.error_kind == x11rb::protocol::ErrorKind::Drawable)
}

struct WindowAtoms {
    window_type: u32,
    normal: u32,
    desktop: u32,
    dock: u32,
    strut_partial: u32,
    workarea: u32,
    state: u32,
    hidden: u32,
    frame_extents: u32,
    workspace: u32,
    current_workspace: u32,
    wm_state: u32,
}

fn is_desktop_surface(
    has_desktop_type: bool,
    has_normal_type: bool,
    class: &[u8],
    title: &str,
) -> bool {
    if has_normal_type && is_file_manager(class) {
        return false;
    }
    if has_desktop_type {
        return true;
    }
    let ding_title = title
        .strip_prefix("@!")
        .and_then(|title| title.strip_suffix(";BDHF"))
        .and_then(|coordinates| coordinates.split_once(','))
        .is_some_and(|(x, y)| x.parse::<i32>().is_ok() && y.parse::<i32>().is_ok());
    ding_title
        || class_matches(
            class,
            &[
                "ding",
                "desktop-icons-ng",
                "xfdesktop",
                "nemo-desktop",
                "desktop_window",
            ],
        )
}

fn class_matches(class: &[u8], names: &[&str]) -> bool {
    class.split(|&b| b == 0).any(|part| {
        names
            .iter()
            .any(|name| part.eq_ignore_ascii_case(name.as_bytes()))
    })
}

fn is_file_manager(class: &[u8]) -> bool {
    class_matches(
        class,
        &[
            "thunar",
            "nautilus",
            "org.gnome.nautilus",
            "dolphin",
            "nemo",
            "pcmanfm",
            "caja",
        ],
    )
}

pub fn visible_applications() -> Result<Vec<AppWindowInfo>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let atom = |name: &[u8]| -> Result<u32> { Ok(conn.intern_atom(false, name)?.reply()?.atom) };
    let stacking = atom(b"_NET_CLIENT_LIST_STACKING")?;
    let state_atom = atom(b"_NET_WM_STATE")?;
    let hidden = atom(b"_NET_WM_STATE_HIDDEN")?;
    let type_atom = atom(b"_NET_WM_WINDOW_TYPE")?;
    let desktop = atom(b"_NET_WM_WINDOW_TYPE_DESKTOP")?;
    let dock = atom(b"_NET_WM_WINDOW_TYPE_DOCK")?;
    let name_atom = atom(b"_NET_WM_NAME")?;
    let clients = conn
        .get_property(false, root, stacking, AtomEnum::WINDOW, 0, u32::MAX)?
        .reply()?;
    let mut found = BTreeMap::<String, AppWindowInfo>::new();
    for id in clients.value32().into_iter().flatten() {
        let Some(attrs) = conn
            .get_window_attributes(id)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
        else {
            continue;
        };
        if attrs.map_state != MapState::VIEWABLE || attrs.class != WindowClass::INPUT_OUTPUT {
            continue;
        }
        let property32 = |property| -> Vec<u32> {
            conn.get_property(false, id, property, AtomEnum::ATOM, 0, 64)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .and_then(|reply| reply.value32().map(Iterator::collect))
                .unwrap_or_default()
        };
        if property32(state_atom).contains(&hidden)
            || property32(type_atom)
                .iter()
                .any(|kind| *kind == desktop || *kind == dock)
        {
            continue;
        }
        let class = conn
            .get_property(false, id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| {
                reply
                    .value
                    .split(|byte| *byte == 0)
                    .filter(|part| !part.is_empty())
                    .last()
                    .map(|part| String::from_utf8_lossy(part).into_owned())
            });
        let Some(class) = class else { continue };
        let mut title = conn
            .get_property(false, id, name_atom, AtomEnum::ANY, 0, 1024)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| String::from_utf8_lossy(&reply.value).into_owned())
            .unwrap_or_default();
        if title.is_empty() {
            title = conn
                .get_property(false, id, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 1024)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map(|reply| String::from_utf8_lossy(&reply.value).into_owned())
                .unwrap_or_default();
        }
        if title.trim().is_empty()
            || class.to_lowercase().contains("khoai-fish")
            || title.to_lowercase().contains("khoai-fish")
        {
            continue;
        }
        let label = format!("{class} - {}", title.trim());
        found
            .entry(class.to_lowercase())
            .or_insert(AppWindowInfo { class, label });
    }
    Ok(found.into_values().collect())
}

fn home_from_title(title: &str, home: &Path) -> bool {
    let name = title
        .trim()
        .split_once(" - ")
        .or_else(|| title.trim().split_once(" \u{2014} "))
        .map(|(name, _)| name)
        .unwrap_or(title.trim());
    name.eq_ignore_ascii_case("Home")
        || home
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|user| name.eq_ignore_ascii_case(user))
}

fn folder_from_title(title: &str, desktop: &Path, directories: &[PathBuf]) -> Option<PathBuf> {
    let title = title.trim();
    let matches = |name: &str| {
        title == name
            || title.starts_with(&format!("{name} - "))
            || title.starts_with(&format!("{name} \u{2014} "))
    };
    let root = desktop.to_path_buf();
    if let Some(path) = directories
        .iter()
        .chain(std::iter::once(&root))
        .filter(|p| matches(&p.to_string_lossy()))
        .max_by_key(|p| p.as_os_str().len())
    {
        return Some(path.clone());
    }
    let mut candidates = directories
        .iter()
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(matches));
    let first = candidates.next();
    if first.is_some() && candidates.next().is_none() {
        return first.cloned();
    }
    let name = title
        .split_once(" - ")
        .or_else(|| title.split_once(" \u{2014} "))
        .map(|(name, _)| name)
        .unwrap_or(title);
    if name.eq_ignore_ascii_case("Desktop") {
        return Some(root);
    }
    let candidate = PathBuf::from(name);
    if candidate.is_absolute() && candidate.is_dir() {
        return candidate.canonicalize().ok();
    }
    if let Some(home) = desktop.parent() {
        let candidate = home.join(name);
        if candidate.is_dir() {
            return candidate.canonicalize().ok();
        }
    }
    None
}

fn nautilus_collection_from_title(title: &str) -> Option<PathBuf> {
    let name = title
        .trim()
        .split_once(" - ")
        .or_else(|| title.trim().split_once(" \u{2014} "))
        .map(|(name, _)| name)
        .unwrap_or(title.trim());
    if name.eq_ignore_ascii_case("Starred") {
        Some(STARRED_COLLECTION.into())
    } else if name.eq_ignore_ascii_case("Recent") {
        Some(RECENT_COLLECTION.into())
    } else {
        None
    }
}

const WAYLAND_ERROR: &str = "Wayland/XWayland is not supported: native Wayland application windows are invisible to X11 window tracking, so aquarium occlusion cannot be enforced. Start khoai-fish in a full X11/Xorg desktop session. No overlay was created.";

fn wayland_session(session_type: Option<&str>, has_wayland_display: bool) -> bool {
    match session_type {
        Some(kind) if kind.eq_ignore_ascii_case("wayland") => true,
        Some(kind) if kind.eq_ignore_ascii_case("x11") => false,
        _ => has_wayland_display,
    }
}

pub struct LinuxOverlay {
    conn: RustConnection,
    root: u32,
    window: u32,
    colormap: u32,
    depth: u8,
    argb: bool,
    gc: u32,
    transfer_gc: u32,
    debug_windows: bool,
    paused: bool,
    debug_lines: RefCell<HashMap<u32, String>>,
    debug_stack: Option<String>,
    debug_portals: Option<String>,
    fallback: Option<ShapeFallback>,
    render_batch: Option<RenderBatch>,
    back_pixmap: u32,
    font: u32,
    glyph_bounds: [Option<TextBounds>; 128],
    char_advance_px: f32,
    glyph_rasters: HashMap<u32, GlyphRaster>,
    raster_rect_scratch: Vec<Rectangle>,
    clip_scratch: Vec<Rectangle>,
    prev_dirty_rects: Vec<Rect>,
    curr_dirty_rects: Vec<Rect>,
    copy_dirty_rects: Vec<Rect>,
    last_window_scan: Option<Instant>,
    window_dirty: bool,
    resize_pending: bool,
    bounds: Rect,
    desktop_work_rect: Rect,
    client_atom: u32,
    client_list_atom: u32,
    name_atom: u32,
    active_atom: u32,
    window_atoms: WindowAtoms,
    stacking: Vec<ScreenWindow>,
    known_paths: Vec<PathBuf>,
    directories: Vec<PathBuf>,
    files: Vec<PathBuf>,
    virtual_home: Option<PathBuf>,
    allowed_app_classes: Vec<AllowedAppClass>,
    red_mask: u32,
    green_mask: u32,
    blue_mask: u32,
}
impl LinuxOverlay {
    pub fn new() -> Result<Self> {
        let session = std::env::var("XDG_SESSION_TYPE").ok();
        let has_wayland_display =
            std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        if wayland_session(session.as_deref(), has_wayland_display) {
            return Err(WAYLAND_ERROR.into());
        }
        let (conn, index) = x11rb::connect(None)?;
        // Also detect XWayland when session environment variables are absent or stale.
        if conn.query_extension(b"XWAYLAND")?.reply()?.present {
            return Err(WAYLAND_ERROR.into());
        }
        Self::from_connection(conn, index)
    }

    fn from_connection(conn: RustConnection, index: usize) -> Result<Self> {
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
        let (formats, render_batch_supported) = if conn
            .extension_information(render::X11_EXTENSION_NAME)?
            .is_some()
        {
            let version = conn.render_query_version(0, 11)?.reply()?;
            (
                Some(conn.render_query_pict_formats()?.reply()?),
                version.major_version > 0 || version.minor_version >= 10,
            )
        } else {
            (None, false)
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
        let transfer_gc = conn.generate_id()?;
        let back_pixmap = conn.generate_id()?;
        let font = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, colormap, root, visual.visual_id)?
            .check()?;
        conn.open_font(font, b"fixed")?.check()?;
        let char_advance_px = conn
            .query_font(font)?
            .reply()?
            .max_bounds
            .character_width
            .unsigned_abs()
            .max(1) as f32;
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
                .event_mask(EventMask::EXPOSURE),
        )?
        .check()?;
        conn.create_gc(
            gc,
            window,
            &CreateGCAux::new()
                .font(font)
                .function(GX::COPY)
                .plane_mask(u32::MAX)
                .foreground(0)
                .graphics_exposures(0),
        )?
        .check()?;
        conn.create_gc(
            transfer_gc,
            window,
            &CreateGCAux::new()
                .function(GX::COPY)
                .plane_mask(u32::MAX)
                .foreground(0)
                .graphics_exposures(0),
        )?
        .check()?;
        conn.create_pixmap(depth, back_pixmap, window, bounds.w as u16, bounds.h as u16)?
            .check()?;
        let render_batch = if argb && render_batch_supported {
            let formats = formats.as_ref().unwrap();
            let argb_format = formats.screens[index]
                .depths
                .iter()
                .flat_map(|depth| &depth.visuals)
                .find(|entry| entry.visual == visual.visual_id)
                .map(|entry| entry.format)
                .ok_or("Missing ARGB XRender format")?;
            let a8 = formats.formats.iter().find(|format| {
                format.depth == 8
                    && format.type_ == render::PictType::DIRECT
                    && format.direct.alpha_mask == 255
                    && format.direct.red_mask == 0
                    && format.direct.green_mask == 0
                    && format.direct.blue_mask == 0
            });
            if let Some(a8) = a8 {
                let glyphset = conn.generate_id()?;
                let dst_picture = conn.generate_id()?;
                let raster_pixmap = conn.generate_id()?;
                let raster_gc = conn.generate_id()?;
                conn.render_create_glyph_set(glyphset, a8.id)?.check()?;
                conn.render_create_picture(
                    dst_picture,
                    back_pixmap,
                    argb_format,
                    &render::CreatePictureAux::new(),
                )?
                .check()?;
                conn.create_pixmap(depth, raster_pixmap, window, 64, 64)?
                    .check()?;
                conn.create_gc(
                    raster_gc,
                    raster_pixmap,
                    &CreateGCAux::new()
                        .font(font)
                        .function(GX::COPY)
                        .plane_mask(u32::MAX)
                        .foreground(u32::MAX),
                )?
                .check()?;
                Some(RenderBatch {
                    glyphset,
                    dst_picture,
                    argb_format,
                    raster_pixmap,
                    raster_gc,
                    uploaded: [false; 128],
                    uploaded_procedural: HashSet::new(),
                    sources: HashMap::new(),
                    queued: Vec::new(),
                    commands: Vec::new(),
                })
            } else {
                None
            }
        } else {
            None
        };
        let frame = [Rectangle {
            x: 0,
            y: 0,
            width: bounds.w as u16,
            height: bounds.h as u16,
        }];
        conn.poly_fill_rectangle(back_pixmap, transfer_gc, &frame)?;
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
        )?
        .check()?;
        conn.map_window(window)?;
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(
                EventMask::SUBSTRUCTURE_NOTIFY
                    | EventMask::PROPERTY_CHANGE
                    | EventMask::STRUCTURE_NOTIFY,
            ),
        )?;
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
        let window_atoms = WindowAtoms {
            window_type: atom(b"_NET_WM_WINDOW_TYPE")?,
            normal: atom(b"_NET_WM_WINDOW_TYPE_NORMAL")?,
            desktop: atom(b"_NET_WM_WINDOW_TYPE_DESKTOP")?,
            dock: atom(b"_NET_WM_WINDOW_TYPE_DOCK")?,
            strut_partial: atom(b"_NET_WM_STRUT_PARTIAL")?,
            workarea: atom(b"_NET_WORKAREA")?,
            state: atom(b"_NET_WM_STATE")?,
            hidden: atom(b"_NET_WM_STATE_HIDDEN")?,
            frame_extents: atom(b"_NET_FRAME_EXTENTS")?,
            workspace: atom(b"_NET_WM_DESKTOP")?,
            current_workspace: atom(b"_NET_CURRENT_DESKTOP")?,
            wm_state: atom(b"WM_STATE")?,
        };
        conn.flush()?;
        Ok(Self {
            conn,
            root,
            window,
            colormap,
            depth,
            argb,
            gc,
            transfer_gc,
            debug_windows: false,
            paused: false,
            debug_lines: RefCell::new(HashMap::new()),
            debug_stack: None,
            debug_portals: None,
            fallback,
            render_batch,
            back_pixmap,
            font,
            glyph_bounds: [None; 128],
            char_advance_px,
            glyph_rasters: HashMap::new(),
            raster_rect_scratch: Vec::new(),
            clip_scratch: Vec::new(),
            prev_dirty_rects: Vec::new(),
            curr_dirty_rects: Vec::new(),
            copy_dirty_rects: Vec::new(),
            last_window_scan: None,
            window_dirty: true,
            resize_pending: false,
            bounds,
            desktop_work_rect: bounds,
            client_atom,
            client_list_atom,
            name_atom,
            active_atom,
            window_atoms,
            stacking: Vec::new(),
            known_paths: Vec::new(),
            directories: Vec::new(),
            files: Vec::new(),
            virtual_home: None,
            allowed_app_classes: Vec::new(),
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
    fn text_bounds(&mut self, glyph: u8) -> Result<TextBounds> {
        if let Some(metrics) = self.glyph_bounds[glyph as usize] {
            return Ok(metrics);
        }
        let extents = self
            .conn
            .query_text_extents(
                self.font,
                &[Char2b {
                    byte1: 0,
                    byte2: glyph,
                }],
            )?
            .reply()?;
        let metrics = TextBounds {
            left: extents.overall_left,
            right: extents.overall_right,
            ascent: i32::from(extents.overall_ascent),
            descent: i32::from(extents.overall_descent),
        };
        self.glyph_bounds[glyph as usize] = Some(metrics);
        Ok(metrics)
    }

    fn glyph_placement(&mut self, x: f32, y: f32, glyph: u8) -> Result<Option<(i16, i16, Rect)>> {
        let Some((x, y)) = drawing_position(self.bounds, x, y) else {
            return Ok(None);
        };
        let metrics = self.text_bounds(glyph)?;
        Ok(Some((
            x,
            y,
            Rect {
                x: i32::from(x) + metrics.left,
                y: i32::from(y) - metrics.ascent,
                w: metrics.right - metrics.left,
                h: metrics.ascent + metrics.descent,
            },
        )))
    }

    fn procedural_placement(
        &mut self,
        x: f32,
        y: f32,
        glyph: char,
        bucket: u8,
        color: u32,
    ) -> Option<PlacedGlyph> {
        let (x, y) = drawing_position(self.bounds, x, y)?;
        let glyph_id = procedural_glyph_id(glyph, bucket);
        let raster = self
            .glyph_rasters
            .entry(glyph_id)
            .or_insert_with(|| make_glyph_raster(glyph, bucket));
        Some(PlacedGlyph {
            x,
            y,
            glyph_id,
            color,
            rect: Rect {
                x: i32::from(x) - i32::from(raster.width / 2),
                y: i32::from(y) - i32::from(raster.height / 2),
                w: i32::from(raster.width),
                h: i32::from(raster.height),
            },
        })
    }

    fn fish_layout(
        &mut self,
        fish: &Fish,
        species: &Species,
    ) -> Option<([Option<PlacedGlyph>; 36], usize, Rect)> {
        let mut placed = [None; 36];
        let mut count = 0;
        let mut bounds = None;
        let heading = visual_heading(fish.vx, fish.vy, fish.facing_left);
        let bucket = scale_bucket(species.visual_scale);
        let scale = bucket_scale(bucket);
        let primary = if fish.flare_timer > 0. {
            species.flare_sprite.as_deref().unwrap_or(&species.sprite)
        } else {
            &species.sprite
        };
        let rows = std::iter::once((0_i8, primary, species.roles.as_str())).chain(
            species
                .extra_rows
                .iter()
                .map(|row| (row.offset, row.glyphs.as_str(), row.roles.as_str())),
        );
        for (row, glyphs, roles) in rows {
            let len = glyphs.chars().count();
            let head_index = (row == 0)
                .then(|| {
                    glyphs
                        .chars()
                        .enumerate()
                        .filter(|(_, glyph)| !glyph.is_whitespace())
                        .map(|(index, _)| index)
                        .last()
                })
                .flatten();
            for (index, glyph) in glyphs.chars().enumerate() {
                if glyph == ' ' || count == placed.len() {
                    continue;
                }
                let head = head_index == Some(index);
                let glyph = if head {
                    head_glyph(heading, fish.facing_left, glyph)
                } else {
                    mirrored_glyph(glyph, fish.facing_left)
                };
                let (mut dx, mut dy) = wave_anchor_offset(
                    index,
                    len,
                    self.char_advance_px * scale,
                    row as f32 * 10. * scale,
                    fish.visual_phase,
                    heading,
                );
                if head {
                    let nudge = self.char_advance_px * scale * 0.25;
                    dx += heading.0 * nudge;
                    dy += heading.1 * nudge;
                }
                let role = roles.as_bytes().get(index).copied().unwrap_or(b'B');
                let color = match role {
                    b'T' => species
                        .tail_rgba
                        .map(u32::from_be_bytes)
                        .map(|c| c.rotate_right(8))
                        .unwrap_or(0x98000000 | species.color),
                    b'A' => species
                        .accent_rgba
                        .map(u32::from_be_bytes)
                        .map(|c| c.rotate_right(8))
                        .unwrap_or(0xff000000 | species.accent_color.unwrap_or(species.color)),
                    b'E' => species
                        .head_rgba
                        .map(u32::from_be_bytes)
                        .map(|c| c.rotate_right(8))
                        .unwrap_or(0xff000000 | species.eye_color.unwrap_or(0xffffff)),
                    _ => species
                        .body_rgba
                        .map(u32::from_be_bytes)
                        .map(|c| c.rotate_right(8))
                        .unwrap_or(0xff000000 | species.color),
                };
                if let Some(item) = self.procedural_placement(
                    fish.screen_x + dx,
                    fish.screen_y + dy,
                    glyph,
                    bucket,
                    color,
                ) {
                    bounds =
                        Some(bounds.map_or(item.rect, |previous| rect_union(previous, item.rect)));
                    placed[count] = Some(item);
                    count += 1;
                }
            }
        }
        bounds.map(|bounds| (placed, count, bounds))
    }

    fn draw_procedural_layout(
        &mut self,
        placed: &[Option<PlacedGlyph>],
        count: usize,
        bounds: Rect,
        regions: &[Rect],
    ) -> Result<Option<Rect>> {
        let Some(drawn) = self.clip_sprite(bounds, regions) else {
            return Ok(None);
        };
        self.conn
            .set_clip_rectangles(ClipOrdering::UNSORTED, self.gc, 0, 0, &self.clip_scratch)?;
        if let Some(mask) = &self.fallback {
            self.conn.set_clip_rectangles(
                ClipOrdering::UNSORTED,
                mask.gc,
                0,
                0,
                &self.clip_scratch,
            )?;
        }
        for item in placed[..count].iter().flatten() {
            let raster = &self.glyph_rasters[&item.glyph_id];
            let stride = usize::from(raster.width).div_ceil(4) * 4;
            self.raster_rect_scratch.clear();
            for y in 0..usize::from(raster.height) {
                let pixel_y = item.rect.y + y as i32;
                if pixel_y < 0 || pixel_y >= self.bounds.h || pixel_y > i32::from(i16::MAX) {
                    continue;
                }
                let mut x = 0;
                while x < usize::from(raster.width) {
                    if raster.data[y * stride + x] < 96 {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    while x < usize::from(raster.width) && raster.data[y * stride + x] >= 96 {
                        x += 1;
                    }
                    let left = (item.rect.x + start as i32).max(0);
                    let right = (item.rect.x + x as i32)
                        .min(self.bounds.w)
                        .min(i32::from(i16::MAX) + 1);
                    if right > left {
                        self.raster_rect_scratch.push(Rectangle {
                            x: left as i16,
                            y: pixel_y as i16,
                            width: (right - left) as u16,
                            height: 1,
                        });
                    }
                }
            }
            self.conn.change_gc(
                self.gc,
                &ChangeGCAux::new().foreground(self.pixel(item.color & 0xffffff)),
            )?;
            self.conn
                .poly_fill_rectangle(self.back_pixmap, self.gc, &self.raster_rect_scratch)?;
            if let Some(mask) = &self.fallback {
                self.conn
                    .poly_fill_rectangle(mask.pixmap, mask.gc, &self.raster_rect_scratch)?;
            }
        }
        Ok(Some(drawn))
    }

    fn clip_sprite(&mut self, rect: Rect, regions: &[Rect]) -> Option<Rect> {
        self.clip_scratch.clear();
        let mut drawn = None;
        for region in regions {
            if let Some(part) =
                intersection(*region, rect).and_then(|r| intersection(self.bounds, r))
            {
                if let Some(clip) = input_rectangle(
                    self.bounds,
                    part.x.into(),
                    part.y.into(),
                    part.w.into(),
                    part.h.into(),
                ) {
                    self.clip_scratch.push(clip);
                    drawn = Some(drawn.map_or(part, |previous| rect_union(previous, part)));
                }
            }
        }
        drawn
    }

    fn draw_glyph(
        &mut self,
        x: f32,
        y: f32,
        glyph: u8,
        color: u32,
        regions: &[Rect],
    ) -> Result<Option<Rect>> {
        let Some((x, y, rect)) = self.glyph_placement(x, y, glyph)? else {
            return Ok(None);
        };
        let Some(drawn) = self.clip_sprite(rect, regions) else {
            return Ok(None);
        };
        self.conn
            .set_clip_rectangles(ClipOrdering::UNSORTED, self.gc, 0, 0, &self.clip_scratch)?;
        self.conn.change_gc(
            self.gc,
            &ChangeGCAux::new()
                .function(GX::COPY)
                .plane_mask(u32::MAX)
                .foreground(self.pixel(color)),
        )?;
        let item = [1, 0, glyph];
        if let Some(mask) = &self.fallback {
            self.conn.set_clip_rectangles(
                ClipOrdering::UNSORTED,
                mask.gc,
                0,
                0,
                &self.clip_scratch,
            )?;
            self.conn.poly_text8(mask.pixmap, mask.gc, x, y, &item)?;
        }
        self.conn
            .poly_text8(self.back_pixmap, self.gc, x, y, &item)?;
        Ok(Some(drawn))
    }

    fn draw_fish(
        &mut self,
        fish: &Fish,
        species: &Species,
        regions: &[Rect],
    ) -> Result<Option<Rect>> {
        let Some((placed, count, bounds)) = self.fish_layout(fish, species) else {
            return Ok(None);
        };
        self.draw_procedural_layout(&placed, count, bounds, regions)
    }

    fn ensure_render_glyph(&mut self, glyph: u8) -> Result<()> {
        if self
            .render_batch
            .as_ref()
            .is_some_and(|batch| batch.uploaded[glyph as usize])
        {
            return Ok(());
        }
        let metrics = self.text_bounds(glyph)?;
        let batch = self.render_batch.as_mut().unwrap();
        self.conn.change_gc(
            self.transfer_gc,
            &ChangeGCAux::new().foreground(0).clip_mask(x11rb::NONE),
        )?;
        self.conn.poly_fill_rectangle(
            batch.raster_pixmap,
            self.transfer_gc,
            &[Rectangle {
                x: 0,
                y: 0,
                width: 64,
                height: 64,
            }],
        )?;
        self.conn
            .poly_text8(batch.raster_pixmap, batch.raster_gc, 32, 32, &[1, 0, glyph])?;
        let image = self
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                batch.raster_pixmap,
                0,
                0,
                64,
                64,
                u32::MAX,
            )?
            .reply()?;
        let width = (metrics.right - metrics.left).max(0) as usize;
        let height = (metrics.ascent + metrics.descent).max(0) as usize;
        let stride = width.div_ceil(4) * 4;
        let mut data = vec![0_u8; stride * height];
        for y in 0..height {
            for x in 0..width {
                let source_x = 32 + metrics.left + x as i32;
                let source_y = 32 - metrics.ascent + y as i32;
                if !(0..64).contains(&source_x) || !(0..64).contains(&source_y) {
                    continue;
                }
                let offset = (source_y as usize * 64 + source_x as usize) * 4;
                if image
                    .data
                    .get(offset..offset + 4)
                    .is_some_and(|bytes| bytes.iter().any(|&byte| byte != 0))
                {
                    data[y * stride + x] = 255;
                }
            }
        }
        self.conn
            .render_add_glyphs(
                batch.glyphset,
                &[glyph as u32],
                &[render::Glyphinfo {
                    width: width as u16,
                    height: height as u16,
                    x: -metrics.left as i16,
                    y: metrics.ascent as i16,
                    x_off: 0,
                    y_off: 0,
                }],
                &data,
            )?
            .check()?;
        batch.uploaded[glyph as usize] = true;
        Ok(())
    }

    fn ensure_procedural_glyph(&mut self, glyph_id: u32) -> Result<()> {
        if self
            .render_batch
            .as_ref()
            .unwrap()
            .uploaded_procedural
            .contains(&glyph_id)
        {
            return Ok(());
        }
        let raster = &self.glyph_rasters[&glyph_id];
        let glyphset = self.render_batch.as_ref().unwrap().glyphset;
        self.conn
            .render_add_glyphs(
                glyphset,
                &[glyph_id],
                &[render::Glyphinfo {
                    width: raster.width,
                    height: raster.height,
                    x: (raster.width / 2) as i16,
                    y: (raster.height / 2) as i16,
                    x_off: 0,
                    y_off: 0,
                }],
                &raster.data,
            )?
            .check()?;
        self.render_batch
            .as_mut()
            .unwrap()
            .uploaded_procedural
            .insert(glyph_id);
        Ok(())
    }

    fn queue_render_fish(
        &mut self,
        fish: &Fish,
        species: &Species,
        regions: &[Rect],
    ) -> Result<Option<Rect>> {
        let Some((placed, count, bounds)) = self.fish_layout(fish, species) else {
            return Ok(None);
        };
        let contained = regions.iter().any(|region| {
            bounds.x >= region.x
                && bounds.y >= region.y
                && bounds.x + bounds.w <= region.x + region.w
                && bounds.y + bounds.h <= region.y + region.h
        });
        if !contained {
            return self.draw_procedural_layout(&placed, count, bounds, regions);
        }
        for item in placed[..count].iter().flatten() {
            self.ensure_procedural_glyph(item.glyph_id)?;
            self.render_batch.as_mut().unwrap().queued.push((
                item.color,
                item.x,
                item.y,
                item.glyph_id,
            ));
        }
        Ok(Some(bounds))
    }

    fn queue_procedural_glyph(
        &mut self,
        x: f32,
        y: f32,
        glyph: char,
        bucket: u8,
        color: u32,
        regions: &[Rect],
    ) -> Result<Option<Rect>> {
        let Some(item) = self.procedural_placement(x, y, glyph, bucket, color) else {
            return Ok(None);
        };
        let contained = regions.iter().any(|region| {
            item.rect.x >= region.x
                && item.rect.y >= region.y
                && item.rect.x + item.rect.w <= region.x + region.w
                && item.rect.y + item.rect.h <= region.y + region.h
        });
        if self.render_batch.is_none() || !contained {
            return self.draw_procedural_layout(&[Some(item)], 1, item.rect, regions);
        }
        self.ensure_procedural_glyph(item.glyph_id)?;
        self.render_batch
            .as_mut()
            .unwrap()
            .queued
            .push((color, item.x, item.y, item.glyph_id));
        Ok(Some(item.rect))
    }

    fn queue_render_glyph(
        &mut self,
        x: f32,
        y: f32,
        glyph: u8,
        color: u32,
        regions: &[Rect],
    ) -> Result<Option<Rect>> {
        let Some((x, y, rect)) = self.glyph_placement(x, y, glyph)? else {
            return Ok(None);
        };
        let contained = regions.iter().any(|region| {
            rect.x >= region.x
                && rect.y >= region.y
                && rect.x + rect.w <= region.x + region.w
                && rect.y + rect.h <= region.y + region.h
        });
        if !contained {
            return self.draw_glyph(x as f32, y as f32, glyph, color, regions);
        }
        self.ensure_render_glyph(glyph)?;
        self.render_batch
            .as_mut()
            .unwrap()
            .queued
            .push((color, x, y, glyph as u32));
        Ok(Some(rect))
    }

    fn flush_render_glyphs(&mut self) -> Result<()> {
        let batch = self.render_batch.as_mut().unwrap();
        batch.queued.sort_unstable_by_key(|item| item.0);
        let mut start = 0;
        while start < batch.queued.len() {
            let color = batch.queued[start].0;
            let mut end = start + 1;
            while end < batch.queued.len() && batch.queued[end].0 == color {
                end += 1;
            }
            let source = if let Some(&picture) = batch.sources.get(&color) {
                picture
            } else {
                let picture = self.conn.generate_id()?;
                let rgba = if color >> 24 == 0 {
                    color | 0xff000000
                } else {
                    color
                };
                let alpha = (rgba >> 24) & 255_u32;
                let channel = |shift| {
                    ((((rgba >> shift) & 255_u32) * alpha + 127_u32) / 255_u32) as u16 * 257
                };
                self.conn
                    .render_create_solid_fill(
                        picture,
                        render::Color {
                            red: channel(16),
                            green: channel(8),
                            blue: channel(0),
                            alpha: (alpha as u16) * 257,
                        },
                    )?
                    .check()?;
                batch.sources.insert(color, picture);
                picture
            };
            batch.commands.clear();
            let (mut last_x, mut last_y) = (0_i32, 0_i32);
            for &(_, x, y, glyph) in &batch.queued[start..end] {
                let dx = (i32::from(x) - last_x) as i16;
                let dy = (i32::from(y) - last_y) as i16;
                batch.commands.extend_from_slice(&[1, 0, 0, 0]);
                batch.commands.extend_from_slice(&dx.to_ne_bytes());
                batch.commands.extend_from_slice(&dy.to_ne_bytes());
                batch.commands.extend_from_slice(&glyph.to_ne_bytes());
                last_x = i32::from(x);
                last_y = i32::from(y);
            }
            self.conn.render_composite_glyphs32(
                render::PictOp::OVER,
                source,
                batch.dst_picture,
                x11rb::NONE,
                batch.glyphset,
                0,
                0,
                &batch.commands,
            )?;
            start = end;
        }
        Ok(())
    }

    pub fn invalidate_inventory(&mut self) {
        self.known_paths.clear();
        self.directories.clear();
        self.files.clear();
        self.window_dirty = true;
    }

    pub fn set_virtual_home(&mut self, home: Option<PathBuf>) {
        self.virtual_home = home;
        self.invalidate_inventory();
    }

    pub fn active_path(&self) -> Result<Option<PathBuf>> {
        let id = self.active_window_id()?.unwrap_or(0) as u32;
        if id == 0 || id == self.window {
            return Ok(None);
        }
        let read = || -> Result<Option<PathBuf>> {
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
            // Files may be opened by editors, which remain occluders rather than tanks.
            Ok(
                folder_from_title(&String::from_utf8_lossy(&title), Path::new(""), &self.files)
                    .filter(|path| self.files.contains(path)),
            )
        };
        match read() {
            Err(e) if vanished_window(e.as_ref()) => Ok(None),
            result => result,
        }
    }

    pub fn active_window_id(&self) -> Result<Option<u64>> {
        let reply = self
            .conn
            .get_property(false, self.root, self.active_atom, AtomEnum::WINDOW, 0, 1)?
            .reply()?;
        Ok(reply
            .value32()
            .and_then(|mut values| values.next())
            .filter(|&id| id != 0 && id != self.root && id != self.window)
            .map(u64::from))
    }

    pub fn class_for_window(&self, id: u64) -> Result<Option<String>> {
        let read = || -> Result<Option<String>> {
            let value = self
                .conn
                .get_property(
                    false,
                    id as u32,
                    AtomEnum::WM_CLASS,
                    AtomEnum::STRING,
                    0,
                    256,
                )?
                .reply()?
                .value;
            Ok(value
                .split(|byte| *byte == 0)
                .filter(|part| !part.is_empty())
                .last()
                .map(|part| String::from_utf8_lossy(part).to_lowercase()))
        };
        match read() {
            Err(error) if vanished_window(error.as_ref()) => Ok(None),
            result => result,
        }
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
                Event::XinputRawButtonPress(e) if observes_feeding_click(e.detail) => {
                    let pointer = self.conn.query_pointer(self.root)?.reply()?;
                    input.cursor = (pointer.root_x as f32, pointer.root_y as f32);
                    input.clicks.push((input.cursor.0, input.cursor.1, e.time))
                }
                Event::DestroyNotify(e) if e.window == self.window => input.quit = true,
                Event::ConfigureNotify(e) if e.window == self.root => {
                    self.resize_pending = true;
                    self.window_dirty = true;
                }
                Event::ConfigureNotify(e) if e.window != self.window => self.window_dirty = true,
                Event::MapNotify(e) if e.window != self.window => self.window_dirty = true,
                Event::UnmapNotify(e) if e.window != self.window => self.window_dirty = true,
                Event::DestroyNotify(_) | Event::ReparentNotify(_) => self.window_dirty = true,
                Event::PropertyNotify(e) if e.window == self.root => self.window_dirty = true,
                Event::Error(e) => return Err(format!("X11 protocol error: {e:?}").into()),
                _ => {}
            }
        }
        input.active_window_id = self.active_window_id()?;
        Ok(input)
    }
    fn render(&mut self, world: &World) -> Result<()> {
        if self.debug_windows {
            let targets = world.desktop_closed_portals();
            let preview: Vec<_> = targets
                .iter()
                .take(8)
                .map(|path| path.display().to_string())
                .collect();
            let line = format!(
                "desktop_icons={} closed_portals={} targets={preview:?}",
                world.portals.get(&0).map_or(0, Vec::len),
                targets.len()
            );
            if self.debug_portals.as_ref() != Some(&line) {
                eprintln!("khoai-fish windows: {line}");
                self.debug_portals = Some(line);
            }
        }
        let mut full_copy = false;
        if self.resize_pending {
            let g = self.conn.get_geometry(self.root)?.reply()?;
            self.resize_pending = false;
            if g.width as i32 != self.bounds.w || g.height as i32 != self.bounds.h {
                self.bounds.w = g.width as i32;
                self.bounds.h = g.height as i32;
                self.conn.configure_window(
                    self.window,
                    &ConfigureWindowAux::new()
                        .width(g.width as u32)
                        .height(g.height as u32),
                )?;
                if let Some(batch) = &self.render_batch {
                    self.conn.render_free_picture(batch.dst_picture)?;
                }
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
                if let Some(batch) = &mut self.render_batch {
                    batch.dst_picture = self.conn.generate_id()?;
                    self.conn.render_create_picture(
                        batch.dst_picture,
                        self.back_pixmap,
                        batch.argb_format,
                        &render::CreatePictureAux::new(),
                    )?;
                }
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
                self.prev_dirty_rects.clear();
                self.curr_dirty_rects.clear();
                let full = [Rectangle {
                    x: 0,
                    y: 0,
                    width: g.width,
                    height: g.height,
                }];
                self.conn.change_gc(
                    self.transfer_gc,
                    &ChangeGCAux::new().foreground(0).clip_mask(x11rb::NONE),
                )?;
                self.conn
                    .poly_fill_rectangle(self.back_pixmap, self.transfer_gc, &full)?;
                if let Some(mask) = &self.fallback {
                    self.conn.change_gc(
                        mask.gc,
                        &ChangeGCAux::new().foreground(0).clip_mask(x11rb::NONE),
                    )?;
                    self.conn.poly_fill_rectangle(mask.pixmap, mask.gc, &full)?;
                    self.conn
                        .change_gc(mask.gc, &ChangeGCAux::new().foreground(1))?;
                }
                full_copy = true;
            }
        }
        self.clip_scratch.clear();
        for &rect in &self.prev_dirty_rects {
            if let Some(rect) = input_rectangle(
                self.bounds,
                rect.x.into(),
                rect.y.into(),
                rect.w.into(),
                rect.h.into(),
            ) {
                self.clip_scratch.push(rect);
            }
        }
        if !self.clip_scratch.is_empty() {
            self.conn.change_gc(
                self.transfer_gc,
                &ChangeGCAux::new().foreground(0).clip_mask(x11rb::NONE),
            )?;
            self.conn.poly_fill_rectangle(
                self.back_pixmap,
                self.transfer_gc,
                &self.clip_scratch,
            )?;
            if let Some(mask) = &self.fallback {
                self.conn.change_gc(
                    mask.gc,
                    &ChangeGCAux::new().foreground(0).clip_mask(x11rb::NONE),
                )?;
                self.conn
                    .poly_fill_rectangle(mask.pixmap, mask.gc, &self.clip_scratch)?;
                self.conn
                    .change_gc(mask.gc, &ChangeGCAux::new().foreground(1))?;
            }
        }
        if let Some(batch) = &mut self.render_batch {
            batch.queued.clear();
        }
        for f in world.fish.iter().filter(|f| !f.dormant) {
            let regions = world.fish_visible_regions(f);
            if regions.is_empty() {
                continue;
            }
            let s = world.species.iter().find(|s| s.id == f.species_id).unwrap();
            let drawn = if self.render_batch.is_some() {
                self.queue_render_fish(f, s, regions)?
            } else {
                self.draw_fish(f, s, regions)?
            };
            if let Some(rect) = drawn {
                if let Some(rect) = padded_dirty(self.bounds, rect) {
                    self.curr_dirty_rects.push(rect);
                }
            }
        }
        for (i, p) in world.food.iter().enumerate() {
            let drawn = if self.render_batch.is_some() {
                self.queue_render_glyph(
                    p.x,
                    p.y,
                    b".o*"[i % 3],
                    0xffffff,
                    world.visible_regions(p.owner_window_id.unwrap_or(0)),
                )?
            } else {
                self.draw_glyph(
                    p.x,
                    p.y,
                    b".o*"[i % 3],
                    0xffffff,
                    world.visible_regions(p.owner_window_id.unwrap_or(0)),
                )?
            };
            if let Some(rect) = drawn {
                if let Some(rect) = padded_dirty(self.bounds, rect) {
                    self.curr_dirty_rects.push(rect);
                }
            }
        }
        for bubble in &world.bubbles {
            let owner = bubble.owner_window_id;
            let valid = world.pools.iter().any(|pool| {
                pool.window_id == owner
                    && pool.target_path == bubble.current_container
                    && !pool.is_minimized
            });
            if !valid {
                continue;
            }
            let regions = world.visible_regions(owner);
            if regions.is_empty() {
                continue;
            }
            let alpha = ((1. - bubble.age / 2.4) * 144.).clamp(1., 144.) as u32;
            let glyph = if bubble.age < 1.2 { '°' } else { '·' };
            let drawn = self.queue_procedural_glyph(
                bubble.screen_x,
                bubble.screen_y,
                glyph,
                0,
                (alpha << 24) | 0xb8e9ff,
                regions,
            )?;
            if let Some(rect) = drawn.and_then(|rect| padded_dirty(self.bounds, rect)) {
                self.curr_dirty_rects.push(rect);
            }
        }
        if self.render_batch.is_some() {
            self.flush_render_glyphs()?;
        }
        self.copy_dirty_rects.clear();
        self.copy_dirty_rects
            .extend_from_slice(&self.prev_dirty_rects);
        self.copy_dirty_rects
            .extend_from_slice(&self.curr_dirty_rects);
        merge_dirty(&mut self.copy_dirty_rects);
        if self.copy_dirty_rects.is_empty() && !full_copy {
            return Ok(());
        }
        if full_copy {
            self.conn.copy_area(
                self.back_pixmap,
                self.window,
                self.transfer_gc,
                0,
                0,
                0,
                0,
                self.bounds.w as u16,
                self.bounds.h as u16,
            )?;
        } else {
            for &rect in &self.copy_dirty_rects {
                if let Some(clip) = input_rectangle(
                    self.bounds,
                    rect.x.into(),
                    rect.y.into(),
                    rect.w.into(),
                    rect.h.into(),
                ) {
                    self.conn.copy_area(
                        self.back_pixmap,
                        self.window,
                        self.transfer_gc,
                        clip.x,
                        clip.y,
                        clip.x,
                        clip.y,
                        clip.width,
                        clip.height,
                    )?;
                }
            }
        }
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
        self.conn.flush()?;
        std::mem::swap(&mut self.prev_dirty_rects, &mut self.curr_dirty_rects);
        self.curr_dirty_rects.clear();
        Ok(())
    }
}
impl LinuxOverlay {
    pub fn set_paused(&mut self, paused: bool) -> Result<()> {
        if self.paused == paused {
            return Ok(());
        }
        if paused {
            self.conn.unmap_window(self.window)?.check()?;
        } else {
            self.conn.map_window(self.window)?.check()?;
            self.window_dirty = true;
        }
        self.conn.flush()?;
        self.paused = paused;
        Ok(())
    }

    pub fn windows_due(&self) -> bool {
        self.window_dirty
            || self
                .last_window_scan
                .is_none_or(|scan| scan.elapsed() >= Duration::from_millis(150))
    }

    pub fn has_visible_sprites(&self) -> bool {
        !self.prev_dirty_rects.is_empty()
    }

    pub fn desktop_work_rect(&self) -> Rect {
        self.desktop_work_rect
    }

    pub fn set_debug_windows(&mut self, enabled: bool) {
        self.debug_windows = enabled;
        self.debug_lines.borrow_mut().clear();
        self.debug_stack = None;
        self.debug_portals = None;
    }

    pub fn set_allowed_app_classes(&mut self, classes: &[AllowedAppClass]) {
        self.allowed_app_classes = classes.to_vec();
        self.window_dirty = true;
    }

    fn debug_window(
        &self,
        candidate: StackedClient,
        z: usize,
        inspected: Option<&(ScreenWindow, Option<WindowPool>)>,
    ) -> Result<()> {
        if !self.debug_windows {
            return Ok(());
        }
        let id = candidate.window;
        let class = self
            .conn
            .get_property(false, id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)?
            .reply()?
            .value;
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
        let rect = if let Some((window, _)) = inspected {
            window.bounds
        } else {
            self.screen_rect(id)?
        };
        let classification = match inspected {
            Some((window, _)) if window.is_desktop => "Desktop",
            Some((_, Some(_))) => "AllowedFileManager",
            _ => "Occluder",
        };
        let escaped = |bytes: &[u8]| {
            String::from_utf8_lossy(bytes)
                .chars()
                .flat_map(char::escape_default)
                .collect::<String>()
        };
        let attrs = self.conn.get_window_attributes(id)?.reply()?;
        let states = self.property32(id, self.window_atoms.state, AtomEnum::ATOM)?;
        let workspace = self.property32(id, self.window_atoms.workspace, AtomEnum::CARDINAL)?;
        let line = format!("win_id=0x{id:x} frame=0x{:x} z={z} WM_CLASS=\"{}\" title=\"{}\" rect=({},{},{},{}) classification={classification} included={} viewable={} hidden={} workspace={workspace:?}",
            candidate.frame, escaped(&class), escaped(&title), rect.x, rect.y, rect.w, rect.h, inspected.is_some(), attrs.map_state == MapState::VIEWABLE, states.contains(&self.window_atoms.hidden));
        let mut previous = self.debug_lines.borrow_mut();
        if previous.get(&id) != Some(&line) {
            eprintln!("khoai-fish windows: {line}");
            previous.insert(id, line);
        }
        Ok(())
    }

    fn root_ancestor(&self, id: u32) -> Result<u32> {
        let mut current = id;
        for _ in 0..64 {
            let parent = self.conn.query_tree(current)?.reply()?.parent;
            if parent == self.root || parent == x11rb::NONE {
                return Ok(current);
            }
            current = parent;
        }
        Err("X11 window ancestry exceeds 64 levels".into())
    }

    pub fn stacking(&self) -> &[ScreenWindow] {
        &self.stacking
    }

    fn property32(&self, window: u32, atom: u32, kind: AtomEnum) -> Result<Vec<u32>> {
        let reply = self
            .conn
            .get_property(false, window, atom, kind, 0, u32::MAX)?
            .reply()?;
        Ok(reply.value32().into_iter().flatten().collect())
    }

    // Find real clients beneath WM frames, retaining unknown root windows as occluders.
    fn clients_in_frame(&self, id: u32, known: &HashSet<u32>, depth: usize) -> Result<Vec<u32>> {
        if id == self.window {
            return Ok(Vec::new());
        }
        let attrs = self.conn.get_window_attributes(id)?.reply()?;
        if attrs.map_state != MapState::VIEWABLE || attrs.class != WindowClass::INPUT_OUTPUT {
            return Ok(Vec::new());
        }
        if known.contains(&id) {
            return Ok(vec![id]);
        }
        let state =
            self.conn
                .get_property(false, id, self.window_atoms.wm_state, AtomEnum::ANY, 0, 2)?;
        let class =
            self.conn
                .get_property(false, id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)?;
        let kind = self.conn.get_property(
            false,
            id,
            self.window_atoms.window_type,
            AtomEnum::ATOM,
            0,
            32,
        )?;
        let has_state = !state.reply()?.value.is_empty();
        let has_class = !class.reply()?.value.is_empty();
        let has_type = !kind.reply()?.value.is_empty();
        if has_state || has_class || has_type {
            return Ok(vec![id]);
        }
        let mut clients = Vec::new();
        if depth < 16 {
            for child in self.conn.query_tree(id)?.reply()?.children {
                match self.clients_in_frame(child, known, depth + 1) {
                    Ok(found) => clients.extend(found),
                    Err(e) if vanished_window(e.as_ref()) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(clients)
    }

    fn root_stacking(&self, known: &HashSet<u32>) -> Result<Vec<StackedClient>> {
        let mut stack = Vec::new();
        let mut known_frames: HashMap<u32, Vec<u32>> = HashMap::new();
        // Resolve listed clients directly, even when a WM frame has its own WM_CLASS.
        for &id in known.iter().filter(|&&id| id != self.window) {
            match self.root_ancestor(id) {
                Ok(frame) => known_frames.entry(frame).or_default().push(id),
                Err(e) if vanished_window(e.as_ref()) => {}
                Err(e) => return Err(e),
            }
        }
        // QueryTree children are ordered bottom-to-top, including WM frames.
        for frame in self.conn.query_tree(self.root)?.reply()?.children {
            if frame == self.window {
                continue;
            }
            let collect = || -> Result<Vec<StackedClient>> {
                let attrs = self.conn.get_window_attributes(frame)?.reply()?;
                if attrs.map_state != MapState::VIEWABLE || attrs.class != WindowClass::INPUT_OUTPUT
                {
                    return Ok(Vec::new());
                }
                let mut clients = if let Some(clients) = known_frames.get(&frame) {
                    clients.clone()
                } else {
                    self.clients_in_frame(frame, known, 0)?
                };
                if clients.is_empty() {
                    clients.push(frame);
                }
                Ok(clients
                    .into_iter()
                    .map(|window| StackedClient { window, frame })
                    .collect())
            };
            match collect() {
                Ok(clients) => stack.extend(clients),
                Err(e) if vanished_window(e.as_ref()) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(stack)
    }

    fn screen_rect(&self, id: u32) -> Result<Rect> {
        let geometry = self.conn.get_geometry(id)?;
        let position = self.conn.translate_coordinates(id, self.root, 0, 0)?;
        let geometry = geometry.reply()?;
        let position = position.reply()?;
        let border = i32::from(geometry.border_width);
        Ok(Rect {
            x: i32::from(position.dst_x) - border,
            y: i32::from(position.dst_y) - border,
            w: i32::from(geometry.width) + 2 * border,
            h: i32::from(geometry.height) + 2 * border,
        })
    }

    fn inspect_window(
        &self,
        id: u32,
        frame_window: Option<u32>,
        workspace: Option<u32>,
        desktop: &Path,
    ) -> Result<Option<(ScreenWindow, Option<WindowPool>)>> {
        if id == self.window {
            return Ok(None);
        }
        // Queue independent metadata requests before waiting for their replies.
        let attrs = self.conn.get_window_attributes(id)?;
        let types = self.conn.get_property(
            false,
            id,
            self.window_atoms.window_type,
            AtomEnum::ATOM,
            0,
            32,
        )?;
        let state =
            self.conn
                .get_property(false, id, self.window_atoms.state, AtomEnum::ATOM, 0, 64)?;
        let class =
            self.conn
                .get_property(false, id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)?;
        let workspace_prop = self.conn.get_property(
            false,
            id,
            self.window_atoms.workspace,
            AtomEnum::CARDINAL,
            0,
            1,
        )?;
        let attrs = attrs.reply()?;
        let types: Vec<_> = types.reply()?.value32().into_iter().flatten().collect();
        let state: Vec<_> = state.reply()?.value32().into_iter().flatten().collect();
        let class = class.reply()?.value;
        let window_workspace = workspace_prop.reply()?.value32().and_then(|mut v| v.next());
        if attrs.map_state != MapState::VIEWABLE
            || attrs.class != WindowClass::INPUT_OUTPUT
            || state.contains(&self.window_atoms.hidden)
            || matches!((workspace, window_workspace), (Some(current), Some(other)) if other != u32::MAX && current != other)
        {
            return Ok(None);
        }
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
        let geom = self.conn.get_geometry(id)?;
        let pos = self.conn.translate_coordinates(id, self.root, 0, 0)?;
        let frame = self.conn.get_property(
            false,
            id,
            self.window_atoms.frame_extents,
            AtomEnum::CARDINAL,
            0,
            4,
        )?;
        let geom = geom.reply()?;
        let pos = pos.reply()?;
        let extents: Vec<_> = frame
            .reply()?
            .value32()
            .into_iter()
            .flatten()
            .map(|v| v.min(65535) as i32)
            .collect();
        let client = Rect {
            x: pos.dst_x as i32,
            y: pos.dst_y as i32,
            w: geom.width as i32,
            h: geom.height as i32,
        };
        let is_desktop = is_desktop_surface(
            types.contains(&self.window_atoms.desktop),
            types.contains(&self.window_atoms.normal),
            &class,
            &title,
        );
        let mut outer = if !is_desktop && extents.len() == 4 {
            Rect {
                x: client.x - extents[0],
                y: client.y - extents[2],
                w: client.w + extents[0] + extents[1],
                h: client.h + extents[2] + extents[3],
            }
        } else {
            let border = i32::from(geom.border_width);
            Rect {
                x: client.x - border,
                y: client.y - border,
                w: client.w + 2 * border,
                h: client.h + 2 * border,
            }
        };
        if !is_desktop {
            if let Some(frame) = frame_window.filter(|&frame| frame != id) {
                // Include actual frame borders even if extents are absent or stale.
                let frame = self.screen_rect(frame)?;
                let right = (outer.x + outer.w).max(frame.x + frame.w);
                let bottom = (outer.y + outer.h).max(frame.y + frame.h);
                outer.x = outer.x.min(frame.x);
                outer.y = outer.y.min(frame.y);
                outer.w = right - outer.x;
                outer.h = bottom - outer.y;
            }
        }
        let visible = ScreenWindow {
            window_id: id.into(),
            bounds: outer,
            is_desktop,
        };
        // EWMH defines an unset window type as NORMAL, including Electron clients.
        let is_normal = types.is_empty() || types.contains(&self.window_atoms.normal);
        if is_desktop || !is_normal {
            return Ok(Some((visible, None)));
        }
        if !is_file_manager(&class) {
            let mode = self
                .allowed_app_classes
                .iter()
                .find(|app| class_matches(&class, &[app.class.as_str()]))
                .map(|app| app.mode);
            let bounds = match mode {
                Some(WindowMode::FullWindow) => Some(client),
                Some(WindowMode::TitlebarOnly) => {
                    let height = extents.get(2).copied().unwrap_or(32).clamp(1, 64);
                    Some(Rect {
                        x: outer.x,
                        y: outer.y,
                        w: outer.w,
                        h: height,
                    })
                }
                None => None,
            };
            let pool = bounds
                .filter(|bounds| bounds.w > 0 && bounds.h > 0)
                .map(|bounds| WindowPool {
                    window_id: id.into(),
                    target_path: desktop.to_path_buf(),
                    bounds,
                    is_minimized: false,
                });
            return Ok(Some((visible, pool)));
        }
        let nautilus = class_matches(&class, &["nautilus", "org.gnome.nautilus"]);
        let home = self
            .virtual_home
            .as_deref()
            .filter(|home| nautilus && home_from_title(&title, home));
        let collection = if nautilus {
            nautilus_collection_from_title(&title)
        } else {
            None
        };
        let Some(path) = collection
            .or_else(|| home.map(Path::to_path_buf))
            .or_else(|| folder_from_title(&title, desktop, &self.directories))
        else {
            return Ok(Some((visible, None)));
        };
        let inset = 36.min(client.h);
        let bounds = Rect {
            y: client.y + inset,
            h: client.h - inset,
            ..client
        };
        let pool = (bounds.w > 0 && bounds.h > 0).then_some(WindowPool {
            window_id: id.into(),
            target_path: path,
            bounds,
            is_minimized: false,
        });
        Ok(Some((visible, pool)))
    }
}
impl WindowTracker for LinuxOverlay {
    fn windows(&mut self, desktop: &Path, paths: &[PathBuf]) -> Result<Vec<WindowPool>> {
        if self.known_paths != paths {
            self.directories = paths.iter().filter(|p| p.is_dir()).cloned().collect();
            self.directories.extend(
                paths
                    .iter()
                    .filter(|path| {
                        path.extension()
                            .is_some_and(|extension| extension == "desktop")
                    })
                    .filter_map(|path| usage::folder_target(path)),
            );
            self.directories.sort();
            self.directories.dedup();
            self.files = paths.iter().filter(|p| p.is_file()).cloned().collect();
            self.known_paths = paths.to_vec();
        }
        let clients = self.property32(self.root, self.client_list_atom, AtomEnum::WINDOW)?;
        let ewmh = self.property32(self.root, self.client_atom, AtomEnum::WINDOW)?;
        let known: HashSet<_> = clients.iter().chain(&ewmh).copied().collect();
        let tree = self.root_stacking(&known)?;
        let mut candidates = merge_stacking(&ewmh, &tree);
        // Never silently drop an EWMH client because a tree snapshot missed it.
        for &id in ewmh.iter().chain(&clients) {
            if id == self.window || candidates.iter().any(|c| c.window == id) {
                continue;
            }
            match self.root_ancestor(id) {
                Ok(frame) => candidates.push(StackedClient { window: id, frame }),
                Err(e) if vanished_window(e.as_ref()) => {}
                Err(e) => return Err(e),
            }
        }
        if self.debug_windows {
            let line = format!(
                "root=0x{:x} excluded_overlay=0x{:x} source={} listed={} candidates={:?}",
                self.root,
                self.window,
                if ewmh.is_empty() {
                    "QueryTree"
                } else {
                    "EWMH+QueryTree"
                },
                clients.len(),
                candidates
            );
            if self.debug_stack.as_ref() != Some(&line) {
                eprintln!("khoai-fish windows: {line}");
                self.debug_stack = Some(line);
            }
            let ids: HashSet<_> = candidates.iter().map(|c| c.window).collect();
            self.debug_lines.borrow_mut().retain(|id, _| {
                if ids.contains(id) {
                    true
                } else {
                    eprintln!("khoai-fish windows: win_id=0x{id:x} removed=true");
                    false
                }
            });
        }
        let workspace = self
            .property32(
                self.root,
                self.window_atoms.current_workspace,
                AtomEnum::CARDINAL,
            )?
            .first()
            .copied();
        let workarea =
            self.property32(self.root, self.window_atoms.workarea, AtomEnum::CARDINAL)?;
        let base_work_rect = workarea_rect(&workarea, workspace.unwrap_or(0) as usize, self.bounds);
        let mut pools = Vec::new();
        let mut stacking = Vec::new();
        let mut panel_rects = Vec::new();
        for (z, candidate) in candidates.into_iter().enumerate() {
            let inspected =
                self.inspect_window(candidate.window, Some(candidate.frame), workspace, desktop);
            if let Ok(result) = &inspected {
                if let Err(e) = self.debug_window(candidate, z, result.as_ref()) {
                    if !vanished_window(e.as_ref()) {
                        return Err(e);
                    }
                }
            }
            match inspected {
                Ok(Some((window, pool))) => {
                    let id = window.window_id as u32;
                    let types = self
                        .property32(id, self.window_atoms.window_type, AtomEnum::ATOM)
                        .unwrap_or_default();
                    let strut = self
                        .property32(id, self.window_atoms.strut_partial, AtomEnum::CARDINAL)
                        .unwrap_or_default();
                    if types.contains(&self.window_atoms.dock) {
                        panel_rects.push(window.bounds);
                    }
                    panel_rects.extend(strut_rects(&strut, self.bounds));
                    stacking.push(window);
                    pools.extend(pool);
                }
                Ok(None) => {}
                Err(e) => {
                    // A client may close between enumeration and its property replies.
                    if vanished_window(e.as_ref()) {
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        self.desktop_work_rect = largest_unblocked_rect(base_work_rect, &panel_rects);
        self.stacking = stacking;
        if self.window_dirty {
            self.conn.configure_window(
                self.window,
                &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
            )?;
        }
        self.window_dirty = false;
        self.last_window_scan = Some(Instant::now());
        Ok(pools)
    }
}
impl Drop for LinuxOverlay {
    fn drop(&mut self) {
        let _ = self.conn.free_gc(self.gc);
        let _ = self.conn.free_gc(self.transfer_gc);
        if let Some(mask) = &self.fallback {
            let _ = self.conn.free_gc(mask.gc);
            let _ = self.conn.free_pixmap(mask.pixmap);
        }
        if let Some(batch) = &self.render_batch {
            for &picture in batch.sources.values() {
                let _ = self.conn.render_free_picture(picture);
            }
            let _ = self.conn.render_free_picture(batch.dst_picture);
            let _ = self.conn.render_free_glyph_set(batch.glyphset);
            let _ = self.conn.free_gc(batch.raster_gc);
            let _ = self.conn.free_pixmap(batch.raster_pixmap);
        }
        let _ = self.conn.free_pixmap(self.back_pixmap);
        let _ = self.conn.close_font(self.font);
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.free_colormap(self.colormap);
        let _ = self.conn.flush();
    }
}
pub fn scan_desktop(root: &Path) -> Result<Vec<PathBuf>> {
    let mut pending = vec![(root.to_path_buf(), 0)];
    let mut nodes = Vec::new();
    while let Some((directory, depth)) = pending.pop() {
        if depth >= MAX_CONTAINER_DEPTH {
            continue;
        }
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(e)
                if directory != root
                    && matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                    ) =>
            {
                continue
            }
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let entry = entry?;
            if nodes.len() >= 10000 {
                return Err("Desktop exceeds the 10000 tracked node limit".into());
            }
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                pending.push((path.clone(), depth + 1));
            }
            nodes.push(path);
        }
    }
    nodes.sort();
    Ok(nodes)
}

pub fn scan_home_directories(home: &Path, desktop: &Path) -> Result<Vec<PathBuf>> {
    let mut pending = vec![(home.to_path_buf(), 1)];
    let mut directories = Vec::new();
    while let Some((directory, depth)) = pending.pop() {
        if depth >= MAX_CONTAINER_DEPTH {
            continue;
        }
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(e)
                if directory != home
                    && matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                    ) =>
            {
                continue
            }
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path == desktop || entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let kind = entry.file_type()?;
            if !kind.is_dir() && !kind.is_file() {
                continue;
            }
            if directories.len() >= 10000 {
                return Err("Home exceeds the 10000 tracked node limit".into());
            }
            if kind.is_dir() {
                pending.push((path.clone(), depth + 1));
            }
            directories.push(path);
        }
    }
    directories.sort();
    Ok(directories)
}

fn ding_is_enabled(list: &str) -> bool {
    list.split(|c: char| !c.is_ascii_alphanumeric() && c != '@' && c != '.' && c != '-')
        .any(|item| item.eq_ignore_ascii_case("ding@rastersoft.com"))
}

pub fn ding_home_enabled() -> bool {
    let Ok(home_setting) = Command::new("gsettings")
        .args(["get", "org.gnome.shell.extensions.ding", "show-home"])
        .output()
    else {
        return false;
    };
    if !home_setting.status.success()
        || String::from_utf8_lossy(&home_setting.stdout).trim() != "true"
    {
        return false;
    }
    if let Ok(enabled) = Command::new("gnome-extensions")
        .args(["list", "--enabled"])
        .output()
    {
        if enabled.status.success() {
            return ding_is_enabled(&String::from_utf8_lossy(&enabled.stdout));
        }
    }
    Command::new("gsettings")
        .args(["get", "org.gnome.shell", "enabled-extensions"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .is_some_and(|output| ding_is_enabled(&String::from_utf8_lossy(&output.stdout)))
}

pub fn resolve_desktop_path(configured: &str) -> Result<PathBuf> {
    if configured == "~/Desktop" {
        if let Ok(output) = Command::new("xdg-user-dir").arg("DESKTOP").output() {
            if output.status.success() {
                let path = String::from_utf8_lossy(&output.stdout);
                let path = path.trim();
                if !path.is_empty() && Path::new(path).is_absolute() {
                    return Ok(PathBuf::from(path));
                }
            }
        }
    }
    if let Some(rest) = configured.strip_prefix("~/") {
        return Ok(PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?).join(rest));
    }
    Ok(PathBuf::from(configured))
}

fn parse_icon_coordinate(value: &str) -> Option<(i32, i32)> {
    let value = value.trim().trim_matches('"').trim_matches('\'');
    let (x, y) = value.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

fn parse_gio_icon_positions(output: &str, paths: &[PathBuf]) -> HashMap<PathBuf, (i32, i32)> {
    let requested: HashSet<_> = paths.iter().collect();
    let mut current: Option<PathBuf> = None;
    let mut positions: HashMap<PathBuf, (u8, (i32, i32))> = HashMap::new();
    for line in output.lines() {
        if line.starts_with("uri: ") {
            current = None;
        } else if let Some(path) = line.strip_prefix("local path: ") {
            let path = PathBuf::from(path);
            current = requested.contains(&path).then_some(path);
        } else if let Some(path) = &current {
            let attribute = line.trim();
            let candidates = [
                ("metadata::desktop-icon-position:", 0),
                ("metadata::nautilus-icon-position:", 1),
                ("metadata::nemo-icon-position:", 2),
            ];
            for (name, priority) in candidates {
                if let Some(value) = attribute.strip_prefix(name) {
                    if let Some(center) = parse_icon_coordinate(value) {
                        if positions.get(path).is_none_or(|(old, _)| priority < *old) {
                            positions.insert(path.clone(), (priority, center));
                        }
                    }
                }
            }
        }
    }
    positions
        .into_iter()
        .map(|(path, (_, center))| (path, center))
        .collect()
}

fn query_gio_icon_positions(paths: &[PathBuf]) -> HashMap<PathBuf, (i32, i32)> {
    let mut positions = HashMap::new();
    for batch in paths.chunks(64) {
        let output = Command::new("gio")
            .args(["info", "-a", "metadata::*", "--"])
            .args(batch)
            .output();
        if let Ok(output) = output {
            positions.extend(parse_gio_icon_positions(
                &String::from_utf8_lossy(&output.stdout),
                batch,
            ));
        }
    }
    positions
}

#[derive(Default, Clone, PartialEq, Eq)]
pub struct PreferredFolders {
    pub bookmarks: Vec<PathBuf>,
    pub starred: Vec<PathBuf>,
}

fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    let raw = raw.strip_prefix("localhost").unwrap_or(raw);
    if !raw.starts_with('/') {
        return None;
    }
    let mut decoded = Vec::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let value = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            decoded.push(u8::from_str_radix(value, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Some(PathBuf::from(String::from_utf8(decoded).ok()?))
}

fn parse_bookmarks(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter_map(file_uri_path)
        .collect()
}

fn parse_user_dirs(text: &str, home: &Path) -> Vec<PathBuf> {
    const KEYS: [&str; 5] = [
        "XDG_DOCUMENTS_DIR",
        "XDG_DOWNLOAD_DIR",
        "XDG_PICTURES_DIR",
        "XDG_VIDEOS_DIR",
        "XDG_MUSIC_DIR",
    ];
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.trim().split_once('=')?;
            if !KEYS.contains(&key) {
                return None;
            }
            let value = value.trim().trim_matches('"');
            if let Some(relative) = value
                .strip_prefix("$HOME/")
                .or_else(|| value.strip_prefix("${HOME}/"))
            {
                Some(home.join(relative))
            } else if value == "$HOME" || value == "${HOME}" {
                Some(home.to_path_buf())
            } else if value.starts_with('/') {
                Some(PathBuf::from(value))
            } else {
                None
            }
        })
        .collect()
}

fn parse_tracker_starred(text: &str) -> Vec<PathBuf> {
    text.split_whitespace()
        .filter_map(|field| {
            let field = field.trim_matches(|c: char| matches!(c, '|' | '"' | '<' | '>' | ';'));
            file_uri_path(field)
        })
        .collect()
}

fn existing_directories(paths: &mut Vec<PathBuf>) {
    *paths = paths
        .drain(..)
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.is_dir())
        .collect();
    paths.sort();
    paths.dedup();
}

pub fn scan_preferred_folders(home: &Path) -> PreferredFolders {
    let mut bookmarks = std::fs::read_to_string(home.join(".config/gtk-3.0/bookmarks"))
        .map(|text| parse_bookmarks(&text))
        .unwrap_or_default();
    if let Ok(text) = std::fs::read_to_string(home.join(".config/user-dirs.dirs")) {
        bookmarks.extend(parse_user_dirs(&text, home));
    }
    let mut starred = Command::new("tracker3")
        .args([
            "sparql",
            "-q",
            "SELECT ?url WHERE { ?u nie:url ?url ; nao:hasTag nao:predefined-tag-favorite }",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| parse_tracker_starred(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_default();
    existing_directories(&mut bookmarks);
    existing_directories(&mut starred);
    PreferredFolders { bookmarks, starred }
}

pub struct PreferredPoller {
    last_poll: Option<Instant>,
    pending: Option<Receiver<PreferredFolders>>,
}

impl PreferredPoller {
    pub fn new() -> Self {
        Self {
            last_poll: None,
            pending: None,
        }
    }

    pub fn poll(&mut self, home: &Path) -> Option<PreferredFolders> {
        let ready = self
            .pending
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        if ready.is_some() {
            self.pending = None;
        }
        if self.pending.is_none()
            && self
                .last_poll
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(15))
        {
            let home = home.to_path_buf();
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = sender.send(scan_preferred_folders(&home));
            });
            self.pending = Some(receiver);
            self.last_poll = Some(Instant::now());
        }
        ready
    }
}

pub struct IconPoller {
    last_poll: Option<Instant>,
    pending: Option<Receiver<HashMap<PathBuf, (i32, i32)>>>,
}

impl IconPoller {
    pub fn new() -> Self {
        Self {
            last_poll: None,
            pending: None,
        }
    }

    pub fn poll(
        &mut self,
        desktop: &Path,
        nodes: &[PathBuf],
        home: Option<&Path>,
    ) -> Option<HashMap<PathBuf, (i32, i32)>> {
        let ready = self
            .pending
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        if ready.is_some() {
            self.pending = None;
        }
        if self.pending.is_none()
            && self
                .last_poll
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(2))
        {
            let mut paths: Vec<_> = nodes
                .iter()
                .filter(|path| path.parent() == Some(desktop))
                .cloned()
                .collect();
            if let Some(home) = home {
                paths.push(home.to_path_buf());
            }
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = sender.send(query_gio_icon_positions(&paths));
            });
            self.pending = Some(receiver);
            self.last_poll = Some(Instant::now());
        }
        ready
    }
}

pub struct DesktopWatcher {
    watcher: RecommendedWatcher,
    rx: Receiver<notify::Result<notify::Event>>,
    opens: inotify::Inotify,
    directories: HashMap<inotify::WatchDescriptor, PathBuf>,
    root: PathBuf,
    home: Option<PathBuf>,
    desktop: PathBuf,
}
impl DesktopWatcher {
    #[cfg(test)]
    pub fn new(path: &Path) -> Result<Self> {
        Self::new_with_home(path, None)
    }

    pub fn new_with_home(path: &Path, home: Option<&Path>) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let watcher = notify::recommended_watcher(move |event| {
            let _ = tx.send(event);
        })?;
        let mut result = Self {
            watcher,
            rx,
            opens: inotify::Inotify::init()?,
            directories: HashMap::new(),
            root: path.to_path_buf(),
            home: home.map(Path::to_path_buf),
            desktop: path.to_path_buf(),
        };
        result.refresh_watches()?;
        Ok(result)
    }

    fn refresh_watches(&mut self) -> Result<()> {
        let mut desired = HashSet::from([self.root.clone()]);
        desired.extend(scan_desktop(&self.root)?.into_iter().filter(|p| {
            !p.is_symlink()
                && p.is_dir()
                && p.strip_prefix(&self.root).is_ok_and(|relative| {
                    relative.components().count() < MAX_CONTAINER_DEPTH as usize
                })
        }));
        if let Some(home) = &self.home {
            desired.insert(home.clone());
            desired.extend(
                scan_home_directories(home, &self.desktop)?
                    .into_iter()
                    .filter(|path| {
                        path.strip_prefix(home).is_ok_and(|relative| {
                            relative.components().count() < (MAX_CONTAINER_DEPTH - 1) as usize
                        })
                    }),
            );
        }
        let obsolete: Vec<_> = self
            .directories
            .iter()
            .filter(|(_, path)| !desired.contains(*path))
            .map(|(wd, path)| (wd.clone(), path.clone()))
            .collect();
        for (wd, path) in obsolete {
            let _ = self.watcher.unwatch(&path);
            let _ = self.opens.rm_watch(wd.clone());
            self.directories.remove(&wd);
        }
        for path in desired {
            if self.directories.values().any(|p| p == &path) {
                continue;
            }
            self.watcher.watch(&path, RecursiveMode::NonRecursive)?;
            let wd = self.opens.add_watch(&path, inotify::WatchMask::OPEN)?;
            self.directories.insert(wd, path);
        }
        Ok(())
    }
}
impl FileWatcher for DesktopWatcher {
    fn events(&mut self) -> Result<Vec<FileEvent>> {
        let mut result = vec![];
        let mut refresh = false;
        for event in self.rx.try_iter().take(1024) {
            let event = event?;
            match event.kind {
                EventKind::Access(AccessKind::Open(
                    AccessMode::Any | AccessMode::Read | AccessMode::Write | AccessMode::Execute,
                )) => {
                    result.extend(
                        event
                            .paths
                            .into_iter()
                            .filter(|p| p.is_file())
                            .map(FileEvent::Open),
                    );
                }
                EventKind::Remove(_) => {
                    result.extend(event.paths.into_iter().map(FileEvent::Removed));
                    refresh = true;
                }
                EventKind::Create(_) | EventKind::Modify(notify::event::ModifyKind::Name(_)) => {
                    result.extend(event.paths.into_iter().map(FileEvent::Modified));
                    result.push(FileEvent::Changed);
                    refresh = true;
                }
                EventKind::Modify(_) => {
                    result.extend(event.paths.into_iter().map(FileEvent::Modified));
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
                        refresh = true;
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
        if refresh {
            self.refresh_watches()?;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workarea_and_bottom_panel_strut_keep_desktop_above_taskbar() {
        let screen = Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let work = workarea_rect(&[0, 0, 1920, 1080, 0, 0, 1920, 1040], 1, screen);
        assert_eq!(
            work,
            Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1040
            }
        );
        let mut strut = [0; 12];
        strut[3] = 60;
        strut[10] = 0;
        strut[11] = 1919;
        let free = largest_unblocked_rect(screen, &strut_rects(&strut, screen));
        assert_eq!(
            free,
            Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1020
            }
        );
        assert_eq!(
            largest_unblocked_rect(work, &strut_rects(&strut, screen)),
            free
        );
    }

    #[test]
    fn left_button_is_observed_without_grabbing() {
        assert!(observes_feeding_click(1));
        assert!(!observes_feeding_click(2));
        assert!(!observes_feeding_click(3));
    }

    #[test]
    fn sprite_wave_pitch_and_mirroring_keep_glyphs_upright() {
        assert_eq!(rotated_offset(0, 3, 6., (1., 0.)), (-6., 0.));
        let up = visual_heading(0., -100., false);
        let down_left = visual_heading(-1., 100., true);
        assert!(up.1 / up.0 >= -MAX_VISUAL_SLOPE - 1e-5);
        assert!((down_left.1 / down_left.0).abs() <= MAX_VISUAL_SLOPE + 1e-5);
        assert!(up.0.abs() > 0.7 && down_left.0.abs() > 0.7);
        assert_eq!(mirrored_glyph('❯', true), '❮');
        assert_eq!(mirrored_glyph('◢', true), '◣');
        assert_eq!(mirrored_glyph('❯', false), '❯');
        assert_ne!(
            wave_anchor_offset(0, 5, 6., 0., 0., up),
            wave_anchor_offset(0, 5, 6., 0., 0.2, up)
        );
        assert_eq!(scale_bucket(0.75), 0);
        assert_eq!(scale_bucket(1.0), 1);
        assert_eq!(scale_bucket(1.45), 2);
        assert_ne!(
            procedural_glyph_id('\u{20000}', 0),
            procedural_glyph_id('\0', 1)
        );
        assert!(make_glyph_raster('◈', 2)
            .data
            .iter()
            .any(|&alpha| alpha > 0));
    }

    #[test]
    fn snout_follows_level_upward_and_downward_pitch_in_both_directions() {
        for (vx, vy, left, expected) in [
            (100., 0., false, '❯'),
            (100., -20., false, '❯'),
            (100., 20., false, '❯'),
            (100., -40., false, '◥'),
            (100., 40., false, '◢'),
            (-100., 0., true, '❮'),
            (-100., -40., true, '◤'),
            (-100., 40., true, '◣'),
        ] {
            let heading = visual_heading(vx, vy, left);
            assert_eq!(head_glyph(heading, left, '❯'), expected);
            assert!(make_glyph_raster(expected, 1)
                .data
                .iter()
                .any(|&alpha| alpha > 0));
        }
        let steep = visual_heading(1., -100., false);
        assert!((steep.1 / steep.0 + 1.).abs() < 1e-5);
        assert_eq!(head_glyph(steep, false, '❯'), '◥');
        assert_eq!(head_glyph(visual_heading(0., 0., false), false, '❯'), '❯');
    }

    // Protocol tests inspect controlled synthetic X11 windows, not desktop coverage.
    fn test_overlay() -> LinuxOverlay {
        let (conn, index) = x11rb::connect(None).unwrap();
        LinuxOverlay::from_connection(conn, index).unwrap()
    }

    #[test]
    fn gio_metadata_parses_multiple_icons_and_prefers_desktop_position() {
        let paths = vec![
            PathBuf::from("/home/test/Desktop/HoCa"),
            PathBuf::from("/home/test/Desktop/Other"),
        ];
        let output = "uri: file:///home/test/Desktop/HoCa\nlocal path: /home/test/Desktop/HoCa\nattributes:\n  metadata::nautilus-icon-position: 100,200\n  metadata::desktop-icon-position: \"420,250\"\nuri: file:///home/test/Desktop/Other\nlocal path: /home/test/Desktop/Other\nattributes:\n  metadata::nemo-icon-position: 60, 150\n";
        let positions = parse_gio_icon_positions(output, &paths);
        assert_eq!(positions.get(&paths[0]), Some(&(420, 250)));
        assert_eq!(positions.get(&paths[1]), Some(&(60, 150)));
        assert_eq!(parse_icon_coordinate("invalid"), None);
        assert_eq!(parse_icon_coordinate("\"-20, 300\""), Some((-20, 300)));
    }

    #[test]
    fn virtual_home_metadata_and_ding_settings_are_recognized() {
        let home = PathBuf::from("/home/test");
        let output = "uri: file:///home/test\nlocal path: /home/test\nattributes:\n  metadata::desktop-icon-position: 600,240\n";
        assert_eq!(
            parse_gio_icon_positions(output, std::slice::from_ref(&home)).get(&home),
            Some(&(600, 240))
        );
        assert!(home_from_title("Home - Files", &home));
        assert!(home_from_title("test", &home));
        assert!(!home_from_title("Projects - Files", &home));
        assert!(ding_is_enabled(
            "['ding@rastersoft.com', 'ubuntu-dock@ubuntu.com']"
        ));
        assert!(!ding_is_enabled("['ubuntu-dock@ubuntu.com']"));
    }

    #[test]
    fn home_scan_only_tracks_visible_directories_through_depth_four() {
        let home = std::env::temp_dir().join(format!("khoai-fish-home-{}", std::process::id()));
        let desktop = home.join("Desktop");
        std::fs::create_dir_all(desktop.join("Folder")).unwrap();
        std::fs::create_dir_all(home.join("Projects/a/b/c")).unwrap();
        std::fs::create_dir_all(home.join(".cache/hidden")).unwrap();
        std::fs::write(home.join("notes.txt"), b"notes").unwrap();
        let directories = scan_home_directories(&home, &desktop).unwrap();
        assert!(directories.contains(&home.join("Projects/a/b")));
        assert!(!directories.contains(&home.join("Projects/a/b/c")));
        assert!(!directories.contains(&desktop));
        assert!(!directories.contains(&home.join(".cache")));
        assert!(directories.contains(&home.join("notes.txt")));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn custom_desktop_path_is_preserved() {
        assert_eq!(
            resolve_desktop_path("/tmp/custom-desktop").unwrap(),
            PathBuf::from("/tmp/custom-desktop")
        );
    }

    #[test]
    fn wayland_sessions_are_rejected_before_creating_an_overlay() {
        assert!(wayland_session(Some("wayland"), true));
        assert!(wayland_session(Some("WAYLAND"), false));
        assert!(wayland_session(None, true));
        assert!(wayland_session(Some(""), true));
        assert!(!wayland_session(Some("x11"), false));
        assert!(!wayland_session(Some("x11"), true)); // Server extension still checked.
        assert!(!wayland_session(None, false));
    }

    #[test]
    fn root_tree_fallback_and_unlisted_windows_keep_their_z_order() {
        let tree = [
            StackedClient {
                window: 1,
                frame: 101,
            },
            StackedClient {
                window: 2,
                frame: 102,
            },
            StackedClient {
                window: 3,
                frame: 3,
            },
            StackedClient {
                window: 4,
                frame: 104,
            },
        ];
        assert_eq!(merge_stacking(&[], &tree), tree);
        assert_eq!(merge_stacking(&[1, 2, 4], &tree), tree); // Unlisted panel between clients.
        assert_eq!(merge_stacking(&[1, 99, 2, 4], &tree), tree); // Closed client omitted.
    }

    #[test]
    fn only_exact_file_manager_classes_match() {
        for class in [
            "Thunar",
            "NAUTILUS",
            "org.gnome.Nautilus",
            "Dolphin",
            "Nemo",
            "PCManFM",
            "Caja",
        ] {
            assert!(is_file_manager(format!("instance\0{class}\0").as_bytes()));
        }
        for class in [
            b"code\0Code\0".as_slice(),
            b"firefox\0Firefox\0",
            b"terminal\0Terminal\0",
            b"fake-thunar\0fake-thunar\0",
            b"nemo-desktop\0Nemo-desktop\0",
        ] {
            assert!(!is_file_manager(class));
        }
    }

    #[test]
    fn ding_desktop_identity_does_not_classify_other_gjs_windows() {
        assert!(is_desktop_surface(true, false, b"gjs\0Gjs\0", ""));
        assert!(is_desktop_surface(false, false, b"ding\0Ding\0", ""));
        assert!(is_desktop_surface(
            false,
            false,
            b"gjs\0Gjs\0",
            "@!0,0;BDHF"
        ));
        assert!(is_desktop_surface(
            false,
            false,
            b"gjs\0Gjs\0",
            "@!1080,0;BDHF"
        ));
        assert!(is_desktop_surface(
            false,
            false,
            b"xfdesktop\0Xfdesktop\0",
            ""
        ));
        assert!(!is_desktop_surface(false, false, b"gjs\0Gjs\0", "Home"));
        assert!(!is_desktop_surface(
            false,
            true,
            b"org.gnome.Nautilus\0Org.gnome.Nautilus\0",
            "Home"
        ));
        assert!(!is_desktop_surface(
            false,
            true,
            b"org.gnome.Nautilus\0Org.gnome.Nautilus\0",
            "@!0,0;BDHF"
        ));
    }

    #[test]
    fn folder_titles_resolve_unambiguously_under_desktop() {
        let root = Path::new("/home/test/Desktop");
        let directories = vec![
            root.join("work"),
            root.join("a/shared"),
            root.join("b/shared"),
        ];
        assert_eq!(
            folder_from_title("work - Thunar", root, &directories),
            Some(root.join("work"))
        );
        assert_eq!(
            folder_from_title("/home/test/Desktop/a/shared - Files", root, &directories),
            Some(root.join("a/shared"))
        );
        assert_eq!(folder_from_title("shared - Nemo", root, &directories), None);
        assert_eq!(
            folder_from_title("Desktop - Files", root, &directories),
            Some(root.to_path_buf())
        );
        assert_eq!(
            folder_from_title("Downloads - Dolphin", root, &directories),
            None
        );
    }

    #[test]
    fn preferred_sources_parse_paths_and_nautilus_collections() {
        assert_eq!(
            file_uri_path("file:///home/test/My%20Work"),
            Some("/home/test/My Work".into())
        );
        assert_eq!(file_uri_path("file://remotehost/folder"), None);
        assert_eq!(
            parse_bookmarks("file:///home/test/projects Projects\nhttps://example.com ignored\n"),
            vec![PathBuf::from("/home/test/projects")]
        );
        assert_eq!(parse_user_dirs("XDG_DOCUMENTS_DIR=\"$HOME/Documents\"\nXDG_DOWNLOAD_DIR=\"${HOME}/Downloads\"\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"", Path::new("/home/test")), vec![PathBuf::from("/home/test/Documents"), PathBuf::from("/home/test/Downloads")]);
        assert_eq!(
            parse_tracker_starred("url\n| file:///home/test/Star%20Folder |"),
            vec![PathBuf::from("/home/test/Star Folder")]
        );
        assert_eq!(
            nautilus_collection_from_title("Starred - Files"),
            Some(STARRED_COLLECTION.into())
        );
        assert_eq!(
            nautilus_collection_from_title("Recent"),
            Some(RECENT_COLLECTION.into())
        );
        assert_eq!(
            folder_from_title(
                "projects - Files",
                Path::new("/home/test/Desktop"),
                &[PathBuf::from("/home/test/projects")]
            ),
            Some(PathBuf::from("/home/test/projects"))
        );
    }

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
    fn dirty_rectangles_pad_clip_and_merge_motion() {
        let screen = Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        assert_eq!(
            padded_dirty(
                screen,
                Rect {
                    x: 0,
                    y: 0,
                    w: 10,
                    h: 10
                }
            ),
            Some(Rect {
                x: 0,
                y: 0,
                w: 14,
                h: 14
            })
        );
        let mut dirty = vec![
            Rect {
                x: 100,
                y: 100,
                w: 30,
                h: 20,
            },
            Rect {
                x: 120,
                y: 100,
                w: 30,
                h: 20,
            },
            Rect {
                x: 500,
                y: 500,
                w: 10,
                h: 10,
            },
        ];
        merge_dirty(&mut dirty);
        assert_eq!(dirty.len(), 2);
        assert!(dirty.contains(&Rect {
            x: 100,
            y: 100,
            w: 50,
            h: 20
        }));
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
    fn reparented_untyped_clients_use_screen_geometry_and_tree_fallback() {
        use x11rb::wrapper::ConnectionExt as _;
        let mut overlay = test_overlay();
        overlay.set_debug_windows(true);
        let conn = &overlay.conn;
        let frame = conn.generate_id().unwrap();
        let client = conn.generate_id().unwrap();
        conn.create_window(
            0,
            frame,
            overlay.root,
            140,
            160,
            314,
            236,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().override_redirect(1),
        )
        .unwrap()
        .check()
        .unwrap();
        conn.create_window(
            0,
            client,
            frame,
            7,
            29,
            300,
            200,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new(),
        )
        .unwrap()
        .check()
        .unwrap();
        conn.change_property8(
            PropMode::REPLACE,
            client,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"code\0Code\0",
        )
        .unwrap();
        conn.change_property32(
            PropMode::REPLACE,
            client,
            overlay.window_atoms.frame_extents,
            AtomEnum::CARDINAL,
            &[7, 7, 29, 7],
        )
        .unwrap();
        conn.map_window(client).unwrap();
        conn.map_window(frame).unwrap().check().unwrap();
        let geometry = conn.get_geometry(client).unwrap().reply().unwrap();
        assert_eq!((geometry.x, geometry.y), (7, 29));
        let (window, pool) = overlay
            .inspect_window(client, Some(frame), None, Path::new("/tmp"))
            .unwrap()
            .unwrap();
        assert_eq!(
            window.bounds,
            Rect {
                x: 140,
                y: 160,
                w: 314,
                h: 236
            }
        );
        assert!(!window.is_desktop);
        assert!(pool.is_none());
        let tree = overlay.root_stacking(&HashSet::new()).unwrap();
        assert!(tree.contains(&StackedClient {
            window: client,
            frame
        }));
        assert!(!tree
            .iter()
            .any(|c| c.window == overlay.window || c.frame == overlay.window));
        assert!(merge_stacking(&[], &tree).contains(&StackedClient {
            window: client,
            frame
        }));
        // A classed WM frame must not replace an EWMH-listed application client.
        conn.change_property8(
            PropMode::REPLACE,
            frame,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"xfwm4\0Xfwm4\0",
        )
        .unwrap();
        let tree = overlay.root_stacking(&HashSet::from([client])).unwrap();
        assert!(tree.contains(&StackedClient {
            window: client,
            frame
        }));
        assert!(!tree.iter().any(|c| c.window == frame));
        overlay
            .debug_window(
                StackedClient {
                    window: client,
                    frame,
                },
                0,
                Some(&(window.clone(), None)),
            )
            .unwrap();
        // Missing extents still use the translated outer frame.
        conn.delete_property(client, overlay.window_atoms.frame_extents)
            .unwrap();
        let (window, _) = overlay
            .inspect_window(client, Some(frame), None, Path::new("/tmp"))
            .unwrap()
            .unwrap();
        assert_eq!(
            window.bounds,
            Rect {
                x: 140,
                y: 160,
                w: 314,
                h: 236
            }
        );
        // An untyped file manager is NORMAL too, and its pane remains client-relative.
        conn.change_property8(
            PropMode::REPLACE,
            client,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"thunar\0Thunar\0",
        )
        .unwrap();
        conn.change_property8(
            PropMode::REPLACE,
            client,
            overlay.name_atom,
            AtomEnum::STRING,
            b"Desktop - Thunar",
        )
        .unwrap();
        let (_, pool) = overlay
            .inspect_window(client, Some(frame), None, Path::new("/tmp"))
            .unwrap()
            .unwrap();
        assert_eq!(
            pool.unwrap().bounds,
            Rect {
                x: 147,
                y: 225,
                w: 300,
                h: 164
            }
        );
        conn.unmap_window(frame).unwrap().check().unwrap();
        assert!(overlay
            .inspect_window(client, Some(frame), None, Path::new("/tmp"))
            .unwrap()
            .is_none());
        assert!(!overlay
            .root_stacking(&HashSet::new())
            .unwrap()
            .iter()
            .any(|c| c.window == client || c.frame == frame));
        conn.destroy_window(frame).unwrap().check().unwrap();
    }

    #[test]
    #[ignore = "requires a live composited X11 display"]
    fn window_metadata_filters_apps_hidden_windows_and_desktop_surfaces() {
        use x11rb::wrapper::ConnectionExt as _;
        let overlay = test_overlay();
        let conn = &overlay.conn;
        let id = conn.generate_id().unwrap();
        conn.create_window(
            0,
            id,
            overlay.root,
            100,
            100,
            300,
            200,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().override_redirect(1),
        )
        .unwrap()
        .check()
        .unwrap();
        conn.change_property32(
            PropMode::REPLACE,
            id,
            overlay.window_atoms.window_type,
            AtomEnum::ATOM,
            &[overlay.window_atoms.normal],
        )
        .unwrap();
        conn.change_property8(
            PropMode::REPLACE,
            id,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"thunar\0Thunar\0",
        )
        .unwrap();
        conn.change_property8(
            PropMode::REPLACE,
            id,
            overlay.name_atom,
            AtomEnum::STRING,
            b"Desktop - Thunar",
        )
        .unwrap();
        conn.change_property32(
            PropMode::REPLACE,
            id,
            overlay.window_atoms.frame_extents,
            AtomEnum::CARDINAL,
            &[2, 2, 24, 2],
        )
        .unwrap();
        conn.map_window(id).unwrap().check().unwrap();
        let (window, pool) = overlay
            .inspect_window(id, None, Some(0), Path::new("/tmp"))
            .unwrap()
            .unwrap();
        assert_eq!(
            window.bounds,
            Rect {
                x: 98,
                y: 76,
                w: 304,
                h: 226
            }
        );
        let pool = pool.unwrap();
        assert_eq!(pool.target_path, Path::new("/tmp"));
        assert_eq!(
            pool.bounds,
            Rect {
                x: 100,
                y: 136,
                w: 300,
                h: 164
            }
        );
        conn.change_property8(
            PropMode::REPLACE,
            id,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"code\0Code\0",
        )
        .unwrap();
        let (window, pool) = overlay
            .inspect_window(id, None, Some(0), Path::new("/tmp"))
            .unwrap()
            .unwrap();
        assert!(pool.is_none());
        assert!(!window.is_desktop);
        conn.change_property32(
            PropMode::REPLACE,
            id,
            overlay.window_atoms.state,
            AtomEnum::ATOM,
            &[overlay.window_atoms.hidden],
        )
        .unwrap();
        assert!(overlay
            .inspect_window(id, None, Some(0), Path::new("/tmp"))
            .unwrap()
            .is_none());
        conn.delete_property(id, overlay.window_atoms.state)
            .unwrap();
        conn.change_property32(
            PropMode::REPLACE,
            id,
            overlay.window_atoms.workspace,
            AtomEnum::CARDINAL,
            &[1],
        )
        .unwrap();
        assert!(overlay
            .inspect_window(id, None, Some(0), Path::new("/tmp"))
            .unwrap()
            .is_none());
        conn.delete_property(id, overlay.window_atoms.workspace)
            .unwrap();
        conn.change_property32(
            PropMode::REPLACE,
            id,
            overlay.window_atoms.window_type,
            AtomEnum::ATOM,
            &[overlay.window_atoms.desktop],
        )
        .unwrap();
        let (window, pool) = overlay
            .inspect_window(id, None, Some(0), Path::new("/tmp"))
            .unwrap()
            .unwrap();
        assert!(window.is_desktop);
        assert!(pool.is_none());
        conn.destroy_window(id).unwrap().check().unwrap();
    }

    #[test]
    #[ignore = "requires a live composited X11 display"]
    fn argb_frames_clear_old_pixels_without_bounding_shape() {
        let mut overlay = test_overlay();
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
        overlay
            .conn
            .change_gc(
                overlay.transfer_gc,
                &ChangeGCAux::new()
                    .function(GX::COPY)
                    .plane_mask(u32::MAX)
                    .foreground(0),
            )
            .unwrap();
        overlay
            .conn
            .poly_fill_rectangle(
                overlay.back_pixmap,
                overlay.transfer_gc,
                &[Rectangle {
                    x: 0,
                    y: 0,
                    width: overlay.bounds.w as u16,
                    height: overlay.bounds.h as u16,
                }],
            )
            .unwrap();
        overlay
            .draw_fish(
                &world.fish[0],
                &world.species[0],
                world.fish_visible_regions(&world.fish[0]),
            )
            .unwrap();
        assert_eq!(pixels(&overlay), first);
        // Clip through the middle of a glyph, rather than hiding just its anchor.
        let editor = ScreenWindow {
            window_id: 99,
            bounds: Rect {
                x: 55,
                y: 0,
                w: 100,
                h: 100,
            },
            is_desktop: false,
        };
        world.sync_visibility(std::slice::from_ref(&editor));
        overlay
            .conn
            .change_gc(
                overlay.transfer_gc,
                &ChangeGCAux::new()
                    .function(GX::COPY)
                    .plane_mask(u32::MAX)
                    .foreground(0),
            )
            .unwrap();
        overlay
            .conn
            .poly_fill_rectangle(
                overlay.back_pixmap,
                overlay.transfer_gc,
                &[Rectangle {
                    x: 0,
                    y: 0,
                    width: overlay.bounds.w as u16,
                    height: overlay.bounds.h as u16,
                }],
            )
            .unwrap();
        let fish = &world.fish[0];
        let species = &world.species[0];
        overlay
            .draw_fish(fish, species, world.fish_visible_regions(fish))
            .unwrap();
        // No final erase pass has run: zero occluded pixels proves the drawing GC clips them.
        let clipped = pixels(&overlay);
        for (index, &pixel) in clipped.iter().enumerate() {
            let x = 40 + (index % 80) as i32;
            if x >= 55 {
                assert_eq!(pixel, 0, "No sprite strokes may appear over an editor");
            } else {
                assert_eq!(pixel, first[index]);
            }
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
            "The overlay must remain click-through"
        );
        world.feed(60., 50.);
        assert!(world.food.is_empty());
        world.sync_visibility(&[]);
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
        assert!(!overlay.has_visible_sprites());
        overlay.render(&world).unwrap();
        assert!(pixels(&overlay).iter().all(|&p| p == 0));
        let input = overlay
            .conn
            .shape_get_rectangles(overlay.window, shape::SK::INPUT)
            .unwrap()
            .reply()
            .unwrap();
        assert!(
            input.rectangles.is_empty(),
            "The overlay must remain click-through after redraw"
        );
        overlay.input().unwrap();
    }

    #[test]
    fn scan_and_watch_stop_at_depth_four_and_follow_directory_renames() {
        let root = std::env::temp_dir().join(format!("khoai-fish-depth-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a/b/c/d")).unwrap();
        let tracked = root.join("a/b/c/file.txt");
        let excluded = root.join("a/b/c/d/deep.txt");
        std::fs::write(&tracked, b"tracked").unwrap();
        std::fs::write(&excluded, b"excluded").unwrap();
        let nodes = scan_desktop(&root).unwrap();
        assert!(nodes.contains(&tracked));
        assert!(nodes.contains(&root.join("a/b/c/d")));
        assert!(!nodes.contains(&excluded));
        let mut watcher = DesktopWatcher::new(&root).unwrap();
        assert!(watcher.directories.values().all(|p| p
            .strip_prefix(&root)
            .unwrap()
            .components()
            .count()
            < 4));
        std::fs::File::open(&tracked).unwrap();
        assert!(watcher
            .events()
            .unwrap()
            .iter()
            .any(|e| matches!(e, FileEvent::Open(p) if p == &tracked)));
        std::fs::rename(root.join("a"), root.join("renamed")).unwrap();
        let mut changed = false;
        for _ in 0..50 {
            changed |= watcher
                .events()
                .unwrap()
                .iter()
                .any(|e| matches!(e, FileEvent::Changed | FileEvent::Removed(_)));
            if watcher
                .directories
                .values()
                .any(|p| p == &root.join("renamed/b/c"))
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(changed);
        assert!(watcher
            .directories
            .values()
            .any(|p| p == &root.join("renamed/b/c")));
        let renamed_file = root.join("renamed/b/c/file.txt");
        std::fs::File::open(&renamed_file).unwrap();
        assert!(watcher
            .events()
            .unwrap()
            .iter()
            .any(|e| matches!(e, FileEvent::Open(p) if p == &renamed_file)));
        drop(watcher);
        std::fs::remove_dir_all(root).unwrap();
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
