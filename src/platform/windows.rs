use super::*;
use crate::core::{
    config::{AllowedAppClass, WindowMode},
    sprite::{head_glyph, mirrored_glyph, visual_heading, wave_anchor_offset},
    types::{Fish, Species},
    usage,
    world::ScreenWindow,
};
use crate::platform::AppWindowInfo;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::{c_void, OsString},
    fs, io,
    mem::{size_of, zeroed},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        mpsc::{self, Receiver},
        Arc, Mutex,
    },
    time::Instant,
};
use windows_sys::core::GUID;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, POINT, RECT, SIZE},
    Graphics::{Dwm::*, Gdi::*},
    System::{
        Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED, STGM_READ,
        },
        Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory},
        LibraryLoader::{GetModuleHandleW, GetProcAddress},
        Memory::{
            VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
        },
        Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
        },
    },
    UI::{
        Controls::{LVIR_ICON, LVITEMW, LVM_GETITEMCOUNT, LVM_GETITEMRECT, LVM_GETITEMTEXTW},
        HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        Input::KeyboardAndMouse::*,
        Shell::ShellLink,
        WindowsAndMessaging::*,
    },
};

pub const OVERLAY_CLASS: &str = "KhoaiFishOverlay";
const MASK_SIZE: i32 = 96;

pub fn set_process_dpi_awareness() {
    unsafe {
        let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
        let per_monitor = if user32.is_null() {
            None
        } else {
            GetProcAddress(user32, b"SetProcessDpiAwarenessContext\0".as_ptr())
        };
        let aware = per_monitor.is_some_and(|function| {
            let set_awareness: unsafe extern "system" fn(*mut std::ffi::c_void) -> i32 =
                std::mem::transmute(function);
            set_awareness(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0
        });
        if !aware {
            SetProcessDPIAware();
        }
    }
}

struct ShutdownState {
    path: PathBuf,
    bytes: Mutex<Vec<u8>>,
}

unsafe fn flush_shutdown_state(hwnd: HWND) {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ShutdownState;
    if !pointer.is_null() {
        let state = &*pointer;
        if let Ok(bytes) = state.bytes.lock() {
            if let Err(error) = World::write_state_bytes_atomic(&state.path, &bytes) {
                eprintln!("khoai-fish: state save failed: {error}");
            }
        }
    }
}

#[derive(Default)]
pub struct DesktopIcons {
    pub available: bool,
    pub positions: HashMap<PathBuf, (i32, i32)>,
    pub labels: HashMap<String, PathBuf>,
    pub virtual_paths: Vec<PathBuf>,
    pub identities: HashMap<PathBuf, String>,
}

fn shell_container(desktop: &Path, label: &str, index: usize) -> PathBuf {
    if let Some(kind) = shell_kind(label) {
        return desktop.join(format!("khoai-fish-shell-{kind}"));
    }
    let mut hash = 0xcbf29ce484222325u64;
    let identity = if label.is_empty() {
        format!("item-{index}")
    } else {
        label.to_lowercase()
    };
    for byte in identity.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    desktop.join(format!("khoai-fish-shell-{hash:016x}"))
}

pub fn is_shell_container(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("khoai-fish-shell-"))
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

struct ComSession(bool);

impl ComSession {
    fn new() -> Option<Self> {
        let result = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        if result >= 0 {
            Some(Self(true))
        } else if result == 0x80010106u32 as i32 {
            Some(Self(false))
        } else {
            None
        }
    }
}

impl Drop for ComSession {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

#[repr(C)]
struct ShellLinkVtable {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: *const c_void,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_path: unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> i32,
}

#[repr(C)]
struct PersistFileVtable {
    query_interface: *const c_void,
    add_ref: *const c_void,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_class_id: *const c_void,
    is_dirty: *const c_void,
    load: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32,
}

fn shortcut_directory(path: &Path, _com: &ComSession) -> Option<PathBuf> {
    const SHELL_LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
    const PERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);
    unsafe {
        let mut link: *mut c_void = null_mut();
        if CoCreateInstance(
            &ShellLink,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &SHELL_LINK_W,
            &mut link,
        ) < 0
            || link.is_null()
        {
            return None;
        }
        let link_vtable = &**(link as *mut *const ShellLinkVtable);
        let mut persist: *mut c_void = null_mut();
        let mut target = None;
        if (link_vtable.query_interface)(link, &PERSIST_FILE, &mut persist) >= 0
            && !persist.is_null()
        {
            let persist_vtable = &**(persist as *mut *const PersistFileVtable);
            if (persist_vtable.load)(persist, wide_path(path).as_ptr(), STGM_READ) >= 0 {
                let mut buffer = [0u16; 260];
                if (link_vtable.get_path)(
                    link,
                    buffer.as_mut_ptr(),
                    buffer.len() as i32,
                    null_mut(),
                    0,
                ) >= 0
                {
                    let end = buffer
                        .iter()
                        .position(|&ch| ch == 0)
                        .unwrap_or(buffer.len());
                    if end > 0 {
                        let resolved = PathBuf::from(OsString::from_wide(&buffer[..end]));
                        if fs::metadata(&resolved).is_ok_and(|entry| entry.is_dir()) {
                            target = Some(resolved);
                        }
                    }
                }
            }
            (persist_vtable.release)(persist);
        }
        (link_vtable.release)(link);
        target
    }
}

fn public_desktop() -> Option<PathBuf> {
    std::env::var_os("PUBLIC").map(|path| PathBuf::from(path).join("Desktop"))
}

fn profile_directory() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|path| {
        let path = PathBuf::from(path);
        path.canonicalize().unwrap_or(path)
    })
}

fn shell_kind(label: &str) -> Option<&'static str> {
    let profile = profile_directory();
    let username = std::env::var("USERNAME").ok();
    usage::windows_shell_kind(label, profile.as_deref(), username.as_deref())
}

fn is_shell_folder(label: &str) -> bool {
    shell_kind(label).is_some()
}

fn classified_icon_path(
    desktop: &Path,
    label: &str,
    com: Option<&ComSession>,
) -> Option<(PathBuf, bool)> {
    let sanitized = usage::sanitize_windows_desktop_label(label);
    let label = sanitized.as_str();
    if label.is_empty() || label == "." || label == ".." || label.contains(['/', '\\']) {
        return None;
    }
    if is_shell_folder(label) {
        return Some((shell_container(desktop, label, 0), true));
    }
    let public = public_desktop();
    let visible_extension = Path::new(label)
        .extension()
        .and_then(|value| value.to_str());
    if visible_extension
        .is_some_and(|value| value.eq_ignore_ascii_case("lnk") || value.eq_ignore_ascii_case("url"))
    {
        for root in [Some(desktop), public.as_deref()].into_iter().flatten() {
            let shortcut = root.join(label);
            if shortcut.exists() {
                if visible_extension.is_some_and(|value| value.eq_ignore_ascii_case("lnk"))
                    && com.is_some_and(|session| shortcut_directory(&shortcut, session).is_some())
                {
                    return Some(if root == desktop {
                        (shortcut, false)
                    } else {
                        (shell_container(desktop, label, 0), true)
                    });
                }
                return None;
            }
        }
        return None;
    }
    let roots = [Some(desktop), public.as_deref()];
    for root in roots.into_iter().flatten() {
        let path = root.join(label);
        if fs::metadata(&path).is_ok_and(|entry| entry.is_dir()) {
            return Some(if root == desktop {
                (path, false)
            } else {
                (shell_container(desktop, label, 0), true)
            });
        }
    }
    for root in roots.into_iter().flatten() {
        for extension in ["lnk", "url"] {
            let shortcut = root.join(format!("{label}.{extension}"));
            if shortcut.exists() {
                if extension == "lnk"
                    && com.is_some_and(|session| shortcut_directory(&shortcut, session).is_some())
                {
                    return Some(if root == desktop {
                        (shortcut, false)
                    } else {
                        (shell_container(desktop, label, 0), true)
                    });
                }
                return None;
            }
        }
    }
    None
}

fn icon_identity(desktop: &Path, label: &str, path: &Path, com: Option<&ComSession>) -> String {
    let profile = profile_directory();
    let username = std::env::var("USERNAME").ok();
    if let Some(id) = usage::windows_shell_label_id(label, profile.as_deref(), username.as_deref())
    {
        return id;
    }
    let public = public_desktop();
    for root in [Some(desktop), public.as_deref()].into_iter().flatten() {
        let direct = root.join(label);
        if direct.is_dir() {
            return usage::canonical_folder_id(&direct);
        }
        let shortcut = if label.to_lowercase().ends_with(".lnk") {
            direct
        } else {
            root.join(format!("{label}.lnk"))
        };
        if let Some(target) = com.and_then(|session| shortcut_directory(&shortcut, session)) {
            return usage::canonical_folder_id(&target);
        }
    }
    usage::canonical_folder_id(path)
}

fn last_error() -> Box<dyn std::error::Error> {
    io::Error::last_os_error().into()
}

pub fn virtual_bounds() -> Rect {
    unsafe {
        Rect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    match message {
        WM_NCHITTEST => HTTRANSPARENT as isize,
        WM_QUERYENDSESSION => {
            flush_shutdown_state(hwnd);
            1
        }
        WM_ENDSESSION => {
            flush_shutdown_state(hwnd);
            if wparam != 0 {
                PostQuitMessage(0);
            }
            0
        }
        WM_CLOSE => {
            flush_shutdown_state(hwnd);
            PostQuitMessage(0);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    pixels: *mut u8,
    width: i32,
    height: i32,
}

struct GlyphMask {
    width: i32,
    height: i32,
    coverage: Vec<u8>,
}

impl Dib {
    fn new(width: i32, height: i32) -> Result<Self> {
        if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 64_000_000 {
            return Err("Invalid overlay dimensions".into());
        }
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err(last_error());
            }
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = -height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            let mut pixels = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
            if bitmap.is_null() || pixels.is_null() {
                DeleteDC(dc);
                return Err(last_error());
            }
            let old = SelectObject(dc, bitmap);
            if old.is_null() {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return Err(last_error());
            }
            Ok(Self {
                dc,
                bitmap,
                old,
                pixels: pixels.cast(),
                width,
                height,
            })
        }
    }

    fn bytes(&mut self) -> &mut [u8] {
        unsafe {
            std::slice::from_raw_parts_mut(
                self.pixels,
                self.width as usize * self.height as usize * 4,
            )
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

pub struct WindowsOverlay {
    hwnd: HWND,
    bounds: Rect,
    frame: Dib,
    mask: Dib,
    fonts: HashMap<i32, HGDIOBJ>,
    glyphs: HashMap<(char, i32), Arc<GlyphMask>>,
    started: Instant,
    mouse_down: bool,
    paused: bool,
    shown: bool,
    allowed: Vec<AllowedAppClass>,
    shell_labels: HashMap<String, PathBuf>,
    stacking: Vec<ScreenWindow>,
    debug_windows: bool,
    shutdown_state: Option<Box<ShutdownState>>,
}

impl WindowsOverlay {
    pub fn new() -> Result<Self> {
        unsafe {
            let bounds = virtual_bounds();
            let frame = Dib::new(bounds.w, bounds.h)?;
            let mask = Dib::new(MASK_SIZE, MASK_SIZE)?;
            let name = wide(OVERLAY_CLASS);
            let instance = GetModuleHandleW(null());
            if instance.is_null() {
                return Err(last_error());
            }
            let mut class: WNDCLASSEXW = zeroed();
            class.cbSize = size_of::<WNDCLASSEXW>() as u32;
            class.lpfnWndProc = Some(window_proc);
            class.hInstance = instance;
            class.lpszClassName = name.as_ptr();
            if RegisterClassExW(&class) == 0 {
                return Err(last_error());
            }
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                name.as_ptr(),
                name.as_ptr(),
                WS_POPUP,
                bounds.x,
                bounds.y,
                bounds.w,
                bounds.h,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return Err(last_error());
            }
            SetBkMode(mask.dc, OPAQUE as i32);
            SetBkColor(mask.dc, 0);
            SetTextColor(mask.dc, 0x00ff_ffff);
            Ok(Self {
                hwnd,
                bounds,
                frame,
                mask,
                fonts: HashMap::new(),
                glyphs: HashMap::new(),
                started: Instant::now(),
                mouse_down: false,
                paused: false,
                shown: false,
                allowed: Vec::new(),
                shell_labels: HashMap::new(),
                stacking: Vec::new(),
                debug_windows: false,
                shutdown_state: None,
            })
        }
    }

    pub fn install_shutdown_state(&mut self, path: PathBuf, bytes: Vec<u8>) {
        let state = Box::new(ShutdownState {
            path,
            bytes: Mutex::new(bytes),
        });
        unsafe {
            SetWindowLongPtrW(
                self.hwnd,
                GWLP_USERDATA,
                (&*state as *const ShutdownState) as isize,
            );
        }
        self.shutdown_state = Some(state);
    }

    pub fn update_shutdown_state(&self, bytes: Vec<u8>) {
        if let Some(state) = &self.shutdown_state {
            if let Ok(mut latest) = state.bytes.lock() {
                *latest = bytes;
            }
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.paused != paused {
            self.paused = paused;
            unsafe {
                ShowWindow(self.hwnd, if paused { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
            self.shown = !paused;
        }
    }

    pub fn set_allowed_app_classes(&mut self, classes: &[AllowedAppClass]) {
        self.allowed = classes.to_vec();
    }

    pub fn set_shell_labels(&mut self, labels: HashMap<String, PathBuf>) {
        self.shell_labels = labels;
    }

    pub fn stacking(&self) -> &[ScreenWindow] {
        &self.stacking
    }

    pub fn set_debug_windows(&mut self, enabled: bool) {
        self.debug_windows = enabled;
    }

    pub fn class_for_window(&self, id: u64) -> Option<String> {
        let hwnd = id as usize as HWND;
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != 0 {
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if !process.is_null() {
                    let mut name = vec![0u16; 1024];
                    let mut length = name.len() as u32;
                    let found =
                        QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut length) != 0;
                    CloseHandle(process);
                    if found {
                        let path =
                            PathBuf::from(String::from_utf16_lossy(&name[..length as usize]));
                        if let Some(stem) = path.file_stem() {
                            return Some(stem.to_string_lossy().to_lowercase());
                        }
                    }
                }
            }
        }
        let class = window_class(hwnd);
        (!class.is_empty()).then(|| class.to_lowercase())
    }

    fn font(&mut self, height: i32) -> Result<HGDIOBJ> {
        let height = height.clamp(10, 54);
        if let Some(&font) = self.fonts.get(&height) {
            return Ok(font);
        }
        let face = wide("Segoe UI Symbol");
        let font = unsafe {
            CreateFontW(
                -height,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                ANTIALIASED_QUALITY as u32,
                0,
                face.as_ptr(),
            )
        };
        if font.is_null() {
            return Err(last_error());
        }
        self.fonts.insert(height, font);
        Ok(font)
    }

    fn pixel(&mut self, x: i32, y: i32, color: [u8; 4], clip: &[Rect]) {
        if x < self.bounds.x
            || y < self.bounds.y
            || x >= self.bounds.x + self.bounds.w
            || y >= self.bounds.y + self.bounds.h
            || !clip.iter().any(|rect| rect.contains(x as f32, y as f32))
        {
            return;
        }
        let index = ((y - self.bounds.y) as usize * self.bounds.w as usize
            + (x - self.bounds.x) as usize)
            * 4;
        let bytes = self.frame.bytes();
        let alpha = u32::from(color[3]);
        let inverse = 255 - alpha;
        for (channel, source) in [color[2], color[1], color[0]].into_iter().enumerate() {
            bytes[index + channel] =
                ((u32::from(source) * alpha + u32::from(bytes[index + channel]) * inverse) / 255)
                    .min(255) as u8;
        }
        bytes[index + 3] = (alpha + u32::from(bytes[index + 3]) * inverse / 255).min(255) as u8;
    }

    fn rasterize_glyph(&mut self, glyph: char, height: i32) -> Result<GlyphMask> {
        let font = self.font(height)?;
        let units: Vec<u16> = glyph.to_string().encode_utf16().collect();
        let mut size = SIZE { cx: 0, cy: 0 };
        unsafe {
            if GdiFlush() == 0 {
                return Err(last_error());
            }
            self.mask.bytes().fill(0);
            let old = SelectObject(self.mask.dc, font);
            let measured =
                GetTextExtentPoint32W(self.mask.dc, units.as_ptr(), units.len() as i32, &mut size);
            let drawn = ExtTextOutW(
                self.mask.dc,
                0,
                0,
                0,
                null(),
                units.as_ptr(),
                units.len() as u32,
                null(),
            );
            SelectObject(self.mask.dc, old);
            if measured == 0 || drawn == 0 {
                return Err(last_error());
            }
            if GdiFlush() == 0 {
                return Err(last_error());
            }
        }
        let width = size.cx.clamp(0, MASK_SIZE);
        let height = size.cy.clamp(0, MASK_SIZE);
        let mask = self.mask.bytes();
        let mut coverage = Vec::with_capacity(width as usize * height as usize);
        for yy in 0..height {
            for xx in 0..width {
                let index = ((yy * MASK_SIZE + xx) * 4) as usize;
                let luma = (u16::from(mask[index]) * 29
                    + u16::from(mask[index + 1]) * 150
                    + u16::from(mask[index + 2]) * 77)
                    / 256;
                coverage.push(luma as u8);
            }
        }
        Ok(GlyphMask {
            width,
            height,
            coverage,
        })
    }

    fn glyph(
        &mut self,
        glyph: char,
        x: f32,
        y: f32,
        height: i32,
        color: [u8; 4],
        clip: &[Rect],
    ) -> Result<()> {
        let key = (glyph, height);
        let raster = if let Some(raster) = self.glyphs.get(&key) {
            raster.clone()
        } else {
            let raster = Arc::new(self.rasterize_glyph(glyph, height)?);
            self.glyphs.insert(key, raster.clone());
            raster
        };
        let width = raster.width;
        let height = raster.height;
        let left = x.round() as i32 - width / 2;
        let top = y.round() as i32 - height / 2;
        for yy in 0..height {
            for xx in 0..width {
                let coverage = raster.coverage[(yy * width + xx) as usize];
                if coverage > 0 {
                    let mut rgba = color;
                    rgba[3] = ((u16::from(rgba[3]) * u16::from(coverage)) / 255) as u8;
                    self.pixel(left + xx, top + yy, rgba, clip);
                }
            }
        }
        Ok(())
    }

    fn fish(&mut self, world: &World, fish: &Fish, species: &Species) -> Result<()> {
        let clip = world.visible_regions(fish.owner_window_id);
        if clip.is_empty() || fish.dormant {
            return Ok(());
        }
        let heading = visual_heading(fish.vx, fish.vy, fish.facing_left);
        let size = (19.0 * species.visual_scale).round() as i32;
        let advance = size as f32 * 0.69;
        let sprite = if fish.flare_timer > 0.0 {
            species.flare_sprite.as_deref().unwrap_or(&species.sprite)
        } else {
            &species.sprite
        };
        let rows = std::iter::once((0_i8, sprite, species.roles.as_str())).chain(
            species
                .extra_rows
                .iter()
                .map(|row| (row.offset, row.glyphs.as_str(), row.roles.as_str())),
        );
        for (row, glyphs, roles) in rows {
            let chars: Vec<char> = glyphs.chars().collect();
            let head_index = (row == 0)
                .then(|| chars.iter().rposition(|glyph| !glyph.is_whitespace()))
                .flatten();
            for (index, &glyph) in chars.iter().enumerate() {
                if glyph.is_whitespace() {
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
                    chars.len(),
                    advance,
                    row as f32 * 10.0 * species.visual_scale,
                    fish.visual_phase,
                    heading,
                );
                if head {
                    dx += heading.0 * advance * 0.25;
                    dy += heading.1 * advance * 0.25;
                }
                let color = part_color(
                    species,
                    roles.as_bytes().get(index).copied().unwrap_or(b'B'),
                );
                self.glyph(
                    glyph,
                    fish.screen_x + dx,
                    fish.screen_y + dy,
                    size,
                    color,
                    clip,
                )?;
            }
        }
        Ok(())
    }

    fn circle(
        &mut self,
        x: f32,
        y: f32,
        radius: i32,
        color: [u8; 4],
        clip: &[Rect],
        outline: bool,
    ) {
        let cx = x.round() as i32;
        let cy = y.round() as i32;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let distance = dx * dx + dy * dy;
                if distance <= radius * radius
                    && (!outline || distance >= (radius - 2).max(0).pow(2))
                {
                    self.pixel(cx + dx, cy + dy, color, clip);
                }
            }
        }
    }
}

fn part_color(species: &Species, role: u8) -> [u8; 4] {
    let rgb = |color: u32, alpha: u8| {
        [
            ((color >> 16) & 255) as u8,
            ((color >> 8) & 255) as u8,
            (color & 255) as u8,
            alpha,
        ]
    };
    let body = rgb(species.color, 255);
    match role {
        b'T' => species
            .tail_rgba
            .unwrap_or([body[0], body[1], body[2], 152]),
        b'A' => species
            .accent_rgba
            .unwrap_or(rgb(species.accent_color.unwrap_or(species.color), 255)),
        b'E' => species
            .head_rgba
            .unwrap_or(rgb(species.eye_color.unwrap_or(0xffffff), 255)),
        _ => species.body_rgba.unwrap_or(body),
    }
}

impl OverlayRenderer for WindowsOverlay {
    fn bounds(&self) -> Rect {
        self.bounds
    }

    fn input(&mut self) -> Result<Input> {
        let mut input = Input::default();
        unsafe {
            let mut message: MSG = zeroed();
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if message.message == WM_QUIT {
                    input.quit = true;
                    break;
                }
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            let bounds = virtual_bounds();
            if bounds != self.bounds {
                let frame = Dib::new(bounds.w, bounds.h)?;
                if MoveWindow(self.hwnd, bounds.x, bounds.y, bounds.w, bounds.h, 0) == 0 {
                    return Err(last_error());
                }
                self.frame = frame;
                self.bounds = bounds;
            }
            let mut point = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut point) == 0 {
                return Err(last_error());
            }
            input.cursor = (point.x as f32, point.y as f32);
            let button_state = GetAsyncKeyState(VK_LBUTTON as i32);
            let pressed = button_state < 0;
            if (pressed && !self.mouse_down) || (button_state as u16 & 1) != 0 {
                input.clicks.push((
                    input.cursor.0,
                    input.cursor.1,
                    self.started.elapsed().as_millis() as u32,
                ));
            }
            self.mouse_down = pressed;
            let foreground = GetForegroundWindow();
            input.active_window_id = (!foreground.is_null()).then_some(foreground as usize as u64);
        }
        Ok(input)
    }

    fn render(&mut self, world: &World) -> Result<()> {
        if self.paused {
            return Ok(());
        }
        self.frame.bytes().fill(0);
        for fish in &world.fish {
            if let Some(species) = world
                .species
                .iter()
                .find(|species| species.id == fish.species_id)
            {
                self.fish(world, fish, species)?;
            }
        }
        for food in &world.food {
            self.circle(
                food.x,
                food.y,
                3,
                [255, 197, 83, 230],
                world.visible_regions(food.owner_window_id.unwrap_or(0)),
                false,
            );
        }
        for bubble in &world.bubbles {
            self.circle(
                bubble.screen_x,
                bubble.screen_y,
                5,
                [173, 224, 255, 130],
                world.visible_regions(bubble.owner_window_id),
                true,
            );
        }
        unsafe {
            let destination = POINT {
                x: self.bounds.x,
                y: self.bounds.y,
            };
            let source = POINT { x: 0, y: 0 };
            let size = SIZE {
                cx: self.bounds.w,
                cy: self.bounds.h,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            if UpdateLayeredWindow(
                self.hwnd,
                null_mut(),
                &destination,
                &size,
                self.frame.dc,
                &source,
                0,
                &blend,
                ULW_ALPHA,
            ) == 0
            {
                return Err(last_error());
            }
            if !self.shown {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                if SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                ) == 0
                {
                    return Err(last_error());
                }
                self.shown = true;
            }
        }
        Ok(())
    }
}

impl Drop for WindowsOverlay {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            for font in self.fonts.values() {
                DeleteObject(*font);
            }
            DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn collect_window(hwnd: HWND, data: isize) -> i32 {
    let windows = &mut *(data as *mut Vec<HWND>);
    windows.push(hwnd);
    1
}

fn top_level_windows() -> Vec<HWND> {
    let mut windows = Vec::new();
    unsafe {
        EnumWindows(
            Some(collect_window),
            (&mut windows as *mut Vec<HWND>) as isize,
        );
    }
    windows
}

fn window_class(hwnd: HWND) -> String {
    let mut name = [0u16; 256];
    let length = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..length.max(0) as usize])
}

fn window_title(hwnd: HWND) -> String {
    let mut title = [0u16; 512];
    let length = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
    String::from_utf16_lossy(&title[..length.max(0) as usize])
}

fn is_user_app_window(hwnd: HWND, class: &str, title: &str) -> bool {
    let mut cloaked = 0u32;
    let visible_dwm = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    } >= 0
        && cloaked == 0;
    (unsafe { IsWindowVisible(hwnd) }) != 0
        && visible_dwm
        && (unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) }) & WS_EX_TOOLWINDOW as i32 == 0
        && unsafe { GetWindow(hwnd, GW_OWNER) }.is_null()
        && !title.trim().is_empty()
        && !title.to_lowercase().contains("khoai-fish")
        && ![
            "MSCTFIME UI",
            "DDEMLEvent",
            "CicLoaderWndClass",
            "Base_PowerMessageWindow",
            "ForegroundStaging",
            "IME",
            "Message",
            "Progman",
            "WorkerW",
            OVERLAY_CLASS,
        ]
        .iter()
        .any(|excluded| class.eq_ignore_ascii_case(excluded))
}

pub fn visible_applications() -> Vec<AppWindowInfo> {
    let mut found = BTreeMap::<String, AppWindowInfo>::new();
    for hwnd in top_level_windows() {
        let class = window_class(hwnd);
        let title = window_title(hwnd);
        if class.is_empty() || !is_user_app_window(hwnd, &class, &title) {
            continue;
        }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        let stem = if pid == 0 {
            None
        } else {
            let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if process.is_null() {
                None
            } else {
                let mut path = [0u16; 1024];
                let mut length = path.len() as u32;
                let success = unsafe {
                    QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length)
                } != 0;
                unsafe { CloseHandle(process) };
                success
                    .then(|| PathBuf::from(OsString::from_wide(&path[..length as usize])))
                    .and_then(|path| {
                        path.file_stem()
                            .map(|stem| stem.to_string_lossy().into_owned())
                    })
            }
        };
        if stem
            .as_deref()
            .is_some_and(|stem| stem.eq_ignore_ascii_case("khoai-fish"))
        {
            continue;
        }
        let label = format!("{} - {}", stem.as_deref().unwrap_or(&class), title.trim());
        found
            .entry(class.to_lowercase())
            .or_insert(AppWindowInfo { class, label });
    }
    found.into_values().collect()
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        ) >= 0
            && cloaked != 0
    }
}

fn rect_from_win32(bounds: RECT) -> Option<Rect> {
    let w = bounds.right - bounds.left;
    let h = bounds.bottom - bounds.top;
    (w > 0 && h > 0).then_some(Rect {
        x: bounds.left,
        y: bounds.top,
        w,
        h,
    })
}

fn client_bounds(hwnd: HWND) -> Option<Rect> {
    unsafe {
        let mut area: RECT = zeroed();
        let mut origin = POINT { x: 0, y: 0 };
        if GetClientRect(hwnd, &mut area) == 0 || ClientToScreen(hwnd, &mut origin) == 0 {
            return None;
        }
        rect_from_win32(RECT {
            left: origin.x,
            top: origin.y,
            right: origin.x + area.right,
            bottom: origin.y + area.bottom,
        })
    }
}

fn match_folder(
    title: &str,
    desktop: &Path,
    paths: &[PathBuf],
    shell_labels: &HashMap<String, PathBuf>,
) -> Option<PathBuf> {
    let title = usage::sanitize_windows_desktop_label(title);
    if title.eq_ignore_ascii_case("desktop") {
        return Some(desktop.to_path_buf());
    }
    let title = title
        .split_once(" - ")
        .map_or(title.as_str(), |(folder, _)| folder)
        .to_lowercase();
    if shell_kind(&title) == Some("user_profile") {
        if let Some(profile) = profile_directory() {
            return Some(profile);
        }
    }
    if let Some(path) = shell_labels.get(&title) {
        return Some(path.clone());
    }
    let matching: Vec<_> = paths
        .iter()
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().to_lowercase() == title)
        })
        .collect();
    if matching.len() == 1 {
        return Some(matching[0].clone());
    }
    let full = PathBuf::from(&title);
    if full.is_absolute() && full.is_dir() {
        return full.canonicalize().ok();
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let candidate = PathBuf::from(profile).join(&title);
        if candidate.is_dir() {
            return candidate.canonicalize().ok();
        }
    }
    let profile = std::env::var_os("USERNAME").map(|name| name.to_string_lossy().to_lowercase());
    (is_shell_folder(&title) || profile.as_deref() == Some(title.as_str()))
        .then(|| shell_container(desktop, &title, 0))
}

impl WindowTracker for WindowsOverlay {
    fn windows(&mut self, desktop: &Path, paths: &[PathBuf]) -> Result<Vec<WindowPool>> {
        let mut pools = Vec::new();
        let mut stacking = vec![ScreenWindow {
            window_id: 0,
            bounds: self.bounds,
            is_desktop: true,
        }];
        for hwnd in top_level_windows().into_iter().rev() {
            if hwnd == self.hwnd || unsafe { IsWindowVisible(hwnd) } == 0 || is_cloaked(hwnd) {
                continue;
            }
            let mut win_rect: RECT = unsafe { zeroed() };
            if unsafe { GetWindowRect(hwnd, &mut win_rect) } == 0 {
                continue;
            }
            let Some(bounds) = rect_from_win32(win_rect) else {
                continue;
            };
            let class = window_class(hwnd);
            let is_desktop = class == "Progman" || class == "WorkerW";
            let title = window_title(hwnd);
            if unsafe { IsIconic(hwnd) } != 0 {
                continue;
            }
            let allowed_mode = is_user_app_window(hwnd, &class, &title)
                .then(|| {
                    self.allowed
                        .iter()
                        .find(|rule| rule.class.eq_ignore_ascii_case(&class))
                        .map(|rule| rule.mode)
                })
                .flatten();
            if self.debug_windows {
                eprintln!(
                    "khoai-fish: window class={class} title={} bounds={:?}",
                    title, bounds
                );
            }
            let id = hwnd as usize as u64;
            stacking.push(ScreenWindow {
                window_id: id,
                bounds,
                is_desktop,
            });
            if class == "CabinetWClass" || class == "ExploreWClass" {
                let target_path = match_folder(&title, desktop, paths, &self.shell_labels)
                    .unwrap_or_else(|| shell_container(desktop, "", id as usize));
                let pool_bounds = client_bounds(hwnd).unwrap_or(bounds);
                pools.push(WindowPool {
                    window_id: id,
                    target_path,
                    bounds: pool_bounds,
                    is_minimized: false,
                });
            } else if let Some(mode) = allowed_mode {
                let pool_bounds = match mode {
                    WindowMode::FullWindow => client_bounds(hwnd).unwrap_or(bounds),
                    WindowMode::TitlebarOnly => Rect {
                        h: bounds.h.min(36),
                        ..bounds
                    },
                };
                pools.push(WindowPool {
                    window_id: id,
                    target_path: desktop.to_path_buf(),
                    bounds: pool_bounds,
                    is_minimized: false,
                });
            }
        }
        self.stacking = stacking;
        Ok(pools)
    }
}

pub fn scan_desktop(desktop: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut pending = vec![(desktop.to_path_buf(), 0u32)];
    let com = ComSession::new();
    while let Some((directory, depth)) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            if depth == 0 {
                let extension = path.extension().and_then(|value| value.to_str());
                if extension.is_some_and(|value| value.eq_ignore_ascii_case("url")) {
                    continue;
                }
                if extension.is_some_and(|value| value.eq_ignore_ascii_case("lnk"))
                    && !com
                        .as_ref()
                        .is_some_and(|session| shortcut_directory(&path, session).is_some())
                {
                    continue;
                }
            }
            found.push(path.clone());
            if found.len() >= 10_000 {
                return Ok(found);
            }
            if kind.is_dir() && depth < 4 {
                pending.push((path, depth + 1));
            }
        }
    }
    Ok(found)
}

pub struct WindowsWatcher {
    _watcher: notify::RecommendedWatcher,
    events: Receiver<notify::Result<notify::Event>>,
}

impl WindowsWatcher {
    pub fn new(desktop: &Path) -> Result<Self> {
        use notify::Watcher;
        let (sender, events) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = sender.send(event);
        })?;
        watcher.watch(desktop, notify::RecursiveMode::Recursive)?;
        Ok(Self {
            _watcher: watcher,
            events,
        })
    }
}

impl FileWatcher for WindowsWatcher {
    fn events(&mut self) -> Result<Vec<FileEvent>> {
        let mut changed = false;
        let mut modified = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            if let Ok(event) = event {
                changed = true;
                if matches!(
                    event.kind,
                    notify::EventKind::Modify(_) | notify::EventKind::Create(_)
                ) {
                    modified.extend(event.paths.into_iter().map(FileEvent::Modified));
                }
            }
        }
        if changed {
            modified.push(FileEvent::Changed);
        }
        Ok(modified)
    }
}

fn desktop_list_view() -> Option<HWND> {
    for top in top_level_windows() {
        let class = window_class(top);
        if class != "Progman" && class != "WorkerW" {
            continue;
        }
        unsafe {
            let view = FindWindowExW(top, null_mut(), wide("SHELLDLL_DefView").as_ptr(), null());
            if view.is_null() {
                continue;
            }
            let list = FindWindowExW(view, null_mut(), wide("SysListView32").as_ptr(), null());
            if !list.is_null() {
                return Some(list);
            }
        }
    }
    None
}

pub fn desktop_icons(desktop: &Path, paths: &[PathBuf]) -> DesktopIcons {
    let mut icons = DesktopIcons::default();
    let com = ComSession::new();
    if let Some(session) = com.as_ref() {
        for path in paths.iter().filter(|path| {
            path.parent() == Some(desktop)
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("lnk"))
        }) {
            if let Some(target) = shortcut_directory(path, session) {
                icons
                    .identities
                    .insert(path.clone(), usage::canonical_folder_id(&target));
            }
        }
    }
    let Some(list) = desktop_list_view() else {
        return icons;
    };
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(list, &mut pid);
        if pid == 0 {
            return icons;
        }
        let process = OpenProcess(
            PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE,
            0,
            pid,
        );
        if process.is_null() {
            return icons;
        }
        let remote = VirtualAllocEx(
            process,
            null(),
            4096,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote.is_null() {
            CloseHandle(process);
            return icons;
        }
        let mut count = 0usize;
        let valid = SendMessageTimeoutW(
            list,
            LVM_GETITEMCOUNT,
            0,
            0,
            SMTO_ABORTIFHUNG,
            50,
            &mut count,
        ) != 0;
        icons.available = valid;
        if valid {
            let screen = virtual_bounds();
            for index in 0..count.min(i32::MAX as usize) {
                let mut item_rect = RECT {
                    left: LVIR_ICON as i32,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                if WriteProcessMemory(
                    process,
                    remote,
                    (&item_rect as *const RECT).cast(),
                    size_of::<RECT>(),
                    null_mut(),
                ) == 0
                {
                    break;
                }
                let mut result = 0usize;
                let sent = SendMessageTimeoutW(
                    list,
                    LVM_GETITEMRECT,
                    index,
                    remote as isize,
                    SMTO_ABORTIFHUNG,
                    50,
                    &mut result,
                );
                if sent == 0 {
                    break;
                }
                if result == 0 {
                    continue;
                }
                if ReadProcessMemory(
                    process,
                    remote,
                    (&mut item_rect as *mut RECT).cast(),
                    size_of::<RECT>(),
                    null_mut(),
                ) == 0
                {
                    continue;
                }
                let mut corners = [
                    POINT {
                        x: item_rect.left,
                        y: item_rect.top,
                    },
                    POINT {
                        x: item_rect.right,
                        y: item_rect.bottom,
                    },
                ];
                MapWindowPoints(list, null_mut(), corners.as_mut_ptr(), 2);
                let item_bounds = RECT {
                    left: corners[0].x.min(corners[1].x),
                    top: corners[0].y.min(corners[1].y),
                    right: corners[0].x.max(corners[1].x),
                    bottom: corners[0].y.max(corners[1].y),
                };
                let Some(rect) = rect_from_win32(item_bounds) else {
                    continue;
                };
                if !rect.overlaps(&screen) {
                    continue;
                }
                let mut item: LVITEMW = zeroed();
                item.iItem = index as i32;
                item.pszText = remote.add(512).cast();
                item.cchTextMax = 260;
                let empty = [0u16; 260];
                if WriteProcessMemory(
                    process,
                    remote.add(512),
                    empty.as_ptr().cast(),
                    size_of::<[u16; 260]>(),
                    null_mut(),
                ) == 0
                {
                    break;
                }
                if WriteProcessMemory(
                    process,
                    remote,
                    (&item as *const LVITEMW).cast(),
                    size_of::<LVITEMW>(),
                    null_mut(),
                ) == 0
                {
                    break;
                }
                let mut text_length = 0usize;
                let text_available = SendMessageTimeoutW(
                    list,
                    LVM_GETITEMTEXTW,
                    index,
                    remote as isize,
                    SMTO_ABORTIFHUNG,
                    50,
                    &mut text_length,
                ) != 0
                    && text_length > 0;
                let mut name = [0u16; 260];
                let name_read = text_available
                    && ReadProcessMemory(
                        process,
                        remote.add(512),
                        name.as_mut_ptr().cast(),
                        size_of::<[u16; 260]>(),
                        null_mut(),
                    ) != 0;
                let label = if name_read {
                    let end = name
                        .iter()
                        .position(|&unit| unit == 0)
                        .unwrap_or(name.len());
                    usage::sanitize_windows_desktop_label(&String::from_utf16_lossy(&name[..end]))
                } else {
                    String::new()
                };
                let Some((path, virtual_path)) =
                    classified_icon_path(desktop, &label, com.as_ref())
                else {
                    continue;
                };
                let id = icon_identity(desktop, &label, &path, com.as_ref());
                if virtual_path {
                    icons.virtual_paths.push(path.clone());
                }
                icons.labels.insert(label.to_lowercase(), path.clone());
                if let Some(folder) = id.strip_prefix("folder:") {
                    if let Some(name) = Path::new(folder).file_name() {
                        icons
                            .labels
                            .entry(name.to_string_lossy().to_lowercase())
                            .or_insert(path.clone());
                    }
                }
                icons.identities.insert(path.clone(), id);
                icons.positions.insert(
                    path,
                    (
                        rect.x + rect.w / 2 - screen.x,
                        rect.y + rect.h / 2 - screen.y,
                    ),
                );
            }
        }
        VirtualFreeEx(process, remote, 0, MEM_RELEASE);
        CloseHandle(process);
    }
    icons
}

pub fn desktop_icon_positions(desktop: &Path, paths: &[PathBuf]) -> HashMap<PathBuf, (i32, i32)> {
    desktop_icons(desktop, paths).positions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_icons_precede_disk_checks_and_app_shortcuts_are_excluded() {
        let desktop = std::env::temp_dir().join(format!(
            "khoai-fish-windows-icons-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(desktop.join("This PC")).unwrap();
        fs::write(
            desktop.join("Microsoft Word 2010.lnk"),
            b"not a folder shortcut",
        )
        .unwrap();
        let this_pc = classified_icon_path(&desktop, "\u{200e}This PC", None).unwrap();
        assert!(this_pc.1);
        assert_eq!(
            icon_identity(&desktop, "\u{200e}This PC", &this_pc.0, None),
            "folder:shell:this_pc"
        );
        if let Some(profile) = profile_directory() {
            let name = profile.file_name().unwrap().to_string_lossy();
            fs::create_dir_all(desktop.join(name.as_ref())).unwrap();
            let icon = classified_icon_path(&desktop, &format!("\u{200e}{name}"), None).unwrap();
            assert!(icon.1);
            assert_eq!(
                icon_identity(&desktop, &name, &icon.0, None),
                usage::canonical_folder_id(&profile)
            );
            assert_eq!(
                usage::canonical_folder_id(&icon.0),
                usage::canonical_folder_id(&profile)
            );
            let labels = HashMap::from([(name.to_lowercase(), icon.0.clone())]);
            let explorer = match_folder(&name, &desktop, &[], &labels).unwrap();
            assert_eq!(explorer, profile);
        }
        assert!(classified_icon_path(&desktop, "Microsoft Word 2010", None).is_none());
        fs::remove_dir_all(desktop).unwrap();
    }
}
