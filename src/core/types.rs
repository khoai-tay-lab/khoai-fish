use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// Current behavioral state of a fish
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FishState {
    SwimIdle,   // Swimming freely inside current container
    SeekFood,   // Chasing dropped food pellets
    FleeCursor, // Avoiding the mouse cursor
    Evacuate,   // Escaping outward when user opens the host file
}

// Screen-space bounding rectangle
#[derive(Debug, Clone, Copy)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    // Check if point (px, py) lies inside this rectangle
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x as f32
            && px <= (self.x + self.w) as f32
            && py >= self.y as f32
            && py <= (self.y + self.h) as f32
    }

    // Check if two rectangles overlap or touch edges
    pub fn overlaps(&self, other: &Rect) -> bool {
        !(self.x + self.w < other.x
            || other.x + other.w < self.x
            || self.y + self.h < other.y
            || other.y + other.h < self.y)
    }
}

// Static species definition loaded from species.json
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Species {
    pub id: usize,
    pub name: String,
    pub sprite_right: String,
    pub sprite_left: String,
    pub base_speed: f32,
    pub active_start_hour: u32,
    pub active_end_hour: u32,
    pub color: u32,
}

// Persistent individual fish entity
#[derive(Debug, Clone)]
pub struct Fish {
    pub id: usize,
    pub species_id: usize,
    pub screen_x: f32,
    pub screen_y: f32,
    pub vx: f32,
    pub vy: f32,
    pub state: FishState,
    pub owner_window_id: u64,
    pub current_container: PathBuf,
    pub depth: u32, // Folder nesting depth relative to Desktop (0 = Desktop)
}

// Food pellet spawned when user feeds the fish
#[derive(Debug, Clone)]
pub struct Food {
    pub x: f32,
    pub y: f32,
    pub vy: f32,
    pub owner_window_id: u64,
    pub eaten: bool,
}

// Represents an open window (Desktop, Folder, or File) acting as a tank
#[derive(Debug, Clone)]
pub struct WindowPool {
    pub window_id: u64,
    pub target_path: PathBuf,
    pub bounds: Rect,
    pub is_minimized: bool,
}