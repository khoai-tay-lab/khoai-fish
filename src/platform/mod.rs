use crate::core::{
    types::{Rect, WindowPool},
    world::World,
};
use std::path::PathBuf;
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppWindowInfo {
    pub class: String,
    pub label: String,
}
#[derive(Default)]
pub struct Input {
    pub cursor: (f32, f32),
    pub active_window_id: Option<u64>,
    pub clicks: Vec<(f32, f32, u32)>,
    pub quit: bool,
}
pub enum FileEvent {
    Open(PathBuf),
    Changed,
    Modified(PathBuf),
    Removed(PathBuf),
}
pub trait OverlayRenderer {
    fn bounds(&self) -> Rect;
    fn input(&mut self) -> Result<Input>;
    fn render(&mut self, world: &World) -> Result<()>;
}
pub trait WindowTracker {
    fn windows(&mut self, desktop: &std::path::Path, paths: &[PathBuf]) -> Result<Vec<WindowPool>>;
}
pub trait FileWatcher {
    fn events(&mut self) -> Result<Vec<FileEvent>>;
}
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "windows")]
pub mod windows;
