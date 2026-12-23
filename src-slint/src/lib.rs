#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod analysis_checkpoint;
mod article_discovery;
mod world_model;
mod world;
mod comics;
#[cfg(target_os = "android")]
mod android;
mod card_media;
mod catalog;
mod connections;
mod demo_project;
#[cfg(all(test, windows))]
mod desktop_test;
mod diagnostics;
mod export;
mod files;
mod graph;
mod graph_filters;
mod graph_index;
mod help_workflow;
mod i18n;
mod interface_design;
mod local_model;
mod manuscript_export;
mod manuscript_format;
mod manuscript_projection;
mod maintenance_workflow;
#[cfg(not(target_os = "android"))]
mod mcp;
mod map_prompt;
mod map_renderer;
#[cfg(all(test, windows))]
mod maps_test;
mod maps_workflow;
mod model_assets;
mod model_workflow;
#[cfg(all(test, windows))]
mod onboarding_capture;
mod search;
mod settings;
mod shortcuts;
mod timeline;
mod typography;
mod updates;
mod view;
mod writing_canvas;
mod writing_edit;
#[cfg(all(test, windows))]
mod writing_test;
mod writing_workflow;

use catalog::{Filters, SubcategoryFilter};
use connections::Service;
use interface_design::{InterfaceColorMode, InterfaceDesign};
use settings::{
    AnalysisPreferences, Appearance, PanelWidths, Preferences, Result, SettingsStore, PALETTE_NAMES,
};
use slint::{Color, ComponentHandle, Model};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Instant,
};
use typography::Fonts;
use writer_archive_core::{
    analysis::PromptStage,
    ebooks,
    fonts::FontLibrary,
    model::{Kind, Project, Record, Relation, Timing, World},
    storage::{catalog_key, Archive},
};

slint::include_modules!();

#[cfg(not(target_os = "android"))]
const APP_ID: &str = "app.writerarchive.desktop";

struct ArchiveChange {
    project: String,
    card: String,
    archived: bool,
}

struct App {
    store: SettingsStore,
    preferences: Preferences,
    appearance: Appearance,
    archive: Archive,
    default_folder: PathBuf,
    fonts: Fonts,
    font_options: Vec<(String, String)>,
    projects: Vec<Project>,
    world: Option<World>,
    selection: String,
    card_media: card_media::CardMedia,
    graph_focus: String,
    library: world::Library,
    comic: Option<comics::Draft>,
    graph_moment: Option<String>,
    graph_filters: graph_filters::Filters,
    graph_index: graph_index::GraphIndex,
    filters: Filters,
    edit_id: String,
    targets: Vec<String>,
    dates: Vec<String>,
    prompt_stage: usize,
    prompt_drafts: [String; 3],
    local_storage: PathBuf,
    local_job: Option<model_workflow::LocalJob>,
    local_drafts: HashMap<String, model_workflow::PendingAnalysis>,
    analysis_draft_ids: Vec<String>,
    analysis_selection_anchor: Option<usize>,
    analysis_selection_undo: Vec<std::collections::HashSet<String>>,
    analysis_selection_redo: Vec<std::collections::HashSet<String>>,
    maintenance: Option<(String, writer_archive_core::analysis::maintenance::MaintenanceReport)>,
    maintenance_excluded: HashSet<String>,
    archive_undo: Vec<ArchiveChange>,
    archive_redo: Vec<ArchiveChange>,
    model_timer: slint::Timer,
    transfer_job: Option<export::Job>,
    writing: writing_workflow::WritingState,
    maps: maps_workflow::MapsState,
    diagnostics: Arc<diagnostics::Diagnostics>,
    available_update: Option<updates::Release>,
    update_job: Option<updates::UpdateJob>,
    #[cfg(target_os = "android")]
    android_file_events: std::sync::mpsc::Receiver<android::AndroidFileResult>,
    #[cfg(target_os = "android")]
    android_file_actions: HashMap<i32, android::FileAction>,
    languages: i18n::Languages,
}

impl App {
    fn new(root: PathBuf, config: &Path) -> Result<Self> {
        let store = SettingsStore::open(config)?;
        let preferences = store.load()?;
        let languages = i18n::Languages::open(config);
        languages.select(&preferences.interface_language);
        let prompt_drafts = PromptStage::ALL.map(|stage| localized_prompt(&preferences, stage));
        let default_folder = root.join("projects");
        let archive = Archive::new(
            preferences
                .data_folder
                .clone()
                .unwrap_or_else(|| default_folder.clone()),
        )?;
        let fonts = Fonts::new(FontLibrary::new(root.join("appearance.sqlite3")));
        let font_options = fonts
            .options()
            .unwrap_or_else(|_| vec![("".into(), "Системный".into())]);
        Ok(Self {
            store,
            appearance: preferences.appearance.clone(),
            preferences,
            archive,
            default_folder,
            fonts,
            font_options,
            projects: Vec::new(),
            world: None,
            selection: String::new(),
            card_media: card_media::CardMedia::default(),
            graph_focus: String::new(),
            library: world::Library::default(),
            comic: None,
            graph_moment: None,
            graph_filters: graph_filters::Filters::default(),
            graph_index: graph_index::GraphIndex::default(),
            filters: Filters::default(),
            edit_id: String::new(),
            targets: Vec::new(),
            dates: Vec::new(),
            prompt_stage: 0,
            prompt_drafts,
            local_storage: root.join("inference"),
            local_job: None,
            local_drafts: HashMap::new(),
            analysis_draft_ids: Vec::new(),
            analysis_selection_anchor: None,
            analysis_selection_undo: Vec::new(),
            analysis_selection_redo: Vec::new(),
            maintenance: None,
            maintenance_excluded: HashSet::new(),
            archive_undo: Vec::new(),
            archive_redo: Vec::new(),
            model_timer: slint::Timer::default(),
            transfer_job: None,
            writing: writing_workflow::WritingState::default(),
            maps: maps_workflow::MapsState::default(),
            diagnostics: Arc::new(diagnostics::Diagnostics::new(
                root.join("diagnostics.sqlite3"),
            )),
            available_update: None,
            update_job: None,
            #[cfg(target_os = "android")]
            android_file_events: android::event_channel(),
            #[cfg(target_os = "android")]
            android_file_actions: HashMap::new(),
            languages,
        })
    }

    fn persist(&mut self, next: Preferences) -> Result<()> {
        self.store.save(&next)?;
        self.preferences = next;
        Ok(())
    }

    fn data_folder(&self) -> &Path {
        self.preferences
            .data_folder
            .as_deref()
            .unwrap_or(&self.default_folder)
    }

    fn apply_palette_style(&self, window: &ArchiveWindow) {
        let p = self.appearance.palette();
        let style = window.global::<Style>();
        style.set_background(view::color(p[0]));
        style.set_paper(view::color(p[1]));
        style.set_sidebar(view::color(p[2]));
        style.set_ink(view::color(p[3]));
        style.set_muted(view::color(p[4]));
        let accent = view::color(p[5]);
        style.set_accent(accent);
        let brightness = u32::from(accent.red()) * 299
            + u32::from(accent.green()) * 587
            + u32::from(accent.blue()) * 114;
        style.set_accent_ink(if brightness > 155_000 {
            Color::from_rgb_u8(28, 23, 41)
        } else {
            Color::from_rgb_u8(255, 255, 255)
        });
        style.set_border(view::color(p[6]));
        let [dropdown, dropdown_ink, dropdown_selection, tag_ink] =
            self.appearance.extra_palette().map(view::color);
        style.set_dropdown_background(dropdown);
        style.set_dropdown_ink(dropdown_ink);
        style.set_dropdown_selected(dropdown_selection);
        style.set_tag_ink(tag_ink);
        let [field, ink, border, focus, selection, checkbox, checked, mark, track, thumb, active] =
            self.appearance.widget_palette().map(view::color);
        style.set_field_background(field);
        style.set_field_ink(ink);
        style.set_field_border(border);
        style.set_field_focus(focus);
        style.set_field_selection(selection);
        style.set_checkbox_background(checkbox);
        style.set_checkbox_checked(checked);
        style.set_checkbox_mark(mark);
        style.set_scroll_track(track);
        style.set_scroll_thumb(thumb);
        style.set_scroll_active(active);
    }

    fn apply_palette(&self, window: &ArchiveWindow) {
        self.apply_palette_style(window);
        window.set_dark(self.appearance.is_dark());
        window
            .global::<Style>()
            .set_interface_color_mode(self.appearance.color_mode().index());
        #[cfg(target_os = "android")]
        let _ = android::set_dark_system_bars(self.appearance.is_dark());
        window.set_colours(view::rows(
            PALETTE_NAMES
                .iter()
                .zip(self.appearance.all_colours())
                .map(|(name, hex)| ColourField {
                    title: i18n::text(name).into(),
                    hex: hex.into(),
                    swatch: view::color(hex),
                })
                .collect(),
        ));
    }

    fn preview_palette_colour(
        &mut self,
        window: &ArchiveWindow,
        index: usize,
        hex: &str,
    ) -> Result<()> {
        let colours = window.get_colours();
        if let Some(mut field) = colours.row_data(index) {
            if field.hex != hex {
                self.appearance.set_colour(index, hex)?;
                field.hex = hex.to_ascii_uppercase().into();
                field.swatch = view::color(&field.hex);
                colours.set_row_data(index, field);
                self.apply_palette_style(window);
            }
        }
        Ok(())
    }

    fn apply_appearance(&mut self, window: &ArchiveWindow) {
        let style = window.global::<Style>();
        style.set_desktop_designs(cfg!(windows));
        style.set_interface_design(self.appearance.active_design().index());
        self.update_system_colour();
        style.set_button_size(self.appearance.button);
        style.set_icon_size(self.appearance.icon);
        style.set_rounding(self.appearance.radius);
        style.set_dropdown_radius(self.appearance.dropdown_radius);
        style.set_scroll_opacity(self.appearance.scroll_opacity);
        style.set_card_picture_position(self.appearance.card_picture_position);
        style.set_text_alignment(self.appearance.text_alignment);
        style.set_spacing(self.appearance.spacing);
        style.set_text_size(self.appearance.text);
        style.set_layout_mode(self.preferences.android.layout_mode);
        style.set_large_touch(self.preferences.android.large_touch);
        style.set_keep_screen_on(self.preferences.android.keep_screen_on);
        window.invoke_update_layout();
        #[cfg(target_os = "android")]
        if let Err(error) = android::keep_screen_on(self.preferences.android.keep_screen_on) {
            window.set_status(error.to_string().into());
        }
        self.apply_palette(window);
        let ui = self.fonts.family(&self.appearance.interface_font);
        let reading = self.fonts.family(&self.appearance.reading_font);
        if let Err(error) = ui.as_ref().and(reading.as_ref()) {
            window.set_status(format!("Шрифт оформления — {error}").into());
        }
        style.set_ui_font(ui.unwrap_or_default().into());
        style.set_reading_font(reading.unwrap_or_default().into());
        self.font_list(window);
        self.show_writing_appearance(window);
    }

    fn update_system_colour(&mut self) -> bool {
        #[cfg(windows)]
        if self.appearance.color_mode() == InterfaceColorMode::System {
            let dark = interface_design::system_uses_dark_apps();
            return std::mem::replace(&mut self.appearance.system_dark, dark) != dark;
        }
        false
    }

    fn refresh_appearance(&mut self, window: &ArchiveWindow) -> Result<()> {
        self.apply_palette(window);
        self.show_writing_appearance(window);
        self.refresh(window)
    }

    fn select_interface_design(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        let Some(&design) = InterfaceDesign::OPTIONS.get(index as usize) else {
            return Ok(());
        };
        if !cfg!(windows) || self.appearance.design == design {
            return Ok(());
        }
        let mut next = self.preferences.clone();
        next.appearance.design = design;
        self.persist(next)?;
        self.appearance.design = design;
        self.update_system_colour();
        window.global::<Style>().set_interface_design(design.index());
        self.refresh_appearance(window)
    }

    fn select_interface_color_mode(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        let Some(&mode) = InterfaceColorMode::OPTIONS.get(index as usize) else {
            return Ok(());
        };
        if !cfg!(windows) {
            return Ok(());
        }
        let mut next = self.preferences.clone();
        next.appearance.set_color_mode(mode);
        self.persist(next)?;
        self.appearance.set_color_mode(mode);
        self.update_system_colour();
        self.refresh_appearance(window)
    }

    fn font_list(&self, window: &ArchiveWindow) {
        window.set_fonts(view::strings(self.font_options.iter().map(
            |(key, title)| {
                if key.is_empty() {
                    i18n::text(title)
                } else {
                    title.clone()
                }
            },
        )));
        for (reading, id) in [
            (false, &self.appearance.interface_font),
            (true, &self.appearance.reading_font),
        ] {
            let index = self
                .font_options
                .iter()
                .position(|(key, _)| key == id)
                .unwrap_or(0) as i32;
            if reading {
                window.set_reading_font_index(index);
            } else {
                window.set_ui_font_index(index);
            }
        }
    }

    fn save_appearance(&mut self, window: &ArchiveWindow) -> Result<()> {
        let style = window.global::<Style>();
        self.appearance.button = style.get_button_size();
        self.appearance.icon = style.get_icon_size();
        self.appearance.radius = style.get_rounding();
        self.appearance.dropdown_radius = style.get_dropdown_radius();
        self.appearance.scroll_opacity = style.get_scroll_opacity();
        self.appearance.card_picture_position = style.get_card_picture_position();
        self.appearance.text_alignment = style.get_text_alignment();
        self.appearance.spacing = style.get_spacing();
        self.appearance.text = style.get_text_size();
        self.appearance.normalize();
        let mut next = self.preferences.clone();
        next.appearance = self.appearance.clone();
        self.persist(next)?;
        window.set_status("Оформление сохранено.".into());
        Ok(())
    }

    fn save_android_preferences(&mut self, window: &ArchiveWindow) -> Result<()> {
        let style = window.global::<Style>();
        let mut next = self.preferences.clone();
        next.android.layout_mode = style.get_layout_mode().clamp(0, 2);
        next.android.large_touch = style.get_large_touch();
        next.android.keep_screen_on = style.get_keep_screen_on();
        self.persist(next)?;
        window.invoke_update_layout();
        #[cfg(target_os = "android")]
        android::keep_screen_on(style.get_keep_screen_on())?;
        window.set_status("Настройки Android сохранены.".into());
        Ok(())
    }

    fn set_font(&mut self, reading: bool, index: i32, window: &ArchiveWindow) -> Result<()> {
        let id = self
            .font_options
            .get(index as usize)
            .ok_or("Выберите шрифт из списка.")?
            .0
            .clone();
        let family = match self.fonts.family(&id) {
            Ok(family) => family,
            Err(error) => {
                self.font_list(window);
                return Err(error);
            }
        };
        let style = window.global::<Style>();
        if reading {
            self.appearance.reading_font = id;
            style.set_reading_font(family.into());
            window.set_reading_font_index(index);
            self.show_writing_appearance(window);
        } else {
            self.appearance.interface_font = id;
            style.set_ui_font(family.into());
            window.set_ui_font_index(index);
        }
        window.set_status("Шрифт применён к предпросмотру. Сохраните оформление.".into());
        Ok(())
    }

    fn setup_fields(&mut self, window: &ArchiveWindow) {
        self.show_shortcuts(window);
        self.show_languages(window);
        let panel_widths = &self.preferences.panel_widths;
        let widths = PanelWidths::new(
            panel_widths.sidebar,
            panel_widths.catalog,
            panel_widths.writing,
            panel_widths.writing_collapsed,
        );
        window.set_sidebar_preferred(widths.sidebar);
        window.set_sidebar_collapsed(cfg!(target_os = "android") || self.preferences.sidebar_collapsed);
        let (left, right) = self.preferences.analysis_panel_split.unwrap_or((33, 29));
        window.set_analysis_left(left.clamp(15, 70));
        window.set_analysis_right(right.clamp(15, 70));
        window.set_catalog_preferred(widths.catalog);
        window.set_writing_list_preferred(widths.writing);
        window.set_writing_list_collapsed(widths.writing_collapsed);
        self.setup_writing(window);
        self.load_writing_prompt(window, 0);
        self.show_graph_display(window);
        self.setup_local_profile(window);
        self.setup_map_renderer(window);
        window.set_map_zoom_min(self.preferences.map_zoom.minimum);
        window.set_map_zoom_max(self.preferences.map_zoom.maximum);
        window.set_prompt_stages(view::strings(
            PromptStage::ALL.map(|stage| i18n::text(stage.title())),
        ));
        window.set_prompt_stage_index(self.prompt_stage as i32);
        window.set_prompt_text(self.prompt_drafts[self.prompt_stage].as_str().into());
        window.set_database_folder(self.data_folder().to_string_lossy().as_ref().into());
        window.set_export_folder(
            self.preferences
                .export
                .folder
                .as_deref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default()
                .into(),
        );
        window.set_markdown(self.preferences.export.markdown);
        window.set_export_report(self.preferences.export.report);
        window.set_export_archived(self.preferences.export.archived);
        window.set_export_sources(self.preferences.export.source_text);
        let net = &self.preferences.connections;
        window.set_webdav_url(net.webdav_url.as_str().into());
        window.set_webdav_user(net.webdav_user.as_str().into());
        window.set_api_url(net.api_url.as_str().into());
        window.set_api_model(net.api_model.as_str().into());
        window.set_api_max_tokens(
            net.api_max_tokens
                .map(|limit| limit.to_string())
                .unwrap_or_default()
                .into(),
        );
        window.set_map_api_ready(!net.api_url.is_empty() && !net.api_model.is_empty());
        window.set_analysis_api_model(net.api_model.as_str().into());
    }

    fn show_languages(&self, window: &ArchiveWindow) {
        window.set_interface_languages(view::strings(self.languages.labels()));
        window.set_interface_language_index(
            self.languages.index(&self.preferences.interface_language) as i32,
        );
    }

    fn select_language(&mut self, window: &ArchiveWindow, code: String) -> Result<()> {
        let old_defaults = PromptStage::ALL.map(|stage| i18n::text(stage.default_prompt()));
        let revision_index = window.get_writing_settings_prompt_index();
        let revision = window.get_writing_prompt();
        let refresh_revision = self
            .preferences
            .writing
            .prompts
            .get(revision_index as usize)
            .is_some_and(|preset| {
                revision.name == writing_workflow::writing_prompt_text(preset, false)
                    && revision.system == writing_workflow::writing_prompt_text(preset, true)
            });
        self.prompt_drafts[self.prompt_stage] = window.get_prompt_text().into();
        let mut next = self.preferences.clone();
        next.interface_language = code;
        self.persist(next)?;
        self.languages.select(&self.preferences.interface_language);
        self.show_languages(window);
        let locale = window.global::<I18n>();
        locale.set_revision(locale.get_revision().wrapping_add(1));
        self.apply_palette(window);
        self.font_list(window);
        self.show_graph_palette(window);
        self.show_local_variants(window);
        self.setup_map_renderer(window);
        self.show_map_styles(window);
        self.show_writing_prompts(window);
        if refresh_revision {
            self.load_writing_prompt(window, revision_index);
        }
        for (index, stage) in PromptStage::ALL.into_iter().enumerate() {
            if self.prompt_drafts[index] == old_defaults[index] {
                self.prompt_drafts[index] = i18n::text(stage.default_prompt());
            }
        }
        window.set_prompt_text(self.prompt_drafts[self.prompt_stage].as_str().into());
        window.set_prompt_stages(view::strings(
            PromptStage::ALL.map(|stage| i18n::text(stage.title())),
        ));
        self.refresh_analysis_sources(window);
        if let Some(world) = &self.world {
            self.filters.show(world, window);
            self.list_writing(window)?;
            self.list_map_cards(window)?;
            self.refresh(window)?;
        }
        window.set_status("Язык интерфейса сохранён.".into());
        Ok(())
    }

    fn import_translation(&mut self, window: &ArchiveWindow) -> Result<()> {
        files::pick_file(self, window, &i18n::text("Файл перевода"), &["json"], |state, window, path| {
            let code = state.languages.import(&path)?;
            state.select_language(window, code)?;
            window.set_status("Перевод добавлен.".into());
            Ok(())
        })
    }

    fn switch_prompt(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        let next = usize::try_from(index)
            .ok()
            .filter(|index| *index < PromptStage::ALL.len())
            .ok_or("Выберите этап анализа.")?;
        self.prompt_drafts[self.prompt_stage] = window.get_prompt_text().into();
        self.prompt_stage = next;
        window.set_prompt_stage_index(index);
        window.set_prompt_text(self.prompt_drafts[next].as_str().into());
        Ok(())
    }

    fn save_prompts(&mut self, window: &ArchiveWindow) -> Result<()> {
        self.prompt_drafts[self.prompt_stage] = window.get_prompt_text().into();
        let mut preferences = self.preferences.clone();
        for (stage, draft) in PromptStage::ALL.into_iter().zip(&self.prompt_drafts) {
            let default = i18n::text(stage.default_prompt());
            let saved = if *draft == default {
                stage.default_prompt()
            } else {
                draft
            };
            if let Err(error) = preferences.prompts.set(stage, saved) {
                return Err(format!("{} — {error}", stage.title()).into());
            }
        }
        self.persist(preferences)?;
        self.prompt_drafts =
            PromptStage::ALL.map(|stage| localized_prompt(&self.preferences, stage));
        window.set_prompt_text(self.prompt_drafts[self.prompt_stage].as_str().into());
        window.set_status("Системные промпты сохранены.".into());
        Ok(())
    }

    fn configure_projects(
        &mut self,
        window: &ArchiveWindow,
        preferred: Option<&str>,
    ) -> Result<()> {
        self.projects = self.archive.projects()?;
        window.set_projects(view::strings(
            self.projects.iter().map(|project| project.name.clone()),
        ));
        let index = preferred
            .and_then(|id| self.projects.iter().position(|project| project.id == id))
            .or_else(|| (!self.projects.is_empty()).then_some(0));
        if let Some(index) = index {
            self.open_project(window, index as i32)
        } else {
            self.world = None;
            self.graph_index = graph_index::GraphIndex::default();
            self.selection.clear();
            window.set_project_index(-1);
            window.set_has_project(false);
            window.set_project_name("".into());
            Ok(())
        }
    }

    fn remove_project(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        if self.local_job.is_some() || self.transfer_job.is_some() || window.get_network_busy() {
            return Err("Дождитесь завершения текущей задачи.".into());
        }
        let project = self.projects.get(index as usize).ok_or("Проект не найден.")?.clone();
        self.flush_writing(window)?;
        let active = self.world.as_ref().map(|world| world.project.id.clone());
        self.archive.remove_project(&project.id)?;
        crate::model_workflow::article_replay::clear_project(self.data_folder(), &project.id);
        self.local_drafts.remove(&project.id);
        let preferred = active.filter(|id| id != &project.id);
        if preferred.is_none() {
            self.reset_writing(window);
            self.reset_maps(window);
            self.world = None;
        }
        self.configure_projects(window, preferred.as_deref())?;
        if self.world.is_none() {
            let mut next = self.preferences.clone();
            next.last_project = None;
            self.persist(next)?;
        }
        window.set_status("Проект перемещён в папку .deleted-projects.".into());
        Ok(())
    }

    fn open_project(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        if let Err(error) = self.flush_writing(window) {
            if let Some(position) = self.world.as_ref().and_then(|world| {
                self.projects
                    .iter()
                    .position(|project| project.id == world.project.id)
            }) {
                window.set_project_index(position as i32);
            }
            return Err(error);
        }
        let id = self
            .projects
            .get(index as usize)
            .ok_or("Проект не найден.")?
            .id
            .clone();
        let world = self.archive.world(&id)?;
        self.card_media.load(&self.archive, &id)?;
        self.graph_index = graph_index::GraphIndex::new(&world);
        self.world = Some(world);
        self.comic=None;
        window.set_comic_review(false);
        window.set_comic_page(Default::default());
        self.load_library(window,true)?;
        self.reset_writing(window);
        self.reset_maps(window);
        self.selection.clear();
        self.graph_focus.clear();
        self.graph_moment = None;
        self.graph_filters = graph_filters::Filters::default();
        window.set_graph_card(Item::default());
        self.filters = Filters::default();
        self.filters.show(self.world.as_ref().unwrap(), window);
        window.set_project_index(index);
        window.set_has_project(true);
        window.set_query("".into());
        window.set_graph_time_index(0);
        window.set_graph_filters(GraphFilterState::default());
        window.set_graph_filters_open(false);
        window.set_graph_edge_index(-1);
        window.set_timeline_moment("".into());
        window.set_reader_title("".into());
        window.set_reader_body("".into());
        window.set_reader_source_key("".into());
        window.set_reader_fragment(false);
        self.reset_analysis_form(window);
        self.show_maintenance(window);
        window.set_form(0);
        let mut next = self.preferences.clone();
        next.last_project = Some(id);
        self.persist(next)?;
        if window.get_page() == 7 {
            self.list_maps(window)?;
            self.list_map_cards(window)?;
        }
        self.refresh(window)
    }

    fn refresh(&mut self, window: &ArchiveWindow) -> Result<()> {
        let Some(world) = self.world.as_ref() else {
            return Ok(());
        };
        let query = window.get_query().trim().to_string();
        let matches = if query.is_empty() {
            None
        } else {
            Some(
                self.archive
                    .search(&world.project.id, &query)?
                    .into_iter()
                    .collect::<HashSet<_>>(),
            )
        };
        let shown: Vec<_> = world
            .records
            .iter()
            .filter(|record| !record.archived || window.get_show_archive())
            .filter(|record| self.filters.matches(record))
            .filter(|record| matches.as_ref().is_none_or(|set| set.contains(&record.id)))
            .collect();
        if !shown.iter().any(|record| record.id == self.selection) {
            self.selection = shown
                .first()
                .map(|record| record.id.clone())
                .unwrap_or_default();
        }
        window.set_project_name(world.project.name.as_str().into());
        window.set_records(view::rows(
            shown
                .iter()
                .map(|record| self.pictured_item(record, world, false))
                .collect(),
        ));
        window.set_selected(
            shown
                .iter()
                .find(|entry| entry.id == self.selection)
                .map(|entry| self.pictured_item(entry, world, false))
                .unwrap_or_default(),
        );
        window.set_selected_pictures(self.card_media.gallery(
            &self.archive,
            &world.project.id,
            &self.selection,
        )?);
        let ordered = self.graph_index.events(world);
        self.show_timeline(window, world, &ordered);
        if window.get_page() == 2 {
            self.refresh_graph(window, world, &ordered);
        }
        window.set_sources(view::rows(
            world
                .sources
                .iter()
                .map(|source| Item {
                    key: source.id.as_str().into(),
                    title: source.title.as_str().into(),
                    ..Default::default()
                })
                .collect(),
        ));
        window.set_source_titles(view::strings(
            world.sources.iter().map(|source| source.title.clone()),
        ));
        self.refresh_analysis_sources(window);
        Ok(())
    }

    fn reload(&mut self, window: &ArchiveWindow) -> Result<()> {
        let id = &self.world.as_ref().ok_or("Откройте проект.")?.project.id;
        let world = self.archive.world(id)?;
        self.graph_index = graph_index::GraphIndex::new(&world);
        self.world = Some(world);
        self.load_library(window,false)?;
        self.filters.show(self.world.as_ref().unwrap(), window);
        self.refresh(window)
    }

    fn select_filter(&mut self, window: &ArchiveWindow, field: i32, index: i32) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let option = |start| usize::try_from(index - start).ok();
        match field {
            0 => {
                self.filters.kind = option(1)
                    .and_then(|index| view::record_types(world).nth(index))
                    .map(|entry| entry.key().to_owned());
                self.filters.subcategory = SubcategoryFilter::All;
            }
            1 => {
                self.filters.subcategory = if index == 1 {
                    SubcategoryFilter::Unassigned
                } else {
                    option(2)
                        .and_then(|index| {
                            catalog::subcategories(world, self.filters.kind.as_deref()).nth(index)
                        })
                        .map_or(SubcategoryFilter::All, |entry| {
                            SubcategoryFilter::Assigned(entry.id.clone())
                        })
                };
            }
            2 => {
                self.filters.tag = option(1)
                    .and_then(|index| world.tags.get(index))
                    .map(|name| catalog_key(name))
            }
            _ => return Ok(()),
        }
        self.filters.show(world, window);
        self.refresh(window)
    }

    fn reveal_record(&mut self, window: &ArchiveWindow, key: String) -> Result<()> {
        if !window
            .get_records()
            .iter()
            .any(|item| item.key == key.as_str())
        {
            window.set_query("".into());
            self.filters = Filters::default();
            if let Some(world) = self.world.as_ref() {
                self.filters.show(world, window);
            }
        }
        self.selection = key;
        self.graph_focus = self.selection.clone();
        self.refresh(window)
    }

    fn create_subcategory(&mut self, window: &ArchiveWindow) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let entry = view::record_types(world)
            .nth(window.get_manager_kind_index() as usize)
            .ok_or("Выберите тип записей.")?;
        let category = self.archive.create_subcategory(
            &world.project.id,
            entry.kind,
            entry.custom_id,
            window.get_subcategory_name().into(),
        )?;
        self.reload(window)?;
        catalog::manager_categories(self.world.as_ref().unwrap(), window);
        window.set_subcategory_name("".into());
        window.set_status(format!("Подкатегория «{}» доступна в каталоге.", category.name).into());
        Ok(())
    }

    fn create_record_type(&mut self, window: &ArchiveWindow) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let base = *Kind::ALL
            .get(window.get_type_base_index() as usize)
            .ok_or("Выберите основу типа.")?;
        let entry = self.archive.create_record_type(
            &world.project.id,
            base,
            window.get_record_type_name().into(),
        )?;
        self.reload(window)?;
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        self.show_manager_types(world, window, Some(&entry.id));
        window.set_record_type_name("".into());
        window.set_status(format!("Тип «{}» доступен в проекте.", entry.name).into());
        Ok(())
    }

    fn show_manager_types(&self, world: &World, window: &ArchiveWindow, selected: Option<&str>) {
        window.set_manager_kinds(view::strings(
            view::record_types(world).map(view::TypeOption::display_label),
        ));
        window.set_manager_kind_index(
            selected
                .and_then(|selected| {
                    view::record_types(world).position(|entry| entry.key() == selected)
                })
                .unwrap_or(0) as i32,
        );
        catalog::manager_categories(world, window);
    }

    fn draft_type<'a>(&self, world: &'a World, index: i32) -> Result<view::TypeOption<'a>> {
        let base = world
            .records
            .iter()
            .find(|record| record.id == self.edit_id)
            .map(|record| record.kind);
        catalog::draft_types(world, base)
            .nth(index as usize)
            .ok_or_else(|| "Выберите тип записи.".into())
    }

    fn create_tag(&mut self, window: &ArchiveWindow, assign: bool) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let name = if assign {
            window.get_card_tag_name()
        } else {
            window.get_project_tag_name()
        };
        let tag = self.archive.create_tag(&world.project.id, name.into())?;
        self.reload(window)?;
        let world = self.world.as_ref().unwrap();
        if assign {
            let mut selected: HashSet<_> = window
                .get_draft_tags()
                .iter()
                .filter(|entry| entry.assigned)
                .map(|entry| catalog_key(&entry.name))
                .collect();
            selected.insert(catalog_key(&tag));
            catalog::draft_tags(world, window, &selected);
            window.set_card_tag_name("".into());
        } else {
            window.set_project_tags(view::strings(world.tags.iter().cloned()));
            window.set_project_tag_name("".into());
        }
        let message = if assign {
            format!("Тег «{tag}» выбран. Сохраните карточку, чтобы присвоить его.")
        } else {
            format!("Тег «{tag}» доступен в проекте.")
        };
        window.set_status(message.into());
        Ok(())
    }

    fn create_sample(&mut self, window: &ArchiveWindow) -> Result<()> {
        let demo = demo_project::for_language(
            self.preferences
                .demo_language
                .as_deref()
                .unwrap_or(&self.preferences.interface_language),
        );
        demo.ensure(self.data_folder())?;
        window.set_page(0);
        self.configure_projects(window, Some(demo.id))
    }

    fn begin(&mut self, window: &ArchiveWindow, form: i32) -> Result<()> {
        self.writing.card = None;
        let mut draft = Draft::default();
        self.edit_id.clear();
        let mut subcategory = None;
        let mut tags = HashSet::new();
        let mut type_key = Kind::Character.as_str();
        let mut base = None;
        if form == 3 {
            let record = self
                .world
                .as_ref()
                .and_then(|world| {
                    world
                        .records
                        .iter()
                        .find(|record| record.id == self.selection)
                })
                .ok_or("Выберите запись.")?;
            self.edit_id = record.id.clone();
            type_key = view::type_key(record.kind, record.custom_type_id.as_deref());
            base = Some(record.kind);
            subcategory = record.subcategory_id.as_deref();
            tags.extend(record.tags.iter().map(|name| catalog_key(name)));
            draft = Draft {
                title: record.title.as_str().into(),
                description: record.summary.as_str().into(),
                aliases: record.aliases.join(", ").into(),
                kind: 0,
                year: record
                    .timing
                    .year
                    .map(|value| value.to_string())
                    .unwrap_or_default()
                    .into(),
                last_year: record
                    .timing
                    .end_year
                    .map(|value| value.to_string())
                    .unwrap_or_default()
                    .into(),
                chapter: record
                    .timing
                    .chapter
                    .map(|value| value.to_string())
                    .unwrap_or_default()
                    .into(),
                date_label: record.timing.label.as_str().into(),
            };
        }
        if form == 2 {
            if window.get_page() == 1 {
                type_key = Kind::Event.as_str();
            } else if let SubcategoryFilter::Assigned(id) = &self.filters.subcategory {
                if let Some(entry) = self
                    .world
                    .as_ref()
                    .and_then(|world| world.subcategories.iter().find(|entry| &entry.id == id))
                {
                    type_key = view::type_key(entry.kind, entry.custom_type_id.as_deref());
                    subcategory = Some(&entry.id);
                }
            } else if let Some(kind) = self.filters.kind.as_deref() {
                type_key = kind;
            }
        }
        if matches!(form, 2 | 3) {
            self.card_media.begin(window, &self.edit_id);
            let world = self.world.as_ref().ok_or("Откройте проект.")?;
            window.set_draft_kinds(view::strings(
                catalog::draft_types(world, base).map(view::TypeOption::display_label),
            ));
            draft.kind = catalog::draft_types(world, base)
                .position(|entry| entry.key() == type_key)
                .unwrap_or(0) as i32;
            let entry = self.draft_type(world, draft.kind)?;
            window.set_draft_has_dates(entry.kind == Kind::Event);
            catalog::draft_subcategories(world, window, entry.key(), subcategory);
            catalog::draft_tags(world, window, &tags);
            window.set_card_tag_name("".into());
        }
        if form == 5 {
            let world = self.world.as_ref().ok_or("Откройте проект.")?;
            self.show_manager_types(world, window, self.filters.kind.as_deref());
            window.set_base_kinds(view::strings(
                Kind::ALL.map(|kind| i18n::text(kind.label())),
            ));
            window.set_type_base_index(view::kind_index(Kind::Lore) as i32);
            window.set_record_type_name("".into());
            window.set_project_tags(view::strings(world.tags.iter().cloned()));
            window.set_subcategory_name("".into());
            window.set_project_tag_name("".into());
        }
        if form == 4 {
            let world = self.world.as_ref().ok_or("Откройте проект.")?;
            let targets: Vec<_> = world
                .records
                .iter()
                .filter(|record| !record.archived && record.id != self.selection)
                .collect();
            if targets.is_empty() {
                return Err("Добавьте вторую запись, чтобы создать связь.".into());
            }
            self.targets = targets.iter().map(|record| record.id.clone()).collect();
            window.set_relation_targets(view::strings(
                targets.iter().map(|record| record.title.clone()),
            ));
            window.set_relation_target_index(0);
            let dates = view::events(world, false);
            self.dates = dates.iter().map(|record| record.id.clone()).collect();
            window.set_relation_dates(view::strings(
                std::iter::once(i18n::text("Без привязки"))
                    .chain(dates.iter().map(|record| record.title.clone())),
            ));
            window.set_relation_start(0);
            window.set_relation_end(0);
            window.set_directed(true);
        }
        window.set_draft(draft);
        window.set_form(form);
        window.set_status("".into());
        Ok(())
    }

    fn save_draft(&mut self, window: &ArchiveWindow) -> Result<()> {
        let draft = window.get_draft();
        let form = window.get_form();
        if form == 1 {
            self.flush_writing(window)?;
            let project =
                self.archive
                    .create(draft.title.into(), draft.description.into(), false)?;
            window.set_page(0);
            return self.configure_projects(window, Some(&project.id));
        }
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let mut saved_record = None;
        let mut graph_pin = None;
        if form == 4 {
            let target = self
                .targets
                .get(window.get_relation_target_index() as usize)
                .ok_or("Выберите связанную запись.")?;
            let event = |index: i32| {
                index
                    .checked_sub(1)
                    .and_then(|index| self.dates.get(index as usize))
                    .cloned()
            };
            self.archive.save_relation(
                &world.project.id,
                Relation {
                    id: String::new(),
                    source_id: self.selection.clone(),
                    target_id: target.clone(),
                    label: draft.title.into(),
                    directed: window.get_directed(),
                    start_event_id: event(window.get_relation_start()),
                    end_event_id: event(window.get_relation_end()),
                    end_unknown: false,
                    evidence: None,
                },
            )?;
        } else if matches!(form, 2 | 3) {
            let entry = self.draft_type(world, draft.kind)?;
            let kind = entry.kind;
            let mut record = world
                .records
                .iter()
                .find(|record| record.id == self.edit_id)
                .cloned()
                .unwrap_or(Record {
                    id: String::new(),
                    kind,
                    custom_type_id: None,
                    title: String::new(),
                    summary: String::new(),
                    aliases: Vec::new(),
                    tags: Vec::new(),
                    subcategory_id: None,
                    properties: Default::default(),
                    facts: Vec::new(),
                    timing: Timing::default(),
                    source_id: None,
                    source_paragraph: None,
                    archived: false,
                    updated_at: String::new(),
                });
            record.title = draft.title.into();
            record.summary = draft.description.into();
            record.custom_type_id = entry.custom_id.map(str::to_owned);
            record.aliases = split_list(&draft.aliases);
            record.tags = window
                .get_draft_tags()
                .iter()
                .filter(|tag| tag.assigned)
                .map(|tag| tag.name.to_string())
                .collect();
            record.subcategory_id = usize::try_from(window.get_draft_subcategory_index() - 1)
                .ok()
                .and_then(|index| catalog::subcategories(world, Some(entry.key())).nth(index))
                .map(|entry| entry.id.clone());
            if kind == Kind::Event {
                record.timing.year = number(&draft.year)?;
                record.timing.end_year = number(&draft.last_year)?;
                record.timing.chapter = number(&draft.chapter)?;
                record.timing.label = draft.date_label.trim().into();
            }
            let fragment = self
                .writing
                .card
                .as_ref()
                .filter(|fragment| form == 2 && fragment.project == world.project.id)
                .map(|fragment| (fragment.title.clone(), fragment.body.clone()));
            let record = self.archive.save_record_with_attachment(
                &world.project.id,
                record,
                fragment,
                self.card_media.attachment(),
            )?;
            window.set_form(0);
            self.card_media
                .finish(&self.archive, &world.project.id, &record.id)?;
            self.writing.card = None;
            self.selection = record.id.clone();
            if form == 2 && window.get_page() == 2 {
                self.graph_focus = record.id.clone();
                graph_pin = Some((world.project.id.clone(), record.id.clone()));
            }
            saved_record = Some(record.id);
        }
        window.set_form(0);
        window.set_status("Сохранено.".into());
        self.reload(window)?;
        if let Some(id) = saved_record {
            if self.selection != id {
                self.reveal_record(window, id)?;
            }
        }
        if let Some((project, record)) = graph_pin {
            let mut next = self.preferences.clone();
            next.graph.pin(&project, &record);
            self.persist(next)?;
        }
        Ok(())
    }

    fn save_files(&mut self, window: &ArchiveWindow, storage: bool, export: bool) -> Result<()> {
        let mut next = self.preferences.clone();
        if storage {
            next.data_folder = folder(&window.get_database_folder())?;
        }
        if export {
            let output = folder(&window.get_export_folder())?;
            if output.as_ref().is_some_and(|path| !path.is_dir()) {
                return Err("Выберите существующую папку экспорта.".into());
            }
            next.export.folder = output;
            next.export.markdown = window.get_markdown();
            next.export.report = window.get_export_report();
            next.export.archived = window.get_export_archived();
            next.export.source_text = window.get_export_sources();
        }
        let new_default = next.data_folder.as_deref().unwrap_or(&self.default_folder);
        let changed = new_default != self.data_folder();
        let next_archive = if changed {
            self.ensure_transfer_idle()?;
            if self.local_job.is_some() {
                return Err(
                    "Дождитесь завершения задачи модели перед сменой папки проектов.".into(),
                );
            }
            let target = new_default.to_owned();
            self.flush_writing(window)?;
            let archive = Archive::new(target)?;
            archive.projects()?;
            next.last_project = None;
            Some(archive)
        } else {
            None
        };
        self.persist(next)?;
        if let Some(next) = next_archive {
            self.archive = next;
            self.archive_undo.clear();
            self.archive_redo.clear();
            self.configure_projects(window, None)?;
        }
        if storage {
            window.set_database_folder(self.data_folder().to_string_lossy().as_ref().into());
        }
        window.set_status(
            match (storage, export) {
                (true, true) => "Папки и настройки экспорта сохранены.",
                (true, false) => "Папка проектов сохранена.",
                _ => "Настройки экспорта сохранены.",
            }
            .into(),
        );
        Ok(())
    }

    fn import_document(&mut self, path: &Path, window: &ArchiveWindow) -> Result<()> {
        let id = &self.world.as_ref().ok_or("Откройте проект.")?.project.id;
        if path.metadata()?.len() > ebooks::MAX_BOOK_BYTES as u64 {
            return Err("Файл больше 64 МБ.".into());
        }
        let bytes = fs::read(path)?;
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("Источник");
        let ext = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let (title, body) = match ext.as_str() {
            "epub" | "fb2" | "zip" | "fbz" => {
                let format = if matches!(ext.as_str(), "zip" | "fbz") {
                    "fb2-zip"
                } else {
                    &ext
                };
                let book = ebooks::parse(format, &bytes)?;
                (
                    if book.title.is_empty() {
                        name.into()
                    } else {
                        book.title
                    },
                    book.body,
                )
            }
            "txt" | "md" | "markdown" => (
                name.into(),
                String::from_utf8(bytes).map_err(|_| "Текстовый файл должен быть в UTF-8.")?,
            ),
            _ => return Err("Выберите EPUB, FB2, TXT или Markdown.".into()),
        };
        let title = title.chars().take(180).collect();
        let source = self.archive.import_source(id, title, body)?;
        self.display_source(&source.id, window)?;
        self.reload(window)?;
        window.set_status("Источник добавлен.".into());
        Ok(())
    }

    fn display_source(&self, id: &str, window: &ArchiveWindow) -> Result<()> {
        let project = &self.world.as_ref().ok_or("Откройте проект.")?.project.id;
        let document = self.archive.source(project, id)?;
        window.set_reader_title(document.info.title.into());
        window.set_reader_body(
            if document.body.is_empty() && document.info.paragraph_count > 0 {
                i18n::text("Текст источника отсутствует в перенесённом проекте.").into()
            } else {
                document.body.into()
            },
        );
        window.set_reader_source_key(id.into());
        window.set_reader_fragment(false);
        window.set_reader_revision(window.get_reader_revision().wrapping_add(1));
        Ok(())
    }

    fn save_connection(&mut self, api: bool, window: &ArchiveWindow) -> Result<()> {
        let (service, raw_url, account, secret, model) = connection_fields(api, window);
        let url = if raw_url.trim().is_empty() {
            if !secret.is_empty() {
                return Err("Сначала укажите URL подключения.".into());
            }
            None
        } else {
            Some(connections::endpoint(&raw_url)?)
        };
        let mut next = self.preferences.clone();
        if api {
            next.connections.api_max_tokens = match window.get_api_max_tokens().trim() {
                "" => None,
                value => Some(value.parse().map_err(|_| {
                    "Введите положительное целое число для лимита генерации или оставьте поле пустым."
                })?),
            };
        }
        if let Some(url) = &url {
            connections::remember_secret(service, url, &account, &secret)?;
        }
        let address = url.map(|url| url.to_string()).unwrap_or_default();
        if api {
            next.connections.api_url = address;
            next.connections.api_model = model;
        } else {
            next.connections.webdav_url = address;
            next.connections.webdav_user = account;
        }
        self.persist(next)?;
        if api {
            window.set_api_secret("".into());
            let net = &self.preferences.connections;
            window.set_map_api_ready(!net.api_url.is_empty() && !net.api_model.is_empty());
            window.set_analysis_api_model(net.api_model.as_str().into());
        } else {
            window.set_webdav_secret("".into());
        }
        window.set_status("Настройки подключения сохранены.".into());
        Ok(())
    }

    fn forget_connection_secret(&self, api: bool, window: &ArchiveWindow) -> Result<()> {
        let net = &self.preferences.connections;
        let (service, address, account) = if api {
            (connections::Service::Api, net.api_url.as_str(), "")
        } else {
            (
                connections::Service::WebDav,
                net.webdav_url.as_str(),
                net.webdav_user.as_str(),
            )
        };
        if !address.is_empty() {
            connections::forget_secret(service, &connections::endpoint(address)?, account)?;
        }
        if api {
            window.set_api_secret("".into());
            window.set_status("Сохранённый ключ API удалён.".into());
        } else {
            window.set_webdav_secret("".into());
            window.set_status("Сохранённый пароль WebDAV удалён.".into());
        }
        Ok(())
    }
}

fn folder(value: &str) -> Result<Option<PathBuf>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err("Укажите абсолютный путь к папке.".into());
    }
    Ok(Some(path))
}

fn number<T: std::str::FromStr>(value: &str) -> Result<Option<T>> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    value
        .trim()
        .parse()
        .map(Some)
        .map_err(|_| "В поле даты или главы нужно число.".into())
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

fn localized_prompt(preferences: &Preferences, stage: PromptStage) -> String {
    let prompt = preferences.prompts.system_prompt(stage);
    if prompt == stage.default_prompt() {
        i18n::text(prompt)
    } else {
        prompt.into()
    }
}

fn connection_fields(
    api: bool,
    window: &ArchiveWindow,
) -> (Service, String, String, String, String) {
    if api {
        (
            Service::Api,
            window.get_api_url().to_string(),
            String::new(),
            window.get_api_secret().to_string(),
            window.get_api_model().trim().to_owned(),
        )
    } else {
        (
            Service::WebDav,
            window.get_webdav_url().to_string(),
            window.get_webdav_user().trim().to_owned(),
            window.get_webdav_secret().to_string(),
            String::new(),
        )
    }
}

macro_rules! bind {
    ($window:ident, $app:ident, $handler:ident, |$state:ident, $ui:ident $(, $argument:ident)*| $body:block) => {{
        let weak = $window.as_weak();
        let shared = Rc::clone(&$app);
        $window.$handler(move |$($argument),*| {
            if let Some($ui) = weak.upgrade() {
                let $state = &mut *shared.borrow_mut();
                let measurement = diagnostics::Operation::from_callback(stringify!($handler))
                    .and_then(|operation| $state.diagnostics.begin(operation));
                let result = (|| -> Result<()> { $body })();
                $state.diagnostics.complete(measurement, if result.is_ok() { diagnostics::Outcome::Ok } else { diagnostics::Outcome::Error });
                if let Err(error) = result {
                    $ui.set_status(error.to_string().into());
                }
            }
        });
    }};
}

fn connect(window: &ArchiveWindow, app: Rc<RefCell<App>>) {
    let canvas = Rc::new(RefCell::new(writing_canvas::Canvas::default()));
    let draw = canvas.clone();
    window.on_draw_writing_canvas(move |request| draw.borrow_mut().draw(request));
    let measure = canvas.clone();
    window.on_measure_writing_canvas(move |request| measure.borrow_mut().measure(&request));
    let hit = canvas.clone();
    window.on_hit_writing_canvas(move |x, y, word| hit.borrow().hit(x, y, word));
    window
        .on_move_writing_canvas(move |index, direction| canvas.borrow().vertical(index, direction));
    window.on_writing_visual_text(|source| {
        manuscript_projection::Projection::new(&source).text.into()
    });
    window.on_writing_visual_marks(|source, start, end| {
        let projection = manuscript_projection::Projection::new(&source);
        let range = writing_edit::selection(&projection.text, start, end);
        let mark = |flag| i32::from(projection.has_mark(range.clone(), flag));
        WritingMarks {
            bold: mark(|style| style.bold),
            italic: mark(|style| style.italic),
            underline: mark(|style| style.underline),
            strike: mark(|style| style.strike),
        }
    });
    window.on_writing_visual_selection(|source, start, end| {
        let projection = manuscript_projection::Projection::new(&source);
        CanvasSelection {
            start: projection.visual_offset(start.max(0) as usize) as i32,
            end: projection.visual_offset(end.max(0) as usize) as i32,
        }
    });
    bind!(
        window,
        app,
        on_select_interface_language,
        |state, ui, index| {
            let code = state
                .languages
                .code(index as usize)
                .ok_or("Выберите доступный язык.")?
                .to_owned();
            state.select_language(&ui, code)
        }
    );
    bind!(window, app, on_import_interface_translation, |state, ui| {
        state.import_translation(&ui)
    });
    bind!(window, app, on_export_interface_template, |state, ui| {
        files::save_file(state, &ui, &i18n::text("Шаблон перевода"), "translation-template.json", None, "json", |_state, ui, path| {
            i18n::export_template(path)?;
            ui.set_status("Шаблон сохранён. Поля code и name задают язык.".into());
            Ok(())
        })
    });
    model_workflow::start_polling(window, &app);
    let diagnostics = app.borrow().diagnostics.clone();
    let weak = window.as_weak();
    let service_log = diagnostics.clone();
    window.on_visit_section(move |index| {
        let section = if index == help_workflow::GUIDE_TAB {
            Some(diagnostics::Section::Guide)
        } else {
            diagnostics::Section::from_page(index)
        };
        if let Some(section) = section {
            service_log.section(section);
        }
        if index == 14 {
            if let Some(window) = weak.upgrade() {
                help_workflow::show_diagnostics(&window, &service_log);
            }
        }
    });
    bind!(
        window,
        app,
        on_finish_onboarding,
        |state, ui, destination, completed| {
            state.finish_onboarding(&ui, destination, completed)
        }
    );
    bind!(
        window,
        app,
        on_set_diagnostics_consent,
        |state, ui, accepted| {
            state.update_diagnostics(&ui, true, accepted);
            Ok(())
        }
    );
    bind!(
        window,
        app,
        on_set_diagnostics_enabled,
        |state, ui, enabled| {
            state.update_diagnostics(&ui, false, enabled);
            Ok(())
        }
    );
    bind!(window, app, on_preview_diagnostics, |state, ui| {
        state.preview_diagnostics(&ui)
    });
    bind!(window, app, on_export_diagnostics, |state, ui| {
        state.export_diagnostics(&ui)
    });
    bind!(window, app, on_clear_diagnostics, |state, ui| {
        state.clear_diagnostics(&ui)
    });
    window.on_check_update({
        let weak = window.as_weak();
        let shared = Rc::clone(&app);
        move || {
            if let Some(ui) = weak.upgrade() {
                shared.borrow_mut().check_updates(&ui, false);
            }
        }
    });
    window.on_install_update({
        let weak = window.as_weak();
        let shared = Rc::clone(&app);
        move || {
            if let Some(ui) = weak.upgrade() {
                if let Err(error) = shared.borrow_mut().install_update(&ui) {
                    ui.set_update_status(crate::i18n::text(&error.to_string()).into());
                }
            }
        }
    });
    bind!(window, app, on_open_project, |state, ui, index| {
        state.open_project(&ui, index)
    });
    bind!(window, app, on_create_sample, |state, ui| {
        state.create_sample(&ui)
    });
    bind!(window, app, on_begin_edit, |state, ui, form| {
        state.begin(&ui, form)
    });
    bind!(window, app, on_save_draft, |state, ui| {
        state.save_draft(&ui)
    });
    bind!(window, app, on_choose_card_picture, |state, ui| {
        state.choose_card_image(&ui)
    });
    bind!(window, app, on_remove_card_picture, |state, ui, index| {
        if let Ok(index) = usize::try_from(index) {
            state.card_media.remove(&ui, index);
        }
        Ok(())
    });
    bind!(
        window,
        app,
        on_open_card_picture,
        |state, ui, draft, index| { state.open_card_image(&ui, draft, index) }
    );
    bind!(window, app, on_world_open, |state, ui,key| {state.open_world(&ui,&key)});
    bind!(window, app, on_world_refresh, |state, ui| {state.world_refresh(&ui,None)});
    bind!(window, app, on_world_pick, |state, ui,i| {state.world_refresh(&ui,i.try_into().ok())});
    bind!(window, app, on_world_time, |state, ui| {state.apply_world_cut(&ui)});
    bind!(window, app, on_world_graph, |state, ui| {state.world_graph(&ui)});
    bind!(window, app, on_wiki_catalog, |state, ui| {state.wiki_catalog(&ui)});
    bind!(window, app, on_wiki_synthesize, |state, ui| {state.start_wiki_synthesis(&ui)});
    bind!(window, app, on_world_proof, |state, ui,src,p| {state.world_proof(&ui,&src,p)});
    bind!(window, app, on_world_resolve, |state, ui,key,note| {state.explain(&ui,&key,&note)});
    bind!(window, app, on_world_choose_projector, |state, ui| {
        files::pick_file(state,&ui,"mmproj",&["gguf"],|_,ui,path|{ui.set_world_projector(path.to_string_lossy().as_ref().into());Ok(())})
    });
    bind!(window, app, on_edit_comic, |state, ui, action| {state.edit_comic(&ui,action)});
    bind!(window, app, on_world_comics, |state, ui| {
        files::pick_files(state,&ui,"Манга и комиксы",&["cbz","png","jpg","jpeg","webp","pdf"],|app,ui,paths|app.start_comic(ui,paths))
    });
    bind!(window, app, on_refresh_view, |state, ui| {
        if ui.get_page() == 2 && state.world.is_some() {
            state.update_graph(&ui)
        } else {
            state.refresh(&ui)
        }
    });
    bind!(
        window,
        app,
        on_select_timeline_boundary,
        |state, ui, end, index| { state.select_timeline_boundary(&ui, end, index) }
    );
    bind!(window, app, on_save_timeline_view, |state, ui| {
        let mut next = state.preferences.clone();
        next.timeline_list = ui.get_timeline_list();
        next.timeline_horizontal = ui.get_timeline_horizontal();
        state.persist(next)
    });
    bind!(window, app, on_select_timeline_moment, |state, ui, key| {
        state.select_timeline_moment(&ui, &key);
        Ok(())
    });
    bind!(window, app, on_open_maps, |state, ui| {
        state.open_maps(&ui)
    });
    bind!(window, app, on_import_map, |state, ui| {
        state.import_map(&ui)
    });
    bind!(window, app, on_list_maps, |state, ui| {
        state.list_maps(&ui)
    });
    bind!(window, app, on_select_map, |state, ui, index| {
        state.select_map(&ui, index)
    });
    bind!(window, app, on_rename_map, |state, ui| {
        state.update_current_map(&ui, false)
    });
    bind!(window, app, on_archive_map, |state, ui| {
        state.update_current_map(&ui, true)
    });
    bind!(window, app, on_delete_map, |state, ui, key| {
        state.delete_current_map(&ui, key.as_str())
    });
    bind!(window, app, on_list_map_cards, |state, ui| {
        state.list_map_cards(&ui)
    });
    bind!(window, app, on_place_map_pin, |state, ui, mode, x, y| {
        state.place_map_pin(&ui, mode, x, y)
    });
    bind!(window, app, on_select_map_pin, |state, ui, key| {
        state.select_map_pin(&ui, &key)
    });
    bind!(window, app, on_save_map_pin, |state, ui| {
        state.save_map_pin(&ui)
    });
    bind!(window, app, on_delete_map_pin, |state, ui| {
        state.delete_map_pin(&ui)
    });
    bind!(window, app, on_open_map_card, |state, ui, id| {
        state.open_map_card(&ui, &id)
    });
    bind!(window, app, on_add_map_context_card, |state, ui| {
        state.add_map_context_card(&ui)
    });
    bind!(window, app, on_use_map_pin_cards, |state, ui| {
        state.use_map_pin_cards(&ui)
    });
    bind!(window, app, on_remove_map_context_card, |state, ui, id| {
        state.remove_map_context_card(&ui, &id);
        Ok(())
    });
    bind!(window, app, on_preview_map_context, |state, ui| {
        state.preview_map_context(&ui)
    });
    bind!(
        window,
        app,
        on_generate_map_prompt,
        |state, ui, external| { state.generate_map_prompt(&ui, external) }
    );
    bind!(window, app, on_enable_map_render, |state, ui, enabled| {
        state.enable_map_render(&ui, enabled)
    });
    bind!(window, app, on_select_map_generator, |state, ui, index| {
        state.select_map_generator(&ui, index)
    });
    bind!(window, app, on_download_map_generator, |state, ui| {
        state.download_map_generator(&ui)
    });
    bind!(window, app, on_install_map_engine, |state, ui, index| {
        state.install_map_engine(&ui, index)
    });
    bind!(window, app, on_browse_map_engine, |state, ui| {
        state.browse_map_engine(&ui)
    });
    bind!(window, app, on_map_render_help, |state, _ui, page| {
        state.map_render_help(page)
    });
    bind!(window, app, on_outline_for_map, |state, ui, from_map| {
        state.outline_for_map(&ui, from_map)
    });
    bind!(window, app, on_generate_map_image, |state, ui| {
        state.generate_map_image(&ui)
    });
    bind!(window, app, on_save_generated_map, |state, ui| {
        state.save_generated_map(&ui)
    });
    bind!(window, app, on_discard_generated_map, |state, ui| {
        state.discard_generated_map(&ui);
        Ok(())
    });
    bind!(window, app, on_open_writing, |state, ui| {
        state.open_writing(&ui)
    });
    bind!(window, app, on_list_writing, |state, ui| {
        state.list_writing(&ui)
    });
    bind!(window, app, on_new_writing, |state, ui, note| {
        state.new_writing(&ui, note)
    });
    bind!(window, app, on_open_writing_document, |state, ui, key| {
        state.select_writing(&ui, &key)
    });
    bind!(window, app, on_import_writing, |state, ui| {
        state.import_writing(&ui)
    });
    bind!(window, app, on_save_writing, |state, ui| {
        state.flush_writing(&ui)
    });
    bind!(window, app, on_duplicate_writing, |state, ui| {
        state.duplicate_writing(&ui)
    });
    bind!(window, app, on_archive_writing, |state, ui| {
        state.archive_writing(&ui)
    });
    bind!(window, app, on_delete_writing, |state, ui, key| {
        state.delete_writing(&ui, &key)
    });
    bind!(window, app, on_export_writing, |state, ui, kind| {
        state.export_writing(&ui, kind)
    });
    bind!(window, app, on_change_writing, |state, ui, body| {
        state.change_writing(&ui, body)
    });
    bind!(window, app, on_preview_writing, |state, ui| {
        state.preview_writing(&ui)
    });
    bind!(
        window,
        app,
        on_command_writing,
        |state, ui, action, anchor, caret| { state.command_writing(&ui, &action, anchor, caret) }
    );
    bind!(
        window,
        app,
        on_command_visual_writing,
        |state, ui, action, anchor, caret| {
            state.command_visual_writing(&ui, &action, anchor, caret)
        }
    );
    bind!(
        window,
        app,
        on_edit_visual_writing,
        |state, ui, text, anchor, caret| { state.edit_visual_writing(&ui, &text, anchor, caret) }
    );
    bind!(
        window,
        app,
        on_writing_font,
        |state, ui, index, anchor, caret| {
            state.format_writing_font(&ui, index, anchor, caret, false)
        }
    );
    bind!(
        window,
        app,
        on_writing_visual_font,
        |state, ui, index, anchor, caret| {
            state.format_writing_font(&ui, index, anchor, caret, true)
        }
    );
    bind!(
        window,
        app,
        on_apply_writing_colour,
        |state, ui, colour, anchor, caret| {
            state.command_writing(&ui, &format!("colour:{}", view::hex(colour)), anchor, caret)
        }
    );
    bind!(
        window,
        app,
        on_apply_writing_visual_colour,
        |state, ui, colour, anchor, caret| {
            state.command_visual_writing(
                &ui,
                &format!("colour:{}", view::hex(colour)),
                anchor,
                caret,
            )
        }
    );
    bind!(
        window,
        app,
        on_search_writing,
        |state, ui, action, needle, replacement, match_case, anchor, caret| {
            state.search_writing(
                &ui,
                action,
                &needle,
                &replacement,
                match_case,
                anchor,
                caret,
                false,
            )
        }
    );
    bind!(
        window,
        app,
        on_search_visual_writing,
        |state, ui, action, needle, replacement, match_case, anchor, caret| {
            state.search_writing(
                &ui,
                action,
                &needle,
                &replacement,
                match_case,
                anchor,
                caret,
                true,
            )
        }
    );
    bind!(window, app, on_accept_writing_revision, |state, ui| {
        state.apply_writing_revision(&ui)
    });
    bind!(window, app, on_discard_writing_revision, |state, ui| {
        state.discard_writing_revision(&ui);
        Ok(())
    });
    bind!(window, app, on_save_writing_options, |state, ui| {
        state.save_writing_options(&ui)
    });
    bind!(
        window,
        app,
        on_apply_writing_view_colour,
        |state, ui, ink, colour| {
            let mut options = ui.get_writing_options();
            if ink {
                options.ink = view::hex(colour).into();
            } else {
                options.paper = view::hex(colour).into();
            }
            ui.set_writing_options(options);
            state.save_writing_options(&ui)
        }
    );
    bind!(window, app, on_load_writing_prompt, |state, ui, index| {
        state.load_writing_prompt(&ui, index);
        Ok(())
    });
    bind!(window, app, on_new_writing_prompt, |state, ui| {
        state.load_writing_prompt(&ui, -1);
        Ok(())
    });
    bind!(window, app, on_save_writing_prompt, |state, ui| {
        state.save_writing_prompt(&ui)
    });
    bind!(window, app, on_remove_writing_prompt, |state, ui| {
        state.remove_writing_prompt(&ui)
    });
    bind!(window, app, on_save_graph_display, |state, ui| {
        state.save_graph_display(&ui)
    });
    bind!(window, app, on_save_graph_zoom, |state, ui| {
        state.save_graph_zoom(&ui)
    });
    bind!(window, app, on_select_graph_root, |state, ui, index| {
        state.select_graph_root(&ui, index)
    });
    bind!(window, app, on_focus_graph_node, |state, ui, key| {
        state.focus_graph_node(&ui, &key)
    });
    bind!(window, app, on_inspect_graph_card, |state, ui, key| {
        state.inspect_graph_card(&ui, &key)
    });
    bind!(window, app, on_inspect_graph_picture, |state, ui, index| {
        state.inspect_graph_picture(&ui, index)
    });
    bind!(window, app, on_begin_graph_link, |state, ui, from, to| {
        state.begin_graph_link(&ui, &from, &to)
    });
    bind!(window, app, on_pin_graph_card, |state, ui, index| {
        state.pin_graph_card(&ui, index)
    });
    bind!(window, app, on_reset_graph_positions, |state, ui| {
        state.reset_graph_positions(&ui)
    });
    bind!(
        window,
        app,
        on_move_graph_card,
        |state, ui, key, x, y, commit| { state.move_graph_card(&ui, &key, x, y, commit) }
    );
    bind!(window, app, on_select_graph_moment, |state, ui, index| {
        state.select_graph_moment(&ui, index)
    });
    bind!(window, app, on_set_graph_filters, |state, ui, filters| {
        state.set_graph_filters(&ui, filters)
    });
    bind!(window, app, on_set_graph_tag, |state, ui, name, checked| {
        state.set_graph_tag(&ui, &name, checked)
    });
    bind!(window, app, on_reset_graph_filters, |state, ui| {
        state.reset_graph_filters(&ui)
    });
    bind!(
        window,
        app,
        on_apply_graph_colour,
        |state, ui, index, colour| {
            let hex = view::hex(colour);
            if index < 0 {
                state.set_graph_card_colour(&ui, &hex)
            } else {
                state.set_graph_colour(&ui, index, &hex)
            }
        }
    );
    bind!(
        window,
        app,
        on_set_graph_colour,
        |state, ui, index, colour| { state.set_graph_colour(&ui, index, &colour) }
    );
    bind!(
        window,
        app,
        on_set_graph_card_colour,
        |state, ui, colour| { state.set_graph_card_colour(&ui, &colour) }
    );
    bind!(window, app, on_reset_graph_palette, |state, ui| {
        state.reset_graph_palette(&ui)
    });
    bind!(window, app, on_select_filter, |state, ui, field, index| {
        state.select_filter(&ui, field, index)
    });
    bind!(window, app, on_draft_kind_changed, |state, ui, index| {
        let world = state.world.as_ref().ok_or("Откройте проект.")?;
        let entry = state.draft_type(world, index)?;
        ui.set_draft_has_dates(entry.kind == Kind::Event);
        catalog::draft_subcategories(world, &ui, entry.key(), None);
        Ok(())
    });
    bind!(window, app, on_manager_kind_changed, |state, ui| {
        let world = state.world.as_ref().ok_or("Откройте проект.")?;
        catalog::manager_categories(world, &ui);
        Ok(())
    });
    bind!(window, app, on_create_subcategory, |state, ui| {
        state.create_subcategory(&ui)
    });
    bind!(window, app, on_create_record_type, |state, ui| {
        state.create_record_type(&ui)
    });
    bind!(window, app, on_create_tag, |state, ui, assign| {
        state.create_tag(&ui, assign)
    });
    bind!(
        window,
        app,
        on_toggle_draft_tag,
        |_state, ui, index, assigned| {
            let tags = ui.get_draft_tags();
            if let Ok(index) = usize::try_from(index) {
                if let Some(mut tag) = tags.row_data(index) {
                    tag.assigned = assigned;
                    tags.set_row_data(index, tag);
                }
            }
            Ok(())
        }
    );
    bind!(window, app, on_select_record, |state, ui, key| {
        state.reveal_record(&ui, key.into())
    });
    bind!(window, app, on_toggle_archive, |state, ui| {
        let world = state.world.as_ref().ok_or("Откройте проект.")?;
        let entry = world
            .records
            .iter()
            .find(|entry| entry.id == state.selection)
            .ok_or("Выберите запись.")?;
        let change = ArchiveChange {
            project: world.project.id.clone(), card: entry.id.clone(), archived: entry.archived,
        };
        state.archive.set_archived(&change.project, &change.card, !change.archived)?;
        state.archive_undo.push(change);
        state.archive_redo.clear();
        state.reload(&ui)
    });
    bind!(window, app, on_undo_archive_change, |state, ui, redo| {
        let Some(world) = &state.world else { return Ok(()) };
        let (from, to) = if redo {
            (&mut state.archive_redo, &mut state.archive_undo)
        } else {
            (&mut state.archive_undo, &mut state.archive_redo)
        };
        if let Some(index) = from.iter().rposition(|change| change.project == world.project.id) {
            let change = &from[index];
            state.archive.set_archived(&change.project, &change.card, change.archived)?;
            let mut change = from.remove(index);
            change.archived = !change.archived;
            to.push(change);
            state.reload(&ui)?;
        }
        Ok(())
    });
    bind!(window, app, on_import_source, |state, ui| {
        files::pick_file(state, &ui, &i18n::text("Источники"), &["epub", "fb2", "fbz", "zip", "txt", "md"], |state, ui, path| {
            state.import_document(&path, ui)
        })
    });
    bind!(window, app, on_open_source, |state, ui, key| {
        state.display_source(&key, &ui)
    });
    bind!(window, app, on_close_reader, |_state, ui| {
        ui.set_reader_source_key("".into());
        ui.set_reader_title("".into());
        ui.set_reader_body("".into());
        Ok(())
    });
    bind!(
        window,
        app,
        on_open_source_fragment,
        |state, ui, key, paragraph| {
            let project = &state.world.as_ref().ok_or("Откройте проект.")?.project.id;
            let source = state.archive.source(project, &key)?;
            if source.body.is_empty() && source.info.paragraph_count > 0 {
                ui.set_reader_title(source.info.title.into());
                ui.set_reader_body(
                    i18n::text("Текст источника отсутствует в перенесённом проекте.").into(),
                );
            } else if let Ok(index) = usize::try_from(paragraph - 1) {
                let fragment = source
                    .body
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .nth(index)
                    .ok_or("Абзац источника не найден.")?;
                ui.set_reader_title(
                    i18n::text(&format!("{} · абзац {paragraph}", source.info.title)).into(),
                );
                ui.set_reader_body(fragment.into());
            } else {
                ui.set_reader_title(source.info.title.into());
                ui.set_reader_body(source.body.into());
            }
            ui.set_page(3);
            ui.set_reader_source_key(key);
            ui.set_reader_fragment(paragraph > 0);
            ui.set_reader_revision(ui.get_reader_revision().wrapping_add(1));
            ui.set_status("".into());
            Ok(())
        }
    );
    bind!(window, app, on_export_project, |state, ui| {
        state.export_project(&ui)
    });
    bind!(window, app, on_import_project, |state, ui| {
        state.import_project(&ui)
    });
    bind!(window, app, on_change_scheme, |state, ui, dark| {
        state.appearance.set_color_mode(if dark {
            InterfaceColorMode::Dark
        } else {
            InterfaceColorMode::Light
        });
        state.refresh_appearance(&ui)
    });
    bind!(window, app, on_select_interface_design, |state, ui, index| {
        state.select_interface_design(&ui, index)
    });
    bind!(window, app, on_select_interface_color_mode, |state, ui, index| {
        state.select_interface_color_mode(&ui, index)
    });
    bind!(window, app, on_update_system_colour, |state, ui| {
        if state.update_system_colour() {
            state.refresh_appearance(&ui)?;
        }
        Ok(())
    });
    bind!(window, app, on_change_colour, |state, ui, index, value| {
        if settings::valid_colour(&value) {
            state.preview_palette_colour(&ui, index as usize, &value)?;
            state.show_writing_appearance(&ui);
            state.refresh(&ui)?;
        }
        Ok(())
    });
    bind!(
        window,
        app,
        on_preview_colour,
        |state, ui, index, colour| {
            let hex = view::hex(colour);
            state.preview_palette_colour(&ui, index as usize, &hex)
        }
    );
    bind!(window, app, on_finish_colour, |state, ui| {
        state.show_writing_appearance(&ui);
        state.refresh(&ui)
    });
    bind!(window, app, on_reset_palette, |state, ui| {
        state.appearance.reset_palette();
        state.apply_palette(&ui);
        state.show_writing_appearance(&ui);
        state.refresh(&ui)
    });
    bind!(window, app, on_set_font, |state, ui, reading, index| {
        state.set_font(reading, index, &ui)
    });
    bind!(window, app, on_import_font, |state, ui| {
        files::pick_file(state, &ui, &i18n::text("Шрифт"), &["ttf", "otf"], |state, ui, path| {
            state.fonts.import(&path)?;
            state.font_options = state.fonts.options()?;
            state.font_list(ui);
            ui.set_status("Шрифт доступен в списках гарнитур.".into());
            Ok(())
        })
    });
    bind!(window, app, on_save_appearance, |state, ui| {
        state.save_appearance(&ui)
    });
    bind!(window, app, on_save_android_preferences, |state, ui| {
        state.save_android_preferences(&ui)
    });
    bind!(window, app, on_save_panel_widths, |state, ui| {
        let mut next = state.preferences.clone();
        next.panel_widths = PanelWidths::new(
            ui.get_sidebar_preferred(),
            ui.get_catalog_preferred(),
            ui.get_writing_list_preferred(),
            ui.get_writing_list_collapsed(),
        );
        next.sidebar_collapsed = ui.get_sidebar_collapsed();
        next.analysis_panel_split = Some((ui.get_analysis_left(), ui.get_analysis_right()));
        state.persist(next)
    });
    bind!(window, app, on_edit_shortcut, |_state, ui, index, binding| {
        let rows = ui.get_shortcut_rows();
        if let Some(mut row) = rows.row_data(index as usize) {
            row.binding = binding;
            rows.set_row_data(index as usize, row);
        }
        Ok(())
    });
    bind!(window, app, on_save_shortcuts, |state, ui, reset| {
        state.save_shortcuts(&ui, reset)
    });
    window.on_shortcut_action({
        let app = Rc::clone(&app);
        move |event| {
            app.borrow().shortcut_action(&event.text, event.modifiers.control || event.modifiers.meta,
                event.modifiers.shift, event.modifiers.alt)
        }
    });
    bind!(window, app, on_undo_analysis_marks, |state, ui, redo| {
        state.undo_analysis_marks(&ui, redo)
    });
    bind!(window, app, on_browse_folder, |state, ui, export| {
        let directory = if export {
            state.preferences.export.folder.clone()
        } else {
            Some(state.data_folder().to_path_buf())
        };
        files::pick_folder(state, &ui, &i18n::text("Выбор папки"), directory.as_deref(), move |_state, ui, path| {
            if export {
                ui.set_export_folder(path.to_string_lossy().as_ref().into());
            } else {
                ui.set_database_folder(path.to_string_lossy().as_ref().into());
            }
            Ok(())
        })
    });
    bind!(window, app, on_save_files, |state, ui| {
        state.save_files(&ui, true, true)
    });
    bind!(window, app, on_save_storage, |state, ui, export| {
        state.save_files(&ui, !export, export)
    });
    #[cfg(not(target_os = "android"))]
    bind!(window, app, on_export_mcp, |state, ui, single, write| {
        let executable = std::env::current_exe()?;
        let mut args = vec![
            String::from("--mcp"),
            String::from("--projects"),
            state
                .data_folder()
                .to_str()
                .ok_or("Путь данных не является UTF-8.")?
                .to_owned(),
        ];
        if single {
            let project = state
                .world
                .as_ref()
                .ok_or("Проект не выбран.")?;
            args.push(String::from("--project"));
            args.push(project.project.id.clone());
        }
        if write {
            args.push(String::from("--write"));
        }
        let payload = serde_json::json!({
            "mcpServers": {
                "writers-workshop": {
                    "command": executable,
                    "args": args,
                }
            }
        });
        let bytes = serde_json::to_vec_pretty(&payload)?;
        crate::files::save_file(
            state,
            &ui,
            "Настройки MCP",
            "writers-workshop-mcp.json",
            None,
            "json",
            move |_app, window, path| {
                if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
                    return Err("Ожидается файл с расширением .json.".into());
                }
                let mut file = std::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(path)?;
                std::io::Write::write_all(&mut file, &bytes)?;
                window.set_status("Настройки MCP сохранены.".into());
                Ok(())
            },
        )
    });
    #[cfg(not(target_os = "android"))]
    bind!(window, app, on_refresh_mcp, |state, ui| {
        if state.local_job.is_some()
            || state.transfer_job.is_some()
            || ui.get_network_busy()
        {
            return Err("Дождитесь завершения текущей задачи.".into());
        }
        state.flush_writing(&ui)?;
        let active = state.world.as_ref().map(|world| world.project.id.clone());
        state.configure_projects(&ui, active.as_deref())?;
        ui.set_status("Проекты обновлены.".into());
        Ok(())
    });
    bind!(window, app, on_remove_project, |state, ui, index| {
        state.remove_project(&ui, index)
    });
    bind!(window, app, on_save_map_zoom, |state, ui| {
        let mut next = state.preferences.clone();
        next.map_zoom = settings::MapZoom::new(ui.get_map_zoom_min(), ui.get_map_zoom_max());
        state.persist(next)?;
        ui.set_status("Настройки сохранены.".into());
        Ok(())
    });
    bind!(window, app, on_save_connection, |state, ui, api| {
        state.save_connection(api, &ui)
    });
    bind!(
        window,
        app,
        on_forget_connection_secret,
        |state, ui, api| { state.forget_connection_secret(api, &ui) }
    );
    bind!(window, app, on_switch_prompt, |state, ui, index| {
        state.switch_prompt(&ui, index)
    });
    bind!(window, app, on_restore_prompt, |state, ui| {
        ui.set_prompt_text(
            i18n::text(PromptStage::ALL[state.prompt_stage].default_prompt()).into(),
        );
        ui.set_status("Исходный текст восстановлен в редакторе. Сохраните промпты.".into());
        Ok(())
    });
    bind!(window, app, on_save_prompts, |state, ui| {
        state.save_prompts(&ui)
    });
    bind!(window, app, on_browse_local, |state, ui, engine| {
        state.choose_local_file(&ui, engine)
    });
    bind!(window, app, on_install_local_engine, |state, ui| {
        state.download_local_engine(&ui)
    });
    bind!(window, app, on_download_local_model, |state, ui| {
        state.download_local_model(&ui)
    });
    bind!(window, app, on_save_local_profile, |state, ui| {
        state.save_local_profile(&ui)
    });
    bind!(window, app, on_test_local_profile, |state, ui| {
        state.test_local_model(&ui)
    });
    bind!(window, app, on_assess_local_profile, |state, ui| {
        state.assess_local_model(&ui)
    });
    bind!(window, app, on_cancel_local_job, |state, ui| {
        state.cancel_local_job(&ui);
        Ok(())
    });
    bind!(window, app, on_local_help, |_state, _ui, page| {
        model_workflow::vendor_help(page)
    });
    bind!(window, app, on_open_analysis, |state, ui, source| {
        state.open_analysis(&ui, (!source.is_empty()).then_some(source.as_str()))
    });
    let weak = window.as_weak();
    let analysis_app = Rc::clone(&app);
    window.on_save_analysis_settings(move |config, maintenance| {
        let Some(window) = weak.upgrade() else {
            return "".into();
        };
        match analysis_app.borrow_mut().save_analysis_pipelines(&window, config, maintenance) {
            Ok(()) => "".into(),
            Err(error) => i18n::text(&error.to_string()).into(),
        }
    });
    bind!(window, app, on_start_analysis, |state, ui| {
        state.start_analysis(&ui)
    });
    bind!(window, app, on_refresh_analysis_chapters, |state, ui| {
        state.refresh_analysis_chapters(&ui)
    });
    bind!(window, app, on_pause_analysis, |state, ui, paused| {
        state.pause_analysis(&ui, paused)
    });
    bind!(window, app, on_discard_analysis, |state, ui| {
        state.discard_analysis(&ui)
    });
    bind!(
        window,
        app,
        on_mark_analysis_item,
        |state, ui, index, checked, mode| {
            state.mark_analysis_item(&ui, index, checked, mode)
        }
    );
    bind!(window, app, on_select_analysis_draft, |state, ui, index| {
        state.select_analysis_draft(&ui, index)
    });
    bind!(window, app, on_apply_analysis, |state, ui| {
        state.apply_analysis(&ui)
    });
    bind!(window, app, on_save_analysis_pipelines, |state, ui| {
        state.save_analysis_pipelines(
            &ui,
            ui.get_analysis_pipeline_config(),
            ui.get_maintenance_config(),
        )
    });
    bind!(window, app, on_run_maintenance, |state, ui| {
        state.run_maintenance(&ui)
    });
    bind!(window, app, on_toggle_maintenance_item, |state, ui, index, checked, mode| {
        state.toggle_maintenance_item(&ui, index, checked, mode);
        Ok(())
    });
    bind!(window, app, on_apply_maintenance, |state, ui| {
        state.apply_maintenance(&ui)
    });
    bind!(window, app, on_clear_maintenance, |state, ui| {
        state.clear_maintenance(&ui);
        Ok(())
    });

    let weak = window.as_weak();
    window.on_test_connection(move |api, completion| {
        let Some(window) = weak.upgrade() else {
            return;
        };
        let (service, raw_url, user, secret, model) = connection_fields(api, &window);
        let measurement = diagnostics.begin(if api {
            diagnostics::Operation::TestApi
        } else {
            diagnostics::Operation::TestWebDav
        });
        let endpoint = match connections::endpoint(&raw_url) {
            Ok(url) => url,
            Err(error) => {
                diagnostics.complete(measurement, diagnostics::Outcome::Error);
                window.set_status(error.to_string().into());
                return;
            }
        };
        window.set_network_busy(true);
        window.set_status("Проверка подключения…".into());
        let weak = weak.clone();
        let logger = diagnostics.clone();
        std::thread::spawn(move || {
            let result = connections::probe(service, endpoint, &user, &secret, &model, completion);
            logger.complete(
                measurement,
                if result.is_ok() {
                    diagnostics::Outcome::Ok
                } else {
                    diagnostics::Outcome::Error
                },
            );
            let message = result.unwrap_or_else(|error| error.to_string());
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(window) = weak.upgrade() {
                    window.set_status(message.into());
                    window.set_network_busy(false);
                }
            });
        });
    });
}

fn open_window(data: PathBuf, config: &Path) -> Result<(ArchiveWindow, Rc<RefCell<App>>)> {
    let started = Instant::now();
    let window = ArchiveWindow::new()?;
    window.global::<ListSearch>().on_filter(|model, query| {
        view::rows(search::indices(&model, &query))
    });
    window.set_app_version(env!("CARGO_PKG_VERSION").into());
    window.set_app_author(env!("CARGO_PKG_AUTHORS").into());
    window.set_about_notices(view::rows(vec![
        AboutNotice {
            title: "Apache License 2.0".into(),
            body: format!(
                "{}\n\n{}",
                include_str!("../../NOTICE").trim(),
                include_str!("../../LICENSE").trim(),
            )
            .into(),
        },
        AboutNotice {
            title: "Slint".into(),
            body: include_str!("../assets/slint-royalty-free-2.0.md").trim().into(),
        },
        AboutNotice {
            title: "Inter".into(),
            body: include_str!("../assets/inter.txt").trim().into(),
        },
        AboutNotice {
            title: "Golos Text".into(),
            body: include_str!("../assets/golos-text.txt").trim().into(),
        },
        AboutNotice {
            title: "Source Serif 4".into(),
            body: include_str!("../assets/source-serif-4.txt").trim().into(),
        },
    ]));
    let mut state = App::new(data, config)?;
    #[cfg(target_os = "android")]
    files::register_startup(&mut state);
    let locale = window.global::<I18n>();
    locale.on_lookup(|text, _| i18n::text(text.as_str()).into());
    locale.set_revision(1);
    window.global::<Style>().set_mobile_build(cfg!(target_os = "android"));
    state.apply_appearance(&window);
    window.set_timeline_list(state.preferences.timeline_list);
    window.set_timeline_horizontal(state.preferences.timeline_horizontal);
    window.set_analysis_preset(AnalysisPreferences::preset_index(state.preferences.analysis.preset) as i32);
    window.set_analysis_via_api(cfg!(target_os = "android") || state.preferences.analysis.via_api);
    window.set_analysis_language(state.preferences.analysis.language);
    state.show_analysis_fragments(&window);
    state.show_analysis_pipeline_settings(&window);
    state.setup_fields(&window);
    let demo = state
        .preferences
        .demo_language
        .as_deref()
        .map(demo_project::for_language);
    if let Some(demo) = &demo {
        demo.ensure(state.data_folder())?;
    }
    let last = state.preferences.last_project.clone();
    state.configure_projects(
        &window,
        last.as_deref()
            .or_else(|| demo.as_ref().map(|demo| demo.id)),
    )?;
    if state.diagnostics.initialize(started.elapsed()).is_err() {
        window.set_diagnostics_status("Не удалось открыть журнал диагностики.".into());
    }
    help_workflow::show_diagnostics(&window, &state.diagnostics);
    let state = Rc::new(RefCell::new(state));
    connect(&window, state.clone());
    let weak = window.as_weak();
    let app = Rc::downgrade(&state);
    window.window().on_close_requested(move || {
        if let Some((window, app)) = weak.upgrade().zip(app.upgrade()) {
            let Ok(mut app) = app.try_borrow_mut() else {
                return slint::CloseRequestResponse::KeepWindowShown;
            };
            if let Err(error) = app.ensure_transfer_idle() {
                window.set_status(error.to_string().into());
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            let measurement = app.diagnostics.begin(diagnostics::Operation::SaveWriting);
            if let Err(error) = app.flush_writing(&window) {
                app.diagnostics
                    .complete(measurement, diagnostics::Outcome::Error);
                window.set_status(error.to_string().into());
                return slint::CloseRequestResponse::KeepWindowShown;
            }
        }
        slint::CloseRequestResponse::HideWindow
    });
    Ok((window, state))
}

fn startup_project() -> Option<PathBuf> {
    std::env::args_os().nth(1).map(PathBuf::from).filter(|path| {
        path.extension()
            .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("writerproj"))
    })
}

pub fn run() -> Result<()> {
    #[cfg(not(target_os = "android"))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--mcp")) {
        let args = std::env::args_os().skip(2)
            .map(|s| s.into_string().map_err(|_| "Аргумент MCP не является строкой UTF-8"))
            .collect::<std::result::Result<Vec<String>, _>>()?;
        return mcp::run(args);
    }
    let startup_project = startup_project();
    #[cfg(not(target_os = "android"))]
    let data = dirs::data_local_dir()
        .ok_or("Не удалось определить папку данных.")?
        .join(APP_ID);
    #[cfg(not(target_os = "android"))]
    let config = dirs::config_dir()
        .ok_or("Не удалось определить папку настроек.")?
        .join(APP_ID);
    // Keep an opt-in preview build and its schema migrations away from installed projects.
    #[cfg(all(debug_assertions, not(target_os = "android")))]
    let (data, config) = if option_env!("WRITER_ARCHIVE_PREVIEW") == Some("1") {
        let root = std::env::current_exe()?.with_file_name("preview");
        (root.join("data"), root.join("config"))
    } else {
        (data, config)
    };
    #[cfg(target_os = "android")]
    let android_root = android::files_directory()?;
    #[cfg(target_os = "android")]
    let data = android_root.join("data");
    #[cfg(target_os = "android")]
    let config = android_root.join("config");
    #[cfg(windows)]
    if let Ok(executable) = std::env::current_exe() {
        let marker = executable.with_file_name(settings::INSTALL_LANGUAGE_FILE);
        if marker.is_file() {
            SettingsStore::open(&config)?.apply_install_language(&marker)?;
        }
    }
    let (window, state) = open_window(data, &config)?;
    window.set_onboarding_open(
        startup_project.is_none() && !state.borrow().preferences.onboarding_seen,
    );
    if let Some(path) = startup_project {
        if let Err(error) = state.borrow_mut().import_project_from(&window, path) {
            window.set_status(i18n::text(&error.to_string()).into());
        }
    }
    let logger = state.borrow().diagnostics.clone();
    let panic_logger = logger.clone();
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        panic_logger.panic();
        previous_hook(info);
    }));
    #[cfg(any(windows, target_os = "android"))]
    state.borrow_mut().check_updates(&window, true);
    let result = window.run();
    logger.finish(if result.is_ok() {
        diagnostics::Outcome::Ok
    } else {
        diagnostics::Outcome::Error
    });
    result?;
    Ok(())
}

#[cfg(target_os = "android")]
#[no_mangle]
pub fn android_main(app: slint::android::AndroidApp) {
    android::install(&app);
    if let Err(error) = slint::android::init(app) {
        eprintln!("Не удалось инициализировать Slint Android: {error}");
        android::uninstall();
        return;
    }
    let result = run();
    android::uninstall();
    if let Err(error) = result {
        eprintln!("Writer's Workshop завершился с ошибкой: {error}");
    }
}
