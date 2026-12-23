use crate::{
    card_media, local_model::JobControl, settings::Result, world_model::Engine, App, ArchiveWindow,
};
use image::GenericImage;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
use writer_archive_core::{
    library::{ComicPage, Region},
    storage::MAX_RECORD_IMAGE_BYTES,
};
#[path = "comic_layout.rs"]
mod layout;
#[path = "comic_vision.rs"]
mod vision;
#[cfg(target_os = "windows")]
#[path = "comic_ocr.rs"]
mod ocr;

const MAX_PAGES: usize = 512;
const MAX_TOTAL: usize = 512 * 1024 * 1024;
const MAX_MANIFEST: usize = 100_000;
#[derive(Debug, Clone)]
pub struct ImageManifest {
    pages: Vec<PathBuf>,
    truncated: bool,
}
impl ImageManifest {
    #[cfg(test)]
    pub fn pages(&self) -> &[PathBuf] {
        &self.pages
    }
    pub fn into_pages(self) -> Vec<PathBuf> {
        self.pages
    }
    pub fn len(&self) -> usize {
        self.pages.len()
    }
    pub fn truncated(&self) -> bool {
        self.truncated
    }
}
fn natural(path: &str) -> String {
    let mut key = String::new();
    let mut digits = String::new();
    for c in path.chars().chain(Some('\0')) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            key.push_str(&format!("{digits:0>20}"));
            digits.clear();
        }
        key.extend(c.to_lowercase());
    }
    key
}
fn read_bounded(bytes: impl Read) -> Result<Vec<u8>> {
    let mut data = vec![];
    bytes
        .take(MAX_RECORD_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > MAX_RECORD_IMAGE_BYTES {
        return Err("Страница до 24 МиБ.".into());
    }
    card_media::decode(&data, 6000)?;
    Ok(data)
}
fn push_page(data: Vec<u8>, pages: &mut Vec<Vec<u8>>) -> Result<()> {
    if pages.len() >= MAX_PAGES
        || pages.iter().map(Vec::len).sum::<usize>() + data.len() > MAX_TOTAL
    {
        return Err(
            "Разделите комикс на части до 512 страниц и 512 МиБ. Страница до 24 МиБ.".into(),
        );
    }
    pages.push(data);
    Ok(())
}
fn add(bytes: impl Read, pages: &mut Vec<Vec<u8>>) -> Result<()> {
    let data = read_bounded(bytes)?;
    push_page(data, pages)
}
fn images(path: &Path) -> bool {
    path.extension()
        .and_then(|x| x.to_str())
        .is_some_and(|ext| matches!(ext.to_lowercase().as_str(), "png" | "jpeg" | "jpg" | "webp"))
}
fn no_symlinks(path: &Path) -> Result<Option<PathBuf>> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() && !meta.is_file() {
        return Ok(None);
    }
    std::fs::canonicalize(path).map(Some).map_err(Into::into)
}
struct Traversal<'a> {
    control: &'a JobControl,
    seen_dirs: std::collections::HashSet<PathBuf>,
    seen_files: std::collections::HashSet<PathBuf>,
    out: Vec<PathBuf>,
    truncated: bool,
    limit: usize,
}
impl Traversal<'_> {
    fn push(&mut self, path: PathBuf) -> Result<bool> {
        if !self.seen_files.insert(path.clone()) {
            return Ok(false);
        }
        if self.out.len() >= self.limit {
            self.truncated = true;
            return Ok(true);
        }
        self.out.push(path);
        Ok(false)
    }
    fn collect(&mut self, dir: &Path, root: &Path) -> Result<()> {
        if self.truncated {
            return Ok(());
        }
        self.control.checkpoint()?;
        let Some(canonical) = no_symlinks(dir)? else {
            return Ok(());
        };
        if !canonical.starts_with(root) || !self.seen_dirs.insert(canonical.clone()) {
            return Ok(());
        }
        let mut entries = std::fs::read_dir(&canonical)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if self.truncated {
                return Ok(());
            }
            self.control.checkpoint()?;
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                self.collect(&path, root)?;
            } else if meta.is_file() && images(&path) {
                if let Some(path) = no_symlinks(&path)? {
                    if path.starts_with(root) {
                        self.push(path)?;
                    }
                }
            }
        }
        Ok(())
    }
}
pub fn discover_images(paths: &[PathBuf], control: &JobControl) -> Result<ImageManifest> {
    discover_images_up_to(paths, control, MAX_MANIFEST)
}
fn discover_images_up_to(
    paths: &[PathBuf],
    control: &JobControl,
    limit: usize,
) -> Result<ImageManifest> {
    let mut traversal = Traversal {
        control,
        seen_dirs: std::collections::HashSet::new(),
        seen_files: std::collections::HashSet::new(),
        out: Vec::new(),
        truncated: false,
        limit,
    };
    for path in paths {
        if traversal.truncated {
            break;
        }
        control.checkpoint()?;
        let Some(canonical) = no_symlinks(path)? else {
            continue;
        };
        let meta = std::fs::metadata(&canonical)?;
        if meta.is_dir() {
            let root = canonical.clone();
            traversal.collect(&canonical, &root)?;
        } else if meta.is_file() && images(&canonical) {
            traversal.push(canonical)?;
        }
    }
    let mut selected = traversal
        .out
        .into_iter()
        .map(|path| {
            let key = natural(&path.to_string_lossy());
            (key, path)
        })
        .collect::<Vec<_>>();
    selected.sort();
    selected.dedup_by(|a, b| a.1 == b.1);
    Ok(ImageManifest {
        pages: selected.into_iter().map(|(_, path)| path).collect(),
        truncated: traversal.truncated,
    })
}
pub fn read_image(path: &Path) -> Result<Vec<u8>> {
    read_bounded(File::open(path)?)
}
fn pdf(path: &Path, pages: &mut Vec<Vec<u8>>, control: &JobControl) -> Result<()> {
    let temp = tempfile::tempdir()?;
    // One page at a time bounds disk use, even for an untrusted PDF.
    for i in 1..=MAX_PAGES + 1 {
        control.checkpoint()?;
        let mut cmd = std::process::Command::new("pdftoppm");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let prefix = temp.path().join(i.to_string());
        let img = prefix.with_extension("jpg");
        let done = cmd
            .args([
                "-jpeg",
                "-scale-to",
                "2400",
                "-singlefile",
                "-f",
                &i.to_string(),
                "-l",
                &i.to_string(),
            ])
            .arg(path)
            .arg(&prefix)
            .output()
            .map_err(|_| {
                "Для PDF необходим pdftoppm (Poppler) в PATH. Можно выбрать CBZ или изображения."
            })?;
        if !img.is_file() {
            if i > 1
                && (done.status.success()
                    || String::from_utf8_lossy(&done.stderr).contains("first page"))
            {
                break;
            }
            return Err("Не удалось прочитать страницу PDF.".into());
        }
        add(File::open(&img)?, pages)?;
        std::fs::remove_file(img)?;
    }
    Ok(())
}
pub fn read(paths: Vec<PathBuf>, control: &JobControl) -> Result<Vec<Vec<u8>>> {
    let mut pages = vec![];
    let mut remaining = MAX_TOTAL;
    let mut expanded = Vec::<PathBuf>::new();
    for path in paths {
        control.checkpoint()?;
        if path.is_dir() {
            if expanded.len() >= MAX_PAGES {
                return Err(
                    "Разделите комикс на части до 512 страниц и 512 МиБ. Страница до 24 МиБ."
                        .into(),
                );
            }
            let manifest = discover_images(&[path], control)?;
            if manifest.truncated() {
                return Err(
                    "Разделите комикс на части до 512 страниц и 512 МиБ. Страница до 24 МиБ."
                        .into(),
                );
            }
            if expanded.len() + manifest.len() > MAX_PAGES {
                return Err(
                    "Разделите комикс на части до 512 страниц и 512 МиБ. Страница до 24 МиБ."
                        .into(),
                );
            }
            expanded.extend(manifest.into_pages());
        } else {
            expanded.push(path);
        }
    }
    expanded.sort_by_key(|p| natural(&p.to_string_lossy()));
    let mut deduped = Vec::<PathBuf>::with_capacity(expanded.len());
    for path in expanded {
        if deduped.last().map_or(true, |last| *last != path) {
            deduped.push(path);
        }
    }
    for path in deduped {
        control.checkpoint()?;
        if images(&path) {
            let data = read_image(&path)?;
            if data.len() > remaining {
                return Err(
                    "Разделите комикс на части до 512 страниц и 512 МиБ. Страница до 24 МиБ."
                        .into(),
                );
            }
            push_page(data, &mut pages)?;
            remaining = remaining.saturating_sub(pages.last().map_or(0, Vec::len));
            continue;
        }
        if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("pdf"))
        {
            pdf(&path, &mut pages, control)?;
            continue;
        }
        let mut book = zip::ZipArchive::new(File::open(path)?)?;
        let mut indices = vec![];
        for i in 0..book.len() {
            let entry = book.by_index(i)?;
            if let Some(name) = entry
                .enclosed_name()
                .filter(|s| images(s) && !s.starts_with("__MACOSX"))
            {
                indices.push((natural(&name.to_string_lossy()), i))
            }
        }
        indices.sort();
        for (_, i) in indices {
            control.checkpoint()?;
            let before = pages.len();
            add(book.by_index(i)?, &mut pages)?;
            if pages.len() > before {
                remaining = remaining.saturating_sub(pages[before].len());
            }
        }
    }
    if pages.is_empty() {
        return Err("Нет страниц PNG, JPEG или WebP.".into());
    }
    Ok(pages)
}
pub enum Recognition<'a, 'model> {
    Manual,
    Automatic {
        engine: Option<&'a Engine<'model>>,
        language: &'a str,
    },
}

pub struct Reader<'a, 'model> {
    rtl: bool,
    mode: Recognition<'a, 'model>,
    #[cfg(target_os = "windows")]
    ocr: Option<ocr::Ocr>,
}

impl<'a, 'model> Reader<'a, 'model> {
    pub fn new(mode: Recognition<'a, 'model>, rtl: bool) -> Result<Self> {
        #[cfg(target_os = "windows")]
        let ocr = match &mode {
            Recognition::Manual => None,
            Recognition::Automatic { engine, language } => match ocr::Ocr::open(language) {
                Ok(ocr) => Some(ocr),
                Err(_) if engine.is_some() => None,
                Err(error) => return Err(format!("Не удалось открыть OCR Windows. Проверьте язык распознавания и языковой пакет. {error}").into()),
            },
        };
        #[cfg(not(target_os = "windows"))]
        if matches!(&mode, Recognition::Automatic { engine: None, .. }) {
            return Err("Для автоматического распознавания на этой платформе нужна модель со зрением.".into());
        }
        Ok(Self {
            rtl,
            mode,
            #[cfg(target_os = "windows")]
            ocr,
        })
    }

    pub fn page(
        &self,
        image: Vec<u8>,
        control: &JobControl,
        cache: Option<&crate::analysis_checkpoint::AnalysisCheckpoint>,
    ) -> Result<ComicPage> {
        control.checkpoint()?;
        let Recognition::Automatic { engine, language } = &self.mode else {
            return Ok(ComicPage {
                image,
                regions: vec![Region { text: String::new(), rect: layout::PAGE }],
            });
        };
        let decoded = card_media::decode(&image, 6000)?;
        let rectangles = layout::detect(&decoded, self.rtl);
        #[cfg(target_os = "windows")]
        let words = match self.ocr.as_ref().map(|ocr| ocr.read(&decoded, &rectangles)) {
            Some(Ok(lines)) => lines,
            Some(Err(error)) if engine.is_none() => return Err(error.into()),
            _ => Vec::new(),
        };
        #[cfg(not(target_os = "windows"))]
        let words = Vec::new();
        let mut regions = layout::assign(rectangles, words, self.rtl);
        if let Some(engine) = engine {
            vision::recognize(engine, &decoded, &image, &mut regions, language, self.rtl, control, cache)?;
        }
        Ok(ComicPage { image, regions })
    }
}

pub fn parse(
    pages: Vec<Vec<u8>>,
    mode: Recognition<'_, '_>,
    rtl: bool,
    control: &JobControl,
    progress: &mut dyn FnMut(String),
    cache: Option<&crate::analysis_checkpoint::AnalysisCheckpoint>,
) -> Result<Vec<ComicPage>> {
    let reader = Reader::new(mode, rtl)?;
    let total = pages.len();
    pages.into_iter().enumerate().map(|(i, image)| {
        progress(format!("Страница {} / {}", i + 1, total));
        reader.page(image, control, cache)
    }).collect()
}
fn valid([x, y, x2, y2]: [u32; 4]) -> bool {
    x < x2 && y < y2 && x2 <= 1000 && y2 <= 1000
}
pub fn preview(bytes: &[u8], rect: [u32; 4]) -> Result<slint::Image> {
    let mut img = card_media::decode(bytes, 6000)?.thumbnail(1440, 1600);
    if !valid(rect) {
        return Err("Неверные границы кадра.".into());
    }
    let [x, y, a, b] = rect;
    let w = img.width();
    let h = img.height();
    let (x, y, a, b) = (
        x * w / 1000,
        y * h / 1000,
        (a * w / 1000).min(w - 1),
        (b * h / 1000).min(h - 1),
    );
    let color = image::Rgba([255, 99, 35, 255]);
    for t in 0..3 {
        for u in x..=a {
            img.put_pixel(u, (y + t).min(b), color);
            img.put_pixel(u, b.saturating_sub(t), color)
        }
        for v in y..=b {
            img.put_pixel((x + t).min(a), v, color);
            img.put_pixel(a.saturating_sub(t), v, color)
        }
    }
    Ok(card_media::slint_image(img))
}

pub(crate) fn frame_preview(bytes: &[u8], rect: [u32; 4]) -> Result<slint::Image> {
    if !valid(rect) {
        return Err("Неверные границы кадра.".into());
    }
    let image = card_media::decode(bytes, 6000)?;
    Ok(card_media::slint_image(layout::crop(&image, rect).thumbnail(1440, 1600)))
}

pub(crate) fn readable_text(text: &str) -> String {
    use writer_archive_core::library::{COMIC_DRAWING, UNVERIFIED_COMIC_TEXT};
    let (main, pending) = text.split_once(UNVERIFIED_COMIC_TEXT).map_or((text, None), |(main, pending)| (main, Some(pending)));
    let (dialogue, drawing) = main.split_once(COMIC_DRAWING).map_or((main, None), |(dialogue, drawing)| (dialogue, Some(drawing)));
    let mut display = dialogue.trim().to_owned();
    for (marker, text) in [(COMIC_DRAWING, drawing), (UNVERIFIED_COMIC_TEXT, pending)] {
        if let Some(text) = text {
            display.push_str(&format!("\n\n{marker}\n{}", text.trim()));
        }
    }
    display
}

pub struct Draft {
    pub title: String,
    pub pages: Vec<ComicPage>,
    pub page: usize,
    pub region: usize,
}
impl Draft {
    pub fn show(&self, ui: &ArchiveWindow) -> Result<()> {
        let page = &self.pages[self.page];
        let r = &page.regions[self.region];
        ui.set_comic_status(
            format!(
                "{} · {}/{} · {}/{}",
                self.title,
                self.page + 1,
                self.pages.len(),
                self.region + 1,
                page.regions.len()
            )
            .into(),
        );
        ui.set_comic_body(readable_text(&r.text).trim().into());
        ui.set_comic_rect(r.rect.map(|n| n.to_string()).join(" ").into());
        ui.set_comic_page(preview(&page.image, r.rect)?);
        ui.set_comic_frame(frame_preview(&page.image, r.rect)?);
        ui.set_comic_review(true);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "opens explicitly chosen comic pages and the configured recognition backend"]
    fn recognition_sample() -> Result<()> {
        let manifest = std::fs::read(std::env::var("COMIC_SAMPLE_MANIFEST")?)?;
        let paths: Vec<PathBuf> = serde_json::from_slice(&manifest)?;
        let control = JobControl::default();
        let mut profile = crate::local_model::LocalProfile::default();
        let projector = std::env::var_os("WORLD_PROJECTOR").map(PathBuf::from);
        if let Some(model) = std::env::var_os("WORLD_GGUF") {
            profile.model = model.into();
            profile.server = std::env::var_os("WORLD_SERVER").ok_or("WORLD_SERVER")?.into();
            profile.context = 16384;
            profile.gpu = true;
            profile.reserve = 0;
            profile.flags = "--n-gpu-layers all".into();
        }
        let api = std::env::var("COMIC_SAMPLE_API").ok().map(|model| -> Result<_> {
            Ok((crate::connections::endpoint(crate::world_model::BAI)?, model, None))
        }).transpose()?;
        let engine = if api.is_some() || projector.is_some() {
            Some(Engine::open(api.as_ref(), &profile, &control, projector.as_deref(), 0)?)
        } else {
            None
        };
        let out = PathBuf::from(std::env::var("COMIC_SAMPLE_OUTPUT")?);
        let reader = Reader::new(Recognition::Automatic { engine: engine.as_ref(), language: "ru" }, true)?;
        for path in paths {
            let page = reader.page(std::fs::read(&path)?, &control, None)?;
            let mut filename = path.file_name().ok_or("Не указано имя страницы.")?.to_owned();
            filename.push(".json");
            std::fs::write(out.join(filename), serde_json::to_string_pretty(&page.regions)?)?;
            eprintln!("{} · {} кадров", path.display(), page.regions.len());
        }
        Ok(())
    }

    #[test]
    #[ignore = "exports a review sample from previously recognized pages and an explicitly configured API"]
    fn recognition_sample_encyclopedia() -> Result<()> {
        use std::{collections::HashSet, fs};
        use writer_archive_core::{
            analysis::{
                pipeline::{AnalysisDraft, AnalysisOptions, AnalysisPreset, AnalysisScope},
                AnalysisLanguage,
            },
            analysis_history::SavedDraft,
            library::COMIC_DRAWING,
            storage::Archive,
        };
        let paths: Vec<PathBuf> = serde_json::from_slice(&fs::read(std::env::var("COMIC_SAMPLE_MANIFEST")?)?)?;
        let recognized = PathBuf::from(std::env::var("COMIC_SAMPLE_OUTPUT")?);
        let pages = paths.iter().map(|path| -> Result<_> {
            let mut filename = path.file_name().ok_or("Не указано имя страницы.")?.to_owned();
            filename.push(".json");
            Ok(ComicPage {
                image: fs::read(path)?,
                regions: serde_json::from_slice(&fs::read(recognized.join(filename))?)?,
            })
        }).collect::<Result<Vec<_>>>()?;
        let temp = tempfile::tempdir()?;
        let archive = Archive::new(temp.path().join("projects"))?;
        let project = archive.create("Claymore · проверочные кадры".into(), "".into(), false)?;
        let name = format!("Claymore · проверочные страницы ({})", pages.len());
        let id = archive.import_comic(&project.id, name, &pages)?;
        let source = archive.source(&project.id, &id)?;
        assert!(source.body.contains(COMIC_DRAWING));
        let world = archive.world(&project.id)?;
        let api = (
            crate::connections::endpoint(crate::world_model::BAI)?,
            std::env::var("COMIC_SAMPLE_API")?,
            None,
        );
        let scope = AnalysisScope { previous_source: Some(id.clone()), ..Default::default() };
        let draft = if let Some(path) = std::env::var_os("COMIC_SAMPLE_DRAFT") {
            serde_json::from_slice(&fs::read(path)?)?
        } else {
            crate::world_model::analyze(
                &source.body, &scope, &world, AnalysisLanguage::Russian,
                AnalysisOptions { preset: AnalysisPreset::Balanced, ..Default::default() },
                Some(&api), &crate::local_model::LocalProfile::default(), None,
                &JobControl::default(), |progress| eprintln!("{progress}"), 60,
            )?
        };
        let rejected: HashSet<String> = std::env::var_os("COMIC_SAMPLE_REJECTED")
            .map(|path| -> Result<_> { Ok(serde_json::from_slice(&fs::read(path)?)?) })
            .transpose()?.unwrap_or_default();
        let keys: HashSet<_> = draft.packet.records.iter().map(|r| r.key.clone())
            .chain(draft.packet.facts.iter().map(|r| r.key.clone()))
            .chain(draft.packet.tags.iter().map(|r| r.key.clone()))
            .chain((0..draft.packet.relations.len()).map(AnalysisDraft::relation_key))
            .filter(|key| !rejected.contains(key))
            .collect();
        let excluded = rejected.into_iter().collect();
        let path = PathBuf::from(std::env::var("COMIC_SAMPLE_PACKAGE")?);
        fs::write(path.with_extension("draft.json"), serde_json::to_vec_pretty(&draft)?)?;
        let saved = SavedDraft {
            id: uuid::Uuid::new_v4().to_string(), title: source.info.title,
            body: source.body, source_id: Some(id.clone()), draft,
            excluded, saved: Default::default(), resolved: Default::default(),
        };
        archive.create_analysis_draft(&project.id, &saved)?;
        archive.apply_analysis_draft(&project.id, &saved, saved.draft.selected(&keys)?, &keys)?;
        archive.export_package(&project.id, &path, serde_json::Value::Null)?;
        let imported = archive.import_project(&path)?;
        let world = archive.world(&imported.project.id)?;
        let facts: Vec<_> = world.records.iter().flat_map(|r| &r.facts).collect();
        let visual: Vec<_> = facts.iter().filter(|f| f.claim.attributed_to.as_deref() == Some("рисунок кадра")).collect();
        for fact in &visual {
            let evidence = &fact.claim.evidence[0];
            assert!(archive.comic_region(&imported.project.id, &id, evidence.paragraph)?.is_some());
        }
        eprintln!("{} карточек, {} фактов ({} по рисунку), {} рёбер",
            world.records.len(), facts.len(), visual.len(), world.relations.len());
        assert!(!visual.is_empty());
        Ok(())
    }

    #[test]
    fn cbz_sorted_no_disk_extraction_and_manual_review() -> Result<()> {
        use std::io::Write;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pages.cbz");
        let mut zip = zip::ZipWriter::new(File::create(&path)?);
        for (page, width) in [("10.png", 65), ("../1.png", 30), ("2.png", 42)] {
            zip.start_file(page, zip::write::SimpleFileOptions::default())?;
            let mut cursor = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(width, 90)
                .write_to(&mut cursor, image::ImageFormat::Png)?;
            zip.write_all(&cursor.into_inner())?;
        }
        zip.finish()?;
        let control = JobControl::default();
        let data = read(vec![path], &control)?;
        assert_eq!(data.len(), 2);
        assert_eq!(card_media::decode(&data[0], 6000)?.width(), 42);
        let pages = parse(data, Recognition::Manual, true, &control, &mut |_| {}, None)?;
        assert_eq!(pages[1].regions[0].rect, [0, 0, 1000, 1000]);
        assert!(!valid([0, 5, 1000, 0]));
        Ok(())
    }
    #[test]
    fn image_manifest_traverses_nested_folders_and_signals_truncation() -> Result<()> {
        use std::io::Write;
        let dir = tempfile::tempdir()?;
        std::fs::create_dir_all(dir.path().join("a/b/c"))?;
        for path in ["z.png", "a/b/c/1.png", "a/2.png", "a/b/10.png"] {
            let mut file = File::create(dir.path().join(path))?;
            file.write_all(b"image")?;
        }
        let control = JobControl::default();
        let manifest = discover_images(&[dir.path().to_path_buf()], &control)?;
        let names = manifest
            .pages()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(names.len(), 4);
        assert!(manifest.pages().iter().any(|p| p.ends_with("a/b/c/1.png")));
        assert!(!manifest.truncated());
        let first = tempfile::tempdir()?;
        std::fs::create_dir_all(first.path().join("nested"))?;
        for i in 0..3 {
            File::create(first.path().join("nested").join(format!("{i}.png")))?;
        }
        let second = tempfile::tempdir()?;
        File::create(second.path().join("extra.png"))?;
        let manifest = discover_images_up_to(
            &[first.path().to_path_buf(), second.path().to_path_buf()],
            &control,
            3,
        )?;
        assert_eq!(manifest.len(), 3);
        assert!(manifest.truncated());
        Ok(())
    }
    #[test]
    #[ignore = "requires the local Claymore image corpus"]
    fn image_manifest_real_corpus() -> Result<()> {
        let root = std::env::var_os("CLAYMORE_MANIFEST_ROOT")
            .ok_or("CLAYMORE_MANIFEST_ROOT is required")?;
        let root = std::fs::canonicalize(PathBuf::from(root))?;
        let control = JobControl::default();
        let manifest = discover_images(std::slice::from_ref(&root), &control)?;
        assert!(!manifest.truncated());
        let expected = std::env::var("CLAYMORE_EXPECTED_PAGES")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(4917);
        let count = manifest.len();
        assert_eq!(count, expected);
        assert!(
            manifest.pages().iter().all(|page| page.starts_with(&root)),
            "all manifest pages must be under the canonicalized root"
        );
        let unique = manifest
            .pages()
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len();
        assert_eq!(unique, count);
        Ok(())
    }
    #[test]
    fn image_manifest_orders_deduplicates_and_scales() -> Result<()> {
        use std::io::Write;
        let dir = tempfile::tempdir()?;
        for name in ["10.png", "2.png", "1.jpg"] {
            let mut file = File::create(dir.path().join(name))?;
            file.write_all(b"image")?;
        }
        let control = JobControl::default();
        let manifest = discover_images(&[dir.path().to_path_buf(), dir.path().to_path_buf()], &control)?;
        let names = manifest
            .pages()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(names, ["1.jpg", "2.png", "10.png"]);
        assert_eq!(manifest.len(), 3);
        let many = tempfile::tempdir()?;
        for i in 0..520 {
            File::create(many.path().join(format!("{i}.png")))?;
        }
        let manifest = discover_images(&[many.path().to_path_buf()], &control)?;
        assert_eq!(manifest.len(), 520);
        Ok(())
    }
    #[test]
    #[ignore = "requires Poppler pdftoppm in PATH"]
    fn pdf_reads_each_page_once() -> Result<()> {
        use std::io::Write;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("two pages.pdf");
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let mut offsets = vec![];
        for object in [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 200] /Resources << >> >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> >>",
        ] {
            offsets.push(bytes.len());
            writeln!(bytes, "{} 0 obj\n{object}\nendobj", offsets.len())?;
        }
        let xref = bytes.len();
        writeln!(bytes, "xref\n0 5\n0000000000 65535 f ")?;
        for offset in offsets {
            writeln!(bytes, "{offset:010} 00000 n ")?;
        }
        writeln!(bytes, "trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF")?;
        std::fs::write(&path, bytes)?;
        let pages = read(vec![path], &JobControl::default())?;
        assert_eq!(pages.len(), 2);
        assert_eq!(card_media::decode(&pages[0], 6000)?.height(), 2400);
        assert_eq!(card_media::decode(&pages[1], 6000)?.width(), 2400);
        Ok(())
    }

    #[test]
    #[ignore = "explicit B.Ai multimodal verification with synthetic test page"]
    fn vision_page() -> Result<()> {
        let control = JobControl::default();
        let profile = crate::local_model::LocalProfile::default();
        let api = (
            crate::connections::endpoint(crate::world_model::BAI)?,
            crate::world_model::QWEN.to_owned(),
            None,
        );
        let model = Engine::open(Some(&api), &profile, &control, None, 1)?;
        let pages = read(
            vec![PathBuf::from(std::env::var("WORLD_PICTURE")?)],
            &control,
        )?;
        let parsed = parse(pages, Recognition::Automatic { engine: Some(&model), language: "en" }, false, &control, &mut |_| {}, None)?;
        assert!(parsed[0].regions.len() >= 2);
        let text = parsed[0]
            .regions
            .iter()
            .map(|r| &r.text[..])
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("314"));
        eprintln!("{} panels. Read date 314.", parsed[0].regions.len());
        Ok(())
    }
}
impl App {
    pub fn edit_comic(&mut self, ui: &ArchiveWindow, action: i32) -> Result<()> {
        if action == 9 {
            ui.set_comic_review(false);
            ui.set_comic_page(Default::default());
            self.comic = None;
            return Ok(());
        }
        let d = self.comic.as_mut().ok_or("Нет страниц.")?;
        let rows = &mut d.pages[d.page].regions;
        let coords = ui
            .get_comic_rect()
            .split_whitespace()
            .map(str::parse::<u32>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let rect = <[u32; 4]>::try_from(coords).map_err(|_| "Укажите 4 координаты.")?;
        if !valid(rect) {
            return Err("Координаты от 0 до 1000. Левая верхняя точка и правая нижняя.".into());
        }
        rows[d.region] = Region {
            text: ui.get_comic_body().split_whitespace().collect::<Vec<_>>().join(" "),
            rect,
        };
        match action {
            -1 => {
                d.page = d.page.saturating_sub(1);
                d.region = 0;
            }
            1 => {
                d.page = (d.page + 1).min(d.pages.len() - 1);
                d.region = 0;
            }
            -2 => d.region = d.region.saturating_sub(1),
            2 => d.region = (d.region + 1).min(rows.len() - 1),
            -3 if d.region > 0 => {
                rows.swap(d.region, d.region - 1);
                d.region -= 1;
            }
            3 if d.region + 1 < rows.len() => {
                rows.swap(d.region, d.region + 1);
                d.region += 1;
            }
            4 => {
                d.region += 1;
                rows.insert(
                    d.region,
                    Region {
                        text: String::new(),
                        rect: [0, 0, 1000, 1000],
                    },
                );
            }
            5 if rows.len() > 1 => {
                rows.remove(d.region);
                d.region = d.region.min(rows.len() - 1);
            }
            8 => {
                let project = &self.world.as_ref().ok_or("Откройте проект.")?.project.id;
                let id = self
                    .archive
                    .import_comic(project, d.title.clone(), &d.pages)?;
                self.comic = None;
                ui.set_comic_review(false);
                ui.set_comic_page(Default::default());
                self.reload(ui)?;
                self.open_analysis(ui, Some(&id))?;
                ui.set_world_mode(true);
                ui.set_local_status(
                    "Комикс сохранён. Выберите страницы и запустите составление энциклопедии."
                        .into(),
                );
                return Ok(());
            }
            _ => (),
        }
        d.show(ui)
    }
}
