use crate::settings::Result;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, RwLock},
};

const MAX_FILE_BYTES: u64 = 512 * 1024;
static FIELD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{([A-Za-z0-9_]*)(?::[^{}\n]*)?\}").unwrap());
static CURRENT: LazyLock<RwLock<Option<Arc<Dictionary>>>> = LazyLock::new(|| RwLock::new(None));

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    code: String,
    name: String,
    messages: BTreeMap<String, String>,
}

struct Dictionary {
    messages: BTreeMap<String, String>,
    templates: Vec<(Regex, Vec<Part>)>,
}

enum Part {
    Text(String),
    Field(usize),
}

impl Dictionary {
    fn new(messages: BTreeMap<String, String>) -> Self {
        let mut templates: Vec<_> = messages
            .iter()
            .filter_map(|(source, target)| template(source, target))
            .collect();
        templates.sort_by_key(|(specificity, _, _)| std::cmp::Reverse(*specificity));
        Self {
            messages,
            templates: templates
                .into_iter()
                .map(|(_, regex, parts)| (regex, parts))
                .collect(),
        }
    }

    fn lookup(&self, source: &str) -> Option<String> {
        if let Some(target) = self.messages.get(source) {
            return Some(target.clone());
        }
        for (regex, parts) in &self.templates {
            if let Some(values) = regex.captures(source) {
                let mut text = String::new();
                for part in parts {
                    match part {
                        Part::Text(value) => text.push_str(value),
                        Part::Field(index) => text.push_str(values.get(*index)?.as_str()),
                    }
                }
                return Some(text);
            }
        }
        None
    }
}

fn template(source: &str, target: &str) -> Option<(usize, Regex, Vec<Part>)> {
    let mut pattern = String::from(r"\A");
    let mut source_fields = HashMap::new();
    let mut implicit = 0;
    let mut last = 0;
    let mut specificity = 0;
    for (index, capture) in FIELD.captures_iter(source).enumerate() {
        let field = capture.get(0)?;
        let prefix = &source[last..field.start()];
        specificity += prefix.len();
        pattern.push_str(&regex::escape(prefix));
        pattern.push_str("(?s:(.*?))");
        source_fields.insert(field_key(&capture[1], &mut implicit), index + 1);
        last = field.end();
    }
    let suffix = &source[last..];
    specificity += suffix.len();
    if source_fields.is_empty() || specificity < 3 {
        return None;
    }
    pattern.push_str(&regex::escape(suffix));
    pattern.push_str(r"\z");

    let mut result = Vec::new();
    let mut implicit = 0;
    let mut last = 0;
    for capture in FIELD.captures_iter(target) {
        let field = capture.get(0)?;
        result.push(Part::Text(target[last..field.start()].into()));
        result.push(Part::Field(
            *source_fields.get(&field_key(&capture[1], &mut implicit))?,
        ));
        last = field.end();
    }
    if last == 0 {
        return None;
    }
    result.push(Part::Text(target[last..].into()));
    Some((specificity, Regex::new(&pattern).ok()?, result))
}

fn field_key(name: &str, implicit: &mut usize) -> String {
    if !name.is_empty() {
        return name.to_owned();
    }
    let key = implicit.to_string();
    *implicit += 1;
    key
}

pub fn text(source: &str) -> String {
    let Ok(selected) = CURRENT.read() else {
        return source.into();
    };
    let Some(dictionary) = &*selected else {
        return source.into();
    };
    if let Some(translated) = dictionary.lookup(source) {
        return translated;
    }
    if source.contains('\n') {
        return source
            .split('\n')
            .map(|line| dictionary.lookup(line).unwrap_or_else(|| line.into()))
            .collect::<Vec<_>>()
            .join("\n");
    }
    source.into()
}

pub fn export_template(destination: &Path) -> Result<()> {
    let parent = destination.parent().ok_or("Выберите папку для экспорта.")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(include_bytes!("../i18n/en.json"))?;
    temp.as_file().sync_all()?;
    temp.persist(destination)?;
    Ok(())
}

struct Language {
    code: String,
    name: String,
    dictionary: Option<Arc<Dictionary>>,
}

pub struct Languages {
    folder: PathBuf,
    choices: Vec<Language>,
}

impl Languages {
    pub fn open(config: &Path) -> Self {
        let folder = config.join("translations");
        let mut choices = vec![Language {
            code: "ru".into(),
            name: "Русский".into(),
            dictionary: None,
        }];
        let built_in: Catalog = serde_json::from_str(include_str!("../i18n/en.json"))
            .expect("invalid built-in English catalog");
        let fallback = built_in.messages.clone();
        choices.push(Language::from(built_in));
        if let Ok(files) = fs::read_dir(&folder) {
            let mut custom: Vec<_> = files
                .flatten()
                .filter_map(|file| read_catalog(&file.path()).ok())
                .filter(|file| !matches!(file.code.as_str(), "en" | "ru"))
                .map(|mut file| {
                    let mut messages = fallback.clone();
                    messages.append(&mut file.messages);
                    file.messages = messages;
                    file
                })
                .map(Language::from)
                .collect();
            custom.sort_by(|first, second| {
                first
                    .code
                    .cmp(&second.code)
                    .then(first.name.cmp(&second.name))
            });
            custom.dedup_by(|first, second| first.code == second.code);
            custom.sort_by(|first, second| {
                first
                    .name
                    .cmp(&second.name)
                    .then(first.code.cmp(&second.code))
            });
            choices.extend(custom);
        }
        Self { folder, choices }
    }

    pub fn labels(&self) -> impl Iterator<Item = String> + '_ {
        self.choices.iter().map(|language| language.name.clone())
    }

    pub fn index(&self, code: &str) -> usize {
        self.choices
            .iter()
            .position(|choice| choice.code == code)
            .unwrap_or(0)
    }

    pub fn code(&self, index: usize) -> Option<&str> {
        self.choices
            .get(index)
            .map(|language| language.code.as_str())
    }

    pub fn select(&self, code: &str) {
        if let Ok(mut selected) = CURRENT.write() {
            *selected = self.choices[self.index(code)].dictionary.clone();
        }
    }

    pub fn import(&mut self, source: &Path) -> Result<String> {
        let catalog = read_catalog(source)?;
        if matches!(catalog.code.as_str(), "en" | "ru") {
            return Err(text(
                "Русский и английский переводы встроены в приложение. Выберите другой код языка.",
            )
            .into());
        }
        fs::create_dir_all(&self.folder)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.folder)?;
        serde_json::to_writer_pretty(&mut temp, &catalog)?;
        temp.write_all(b"\n")?;
        temp.persist(self.folder.join(format!("{}.json", catalog.code)))?;
        let code = catalog.code.clone();
        let mut config = self.folder.clone();
        config.pop();
        *self = Self::open(&config);
        Ok(code)
    }
}

impl From<Catalog> for Language {
    fn from(value: Catalog) -> Self {
        Self {
            code: value.code,
            name: value.name,
            dictionary: Some(Arc::new(Dictionary::new(value.messages))),
        }
    }
}

fn read_catalog(path: &Path) -> Result<Catalog> {
    if !path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("json"))
        || !fs::metadata(path).is_ok_and(|info| info.is_file() && info.len() <= MAX_FILE_BYTES)
    {
        return Err(text("Выберите файл перевода JSON объёмом до 512 КиБ.").into());
    }
    let bytes = fs::read(path)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(text("Выберите файл перевода JSON объёмом до 512 КиБ.").into());
    }
    let mut catalog: Catalog =
        serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes))
            .map_err(|_| text("Файл перевода должен содержать поля code, name и messages."))?;
    catalog.code.make_ascii_lowercase();
    catalog.name = catalog.name.trim().to_owned();
    let mut parts = catalog.code.split('-');
    let valid_code = parts.next().is_some_and(|part| {
        (2..=3).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphabetic())
    }) && parts.all(|part| {
        (2..=8).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
    });
    if !valid_code
        || catalog.code.len() > 35
        || catalog.name.is_empty()
        || catalog.name.chars().count() > 80
    {
        return Err(text("Укажите допустимый код языка и его название.").into());
    }
    catalog
        .messages
        .retain(|source, target| !source.is_empty() && !target.trim().is_empty());
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_english_catalog_loads() {
        let catalog: Catalog = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        assert_eq!(catalog.code, "en");
        assert_eq!(catalog.messages["Связь в фокусе"], "Selected link");
        assert_eq!(catalog.messages["Отдельная карточка"], "Separate record");
    }

    #[test]
    fn analysis_prompts_have_current_english_translations() {
        let catalog: Catalog = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        for stage in writer_archive_core::analysis::PromptStage::ALL {
            assert!(catalog.messages.contains_key(stage.default_prompt()), "Missing English prompt: {stage:?}");
        }
    }

    #[test]
    fn formats_translated_messages_without_rewriting_values() {
        let dictionary = Dictionary::new(BTreeMap::from([
            (
                "Карточка «{name}», абзац {}".into(),
                "Paragraph {0} in “{name}”".into(),
            ),
            ("Около {year}".into(), "Circa {year}".into()),
        ]));
        assert_eq!(
            dictionary.lookup("Карточка «Карта», абзац 31").as_deref(),
            Some("Paragraph 31 in “Карта”")
        );
        assert_eq!(
            dictionary.lookup("Около 1234").as_deref(),
            Some("Circa 1234")
        );
        assert!(dictionary.lookup("Карта").is_none());
    }
}
