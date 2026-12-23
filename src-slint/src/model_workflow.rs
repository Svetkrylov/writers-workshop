#[path = "article_replay.rs"]
pub(crate) mod article_replay;
#[path = "article_scene_frames.rs"]
mod article_scene_frames;
#[path = "article_scene_dialogue.rs"]
mod article_scene_dialogue;
use crate::{
    analysis_checkpoint::{self, AnalysisCheckpoint},
    connections::{self, AnalysisRequest},
    diagnostics::{Measurement, Operation, Outcome as DiagnosticOutcome},
    local_model::{self, JobControl, LocalProfile, CACHE_TYPES, RESERVE_CHOICES},
    map_prompt::{MapContext, MapPrompt},
    map_renderer::{self, RenderInput, Rendered},
    model_assets,
    settings::{AnalysisPreferences, Result},
    view,
    writing_workflow::WritingRevision,
    AnalysisConfig, AnalysisFragments, AnalysisItem, App, ArchiveWindow, LocalAdvice, LocalConfig, MapGeneratorOption,
    MapRenderConfig,
};
use serde_json::json;
use slint::{ComponentHandle, Model, TimerMode};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};
use writer_archive_core::{
    analysis::{
        article_synthesis::ArticleProposal,
        chapters,
        encyclopedia,
        pipeline::{AnalysisDraft, AnalysisPreset, AnalysisScope, MAX_INPUT_BYTES},
        AnalysisLanguage, Excerpt, ReviewedReference,
    },
    analysis_history::SavedDraft,
    model::{RelativeOrder, World},
    storage::Archive,
};

pub struct PendingAnalysis {
    project: String,
    item: SavedDraft,
}

struct AnalysisInput {
    encyclopedia: bool,
    title: String,
    body: String,
    source_id: Option<String>,
    scope: AnalysisScope,
    language: AnalysisLanguage,
    via_api: bool,
}

pub struct LocalJob {
    receiver: mpsc::Receiver<Update>,
    control: Arc<JobControl>,
    map_project: Option<String>,
    map_assets: bool,
    analysis: bool,
    measurement: Option<Measurement>,
}

enum Update {
    Progress(String),
    Done(std::result::Result<Outcome, String>),
}

enum Outcome {
    Comic(String, crate::comics::Draft),
    Tested(String),
    Assessed(local_model::Assessment),
    Engine(PathBuf, bool),
    Model(PathBuf),
    Draft(Box<PendingAnalysis>),
    Revision(Box<WritingRevision>),
    MapPrompt(String, MapPrompt),
    MapImage(String, Rendered),
    MapWeights,
    MapEngine(PathBuf, String),
    WikiDraft(crate::world::WikiDraftSeed, ArticleProposal, Vec<crate::world::WikiCitation>),
    WikiReading(crate::world::WikiDraftSeed, crate::world::PreparedReading),
    WikiReadingFailed(
        crate::world::WikiDraftSeed,
        ArticleProposal,
        Vec<crate::world::WikiCitation>,
        String,
    ),
}

fn article_episode_starts(body: &str) -> Vec<(u32, String)> {
    let comic = body
        .lines()
        .any(|line| line.starts_with("[стр. ") && line.contains(", кадр "));
    if !comic {
        return Vec::new();
    }
    let mut starts = Vec::new();
    for (index, line) in body.lines().map(str::trim).filter(|line| !line.is_empty()).enumerate() {
        if !line.starts_with("[стр. ") || !line.contains(", кадр ") {
            continue;
        }
        let Some(header_end) = line.find("] ") else {
            continue;
        };
        let rest = &line[header_end + 2..];
        if !rest.starts_with("[Том ") {
            continue;
        }
        let Some(meta_end) = rest.find("] ") else {
            continue;
        };
        let meta = &rest[1..meta_end];
        let Some(volume_marker) = meta.find(", файл ") else {
            continue;
        };
        let volume = &meta["Том ".len()..volume_marker];
        let Some(section_marker) = meta.rfind(", раздел ") else {
            continue;
        };
        let section = &meta[section_marker + ", раздел ".len()..];
        let Some(sheet_marker) = section.rfind(", лист тома ") else {
            continue;
        };
        let section = &section[..sheet_marker];
        starts.push((index as u32 + 1, format!("{volume}\u{1}{section}")));
    }
    if starts.is_empty() {
        starts.push((1, "comic".to_owned()));
    }
    starts
}

pub(crate) fn build_article_draft_with_requests(
    archive: &Archive,
    seed: &crate::world::WikiDraftSeed,
    request: &mut crate::world_model::article_requests::ArticleRequests<'_>,
    control: &JobControl,
) -> Result<(ArticleProposal, Vec<crate::world::WikiCitation>)> {
    let mut evidence = seed.evidence.clone();
    let mut passages = Vec::new();
    let mut positions = HashMap::new();
    let mut scenes = Vec::new();
    for src in &seed.scan_sources {
        control.checkpoint()?;
        let source = archive.source(&seed.project_id, src)?;
        let chapters = chapters::find(&source.body);
        let comic_starts = article_episode_starts(&source.body);
        let anchors = seed
            .citations
            .iter()
            .filter(|(_, key, _)| key == src)
            .map(|(_, _, p)| *p)
            .collect::<Vec<_>>();
        let episode_key_for = |p: u32| -> String {
            if comic_starts.is_empty() {
                let start = chapters
                    .iter()
                    .rev()
                    .find(|c| *c.paragraphs.start() <= p)
                    .map(|c| *c.paragraphs.start())
                    .unwrap_or(1);
                format!("{src}#{start}")
            } else {
                let index = comic_starts.partition_point(|(line, _)| *line <= p);
                let key = &comic_starts[index.saturating_sub(1)].1;
                format!("{src}#{key}")
            }
        };
        for (id, key, p) in &seed.citations {
            if key == src {
                if let Some(record_fact) = evidence.iter_mut().find(|item| &item.id == id) {
                    record_fact.episode_key = episode_key_for(*p);
                }
            }
        }
        let selected = encyclopedia::article_passages(&source.body, &seed.names, &anchors);
        if !comic_starts.is_empty() {
            scenes.extend(article_scene_frames::collect(
                src,
                &source.body,
                &seed.names,
                &comic_starts,
                &selected,
            ));
        }
        for (p, text) in selected {
            let id = format!("p{}", passages.len() + 1);
            let key = episode_key_for(p);
            for (fact_id, known_src, known_p) in &seed.citations {
                if known_src == src && *known_p == p {
                    if let Some(item) = evidence.iter_mut().find(|ev| &ev.id == fact_id) {
                        item.excerpt.clone_from(&text);
                    }
                }
            }
            passages.push(crate::article_discovery::Passage {
                id: id.clone(),
                episode_key: key,
                paragraph: p,
                text,
            });
            positions.insert(id, (src.clone(), p));
        }
    }
    let mut citations = Vec::new();
    for f in crate::article_discovery::discover_with_requests(&seed.title, &seed.names, &passages, request)? {
        if let Some((src, p)) = positions.get(&f.passage_id) {
            citations.push((f.evidence.id.clone(), src.clone(), *p));
            evidence.push(f.evidence);
        }
    }
    let mut proposal = if evidence.is_empty() && !scenes.is_empty() {
        ArticleProposal {
            record_id: seed.record_id.clone(),
            title: seed.title.clone(),
            sections: Vec::new(),
        }
    } else {
        crate::world_model::synthesize_article_with_requests(
            &seed.record_id,
            &seed.title,
            &evidence,
            request,
        )?
    };
    control.checkpoint()?;
    if !scenes.is_empty() {
        article_scene_dialogue::extend(
            &scenes,
            &seed.names,
            &mut proposal,
            &mut citations,
            request,
        )?;
        control.checkpoint()?;
    }
    if proposal.sections.is_empty() {
        return Err("Нет подтверждённых сведений для статьи".into());
    }
    Ok((proposal, citations))
}

fn finish_wiki_synthesis(
    archive: &Archive,
    seed: crate::world::WikiDraftSeed,
    request: &mut crate::world_model::article_requests::ArticleRequests<'_>,
    control: &JobControl,
) -> Result<Outcome> {
    let (proposal, citations) = build_article_draft_with_requests(archive, &seed, request, control)?;
    if seed.scan_sources.is_empty() {
        return Ok(Outcome::WikiDraft(seed, proposal, citations));
    }
    match crate::world::prepare_reading(archive, &seed, proposal.clone(), citations.clone(), request) {
        Ok(prepared) => {
            control.checkpoint()?;
            Ok(Outcome::WikiReading(seed, prepared))
        }
        Err(error) => {
            control.checkpoint()?;
            Ok(Outcome::WikiReadingFailed(
                seed,
                proposal,
                citations,
                format!("Не удалось подготовить прочитанную версию статьи: {error}"),
            ))
        }
    }
}

impl Drop for LocalJob {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

pub fn start_polling(window: &ArchiveWindow, app: &Rc<RefCell<App>>) {
    let weak_app = Rc::downgrade(app);
    let weak_window = window.as_weak();
    app.borrow()
        .model_timer
        .start(TimerMode::Repeated, Duration::from_millis(150), move || {
            if let Some((app, window)) = weak_app.upgrade().zip(weak_window.upgrade()) {
                if let Ok(mut state) = app.try_borrow_mut() {
                    state.poll_local(&window);
                    state.poll_writing(&window);
                    state.poll_project_transfer(&window);
                    state.poll_updates(&window);
                    #[cfg(target_os = "android")]
                    state.poll_android_files(&window);
                }
            }
        });
}

fn profile(config: LocalConfig) -> Result<LocalProfile> {
    let context = u32::try_from(config.context_tokens)
        .map_err(|_| "Укажите длину контекста от 4K до 256K.")?;
    local_model::validate_context(context)?;
    let cache = *CACHE_TYPES
        .get(config.cache_index as usize)
        .ok_or("Выберите тип KV-кэша.")?;
    let profile = LocalProfile {
        server: PathBuf::from(config.server.trim()),
        model: PathBuf::from(config.model.trim()),
        gpu: config.gpu,
        context,
        cache: cache.into(),
        flags: config.flags.trim().into(),
        reserve: *RESERVE_CHOICES
            .get(config.reserve_index as usize)
            .ok_or("Выберите запас производительности.")?,
    };
    profile.validate_flags()?;
    Ok(profile)
}

type ConfiguredApi = (url::Url, String, Option<std::num::NonZeroU32>);

impl crate::settings::Connections {
    pub(super) fn configured_api(&self) -> Result<ConfiguredApi> {
        let model = self.api_model.trim();
        if self.api_url.trim().is_empty() || model.is_empty() {
            return Err("Сохраните URL и модель внешнего API в настройках.".into());
        }
        Ok((
            connections::endpoint(&self.api_url)?,
            model.to_owned(),
            self.api_max_tokens,
        ))
    }

    fn world_backend(&self, index: i32) -> Result<Option<ConfiguredApi>> {
        match index {
            0 if !cfg!(target_os = "android") => Ok(None),
            1 => self.configured_api().map(Some),
            _ => Err("Выберите доступный способ анализа.".into()),
        }
    }
}

impl App {
    pub fn enqueue_map_prompt(
        &mut self,
        window: &ArchiveWindow,
        project: String,
        context: MapContext,
        external: bool,
    ) -> Result<()> {
        let api = if external {
            let (url, model, _) = self.preferences.connections.configured_api()?;
            Some((url, model))
        } else {
            None
        };
        let profile = self.preferences.local_model.clone();
        let project_id = project.clone();
        self.spawn_local(
            window,
            Operation::MapPrompt,
            "Подготовка промпта карты…",
            move |control, _| {
                let prompt = if let Some((url, model)) = api {
                    crate::connections::map_prompt(url, &model, &context)?
                } else {
                    local_model::map_prompt(&profile, &context, control)?
                };
                Ok(Outcome::MapPrompt(project, prompt))
            },
        )?;
        self.mark_map_job(window, project_id, "Подготовка промпта карты…");
        Ok(())
    }

    fn mark_map_job(&mut self, window: &ArchiveWindow, project: String, message: &str) {
        if let Some(job) = &mut self.local_job {
            job.map_project = Some(project);
        }
        window.set_map_busy(true);
        window.set_map_status(message.into());
    }

    fn map_renderer_folder(&self) -> PathBuf {
        self.local_storage.join("map-renderer")
    }

    pub fn setup_map_renderer(&self, window: &ArchiveWindow) {
        if cfg!(target_os = "android") {
            window.set_map_render_config(MapRenderConfig::default());
            window.set_map_generator_options(view::rows(Vec::new()));
            window.set_map_engine_options(view::rows(Vec::new()));
            return;
        }
        let config = &self.preferences.map_renderer;
        let index = config.model.min(map_renderer::MODELS.len() - 1);
        let model = &map_renderer::MODELS[index];
        let weights_ready = model.installed(&self.map_renderer_folder());
        let engine_ready = config.engine.as_ref().is_some_and(|path| path.is_file());
        window.set_map_render_config(MapRenderConfig {
            enabled: config.enabled,
            model_index: index as i32,
            weights_ready,
            ready: config.enabled && engine_ready && weights_ready,
            sketch: model.sketch,
            model_name: model.name.into(),
            engine: config
                .engine
                .as_ref()
                .map(|path| path.to_string_lossy().as_ref().into())
                .unwrap_or_default(),
        });
        window.set_map_generator_options(view::rows(
            map_renderer::MODELS
                .iter()
                .map(|model| MapGeneratorOption {
                    title: model.name.into(),
                    description: crate::i18n::text(model.description).into(),
                })
                .collect(),
        ));
        window.set_map_engine_options(view::rows(
            map_renderer::builds()
                .iter()
                .map(|build| MapGeneratorOption {
                    title: build.label.into(),
                    description: crate::i18n::text(build.description).into(),
                })
                .collect(),
        ));
    }

    pub fn enable_map_render(&mut self, window: &ArchiveWindow, enabled: bool) -> Result<()> {
        let mut next = self.preferences.clone();
        next.map_renderer.enabled = enabled;
        self.persist(next)?;
        self.setup_map_renderer(window);
        Ok(())
    }

    pub fn select_map_generator(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        let index = usize::try_from(index)?;
        map_renderer::MODELS
            .get(index)
            .ok_or("Выберите генератор карт.")?;
        let mut next = self.preferences.clone();
        next.map_renderer.model = index;
        self.persist(next)?;
        self.setup_map_renderer(window);
        Ok(())
    }

    fn mark_map_assets_job(&mut self, window: &ArchiveWindow, message: &str) {
        if let Some(job) = &mut self.local_job {
            job.map_assets = true;
        }
        window.set_map_assets_busy(true);
        window.set_map_assets_status(message.into());
    }

    pub fn download_map_generator(&mut self, window: &ArchiveWindow) -> Result<()> {
        let model = map_renderer::MODELS
            .get(self.preferences.map_renderer.model)
            .ok_or("Выберите генератор карт.")?;
        let folder = self.map_renderer_folder();
        let message = "Подготовка загрузки модели карт…";
        self.spawn_local(
            window,
            Operation::DownloadWeights,
            message,
            move |control, progress| {
                model.download(&folder, control, progress)?;
                Ok(Outcome::MapWeights)
            },
        )?;
        self.mark_map_assets_job(window, message);
        Ok(())
    }

    pub fn install_map_engine(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        let build = map_renderer::builds()
            .get(index as usize)
            .ok_or("Выберите сборку движка карт.")?;
        let folder = self.map_renderer_folder();
        let message = "Установка движка карт…";
        self.spawn_local(
            window,
            Operation::InstallEngine,
            message,
            move |control, progress| {
                Ok(Outcome::MapEngine(
                    build.install(&folder, control, progress)?,
                    build.backend.into(),
                ))
            },
        )?;
        self.mark_map_assets_job(window, message);
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn browse_map_engine(&mut self, _window: &ArchiveWindow) -> Result<()> {
        Err("Локальная генерация изображений недоступна в Android-сборке.".into())
    }

    #[cfg(not(target_os = "android"))]
    pub fn browse_map_engine(&mut self, window: &ArchiveWindow) -> Result<()> {
        let dialog = rfd::FileDialog::new().set_title(crate::i18n::text("Выберите sd-cli"));
        let dialog = if cfg!(windows) {
            dialog.add_filter(crate::i18n::text("Программа"), &["exe"])
        } else {
            dialog
        };
        let Some(program) = dialog.pick_file() else {
            return Ok(());
        };
        let expected = if cfg!(windows) {
            "sd-cli.exe"
        } else {
            "sd-cli"
        };
        if program.file_name().and_then(|name| name.to_str()) != Some(expected) {
            return Err(format!("Выберите файл {expected} из распакованной сборки.").into());
        }
        let message = "Проверка движка карт…";
        self.spawn_local(
            window,
            Operation::InstallEngine,
            message,
            move |control, _| {
                map_renderer::validate_engine(&program, control)?;
                Ok(Outcome::MapEngine(program, String::new()))
            },
        )?;
        self.mark_map_assets_job(window, message);
        Ok(())
    }

    pub fn map_render_help(&self, page: i32) -> Result<()> {
        let url = match page {
            0 => map_renderer::RELEASES,
            1 => map_renderer::INSTALL_GUIDE,
            _ => {
                map_renderer::MODELS
                    .get(self.preferences.map_renderer.model)
                    .ok_or("Выберите генератор карт.")?
                    .source
            }
        };
        open_help_url(url)
    }

    pub fn enqueue_map_render(
        &mut self,
        window: &ArchiveWindow,
        project: String,
        input: RenderInput,
    ) -> Result<()> {
        let profile = self.preferences.map_renderer.clone();
        let folder = self.map_renderer_folder();
        let project_id = project.clone();
        let message = "Подготовка генерации карты…";
        self.spawn_local(
            window,
            Operation::MapImage,
            message,
            move |control, progress| {
                Ok(Outcome::MapImage(
                    project,
                    map_renderer::render(&folder, &profile, input, control, progress)?,
                ))
            },
        )?;
        self.mark_map_job(window, project_id, message);
        Ok(())
    }

    pub fn setup_local_profile(&self, window: &ArchiveWindow) {
        let current = &self.preferences.local_model;
        window.set_local_config(LocalConfig {
            server: current.server.to_string_lossy().as_ref().into(),
            model: current.model.to_string_lossy().as_ref().into(),
            gpu: current.gpu,
            context_tokens: local_model::normalize_context(current.context) as i32,
            cache_index: CACHE_TYPES
                .iter()
                .position(|kind| *kind == current.cache)
                .unwrap_or(1) as i32,
            reserve_index: RESERVE_CHOICES
                .iter()
                .position(|reserve| *reserve == current.reserve)
                .unwrap_or(2) as i32,
            variant: 0,
            flags: current.flags.as_str().into(),
        });
        self.show_local_variants(window);
    }

    pub fn show_local_variants(&self, window: &ArchiveWindow) {
        window.set_local_variants(view::strings(model_assets::model_labels()));
        window.set_local_manual_downloads(slint::ModelRc::new(slint::VecModel::from(
            model_assets::manual_downloads(),
        )));
        window.set_cache_choices(view::strings(CACHE_TYPES.map(str::to_owned)));
        self.show_local_model_name(window);
    }

    fn show_local_model_name(&self, window: &ArchiveWindow) {
        let profile = &self.preferences.local_model;
        let name = profile
            .model
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        window.set_local_model_name(
            if profile.server.as_os_str().is_empty() || name.is_empty() {
                "".into()
            } else {
                format!(
                    "{name} · {} · {}",
                    if profile.gpu { "GPU" } else { "CPU" },
                    profile.context
                )
                .into()
            },
        );
    }

    #[cfg(target_os = "android")]
    pub fn choose_local_file(&self, _window: &ArchiveWindow, _engine: bool) -> Result<()> {
        Err("Локальные языковые модели недоступны в Android-сборке.".into())
    }

    #[cfg(not(target_os = "android"))]
    pub fn choose_local_file(&self, window: &ArchiveWindow, engine: bool) -> Result<()> {
        let mut dialog = rfd::FileDialog::new();
        if engine && cfg!(windows) {
            dialog = dialog.add_filter("llama-server", &["exe"]);
        }
        if !engine {
            dialog = dialog.add_filter(crate::i18n::text("Модели"), &["gguf"]);
        }
        if let Some(path) = dialog.pick_file() {
            let mut config = window.get_local_config();
            if engine {
                config.server = local_model::validate_server(&path)?
                    .to_string_lossy()
                    .as_ref()
                    .into();
            } else {
                config.model = local_model::validate_model(&path)?
                    .to_string_lossy()
                    .as_ref()
                    .into();
            }
            window.set_local_config(config);
        }
        Ok(())
    }

    pub fn save_local_profile(&mut self, window: &ArchiveWindow) -> Result<()> {
        let mut chosen = profile(window.get_local_config())?;
        if !chosen.server.as_os_str().is_empty() {
            chosen.server = local_model::validate_server(&chosen.server)?;
        }
        if !chosen.model.as_os_str().is_empty() {
            chosen.model = local_model::validate_model(&chosen.model)?;
        }
        let mut preferences = self.preferences.clone();
        preferences.local_model = chosen;
        self.persist(preferences)?;
        self.show_local_model_name(window);
        window.set_local_status("Профиль локальной модели сохранён.".into());
        Ok(())
    }

    pub fn download_local_engine(&mut self, window: &ArchiveWindow) -> Result<()> {
        let storage = self.local_storage.clone();
        let gpu = window.get_local_config().gpu;
        self.spawn_local(
            window,
            Operation::InstallEngine,
            "Подготовка установки llama.cpp…",
            move |control, progress| {
                Ok(Outcome::Engine(
                    model_assets::install_engine(&storage, gpu, control, progress)?,
                    gpu,
                ))
            },
        )
    }

    pub fn download_local_model(&mut self, window: &ArchiveWindow) -> Result<()> {
        let storage = self.local_storage.clone();
        let index = window.get_local_config().variant as usize;
        self.spawn_local(
            window,
            Operation::DownloadWeights,
            "Подготовка загрузки модели…",
            move |control, progress| {
                Ok(Outcome::Model(model_assets::download_model(
                    &storage, index, control, progress,
                )?))
            },
        )
    }

    pub fn test_local_model(&mut self, window: &ArchiveWindow) -> Result<()> {
        let profile = profile(window.get_local_config())?;
        self.spawn_local(
            window,
            Operation::TestModel,
            "Проверка запуска llama.cpp и модели…",
            move |control, _| Ok(Outcome::Tested(local_model::probe(&profile, control)?)),
        )
    }

    pub fn assess_local_model(&mut self, window: &ArchiveWindow) -> Result<()> {
        let profile = profile(window.get_local_config())?;
        window.set_local_advice(LocalAdvice::default());
        self.spawn_local(
            window,
            Operation::AssessModel,
            "Оценка памяти через llama.cpp…",
            move |control, _| Ok(Outcome::Assessed(local_model::assess(&profile, control)?)),
        )
    }

    pub fn cancel_local_job(&self, window: &ArchiveWindow) {
        if let Some(job) = &self.local_job {
            job.control.cancel();
            window.set_analysis_paused(false);
            window.set_local_status("Отмена задачи…".into());
            if window.get_map_busy() {
                window.set_map_status("Отмена задачи карты…".into());
            }
            if window.get_map_assets_busy() {
                window.set_map_assets_status("Отмена загрузки или проверки…".into());
            }
        }
    }

    pub fn pause_analysis(&self, window: &ArchiveWindow, paused: bool) -> Result<()> {
        let job = self.local_job.as_ref().filter(|job| job.analysis).ok_or("Нет выполняющегося анализа.")?;
        job.control.set_paused(paused)?;
        window.set_analysis_paused(paused);
        window.set_local_status(if paused {
            "Пауза после завершения отправленных запросов."
        } else {
            "Продолжаем анализ…"
        }.into());
        Ok(())
    }

    pub fn refresh_analysis_sources(&self, window: &ArchiveWindow) {
        if let Some(world) = &self.world {
            window.set_analysis_sources(view::strings(
                std::iter::once(crate::i18n::text("Вставленный текст"))
                    .chain(world.sources.iter().map(|source| source.title.clone())),
            ));
        }
    }

    pub fn open_analysis(&mut self, window: &ArchiveWindow, source_id: Option<&str>) -> Result<()> {
        window.set_world_library(false);
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        self.refresh_analysis_sources(window);
        if let Some(id) = source_id {
            let index = world
                .sources
                .iter()
                .position(|source| source.id == id)
                .ok_or("Источник не найден.")?;
            window.set_analysis_source_index(index as i32 + 1);
            window.set_world_comic_input(false);
            window.set_world_advanced(false);
        }
        self.refresh_analysis_chapters(window)?;
        self.list_analysis_drafts(window, None)?;
        if window.get_page() != 5 && !window.get_analysis_running() {
            window.set_local_status("".into());
        }
        window.set_form(0);
        window.set_page(5);
        if source_id.is_some() {
            window.set_analysis_history(false);
        }
        Ok(())
    }

    pub fn reset_analysis_form(&self, window: &ArchiveWindow) {
        window.set_world_mode(false);
        window.set_world_comic_input(false);
        window.set_world_advanced(false);
        window.set_world_library(false);
        window.set_analysis_history(false);
        window.set_analysis_source_index(0);
        self.clear_analysis_chapters(window);
        window.set_analysis_title("".into());
        window.set_analysis_text("".into());
        self.show_analysis_draft(window);
    }

    fn clear_analysis_chapters(&self, window: &ArchiveWindow) {
        window.set_analysis_chapter_from(0);
        window.set_analysis_chapter_to(0);
        window.set_analysis_chapter_list("".into());
        window.set_analysis_chapter_starts(view::strings(std::iter::empty::<String>()));
        window.set_analysis_chapter_ends(view::strings(std::iter::empty::<String>()));
        window.set_analysis_repeat(false);
    }

    pub fn refresh_analysis_chapters(&self, window: &ArchiveWindow) -> Result<()> {
        self.clear_analysis_chapters(window);
        let index = window.get_analysis_source_index();
        if index <= 0 {
            return Ok(());
        }
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let info = world.sources.get(index as usize - 1).ok_or("Источник не найден.")?;
        let source = self.archive.source(&world.project.id, &info.id)?;
        let chapters = chapters::find(&source.body);
        if !chapters.is_empty() {
            window.set_analysis_chapter_starts(view::strings(
                std::iter::once(crate::i18n::text("Весь источник"))
                    .chain(std::iter::once(crate::i18n::text("Список глав")))
                    .chain(chapters.iter().map(|chapter| chapter.title.clone())),
            ));
            window.set_analysis_chapter_ends(view::strings(
                std::iter::once(crate::i18n::text("Только выбранная глава")).chain(chapters.into_iter().map(|chapter| chapter.title)),
            ));
        }
        Ok(())
    }

    pub fn show_analysis_fragments(&self, window: &ArchiveWindow) {
        let fields = |sizes: [Option<u16>; 3]| {
            let [quick, balanced, detailed] =
                sizes.map(|size| size.map(|kib| kib.to_string()).unwrap_or_default().into());
            AnalysisFragments { quick, balanced, detailed }
        };
        window.set_analysis_local_fragments(fields(self.preferences.analysis.local_fragments));
        window.set_analysis_api_fragments(fields(self.preferences.analysis.api_fragments));
    }

    fn analysis_fragment_sizes(via_api: bool, fields: AnalysisFragments) -> Result<[Option<u16>; 3]> {
        let mut sizes = [None; 3];
        for (index, (value, preset)) in [fields.quick, fields.balanced, fields.detailed]
            .into_iter().zip(AnalysisPreset::ALL).enumerate()
        {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let limit = preset.max_fragment_kib(via_api);
            let name = ["Быстрый", "Сбалансированный", "Подробный"][index];
            sizes[index] = Some(value.parse::<u16>()
                .ok()
                .filter(|value| (1..=limit).contains(value))
                .ok_or_else(|| {
                    let error = if limit == 24 {
                        "Укажите размер фрагмента от 1 до 24 КиБ или оставьте поле пустым."
                    } else {
                        "Укажите размер фрагмента от 1 до 16 КиБ или оставьте поле пустым."
                    };
                    format!("{} · {}", crate::i18n::text(name), crate::i18n::text(error))
                })?);
        }
        Ok(sizes)
    }

    pub fn save_analysis_settings(&mut self, window: &ArchiveWindow, config: AnalysisConfig) -> Result<()> {
        let mut preferences = self.preferences.clone();
        preferences.analysis.local_fragments = Self::analysis_fragment_sizes(false, config.local)?;
        preferences.analysis.api_fragments = Self::analysis_fragment_sizes(true, config.remote)?;
        preferences.analysis.local_parallel = [config.parallel.quick, config.parallel.balanced, config.parallel.detailed]
            .map(|slots| u8::try_from(slots).ok().filter(|slots| matches!(slots, 1 | 2 | 4)).unwrap_or(0));
        preferences.analysis.via_api = cfg!(target_os = "android") || config.via_api;
        preferences.analysis.language = config.language.clamp(0, 2);
        preferences.analysis.preset = AnalysisPreferences::preset_at(config.preset);
        if preferences.analysis != self.preferences.analysis {
            self.store.save(&preferences)?;
            self.preferences = preferences;
        }
        self.show_analysis_fragments(window);
        window.set_analysis_via_api(self.preferences.analysis.via_api);
        window.set_analysis_language(self.preferences.analysis.language);
        window.set_analysis_preset(AnalysisPreferences::preset_index(self.preferences.analysis.preset) as i32);
        self.show_analysis_pipeline_settings(window);
        Ok(())
    }

    pub fn start_comic(&mut self, ui: &ArchiveWindow, paths: Vec<PathBuf>) -> Result<()> {
        let Some(first) = paths.first() else {
            return Ok(());
        };
        let project = self
            .world
            .as_ref()
            .ok_or("Откройте проект.")?
            .project
            .id
            .clone();
        let title = first
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .take(180)
            .collect::<String>();
        let folder = self.data_folder().to_owned();
        let manual = ui.get_world_manual();
        let api = if manual {
            None
        } else {
            self.preferences.connections.world_backend(ui.get_world_engine())?
        };
        let projector = PathBuf::from(ui.get_world_projector().as_str());
        let profile = self.preferences.local_model.clone();
        let rtl = ui.get_world_manga();
        let ocr_language = ui.get_world_ocr_language().trim().to_owned();
        let limit = if manual || ui.get_world_limit().trim().is_empty() {
            0
        } else {
            ui.get_world_limit().trim().parse::<usize>()?
        };
        if !manual && api.is_none() && !projector.is_file() && (!cfg!(target_os = "windows") || !projector.as_os_str().is_empty()) {
            return Err(
                "Укажите проектор mmproj для модели со зрением или выберите ручную разметку."
                    .into(),
            );
        }
        let vision = !manual && (api.is_some() || projector.is_file());
        self.spawn_local(ui,Operation::Analysis,"Разбор страниц…",move |control,progress|{
            let images=crate::comics::read(paths,control)?;
            let cache=AnalysisCheckpoint::open(&folder,&format!("comic-{project}"),"",&json!({"api":api.as_ref().map(|(url,m,_)|(url.as_str(),m)),"profile":profile,"projector":projector})).ok();
            let engine=if vision{Some(crate::world_model::Engine::open(api.as_ref(),&profile,control,Some(&projector),limit.try_into()?)?)}else{None};
            let mode=if manual{crate::comics::Recognition::Manual}else{crate::comics::Recognition::Automatic{engine:engine.as_ref(),language:&ocr_language}};
            let pages=crate::comics::parse(images,mode,rtl,control,progress,cache.as_ref())?;
            Ok(Outcome::Comic(project,crate::comics::Draft{title,pages,page:0,region:0}))
        })
    }

    pub fn start_analysis(&mut self, window: &ArchiveWindow) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let index = window.get_analysis_source_index();
        let (title, body, source_id) = if index > 0 {
            let source = world
                .sources
                .get(index as usize - 1)
                .ok_or("Источник не найден.")?;
            let source = self.archive.source(&world.project.id, &source.id)?;
            (source.info.title, source.body, Some(source.info.id))
        } else {
            let title = window.get_analysis_title().trim().to_owned();
            let title = if title.is_empty() {
                "Заметки для анализа".into()
            } else {
                title
            };
            (title, window.get_analysis_text().to_string(), None)
        };
        let mut scope = AnalysisScope::default();
        let first = window.get_analysis_chapter_from();
        if first > 0 && source_id.is_some() {
            let chapters = chapters::find(&body);
            if first == 1 {
                scope.paragraphs = chapters::select(&chapters, &window.get_analysis_chapter_list())?;
            } else {
                let last = window.get_analysis_chapter_to();
                let first = first as usize - 2;
                let last = if last <= 0 { first } else { last as usize - 1 };
                if last < first {
                    return Err("Конечная глава должна идти после начальной или совпадать с ней.".into());
                }
                let begin = chapters.get(first).ok_or("Начальная глава не найдена.")?;
                let end = chapters.get(last).ok_or("Конечная глава не найдена.")?;
                scope.paragraphs.push(*begin.paragraphs.start()..=*end.paragraphs.end());
            }
        }
        if window.get_analysis_repeat() {
            scope.previous_source = source_id.clone();
        }
        let language = match window.get_analysis_language() {
            1 => AnalysisLanguage::Russian,
            2 => AnalysisLanguage::English,
            _ => AnalysisLanguage::Source,
        };
        self.enqueue_analysis(
            window,
            AnalysisInput {
                encyclopedia: window.get_world_mode(),
                title,
                body,
                source_id,
                scope,
                language,
                via_api: window.get_analysis_via_api(),
            },
        )
    }

    pub fn start_writing_analysis(
        &mut self,
        window: &ArchiveWindow,
        title: String,
        body: String,
        english: bool,
        via_api: bool,
    ) -> Result<()> {
        let via_api = cfg!(target_os = "android") || via_api;
        let language = if english {
            AnalysisLanguage::English
        } else {
            AnalysisLanguage::Russian
        };
        if !via_api {
            self.enqueue_analysis(
                window,
                AnalysisInput {
                    encyclopedia: false,
                    title: title.clone(),
                    body: body.clone(),
                    source_id: None,
                    scope: AnalysisScope::default(),
                    language,
                    via_api,
                },
            )?;
        }
        window.set_analysis_source_index(0);
        self.clear_analysis_chapters(window);
        window.set_world_comic_input(false);
        window.set_world_advanced(false);
        window.set_analysis_via_api(via_api);
        window.set_analysis_language(if english { 2 } else { 1 });
        window.set_analysis_title(title.into());
        window.set_analysis_text(body.into());
        window.set_form(0);
        window.set_page(5);
        window.set_analysis_history(false);
        Ok(())
    }

    fn enqueue_analysis(&mut self, window: &ArchiveWindow, input: AnalysisInput) -> Result<()> {
        let AnalysisInput {
            encyclopedia,
            title,
            body,
            source_id,
            scope,
            language,
            via_api,
        } = input;
        let world_engine = window.get_world_engine();
        let via_api = if encyclopedia {
            world_engine != 0 || cfg!(target_os = "android")
        } else {
            cfg!(target_os = "android") || via_api
        };
        let limit = if encyclopedia && !window.get_world_limit().trim().is_empty() {
            window
                .get_world_limit()
                .trim()
                .parse::<u32>()
                .map_err(|_| "Укажите целое число запросов.")?
        } else {
            0
        };
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        if body.trim().is_empty() || body.len() > MAX_INPUT_BYTES {
            return Err("Вставьте текст или выберите источник объёмом до 32 МиБ.".into());
        }
        if title.chars().count() > 180 {
            return Err("В названии допустимо до 180 символов.".into());
        }
        let project = world.project.id.clone();
        let profile = self.preferences.local_model.clone();
        let api = if encyclopedia {
            self.preferences.connections.world_backend(world_engine)?
        } else if via_api {
            Some(self.preferences.connections.configured_api()?)
        } else {
            None
        };
        let period = self.period(&project);
        let mut prompts = self.preferences.prompts.clone();
        for stage in writer_archive_core::analysis::PromptStage::ALL {
            prompts.set(stage, &crate::localized_prompt(&self.preferences, stage))?;
        }
        let options = self.preferences.analysis.options(window.get_analysis_preset(), via_api);
        if self.preferences.analysis.preset != options.preset {
            let mut preferences = self.preferences.clone();
            preferences.analysis.preset = options.preset;
            self.store.save(&preferences)?;
            self.preferences = preferences;
        }
        let folder = self.data_folder().to_owned();
        self.spawn_local(
            window,
            Operation::Analysis,
            if scope.previous_source.is_some() {
                "Подготовка повторного анализа по картотеке…"
            } else if via_api {
                "Подготовка анализа через API…"
            } else {
                "Подготовка локального анализа…"
            },
            move |control, progress| {
                let context = writer_archive_core::storage::Archive::new(folder.clone())?.world(&project)?;
                let context = if encyclopedia || scope.previous_source.is_some() { context } else { period.filter_context(context) };
                let backend = match &api {
                    Some((url, model, max_tokens)) => json!({
                        "url":url.as_str(), "model":model, "max_tokens":max_tokens,
                    }),
                    None => json!({
                        "profile":profile,
                        "server_file":analysis_checkpoint::file_identity(&profile.server),
                        "model_file":analysis_checkpoint::file_identity(&profile.model),
                    }),
                };
                let settings = json!({
                    "source_id":source_id, "scope":scope.paragraphs, "previous_source":scope.previous_source,
                    "backend":backend, "options":options, "language":format!("{language:?}"),
                });
                let checkpoint = if encyclopedia {
                    AnalysisCheckpoint::open(
                        &folder, &format!("encyclopedia-{project}"), "",
                        &json!({"backend":backend,"language":format!("{language:?}")}),
                    ).ok()
                } else {
                    AnalysisCheckpoint::open(&folder, &project, &body, &settings).ok()
                };
                let mut draft = match api {
                    ref provider if encyclopedia => {
                        let mut scope = scope;
                        scope.previous_source = source_id.clone();
                        crate::world_model::analyze(
                            &body, &scope, &context, language, options, provider.as_ref(), &profile,
                            checkpoint.as_ref(), control, progress, limit,
                        )?
                    }
                    Some((url, model, max_tokens)) => connections::analyze(
                        url,
                        &model,
                        AnalysisRequest {
                            checkpoint: checkpoint.as_ref(),
                            body: &body,
                            prompts: &prompts,
                            world: Some(&context),
                            language,
                            options,
                            scope: &scope,
                            max_tokens,
                        },
                        control,
                        progress,
                    )?,
                    None => local_model::analyze(
                        &profile,
                        &body,
                        &prompts,
                        Some(&context),
                        language,
                        options,
                        &scope,
                        checkpoint.as_ref(),
                        control,
                        progress,
                    )?,
                };
                if checkpoint.as_ref().is_none_or(AnalysisCheckpoint::failed) {
                    draft.notes.push(analysis_checkpoint::UNAVAILABLE.into());
                }
                if let Some(checkpoint) = checkpoint.as_ref().filter(|checkpoint| checkpoint.replayed() > 0) {
                    draft.notes.push(format!(
                        "Восстановлено ответов модели из предыдущего запуска — {}.",
                        checkpoint.replayed()
                    ));
                }
                Ok(Outcome::Draft(Box::new(PendingAnalysis {
                    project,
                    item: SavedDraft {
                        id: uuid::Uuid::new_v4().to_string(), title, body, source_id, draft,
                        excluded: HashSet::new(), saved: HashSet::new(), resolved: HashMap::new(),
                    },
                })))
            },
        )
    }

    pub fn start_writing_revision(
        &mut self,
        window: &ArchiveWindow,
        mut request: WritingRevision,
        instruction: String,
    ) -> Result<()> {
        let profile = self.preferences.local_model.clone();
        self.spawn_local(
            window,
            Operation::EditorRevision,
            "Подготовка локальной правки…",
            move |control, progress| {
                progress("Локальная модель редактирует выделение…".into());
                request.replacement =
                    local_model::rewrite(&profile, &instruction, &request.selected, control)?;
                Ok(Outcome::Revision(Box::new(request)))
            },
        )
    }

    pub fn list_analysis_drafts(&mut self, window: &ArchiveWindow, preferred: Option<&str>) -> Result<()> {
        let project = &self.world.as_ref().ok_or("Откройте проект.")?.project.id;
        let entries = self.archive.analysis_drafts(project)?;
        let current = preferred.or_else(|| self.local_drafts.get(project).map(|draft| draft.item.id.as_str()));
        let index = current.and_then(|id| entries.iter().position(|(key, _)| key == id)).unwrap_or(0);
        self.analysis_draft_ids = entries.iter().map(|(id, _)| id.clone()).collect();
        window.set_analysis_history_titles(view::strings(entries.into_iter().map(|(_, title)| title)));
        self.select_analysis_draft(window, index as i32)
    }

    pub fn select_analysis_draft(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        let project = self.world.as_ref().ok_or("Откройте проект.")?.project.id.clone();
        let id = self.analysis_draft_ids.get(index as usize);
        if self.local_drafts.get(&project).map(|draft| &draft.item.id) != id {
            self.analysis_selection_anchor = None;
            self.analysis_selection_undo.clear();
            self.analysis_selection_redo.clear();
        }
        let item = id.map(|id| self.archive.analysis_draft(&project, id)).transpose()?;
        self.local_drafts.clear();
        if let Some(item) = item {
            self.local_drafts.insert(project.clone(), PendingAnalysis { project, item });
        }
        window.set_analysis_history_index(if id.is_some() { index } else { -1 });
        self.show_analysis_draft(window);
        Ok(())
    }

    pub fn discard_analysis(&mut self, window: &ArchiveWindow) -> Result<()> {
        let project = &self.world.as_ref().ok_or("Откройте проект.")?.project.id;
        if let Some(draft) = self.local_drafts.get(project) {
            self.archive.delete_analysis_draft(project, &draft.item.id)?;
        }
        self.list_analysis_drafts(window, None)?;
        window.set_local_status("Черновик анализа удалён.".into());
        Ok(())
    }

    pub fn mark_analysis_item(&mut self, window: &ArchiveWindow, index: i32, checked: bool, mode: i32) -> Result<()> {
        let project = &self.world.as_ref().ok_or("Откройте проект.")?.project.id;
        let Some(pending) = self.local_drafts.get_mut(project) else { return Ok(()) };
        let rows = window.get_analysis_items();
        let index = index.max(0) as usize;
        let anchor = if mode == 1 {
            self.analysis_selection_anchor.unwrap_or(window.get_analysis_row_index().max(0) as usize)
        } else { index };
        let range = (mode == 1).then(|| {
            let visible = window.get_analysis_visible_items();
            let position = |target| visible.iter().position(|value| value as usize == target);
            let Some(end) = position(index) else { return HashSet::new() };
            let start = position(anchor).unwrap_or(end);
            visible.iter().skip(start.min(end)).take(start.max(end) - start.min(end) + 1)
                .map(|value| value as usize).collect::<HashSet<_>>()
        });
        let mut excluded = pending.item.excluded.clone();
        for (row_index, row) in rows.iter().enumerate() {
            let affected = match mode {
                2 => true,
                1 => range.as_ref().is_some_and(|range| range.contains(&row_index)),
                _ => row_index == index,
            };
            if !row.selectable || !affected {
                continue;
            }
            let key = row.key.as_str();
            let option = key.starts_with("choice-");
            if checked && mode != 0 && (option || pending.item.draft.identity_choices.contains_key(key)) {
                continue;
            }
            if checked {
                if mode == 0 {
                    for (card, options) in &pending.item.draft.identity_choices {
                        let group: Vec<_> = (0..options.len())
                            .map(|index| AnalysisDraft::choice_key(card, index)).collect();
                        if key == card || group.iter().any(|option| key == option) {
                            excluded.extend(group);
                            excluded.insert(card.clone());
                            break;
                        }
                    }
                }
                excluded.remove(key);
            } else {
                excluded.insert(key.into());
            }
        }
        if excluded != pending.item.excluded {
            self.archive.set_analysis_excluded(project, &pending.item.id, &excluded)?;
            remember_selection(&mut self.analysis_selection_undo, std::mem::replace(&mut pending.item.excluded, excluded));
            self.analysis_selection_redo.clear();
        }
        if mode == 0 {
            self.analysis_selection_anchor = Some(index);
        }
        self.update_analysis_marks(window);
        Ok(())
    }

    pub fn undo_analysis_marks(&mut self, window: &ArchiveWindow, redo: bool) -> Result<()> {
        let Some((project, draft)) = self.world.as_ref().and_then(|world| self.local_drafts
            .get_mut(&world.project.id).map(|draft| (&world.project.id, draft))) else { return Ok(()) };
        let (from, to) = if redo {
            (&mut self.analysis_selection_redo, &mut self.analysis_selection_undo)
        } else {
            (&mut self.analysis_selection_undo, &mut self.analysis_selection_redo)
        };
        if let Some(next) = from.last() {
            self.archive.set_analysis_excluded(project, &draft.item.id, next)?;
            remember_selection(to, std::mem::replace(&mut draft.item.excluded, from.pop().unwrap()));
            self.update_analysis_marks(window);
        }
        Ok(())
    }

    fn update_analysis_marks(&self, window: &ArchiveWindow) {
        let Some(draft) = self.world.as_ref().and_then(|world| self.local_drafts.get(&world.project.id)) else { return };
        let rows = window.get_analysis_items();
        let mut count = 0;
        for (index, mut row) in rows.iter().enumerate() {
            let checked = row.selectable && !draft.item.excluded.contains(row.key.as_str());
            count += i32::from(checked);
            if row.checked != checked {
                row.checked = checked;
                rows.set_row_data(index, row);
            }
        }
        window.set_analysis_marked(count);
    }

    pub fn apply_analysis(&mut self, window: &ArchiveWindow) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let project = world.project.id.clone();
        let item = &self.local_drafts.get(&project).ok_or("Нет готового черновика.")?.item;
        let id = item.id.clone();
        let selected_row = window.get_analysis_row_index();
        let keys: HashSet<_> = window.get_analysis_items().iter()
            .filter(|entry| entry.checked && entry.selectable).map(|entry| entry.key.to_string()).collect();
        let by_id: HashMap<_, _> = world.records.iter().filter(|record| !record.archived)
            .map(|record| (&record.id, record)).collect();
        let resolved: Vec<_> = item.draft.packet.records.iter()
            .filter_map(|record| Some((&record.key, record.evidence.first()?)))
            .chain(item.draft.packet.references.iter().map(|reference| (&reference.key, &reference.evidence)))
            .filter_map(|(key, evidence)| {
                let record = by_id.get(item.resolved.get(key)?)?;
                Some(ReviewedReference { key: key.clone(), record_id: record.id.clone(),
                    kind: record.kind, title: record.title.clone(), evidence: evidence.clone() })
            }).chain(item.draft.packet.references.iter().filter(|reference| by_id.contains_key(&reference.record_id)).cloned()).collect();
        let count = keys.len();
        let keys = item.draft.ready_keys(keys, &resolved);
        if keys.is_empty() {
            return Err("Для отмеченных предложений выберите связанные карточки или опорные события.".into());
        }
        let mut prepared = item.draft.clone();
        prepared.refresh_titles(world);
        let reviewed = prepared.selected_with_resolved(&keys, &resolved)?;
        let applied = self.archive.apply_analysis_draft(&project, item, reviewed, &keys)?;
        self.local_drafts.remove(&project);
        self.reload(window)?;
        self.refresh_analysis_sources(window);
        self.list_analysis_drafts(window, Some(&id))?;
        if let Some(row) = window.get_analysis_items().row_data(selected_row as usize) {
            window.set_analysis_row_index(selected_row);
            window.set_analysis_detail(row.detail);
        }
        let message = crate::i18n::text(&format!(
            "Сохранено в проекте · карточек {} · сведений {} · связей {} · тегов {}.",
            applied.records, applied.facts, applied.relations, applied.tags
        ));
        let deferred = count - keys.len();
        window.set_local_status(if deferred == 0 { message } else {
            format!("{message} {}", crate::i18n::text(&format!("Ожидают выбора связанных карточек — {deferred}.")))
        }.into());
        Ok(())
    }

    fn spawn_local(
        &mut self,
        window: &ArchiveWindow,
        operation: Operation,
        status: &str,
        task: impl FnOnce(&JobControl, &mut (dyn FnMut(String) + Send)) -> Result<Outcome> + Send + 'static,
    ) -> Result<()> {
        if self.local_job.is_some() {
            return Err("Дождитесь завершения текущей задачи модели.".into());
        }
        let measurement = self.diagnostics.begin(operation);
        let (sender, receiver) = mpsc::channel();
        let control = Arc::new(JobControl::default());
        let worker = control.clone();
        thread::Builder::new()
            .name("archive-local-model".into())
            .spawn(move || {
                let mut progress = |message| {
                    let _ = sender.send(Update::Progress(message));
                };
                let result = task(&worker, &mut progress);
                let result = worker
                    .check()
                    .and(result)
                    .map_err(|error| error.to_string());
                let _ = sender.send(Update::Done(result));
            })?;
        let analysis = matches!(operation, Operation::Analysis);
        self.local_job = Some(LocalJob {
            receiver,
            control,
            map_project: None,
            map_assets: false,
            analysis,
            measurement,
        });
        window.set_local_busy(true);
        window.set_analysis_running(analysis);
        window.set_analysis_paused(false);
        window.set_local_status(status.into());
        Ok(())
    }

    fn poll_local(&mut self, window: &ArchiveWindow) {
        while let Some(job) = self.local_job.as_mut() {
            let map_assets = job.map_assets;
            let map_job = job.map_project.as_ref().is_some_and(|id| {
                self.world
                    .as_ref()
                    .is_some_and(|world| &world.project.id == id)
            });
            match job.receiver.try_recv() {
                Ok(Update::Progress(message)) => {
                    if map_job {
                        window.set_map_status(message.as_str().into());
                    }
                    if map_assets {
                        window.set_map_assets_status(message.as_str().into());
                    }
                    if !window.get_analysis_paused() && job.control.check().is_ok() {
                        window.set_local_status(message.into());
                    }
                }
                Ok(Update::Done(result)) => {
                    let measurement = job.measurement.take();
                    let cancelled = job.control.check().is_err();
                    self.local_job = None;
                    window.set_local_busy(false);
                    window.set_analysis_running(false);
                    window.set_analysis_paused(false);
                    window.set_map_busy(false);
                    window.set_map_assets_busy(false);
                    let result = result
                        .map_err(|error| -> Box<dyn std::error::Error> { error.into() })
                        .and_then(|outcome| {
                            if cancelled && matches!(outcome, Outcome::Draft(_)) {
                                return Err("Задача отменена.".into());
                            }
                            self.complete_local(window, outcome)
                        });
                    self.diagnostics.complete(
                        measurement,
                        match (result.is_ok(), cancelled) {
                            (true, _) => DiagnosticOutcome::Ok,
                            (false, true) => DiagnosticOutcome::Cancelled,
                            (false, false) => DiagnosticOutcome::Error,
                        },
                    );
                    if let Err(error) = result {
                        window.set_local_status(error.to_string().into());
                        if map_job {
                            window.set_map_status(error.to_string().into());
                        }
                        if map_assets {
                            window.set_map_assets_status(error.to_string().into());
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.diagnostics
                        .complete(job.measurement.take(), DiagnosticOutcome::Interrupted);
                    self.local_job = None;
                    window.set_local_busy(false);
                    window.set_analysis_running(false);
                    window.set_analysis_paused(false);
                    window.set_map_busy(false);
                    window.set_map_assets_busy(false);
                    if map_job {
                        window.set_map_status("Задача карты прервалась.".into());
                    }
                    if map_assets {
                        window
                            .set_map_assets_status("Установка генератора карт прервалась.".into());
                    }
                    window
                        .set_local_status("Задача локальной модели неожиданно завершилась.".into());
                }
            }
        }
    }

    pub(crate) fn start_wiki_synthesis(&mut self, ui: &ArchiveWindow) -> Result<()> {
        let seed = self.wiki_draft_seed(ui)?;
        let api = self.preferences.connections.world_backend(ui.get_world_engine())?;
        let profile = self.preferences.local_model.clone();
        let projects = self.data_folder().join("projects");
        let folder = self.data_folder().to_path_buf();
        let refresh = ui.get_wiki_refresh_model();
        self.spawn_local(
            ui,
            Operation::Analysis,
            "Синтез статьи по проверенным фактам…",
            move |control, progress| {
                let archive = Archive::new(projects)?;
                let engine = crate::world_model::Engine::open(
                    api.as_ref(),
                    &profile,
                    control,
                    None,
                    0,
                )?;
                let settings = match &api {
                    Some((url, model, max_tokens)) => json!({
                        "backend": url.as_str(),
                        "model": model,
                        "max_tokens": max_tokens,
                    }),
                    None => {
                        let model = analysis_checkpoint::file_identity(&profile.model);
                        let server = analysis_checkpoint::file_identity(&profile.server);
                        json!({
                            "profile": &profile,
                            "model": model,
                            "server": server,
                        })
                    }
                };
                let cache = article_replay::open(&folder, &seed.project_id, &seed.record_id, &settings, refresh);
                match &engine {
                    crate::world_model::Engine::Api(client) if client.uses_responses() => {
                        let progress = std::sync::Mutex::new((0usize, progress));
                        let remote = |prompt: &str, payload: serde_json::Value| {
                            control.checkpoint()?;
                            {
                                let mut guard = progress.lock().map_err(|_| "Ошибка прогресса.")?;
                                guard.0 += 1;
                                let step = guard.0;
                                let hits = cache.as_ref().map_or(0, |cache| cache.hits());
                                let label = if hits == 0 {
                                    format!("Статья · шаг {step}…")
                                } else {
                                    format!("Статья · шаг {step} · из сохранённых {hits}")
                                };
                                (guard.1)(label);
                            }
                            let send = |payload: serde_json::Value| {
                                crate::world_model::send_article_remote(client, prompt, payload, control)
                            };
                            match cache.as_ref() {
                                Some(cache) => cache.complete(prompt, payload, send),
                                None => send(payload),
                            }
                        };
                        let mut requests = crate::world_model::article_requests::ArticleRequests::Remote(&remote);
                        finish_wiki_synthesis(&archive, seed, &mut requests, control)
                    }
                    _ => {
                        let mut step = 0usize;
                        let mut serial = |prompt: &str, payload: serde_json::Value| {
                            control.checkpoint()?;
                            step = step.saturating_add(1);
                            let current = step;
                            let hits = cache.as_ref().map_or(0, |cache| cache.hits());
                            let label = if hits == 0 {
                                format!("Статья · шаг {current}…")
                            } else {
                                format!("Статья · шаг {current} · из сохранённых {hits}")
                            };
                            progress(label);
                            let send = |payload: serde_json::Value| {
                                engine.send(prompt, serde_json::Value::String(payload.to_string()), control)
                            };
                            match cache.as_ref() {
                                Some(cache) => cache.complete(prompt, payload, send),
                                None => send(payload),
                            }
                        };
                        let mut requests = crate::world_model::article_requests::ArticleRequests::Serial(&mut serial);
                        finish_wiki_synthesis(&archive, seed, &mut requests, control)
                    }
                }
            },
        )?;
        ui.set_wiki_refresh_model(false);
        Ok(())
    }

    fn finish_wiki_reading_commit(
        &mut self,
        window: &ArchiveWindow,
        seed: &crate::world::WikiDraftSeed,
        prepared: crate::world::PreparedReading,
    ) -> Result<()> {
        let fresh = self.wiki_draft_seed(window)?;
        if window.get_page() != 8 || window.get_wiki_directory() || fresh != *seed {
            return Err("Черновик устарел".into());
        }
        crate::world::commit_reading(&self.archive, seed, prepared)?;
        self.library.draft = None;
        window.set_world_tab(0);
        self.world_refresh(window, None)?;
        window.set_local_status("Статья сохранена и показана читателю.".into());
        Ok(())
    }

    fn finish_wiki_reading_failure(
        &mut self,
        window: &ArchiveWindow,
        seed: &crate::world::WikiDraftSeed,
        proposal: ArticleProposal,
        citations: Vec<crate::world::WikiCitation>,
        warning: String,
    ) -> Result<()> {
        let fresh = self.wiki_draft_seed(window)?;
        if window.get_page() != 8 || window.get_wiki_directory() || fresh != *seed {
            return Err("Черновик устарел".into());
        }
        let has_previous = self.archive.wiki_article(&seed.project_id, &seed.record_id)?.is_some();
        if has_previous {
            let mut all = seed.citations.clone();
            all.extend(citations);
            self.library.draft = Some((seed.clone(), proposal, all));
            window.set_world_tab(8);
            self.world_refresh(window, None)?;
        } else {
            self.world_accept_draft(window, seed, proposal, citations)?;
        }
        window.set_local_status(warning.into());
        Ok(())
    }

    fn complete_local(&mut self, window: &ArchiveWindow, result: Outcome) -> Result<()> {
        match result {
            Outcome::Tested(message) => window.set_local_status(message.into()),
            Outcome::MapPrompt(project, prompt) => {
                self.show_map_prompt(window, &project, prompt);
                window.set_local_status("Промпт карты готов.".into());
            }
            Outcome::MapImage(project, result) => {
                self.show_generated_map(window, &project, result)?;
                window.set_local_status("Изображение карты готово.".into());
            }
            Outcome::MapWeights => {
                self.setup_map_renderer(window);
                window.set_map_assets_status("Все файлы модели проверены и готовы.".into());
            }
            Outcome::MapEngine(path, backend) => {
                let mut next = self.preferences.clone();
                next.map_renderer.engine = Some(path);
                next.map_renderer.backend = backend;
                self.persist(next)?;
                self.setup_map_renderer(window);
                window.set_map_assets_status("Движок карт подключён.".into());
            }
            Outcome::Revision(revision) => {
                self.finish_writing_revision(window, *revision);
                window.set_local_status("Правка готова к просмотру.".into());
            }
            Outcome::WikiDraft(seed, proposal, citations) => {
                self.world_accept_draft(window, &seed, proposal, citations)?;
                window.set_local_status("Черновик статьи готов к просмотру.".into());
            }
            Outcome::WikiReading(seed, prepared) => {
                self.finish_wiki_reading_commit(window, &seed, prepared)?;
            }
            Outcome::WikiReadingFailed(seed, proposal, citations, warning) => {
                self.finish_wiki_reading_failure(window, &seed, proposal, citations, warning)?;
            }
            Outcome::Assessed(assessment) => {
                let mut advice = LocalAdvice {
                    summary: assessment.summary.into(),
                    ..Default::default()
                };
                if let Some(recommended) = assessment.recommended {
                    advice.context_tokens = recommended.context as i32;
                    advice.cache_index = CACHE_TYPES
                        .iter()
                        .position(|cache| *cache == recommended.cache)
                        .unwrap_or_default() as i32;
                    advice.flags = recommended.flags.into();
                    advice.gpu = recommended.gpu;
                    advice.reserve_index = RESERVE_CHOICES
                        .iter()
                        .position(|reserve| *reserve == recommended.reserve)
                        .unwrap_or(2) as i32;
                }
                window.set_local_advice(advice);
                window.set_local_status("Оценка памяти завершена.".into());
            }
            Outcome::Engine(path, gpu) => {
                let mut config = window.get_local_config();
                config.server = path.to_string_lossy().as_ref().into();
                config.gpu = gpu;
                window.set_local_config(config);
                self.save_local_profile(window)?;
                window.set_local_status("Сборка llama.cpp установлена.".into());
            }
            Outcome::Model(path) => {
                let mut config = window.get_local_config();
                config.model = path.to_string_lossy().as_ref().into();
                window.set_local_config(config);
                self.save_local_profile(window)?;
                window.set_local_status("Модель GGUF загружена и проверена.".into());
            }
            Outcome::Comic(project, draft) => {
                if self.world.as_ref().is_none_or(|w| w.project.id != project) {
                    return Err("Проект изменился. Откройте комикс повторно.".into());
                }
                window.set_page(5);
                window.set_form(0);
                window.set_world_library(false);
                draft.show(window)?;
                self.comic = Some(draft);
            }
            Outcome::Draft(mut draft) => {
                let world = self.archive.world(&draft.project)?;
                draft.item.draft.match_project(&world);
                draft.item.excluded = proposal_rows(&draft.item.draft, &world).into_iter()
                    .filter(|item| item.key.starts_with("choice-")
                        || draft.item.draft.identity_choices.contains_key(item.key.as_str()))
                    .map(|item| item.key.to_string()).collect();
                self.archive.create_analysis_draft(&draft.project, &draft.item)?;
                let _ = AnalysisCheckpoint::clear(self.data_folder(), &draft.project);
                if self.world.as_ref().is_some_and(|world| world.project.id == draft.project) {
                    self.list_analysis_drafts(window, Some(&draft.item.id))?;
                    window.set_analysis_history(true);
                }
                window.set_local_status(
                    "Черновик готов. Проверьте цитаты и отметьте нужные предложения.".into(),
                );
            }
        }
        Ok(())
    }

    fn show_analysis_draft(&self, window: &ArchiveWindow) {
        let draft = self.world.as_ref().and_then(|world| {
            self.local_drafts
                .get(&world.project.id)
                .map(|draft| (world, draft))
        });
        let (rows, notes) = draft.map_or_else(
            || (Vec::new(), String::new()),
            |(world, draft)| {
                (
                    proposal_rows(&draft.item.draft, world)
                        .into_iter()
                        .map(|mut item| {
                            let key = item.key.as_str();
                            let saved = draft.item.saved.contains(key) || draft.item.resolved.contains_key(key);
                            let alternative_resolved = key.strip_prefix("choice-")
                                .and_then(|option| option.rsplit_once('-'))
                                .is_some_and(|(key, _)| draft.item.resolved.contains_key(key));
                            item.selectable &= !saved && !alternative_resolved;
                            item.checked = item.selectable && !draft.item.excluded.contains(key);
                            if saved {
                                item.category = crate::i18n::text("Сохранено").into();
                            }
                            item
                        })
                        .collect(),
                    draft
                        .item.draft
                        .notes
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                )
            },
        );
        window.set_analysis_has_draft(draft.is_some());
        window.set_analysis_detail(
            rows.first()
                .map_or_else(Default::default, |item| item.detail.clone()),
        );
        window.set_analysis_marked(rows.iter().filter(|item| item.checked).count() as i32);
        window.set_analysis_item_query("".into());
        window.set_analysis_item_texts(view::strings(rows.iter().map(|item| {
            format!("{} {} {}", item.title, item.category, item.detail)
        })));
        let has_rows = !rows.is_empty();
        window.set_analysis_items(view::rows(rows));
        window.set_analysis_notes(notes.into());
        window.set_analysis_row_index(if has_rows { 0 } else { -1 });
    }
}

#[cfg(test)]
mod manual_api_tests {
    use crate::settings::Connections;
    use std::num::NonZeroU32;

    #[test]
    fn external_analysis_requires_a_manually_configured_endpoint_and_model() {
        let mut net = Connections::default();
        assert!(net.world_backend(1).is_err());
        net.api_model = "  my-model  ".into();
        assert!(net.world_backend(1).is_err());
        for invalid in ["  ", "http://example.org/v1", "https://example.org/v1?token=x"] {
            net.api_url = invalid.into();
            assert!(net.world_backend(1).is_err());
        }
        net.api_url = "https://example.org/custom/v1".into();
        net.api_max_tokens = NonZeroU32::new(2048);
        let (url, model, tokens) = net.world_backend(1).unwrap().unwrap();
        assert_eq!(url.as_str(), net.api_url);
        assert_eq!(model, "my-model");
        assert_eq!(tokens, net.api_max_tokens);
        if !cfg!(target_os = "android") {
            assert!(net.world_backend(0).unwrap().is_none());
        }
        for unavailable in [-1, 2, 3, 99] {
            assert!(net.world_backend(unavailable).is_err());
        }
        net.api_model = " ".into();
        assert!(net.world_backend(1).is_err());
    }
}

fn remember_selection(history: &mut Vec<HashSet<String>>, snapshot: HashSet<String>) {
    if history.len() == 32 { history.remove(0); }
    history.push(snapshot);
}

fn evidence(items: &[Excerpt]) -> String {
    items
        .iter()
        .take(10)
        .map(|item| format!("§{} · «{}»", item.paragraph, item.quote))
        .collect::<Vec<_>>()
        .join("\n")
}

fn proposal_rows(draft: &AnalysisDraft, world: &World) -> Vec<AnalysisItem> {
    let names: HashMap<_, _> = draft
        .packet
        .records
        .iter()
        .map(|entry| (entry.key.as_str(), entry.title.as_str()))
        .chain(
            draft
                .packet
                .references
                .iter()
                .map(|entry| (entry.key.as_str(), entry.title.as_str())),
        )
        .collect();
    let item = |key: &str, title: &str, category: &str, detail: String| AnalysisItem {
        key: key.into(),
        title: title.into(),
        category: crate::i18n::text(category).into(),
        detail: if let Some(review) = draft.review.get(key) {
            format!("{detail}\n\n{review}").into()
        } else {
            detail.into()
        },
        checked: false,
        selectable: !draft.rejected.contains(key),
    };
    let cards = draft.packet.records.iter().map(|entry| {
        let mut fields = entry
            .properties
            .iter()
            .map(|(name, value)| format!("{name} — {value}"))
            .collect::<Vec<_>>();
        if let Some(year) = entry.year {
            fields.push(format!("Год — {year}"));
        }
        if let Some(chapter) = entry.chapter {
            fields.push(format!("Глава — {chapter}"));
        }
        if !entry.time_label.is_empty() {
            fields.push(entry.time_label.clone());
        }
        if let Some(relative) = &entry.relative {
            let anchor = names
                .get(relative.key.as_str())
                .copied()
                .unwrap_or("опорное событие");
            fields.push(format!(
                "Время — {} «{anchor}».",
                if relative.order == RelativeOrder::Before {
                    "до"
                } else {
                    "после"
                }
            ));
        }
        item(
            &entry.key,
            &entry.title,
            &crate::i18n::text(if draft.identity_choices.contains_key(&entry.key) {
                "Отдельная карточка"
            } else {
                entry.kind.label()
            }),
            [entry.summary.clone(), fields.join("\n"), evidence(&entry.evidence)]
                .into_iter().filter(|part| !part.trim().is_empty())
                .collect::<Vec<_>>().join("\n\n"),
        )
    });
    let references = draft.packet.references.iter().map(|entry| {
        item(
            &entry.key,
            &entry.title,
            "Карточка проекта",
            format!(
                "Карточка проекта. Отметьте её для сохранения связи.\n\n{}",
                evidence(std::slice::from_ref(&entry.evidence))
            ),
        )
    });
    let records_by_id: HashMap<_, _> = world
        .records
        .iter()
        .map(|record| (record.id.as_str(), record))
        .collect();
    let choices = draft.identity_choices.iter().flat_map(|(key, options)| {
        options.iter().enumerate().map(|(index, choice)| {
            let mention = names.get(key.as_str()).copied().unwrap_or(&choice.title);
            let details =
                records_by_id
                    .get(choice.record_id.as_str())
                    .map_or_else(String::new, |record| {
                        format!(
                            "{}\n{}\n{}\n",
                            crate::i18n::text(record.kind.label()),
                            record.aliases.join(", "),
                            record.summary,
                        )
                    });
            item(
                &AnalysisDraft::choice_key(key, index),
                &choice.title,
                "Уточнить совпадение",
                format!(
                    "«{mention}» · выберите совпадение или отдельную карточку.\n\n{details}\n{}",
                    evidence(std::slice::from_ref(&choice.evidence)),
                ),
            )
        })
    });
    let facts = draft.packet.facts.iter().map(|fact| {
        let subject = names
            .get(fact.record_key.as_str())
            .copied()
            .unwrap_or("Карточка");
        let instruction = if draft.identity_choices.contains_key(&fact.record_key) {
            "Уточните совпадение, отметив один вариант карточки."
        } else if draft
            .packet
            .references
            .iter()
            .any(|reference| reference.key == fact.record_key)
        {
            "Дополнение существующей карточки. Предыдущие значения сохраняются."
        } else {
            "Отметьте и карточку, к которой относится сведение."
        };
        let detail = format!(
            "{subject}\n{}\n\n{instruction}\n\n{}",
            view::claim_description(&fact.claim),
            evidence(&fact.claim.evidence)
        );
        item(
            &fact.key,
            &format!("{subject} · {}", fact.claim.field),
            "Сведение",
            detail,
        )
    });
    let links = draft
        .packet
        .relations
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let (from, to) = names
                .get(entry.from.as_str())
                .zip(names.get(entry.to.as_str()))?;
            let start = entry
                .start
                .as_deref()
                .and_then(|key| names.get(key))
                .copied()
                .unwrap_or("не указано");
            let until = entry
                .end
                .as_deref()
                .and_then(|key| names.get(key))
                .copied()
                .unwrap_or(if entry.end_unknown {
                    "не установлено"
                } else {
                    "связь продолжается"
                });
            Some(item(
                &AnalysisDraft::relation_key(index),
                &entry.label,
                "Связь",
                format!(
                    "{from} {} {to}\nНачало — {start}. Окончание — {until}.\n\n{}",
                    if entry.directed { "→" } else { "↔" },
                    format!(
                        "{}\n{}",
                        entry.period.as_ref().map(|t| t.label()).unwrap_or_default(),
                        evidence(std::slice::from_ref(&entry.evidence))
                    )
                ),
            ))
        });
    let tags = draft.packet.tags.iter().map(|tag| {
        let subject = names
            .get(tag.record_key.as_str())
            .copied()
            .unwrap_or("Карточка");
        item(
            &tag.key,
            &format!("{subject} · #{}", tag.name),
            "Тег",
            evidence(std::slice::from_ref(&tag.evidence)),
        )
    });
    cards
        .chain(references)
        .chain(choices)
        .chain(facts)
        .chain(links)
        .chain(tags)
        .collect()
}

pub fn vendor_help(page: i32) -> Result<()> {
    let url = match page {
        0 => "https://github.com/ggml-org/llama.cpp/releases/tag/b12864",
        1 => "https://www.nvidia.com/en-us/drivers/",
        2 => "https://www.amd.com/en/support/download/drivers.html",
        3 => "https://www.intel.com/content/www/us/en/download-center/home.html",
        4 => model_assets::GEMMA_E2B_DOWNLOAD,
        _ => return Ok(()),
    };
    open_help_url(url)
}

fn open_help_url(url: &str) -> Result<()> {
    std::process::Command::new(if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    })
    .arg(url)
    .spawn()?;
    Ok(())
}
