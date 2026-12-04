use crate::settings::Result;
use slint::fontique_012::{self, fontique};
use std::{collections::HashMap, path::Path, sync::Arc};
use writer_archive_core::fonts::FontLibrary;

pub struct Fonts {
    library: FontLibrary,
    registered: HashMap<String, String>,
}

impl Fonts {
    pub fn new(library: FontLibrary) -> Self {
        Self {
            library,
            registered: HashMap::new(),
        }
    }

    pub fn options(&self) -> Result<Vec<(String, String)>> {
        let mut options = [
            ("", "Системный"),
            ("inter", "Inter"),
            ("golos", "Golos Text"),
            ("source-serif", "Source Serif 4"),
        ]
        .map(|(id, name)| (id.into(), name.into()))
        .to_vec();
        for font in self.library.list()? {
            options.push((font.id, font.name));
        }
        Ok(options)
    }

    pub fn family(&mut self, id: &str) -> Result<String> {
        if id.is_empty() {
            return Ok(String::new());
        }
        if let Some(family) = self.registered.get(id) {
            return Ok(family.clone());
        }
        let bytes = match id {
            "inter" => include_bytes!("../assets/Inter.ttf").to_vec(),
            "golos" => include_bytes!("../assets/GolosText.ttf").to_vec(),
            "source-serif" => include_bytes!("../assets/SourceSerif4-Regular.otf").to_vec(),
            _ => self.library.data(id)?,
        };
        ttf_parser::Face::parse(&bytes, 0).map_err(|_| "Slint открывает шрифты TTF и OTF.")?;
        let mut collection = fontique_012::shared_collection();
        let names = collection.register_fonts(fontique::Blob::new(Arc::new(bytes)), None);
        let family = names
            .first()
            .and_then(|(id, _)| collection.family_name(*id))
            .ok_or("Шрифт не удалось зарегистрировать.")?
            .to_owned();
        self.registered.insert(id.into(), family.clone());
        Ok(family)
    }

    pub fn import(&mut self, path: &Path) -> Result<String> {
        if !matches!(
            path.extension()
                .and_then(|value| value.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("ttf" | "otf")
        ) || !(12..=12 * 1024 * 1024).contains(&path.metadata()?.len())
        {
            return Err("Выберите файл TTF или OTF объёмом до 12 МБ.".into());
        }
        let bytes = std::fs::read(path)?;
        ttf_parser::Face::parse(&bytes, 0).map_err(|_| "Шрифт повреждён или не поддерживается.")?;
        let name = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("Пользовательский шрифт");
        let saved = self.library.add(name, &bytes)?;
        self.family(&saved.id)?;
        Ok(saved.id)
    }
}
