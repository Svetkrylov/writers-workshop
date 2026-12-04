use crate::{
    diagnostics::{Measurement, Operation, Outcome},
    settings::{ExportOptions, ProjectGraphView, Result},
    timeline, view, App, ArchiveWindow,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};
use writer_archive_core::{
    model::{Kind, World},
    storage::Archive,
    transfer::ImportedProject,
};

const PACKAGE_EXTENSION: &str = "writerproj";

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct ProjectView {
    graph: ProjectGraphView,
    timeline: Option<timeline::Period>,
}

pub(crate) enum Transfer {
    Exported(PathBuf),
    Imported(ImportedProject),
}

pub(crate) struct Job {
    result: Receiver<std::result::Result<Transfer, String>>,
    measurement: Option<Measurement>,
}

impl App {
    pub(crate) fn import_project(&mut self, window: &ArchiveWindow) -> Result<()> {
        self.ensure_transfer_idle()?;
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(
                crate::i18n::text("Файлы проектов"),
                &[PACKAGE_EXTENSION, "json", "sqlite3", "sqlite", "db"],
            )
            .pick_file()
        {
            self.import_project_from(window, path)?;
        }
        Ok(())
    }

    fn import_project_from(&mut self, window: &ArchiveWindow, path: PathBuf) -> Result<()> {
        self.ensure_transfer_idle()?;
        self.flush_writing(window)?;
        let archive = self.archive.clone();
        self.start_transfer(
            window,
            Operation::ImportProject,
            "Импорт проекта…",
            move || Ok(Transfer::Imported(archive.import_project(&path)?)),
        )
    }

    pub(crate) fn export_project(&mut self, window: &ArchiveWindow) -> Result<()> {
        self.ensure_transfer_idle()?;
        let project = &self.world.as_ref().ok_or("Откройте проект.")?.project;
        let options = &self.preferences.export;
        let (extension, label) = match (options.report, options.markdown) {
            (true, true) => ("md", "Отчёт Markdown"),
            (true, false) => ("json", "Каталог JSON"),
            (false, _) => (PACKAGE_EXTENSION, "Архив проекта"),
        };
        let title: String = project
            .name
            .chars()
            .take(80)
            .map(|character| {
                if character.is_alphanumeric() || matches!(character, ' ' | '-' | '_') {
                    character
                } else {
                    '-'
                }
            })
            .collect();
        let mut dialog = rfd::FileDialog::new()
            .set_file_name(format!("{title} — project.{extension}"))
            .add_filter(crate::i18n::text(label), &[extension]);
        if let Some(folder) = &options.folder {
            dialog = dialog.set_directory(folder);
        }
        if let Some(mut path) = dialog.save_file() {
            if !path
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.eq_ignore_ascii_case(extension))
            {
                let mut filename = path.into_os_string();
                filename.push(format!(".{extension}"));
                path = PathBuf::from(filename);
            }
            self.export_project_to(window, path)?;
        }
        Ok(())
    }

    fn export_project_to(&mut self, window: &ArchiveWindow, path: PathBuf) -> Result<()> {
        self.ensure_transfer_idle()?;
        self.flush_writing(window)?;
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let id = world.project.id.clone();
        let archive = self.archive.clone();
        let options = self.preferences.export.clone();
        let report_world = options.report.then(|| world.clone());
        let project_view = if options.report {
            serde_json::Value::Null
        } else {
            serde_json::to_value(ProjectView {
                graph: self.preferences.graph.project_view(&id),
                timeline: self.preferences.timeline_periods.get(&id).cloned(),
            })?
        };
        self.start_transfer(
            window,
            Operation::ExportProject,
            "Экспорт проекта…",
            move || {
                if let Some(world) = report_world {
                    save(&path, &options, &world, &archive)?;
                } else {
                    archive.export_package(&id, &path, project_view)?;
                }
                Ok(Transfer::Exported(path))
            },
        )
    }

    pub(crate) fn ensure_transfer_idle(&self) -> Result<()> {
        if self.transfer_job.is_some() {
            return Err("Дождитесь завершения импорта или экспорта проекта.".into());
        }
        Ok(())
    }

    fn start_transfer(
        &mut self,
        window: &ArchiveWindow,
        operation: Operation,
        status: &str,
        work: impl FnOnce() -> Result<Transfer> + Send + 'static,
    ) -> Result<()> {
        let (sender, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("project-transfer".into())
            .spawn(move || {
                let _ = sender.send(work().map_err(|error| error.to_string()));
            })?;
        self.transfer_job = Some(Job {
            result: receiver,
            measurement: self.diagnostics.begin(operation),
        });
        window.set_project_transfer_busy(true);
        window.set_status(status.into());
        Ok(())
    }

    pub(crate) fn poll_project_transfer(&mut self, window: &ArchiveWindow) {
        let Some(job) = &mut self.transfer_job else {
            return;
        };
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Перенос проекта прерван.".into()),
        };
        let measurement = job.measurement.take();
        self.transfer_job = None;
        window.set_project_transfer_busy(false);
        self.diagnostics.complete(
            measurement,
            if result.is_ok() {
                Outcome::Ok
            } else {
                Outcome::Error
            },
        );
        let result = match result {
            Err(error) => Err(error),
            Ok(Transfer::Exported(path)) => Ok(format!("Экспорт сохранён — {}", path.display())),
            Ok(Transfer::Imported(imported)) => {
                let name = &imported.project.name;
                let mut message = crate::i18n::text(&format!("Импортирован проект «{name}»."));
                if imported.missing_sources > 0 {
                    message.push(' ');
                    message.push_str(&crate::i18n::text(&format!(
                        "Источников без текста — {}.",
                        imported.missing_sources
                    )));
                }
                if imported.detached_dates > 0 {
                    message.push(' ');
                    message.push_str(&crate::i18n::text(&format!(
                        "Удалено ссылок на отсутствующие даты — {}.",
                        imported.detached_dates
                    )));
                }
                match self.open_imported_project(window, imported) {
                    Ok(()) => Ok(message),
                    Err(error) => {
                        let error = crate::i18n::text(&error.to_string());
                        Ok(format!(
                            "{message} {}",
                            crate::i18n::text(&format!(
                                "Копия сохранена. Не удалось завершить открытие проекта — {error}"
                            ))
                        ))
                    }
                }
            }
        };
        match result {
            Ok(status) => window.set_status(status.into()),
            Err(error) => {
                let error = crate::i18n::text(&error);
                window.set_status(format!("Перенос проекта не выполнен — {error}").into());
            }
        }
    }

    fn open_imported_project(
        &mut self,
        window: &ArchiveWindow,
        imported: ImportedProject,
    ) -> Result<()> {
        window.set_page(0);
        let id = imported.project.id;
        self.configure_projects(window, Some(&id))?;
        if imported.project_view.is_null() {
            return Ok(());
        }
        let mut project_view: ProjectView = serde_json::from_value(imported.project_view)?;
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let records = world
            .records
            .iter()
            .map(|record| record.id.as_str())
            .collect();
        let events: HashSet<_> = world
            .records
            .iter()
            .filter(|record| record.kind == Kind::Event)
            .map(|record| record.id.as_str())
            .collect();
        let mut next = self.preferences.clone();
        next.graph
            .restore_project_view(&id, project_view.graph, &records);
        if let Some(mut period) = project_view.timeline.take() {
            period.start = period.start.filter(|event| events.contains(event.as_str()));
            period.end = period.end.filter(|event| events.contains(event.as_str()));
            next.timeline_periods.insert(id, period);
        }
        self.persist(next)?;
        self.refresh(window)
    }
}

pub fn save(path: &Path, options: &ExportOptions, world: &World, archive: &Archive) -> Result<()> {
    let parent = path
        .parent()
        .filter(|path| path.is_dir())
        .ok_or("Папка экспорта недоступна.")?;
    let mut output = tempfile::NamedTempFile::new_in(parent)?;
    if options.markdown {
        markdown(output.as_file_mut(), options, world, archive)?;
    } else {
        json(output.as_file_mut(), options, world, archive)?;
    }
    output.as_file_mut().flush()?;
    output.as_file_mut().sync_all()?;
    output.persist_noclobber(path).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            "Такой файл уже существует. Укажите другое имя.".into()
        } else {
            Box::new(error.error) as Box<dyn std::error::Error>
        }
    })?;
    Ok(())
}

fn json(
    output: &mut impl Write,
    options: &ExportOptions,
    world: &World,
    archive: &Archive,
) -> Result<()> {
    let records: Vec<_> = world
        .records
        .iter()
        .filter(|record| options.archived || !record.archived)
        .collect();
    let known: std::collections::HashSet<_> =
        records.iter().map(|record| record.id.as_str()).collect();
    let relations: Vec<_> = world
        .relations
        .iter()
        .filter(|relation| {
            known.contains(relation.source_id.as_str())
                && known.contains(relation.target_id.as_str())
        })
        .collect();
    let sources: Vec<_> = if options.source_text {
        world
            .sources
            .iter()
            .map(|source| {
                archive
                    .source(&world.project.id, &source.id)
                    .and_then(|source| serde_json::to_value(source).map_err(Into::into))
            })
            .collect::<std::result::Result<_, _>>()?
    } else {
        world
            .sources
            .iter()
            .map(serde_json::to_value)
            .collect::<std::result::Result<_, _>>()?
    };
    serde_json::to_writer_pretty(
        output,
        &serde_json::json!({
            "format": "writer-archive-export",
            "version": 1,
            "project": world.project,
            "records": records,
            "customRecordTypes": world.custom_record_types,
            "subcategories": world.subcategories,
            "tags": world.tags,
            "relations": relations,
            "sources": sources,
        }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_legacy_json_catalogs_with_and_without_source_text() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("source");
        let source_archive = Archive::new(folder.clone())?;
        let demo = crate::demo_project::for_language("ru");
        demo.ensure(&folder)?;
        let world = source_archive.world(demo.id)?;
        let destination = Archive::new(directory.path().join("destination"))?;
        for source_text in [false, true] {
            let path = directory.path().join(format!("Каталог {source_text}.json"));
            save(
                &path,
                &ExportOptions {
                    source_text,
                    ..Default::default()
                },
                &world,
                &source_archive,
            )?;
            let result = destination.import_project(&path)?;
            let received = destination.world(&result.project.id)?;
            assert_eq!(received.records.len(), world.records.len());
            assert_eq!(received.relations.len(), world.relations.len());
            assert_eq!(received.tags, world.tags);
            assert_eq!(
                result.missing_sources,
                if source_text { 0 } else { world.sources.len() }
            );
            let source = &world.sources[0];
            let text = destination.source(&result.project.id, &source.id)?.body;
            assert_eq!(text.is_empty(), !source_text);
            if source_text {
                assert_eq!(text, source_archive.source(demo.id, &source.id)?.body);
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn transfers_full_project_between_two_desktop_configurations() -> Result<()> {
        use crate::{open_window, settings::GraphPosition};
        use std::{
            thread,
            time::{Duration, Instant},
        };

        fn finish(app: &mut App, window: &ArchiveWindow) {
            let start = Instant::now();
            while window.get_project_transfer_busy() {
                assert!(start.elapsed() < Duration::from_secs(30));
                app.poll_project_transfer(window);
                thread::sleep(Duration::from_millis(10));
            }
        }

        let directory = tempfile::tempdir()?;
        let demo = crate::demo_project::for_language("ru");
        let data = directory.path().join("author");
        let project_folder = data.join("projects");
        Archive::new(project_folder.clone())?;
        demo.ensure(&project_folder)?;
        let (author_window, author_app) =
            open_window(data, &directory.path().join("author-config"))?;
        let path = directory.path().join("Мир для читателя.writerproj");
        let card = {
            let mut author = author_app.borrow_mut();
            let card = author.world.as_ref().unwrap().records[0].id.clone();
            let event = author
                .world
                .as_ref()
                .unwrap()
                .records
                .iter()
                .find(|item| item.kind == Kind::Event)
                .unwrap()
                .id
                .clone();
            author.preferences.graph.move_card(
                demo.id,
                &card,
                &card,
                GraphPosition { x: 42.0, y: 120.0 },
            );
            author.preferences.timeline_periods.insert(
                demo.id.into(),
                timeline::Period {
                    start: None,
                    end: Some(event),
                },
            );
            author.export_project_to(&author_window, path.clone())?;
            finish(&mut author, &author_window);
            assert!(path.is_file(), "{}", author_window.get_status());
            card
        };
        let (reader_window, reader_app) = open_window(
            directory.path().join("reader"),
            &directory.path().join("reader-config"),
        )?;
        let mut reader = reader_app.borrow_mut();
        assert!(reader.world.is_none());
        reader.import_project_from(&reader_window, path.clone())?;
        finish(&mut reader, &reader_window);
        assert_eq!(
            reader_window.get_project_name(),
            "Северная корона",
            "{}",
            reader_window.get_status()
        );
        let id = reader.world.as_ref().unwrap().project.id.clone();
        assert_ne!(id, demo.id);
        let pos = reader
            .preferences
            .graph
            .position(&id, &card, &card)
            .unwrap();
        assert_eq!((pos.x, pos.y), (42.0, 120.0));
        assert!(reader.preferences.timeline_periods[&id].end.is_some());
        reader.import_project_from(&reader_window, path)?;
        finish(&mut reader, &reader_window);
        assert_eq!(reader_window.get_project_name(), "Северная корона (2)");
        assert_eq!(reader.archive.projects()?.len(), 2);
        Ok(())
    }
}

fn markdown(
    output: &mut impl Write,
    options: &ExportOptions,
    world: &World,
    archive: &Archive,
) -> Result<()> {
    writeln!(
        output,
        "# {}\n\n{}",
        world.project.name, world.project.description
    )?;
    let records: std::collections::HashMap<_, _> = world
        .records
        .iter()
        .filter(|record| options.archived || !record.archived)
        .map(|record| (record.id.as_str(), record.title.as_str()))
        .collect();
    for record in world
        .records
        .iter()
        .filter(|record| records.contains_key(record.id.as_str()))
    {
        writeln!(output, "\n## {}\n\n{}", record.title, record.summary)?;
        if record.custom_type_id.is_some() {
            writeln!(
                output,
                "{}",
                crate::i18n::text(&format!(
                    "\nТип — {}",
                    view::type_label(world, record.kind, record.custom_type_id.as_deref())
                ))
            )?;
        }
        if !record.aliases.is_empty() {
            writeln!(
                output,
                "{}",
                crate::i18n::text(&format!("\nДругие имена — {}", record.aliases.join(", ")))
            )?;
        }
        if !record.tags.is_empty() {
            writeln!(
                output,
                "{}",
                crate::i18n::text(&format!("\nТеги — {}", record.tags.join(", ")))
            )?;
        }
        if let Some(category) = world
            .subcategories
            .iter()
            .find(|entry| Some(&entry.id) == record.subcategory_id.as_ref())
        {
            writeln!(
                output,
                "{}",
                crate::i18n::text(&format!("\nПодкатегория — {}", category.name))
            )?;
        }
        if !record.timing.label.is_empty() {
            writeln!(
                output,
                "{}",
                crate::i18n::text(&format!("\nВремя — {}", record.timing.label))
            )?;
        } else if let Some(year) = record.timing.year {
            writeln!(output, "{}", crate::i18n::text(&format!("\nГод — {year}")))?;
        }
        for (name, value) in &record.properties {
            writeln!(output, "\n- {name} — {value}")?;
        }
        for fact in &record.facts {
            write!(output, "\n- {}", view::claim_description(&fact.claim))?;
            if let Some(source) = world
                .sources
                .iter()
                .find(|source| source.id == fact.source_id)
            {
                write!(output, " · {}", source.title)?;
            }
            for excerpt in &fact.claim.evidence {
                write!(output, " · §{} «{}»", excerpt.paragraph, excerpt.quote)?;
            }
            writeln!(output)?;
        }
        if let Some(source) = world
            .sources
            .iter()
            .find(|source| Some(&source.id) == record.source_id.as_ref())
        {
            writeln!(
                output,
                "{}",
                crate::i18n::text(&format!("\nИсточник — {}", source.title))
            )?;
            if let Some(paragraph) = record.source_paragraph {
                writeln!(
                    output,
                    "{}",
                    crate::i18n::text(&format!("\nАбзац — {paragraph}"))
                )?;
            }
        }
    }
    if !world.relations.is_empty() {
        writeln!(output, "{}", crate::i18n::text("\n## Связи\n"))?;
        for relation in &world.relations {
            if let (Some(left), Some(right)) = (
                records.get(relation.source_id.as_str()),
                records.get(relation.target_id.as_str()),
            ) {
                let arrow = if relation.directed { "→" } else { "↔" };
                write!(output, "- {left} {arrow} {right} · {}", relation.label)?;
                if let Some(evidence) = &relation.evidence {
                    if let Some(source) = world
                        .sources
                        .iter()
                        .find(|source| source.id == evidence.source_id)
                    {
                        write!(
                            output,
                            "{}",
                            crate::i18n::text(&format!(
                                " · {}, абзац {}",
                                source.title, evidence.paragraph
                            ))
                        )?;
                    }
                }
                writeln!(output)?;
            }
        }
    }
    if options.source_text {
        for source in &world.sources {
            let text = archive.source(&world.project.id, &source.id)?;
            writeln!(output, "\n## {}\n\n{}", text.info.title, text.body)?;
        }
    }
    Ok(())
}
