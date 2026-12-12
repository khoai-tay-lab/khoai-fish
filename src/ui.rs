use eframe::egui;
use khoai_fish::core::{
    config::{self, AllowedAppClass, AppConfig, ConfigNotice, WindowMode},
    daemon,
    sprite::{head_glyph, mirrored_glyph, visual_heading, wave_anchor_offset},
    types::BehaviorArchetype,
};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
#[repr(usize)]
enum Key {
    Aquarium,
    Apps,
    Effects,
    System,
    Species,
    Preview,
    AddSpecies,
    RemoveSpecies,
    Name,
    Count,
    Scale,
    Speed,
    Archetype,
    ActiveFrom,
    ActiveTo,
    TailGlyph,
    BodyGlyph,
    HeadGlyph,
    TailColor,
    BodyColor,
    HeadColor,
    AccentColor,
    Schooling,
    Graceful,
    Territorial,
    Bottom,
    Predator,
    DetectedApps,
    CustomClass,
    AddApp,
    AddFolder,
    Remove,
    FullWindow,
    TitlebarOnly,
    Fps,
    IdleSleep,
    Feeding,
    Bubbles,
    ResizeEjection,
    Autostart,
    CheckUpdates,
    SaveApply,
    Saved,
    Error,
    Language,
    DesktopPath,
    CursorRadius,
    DiveProbability,
    PriorityFolders,
    NoApps,
    Unsaved,
    FishLimit,
    UpdateHint,
    ConfirmTitle,
    ConfirmMessage,
    ConfirmApply,
    Cancel,
    Running,
    Stopped,
    StartAquarium,
    StopAquarium,
    SaveConfig,
    Paused,
    Pause,
    Resume,
    ConfigMigrated,
    ConfigBackedUp,
    PrioritizeFrequent,
    PriorityKeywords,
    IgnoredKeywords,
    KeywordHint,
}

const TEXT: &[(&str, &str)] = &[
    ("Aquarium & Species", "Bể Cá & Loài"),
    ("Apps & Folders", "Ứng Dụng & Thư Mục"),
    ("Effects", "Hiệu Ứng"),
    ("System & Update", "Hệ Thống & Cập Nhật"),
    ("Species", "Loài"),
    ("Live preview", "Xem trước trực tiếp"),
    ("Add species", "Thêm loài"),
    ("Remove species", "Xóa loài"),
    ("Name", "Tên"),
    ("Count", "Số lượng"),
    ("Size scale", "Kích thước"),
    ("Speed", "Tốc độ"),
    ("Behavior", "Tập tính"),
    ("Active from", "Hoạt động từ"),
    ("Active until", "Hoạt động đến"),
    ("Tail glyph", "Ký tự đuôi"),
    ("Body glyphs", "Ký tự thân"),
    ("Head glyph", "Ký tự đầu"),
    ("Tail color", "Màu đuôi"),
    ("Body color", "Màu thân"),
    ("Head color", "Màu đầu"),
    ("Accent color", "Màu nhấn"),
    ("Schooling", "Bơi theo đàn"),
    ("Graceful cruiser", "Bơi uyển chuyển"),
    ("Territorial", "Giữ lãnh thổ"),
    ("Bottom dweller", "Sống đáy"),
    ("Patrol predator", "Săn mồi tuần tra"),
    ("Detected window classes", "Lớp cửa sổ đã phát hiện"),
    ("Custom app class", "Lớp ứng dụng tùy chỉnh"),
    ("Add app", "Thêm ứng dụng"),
    ("Add priority folder", "Thêm thư mục ưu tiên"),
    ("Remove", "Xóa"),
    ("Full window", "Toàn cửa sổ"),
    ("Titlebar only", "Chỉ thanh tiêu đề"),
    ("Frames per second", "Khung hình mỗi giây"),
    ("Idle delay (seconds)", "Thời gian chờ (giây)"),
    ("Enable feeding", "Bật cho ăn"),
    ("Enable bubbles", "Bật bong bóng"),
    ("Eject fish on resize", "Đẩy cá ra khi đổi cỡ"),
    ("Start with session", "Khởi động cùng phiên"),
    ("Check for updates", "Kiểm tra cập nhật"),
    ("Save & Apply (Reset)", "Lưu & Áp dụng (Đặt lại)"),
    ("Saved to", "Đã lưu vào"),
    ("Error", "Lỗi"),
    ("Language", "Ngôn ngữ"),
    ("Desktop folder", "Thư mục Màn hình nền"),
    ("Cursor flee radius", "Bán kính tránh con trỏ"),
    ("Dive probability", "Xác suất lặn"),
    ("Priority folders", "Thư mục ưu tiên"),
    (
        "No window classes found. Add one below.",
        "Không thấy lớp cửa sổ. Hãy thêm bên dưới.",
    ),
    (
        "Changes are applied when saved.",
        "Thay đổi có hiệu lực sau khi lưu.",
    ),
    ("Maximum total: 1000 fish", "Tối đa: 1000 con cá"),
    (
        "Opens the latest release page in your browser.",
        "Mở trang bản phát hành mới nhất trong trình duyệt.",
    ),
    ("Confirm Aquarium Reset", "Xác nhận đặt lại bể cá"),
    (
        "Saving and applying will clear all current fish and state, then spawn the new aquarium configuration. Continue?",
        "Lưu và áp dụng sẽ xóa toàn bộ đàn cá cùng trạng thái cũ và khởi chạy bộ cá mới. Bạn có muốn tiếp tục không?",
    ),
    ("Confirm & Apply", "Xác nhận & Áp dụng"),
    ("Cancel", "Hủy"),
    ("Running", "Đang chạy"),
    ("Stopped", "Đã dừng"),
    ("Start Aquarium", "Khởi chạy bể cá"),
    ("Stop Aquarium", "Dừng bể cá"),
    ("Save Config", "Lưu cấu hình"),
    ("Paused", "Tạm dừng"),
    ("Pause", "Tạm dừng"),
    ("Resume", "Tiếp tục"),
    (
        "Configuration migrated to the current version.",
        "Đã chuyển cấu hình sang phiên bản hiện tại.",
    ),
    (
        "Old configuration was backed up to",
        "Đã sao lưu cấu hình cũ vào",
    ),
    ("Prioritize frequently used apps & folders", "Ưu tiên ứng dụng & thư mục hay dùng"),
    ("Priority keywords", "Từ khóa ưu tiên"),
    ("Ignored keywords", "Từ khóa bỏ qua"),
    ("Separate keywords with commas, for example: code, terminal, explorer", "Phân tách từ khóa bằng dấu phẩy, ví dụ: code, terminal, explorer"),
];

fn parse_keywords(text: &str) -> Vec<String> {
    let mut keywords = Vec::new();
    for keyword in text
        .split(',')
        .map(str::trim)
        .filter(|keyword| !keyword.is_empty())
    {
        if !keywords
            .iter()
            .any(|item: &String| item.eq_ignore_ascii_case(keyword))
        {
            keywords.push(keyword.to_owned());
        }
    }
    keywords
}

struct I18n<'a>(&'a str);
impl I18n<'_> {
    fn tr(&self, key: Key) -> &'static str {
        let (en, vi) = TEXT[key as usize];
        if self.0 == "en" {
            en
        } else {
            vi
        }
    }
}

fn archetype_name(lang: &str, archetype: BehaviorArchetype) -> &'static str {
    let key = match archetype {
        BehaviorArchetype::Schooling => Key::Schooling,
        BehaviorArchetype::GracefulCruiser => Key::Graceful,
        BehaviorArchetype::Territorial => Key::Territorial,
        BehaviorArchetype::BottomDweller => Key::Bottom,
        BehaviorArchetype::PatrolPredator => Key::Predator,
    };
    I18n(lang).tr(key)
}

#[cfg(target_os = "linux")]
fn scan_font(name: &str) -> Option<PathBuf> {
    let mut directories = vec![PathBuf::from("/usr/share/fonts")];
    while let Some(directory) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                directories.push(path);
            } else if path.file_name().is_some_and(|file| file == name) {
                return Some(path);
            }
        }
    }
    None
}

fn install_font(ctx: &egui::Context) {
    #[cfg(target_os = "windows")]
    let primary_candidates = [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ];
    #[cfg(not(target_os = "windows"))]
    let primary_candidates = [
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
    ];
    #[cfg(not(target_os = "windows"))]
    let matched = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", "Noto Sans:lang=vi"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(PathBuf::from)
        .filter(|path| path.is_file());
    #[cfg(target_os = "windows")]
    let matched = None;

    let primary = matched.or_else(|| {
        primary_candidates
            .iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
    });
    #[cfg(target_os = "windows")]
    let fallback_paths: Vec<PathBuf> = [
        r"C:\Windows\Fonts\seguisym.ttf",
        r"C:\Windows\Fonts\consola.ttf",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    #[cfg(target_os = "linux")]
    let fallback_paths: Vec<PathBuf> = [
        (
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "DejaVuSans.ttf",
        ),
        (
            "/usr/share/fonts/truetype/noto/NotoSansSymbols-Regular.ttf",
            "NotoSansSymbols-Regular.ttf",
        ),
        (
            "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
            "NotoSansSymbols2-Regular.ttf",
        ),
        (
            "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
            "NotoSansMono-Regular.ttf",
        ),
    ]
    .into_iter()
    .filter_map(|(path, name)| {
        let path = PathBuf::from(path);
        if path.is_file() {
            Some(path)
        } else if matches!(name, "DejaVuSans.ttf" | "NotoSansSymbols2-Regular.ttf") {
            scan_font(name)
        } else {
            None
        }
    })
    .collect();
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let fallback_paths: Vec<PathBuf> = Vec::new();

    let mut fonts = egui::FontDefinitions::default();
    let mut loaded = false;
    let mut seen = BTreeSet::new();
    if let Some(path) = primary {
        if let Ok(bytes) = std::fs::read(&path) {
            fonts.font_data.insert(
                "unicode_ui".into(),
                egui::FontData::from_owned(bytes).into(),
            );
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .insert(0, "unicode_ui".into());
            }
            seen.insert(path);
            loaded = true;
        }
    }
    for (index, path) in fallback_paths.into_iter().enumerate() {
        if !seen.insert(path.clone()) {
            continue;
        }
        if let Ok(bytes) = std::fs::read(path) {
            let name = format!("symbol_{index}");
            fonts
                .font_data
                .insert(name.clone(), egui::FontData::from_owned(bytes).into());
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(family).or_default().push(name.clone());
            }
            loaded = true;
        }
    }
    if loaded {
        ctx.set_fonts(fonts);
    }
}

fn color_editor(ui: &mut egui::Ui, label: &str, color: &mut [u8; 4]) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.color_edit_button_srgba_unmultiplied(color);
    });
}

fn draw_fish_preview(ui: &egui::Ui, rect: egui::Rect, species: &config::SpeciesConfig) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8.0, egui::Color32::from_rgb(15, 35, 55));
    let time = ui.input(|input| input.time) as f32;
    let swim_phase = time * species.speed * 0.5;
    let travel = (rect.width() * 0.5 - 65.0).max(0.0);
    let x = rect.center().x + swim_phase.sin() * travel;
    let y = rect.center().y + (time * species.speed * 1.6).sin() * 12.0;
    let vx = swim_phase.cos() * travel * species.speed * 0.5;
    let vy = (time * species.speed * 1.6).cos() * 19.2 * species.speed;
    let facing_left = vx < 0.0;
    let heading = visual_heading(vx, vy, facing_left);
    let runtime = species.to_runtime(0);
    let advance = 18.0 * species.scale;
    let font = egui::FontId::proportional(25.0 * species.scale);
    let rows = std::iter::once((0_i8, runtime.sprite.as_str(), runtime.roles.as_str())).chain(
        runtime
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
            if glyph.is_whitespace() {
                continue;
            }
            let head = head_index == Some(index);
            let displayed = if head {
                head_glyph(heading, facing_left, glyph)
            } else {
                mirrored_glyph(glyph, facing_left)
            };
            let (mut dx, mut dy) = wave_anchor_offset(
                index,
                len,
                advance,
                row as f32 * 10.0 * species.scale,
                time * 0.8,
                heading,
            );
            if head {
                dx += heading.0 * advance * 0.25;
                dy += heading.1 * advance * 0.25;
            }
            let rgba = match roles.as_bytes().get(index).copied().unwrap_or(b'B') {
                b'T' => species.tail_color,
                b'A' => species.accent_color,
                b'E' => species.head_color,
                _ => species.body_color,
            };
            painter.text(
                egui::pos2(x + dx, y + dy),
                egui::Align2::CENTER_CENTER,
                displayed,
                font.clone(),
                egui::Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3]),
            );
        }
    }
    ui.ctx().request_repaint_after(Duration::from_millis(33));
}

enum Status {
    Saved,
    State(Key),
    Error(String),
    SavedWithError(String),
    Migrated,
    BackedUp(PathBuf),
}

struct FishUi {
    config: AppConfig,
    path: PathBuf,
    tab: usize,
    selected: usize,
    custom_class: String,
    priority_keywords_input: String,
    ignored_keywords_input: String,
    detected_classes: Vec<String>,
    status: Option<Status>,
    last_notice_check: Instant,
    confirm_apply: bool,
}

impl FishUi {
    fn new(ctx: &egui::Context) -> Result<Self, Box<dyn std::error::Error>> {
        install_font(ctx);
        let path = config::config_path()?;
        let config = config::load_or_create(&path)?;
        let status = match config::take_notice(&path) {
            Ok(Some(ConfigNotice::Migrated)) => Some(Status::Migrated),
            Ok(Some(ConfigNotice::BackedUp(backup))) => Some(Status::BackedUp(backup)),
            Ok(None) => None,
            Err(error) => Some(Status::Error(error.to_string())),
        };
        Ok(Self {
            priority_keywords_input: config.priority_keywords.join(", "),
            ignored_keywords_input: config.ignored_keywords.join(", "),
            config,
            path,
            tab: 0,
            selected: 0,
            custom_class: String::new(),
            detected_classes: detect_window_classes(),
            status,
            last_notice_check: Instant::now(),
            confirm_apply: false,
        })
    }

    fn aquarium(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language.as_str();
        let t = I18n(lang);
        ui.horizontal(|ui| {
            ui.label(t.tr(Key::Species));
            for (index, species) in self.config.species.iter().enumerate() {
                if ui
                    .selectable_label(self.selected == index, &species.name)
                    .clicked()
                {
                    self.selected = index;
                }
            }
        });
        ui.horizontal(|ui| {
            if ui.button(t.tr(Key::AddSpecies)).clicked() {
                let mut species = self.config.species[self.selected].clone();
                species.name = format!("{} {}", species.name, self.config.species.len() + 1);
                species.count = 1;
                self.config.species.push(species);
                self.selected = self.config.species.len() - 1;
            }
            if self.config.species.len() > 1 && ui.button(t.tr(Key::RemoveSpecies)).clicked() {
                self.config.species.remove(self.selected);
                self.selected = self.selected.min(self.config.species.len() - 1);
            }
        });
        ui.separator();
        let species = &mut self.config.species[self.selected];
        ui.label(t.tr(Key::Preview));
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 120.0),
            egui::Sense::hover(),
        );
        draw_fish_preview(ui, rect, species);
        egui::Grid::new("species_grid")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(t.tr(Key::Name));
                ui.text_edit_singleline(&mut species.name);
                ui.end_row();
                ui.label(t.tr(Key::Count));
                ui.add(egui::DragValue::new(&mut species.count).range(0..=1000));
                ui.end_row();
                ui.label(t.tr(Key::Scale));
                ui.add(egui::Slider::new(&mut species.scale, 0.5..=2.0));
                ui.end_row();
                ui.label(t.tr(Key::Speed));
                ui.add(egui::Slider::new(&mut species.speed, 0.1..=10.0));
                ui.end_row();
                ui.label(t.tr(Key::Archetype));
                egui::ComboBox::from_id_salt("archetype")
                    .selected_text(archetype_name(lang, species.archetype))
                    .show_ui(ui, |ui| {
                        for archetype in [
                            BehaviorArchetype::Schooling,
                            BehaviorArchetype::GracefulCruiser,
                            BehaviorArchetype::Territorial,
                            BehaviorArchetype::BottomDweller,
                            BehaviorArchetype::PatrolPredator,
                        ] {
                            ui.selectable_value(
                                &mut species.archetype,
                                archetype,
                                archetype_name(lang, archetype),
                            );
                        }
                    });
                ui.end_row();
                ui.label(t.tr(Key::ActiveFrom));
                ui.add(egui::DragValue::new(&mut species.active_hours[0]).range(0..=23));
                ui.end_row();
                ui.label(t.tr(Key::ActiveTo));
                ui.add(egui::DragValue::new(&mut species.active_hours[1]).range(0..=23));
                ui.end_row();
                ui.label(t.tr(Key::TailGlyph));
                ui.text_edit_singleline(&mut species.tail_glyph);
                ui.end_row();
                ui.label(t.tr(Key::BodyGlyph));
                ui.text_edit_singleline(&mut species.body_glyph);
                ui.end_row();
                ui.label(t.tr(Key::HeadGlyph));
                ui.text_edit_singleline(&mut species.head_glyph);
                ui.end_row();
            });
        color_editor(ui, t.tr(Key::TailColor), &mut species.tail_color);
        color_editor(ui, t.tr(Key::BodyColor), &mut species.body_color);
        color_editor(ui, t.tr(Key::HeadColor), &mut species.head_color);
        color_editor(ui, t.tr(Key::AccentColor), &mut species.accent_color);
        ui.small(t.tr(Key::FishLimit));
    }

    fn apps(&mut self, ui: &mut egui::Ui) {
        let t = I18n(&self.config.language);
        ui.checkbox(
            &mut self.config.prioritize_frequent_targets,
            t.tr(Key::PrioritizeFrequent),
        );
        ui.horizontal(|ui| {
            ui.label(t.tr(Key::PriorityKeywords));
            if ui
                .text_edit_singleline(&mut self.priority_keywords_input)
                .changed()
            {
                self.config.priority_keywords = parse_keywords(&self.priority_keywords_input);
            }
        });
        ui.horizontal(|ui| {
            ui.label(t.tr(Key::IgnoredKeywords));
            if ui
                .text_edit_singleline(&mut self.ignored_keywords_input)
                .changed()
            {
                self.config.ignored_keywords = parse_keywords(&self.ignored_keywords_input);
            }
        });
        ui.small(t.tr(Key::KeywordHint));
        ui.separator();
        ui.heading(t.tr(Key::DetectedApps));
        if self.detected_classes.is_empty() {
            ui.label(t.tr(Key::NoApps));
        }
        for class in &self.detected_classes {
            let index = self
                .config
                .allowed_app_classes
                .iter()
                .position(|app| app.class.eq_ignore_ascii_case(class));
            let mut enabled = index.is_some();
            ui.horizontal(|ui| {
                if ui.checkbox(&mut enabled, class).changed() {
                    if enabled {
                        self.config.allowed_app_classes.push(AllowedAppClass {
                            class: class.clone(),
                            mode: WindowMode::FullWindow,
                        });
                    } else if let Some(index) = index {
                        self.config.allowed_app_classes.remove(index);
                    }
                }
                if let Some(index) = self
                    .config
                    .allowed_app_classes
                    .iter()
                    .position(|app| app.class.eq_ignore_ascii_case(class))
                {
                    mode_combo(
                        ui,
                        &self.config.language,
                        class,
                        &mut self.config.allowed_app_classes[index].mode,
                    );
                }
            });
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(t.tr(Key::CustomClass));
            ui.text_edit_singleline(&mut self.custom_class);
            if ui.button(t.tr(Key::AddApp)).clicked() {
                let class = self.custom_class.trim();
                if !class.is_empty()
                    && !self
                        .config
                        .allowed_app_classes
                        .iter()
                        .any(|app| app.class.eq_ignore_ascii_case(class))
                {
                    self.config.allowed_app_classes.push(AllowedAppClass {
                        class: class.into(),
                        mode: WindowMode::FullWindow,
                    });
                    self.custom_class.clear();
                }
            }
        });
        let mut remove = None;
        for (index, app) in self
            .config
            .allowed_app_classes
            .iter_mut()
            .enumerate()
            .filter(|(_, app)| {
                !self
                    .detected_classes
                    .iter()
                    .any(|class| class.eq_ignore_ascii_case(&app.class))
            })
        {
            ui.horizontal(|ui| {
                ui.label(&app.class);
                mode_combo(ui, &self.config.language, &app.class, &mut app.mode);
                if ui.button(t.tr(Key::Remove)).clicked() {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = remove {
            self.config.allowed_app_classes.remove(index);
        }
        ui.separator();
        ui.heading(t.tr(Key::PriorityFolders));
        if ui.button(t.tr(Key::AddFolder)).clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_title(t.tr(Key::AddFolder))
                .pick_folder()
            {
                if !self.config.priority_folders.contains(&path) {
                    self.config.priority_folders.push(path);
                }
            }
        }
        let mut remove = None;
        for (index, path) in self.config.priority_folders.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(path.display().to_string());
                if ui.button(t.tr(Key::Remove)).clicked() {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = remove {
            self.config.priority_folders.remove(index);
        }
    }

    fn effects(&mut self, ui: &mut egui::Ui) {
        let t = I18n(&self.config.language);
        ui.horizontal(|ui| {
            ui.label(t.tr(Key::Fps));
            ui.add(egui::Slider::new(&mut self.config.fps, 1..=120));
        });
        ui.horizontal(|ui| {
            ui.label(t.tr(Key::IdleSleep));
            ui.add(egui::Slider::new(
                &mut self.config.idle_sleep_secs,
                0.05..=60.0,
            ));
        });
        ui.checkbox(&mut self.config.enable_feeding, t.tr(Key::Feeding));
        ui.checkbox(&mut self.config.enable_bubbles, t.tr(Key::Bubbles));
        ui.checkbox(
            &mut self.config.enable_resize_ejection,
            t.tr(Key::ResizeEjection),
        );
        ui.horizontal(|ui| {
            ui.label(t.tr(Key::CursorRadius));
            ui.add(egui::Slider::new(
                &mut self.config.cursor_flee_radius,
                0.0..=300.0,
            ));
        });
        ui.horizontal(|ui| {
            ui.label(t.tr(Key::DiveProbability));
            ui.add(egui::Slider::new(
                &mut self.config.base_dive_probability,
                0.0..=1.0,
            ));
        });
    }

    fn system(&mut self, ui: &mut egui::Ui) {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        let language = self.config.language.clone();
        let t = I18n(&language);
        ui.horizontal(|ui| {
            ui.label(t.tr(Key::DesktopPath));
            ui.text_edit_singleline(&mut self.config.desktop_path);
        });
        ui.checkbox(&mut self.config.autostart, t.tr(Key::Autostart));
        let running = daemon::running_pid();
        let paused = config::load_or_create(&self.path).map(|config| config.paused);
        let is_running = matches!(running.as_ref(), Ok(Some(_)));
        let is_paused = paused.as_ref().copied().unwrap_or(self.config.paused);
        ui.horizontal(|ui| {
            let label = if !is_running {
                t.tr(Key::Stopped)
            } else if is_paused {
                t.tr(Key::Paused)
            } else {
                t.tr(Key::Running)
            };
            ui.label(label);
            if ui.button(t.tr(Key::SaveConfig)).clicked() {
                if let Err(error) = self.save_config() {
                    self.set_error(error);
                }
            }
            let pause_key = if is_paused { Key::Resume } else { Key::Pause };
            if ui
                .add_enabled(is_running, egui::Button::new(t.tr(pause_key)))
                .clicked()
            {
                if let Err(error) = self.toggle_pause() {
                    self.set_error(error);
                }
            }
            let button = if is_running {
                Key::StopAquarium
            } else {
                Key::StartAquarium
            };
            if ui.button(t.tr(button)).clicked() {
                match self.save_config().and_then(|_| {
                    if is_running {
                        daemon::stop()?;
                    } else {
                        daemon::start()?;
                    }
                    Ok(())
                }) {
                    Ok(()) => {
                        self.status = Some(Status::State(if is_running {
                            Key::Stopped
                        } else if self.config.paused {
                            Key::Paused
                        } else {
                            Key::Running
                        }));
                    }
                    Err(error) => self.set_error(error),
                }
            }
        });
        if let Err(error) = running {
            ui.label(format!("{}: {error}", t.tr(Key::Error)));
        }
        if let Err(error) = paused {
            ui.label(format!("{}: {error}", t.tr(Key::Error)));
        }
        if ui
            .button(t.tr(Key::CheckUpdates))
            .on_hover_text(t.tr(Key::UpdateHint))
            .clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(
                "https://github.com/khoai-tay-lab/khoai-fish/releases/latest",
            ));
        }
    }

    fn set_error(&mut self, error: impl std::fmt::Display) {
        self.status = Some(Status::Error(error.to_string()));
    }

    fn save_config(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        if let Ok(persisted) = config::load_or_create(&self.path) {
            self.config.paused = persisted.paused;
        }
        config::save_atomic(&self.path, &self.config)?;
        self.status = Some(Status::Saved);
        Ok(())
    }

    fn toggle_pause(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let mut persisted = config::load_or_create(&self.path)?;
        persisted.paused = !persisted.paused;
        config::save_atomic(&self.path, &persisted)?;
        self.config.paused = persisted.paused;
        self.status = Some(Status::State(if persisted.paused {
            Key::Paused
        } else {
            Key::Running
        }));
        Ok(())
    }

    fn apply_confirmed(&mut self) {
        let mut reset = self.config.clone();
        reset.paused = false;
        if let Err(error) = config::save_atomic(&self.path, &reset) {
            self.set_error(error);
            return;
        }
        self.config.paused = false;
        self.status = Some(Status::Saved);
        if let Err(error) = daemon::stop() {
            self.status = Some(Status::SavedWithError(error.to_string()));
            return;
        }
        match daemon::state_path().and_then(|path| std::fs::remove_file(path)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                self.status = Some(Status::SavedWithError(error.to_string()));
                return;
            }
        }
        let autostart_error = sync_autostart(self.config.autostart).err();
        let start_error = daemon::start().err();
        if autostart_error.is_some() || start_error.is_some() {
            let mut errors = Vec::new();
            if let Some(error) = autostart_error {
                errors.push(format!(
                    "{}: {error}",
                    I18n(&self.config.language).tr(Key::Autostart)
                ));
            }
            if let Some(error) = start_error {
                errors.push(format!(
                    "{}: {error}",
                    I18n(&self.config.language).tr(Key::StartAquarium)
                ));
            }
            self.status = Some(Status::SavedWithError(errors.join("; ")));
        }
    }
}

fn mode_combo(ui: &mut egui::Ui, lang: &str, class: &str, mode: &mut WindowMode) {
    let t = I18n(lang);
    egui::ComboBox::from_id_salt(("mode", class))
        .selected_text(match mode {
            WindowMode::FullWindow => t.tr(Key::FullWindow),
            WindowMode::TitlebarOnly => t.tr(Key::TitlebarOnly),
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(mode, WindowMode::FullWindow, t.tr(Key::FullWindow));
            ui.selectable_value(mode, WindowMode::TitlebarOnly, t.tr(Key::TitlebarOnly));
        });
}

impl eframe::App for FishUi {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.last_notice_check.elapsed() >= Duration::from_millis(500) {
            if let Ok(Some(notice)) = config::take_notice(&self.path) {
                self.status = Some(match notice {
                    ConfigNotice::Migrated => Status::Migrated,
                    ConfigNotice::BackedUp(path) => Status::BackedUp(path),
                });
            }
            self.last_notice_check = Instant::now();
        }
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("khoai-fish");
                ui.add_space(20.0);
                for (index, key) in [Key::Aquarium, Key::Apps, Key::Effects, Key::System]
                    .iter()
                    .enumerate()
                {
                    if ui
                        .selectable_label(self.tab == index, I18n(&self.config.language).tr(*key))
                        .clicked()
                    {
                        self.tab = index;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(I18n(&self.config.language).tr(Key::Language));
                    if ui
                        .selectable_label(self.config.language == "en", "EN")
                        .clicked()
                    {
                        self.config.language = "en".into();
                    }
                    ui.label("/");
                    if ui
                        .selectable_label(self.config.language == "vi", "VI")
                        .clicked()
                    {
                        self.config.language = "vi".into();
                    }
                });
            });
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.tab {
                0 => self.aquarium(ui),
                1 => self.apps(ui),
                2 => self.effects(ui),
                _ => self.system(ui),
            });
        });
        egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .button(I18n(&self.config.language).tr(Key::SaveApply))
                    .clicked()
                {
                    self.confirm_apply = true;
                }
                if let Some(status) = &self.status {
                    let t = I18n(&self.config.language);
                    let message = match status {
                        Status::Saved => format!("{} {}", t.tr(Key::Saved), self.path.display()),
                        Status::State(key) => t.tr(*key).to_owned(),
                        Status::Error(error) => format!("{}: {error}", t.tr(Key::Error)),
                        Status::SavedWithError(error) => format!(
                            "{} {}; {}: {error}",
                            t.tr(Key::Saved),
                            self.path.display(),
                            t.tr(Key::Error)
                        ),
                        Status::Migrated => t.tr(Key::ConfigMigrated).to_owned(),
                        Status::BackedUp(path) => {
                            format!("{} {}", t.tr(Key::ConfigBackedUp), path.display())
                        }
                    };
                    let (background, foreground) =
                        if matches!(status, Status::Error(_) | Status::SavedWithError(_)) {
                            (
                                egui::Color32::from_rgb(80, 33, 37),
                                egui::Color32::LIGHT_RED,
                            )
                        } else if matches!(status, Status::BackedUp(_)) {
                            (
                                egui::Color32::from_rgb(82, 62, 27),
                                egui::Color32::from_rgb(255, 211, 128),
                            )
                        } else {
                            (
                                egui::Color32::from_rgb(27, 70, 51),
                                egui::Color32::LIGHT_GREEN,
                            )
                        };
                    egui::Frame::default()
                        .fill(background)
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .corner_radius(4)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(&message).color(foreground))
                                    .wrap(),
                            )
                            .on_hover_text(&message);
                        });
                } else {
                    ui.label(I18n(&self.config.language).tr(Key::Unsaved));
                }
            });
        });
        if self.confirm_apply {
            let mut confirm = false;
            let mut cancel = false;
            egui::Modal::new(egui::Id::new("confirm_aquarium_reset")).show(ctx, |ui| {
                let t = I18n(&self.config.language);
                ui.set_max_width(440.0);
                ui.heading(t.tr(Key::ConfirmTitle));
                ui.add_space(12.0);
                ui.label(t.tr(Key::ConfirmMessage));
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    confirm = ui.button(t.tr(Key::ConfirmApply)).clicked();
                    cancel = ui.button(t.tr(Key::Cancel)).clicked();
                });
            });
            if confirm || cancel {
                self.confirm_apply = false;
                if confirm {
                    self.apply_confirmed();
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn detect_window_classes() -> Vec<String> {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{AtomEnum, ConnectionExt as _},
    };
    let Ok((conn, screen)) = x11rb::connect(None) else {
        return Vec::new();
    };
    let root = conn.setup().roots[screen].root;
    let Some(tree) = conn
        .query_tree(root)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
    else {
        return Vec::new();
    };
    let mut found = BTreeSet::new();
    for frame in tree.children {
        let mut ids = vec![frame];
        if let Some(children) = conn
            .query_tree(frame)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
        {
            ids.extend(children.children);
        }
        for id in ids {
            if let Some(reply) = conn
                .get_property(false, id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
            {
                if let Some(class) = reply
                    .value
                    .split(|byte| *byte == 0)
                    .filter(|part| !part.is_empty())
                    .last()
                {
                    found.insert(String::from_utf8_lossy(class).into_owned());
                }
            }
        }
    }
    found.into_iter().collect()
}

#[cfg(target_os = "windows")]
fn detect_window_classes() -> Vec<String> {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW};
    unsafe extern "system" fn collect(hwnd: HWND, data: isize) -> i32 {
        let found = &mut *(data as *mut BTreeSet<String>);
        let mut text = [0u16; 256];
        let len = GetClassNameW(hwnd, text.as_mut_ptr(), text.len() as i32);
        if len > 0 {
            found.insert(String::from_utf16_lossy(&text[..len as usize]));
        }
        1
    }
    let mut found = BTreeSet::new();
    unsafe {
        EnumWindows(Some(collect), &mut found as *mut _ as isize);
    }
    found.into_iter().collect()
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn detect_window_classes() -> Vec<String> {
    Vec::new()
}

#[cfg(target_os = "linux")]
fn sync_autostart(enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?);
    let old_unit = home.join(".config/systemd/user/khoai-fish.service");
    let old_link = home.join(".config/systemd/user/default.target.wants/khoai-fish.service");
    let had_old_unit = old_unit.exists();
    if had_old_unit {
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "disable", "--now", "khoai-fish.service"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    remove_if_present(&old_link)?;
    remove_if_present(&old_unit)?;
    if had_old_unit {
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    let directory = home.join(".config/autostart");
    let entry = directory.join("khoai-fish.desktop");
    if enabled {
        std::fs::create_dir_all(&directory)?;
        let daemon = std::env::current_exe()?.canonicalize()?;
        let escaped = daemon
            .display()
            .to_string()
            .replace('\\', "\\\\")
            .replace('%', "%%")
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('`', "\\`");
        std::fs::write(
            &entry,
            format!("[Desktop Entry]\nType=Application\nName=khoai-fish\nExec=\"{escaped}\" --daemon\nHidden=false\nNoDisplay=false\nX-GNOME-Autostart-enabled=true\n"),
        )?;
    } else if entry.exists() {
        std::fs::remove_file(entry)?;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn sync_autostart(enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    let startup = PathBuf::from(std::env::var_os("APPDATA").ok_or("APPDATA is not set")?)
        .join("Microsoft/Windows/Start Menu/Programs/Startup");
    let script = startup.join("khoai-fish.bat");
    remove_if_present(&startup.join("khoai-fish.cmd"))?;
    if enabled {
        std::fs::create_dir_all(&startup)?;
        let daemon = std::env::current_exe()?.canonicalize()?;
        std::fs::write(
            script,
            format!(
                "@echo off\r\nstart \"\" \"{}\" --daemon\r\n",
                daemon.display().to_string().replace('%', "%%")
            ),
        )?;
    } else if script.exists() {
        std::fs::remove_file(script)?;
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn sync_autostart(_enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    Ok(())
}

pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([980.0, 720.0])
            .with_min_inner_size([760.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "khoai-fish",
        options,
        Box::new(|cc| {
            FishUi::new(&cc.egui_ctx)
                .map(|app| Box::new(app) as Box<dyn eframe::App>)
                .map_err(|error| error.to_string().into())
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_languages_have_every_translation() {
        assert_eq!(TEXT.len(), Key::KeywordHint as usize + 1);
        for index in 0..TEXT.len() {
            assert!(!TEXT[index].0.trim().is_empty(), "English key {index}");
            assert!(!TEXT[index].1.trim().is_empty(), "Vietnamese key {index}");
        }
        assert_eq!(I18n("en").tr(Key::Aquarium), "Aquarium & Species");
        assert_eq!(I18n("vi").tr(Key::Aquarium), "Bể Cá & Loài");
        assert_eq!(
            I18n("en").tr(Key::PrioritizeFrequent),
            "Prioritize frequently used apps & folders"
        );
        assert_eq!(
            I18n("vi").tr(Key::PrioritizeFrequent),
            "Ưu tiên ứng dụng & thư mục hay dùng"
        );
    }
}
