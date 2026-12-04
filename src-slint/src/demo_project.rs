use crate::settings::Result;
use std::{
    io::{self, Write},
    path::Path,
};

pub(crate) struct Demo {
    pub id: &'static str,
    database: &'static [u8],
}

pub(crate) fn for_language(language: &str) -> Demo {
    if language == "en" {
        Demo {
            id: "c104c87f-8d75-4af4-9a9c-1b63134a45b2",
            database: include_bytes!("../assets/demo/northern-crown-en.sqlite3"),
        }
    } else {
        Demo {
            id: "5ac7bff2-34ba-4d03-a49c-8ff1d628888c",
            database: include_bytes!("../assets/demo/northern-crown-ru.sqlite3"),
        }
    }
}

impl Demo {
    pub(crate) fn ensure(&self, folder: &Path) -> Result<()> {
        let destination = folder.join(format!("{}.sqlite3", self.id));
        if destination.try_exists()? {
            return Ok(());
        }
        let mut staging = tempfile::NamedTempFile::new_in(folder)?;
        staging.write_all(self.database)?;
        staging.as_file().sync_all()?;
        match staging.persist_noclobber(destination) {
            Ok(_) => Ok(()),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use writer_archive_core::{model::Kind, storage::Archive, writing::DocumentKind};

    #[test]
    fn portable_project_preserves_manuscript_media_and_catalog_in_both_languages() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let from = folder.path().join("from");
        let source = Archive::new(from.clone())?;
        let recipient = Archive::new(folder.path().join("recipient"))?;
        for language in ["ru", "en"] {
            let demo = for_language(language);
            demo.ensure(&from)?;
            let package = folder
                .path()
                .join(format!("Северная корона ({language}).writerproj"));
            let world = source.world(demo.id)?;
            source.export_package(demo.id, &package, serde_json::Value::Null)?;
            let new = recipient.import_project(&package)?.project;
            let received = recipient.world(&new.id)?;
            assert_ne!(new.id, demo.id);
            assert_eq!(
                serde_json::to_value(received.records)?,
                serde_json::to_value(world.records)?
            );
            assert_eq!(
                serde_json::to_value(received.relations)?,
                serde_json::to_value(world.relations)?
            );
            assert_eq!(
                serde_json::to_value(received.sources)?,
                serde_json::to_value(&world.sources)?
            );
            for item in &world.sources {
                assert_eq!(
                    recipient.source(&new.id, &item.id)?.body,
                    source.source(demo.id, &item.id)?.body
                );
            }
            let docs = source.writing_documents(demo.id, "")?;
            assert_eq!(recipient.writing_documents(&new.id, "")?.len(), docs.len());
            for doc in docs {
                let expected = source.writing_document(demo.id, &doc.id)?;
                let actual = recipient.writing_document(&new.id, &doc.id)?;
                assert_eq!(actual, expected);
            }
            for map in source.maps(demo.id)? {
                let expected = source.map(demo.id, &map.id)?;
                let actual = recipient.map(&new.id, &map.id)?;
                assert_eq!(actual.image, expected.image);
                assert_eq!(
                    recipient.map_markers(&new.id, &map.id)?,
                    source.map_markers(demo.id, &map.id)?
                );
            }
        }
        Ok(())
    }

    #[test]
    fn both_localized_projects_include_editable_manuscripts_maps_and_evidence() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let archive = Archive::new(folder.path().to_owned())?;
        for (language, name, search) in [
            ("ru", "Северная корона", "Эйра"),
            ("en", "The Northern Crown", "Eira"),
        ] {
            let demo = for_language(language);
            demo.ensure(folder.path())?;
            let world = archive.world(demo.id)?;
            assert!(world.project.sample);
            assert_eq!(world.project.name, name);
            assert_eq!(world.records.len(), 53);
            assert_eq!(
                world
                    .records
                    .iter()
                    .filter(|card| card.kind == Kind::Event)
                    .count(),
                18
            );
            assert_eq!(world.relations.len(), 69);
            assert_eq!(
                world
                    .records
                    .iter()
                    .map(|card| card.facts.len())
                    .sum::<usize>(),
                31
            );
            assert!(!archive.search(demo.id, search)?.is_empty());
            let docs = archive.writing_documents(demo.id, "")?;
            assert_eq!(docs.len(), 12);
            assert_eq!(
                docs.iter()
                    .filter(|doc| doc.kind == DocumentKind::Manuscript)
                    .count(),
                6
            );
            assert!(docs.iter().all(|doc| doc.language == language));
            let maps = archive.maps(demo.id)?;
            assert_eq!(maps.len(), 2);
            let mut markers = 0;
            for map in maps {
                markers += archive.map_markers(demo.id, &map.id)?.len();
            }
            assert_eq!(markers, 17);
            for card in &world.records {
                for fact in &card.facts {
                    let source = archive.source(demo.id, &fact.source_id)?;
                    let paragraphs: Vec<_> = source
                        .body
                        .lines()
                        .filter(|line| !line.trim().is_empty())
                        .collect();
                    assert!(fact.claim.evidence.iter().all(|proof| {
                        paragraphs[proof.paragraph as usize - 1].contains(&proof.quote)
                    }));
                }
            }
            let mut changed = world.records[0].clone();
            changed.summary.push_str(" [edited]");
            archive.save_record(demo.id, changed.clone())?;
            demo.ensure(folder.path())?;
            assert!(archive
                .world(demo.id)?
                .records
                .iter()
                .any(|card| { card.id == changed.id && card.summary == changed.summary }));
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn opens_full_demo_in_the_language_selected_for_installation() -> Result<()> {
        use crate::{open_window, settings::SettingsStore};
        use std::fs;

        for (language, title, first_chapter, other_language) in [
            ("en", "The Northern Crown", "01. First Snow", "ru"),
            ("ru", "Северная корона", "01. Первый снег", "en"),
        ] {
            let folder = tempfile::tempdir()?;
            let data = folder.path().join("data");
            let config = folder.path().join("config");
            let marker = folder.path().join("workshop-setup.ini");
            fs::write(
                &marker,
                format!("[Setup]\r\nLanguage={language}\r\nChoiceId=20261202152030\r\n"),
            )?;
            SettingsStore::open(&config)?.apply_install_language(&marker)?;
            let (window, app) = open_window(data, &config)?;
            assert_eq!(window.get_project_name(), title);
            assert_eq!(app.borrow().archive.projects()?.len(), 1);
            window.invoke_open_writing();
            assert_eq!(window.get_writing_draft().title, first_chapter);
            window.invoke_open_maps();
            assert_eq!(window.get_page(), 7);
            assert_eq!(
                app.borrow().archive.maps(for_language(language).id)?.len(),
                2
            );
            app.borrow_mut()
                .select_language(&window, other_language.into())?;
            window.invoke_create_sample();
            assert_eq!(window.get_project_name(), title);
            assert_eq!(app.borrow().archive.projects()?.len(), 1);
        }
        Ok(())
    }
}
