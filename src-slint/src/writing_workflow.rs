use crate::{
    manuscript_export,
    manuscript_format::{self, InlineStyle},
    settings::{self, Result, RevisionPrompt},
    view,
    writing_edit::{self, History},
    App, ArchiveWindow, Style, WritingAppearance, WritingDraft, WritingMarks, WritingOptions,
    WritingPrompt, WritingRow, WritingSelection,
};
use std::path::PathBuf;

pub(super) fn writing_prompt_text(prompt: &RevisionPrompt, system: bool) -> String {
    let value = if system { &prompt.system } else { &prompt.name };
    if settings::WritingPreferences::default()
        .prompts
        .iter()
        .any(|built_in| built_in.name == prompt.name && built_in.system == prompt.system)
    {
        crate::i18n::text(value)
    } else {
        value.clone()
    }
}
use regex::{NoExpand, RegexBuilder};
use slint::ComponentHandle;
use std::{
    fs,
    io::Read,
    ops::Range,
    time::{Duration, Instant},
};
use writer_archive_core::{
    ebooks,
    storage::catalog_key,
    writing::{DocumentContent, DocumentKind, WritingDocument, MAX_DOCUMENT_BYTES},
};

const MAX_EDIT_BYTES: usize = 32 * 1024;

pub struct CardFragment {
    pub project: String,
    pub title: String,
    pub body: String,
}

pub struct WritingRevision {
    pub project: String,
    pub document: String,
    pub expected_body: String,
    pub range: Range<usize>,
    pub visual: bool,
    pub selected: String,
    pub replacement: String,
}

#[derive(Default)]
pub struct WritingState {
    current: Option<WritingDocument>,
    text: String,
    history: History,
    typing: Vec<InlineStyle>,
    deadline: Option<Instant>,
    serial: i32,
    revision: Option<WritingRevision>,
    pub card: Option<CardFragment>,
}

fn draft_content(draft: WritingDraft) -> DocumentContent {
    DocumentContent {
        title: draft.title.into(),
        folder: draft.folder.into(),
        author: draft.author.into(),
        language: if draft.english { "en" } else { "ru" }.into(),
        body: draft.body.into(),
        kind: if draft.note {
            DocumentKind::Note
        } else {
            DocumentKind::Manuscript
        },
    }
}

impl App {
    fn open_writing_card(&mut self, window: &ArchiveWindow, fragment: CardFragment) -> Result<()> {
        self.begin(window, 2)?;
        let mut draft = window.get_draft();
        draft.title = fragment
            .body
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("Новая карточка")
            .trim()
            .chars()
            .take(74)
            .collect::<String>()
            .into();
        draft.description = fragment.body.chars().take(1000).collect::<String>().into();
        window.set_draft(draft);
        self.writing.card = Some(fragment);
        Ok(())
    }

    fn writing_project(&self) -> Result<&str> {
        self.world
            .as_ref()
            .map(|world| world.project.id.as_str())
            .ok_or_else(|| "Откройте проект.".into())
    }

    pub fn reset_writing(&mut self, window: &ArchiveWindow) {
        self.writing = WritingState::default();
        window.set_writing_filter(0);
        window.set_writing_query("".into());
        self.show_writing_document(window, None);
        window.set_writing_documents(view::rows(Vec::new()));
    }

    pub fn open_writing(&mut self, window: &ArchiveWindow) -> Result<()> {
        let project = self.writing_project()?;
        if self.writing.current.is_none() {
            let latest = self
                .archive
                .writing_documents(project, "")?
                .into_iter()
                .find(|doc| !doc.archived);
            if let Some(latest) = latest {
                let doc = self.archive.writing_document(project, &latest.id)?;
                self.show_writing_document(window, Some(doc));
            }
        }
        self.list_writing(window)?;
        window.set_form(0);
        window.set_page(6);
        Ok(())
    }

    pub fn list_writing(&self, window: &ArchiveWindow) -> Result<()> {
        let project = self.writing_project()?;
        let query = window.get_writing_query();
        let filter = window.get_writing_filter();
        let rows = self
            .archive
            .writing_documents(project, &query)?
            .into_iter()
            .filter(|row| match filter {
                3 => row.archived,
                2 => !row.archived && row.kind == DocumentKind::Note,
                1 => !row.archived && row.kind == DocumentKind::Manuscript,
                _ => !row.archived,
            })
            .map(|row| {
                let detail = if row.folder.is_empty() {
                    crate::i18n::text(row.kind.label()).into()
                } else {
                    format!("{} · {}", row.folder, crate::i18n::text(row.kind.label()))
                };
                WritingRow {
                    key: row.id.into(),
                    title: row.title.into(),
                    detail: detail.into(),
                }
            })
            .collect();
        window.set_writing_documents(view::rows(rows));
        Ok(())
    }

    fn show_writing_document(&mut self, window: &ArchiveWindow, doc: Option<WritingDocument>) {
        let draft = doc
            .as_ref()
            .map_or_else(WritingDraft::default, |doc| WritingDraft {
                key: doc.info.id.as_str().into(),
                title: doc.info.title.as_str().into(),
                folder: doc.info.folder.as_str().into(),
                author: doc.info.author.as_str().into(),
                body: doc.body.as_str().into(),
                note: doc.info.kind == DocumentKind::Note,
                archived: doc.info.archived,
                english: doc.info.language == "en",
            });
        if draft.body.contains("data-wa-")
            && crate::manuscript_projection::Projection::new(&draft.body)
                .spans
                .iter()
                .any(|span| {
                    !span.style.paragraph.font.is_empty()
                        || span
                            .style
                            .font
                            .as_ref()
                            .is_some_and(|font| !font.is_empty())
                })
        {
            for (id, _) in &self.font_options {
                let _ = self.fonts.family(id);
            }
        }
        self.writing.text = draft.body.to_string();
        self.writing.current = doc;
        self.writing.history = History::default();
        self.clear_typing_format(window);
        self.writing.deadline = None;
        window.set_writing_show_preview(false);
        window.set_writing_preview(view::rows(Vec::new()));
        window.set_writing_draft(draft);
        self.set_writing_selection(window, 0..0);
        self.refresh_writing_stats(window);
        self.show_writing_revision(window);
        window.set_writing_status(
            if self
                .writing
                .current
                .as_ref()
                .is_some_and(|doc| doc.info.archived)
            {
                "Документ в архиве".into()
            } else {
                "".into()
            },
        );
    }

    pub fn select_writing(&mut self, window: &ArchiveWindow, id: &str) -> Result<()> {
        if self
            .writing
            .current
            .as_ref()
            .is_some_and(|doc| doc.info.id == id)
        {
            return Ok(());
        }
        self.flush_writing(window)?;
        let doc = self.archive.writing_document(self.writing_project()?, id)?;
        self.show_writing_document(window, Some(doc));
        Ok(())
    }

    fn create_writing(&mut self, window: &ArchiveWindow, content: DocumentContent) -> Result<()> {
        self.flush_writing(window)?;
        self.add_writing_document(window, content)
    }

    fn add_writing_document(
        &mut self,
        window: &ArchiveWindow,
        content: DocumentContent,
    ) -> Result<()> {
        let doc = self
            .archive
            .create_writing_document(self.writing_project()?, content)?;
        window.set_writing_filter(0);
        window.set_writing_query("".into());
        self.show_writing_document(window, Some(doc));
        self.list_writing(window)
    }

    pub fn new_writing(&mut self, window: &ArchiveWindow, note: bool) -> Result<()> {
        let kind = if note {
            DocumentKind::Note
        } else {
            DocumentKind::Manuscript
        };
        self.create_writing(
            window,
            DocumentContent {
                title: crate::i18n::text(if note {
                    "Новая заметка"
                } else {
                    "Новая рукопись"
                }),
                kind,
                ..Default::default()
            },
        )
    }

    pub fn import_writing(&mut self, window: &ArchiveWindow) -> Result<()> {
        crate::files::pick_file(self, window, &crate::i18n::text("Текст или книга"), &["txt", "md", "epub", "fb2", "fbz"], |app, window, path| {
            app.import_writing_file(window, path)
        })
    }

    fn import_writing_file(&mut self, window: &ArchiveWindow, path: PathBuf) -> Result<()> {
        let mut bytes = Vec::new();
        fs::File::open(&path)?
            .take(ebooks::MAX_BOOK_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > ebooks::MAX_BOOK_BYTES {
            return Err("Файл превышает 64 МиБ.".into());
        }
        let extension = path
            .extension()
            .and_then(|part| part.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let title = path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("Импортированный текст");
        let (title, body) = match extension.as_str() {
            "txt" | "md" => (
                title.into(),
                String::from_utf8(bytes)?
                    .trim_start_matches('\u{FEFF}')
                    .to_owned(),
            ),
            "epub" | "fb2" | "fbz" => {
                let book = ebooks::parse(
                    if extension == "fbz" {
                        "fb2-zip"
                    } else {
                        &extension
                    },
                    &bytes,
                )?;
                (
                    if book.title.trim().is_empty() {
                        title.into()
                    } else {
                        book.title
                    },
                    book.body,
                )
            }
            _ => return Err("Выберите TXT, Markdown, EPUB или FB2.".into()),
        };
        self.create_writing(
            window,
            DocumentContent {
                title: title.chars().take(150).collect(),
                body,
                ..Default::default()
            },
        )
    }

    pub fn duplicate_writing(&mut self, window: &ArchiveWindow) -> Result<()> {
        if self.writing.current.is_none() {
            return Err("Откройте документ.".into());
        }
        let failed_save = self.flush_writing(window).is_err();
        let mut content = draft_content(window.get_writing_draft());
        content.title = format!(
            "{} — копия",
            content.title.trim().chars().take(140).collect::<String>()
        );
        self.add_writing_document(window, content)?;
        if failed_save {
            window.set_writing_status("Текущий текст сохранён в копии.".into());
        }
        Ok(())
    }

    pub fn archive_writing(&mut self, window: &ArchiveWindow) -> Result<()> {
        self.flush_writing(window)?;
        let current = &self
            .writing
            .current
            .as_ref()
            .ok_or("Откройте документ.")?
            .info;
        let archived = !current.archived;
        let doc = self.archive.archive_writing_document(
            self.writing_project()?,
            &current.id,
            current.revision,
            archived,
        )?;
        self.show_writing_document(window, Some(doc));
        window.set_writing_filter(if archived { 3 } else { 0 });
        self.list_writing(window)
    }

    pub fn delete_writing(&mut self, window: &ArchiveWindow, id: &str) -> Result<()> {
        let doc = self
            .writing
            .current
            .as_ref()
            .filter(|doc| doc.info.id == id)
            .ok_or("Откройте документ.")?;
        self.archive
            .delete_writing_document(self.writing_project()?, id, doc.info.revision)?;
        if self
            .writing
            .revision
            .as_ref()
            .is_some_and(|revision| revision.document == id)
        {
            self.writing.revision = None;
        }
        self.show_writing_document(window, None);
        self.list_writing(window)?;
        window.set_writing_status("Документ удалён.".into());
        Ok(())
    }

    pub fn export_writing(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        // The current buffer remains exportable if a newer revision was saved by another instance.
        let mut doc = self.writing.current.clone().ok_or("Откройте документ.")?;
        let mut content = draft_content(window.get_writing_draft());
        content.normalize()?;
        doc.info.title = content.title;
        doc.info.author = content.author;
        doc.info.language = content.language;
        doc.body = content.body;
        let extension = *manuscript_export::FORMATS
            .get(index as usize)
            .ok_or("Выберите формат экспорта.")?;
        let name: String = doc
            .info
            .title
            .chars()
            .map(|c| {
                if c.is_control()
                    || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let folder = self.preferences.export.folder.clone();
        crate::files::save_file(self, window, &extension.to_uppercase(), &format!("{name}.{extension}"), folder.as_deref(), extension, move |_app, window, path| {
            if !path
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.eq_ignore_ascii_case(extension))
            {
                return Err(format!("Для этого экспорта используйте расширение .{extension}.").into());
            }
            manuscript_export::save(path, extension, &doc)?;
            window.set_writing_status(format!("Экспортировано в {}", extension.to_uppercase()).into());
            Ok(())
        })
    }

    pub fn flush_writing(&mut self, window: &ArchiveWindow) -> Result<()> {
        let Some(current) = &self.writing.current else {
            return Ok(());
        };
        let draft = window.get_writing_draft();
        if draft.key != current.info.id.as_str() || current.info.archived {
            return Ok(());
        }
        let mut content = draft_content(draft);
        content.normalize()?;
        self.writing.deadline = None;
        if current.content() == content {
            window.set_writing_status("Сохранено".into());
            return Ok(());
        }
        let saved = self.archive.update_writing_document(
            self.writing_project()?,
            &current.info.id,
            current.info.revision,
            content,
        )?;
        self.writing.current = Some(saved);
        window.set_writing_status("Сохранено".into());
        self.list_writing(window)
    }

    pub fn poll_writing(&mut self, window: &ArchiveWindow) {
        if self
            .writing
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.writing.deadline = None;
            if let Err(error) = self.flush_writing(window) {
                window.set_writing_status(error.to_string().into());
                window.set_status(error.to_string().into());
            }
        }
    }

    pub fn change_writing(&mut self, window: &ArchiveWindow, body_changed: bool) -> Result<()> {
        if self
            .writing
            .current
            .as_ref()
            .is_none_or(|doc| doc.info.archived)
        {
            return Ok(());
        }
        if body_changed {
            let text = window.get_writing_draft().body.to_string();
            self.writing.history.record(&self.writing.text, &text);
            self.writing.text = text;
            self.refresh_writing_stats(window);
        }
        self.dirty_writing(window);
        Ok(())
    }

    fn dirty_writing(&mut self, window: &ArchiveWindow) {
        self.writing.deadline = Some(Instant::now() + Duration::from_millis(650));
        window.set_writing_status("Есть изменения".into());
    }

    fn refresh_writing_stats(&self, window: &ArchiveWindow) {
        let text = crate::manuscript_projection::Projection::new(&self.writing.text).text;
        let words = text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .count();
        window.set_writing_statistics(
            format!("Слов {words} · символов {}", text.chars().count()).into(),
        );
        window.set_writing_can_undo(self.writing.history.can_undo());
        window.set_writing_can_redo(self.writing.history.can_redo());
    }

    pub fn preview_writing(&mut self, window: &ArchiveWindow) -> Result<()> {
        let rows = manuscript_format::preview(&window.get_writing_draft().body);
        if rows.iter().any(|row| !row.font.is_empty()) {
            for (id, _) in &self.font_options {
                let _ = self.fonts.family(id);
            }
        }
        window.set_writing_preview(view::rows(rows));
        Ok(())
    }

    pub fn format_writing_font(
        &mut self,
        window: &ArchiveWindow,
        index: i32,
        anchor: i32,
        caret: i32,
        visual: bool,
    ) -> Result<()> {
        let (id, _) = self
            .font_options
            .get(index as usize)
            .ok_or("Выберите гарнитуру.")?;
        let family = self.fonts.family(id)?;
        if visual {
            self.command_visual_writing(window, &format!("font:{family}"), anchor, caret)
        } else {
            self.command_writing(window, &format!("font:{family}"), anchor, caret)
        }
    }

    fn set_writing_selection(&mut self, window: &ArchiveWindow, selection: Range<usize>) {
        self.writing.serial = self.writing.serial.wrapping_add(1);
        window.set_writing_selection(WritingSelection {
            start: selection.start as i32,
            end: selection.end as i32,
            serial: self.writing.serial,
        });
    }

    fn clear_typing_format(&mut self, window: &ArchiveWindow) {
        self.writing.typing.clear();
        window.set_writing_typing_marks(WritingMarks::default());
    }

    fn set_typing_format(&mut self, window: &ArchiveWindow, change: InlineStyle) {
        self.writing
            .typing
            .retain(|existing| std::mem::discriminant(existing) != std::mem::discriminant(&change));
        let mut marks = window.get_writing_typing_marks();
        let flag = |on| if on { 1 } else { -1 };
        match &change {
            InlineStyle::Bold(on) => marks.bold = flag(*on),
            InlineStyle::Italic(on) => marks.italic = flag(*on),
            InlineStyle::Underline(on) => marks.underline = flag(*on),
            InlineStyle::Strike(on) => marks.strike = flag(*on),
            _ => {}
        }
        self.writing.typing.push(change);
        window.set_writing_typing_marks(marks);
    }

    fn replace_writing_body(
        &mut self,
        window: &ArchiveWindow,
        body: String,
        selection: Range<usize>,
        record: bool,
    ) {
        if record {
            self.writing.history.record(&self.writing.text, &body);
        }
        self.writing.text = body;
        let mut draft = window.get_writing_draft();
        draft.body = self.writing.text.as_str().into();
        window.set_writing_draft(draft);
        self.set_writing_selection(window, selection);
        self.refresh_writing_stats(window);
        self.dirty_writing(window);
    }

    pub fn command_writing(
        &mut self,
        window: &ArchiveWindow,
        action: &str,
        anchor: i32,
        caret: i32,
    ) -> Result<()> {
        let body = window.get_writing_draft().body;
        self.command_writing_at(
            window,
            action,
            writing_edit::selection(&body, anchor, caret),
            None,
        )
    }

    pub fn edit_visual_writing(
        &mut self,
        window: &ArchiveWindow,
        plain: &str,
        anchor: i32,
        caret: i32,
    ) -> Result<()> {
        use crate::manuscript_projection::Projection;
        let draft = window.get_writing_draft();
        if draft.archived || draft.key.is_empty() {
            return Ok(());
        }
        let projection = Projection::new(&draft.body);
        let before = projection.text.as_str();
        if plain == before {
            return Ok(());
        }
        let (old, new) = crate::manuscript_projection::edit_ranges(before, plain, caret);
        let mut body = projection.replace(&draft.body, old, &plain[new.clone()]);
        if !self.writing.typing.is_empty() && !new.is_empty() {
            let inserted = Projection::new(&body);
            if inserted.text == plain {
                body = inserted.apply_styles(&body, new, &self.writing.typing);
            }
        }
        let selection =
            Projection::new(&body).raw_range(writing_edit::selection(plain, anchor, caret));
        self.replace_writing_body(window, body, selection, true);
        Ok(())
    }

    pub fn command_visual_writing(
        &mut self,
        window: &ArchiveWindow,
        action: &str,
        anchor: i32,
        caret: i32,
    ) -> Result<()> {
        use crate::manuscript_projection::Projection;
        let draft = window.get_writing_draft();
        if draft.key.is_empty() {
            return Err("Откройте документ.".into());
        }
        let projection = Projection::new(&draft.body);
        let visible = writing_edit::selection(&projection.text, anchor, caret);
        if !draft.archived {
            if visible.is_empty() {
                let mut style = projection.style_at(visible.start);
                for change in &self.writing.typing {
                    change.apply(&mut style);
                }
                if let Some(change) = InlineStyle::from_action(action, |flag| flag(&style)) {
                    self.set_typing_format(window, change);
                    return Ok(());
                }
            }
            if let Some(body) = projection.format(&draft.body, visible.clone(), action) {
                self.clear_typing_format(window);
                let selection = Projection::new(&body).raw_range(visible);
                self.replace_writing_body(window, body, selection, true);
                return Ok(());
            }
        }
        self.command_writing_at(
            window,
            action,
            projection.raw_range(visible.clone()),
            Some((&projection.text[visible.clone()], visible)),
        )
    }

    fn command_writing_at(
        &mut self,
        window: &ArchiveWindow,
        action: &str,
        range: Range<usize>,
        visible: Option<(&str, Range<usize>)>,
    ) -> Result<()> {
        let draft = window.get_writing_draft();
        if draft.key.is_empty() {
            return Err("Откройте документ.".into());
        }
        let mut text = draft.body.to_string();
        match action {
            "card" | "analyze" | "analyze-api" | "revise" => {
                let raw = visible
                    .as_ref()
                    .map_or(&text[range.clone()], |(selected, _)| *selected)
                    .to_owned();
                if raw.trim().is_empty() {
                    return Err("Выделите фрагмент текста.".into());
                }
                let title = format!(
                    "{} · фрагмент",
                    draft.title.trim().chars().take(150).collect::<String>()
                );
                match action {
                    "card" => {
                        let body = if visible.is_some() {
                            raw
                        } else {
                            manuscript_format::plain(&raw)
                        };
                        if body.trim().is_empty() {
                            return Err("В выделении нет текста.".into());
                        }
                        self.flush_writing(window)?;
                        self.open_writing_card(
                            window,
                            CardFragment {
                                project: self.writing_project()?.into(),
                                title,
                                body,
                            },
                        )?;
                    }
                    "analyze" | "analyze-api" => {
                        if !self.preferences.writing.allow_analyze {
                            return Err("Включите анализ выделения в настройках редактора.".into());
                        }
                        let body = if visible.is_some() {
                            raw
                        } else {
                            manuscript_format::plain(&raw)
                        };
                        self.flush_writing(window)?;
                        self.start_writing_analysis(
                            window,
                            title,
                            body,
                            draft.english,
                            action == "analyze-api",
                        )?;
                    }
                    _ => {
                        if draft.archived || !self.preferences.writing.allow_revise {
                            return Err("Включите редактуру выделения для открытого документа в настройках редактора.".into());
                        }
                        if raw.len() > MAX_EDIT_BYTES {
                            return Err("Выделите фрагмент объёмом до 32 КиБ.".into());
                        }
                        let preset = self
                            .preferences
                            .writing
                            .prompts
                            .get(window.get_writing_editor_prompt_index() as usize)
                            .ok_or("Выберите промпт редактуры.")?;
                        let instruction = writing_prompt_text(preset, true);
                        let request = WritingRevision {
                            project: self.writing_project()?.into(),
                            document: draft.key.into(),
                            expected_body: text,
                            visual: visible.is_some(),
                            range: visible.map_or(range, |(_, range)| range),
                            selected: raw,
                            replacement: String::new(),
                        };
                        self.start_writing_revision(window, request, instruction)?;
                    }
                }
            }
            _ if draft.archived => {
                return Err("Восстановите документ из архива, чтобы редактировать текст.".into())
            }
            "undo" | "redo" => {
                self.clear_typing_format(window);
                let selection = if action == "undo" {
                    self.writing.history.undo(&mut text)
                } else {
                    self.writing.history.redo(&mut text)
                };
                if let Some(selection) = selection {
                    self.replace_writing_body(window, text, selection, false);
                }
            }
            _ => {
                let selection = writing_edit::format(&mut text, range, action)
                    .ok_or("Команда форматирования неизвестна.")?;
                self.replace_writing_body(window, text, selection, true);
            }
        }
        Ok(())
    }

    pub fn search_writing(
        &mut self,
        window: &ArchiveWindow,
        action: i32,
        needle: &str,
        replacement: &str,
        match_case: bool,
        anchor: i32,
        caret: i32,
        visual: bool,
    ) -> Result<()> {
        if needle.is_empty() || needle.len() > 4096 {
            return Err("Введите запрос длиной до 4096 байт.".into());
        }
        let draft = window.get_writing_draft();
        if draft.archived && action > 0 {
            return Err("Восстановите документ для замены.".into());
        }
        let mut body = draft.body.to_string();
        use crate::manuscript_projection::Projection;
        let projection = visual.then(|| Projection::new(&body));
        let text = projection
            .as_ref()
            .map_or(body.as_str(), |projection| projection.text.as_str());
        let re = RegexBuilder::new(&regex::escape(needle))
            .case_insensitive(!match_case)
            .build()?;
        let current = writing_edit::selection(text, anchor, caret);
        let next = |body: &str, offset| {
            re.find_at(body, offset)
                .or_else(|| re.find(body))
                .map(|hit| hit.range())
        };
        if action == 2 {
            let (count, removed) = re
                .find_iter(text)
                .fold((0usize, 0usize), |(count, removed), hit| {
                    (count + 1, removed + hit.len())
                });
            if count > 0 {
                if body.len() - removed
                    + count
                        .saturating_mul(replacement.len())
                        .min(usize::MAX - body.len())
                    > MAX_DOCUMENT_BYTES
                {
                    return Err("После замены текст превысит 8 МиБ.".into());
                }
                let new = if let Some(projection) = &projection {
                    let ranges = re
                        .find_iter(text)
                        .map(|hit| hit.range())
                        .collect::<Vec<_>>();
                    projection.replace_ranges(&body, &ranges, replacement)
                } else {
                    re.replace_all(&body, NoExpand(replacement)).into_owned()
                };
                self.replace_writing_body(window, new, 0..0, true);
            }
            window.set_writing_status(format!("Заменено совпадений · {count}").into());
        } else if action == 1
            && !current.is_empty()
            && re
                .find(&text[current.clone()])
                .is_some_and(|hit| hit.range() == (0..current.len()))
        {
            let caret = current.start + replacement.len();
            let selection = if let Some(projection) = projection {
                body = projection.replace(&body, current, replacement);
                let updated = Projection::new(&body);
                let caret = caret.min(updated.text.len());
                updated.raw_range(next(&updated.text, caret).unwrap_or(caret..caret))
            } else {
                body.replace_range(current, replacement);
                next(&body, caret).unwrap_or(caret..caret)
            };
            self.replace_writing_body(window, body, selection, true);
        } else if let Some(selection) = next(text, current.end) {
            let selection = projection.as_ref().map_or_else(
                || selection.clone(),
                |projection| projection.raw_range(selection.clone()),
            );
            self.set_writing_selection(window, selection);
            window.set_writing_status("Совпадение выделено".into());
        } else {
            window.set_writing_status("Совпадений нет".into());
        }
        Ok(())
    }

    pub fn finish_writing_revision(&mut self, window: &ArchiveWindow, proposal: WritingRevision) {
        self.writing.revision = Some(proposal);
        self.show_writing_revision(window);
    }

    fn show_writing_revision(&self, window: &ArchiveWindow) {
        let draft = window.get_writing_draft();
        let active = self.writing.revision.as_ref().filter(|revision| {
            draft.key.as_str() == revision.document
                && self.writing_project().ok() == Some(revision.project.as_str())
        });
        window.set_writing_has_proposal(active.is_some());
        window.set_writing_original(active.map_or("", |revision| &revision.selected).into());
        window.set_writing_proposal(active.map_or("", |revision| &revision.replacement).into());
    }

    pub fn apply_writing_revision(&mut self, window: &ArchiveWindow) -> Result<()> {
        let proposal = self
            .writing
            .revision
            .as_ref()
            .ok_or("Предложенной правки нет.")?;
        let draft = window.get_writing_draft();
        if draft.archived
            || draft.key.as_str() != proposal.document
            || self.writing_project()? != proposal.project
            || draft.body.as_str() != proposal.expected_body
        {
            return Err("Текст изменился после запроса. Для применения выделите фрагмент и запустите правку заново.".into());
        }
        let replacement = window.get_writing_proposal();
        let target = proposal.range.clone();
        let mut body = draft.body.to_string();
        let selection = target.start..target.start + replacement.len();
        let selection = if proposal.visual {
            use crate::manuscript_projection::Projection;
            body = Projection::new(&body).replace(&body, target, &replacement);
            Projection::new(&body).raw_range(selection)
        } else {
            body.replace_range(target, &replacement);
            selection
        };
        self.replace_writing_body(window, body, selection, true);
        self.discard_writing_revision(window);
        Ok(())
    }

    pub fn discard_writing_revision(&mut self, window: &ArchiveWindow) {
        self.writing.revision = None;
        self.show_writing_revision(window);
    }

    pub fn setup_writing(&mut self, window: &ArchiveWindow) {
        let prefs = &self.preferences.writing;
        let index = self
            .font_options
            .iter()
            .position(|(id, _)| id == &prefs.font)
            .unwrap_or(0);
        window.set_writing_options(WritingOptions {
            font_index: index as i32,
            size: prefs.size,
            spacing: prefs.spacing,
            width: prefs.page_width,
            margin: prefs.page_margin,
            fit_width: prefs.fit_page,
            paper: prefs.paper.as_str().into(),
            ink: prefs.ink.as_str().into(),
            wrap: prefs.wrap,
            allow_revise: prefs.allow_revise,
            allow_analyze: prefs.allow_analyze,
            show_markup: prefs.show_markup,
        });
        window.set_writing_allow_revise(prefs.allow_revise);
        window.set_writing_allow_analyze(prefs.allow_analyze);
        self.show_writing_appearance(window);
        self.show_writing_prompts(window);
    }

    pub fn show_writing_appearance(&mut self, window: &ArchiveWindow) {
        let prefs = &self.preferences.writing;
        let palette = self.appearance.palette();
        let font = if prefs.font.is_empty() {
            let style = window.global::<Style>();
            let family = style.get_reading_font();
            if family.is_empty() && (style.get_cabinet() || style.get_atlas()) {
                "Georgia".into()
            } else {
                family
            }
        } else {
            self.fonts.family(&prefs.font).unwrap_or_default().into()
        };
        window.set_writing_appearance(WritingAppearance {
            font,
            size: prefs.size,
            spacing: prefs.spacing,
            width: prefs.page_width,
            margin: prefs.page_margin,
            fit_width: prefs.fit_page,
            wrap: prefs.wrap,
            paper: view::color(if prefs.paper.is_empty() {
                palette[1]
            } else {
                &prefs.paper
            }),
            ink: view::color(if prefs.ink.is_empty() {
                palette[3]
            } else {
                &prefs.ink
            }),
        });
    }

    pub fn show_writing_prompts(&self, window: &ArchiveWindow) {
        let prompts = &self.preferences.writing.prompts;
        let editor_index = window.get_writing_editor_prompt_index();
        window.set_writing_prompts(view::strings(
            prompts
                .iter()
                .map(|prompt| writing_prompt_text(prompt, false)),
        ));
        window.set_writing_editor_prompt_index(if prompts.is_empty() {
            -1
        } else {
            editor_index.clamp(0, prompts.len() as i32 - 1)
        });
    }

    pub fn save_writing_options(&mut self, window: &ArchiveWindow) -> Result<()> {
        let options = window.get_writing_options();
        for colour in [&options.paper, &options.ink] {
            if !colour.trim().is_empty() && !settings::valid_colour(colour.trim()) {
                return Err("Введите цвет в формате #RRGGBB или оставьте поле пустым.".into());
            }
        }
        let mut next = self.preferences.clone();
        let prefs = &mut next.writing;
        prefs.font = self
            .font_options
            .get(options.font_index as usize)
            .map(|(id, _)| id.clone())
            .unwrap_or_default();
        if !prefs.font.is_empty() {
            self.fonts.family(&prefs.font)?;
        }
        prefs.size = options.size;
        prefs.spacing = options.spacing;
        prefs.page_width = options.width;
        prefs.page_margin = options.margin;
        prefs.fit_page = options.fit_width;
        prefs.show_markup = options.show_markup;
        prefs.wrap = options.wrap;
        prefs.paper = options.paper.trim().to_ascii_uppercase();
        prefs.ink = options.ink.trim().to_ascii_uppercase();
        prefs.allow_revise = options.allow_revise;
        prefs.allow_analyze = options.allow_analyze;
        prefs.normalize();
        self.persist(next)?;
        self.setup_writing(window);
        Ok(())
    }

    pub fn load_writing_prompt(&self, window: &ArchiveWindow, index: i32) {
        let prompt = self.preferences.writing.prompts.get(index as usize);
        window.set_writing_settings_prompt_index(if prompt.is_some() { index } else { -1 });
        window.set_writing_prompt(prompt.map_or_else(WritingPrompt::default, |prompt| {
            WritingPrompt {
                name: writing_prompt_text(prompt, false).into(),
                system: writing_prompt_text(prompt, true).into(),
            }
        }));
    }

    pub fn save_writing_prompt(&mut self, window: &ArchiveWindow) -> Result<()> {
        let form = window.get_writing_prompt();
        let name = form.name.trim();
        let system = form.system.trim();
        if name.is_empty()
            || name.chars().count() > 100
            || system.is_empty()
            || system.chars().count() > 16_000
        {
            return Err("Введите название до 100 символов и инструкцию до 16 000 символов.".into());
        }
        let mut next = self.preferences.clone();
        let prompts = &mut next.writing.prompts;
        let index = usize::try_from(window.get_writing_settings_prompt_index())
            .ok()
            .filter(|index| *index < prompts.len())
            .unwrap_or(prompts.len());
        if prompts
            .iter()
            .enumerate()
            .any(|(i, entry)| i != index && catalog_key(&entry.name) == catalog_key(name))
        {
            return Err("Промпт с таким названием уже есть.".into());
        }
        let entry = RevisionPrompt {
            name: name.into(),
            system: system.into(),
        };
        if index == prompts.len() {
            prompts.push(entry);
        } else {
            prompts[index] = entry;
        }
        self.persist(next)?;
        self.show_writing_prompts(window);
        self.load_writing_prompt(window, index as i32);
        Ok(())
    }

    pub fn remove_writing_prompt(&mut self, window: &ArchiveWindow) -> Result<()> {
        let mut next = self.preferences.clone();
        let index = window.get_writing_settings_prompt_index() as usize;
        if index >= next.writing.prompts.len() {
            return Err("Выберите промпт.".into());
        }
        next.writing.prompts.remove(index);
        self.persist(next)?;
        self.show_writing_prompts(window);
        self.load_writing_prompt(window, -1);
        Ok(())
    }
}
