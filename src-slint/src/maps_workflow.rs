use crate::{
    map_prompt::{self, MapContext, MapPrompt},
    map_renderer::{self, RenderInput, Rendered},
    settings::Result,
    view, App, ArchiveWindow, MapContextRow, MapPicture, MapPin, MapPinDraft, MapPromptFields,
};
use image::{ImageFormat, ImageReader, Limits};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{Cursor, Read},
    path::Path,
};
use writer_archive_core::{
    maps::{self, MapInfo, MapMarker, MAX_MAP_BYTES},
    model::World,
    storage::catalog_key,
};

#[derive(Default)]
pub struct MapsState {
    selected: Option<MapInfo>,
    list: Vec<MapInfo>,
    markers: Vec<MapMarker>,
    cards: Vec<String>,
    context: BTreeSet<String>,
    outline: Option<Vec<u8>>,
    generated: Option<Rendered>,
}

struct Raster {
    format: &'static str,
    width: u32,
    height: u32,
    image: Image,
}

fn decode(bytes: &[u8]) -> Result<Raster> {
    if bytes.is_empty() || bytes.len() > MAX_MAP_BYTES {
        return Err("Выберите изображение объёмом до 48 МиБ.".into());
    }
    let format = image::guess_format(bytes).map_err(|_| "Не удалось определить формат карты.")?;
    let name = match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpeg",
        ImageFormat::WebP => "webp",
        _ => return Err("Для карт доступны PNG, JPEG и WebP.".into()),
    };
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| "Не удалось прочитать размеры изображения карты.")?;
    maps::check_image_size(width, height)?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(maps::MAX_MAP_SIDE);
    limits.max_image_height = Some(maps::MAX_MAP_SIDE);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    let pixels = reader
        .decode()
        .map_err(|_| "Не удалось прочитать изображение карты.")?
        .into_rgba8();
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(pixels.as_raw(), width, height);
    Ok(Raster {
        format: name,
        width,
        height,
        image: Image::from_rgba8(buffer),
    })
}

fn project(world: Option<&World>) -> Result<&str> {
    world
        .map(|world| world.project.id.as_str())
        .ok_or_else(|| "Откройте проект.".into())
}

fn read_image_file(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_MAP_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

impl App {
    pub fn reset_maps(&mut self, window: &ArchiveWindow) {
        self.maps = MapsState::default();
        window.set_map_mode(0);
        window.set_map_style_index(0);
        window.set_map_brief("".into());
        window.set_map_status("".into());
        window.set_map_busy(false);
        window.set_map_search("".into());
        window.set_map_include_archive(false);
        window.set_map_picture(MapPicture::default());
        window.set_map_names(view::strings([]));
        window.set_map_records(view::strings([]));
        window.set_map_context_cards(view::rows(Vec::new()));
        window.set_map_pins(view::rows(Vec::new()));
        window.set_map_pin_names(view::strings([]));
        window.set_map_pin_edit(MapPinDraft::default());
        window.set_map_index(-1);
        window.set_map_marker_index(-1);
        window.set_map_card_index(-1);
        window.set_map_context_card_index(-1);
        window.set_map_payload("".into());
        window.set_map_prompt(MapPromptFields::default());
        window.set_map_generated(MapPicture::default());
        window.set_map_outline("".into());
        window.set_map_render_size(0);
        window.set_map_render_steps(24);
        self.show_map_styles(window);
    }

    pub fn show_map_styles(&self, window: &ArchiveWindow) {
        window.set_map_styles(view::strings(map_prompt::STYLES.map(crate::i18n::text)));
    }

    pub fn open_maps(&mut self, window: &ArchiveWindow) -> Result<()> {
        self.flush_writing(window)?;
        self.list_maps(window)?;
        self.list_map_cards(window)?;
        self.show_map_context(window);
        window.set_form(0);
        window.set_page(7);
        Ok(())
    }

    pub fn list_maps(&mut self, window: &ArchiveWindow) -> Result<()> {
        let project_id = project(self.world.as_ref())?;
        let archived = window.get_map_include_archive();
        self.maps.list = self
            .archive
            .maps(project_id)?
            .into_iter()
            .filter(|map| archived || !map.archived)
            .collect();
        window.set_map_names(view::strings(self.maps.list.iter().map(|map| {
            if map.archived {
                crate::i18n::text(&format!("{} · архив", map.title))
            } else {
                map.title.clone()
            }
        })));
        let index = self
            .maps
            .selected
            .as_ref()
            .and_then(|current| self.maps.list.iter().position(|map| map.id == current.id));
        if let Some(index) = index {
            window.set_map_index(index as i32);
            let current = &self.maps.list[index];
            let mut picture = window.get_map_picture();
            picture.archived = current.archived;
            picture.title = current.title.as_str().into();
            window.set_map_title_edit(current.title.as_str().into());
            window.set_map_picture(picture);
            self.maps.selected = Some(current.clone());
            return self.reload_map_pins(window, None);
        }
        if self.maps.list.is_empty() {
            self.maps.selected = None;
            self.maps.markers.clear();
            window.set_map_payload("".into());
            window.set_map_index(-1);
            window.set_map_picture(MapPicture::default());
            window.set_map_pins(view::rows(Vec::new()));
            window.set_map_pin_names(view::strings([]));
            window.set_map_pin_edit(MapPinDraft::default());
            window.set_map_marker_index(-1);
            return Ok(());
        }
        self.select_map(window, 0)
    }

    pub fn select_map(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        let info = self
            .maps
            .list
            .get(index as usize)
            .ok_or("Карта не найдена.")?;
        let map = self.archive.map(project(self.world.as_ref())?, &info.id)?;
        let raster = decode(&map.image)?;
        if raster.width != map.info.width
            || raster.height != map.info.height
            || raster.format != map.info.format
        {
            return Err("Изображение не соответствует параметрам сохранённой карты.".into());
        }
        self.show_map(window, map.info, raster.image, index)
    }

    fn show_map(
        &mut self,
        window: &ArchiveWindow,
        info: MapInfo,
        image: Image,
        index: i32,
    ) -> Result<()> {
        window.set_map_picture(MapPicture {
            key: info.id.as_str().into(),
            title: info.title.as_str().into(),
            archived: info.archived,
            width: info.width as i32,
            height: info.height as i32,
            raster: image,
        });
        window.set_map_title_edit(info.title.as_str().into());
        window.set_map_index(index);
        window.set_map_pin_edit(MapPinDraft::default());
        window.set_map_marker_index(-1);
        self.maps.selected = Some(info);
        self.reload_map_pins(window, None)
    }

    pub fn import_map(&mut self, window: &ArchiveWindow) -> Result<()> {
        let path = rfd::FileDialog::new()
            .add_filter(crate::i18n::text("Карты"), &["png", "jpg", "jpeg", "webp"])
            .pick_file();
        if let Some(path) = path {
            self.import_map_file(window, &path)?;
        }
        Ok(())
    }

    pub(super) fn import_map_file(&mut self, window: &ArchiveWindow, path: &Path) -> Result<()> {
        self.add_map_image(window, path, None)
    }

    fn add_map_image(
        &mut self,
        window: &ArchiveWindow,
        path: &Path,
        title: Option<&str>,
    ) -> Result<()> {
        let bytes = read_image_file(path)?;
        let raster = decode(&bytes)?;
        let fallback = crate::i18n::text("Карта");
        let stem = title
            .or_else(|| path.file_stem().and_then(|value| value.to_str()))
            .unwrap_or(&fallback);
        let title: String = stem.trim().chars().take(150).collect();
        let title = if title.is_empty() {
            fallback.as_str()
        } else {
            &title
        };
        let project = project(self.world.as_ref())?;
        let id = self.archive.add_map(
            project,
            title,
            raster.format,
            raster.width,
            raster.height,
            &bytes,
        )?;
        let archived = window.get_map_include_archive();
        self.maps.list = self
            .archive
            .maps(project)?
            .into_iter()
            .filter(|map| archived || !map.archived)
            .collect();
        window.set_map_names(view::strings(self.maps.list.iter().map(|map| {
            if map.archived {
                crate::i18n::text(&format!("{} · архив", map.title))
            } else {
                map.title.clone()
            }
        })));
        let index = self
            .maps
            .list
            .iter()
            .position(|map| map.id == id)
            .ok_or("Карта не найдена после импорта.")?;
        self.show_map(
            window,
            self.maps.list[index].clone(),
            raster.image,
            index as i32,
        )?;
        window.set_map_mode(0);
        window.set_map_status("Карта добавлена в проект.".into());
        Ok(())
    }

    pub fn update_current_map(
        &mut self,
        window: &ArchiveWindow,
        toggle_archive: bool,
    ) -> Result<()> {
        let map = self.maps.selected.as_ref().ok_or("Откройте карту.")?;
        let title = if toggle_archive {
            map.title.clone()
        } else {
            window.get_map_title_edit().to_string()
        };
        self.archive.update_map(
            project(self.world.as_ref())?,
            &map.id,
            &title,
            map.archived ^ toggle_archive,
        )?;
        self.list_maps(window)
    }

    pub fn delete_current_map(&mut self, window: &ArchiveWindow, key: &str) -> Result<()> {
        let map = self.maps.selected.as_ref().filter(|map| map.id == key).ok_or("Карта не найдена.")?;
        self.archive.remove_map(project(self.world.as_ref())?, &map.id)?;
        self.maps.selected = None;
        self.list_maps(window)?;
        window.set_map_status("Карта удалена.".into());
        Ok(())
    }

    pub fn list_map_cards(&mut self, window: &ArchiveWindow) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let query = catalog_key(&window.get_map_search());
        let previous = self
            .maps
            .cards
            .get(window.get_map_card_index() as usize)
            .cloned();
        let previous_context = self
            .maps
            .cards
            .get(window.get_map_context_card_index() as usize)
            .cloned();
        let mut cards: Vec<_> = world
            .records
            .iter()
            .filter(|record| {
                !record.archived
                    && (query.is_empty()
                        || catalog_key(&record.title).contains(&query)
                        || record
                            .aliases
                            .iter()
                            .any(|alias| catalog_key(alias).contains(&query)))
            })
            .collect();
        cards.sort_by(|first, second| {
            first
                .title
                .cmp(&second.title)
                .then_with(|| first.id.cmp(&second.id))
        });
        self.maps.cards = cards.iter().map(|record| record.id.clone()).collect();
        window.set_map_records(view::strings(cards.into_iter().map(|record| {
            format!(
                "{} · {}",
                record.title,
                view::type_label(world, record.kind, record.custom_type_id.as_deref())
            )
        })));
        let index = |old: Option<String>| {
            old.and_then(|id| self.maps.cards.iter().position(|current| *current == id))
                .map_or_else(
                    || if self.maps.cards.is_empty() { -1 } else { 0 },
                    |index| index as i32,
                )
        };
        window.set_map_card_index(index(previous));
        window.set_map_context_card_index(index(previous_context));
        Ok(())
    }

    fn reload_map_pins(&mut self, window: &ArchiveWindow, picked: Option<&str>) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let map = self.maps.selected.as_ref().ok_or("Откройте карту.")?;
        self.maps.markers = self.archive.map_markers(&world.project.id, &map.id)?;
        window.set_map_payload("".into());
        let by_id: std::collections::HashMap<_, _> = world
            .records
            .iter()
            .map(|record| (record.id.as_str(), record))
            .collect();
        let pins: Vec<_> = self
            .maps
            .markers
            .iter()
            .filter_map(|marker| {
                let record = by_id.get(marker.record_id.as_str())?;
                let label = if marker.label.is_empty() {
                    record.title.as_str()
                } else {
                    &marker.label
                };
                Some(MapPin {
                    key: marker.id.as_str().into(),
                    record: marker.record_id.as_str().into(),
                    title: label.into(),
                    x: marker.x as f32,
                    y: marker.y as f32,
                    tint: view::color(
                        &self.appearance.palette()[7 + view::kind_index(record.kind)],
                    ),
                })
            })
            .collect();
        let selected = window.get_map_pin_edit().key;
        let key = picked.unwrap_or(selected.as_str());
        let index = pins.iter().position(|pin| pin.key == key);
        window.set_map_pin_names(view::strings(pins.iter().map(|pin| pin.title.to_string())));
        window.set_map_pins(view::rows(pins));
        if let Some(index) = index {
            self.select_map_pin(window, key)?;
            window.set_map_marker_index(index as i32);
        } else {
            window.set_map_marker_index(-1);
            window.set_map_pin_edit(MapPinDraft::default());
        }
        Ok(())
    }

    pub fn select_map_pin(&self, window: &ArchiveWindow, key: &str) -> Result<()> {
        let (index, marker) = self
            .maps
            .markers
            .iter()
            .enumerate()
            .find(|(_, marker)| marker.id == key)
            .ok_or("Метка не найдена.")?;
        let record = self
            .world
            .as_ref()
            .and_then(|world| {
                world
                    .records
                    .iter()
                    .find(|record| record.id == marker.record_id)
            })
            .ok_or("Карточка метки не найдена.")?;
        window.set_map_pin_edit(MapPinDraft {
            key: key.into(),
            label: marker.label.as_str().into(),
            note: marker.note.as_str().into(),
            record: marker.record_id.as_str().into(),
            record_title: record.title.as_str().into(),
        });
        window.set_map_marker_index(index as i32);
        Ok(())
    }

    fn edited_pin(&self, window: &ArchiveWindow) -> Result<MapMarker> {
        let edit = window.get_map_pin_edit();
        let mut marker = self
            .maps
            .markers
            .iter()
            .find(|marker| marker.id == edit.key.as_str())
            .cloned()
            .ok_or("Выберите метку.")?;
        marker.label = edit.label.into();
        marker.note = edit.note.into();
        Ok(marker)
    }

    fn store_pin(&mut self, window: &ArchiveWindow, marker: MapMarker) -> Result<()> {
        let project = project(self.world.as_ref())?;
        let map = self.maps.selected.as_ref().ok_or("Откройте карту.")?;
        let saved = self.archive.save_map_marker(project, &map.id, marker)?;
        self.reload_map_pins(window, Some(&saved.id))?;
        window.set_map_status("Метка сохранена.".into());
        Ok(())
    }

    pub fn place_map_pin(
        &mut self,
        window: &ArchiveWindow,
        mode: i32,
        x: f32,
        y: f32,
    ) -> Result<()> {
        let mut marker = match mode {
            1 => MapMarker {
                id: String::new(),
                label: String::new(),
                note: String::new(),
                x: 0.0,
                y: 0.0,
                record_id: self
                    .maps
                    .cards
                    .get(window.get_map_card_index() as usize)
                    .ok_or("Выберите карточку для метки.")?
                    .clone(),
            },
            2 => self.edited_pin(window)?,
            _ => return Err("Выберите действие с меткой.".into()),
        };
        marker.x = f64::from(x);
        marker.y = f64::from(y);
        self.store_pin(window, marker)
    }

    pub fn save_map_pin(&mut self, window: &ArchiveWindow) -> Result<()> {
        let marker = self.edited_pin(window)?;
        self.store_pin(window, marker)
    }

    pub fn delete_map_pin(&mut self, window: &ArchiveWindow) -> Result<()> {
        let marker = self.edited_pin(window)?;
        let map = self.maps.selected.as_ref().ok_or("Откройте карту.")?;
        self.archive
            .remove_map_marker(project(self.world.as_ref())?, &map.id, &marker.id)?;
        window.set_map_pin_edit(MapPinDraft::default());
        self.reload_map_pins(window, None)
    }

    pub fn open_map_card(&mut self, window: &ArchiveWindow, id: &str) -> Result<()> {
        let record = self
            .world
            .as_ref()
            .and_then(|world| world.records.iter().find(|record| record.id == id))
            .ok_or("Карточка не найдена.")?;
        if record.archived {
            window.set_show_archive(true);
        }
        self.reveal_record(window, id.into())?;
        window.set_page(0);
        Ok(())
    }

    fn show_map_context(&mut self, window: &ArchiveWindow) {
        let cards = self.world.as_ref().map_or_else(Vec::new, |world| {
            self.maps.context.retain(|id| {
                world
                    .records
                    .iter()
                    .any(|record| record.id == *id && !record.archived)
            });
            world
                .records
                .iter()
                .filter(|record| self.maps.context.contains(&record.id))
                .map(|record| MapContextRow {
                    key: record.id.as_str().into(),
                    title: record.title.as_str().into(),
                })
                .collect()
        });
        window.set_map_context_cards(view::rows(cards));
        window.set_map_payload("".into());
    }

    pub fn add_map_context_card(&mut self, window: &ArchiveWindow) -> Result<()> {
        let id = self
            .maps
            .cards
            .get(window.get_map_context_card_index() as usize)
            .ok_or("Выберите карточку.")?;
        if self.maps.context.len() == map_prompt::MAX_CARDS && !self.maps.context.contains(id) {
            return Err(format!(
                "Для промпта выберите до {} карточек.",
                map_prompt::MAX_CARDS
            )
            .into());
        }
        self.maps.context.insert(id.clone());
        self.show_map_context(window);
        Ok(())
    }

    pub fn use_map_pin_cards(&mut self, window: &ArchiveWindow) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let mut context = self.maps.context.clone();
        context.extend(
            self.maps
                .markers
                .iter()
                .filter(|marker| {
                    world
                        .records
                        .iter()
                        .any(|record| !record.archived && record.id == marker.record_id)
                })
                .map(|marker| marker.record_id.clone()),
        );
        if context.len() > map_prompt::MAX_CARDS {
            return Err(format!(
                "Метки ссылаются на слишком много карточек. Выберите до {} вручную.",
                map_prompt::MAX_CARDS
            )
            .into());
        }
        self.maps.context = context;
        self.show_map_context(window);
        Ok(())
    }

    pub fn remove_map_context_card(&mut self, window: &ArchiveWindow, id: &str) {
        self.maps.context.remove(id);
        self.show_map_context(window);
    }

    fn map_context(&self, window: &ArchiveWindow) -> Result<MapContext> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let period = self.period(&world.project.id);
        let scoped = period
            .active()
            .then(|| period.filter_context(world.clone()));
        map_prompt::collect(
            scoped.as_ref().unwrap_or(world),
            &self.maps.context,
            &self.maps.markers,
            window.get_map_style_index(),
            &window.get_map_brief(),
        )
    }

    pub fn preview_map_context(&self, window: &ArchiveWindow) -> Result<()> {
        let context = self.map_context(window)?;
        window.set_map_payload(serde_json::to_string_pretty(&context)?.into());
        Ok(())
    }

    pub fn generate_map_prompt(&mut self, window: &ArchiveWindow, external: bool) -> Result<()> {
        let project = project(self.world.as_ref())?.to_owned();
        let context = self.map_context(window)?;
        window.set_map_payload(serde_json::to_string_pretty(&context)?.into());
        self.enqueue_map_prompt(window, project, context, external)
    }

    pub fn show_map_prompt(&self, window: &ArchiveWindow, project_id: &str, prompt: MapPrompt) {
        if project(self.world.as_ref()).ok() != Some(project_id) {
            return;
        }
        window.set_map_prompt(MapPromptFields {
            positive: prompt.positive.into(),
            negative: prompt.negative.into(),
            uncertainties: prompt.uncertainties.into(),
        });
        window.set_map_status(
            "Промпт готов. Его можно отредактировать и скопировать в генератор.".into(),
        );
    }

    pub fn outline_for_map(&mut self, window: &ArchiveWindow, from_map: bool) -> Result<()> {
        let (label, bytes) = if from_map {
            let map = self
                .maps
                .selected
                .as_ref()
                .ok_or("Сначала откройте карту, которую хотите использовать как эскиз.")?;
            let source = self.archive.map(project(self.world.as_ref())?, &map.id)?;
            (source.info.title, source.image)
        } else {
            let Some(path) = rfd::FileDialog::new()
                .add_filter(
                    crate::i18n::text("Эскизы карт"),
                    &["png", "jpg", "jpeg", "webp"],
                )
                .pick_file()
            else {
                return Ok(());
            };
            (
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                read_image_file(&path)?,
            )
        };
        let raster = decode(&bytes)?;
        let png = if raster.format == "png" {
            bytes
        } else {
            let mut png = Cursor::new(Vec::new());
            image::load_from_memory(&bytes)?.write_to(&mut png, ImageFormat::Png)?;
            png.into_inner()
        };
        self.maps.outline = Some(png);
        window.set_map_outline(label.into());
        Ok(())
    }

    pub fn generate_map_image(&mut self, window: &ArchiveWindow) -> Result<()> {
        let project_id = project(self.world.as_ref())?.to_owned();
        let profile = &self.preferences.map_renderer;
        if !profile.enabled {
            return Err("Включите генерацию карт в настройках.".into());
        }
        let model = map_renderer::MODELS
            .get(profile.model)
            .ok_or("Выберите генератор карт в настройках.")?;
        let (width, height) = *[(768, 512), (512, 512), (512, 768), (768, 768)]
            .get(window.get_map_render_size() as usize)
            .ok_or("Выберите размер изображения.")?;
        let outline = if model.sketch {
            Some(
                self.maps
                    .outline
                    .clone()
                    .ok_or("Выберите эскиз для ControlNet Canny.")?,
            )
        } else {
            None
        };
        let prompt = window.get_map_prompt();
        let input = RenderInput {
            positive: prompt.positive.into(),
            negative: prompt.negative.into(),
            outline,
            width,
            height,
            steps: u32::try_from(window.get_map_render_steps())?,
        };
        self.enqueue_map_render(window, project_id, input)
    }

    pub fn show_generated_map(
        &mut self,
        window: &ArchiveWindow,
        project_id: &str,
        generated: Rendered,
    ) -> Result<()> {
        if project(self.world.as_ref()).ok() != Some(project_id) {
            return Ok(());
        }
        let raster = decode(&read_image_file(&generated.path())?)?;
        window.set_map_generated(MapPicture {
            key: "preview".into(),
            title: crate::i18n::text("Сгенерированная карта").into(),
            raster: raster.image,
            width: raster.width as i32,
            height: raster.height as i32,
            archived: false,
        });
        self.maps.generated = Some(generated);
        window.set_map_status("Изображение готово к просмотру.".into());
        Ok(())
    }

    pub fn save_generated_map(&mut self, window: &ArchiveWindow) -> Result<()> {
        let path = self
            .maps
            .generated
            .as_ref()
            .ok_or("Сначала создайте изображение.")?
            .path();
        self.add_map_image(
            window,
            &path,
            Some(&crate::i18n::text("Сгенерированная карта")),
        )?;
        self.discard_generated_map(window);
        Ok(())
    }

    pub fn discard_generated_map(&mut self, window: &ArchiveWindow) {
        self.maps.generated = None;
        window.set_map_generated(MapPicture::default());
    }
}
