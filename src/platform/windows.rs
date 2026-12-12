use super::*;
use windows_sys::Win32::Foundation::HWND;

// TODO: Create a layered, transparent HWND and implement glyph hit testing.
pub struct WindowsOverlay {
    _hwnd: HWND,
}
impl WindowsOverlay {
    pub fn new() -> Result<Self> {
        let path = crate::core::config::config_path()?;
        let app_config = crate::core::config::load_or_create(&path)?;
        let (config, _, _) = app_config.runtime();
        config.validate()?;
        Err("Windows overlay is not implemented yet".into())
    }
}
impl OverlayRenderer for WindowsOverlay {
    fn bounds(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        }
    }
    fn input(&mut self) -> Result<Input> {
        Err("TODO: Windows pointer input".into())
    }
    fn render(&mut self, _world: &World) -> Result<()> {
        Err("TODO: Windows glyph rendering".into())
    }
}
impl WindowTracker for WindowsOverlay {
    fn windows(
        &mut self,
        _desktop: &std::path::Path,
        _paths: &[PathBuf],
    ) -> Result<Vec<WindowPool>> {
        Err("TODO: Enumerate Explorer windows".into())
    }
}
pub struct WindowsWatcher {
    // TODO: Initialize notify's ReadDirectoryChangesW backend when porting.
    _watcher: Option<notify::RecommendedWatcher>,
}
impl FileWatcher for WindowsWatcher {
    fn events(&mut self) -> Result<Vec<FileEvent>> {
        Err("TODO: ReadDirectoryChangesW integration".into())
    }
}
