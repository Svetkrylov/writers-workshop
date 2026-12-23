use crate::{App, ArchiveWindow, Item, Result};
use image::{imageops::FilterType, DynamicImage, ImageFormat, ImageReader, Limits};
use slint::{Image, ModelRc, Rgba8Pixel, SharedPixelBuffer};
use std::{
    collections::HashMap,
    fs::File,
    io::{Cursor, Read},
    path::{Path, PathBuf},
};
use writer_archive_core::{
    model::{Record, World},
    storage::{Archive, CardImage, RecordImageEdit, RecordThumbnail, MAX_RECORD_IMAGE_BYTES},
};

const MAX_SIDE: u32 = 6000;
const PREVIEW_SIDE: u32 = 768;

#[derive(Default)]
pub(crate) struct CardMedia {
    thumbnails: HashMap<String, Vec<Thumbnail>>,
    shown: Option<ShownGallery>,
    draft_record: String,
    removed: Vec<i64>,
    added: Vec<CardImage>,
}

struct Thumbnail {
    id: i64,
    image: Image,
}

struct ShownGallery {
    record: String,
    ids: Vec<i64>,
    pictures: ModelRc<Image>,
}

fn png(image: &DynamicImage) -> Result<Vec<u8>> {
    let mut buffer = Cursor::new(Vec::new());
    image.write_to(&mut buffer, ImageFormat::Png)?;
    Ok(buffer.into_inner())
}

pub(crate) fn slint_image(image: DynamicImage) -> Image {
    let pixels = image.into_rgba8();
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        pixels.as_raw(),
        pixels.width(),
        pixels.height(),
    );
    Image::from_rgba8(buffer)
}

fn scaled(image: DynamicImage, side: u32) -> DynamicImage {
    if image.width().max(image.height()) > side {
        image.thumbnail(side, side)
    } else {
        image
    }
}

pub(crate) fn decode(contents: &[u8], side: u32) -> Result<DynamicImage> {
    if contents.len() > MAX_RECORD_IMAGE_BYTES {
        return Err("Выберите изображение объёмом до 24 МиБ.".into());
    }
    let format = image::guess_format(contents)?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP
    ) {
        return Err("Для карточек доступны PNG, JPEG и WebP.".into());
    }
    let (width, height) =
        ImageReader::with_format(Cursor::new(contents), format).into_dimensions()?;
    if width > side || height > side || u64::from(width) * u64::from(height) > 24_000_000 {
        return Err("Изображение слишком большое. Уменьшите его до 6000 пикселей по стороне и 24 мегапикселей.".into());
    }
    let mut reader = ImageReader::with_format(Cursor::new(contents), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(side);
    limits.max_image_height = Some(side);
    limits.max_alloc = Some(112 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?)
}

pub(crate) fn read(path: &Path) -> Result<CardImage> {
    let mut contents = Vec::new();
    File::open(path)?
        .take(MAX_RECORD_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut contents)?;
    let source = decode(&contents, MAX_SIDE)?;
    let thumb = source.resize_to_fill(96, 96, FilterType::Triangle);
    Ok(CardImage {
        image: contents,
        thumbnail: png(&thumb)?,
        preview: png(&scaled(source, PREVIEW_SIDE))?,
    })
}

fn thumbnails(assets: Vec<RecordThumbnail>) -> HashMap<String, Vec<Thumbnail>> {
    let mut records: HashMap<String, Vec<Thumbnail>> = HashMap::new();
    for asset in assets {
        let image = decode(&asset.bytes, 96)
            .map(slint_image)
            .unwrap_or_default();
        records.entry(asset.record_id).or_default().push(Thumbnail {
            id: asset.image_id,
            image,
        });
    }
    records
}

impl CardMedia {
    pub(crate) fn load(&mut self, archive: &Archive, project: &str) -> Result<()> {
        *self = Self {
            thumbnails: thumbnails(archive.record_thumbnails(project, None)?),
            ..Self::default()
        };
        Ok(())
    }

    pub(crate) fn cover(&self, id: &str) -> Image {
        self.thumbnails
            .get(id)
            .and_then(|images| images.first())
            .map(|first| first.image.clone())
            .unwrap_or_default()
    }

    pub(crate) fn gallery(
        &mut self,
        archive: &Archive,
        project: &str,
        id: &str,
    ) -> Result<ModelRc<Image>> {
        if !self.thumbnails.contains_key(id) {
            self.shown = None;
            return Ok(ModelRc::default());
        }
        if let Some(shown) = &self.shown {
            if shown.record == id {
                return Ok(shown.pictures.clone());
            }
        }
        let (ids, pictures) = archive
            .record_previews(project, id)?
            .into_iter()
            .map(|(id, bytes)| {
                let picture = decode(&bytes, MAX_SIDE)
                    .map(|pixels| slint_image(scaled(pixels, PREVIEW_SIDE)))
                    .unwrap_or_default();
                (id, picture)
            })
            .unzip();
        let pictures = crate::view::rows(pictures);
        self.shown = Some(ShownGallery {
            record: id.into(),
            ids,
            pictures: pictures.clone(),
        });
        Ok(pictures)
    }

    pub(crate) fn begin(&mut self, window: &ArchiveWindow, id: &str) {
        self.draft_record = id.into();
        self.removed.clear();
        self.added.clear();
        self.show_draft(window);
    }

    fn existing_draft(&self) -> impl Iterator<Item = &Thumbnail> {
        self.thumbnails
            .get(&self.draft_record)
            .into_iter()
            .flatten()
            .filter(|thumb| !self.removed.contains(&thumb.id))
    }

    fn show_draft(&self, window: &ArchiveWindow) {
        let pictures = self
            .existing_draft()
            .map(|thumb| thumb.image.clone())
            .chain(self.added.iter().map(|asset| {
                decode(&asset.thumbnail, 96)
                    .map(slint_image)
                    .unwrap_or_default()
            }));
        window.set_draft_pictures(crate::view::rows(pictures.collect()));
    }

    pub(crate) fn remove(&mut self, window: &ArchiveWindow, index: usize) {
        let id = self.existing_draft().nth(index).map(|thumb| thumb.id);
        if let Some(id) = id {
            self.removed.push(id);
        } else {
            let index = index - self.existing_draft().count();
            if index < self.added.len() {
                self.added.remove(index);
            }
        }
        self.show_draft(window);
    }

    pub(crate) fn attachment(&self) -> RecordImageEdit<'_> {
        RecordImageEdit {
            remove: &self.removed,
            add: &self.added,
        }
    }

    pub(crate) fn finish(&mut self, archive: &Archive, project: &str, id: &str) -> Result<()> {
        if !self.added.is_empty() || !self.removed.is_empty() {
            self.shown = None;
            self.added.clear();
            self.removed.clear();
            self.thumbnails.remove(id);
            self.thumbnails
                .extend(thumbnails(archive.record_thumbnails(project, Some(id))?));
        }
        Ok(())
    }

    fn image_bytes(
        &self,
        archive: &Archive,
        project: &str,
        record: &str,
        draft: bool,
        index: usize,
    ) -> Result<Vec<u8>> {
        if draft {
            if let Some(thumb) = self.existing_draft().nth(index) {
                return archive
                    .record_image(project, &self.draft_record, thumb.id)?
                    .ok_or_else(|| "Изображение не найдено.".into());
            }
            return self
                .added
                .get(index - self.existing_draft().count())
                .map(|asset| asset.image.clone())
                .ok_or_else(|| "Изображение не найдено.".into());
        }
        let id = self
            .shown
            .as_ref()
            .filter(|shown| shown.record == record)
            .and_then(|shown| shown.ids.get(index))
            .or_else(|| {
                self.thumbnails
                    .get(record)?
                    .get(index)
                    .map(|thumb| &thumb.id)
            })
            .ok_or("Изображение не найдено.")?;
        archive
            .record_image(project, record, *id)?
            .ok_or_else(|| "Изображение не найдено.".into())
    }
}

impl App {
    pub(crate) fn inspect_graph_card(&mut self, window: &ArchiveWindow, id: &str) -> Result<()> {
        let world = self
            .library
            .projected
            .as_ref()
            .map(|(w, _)| w)
            .or(self.world.as_ref())
            .ok_or("Откройте проект.")?;
        let record = world
            .records
            .iter()
            .find(|record| record.id == id)
            .ok_or("Карточка не найдена.")?;
        let item = self.pictured_item(record, world, false);
        window.set_graph_card_pictures(self.card_media.gallery(
            &self.archive,
            &world.project.id,
            id,
        )?);
        window.set_graph_card(item);
        Ok(())
    }

    pub(crate) fn inspect_graph_picture(&self, window: &ArchiveWindow, index: i32) -> Result<()> {
        self.open_record_image(window, window.get_graph_card().key.as_str(), false, index)
    }
    pub(crate) fn pictured_item(&self, record: &Record, world: &World, narrative: bool) -> Item {
        Item {
            picture: self.card_media.cover(&record.id),
            ..crate::view::item(record, world, &self.appearance, narrative)
        }
    }

    pub(crate) fn choose_card_image(&mut self, window: &ArchiveWindow) -> Result<()> {
        crate::files::pick_files(self, window, &crate::i18n::text("Изображения"), &["png", "jpg", "jpeg", "webp"], |app, window, paths| {
            app.add_card_images(window, &paths)
        })
    }

    pub(crate) fn add_card_images(
        &mut self,
        window: &ArchiveWindow,
        paths: &[PathBuf],
    ) -> Result<()> {
        let incoming = paths
            .iter()
            .map(|path| read(path))
            .collect::<Result<Vec<_>>>()?;
        self.card_media.added.extend(incoming);
        self.card_media.show_draft(window);
        Ok(())
    }

    pub(crate) fn open_card_image(
        &self,
        window: &ArchiveWindow,
        draft: bool,
        index: i32,
    ) -> Result<()> {
        self.open_record_image(window, &self.selection, draft, index)
    }

    fn open_record_image(
        &self,
        window: &ArchiveWindow,
        record: &str,
        draft: bool,
        index: i32,
    ) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let index = usize::try_from(index).map_err(|_| "Изображение не найдено.")?;
        let bytes =
            self.card_media
                .image_bytes(&self.archive, &world.project.id, record, draft, index)?;
        window.set_viewer_picture(slint_image(scaled(decode(&bytes, MAX_SIDE)?, 2560)));
        Ok(())
    }
}
