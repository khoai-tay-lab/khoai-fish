use super::types::{BehaviorArchetype, Config as RuntimeConfig, Species, SpriteRow};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub type ConfigResult<T> = Result<T, Box<dyn std::error::Error>>;
pub type Config = AppConfig;
pub const CURRENT_CONFIG_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ConfigNotice {
    Migrated,
    BackedUp(PathBuf),
}

fn default_config_version() -> u32 {
    CURRENT_CONFIG_VERSION
}

fn default_true() -> bool {
    true
}

pub fn default_food_smell_radius() -> f32 {
    260.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowMode {
    FullWindow,
    TitlebarOnly,
}

impl Default for WindowMode {
    fn default() -> Self {
        Self::FullWindow
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AllowedAppClass {
    pub class: String,
    pub mode: WindowMode,
}

impl Default for AllowedAppClass {
    fn default() -> Self {
        Self {
            class: String::new(),
            mode: WindowMode::FullWindow,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpeciesConfig {
    pub name: String,
    pub count: usize,
    pub archetype: BehaviorArchetype,
    pub scale: f32,
    pub speed: f32,
    #[serde(default)]
    pub food_smell_radius: Option<f32>,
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
            food_smell_radius: species.food_smell_radius,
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
            food_smell_radius: self.food_smell_radius,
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
    #[serde(default = "default_config_version")]
    pub config_version: u32,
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
    #[serde(default = "default_true")]
    pub prioritize_frequent_targets: bool,
    #[serde(default)]
    pub priority_keywords: Vec<String>,
    #[serde(default)]
    pub ignored_keywords: Vec<String>,
    pub autostart: bool,
    pub cursor_flee_radius: f32,
    #[serde(default = "default_food_smell_radius")]
    pub food_smell_radius: f32,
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
            config_version: CURRENT_CONFIG_VERSION,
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
            prioritize_frequent_targets: true,
            priority_keywords: Vec::new(),
            ignored_keywords: Vec::new(),
            autostart: true,
            cursor_flee_radius: 90.0,
            food_smell_radius: default_food_smell_radius(),
            base_dive_probability: 0.4,
            desktop_path: "~/Desktop".into(),
        }
    }
}

impl AppConfig {
    pub fn migrate(mut raw: Value) -> Result<(Self, bool), String> {
        let original = raw.clone();
        let object = raw
            .as_object_mut()
            .ok_or_else(|| "Configuration must be a JSON object".to_owned())?;
        let version = match object.get("config_version") {
            Some(value) => u32::try_from(
                value
                    .as_u64()
                    .ok_or_else(|| "Invalid configuration version".to_owned())?,
            )
            .map_err(|_| "Invalid configuration version".to_owned())?,
            None => 0,
        };
        if version > CURRENT_CONFIG_VERSION {
            return Err(format!("Unsupported configuration version {version}"));
        }

        let total = object
            .get("total_fish")
            .and_then(Value::as_u64)
            .and_then(|count| usize::try_from(count).ok())
            .filter(|count| (1..=1000).contains(count))
            .unwrap_or(75);
        for (old, new) in [
            ("feeding", "enable_feeding"),
            ("bubbles", "enable_bubbles"),
            ("resize_ejection", "enable_resize_ejection"),
        ] {
            move_field(object, old, new);
        }
        if !object.contains_key("species") && object.contains_key("total_fish") {
            let mut species = serde_json::to_value(AppConfig::default().species)
                .map_err(|error| error.to_string())?;
            distribute_counts(species.as_array_mut().unwrap(), total);
            object.insert("species".into(), species);
        }
        if let Some(species) = object.get_mut("species").and_then(Value::as_array_mut) {
            let len = species.len();
            for (index, item) in species.iter_mut().enumerate() {
                let entry = item
                    .as_object_mut()
                    .ok_or_else(|| format!("Species {index} must be a JSON object"))?;
                migrate_species(entry, index, len, total)?;
            }
        }
        if let Some(classes) = object
            .get_mut("allowed_app_classes")
            .and_then(Value::as_array_mut)
        {
            for class in classes {
                if let Some(name) = class.as_str() {
                    *class = serde_json::json!({"class": name, "mode": "FullWindow"});
                }
            }
        }
        object.insert("config_version".into(), Value::from(CURRENT_CONFIG_VERSION));
        let config: Self = serde_json::from_value(raw.clone()).map_err(|e| e.to_string())?;
        config.validate().map_err(|e| e.to_string())?;
        let canonical = serde_json::to_value(&config).map_err(|e| e.to_string())?;
        let migrated = version < CURRENT_CONFIG_VERSION
            || raw != original
            || missing_known_fields(&original, &canonical);
        Ok((config, migrated))
    }

    pub fn validate(&self) -> ConfigResult<()> {
        if self.config_version != CURRENT_CONFIG_VERSION {
            return Err("Unsupported configuration version".into());
        }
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
            || !self.food_smell_radius.is_finite()
            || self.food_smell_radius <= 0.0
            || !self.base_dive_probability.is_finite()
            || !(0.0..=1.0).contains(&self.base_dive_probability)
            || self.species.iter().any(|item| {
                item.name.trim().is_empty()
                    || item.name.len() > 80
                    || !(0.5..=2.0).contains(&item.scale)
                    || !item.speed.is_finite()
                    || item.speed <= 0.0
                    || item.speed > 10.0
                    || item
                        .food_smell_radius
                        .is_some_and(|radius| !radius.is_finite() || radius <= 0.0)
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

    pub fn runtime(&self) -> (RuntimeConfig, Vec<Species>, Vec<usize>) {
        let species: Vec<_> = self
            .species
            .iter()
            .enumerate()
            .map(|(index, item)| item.to_runtime(index + 1))
            .collect();
        let counts = self.species.iter().map(|item| item.count).collect();
        (
            RuntimeConfig {
                fps: self.fps,
                total_fish: self.species.iter().map(|item| item.count).sum(),
                cursor_flee_radius: self.cursor_flee_radius,
                food_smell_radius: self.food_smell_radius,
                base_dive_probability: self.base_dive_probability,
                desktop_path: self.desktop_path.clone(),
            },
            species,
            counts,
        )
    }
}

fn move_field(object: &mut Map<String, Value>, old: &str, new: &str) {
    if !object.contains_key(new) {
        if let Some(value) = object.remove(old) {
            object.insert(new.into(), value);
        }
    }
}

fn rgba(color: u64, alpha: u8) -> Value {
    serde_json::json!([
        ((color >> 16) & 255) as u8,
        ((color >> 8) & 255) as u8,
        (color & 255) as u8,
        alpha
    ])
}

fn migrate_species(
    entry: &mut Map<String, Value>,
    index: usize,
    len: usize,
    total: usize,
) -> Result<(), String> {
    for (old, new) in [
        ("behavior", "archetype"),
        ("visual_scale", "scale"),
        ("base_speed", "speed"),
    ] {
        move_field(entry, old, new);
    }
    if !entry.contains_key("active_hours") {
        if let (Some(start), Some(end)) = (
            entry.get("active_start_hour").and_then(Value::as_u64),
            entry.get("active_end_hour").and_then(Value::as_u64),
        ) {
            entry.insert("active_hours".into(), serde_json::json!([start, end]));
        }
    }
    if let Some(sprite) = entry.get("sprite").and_then(Value::as_str) {
        let chars: Vec<char> = sprite.chars().collect();
        if chars.len() >= 2 {
            entry
                .entry("tail_glyph")
                .or_insert_with(|| Value::String(chars[0].to_string()));
            entry
                .entry("body_glyph")
                .or_insert_with(|| Value::String(chars[1..chars.len() - 1].iter().collect()));
            entry
                .entry("head_glyph")
                .or_insert_with(|| Value::String(chars[chars.len() - 1].to_string()));
        }
    }
    if let Some(color) = entry.get("color").and_then(Value::as_u64) {
        entry
            .entry("body_color")
            .or_insert_with(|| rgba(color, 255));
        entry
            .entry("tail_color")
            .or_insert_with(|| rgba(color, 152));
    }
    if let Some(color) = entry.get("eye_color").and_then(Value::as_u64) {
        entry
            .entry("head_color")
            .or_insert_with(|| rgba(color, 255));
    }
    for (field, alpha) in [
        ("head_color", 255),
        ("body_color", 255),
        ("tail_color", 152),
        ("accent_color", 255),
    ] {
        if let Some(color) = entry.get(field).and_then(Value::as_u64) {
            entry.insert(field.into(), rgba(color, alpha));
        }
    }
    if !entry.contains_key("count") {
        if len == 0 {
            return Err("Species list is empty".into());
        }
        entry.insert(
            "count".into(),
            Value::from(total / len + usize::from(index < total % len)),
        );
    }
    Ok(())
}

fn distribute_counts(species: &mut [Value], total: usize) {
    let len = species.len();
    for (index, item) in species.iter_mut().enumerate() {
        if let Some(entry) = item.as_object_mut() {
            entry.insert(
                "count".into(),
                Value::from(total / len + usize::from(index < total % len)),
            );
        }
    }
}

fn missing_known_fields(raw: &Value, canonical: &Value) -> bool {
    match (raw, canonical) {
        (Value::Object(old), Value::Object(new)) => new.iter().any(|(key, value)| {
            old.get(key)
                .is_none_or(|previous| missing_known_fields(previous, value))
        }),
        (Value::Array(old), Value::Array(new)) if old.len() == new.len() => old
            .iter()
            .zip(new)
            .any(|(previous, value)| missing_known_fields(previous, value)),
        _ => false,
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
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let config = AppConfig::default();
            save_atomic(path, &config)?;
            return Ok(config);
        }
        Err(error) => return Err(error.into()),
    };
    let parsed = serde_json::from_slice::<Value>(&bytes)
        .map_err(|error| error.to_string())
        .and_then(AppConfig::migrate);
    match parsed {
        Ok((config, migrated)) => {
            if migrated {
                save_atomic(path, &config)?;
                persist_notice(path, &ConfigNotice::Migrated);
            }
            Ok(config)
        }
        Err(_) => {
            let backup = backup_invalid_config(path, &bytes)?;
            let config = AppConfig::default();
            save_atomic(path, &config)?;
            persist_notice(path, &ConfigNotice::BackedUp(backup));
            Ok(config)
        }
    }
}

fn notice_path(path: &Path) -> PathBuf {
    path.with_file_name(format!(
        "{}.notice",
        path.file_name().unwrap_or_default().to_string_lossy()
    ))
}

fn persist_notice(path: &Path, notice: &ConfigNotice) {
    if let Ok(bytes) = serde_json::to_vec(notice) {
        let _ = fs::write(notice_path(path), bytes);
    }
}

pub fn take_notice(path: &Path) -> ConfigResult<Option<ConfigNotice>> {
    let notice = notice_path(path);
    let bytes = match fs::read(&notice) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let result = serde_json::from_slice(&bytes)?;
    fs::remove_file(notice)?;
    Ok(Some(result))
}

fn backup_invalid_config(path: &Path, bytes: &[u8]) -> ConfigResult<PathBuf> {
    let name = path
        .file_name()
        .ok_or("Invalid configuration path")?
        .to_string_lossy();
    for index in 0..1000 {
        let suffix = if index == 0 {
            format!("{name}.bak")
        } else {
            format!("{name}.bak.{index}")
        };
        let backup = path.with_file_name(suffix);
        let mut destination = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        };
        let result = (|| -> std::io::Result<()> {
            destination.write_all(bytes)?;
            destination.sync_all()
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&backup);
            return Err(error.into());
        }
        return Ok(backup);
    }
    Err("Too many configuration backups".into())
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

    fn temp_config_path(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("khoai-fish-{name}-{}-{unique}", std::process::id()))
            .join("config.json")
    }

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
    fn smell_radius_defaults_and_species_override_survive_conversion() {
        let mut value = serde_json::to_value(AppConfig::default()).unwrap();
        value.as_object_mut().unwrap().remove("food_smell_radius");
        value["species"][0]
            .as_object_mut()
            .unwrap()
            .remove("food_smell_radius");
        let mut config: AppConfig = serde_json::from_value(value).unwrap();
        assert_eq!(config.food_smell_radius, 260.0);
        assert_eq!(config.species[0].food_smell_radius, None);
        config.food_smell_radius = 300.0;
        config.species[0].food_smell_radius = Some(120.0);
        config.validate().unwrap();
        let (runtime, species, _) = config.runtime();
        assert_eq!(runtime.food_smell_radius, 300.0);
        assert_eq!(species[0].food_smell_radius, Some(120.0));
        assert_eq!(species[1].food_smell_radius, None);
    }

    #[test]
    fn older_config_without_pause_field_loads_unpaused() {
        let mut value = serde_json::to_value(AppConfig::default()).unwrap();
        value.as_object_mut().unwrap().remove("paused");
        value
            .as_object_mut()
            .unwrap()
            .remove("prioritize_frequent_targets");
        value.as_object_mut().unwrap().remove("priority_keywords");
        value.as_object_mut().unwrap().remove("ignored_keywords");
        let config: AppConfig = serde_json::from_value(value).unwrap();
        assert!(!config.paused);
        assert!(config.prioritize_frequent_targets);
        assert!(config.priority_keywords.is_empty());
        assert!(config.ignored_keywords.is_empty());
    }

    #[test]
    fn legacy_config_migrates_species_and_missing_fields() {
        let path = temp_config_path("legacy");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let legacy = serde_json::json!({
            "fps": 45,
            "total_fish": 3,
            "priority_folders": ["/tmp/favorites"],
            "allowed_app_classes": [{"class": "ExampleApp"}],
            "species": [{
                "name": "Legacy fish",
                "sprite": "◢◈▶",
                "color": 1122867,
                "eye_color": 11259375,
                "behavior": "Schooling",
                "visual_scale": 1.2,
                "base_speed": 1.5,
                "active_start_hour": 7,
                "active_end_hour": 19,
                "extra_rows": [{"glyphs": "~"}]
            }]
        });
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let config = load_or_create(&path).unwrap();
        assert_eq!(config.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(config.fps, 45);
        assert!(!config.paused);
        assert_eq!(config.species.len(), 1);
        assert_eq!(config.species[0].name, "Legacy fish");
        assert_eq!(config.species[0].count, 3);
        assert_eq!(config.species[0].tail_glyph, "◢");
        assert_eq!(config.species[0].body_glyph, "◈");
        assert_eq!(config.species[0].head_glyph, "▶");
        assert_eq!(config.species[0].body_color, [17, 34, 51, 255]);
        assert_eq!(config.species[0].head_color, [171, 205, 239, 255]);
        assert_eq!(config.species[0].active_hours, [7, 19]);
        assert_eq!(config.species[0].extra_rows[0].offset, 0);
        assert!(config.species[0].extra_rows[0].roles.is_empty());
        assert_eq!(
            config.priority_folders,
            vec![PathBuf::from("/tmp/favorites")]
        );
        assert_eq!(config.allowed_app_classes[0].mode, WindowMode::FullWindow);
        assert_eq!(
            take_notice(&path)
                .unwrap()
                .map(|notice| matches!(notice, ConfigNotice::Migrated)),
            Some(true)
        );
        assert_eq!(
            load_or_create(&path).unwrap().config_version,
            CURRENT_CONFIG_VERSION
        );
        assert!(take_notice(&path).unwrap().is_none());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn malformed_config_is_backed_up_before_defaults_are_written() {
        let path = temp_config_path("malformed");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"{invalid json").unwrap();
        let config = load_or_create(&path).unwrap();
        assert_eq!(config.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(
            fs::read(path.with_file_name("config.json.bak")).unwrap(),
            b"{invalid json"
        );
        assert!(matches!(
            take_notice(&path).unwrap(),
            Some(ConfigNotice::BackedUp(_))
        ));
        assert_eq!(load_or_create(&path).unwrap().fps, 30);
        fs::write(&path, b"{another invalid file").unwrap();
        load_or_create(&path).unwrap();
        assert_eq!(
            fs::read(path.with_file_name("config.json.bak")).unwrap(),
            b"{invalid json"
        );
        assert_eq!(
            fs::read(path.with_file_name("config.json.bak.1")).unwrap(),
            b"{another invalid file"
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn unknown_fields_in_current_version_are_ignored_without_rewrite() {
        let mut raw = serde_json::to_value(Config::default()).unwrap();
        raw.as_object_mut()
            .unwrap()
            .insert("future_option".into(), Value::Bool(true));
        raw["species"][0]
            .as_object_mut()
            .unwrap()
            .insert("future_species_option".into(), Value::Bool(true));
        let (config, migrated) = Config::migrate(raw).unwrap();
        assert_eq!(config.config_version, CURRENT_CONFIG_VERSION);
        assert!(!migrated);
    }

    #[test]
    fn unsupported_version_is_backed_up() {
        let path = temp_config_path("future-version");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut future = serde_json::to_value(Config::default()).unwrap();
        future["config_version"] = Value::from(CURRENT_CONFIG_VERSION + 1);
        let bytes = serde_json::to_vec(&future).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(
            load_or_create(&path).unwrap().config_version,
            CURRENT_CONFIG_VERSION
        );
        assert_eq!(
            fs::read(path.with_file_name("config.json.bak")).unwrap(),
            bytes
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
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
