use super::types::{BehaviorArchetype, Config, Species, SpriteRow};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub type ConfigResult<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowMode {
    FullWindow,
    TitlebarOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowedAppClass {
    pub class: String,
    pub mode: WindowMode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpeciesConfig {
    pub name: String,
    pub count: usize,
    pub archetype: BehaviorArchetype,
    pub scale: f32,
    pub speed: f32,
    pub active_hours: [u8; 2],
    pub head_glyph: String,
    pub body_glyph: String,
    pub tail_glyph: String,
    pub head_color: [u8; 4],
    pub body_color: [u8; 4],
    pub tail_color: [u8; 4],
    pub accent_color: [u8; 4],
    pub extra_rows: Vec<SpriteRow>,
    pub flare_sprite: Option<String>,
}

fn rgb(color: u32, alpha: u8) -> [u8; 4] {
    [(color >> 16) as u8, (color >> 8) as u8, color as u8, alpha]
}

impl From<&Species> for SpeciesConfig {
    fn from(species: &Species) -> Self {
        let chars: Vec<char> = species.sprite.chars().collect();
        let body = chars.get(1..chars.len().saturating_sub(1)).unwrap_or(&[]);
        Self {
            name: species.name.clone(),
            count: 0,
            archetype: species.behavior,
            scale: species.visual_scale,
            speed: species.base_speed,
            active_hours: [
                species.active_start_hour as u8,
                species.active_end_hour as u8,
            ],
            head_glyph: chars.last().map(char::to_string).unwrap_or_default(),
            body_glyph: body.iter().collect(),
            tail_glyph: chars.first().map(char::to_string).unwrap_or_default(),
            head_color: rgb(species.eye_color.unwrap_or(0xffffff), 255),
            body_color: rgb(species.color, 255),
            tail_color: rgb(species.color, 152),
            accent_color: rgb(species.accent_color.unwrap_or(species.color), 255),
            extra_rows: species.extra_rows.clone(),
            flare_sprite: species.flare_sprite.clone(),
        }
    }
}

impl Default for SpeciesConfig {
    fn default() -> Self {
        Self::from(
            &serde_json::from_str::<Vec<Species>>(include_str!("../../assets/species.json"))
                .unwrap()[0],
        )
    }
}

impl SpeciesConfig {
    pub fn to_runtime(&self, id: usize) -> Species {
        let sprite = format!("{}{}{}", self.tail_glyph, self.body_glyph, self.head_glyph);
        let sprite_len = sprite.chars().count();
        let roles = format!(
            "{}{}{}{}",
            "T".repeat(self.tail_glyph.chars().count()),
            "A".repeat(self.body_glyph.chars().count().min(1)),
            "B".repeat(self.body_glyph.chars().count().saturating_sub(1)),
            "E".repeat(self.head_glyph.chars().count())
        );
        Species {
            id,
            name: self.name.clone(),
            sprite,
            roles,
            extra_rows: self.extra_rows.clone(),
            flare_sprite: self
                .flare_sprite
                .as_ref()
                .filter(|flare| flare.chars().count() == sprite_len)
                .cloned(),
            behavior: self.archetype,
            visual_scale: self.scale,
            accent_color: Some(rgb24(self.accent_color)),
            eye_color: Some(rgb24(self.head_color)),
            base_speed: self.speed,
            active_start_hour: self.active_hours[0] as u32,
            active_end_hour: self.active_hours[1] as u32,
            color: rgb24(self.body_color),
            head_rgba: Some(self.head_color),
            body_rgba: Some(self.body_color),
            tail_rgba: Some(self.tail_color),
            accent_rgba: Some(self.accent_color),
        }
    }
}

fn rgb24(color: [u8; 4]) -> u32 {
    (u32::from(color[0]) << 16) | (u32::from(color[1]) << 8) | u32::from(color[2])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub language: String,
    pub fps: u32,
    pub idle_sleep_secs: f32,
    pub enable_feeding: bool,
    pub enable_bubbles: bool,
    pub enable_resize_ejection: bool,
    pub paused: bool,
    pub species: Vec<SpeciesConfig>,
    pub allowed_app_classes: Vec<AllowedAppClass>,
    pub priority_folders: Vec<PathBuf>,
    pub autostart: bool,
    pub cursor_flee_radius: f32,
    pub base_dive_probability: f32,
    pub desktop_path: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        let species: Vec<Species> =
            serde_json::from_str(include_str!("../../assets/species.json")).unwrap();
        let mut species: Vec<SpeciesConfig> = species.iter().map(SpeciesConfig::from).collect();
        for (index, item) in species.iter_mut().enumerate() {
            item.count = 75 / 12 + usize::from(index < 75 % 12);
        }
        Self {
            language: "vi".into(),
            fps: 30,
            idle_sleep_secs: 10.0,
            enable_feeding: true,
            enable_bubbles: true,
            enable_resize_ejection: true,
            paused: false,
            species,
            allowed_app_classes: Vec::new(),
            priority_folders: Vec::new(),
            autostart: true,
            cursor_flee_radius: 90.0,
            base_dive_probability: 0.4,
            desktop_path: "~/Desktop".into(),
        }
    }
}

impl AppConfig {
    pub fn validate(&self) -> ConfigResult<()> {
        let count = self
            .species
            .iter()
            .try_fold(0usize, |total, item| total.checked_add(item.count))
            .ok_or("Too many fish")?;
        if !matches!(self.language.as_str(), "vi" | "en")
            || !(1..=120).contains(&self.fps)
            || !self.idle_sleep_secs.is_finite()
            || !(0.05..=60.0).contains(&self.idle_sleep_secs)
            || self.species.is_empty()
            || self
                .species
                .iter()
                .all(|item| item.archetype == BehaviorArchetype::PatrolPredator)
            || count == 0
            || count > 1000
            || self.desktop_path.is_empty()
            || !self.cursor_flee_radius.is_finite()
            || self.cursor_flee_radius < 0.0
            || !self.base_dive_probability.is_finite()
            || !(0.0..=1.0).contains(&self.base_dive_probability)
            || self.species.iter().any(|item| {
                item.name.trim().is_empty()
                    || item.name.len() > 80
                    || !(0.5..=2.0).contains(&item.scale)
                    || !item.speed.is_finite()
                    || item.speed <= 0.0
                    || item.speed > 10.0
                    || item.active_hours.iter().any(|hour| *hour > 23)
                    || item.tail_glyph.is_empty()
                    || item.head_glyph.is_empty()
                    || item.tail_glyph.chars().count()
                        + item.body_glyph.chars().count()
                        + item.head_glyph.chars().count()
                        > 12
            })
            || self
                .allowed_app_classes
                .iter()
                .any(|app| app.class.trim().is_empty())
        {
            return Err("Invalid aquarium configuration".into());
        }
        Ok(())
    }

    pub fn runtime(&self) -> (Config, Vec<Species>, Vec<usize>) {
        let species: Vec<_> = self
            .species
            .iter()
            .enumerate()
            .map(|(index, item)| item.to_runtime(index + 1))
            .collect();
        let counts = self.species.iter().map(|item| item.count).collect();
        (
            Config {
                fps: self.fps,
                total_fish: self.species.iter().map(|item| item.count).sum(),
                cursor_flee_radius: self.cursor_flee_radius,
                base_dive_probability: self.base_dive_probability,
                desktop_path: self.desktop_path.clone(),
            },
            species,
            counts,
        )
    }
}

pub fn config_path() -> ConfigResult<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").ok_or("APPDATA is not set")?;
    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("HOME").ok_or("HOME is not set")?;
    let base = PathBuf::from(base);
    #[cfg(target_os = "windows")]
    let path = base.join("khoai-fish/config.json");
    #[cfg(not(target_os = "windows"))]
    let path = base.join(".config/khoai-fish/config.json");
    Ok(path)
}

pub fn load_or_create(path: &Path) -> ConfigResult<AppConfig> {
    if !path.exists() {
        let config = AppConfig::default();
        save_atomic(path, &config)?;
        return Ok(config);
    }
    let config: AppConfig = serde_json::from_slice(&fs::read(path)?)?;
    config.validate()?;
    Ok(config)
}

pub fn save_atomic(path: &Path, config: &AppConfig) -> ConfigResult<()> {
    config.validate()?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let name = path.file_name().ok_or("Invalid configuration path")?;
    let temporary = parent.join(format!(
        ".{}-{}-{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let result = (|| -> ConfigResult<()> {
        serde_json::to_writer_pretty(&mut file, config)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        replace(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)
}

#[cfg(target_os = "windows")]
pub(crate) fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    const REPLACE_EXISTING: u32 = 1;
    const WRITE_THROUGH: u32 = 8;
    #[link(name = "Kernel32")]
    extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), REPLACE_EXISTING | WRITE_THROUGH) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_config_round_trips_and_converts() {
        let config = AppConfig::default();
        let restored: AppConfig =
            serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        restored.validate().unwrap();
        assert_eq!(restored.language, "vi");
        assert!(restored.autostart);
        assert!(!restored.paused);
        assert_eq!(
            restored
                .species
                .iter()
                .map(|item| item.count)
                .sum::<usize>(),
            75
        );
        let (runtime, species, counts) = restored.runtime();
        assert_eq!(runtime.total_fish, 75);
        assert_eq!(species.len(), counts.len());
        assert_eq!(species[0].sprite, "◢≈•❯");
    }

    #[test]
    fn older_config_without_pause_field_loads_unpaused() {
        let mut value = serde_json::to_value(AppConfig::default()).unwrap();
        value.as_object_mut().unwrap().remove("paused");
        let config: AppConfig = serde_json::from_value(value).unwrap();
        assert!(!config.paused);
    }

    #[test]
    fn species_counts_set_the_live_population() {
        use crate::core::{types::Rect, world::World};
        let mut config = AppConfig::default();
        for species in &mut config.species {
            species.count = 0;
        }
        config.species[0].count = 2;
        config.species[1].count = 3;
        let (runtime, species, counts) = config.runtime();
        let world = World::new_with_counts(
            runtime,
            species,
            &counts,
            PathBuf::from("/tmp"),
            Rect {
                x: 0,
                y: 0,
                w: 800,
                h: 600,
            },
        )
        .unwrap();
        assert_eq!(world.fish.len(), 5);
        assert_eq!(
            world
                .fish
                .iter()
                .filter(|fish| fish.species_id == 1)
                .count(),
            2
        );
        assert_eq!(
            world
                .fish
                .iter()
                .filter(|fish| fish.species_id == 2)
                .count(),
            3
        );
    }

    #[test]
    fn saving_replaces_an_existing_config_in_the_same_directory() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("khoai-fish-config-{}-{unique}", std::process::id()));
        let path = root.join("nested/config.json");
        let mut config = AppConfig::default();

        save_atomic(&path, &config).unwrap();
        config.fps = 45;
        save_atomic(&path, &config).unwrap();
        assert_eq!(load_or_create(&path).unwrap().fps, 45);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);

        config.fps = 0;
        assert!(save_atomic(&path, &config).is_err());
        assert_eq!(load_or_create(&path).unwrap().fps, 45);
        fs::remove_dir_all(root).unwrap();
    }
}
