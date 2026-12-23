use crate::{
    interface_design::{InterfaceColorMode, InterfaceDesign},
    local_model::LocalProfile,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    num::NonZeroU32,
    path::{Path, PathBuf},
    time::Duration,
};
use writer_archive_core::analysis::{
    maintenance::MaintenanceOptions,
    pipeline::{AnalysisOptions, AnalysisPreset, FragmentationMode},
    PromptOverrides,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[cfg(windows)]
pub const INSTALL_LANGUAGE_FILE: &str = "workshop-setup.ini";
pub const PALETTE_NAMES: [&str; 28] = [
    "Рабочий фон",
    "Карточки и кнопки",
    "Боковое меню",
    "Основной текст",
    "Вторичный текст",
    "Акцент",
    "Границы",
    "Персонажи",
    "Организации",
    "Страны",
    "Места",
    "События",
    "Лор",
    "Фон выпадающих списков",
    "Текст выпадающих списков",
    "Выбранный пункт списка",
    "Цвет тегов",
    "Фон полей ввода",
    "Текст полей ввода",
    "Границы полей и флажков",
    "Обводка фокуса полей и флажков",
    "Выделение текста в полях",
    "Фон пустого флажка",
    "Фон отмеченного флажка",
    "Цвет галочки",
    "Дорожка полосы прокрутки",
    "Ползунок полосы прокрутки",
    "Активный ползунок прокрутки",
];
const LIGHT: [&str; 13] = [
    "#F7F5FA", "#FFFFFF", "#EFE9F8", "#28223A", "#685E7A", "#6645CA", "#DED6EB", "#7955D5",
    "#A74972", "#A45530", "#277D6B", "#9C641F", "#466DB6",
];
const DARK: [&str; 13] = [
    "#1B1727", "#262037", "#231D34", "#F3ECFA", "#C7B9D9", "#A68AF0", "#463A57", "#AC94F1",
    "#D585A6", "#E69B70", "#68C0A9", "#DFB36A", "#81A3E7",
];
const EXTRA_LIGHT: [&str; 4] = ["#FFFFFF", "#28223A", "#EAE1FA", "#5C3BA7"];
const EXTRA_DARK: [&str; 4] = ["#262037", "#F3ECFA", "#483765", "#C5A9F5"];
const WIDGETS_LIGHT: [&str; 11] = [
    "#FFFFFF", "#28223A", "#C7BBD9", "#6645CA", "#E5D9FA", "#FFFFFF", "#6645CA", "#FFFFFF",
    "#EDE7F4", "#A79AB9", "#6645CA",
];
const WIDGETS_DARK: [&str; 11] = [
    "#2B2439", "#F3ECFA", "#625574", "#B59AF7", "#593D84", "#2B2439", "#AC94F1", "#231935",
    "#30273F", "#7E708F", "#B59AF7",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct DesignPaletteOverrides {
    light: BTreeMap<usize, String>,
    dark: BTreeMap<usize, String>,
}

impl DesignPaletteOverrides {
    fn colours(&self, dark: bool) -> &BTreeMap<usize, String> {
        if dark {
            &self.dark
        } else {
            &self.light
        }
    }

    fn colours_mut(&mut self, dark: bool) -> &mut BTreeMap<usize, String> {
        if dark {
            &mut self.dark
        } else {
            &mut self.light
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub button: i32,
    pub icon: i32,
    pub radius: i32,
    pub dropdown_radius: i32,
    pub scroll_opacity: i32,
    pub card_picture_position: i32,
    pub text_alignment: i32,
    pub spacing: i32,
    pub text: i32,
    pub dark: bool,
    pub design: InterfaceDesign,
    color_modes: BTreeMap<InterfaceDesign, InterfaceColorMode>,
    design_colours: BTreeMap<InterfaceDesign, DesignPaletteOverrides>,
    #[serde(skip)]
    pub system_dark: bool,
    pub light: [String; 13],
    pub night: [String; 13],
    pub extra_light: [String; 4],
    pub extra_night: [String; 4],
    pub widgets_light: [String; 11],
    pub widgets_night: [String; 11],
    pub interface_font: String,
    pub reading_font: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            button: 39,
            icon: 18,
            radius: 10,
            dropdown_radius: 10,
            scroll_opacity: 78,
            card_picture_position: 0,
            text_alignment: 0,
            spacing: 12,
            text: 14,
            dark: false,
            design: InterfaceDesign::default(),
            color_modes: BTreeMap::new(),
            design_colours: BTreeMap::new(),
            system_dark: false,
            light: LIGHT.map(str::to_owned),
            night: DARK.map(str::to_owned),
            extra_light: EXTRA_LIGHT.map(str::to_owned),
            extra_night: EXTRA_DARK.map(str::to_owned),
            widgets_light: WIDGETS_LIGHT.map(str::to_owned),
            widgets_night: WIDGETS_DARK.map(str::to_owned),
            interface_font: String::new(),
            reading_font: String::new(),
        }
    }
}

impl Appearance {
    pub fn active_design(&self) -> InterfaceDesign {
        if cfg!(windows) {
            self.design
        } else {
            InterfaceDesign::Classic
        }
    }

    pub fn color_mode(&self) -> InterfaceColorMode {
        let design = self.active_design();
        self.color_modes
            .get(&design)
            .copied()
            .unwrap_or(match design {
                InterfaceDesign::Classic if self.dark => InterfaceColorMode::Dark,
                InterfaceDesign::Atlas => InterfaceColorMode::Dark,
                _ => InterfaceColorMode::Light,
            })
    }

    pub fn set_color_mode(&mut self, mode: InterfaceColorMode) {
        let design = self.active_design();
        if design == InterfaceDesign::Classic && mode != InterfaceColorMode::System {
            self.dark = mode == InterfaceColorMode::Dark;
            self.color_modes.remove(&design);
        } else {
            self.color_modes.insert(design, mode);
        }
    }

    pub fn is_dark(&self) -> bool {
        match self.color_mode() {
            InterfaceColorMode::System => self.system_dark,
            InterfaceColorMode::Light => false,
            InterfaceColorMode::Dark => true,
        }
    }

    fn colour(&self, index: usize) -> &str {
        let design = self.active_design();
        let dark = self.is_dark();
        if let Some(preset) = design.palette(dark) {
            return self
                .design_colours
                .get(&design)
                .and_then(|overrides| overrides.colours(dark).get(&index))
                .map_or(preset[index], String::as_str);
        }
        let (base, extra, widgets) = if dark {
            (&self.night, &self.extra_night, &self.widgets_night)
        } else {
            (&self.light, &self.extra_light, &self.widgets_light)
        };
        match index {
            0..=12 => &base[index],
            13..=16 => &extra[index - 13],
            _ => &widgets[index - 17],
        }
    }

    pub fn palette(&self) -> [&str; 13] {
        std::array::from_fn(|index| self.colour(index))
    }

    pub fn extra_palette(&self) -> [&str; 4] {
        std::array::from_fn(|index| self.colour(index + 13))
    }

    pub fn set_colour(&mut self, index: usize, value: &str) -> Result<()> {
        if !valid_colour(value) || index >= PALETTE_NAMES.len() {
            return Err("Введите цвет в формате #RRGGBB.".into());
        }
        let design = self.active_design();
        let dark = self.is_dark();
        if design != InterfaceDesign::Classic {
            self.design_colours
                .entry(design)
                .or_default()
                .colours_mut(dark)
                .insert(index, value.to_ascii_uppercase());
            return Ok(());
        }
        let (palette, extra, widgets) = if dark {
            (
                &mut self.night,
                &mut self.extra_night,
                &mut self.widgets_night,
            )
        } else {
            (
                &mut self.light,
                &mut self.extra_light,
                &mut self.widgets_light,
            )
        };
        let slot = palette
            .iter_mut()
            .chain(extra)
            .chain(widgets)
            .nth(index)
            .unwrap();
        *slot = value.to_ascii_uppercase();
        Ok(())
    }

    pub fn all_colours(&self) -> impl Iterator<Item = &str> {
        (0..PALETTE_NAMES.len()).map(|index| self.colour(index))
    }

    pub fn widget_palette(&self) -> [&str; 11] {
        std::array::from_fn(|index| self.colour(index + 17))
    }

    pub fn reset_palette(&mut self) {
        let design = self.active_design();
        let dark = self.is_dark();
        if design != InterfaceDesign::Classic {
            if let Some(overrides) = self.design_colours.get_mut(&design) {
                overrides.colours_mut(dark).clear();
            }
        } else if dark {
            self.night = DARK.map(str::to_owned);
            self.extra_night = EXTRA_DARK.map(str::to_owned);
            self.widgets_night = WIDGETS_DARK.map(str::to_owned);
        } else {
            self.light = LIGHT.map(str::to_owned);
            self.extra_light = EXTRA_LIGHT.map(str::to_owned);
            self.widgets_light = WIDGETS_LIGHT.map(str::to_owned);
        }
    }

    pub fn normalize(&mut self) {
        self.button = self.button.clamp(30, 60);
        self.icon = self.icon.clamp(12, 28);
        self.radius = self.radius.clamp(0, 24);
        self.dropdown_radius = self.dropdown_radius.clamp(0, 24);
        self.scroll_opacity = self.scroll_opacity.clamp(0, 100);
        self.card_picture_position = self.card_picture_position.clamp(0, 2);
        self.text_alignment = self.text_alignment.clamp(0, 2);
        self.spacing = self.spacing.clamp(6, 24);
        self.text = self.text.clamp(12, 20);
        for overrides in self.design_colours.values_mut() {
            for colours in [&mut overrides.light, &mut overrides.dark] {
                colours.retain(|index, value| *index < PALETTE_NAMES.len() && valid_colour(value));
            }
        }
        for (values, defaults) in [
            (self.light.as_mut_slice(), LIGHT.as_slice()),
            (self.night.as_mut_slice(), DARK.as_slice()),
            (self.extra_light.as_mut_slice(), EXTRA_LIGHT.as_slice()),
            (self.extra_night.as_mut_slice(), EXTRA_DARK.as_slice()),
            (self.widgets_light.as_mut_slice(), WIDGETS_LIGHT.as_slice()),
            (self.widgets_night.as_mut_slice(), WIDGETS_DARK.as_slice()),
        ] {
            for (value, default) in values.iter_mut().zip(defaults) {
                if !valid_colour(value) {
                    *value = (*default).into();
                }
            }
        }
    }
}

pub fn valid_colour(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportOptions {
    pub folder: Option<PathBuf>,
    pub report: bool,
    pub markdown: bool,
    pub archived: bool,
    pub source_text: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Connections {
    pub webdav_url: String,
    pub webdav_user: String,
    pub api_url: String,
    pub api_model: String,
    pub api_max_tokens: Option<NonZeroU32>,
}

pub const GRAPH_PALETTE_NAMES: [&str; 6] = [
    "Фон",
    "Сетка",
    "Карточки",
    "Связи",
    "Неясный период",
    "Связь в фокусе",
];
const GRAPH_LIGHT: [&str; 5] = ["#EEF2F4", "#D3DDE3", "#FFFFFF", "#476578", "#925923"];
const GRAPH_DARK: [&str; 5] = ["#111D22", "#24353E", "#1B2A31", "#84B4C0", "#E4AF6E"];
const GRAPH_FOCUSED_LIGHT: &str = "#A32800";
const GRAPH_FOCUSED_DARK: &str = "#FFE25D";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GraphPreferences {
    pub cards: bool,
    pub directional: bool,
    pub incoming_on_right: bool,
    pub depth: i32,
    pub zoom: i32,
    pub wheel_zoom: bool,
    pub grid: bool,
    pub labels: bool,
    pub adaptive_spacing: bool,
    pub layer_layout: i32,
    pub horizontal_gap: i32,
    pub vertical_gap: i32,
    pub card_width: i32,
    pub card_height: i32,
    pub light: [String; 5],
    pub night: [String; 5],
    focused_link_light: String,
    focused_link_dark: String,
    card_colours: BTreeMap<String, BTreeMap<String, String>>,
    placements: BTreeMap<String, BTreeMap<String, Option<GraphPosition>>>,
    directional_positions: BTreeMap<String, BTreeMap<String, BTreeMap<String, GraphPosition>>>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct GraphPosition {
    pub x: f32,
    pub y: f32,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ProjectGraphView {
    card_colours: BTreeMap<String, String>,
    placements: BTreeMap<String, Option<GraphPosition>>,
    directional_positions: BTreeMap<String, BTreeMap<String, GraphPosition>>,
}

impl Default for GraphPreferences {
    fn default() -> Self {
        Self {
            cards: false,
            directional: true,
            incoming_on_right: false,
            depth: 1,
            zoom: 100,
            wheel_zoom: true,
            grid: true,
            labels: true,
            adaptive_spacing: true,
            layer_layout: 1,
            horizontal_gap: 124,
            vertical_gap: 30,
            card_width: 220,
            card_height: 106,
            light: GRAPH_LIGHT.map(str::to_owned),
            night: GRAPH_DARK.map(str::to_owned),
            focused_link_light: GRAPH_FOCUSED_LIGHT.into(),
            focused_link_dark: GRAPH_FOCUSED_DARK.into(),
            card_colours: BTreeMap::new(),
            placements: BTreeMap::new(),
            directional_positions: BTreeMap::new(),
        }
    }
}

impl GraphPreferences {
    pub const MAX_DEPTH: i32 = 8;
    pub const MIN_ZOOM: i32 = 10;
    pub const MAX_ZOOM: i32 = 150;

    pub(crate) fn project_view(&self, id: &str) -> ProjectGraphView {
        ProjectGraphView {
            card_colours: self.card_colours.get(id).cloned().unwrap_or_default(),
            placements: self.placements.get(id).cloned().unwrap_or_default(),
            directional_positions: self
                .directional_positions
                .get(id)
                .cloned()
                .unwrap_or_default(),
        }
    }

    pub(crate) fn restore_project_view(
        &mut self,
        id: &str,
        mut view: ProjectGraphView,
        records: &std::collections::HashSet<&str>,
    ) {
        let valid_position =
            |point: &GraphPosition| point.x.abs() <= 1_000_000.0 && point.y.abs() <= 1_000_000.0;
        view.card_colours
            .retain(|record, colour| records.contains(record.as_str()) && valid_colour(colour));
        view.placements.retain(|record, point| {
            records.contains(record.as_str()) && point.as_ref().is_none_or(valid_position)
        });
        view.directional_positions.retain(|focus, positions| {
            positions
                .retain(|record, point| records.contains(record.as_str()) && valid_position(point));
            records.contains(focus.as_str()) && !positions.is_empty()
        });
        self.card_colours.insert(id.into(), view.card_colours);
        self.placements.insert(id.into(), view.placements);
        self.directional_positions
            .insert(id.into(), view.directional_positions);
    }

    pub fn orient_position(&self, mut position: GraphPosition, width: f32) -> GraphPosition {
        // Keep saved coordinates in the original orientation with incoming links on the right.
        if self.directional && !self.incoming_on_right {
            position.x = -position.x - width;
        }
        position
    }

    pub fn normalize(&mut self) {
        self.depth = self.depth.clamp(0, Self::MAX_DEPTH);
        self.zoom = self.zoom.clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        self.layer_layout = self.layer_layout.clamp(0, 3);
        self.horizontal_gap = self.horizontal_gap.clamp(40, 540);
        self.vertical_gap = self.vertical_gap.clamp(12, 340);
        self.card_width = self.card_width.clamp(160, 460);
        self.card_height = self.card_height.clamp(90, 280);
        for (values, defaults) in [
            (&mut self.light, GRAPH_LIGHT),
            (&mut self.night, GRAPH_DARK),
        ] {
            for (colour, default) in values.iter_mut().zip(defaults) {
                if !valid_colour(colour) {
                    *colour = default.into();
                }
            }
        }
        for (colour, default) in [
            (&mut self.focused_link_light, GRAPH_FOCUSED_LIGHT),
            (&mut self.focused_link_dark, GRAPH_FOCUSED_DARK),
        ] {
            if !valid_colour(colour) {
                *colour = default.into();
            }
        }
    }

    pub fn placements(&self, project: &str) -> Option<&BTreeMap<String, Option<GraphPosition>>> {
        self.placements.get(project)
    }

    pub fn pin(&mut self, project: &str, record: &str) {
        self.placements
            .entry(project.into())
            .or_default()
            .entry(record.into())
            .or_insert(None);
    }

    pub fn position(&self, project: &str, focus: &str, record: &str) -> Option<GraphPosition> {
        if self.directional {
            self.directional_positions
                .get(project)?
                .get(focus)?
                .get(record)
                .copied()
        } else {
            self.placements(project)?.get(record).copied().flatten()
        }
    }

    pub fn move_card(&mut self, project: &str, focus: &str, record: &str, position: GraphPosition) {
        if self.directional {
            self.pin(project, record);
            self.directional_positions
                .entry(project.into())
                .or_default()
                .entry(focus.into())
                .or_default()
                .insert(record.into(), position);
        } else {
            self.placements
                .entry(project.into())
                .or_default()
                .insert(record.into(), Some(position));
        }
    }

    pub fn clear_placements(&mut self, project: &str) {
        self.placements.remove(project);
        self.directional_positions.remove(project);
    }

    pub fn palette(&self, dark: bool) -> [&str; 6] {
        let (base, focused) = if dark {
            (&self.night, &self.focused_link_dark)
        } else {
            (&self.light, &self.focused_link_light)
        };
        let [background, grid, cards, links, uncertain] = base.each_ref().map(String::as_str);
        [background, grid, cards, links, uncertain, focused]
    }

    pub fn set_colour(&mut self, dark: bool, slot: usize, colour: &str) -> Result<()> {
        if !valid_colour(colour) || slot >= GRAPH_PALETTE_NAMES.len() {
            return Err("Укажите цвет графа в формате #RRGGBB.".into());
        }
        let colour_slot = match (dark, slot) {
            (true, 5) => &mut self.focused_link_dark,
            (false, 5) => &mut self.focused_link_light,
            (true, index) => &mut self.night[index],
            (false, index) => &mut self.light[index],
        };
        *colour_slot = colour.to_ascii_uppercase();
        Ok(())
    }

    pub fn reset_palette(&mut self, dark: bool) {
        if dark {
            self.night = GRAPH_DARK.map(str::to_owned);
            self.focused_link_dark = GRAPH_FOCUSED_DARK.into();
        } else {
            self.light = GRAPH_LIGHT.map(str::to_owned);
            self.focused_link_light = GRAPH_FOCUSED_LIGHT.into();
        }
    }

    pub fn card_colour(&self, project: &str, record: &str) -> Option<&str> {
        self.card_colours
            .get(project)?
            .get(record)
            .map(String::as_str)
            .filter(|colour| valid_colour(colour))
    }

    pub fn set_card_colour(
        &mut self,
        project: &str,
        record: &str,
        colour: Option<&str>,
    ) -> Result<()> {
        if let Some(colour) = colour {
            if !valid_colour(colour) {
                return Err("Укажите цвет карточки в формате #RRGGBB.".into());
            }
            self.card_colours
                .entry(project.to_owned())
                .or_default()
                .insert(record.to_owned(), colour.to_ascii_uppercase());
        } else if let Some(colours) = self.card_colours.get_mut(project) {
            colours.remove(record);
            if colours.is_empty() {
                self.card_colours.remove(project);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AndroidPreferences {
    pub layout_mode: i32,
    pub large_touch: bool,
    pub keep_screen_on: bool,
}

impl AndroidPreferences {
    fn normalize(&mut self) {
        self.layout_mode = self.layout_mode.clamp(0, 2);
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub appearance: Appearance,
    pub android: AndroidPreferences,
    pub interface_language: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    applied_language_choice: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub demo_language: Option<String>,
    pub onboarding_seen: bool,
    pub panel_widths: PanelWidths,
    pub sidebar_collapsed: bool,
    pub analysis_panel_split: Option<(i32, i32)>,
    pub shortcuts: BTreeMap<String, String>,
    pub data_folder: Option<PathBuf>,
    pub export: ExportOptions,
    pub connections: Connections,
    pub prompts: PromptOverrides,
    pub analysis: AnalysisPreferences,
    pub local_model: LocalProfile,
    pub map_renderer: crate::map_renderer::Profile,
    pub map_zoom: MapZoom,
    pub graph: GraphPreferences,
    pub timeline_list: bool,
    pub timeline_horizontal: bool,
    pub timeline_periods: BTreeMap<String, crate::timeline::Period>,
    pub writing: WritingPreferences,
    pub last_project: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MapZoom {
    pub minimum: i32,
    pub maximum: i32,
}

impl Default for MapZoom {
    fn default() -> Self {
        Self { minimum: 5, maximum: 3200 }
    }
}

impl MapZoom {
    pub fn new(minimum: i32, maximum: i32) -> Self {
        Self { minimum: minimum.clamp(1, 100), maximum: maximum.clamp(100, 20_000) }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnalysisPreferences {
    pub preset: AnalysisPreset,
    pub via_api: bool,
    pub language: i32,
    #[serde(skip_serializing)]
    fragment_kib: Option<u16>,
    pub local_fragments: [Option<u16>; 3],
    pub api_fragments: [Option<u16>; 3],
    pub local_parallel: [u8; 3],
    pub maintenance: MaintenanceOptions,
}

impl AnalysisPreferences {
    pub fn preset_at(index: i32) -> AnalysisPreset {
        AnalysisPreset::ALL.get(index as usize).copied().unwrap_or_default()
    }

    pub fn preset_index(preset: AnalysisPreset) -> usize {
        match preset {
            AnalysisPreset::Quick => 0,
            AnalysisPreset::Balanced => 1,
            AnalysisPreset::Detailed => 2,
        }
    }

    pub fn recommended_parallel(preset: AnalysisPreset) -> u8 {
        if preset == AnalysisPreset::Quick { 2 } else { 4 }
    }

    pub fn parallel_at(&self, index: usize) -> u8 {
        self.local_parallel.get(index).copied()
            .filter(|slots| matches!(slots, 1 | 2 | 4))
            .unwrap_or_else(|| Self::recommended_parallel(AnalysisPreset::ALL[index]))
    }

    pub fn options(&self, index: i32, via_api: bool) -> AnalysisOptions {
        let preset = Self::preset_at(index);
        let index = Self::preset_index(preset);
        let (fragmentation, local_size) = match preset {
            AnalysisPreset::Quick => (FragmentationMode::SemanticBalanced, 16),
            AnalysisPreset::Balanced => (FragmentationMode::SemanticBalanced, 12),
            AnalysisPreset::Detailed => (FragmentationMode::SemanticDynamicProgramming, 16),
        };
        AnalysisOptions {
            preset,
            fragment_kib: if via_api {
                self.api_fragments[index]
            } else {
                self.local_fragments[index].or(Some(local_size))
            },
            fragment_limit_kib: None,
            fragmentation,
            review_batch: (preset == AnalysisPreset::Detailed).then_some(2),
            review_mixed: preset != AnalysisPreset::Quick,
            relation_pass: preset == AnalysisPreset::Detailed,
            relation_global: false,
            parallel_slots: (!via_api).then(|| self.parallel_at(index)),
        }
    }

    fn normalize(&mut self) {
        self.language = self.language.clamp(0, 2);
        if let Some(size) = self.fragment_kib.take() {
            let index = Self::preset_index(self.preset);
            self.local_fragments[index].get_or_insert(size);
            self.api_fragments[index].get_or_insert(size);
        }
        for (index, preset) in AnalysisPreset::ALL.into_iter().enumerate() {
            self.local_fragments[index] = self.local_fragments[index]
                .filter(|value| (1..=preset.max_fragment_kib(false)).contains(value));
            self.api_fragments[index] = self.api_fragments[index]
                .filter(|value| (1..=preset.max_fragment_kib(true)).contains(value));
            self.local_parallel[index] = match self.local_parallel[index] {
                1 | 2 | 4 => self.local_parallel[index],
                _ => 0,
            };
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelWidths {
    pub sidebar: i32,
    pub catalog: i32,
    pub writing: i32,
    pub writing_collapsed: bool,
}

impl Default for PanelWidths {
    fn default() -> Self {
        Self {
            sidebar: 220,
            catalog: 210,
            writing: 228,
            writing_collapsed: false,
        }
    }
}

impl PanelWidths {
    pub fn new(sidebar: i32, catalog: i32, writing: i32, writing_collapsed: bool) -> Self {
        Self {
            sidebar: sidebar.clamp(220, 440),
            catalog: catalog.clamp(210, 840),
            writing: writing.clamp(160, 420),
            writing_collapsed,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct WritingPreferences {
    pub font: String,
    pub size: i32,
    pub spacing: i32,
    pub page_width: i32,
    pub page_margin: i32,
    pub fit_page: bool,
    pub show_markup: bool,
    #[serde(rename = "width", skip_serializing)]
    legacy_width: Option<i32>,
    pub paper: String,
    pub ink: String,
    pub wrap: bool,
    pub allow_revise: bool,
    pub allow_analyze: bool,
    pub prompts: Vec<RevisionPrompt>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionPrompt {
    pub name: String,
    pub system: String,
}

impl Default for WritingPreferences {
    fn default() -> Self {
        Self {
            font: String::new(), size: 18, spacing: 145,
            page_width: 1180, page_margin: 32, fit_page: false, show_markup: false, legacy_width: None,
            paper: String::new(), ink: String::new(), wrap: true, allow_revise: false, allow_analyze: false,
            prompts: [
                ("Коррекция текста", "Исправь орфографию, пунктуацию и грамматику. Сохрани голос автора, имена, содержание, реплики и деление на абзацы."),
                ("Изменение стиля речи", "Сделай изложение более ясным и естественным. Сохрани индивидуальные голоса персонажей, события, факты мира и перспективу рассказчика."),
                ("Добавление описаний", "Добавь уместные чувственные детали и действия, поддерживающие атмосферу сцены. Опирайся на выделение, сохрани события и особенности персонажей."),
            ].map(|(name, system)| RevisionPrompt { name: name.into(), system: system.into() }).into(),
        }
    }
}

impl WritingPreferences {
    pub fn normalize(&mut self) {
        self.size = self.size.clamp(12, 72);
        self.spacing = self.spacing.clamp(100, 220);
        self.page_margin = self.page_margin.clamp(12, 100);
        if let Some(width) = self.legacy_width.take().filter(|width| *width != 760) {
            self.page_width = width.saturating_add(2 * self.page_margin);
        }
        self.page_width = self.page_width.clamp(420, 2800);
        for colour in [&mut self.paper, &mut self.ink] {
            if !valid_colour(colour) {
                colour.clear();
            }
        }
    }
}

#[cfg(test)]
mod interface_design_tests {
    use super::*;

    #[test]
    fn legacy_appearance_keeps_the_classic_layout_and_palette() -> Result<()> {
        let appearance: Appearance = serde_json::from_str(r#"{"dark":true,"text":17}"#)?;
        assert_eq!(appearance.active_design(), InterfaceDesign::Classic);
        assert_eq!(appearance.color_mode(), InterfaceColorMode::Dark);
        assert_eq!(appearance.palette(), DARK);
        assert_eq!(appearance.text, 17);
        let unknown: Appearance = serde_json::from_str(r#"{"design":"future"}"#)?;
        assert_eq!(unknown.design, InterfaceDesign::Classic);
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    fn design_and_color_mode_roundtrip_with_independent_palette_overrides() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = SettingsStore::open(dir.path())?;
        let mut prefs = store.load()?;
        prefs.appearance.set_colour(5, "#4B2072")?;
        prefs.appearance.design = InterfaceDesign::Cabinet;
        prefs.appearance.set_colour(5, "#004D34")?;
        prefs.appearance.design = InterfaceDesign::Editorial;
        assert_eq!(prefs.appearance.palette()[5], "#5844AE");
        prefs.appearance.design = InterfaceDesign::Atlas;
        assert!(prefs.appearance.is_dark());
        prefs.appearance.set_color_mode(InterfaceColorMode::System);
        store.save(&prefs)?;

        let mut appearance = store.load()?.appearance;
        assert_eq!(appearance.design, InterfaceDesign::Atlas);
        assert_eq!(appearance.color_mode(), InterfaceColorMode::System);
        appearance.system_dark = true;
        assert_eq!(appearance.palette()[0], "#142626");
        appearance.system_dark = false;
        assert_eq!(appearance.palette()[0], "#DCEBE8");
        appearance.design = InterfaceDesign::Cabinet;
        assert_eq!(appearance.palette()[5], "#004D34");
        appearance.reset_palette();
        assert_eq!(appearance.palette()[5], "#42624E");
        appearance.design = InterfaceDesign::Classic;
        assert_eq!(appearance.palette()[5], "#4B2072");
        Ok(())
    }
}

#[cfg(test)]
mod analysis_preferences_tests {
    use super::*;

    #[test]
    fn migrates_the_old_fragment_size_to_the_saved_preset() {
        let mut settings: AnalysisPreferences =
            serde_json::from_str(r#"{"preset":"detailed","fragment_kib":7}"#).unwrap();
        settings.normalize();
        assert_eq!(settings.preset, AnalysisPreset::Detailed);
        assert_eq!(settings.local_fragments, [None, None, Some(7)]);
        assert_eq!(settings.api_fragments, [None, None, Some(7)]);
        assert!(serde_json::to_value(settings).unwrap().get("fragment_kib").is_none());
    }

    #[test]
    fn sets_fragmentation_and_review_for_each_analysis_preset() {
        let mut settings = AnalysisPreferences::default();
        settings.local_parallel[0] = 3;
        settings.normalize();
        assert_eq!(settings.local_parallel[0], 0);
        for (index, (mode, size, slots)) in [
            (FragmentationMode::SemanticBalanced, 16, 2),
            (FragmentationMode::SemanticBalanced, 12, 4),
            (FragmentationMode::SemanticDynamicProgramming, 16, 4),
        ].into_iter().enumerate() {
            let options = settings.options(index as i32, false);
            assert_eq!(options.fragmentation, mode);
            assert_eq!(options.fragment_kib, Some(size));
            assert_eq!(options.parallel_slots, Some(slots));
            assert_eq!(options.review_mixed, index != 0);
            assert_eq!(options.relation_pass, index == 2);
            assert_eq!(options.review_batch, (index == 2).then_some(2));
            let api_options = settings.options(index as i32, true);
            assert_eq!(api_options.fragmentation, mode);
            assert_eq!(api_options.fragment_kib, None);
            assert_eq!(api_options.parallel_slots, None);
        }
        settings.local_fragments[1] = Some(8);
        settings.api_fragments[1] = Some(10);
        assert_eq!(settings.options(1, false).fragment_kib, Some(8));
        assert_eq!(settings.options(1, true).fragment_kib, Some(10));
    }

    #[test]
    fn enables_balanced_maintenance_for_existing_settings() {
        let settings: AnalysisPreferences = serde_json::from_str("{}").unwrap();
        assert!(settings.maintenance.enabled());
        assert_eq!(settings.maintenance.preset, AnalysisPreset::Balanced);
        assert_eq!(serde_json::from_str::<AnalysisPreferences>(r#"{"maintenance":{"duplicates":false}}"#)
            .unwrap().maintenance.duplicates, false);
    }
}

#[cfg(test)]
mod writing_preferences_tests {
    use super::*;

    #[test]
    fn widens_the_legacy_default_and_preserves_a_custom_text_width() {
        let mut defaults: WritingPreferences = serde_json::from_str(r#"{"width":760}"#).unwrap();
        defaults.normalize();
        assert_eq!(
            defaults.page_width,
            WritingPreferences::default().page_width
        );

        let mut custom: WritingPreferences = serde_json::from_str(r#"{"width":900}"#).unwrap();
        custom.normalize();
        assert_eq!(custom.page_width - 2 * custom.page_margin, 900);
        assert!(serde_json::to_value(custom).unwrap().get("width").is_none());
    }
}

pub struct SettingsStore {
    database: PathBuf,
}

impl SettingsStore {
    pub fn open(folder: &Path) -> Result<Self> {
        fs::create_dir_all(folder)?;
        Ok(Self {
            database: folder.join("slint-settings.sqlite3"),
        })
    }

    fn connect(&self) -> Result<Connection> {
        let db = Connection::open(&self.database)?;
        db.busy_timeout(Duration::from_secs(3))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS settings (id INTEGER PRIMARY KEY CHECK (id=1), payload TEXT NOT NULL)")?;
        Ok(db)
    }

    pub fn load(&self) -> Result<Preferences> {
        let db = self.connect()?;
        let value: Option<String> = db
            .query_row("SELECT payload FROM settings WHERE id=1", [], |row| {
                row.get(0)
            })
            .optional()?;
        let mut settings: Preferences = match value {
            Some(value) => serde_json::from_str(&value)?,
            None => Preferences::default(),
        };
        settings.appearance.normalize();
        settings.android.normalize();
        settings.graph.normalize();
        settings.writing.normalize();
        settings.analysis.normalize();
        settings.map_zoom = MapZoom::new(settings.map_zoom.minimum, settings.map_zoom.maximum);
        Ok(settings)
    }

    pub fn save(&self, preferences: &Preferences) -> Result<()> {
        let db = self.connect()?;
        db.execute(
            "INSERT INTO settings VALUES (1,?1) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload",
            params![serde_json::to_string(preferences)?],
        )?;
        Ok(())
    }

    #[cfg(windows)]
    pub fn apply_install_language(&self, marker: &Path) -> Result<()> {
        let contents = match fs::read_to_string(marker) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let value = |key| contents.lines().find_map(|line| line.strip_prefix(key));
        let (Some(language @ ("en" | "ru")), Some(choice)) =
            (value("Language="), value("ChoiceId="))
        else {
            return Ok(());
        };
        if choice.len() != 14 || !choice.bytes().all(|byte| byte.is_ascii_digit()) {
            return Ok(());
        }
        let mut settings = self.load()?;
        if settings.applied_language_choice != choice {
            settings.interface_language = language.into();
            settings.applied_language_choice = choice.into();
            settings.demo_language = Some(language.into());
            self.save(&settings)?;
        } else if settings.demo_language.is_none() {
            settings.demo_language = Some(language.into());
            self.save(&settings)?;
        }
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod install_language_tests {
    use super::*;

    #[test]
    fn applies_each_install_language_choice_once() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = SettingsStore::open(directory.path())?;
        let marker = directory.path().join(INSTALL_LANGUAGE_FILE);
        fs::write(
            &marker,
            "[Setup]\r\nLanguage=en\r\nChoiceId=20261202152030\r\n",
        )?;
        store.apply_install_language(&marker)?;
        let mut preferences = store.load()?;
        assert_eq!(preferences.interface_language, "en");
        assert_eq!(preferences.demo_language.as_deref(), Some("en"));
        preferences.interface_language = "ru".into();
        store.save(&preferences)?;
        store.apply_install_language(&marker)?;
        assert_eq!(store.load()?.interface_language, "ru");
        assert_eq!(store.load()?.demo_language.as_deref(), Some("en"));
        fs::write(
            &marker,
            "[Setup]\r\nLanguage=en\r\nChoiceId=20261202152031\r\n",
        )?;
        store.apply_install_language(&marker)?;
        assert_eq!(store.load()?.interface_language, "en");
        Ok(())
    }
}
