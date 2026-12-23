use super::APP_ID;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use writer_archive_core::{
    model::{Kind, Record, Relation, World},
    storage::Archive,
};
type R<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[path = "mcp_analysis.rs"]
mod analysis;
#[path = "mcp_catalog.rs"]
mod catalog;
#[path = "mcp_exchange.rs"]
mod exchange;
#[path = "mcp_graph.rs"]
mod graph;
#[path = "mcp_hub.rs"]
mod hub;
#[path = "mcp_maps.rs"]
mod maps;
#[path = "mcp_media.rs"]
mod media;
#[path = "mcp_rpc.rs"]
mod rpc;
#[path = "mcp_sources.rs"]
mod sources;
#[path = "mcp_wiki.rs"]
mod wiki;
#[path = "mcp_writing.rs"]
mod writing;

#[allow(unused_imports)]
use hub::{invoke, list};

pub(super) struct Tool {
    pub name: &'static str,
    pub desc: &'static str,
    pub level: u8,
    pub schema: Value,
}

pub(super) struct Context {
    pub archive: Archive,
    pub root: PathBuf,
    pub project: Option<String>,
    pub files: Option<PathBuf>,
    pub level: u8,
}

pub(super) fn arg<'a>(a: &'a Value, k: &str) -> R<&'a str> {
    match a.get(k).and_then(Value::as_str) {
        Some(s) if !s.is_empty() => Ok(s),
        _ => Err(format!("Обязательный параметр '{k}' должен быть непустой строкой.").into()),
    }
}

pub(super) fn opt<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub(super) fn page(list: Vec<Value>, a: &Value) -> Value {
    let total = list.len();
    let offset = a.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let limit = a
        .get("limit")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(30)
        .min(150);
    let items = if offset >= total {
        Vec::new()
    } else {
        list.into_iter().skip(offset).take(limit).collect()
    };
    json!({ "total": total, "offset": offset, "items": items })
}

pub(super) fn tool(
    name: &'static str,
    desc: &'static str,
    level: u8,
    props: Value,
    required: &[&str],
) -> Tool {
    Tool {
        name,
        desc,
        level,
        schema: json!({
            "type": "object",
            "properties": props,
            "required": required,
            "additionalProperties": false
        }),
    }
}

fn invalid(m: &str) -> bool {
    if m.is_empty() || m == "." || m == ".." || m.ends_with(' ') || m.ends_with('.') {
        return true;
    }
    if m.ends_with(":") || m.ends_with(" \t") {
        return true;
    }
    let stem = m.split('.').next().unwrap_or(m).to_ascii_uppercase();
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    RESERVED.contains(&stem.as_str())
}

pub(super) fn io_path(ctx: &Context, file: &str, create: bool) -> R<PathBuf> {
    if file.is_empty()
        || file.starts_with('.')
        || file.contains(':')
        || file.contains('/')
        || file.contains('\\')
    {
        return Err("Недопустимое имя файла.".into());
    }
    if file
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err("Недопустимое имя файла.".into());
    }
    if invalid(file) {
        return Err("Недопустимое имя файла.".into());
    }
    let base = ctx.files.as_ref().ok_or("Папка обмена не настроена.")?;
    let base_c = base
        .canonicalize()
        .map_err(|_| "Папка обмена недоступна.")?;
    let cand = base_c.join(file);
    if let Ok(meta) = cand.symlink_metadata() {
        if create || meta.file_type().is_symlink() || !meta.is_file() {
            return Err("Файл уже существует или является ссылкой".into());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err("Ссылка на файл запрещена".into());
            }
        }
    }
    if let Ok(p) = cand.canonicalize() {
        if !p.starts_with(&base_c) {
            return Err("Файл вне папки обмена.".into());
        }
        if !p.is_file() {
            return Err("Путь не является файлом.".into());
        }
        return Ok(p);
    }
    if cand.symlink_metadata().is_ok() {
        return Err("Недопустимый тип файла.".into());
    }
    if !create {
        return Err("Файл не найден.".into());
    }
    Ok(cand)
}

fn files_folder(root: &Path, folder: &Path) -> R<PathBuf> {
    if !folder.is_absolute() {
        return Err("Папка обмена должна быть абсолютным путём.".into());
    }
    let f = folder
        .canonicalize()
        .map_err(|_| "Папка обмена недоступна.")?;
    if !f.is_dir() {
        return Err("Папка обмена должна быть каталогом.".into());
    }
    let r = root.canonicalize()?;
    if f == r || f.starts_with(&r) || r.starts_with(&f) {
        return Err("Папка обмена не должна пересекаться с папкой проектов.".into());
    }
    Ok(f)
}

fn read_flag(args: &[String], i: &mut usize, seen: &mut Vec<String>, name: &str) -> R<String> {
    if seen.iter().any(|s| s == name) {
        return Err(format!("Опция {name} указана повторно.").into());
    }
    seen.push(name.to_string());
    *i += 1;
    match args.get(*i) {
        Some(v) if !v.is_empty() => Ok(v.clone()),
        _ => Err(format!("Опция {name} требует значения.").into()),
    }
}

fn flag(on: &mut bool, seen: &mut Vec<String>, name: &str) -> R<()> {
    if *on || seen.iter().any(|s| s == name) {
        return Err(format!("Опция {name} указана повторно.").into());
    }
    seen.push(name.to_string());
    *on = true;
    Ok(())
}

pub(crate) fn run(args: Vec<String>) -> R<()> {
    let mut projects: Option<PathBuf> = None;
    let mut project: Option<String> = None;
    let mut exchange: Option<PathBuf> = None;
    let mut write = false;
    let mut allow_delete = false;
    let mut help = false;
    let mut seen: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--projects" => {
                projects = Some(PathBuf::from(read_flag(
                    &args,
                    &mut i,
                    &mut seen,
                    "--projects",
                )?))
            }
            "--project" => project = Some(read_flag(&args, &mut i, &mut seen, "--project")?),
            "--exchange" => {
                exchange = Some(PathBuf::from(read_flag(
                    &args,
                    &mut i,
                    &mut seen,
                    "--exchange",
                )?))
            }
            "--write" => flag(&mut write, &mut seen, "--write")?,
            "--allow-delete" => flag(&mut allow_delete, &mut seen, "--allow-delete")?,
            "--help" => flag(&mut help, &mut seen, "--help")?,
            other => return Err(format!("Неизвестная опция: {other}").into()),
        }
        i += 1;
    }
    if help {
        eprintln!(
            "MCP сервер Writer Archive (stdio).\n
Опции:\n  --projects <папка>  папка проектов\n  --project <uuid>    ограничить одним проектом\n  --exchange <папка>  папка обмена файлами\n  --write             разрешить запись и архивирование\n  --allow-delete      разрешить удаление (требует --write)\n  --help              эта справка"
        );
        return Ok(());
    }
    if allow_delete && !write {
        return Err("Опция --allow-delete требует --write.".into());
    }
    if let Some(p) = &project {
        if p.is_empty() {
            return Err("Пустой идентификатор проекта.".into());
        }
    }
    #[cfg(not(target_os = "android"))]
    let data = dirs::data_local_dir()
        .ok_or("Не удалось определить папку данных.")?
        .join(APP_ID);
    #[cfg(not(target_os = "android"))]
    let config = dirs::config_dir()
        .ok_or("Не удалось определить папку настроек.")?
        .join(APP_ID);
    #[cfg(all(debug_assertions, not(target_os = "android")))]
    let (data, config) = if option_env!("WRITER_ARCHIVE_PREVIEW") == Some("1") {
        let root = std::env::current_exe()?.with_file_name("preview");
        (root.join("data"), root.join("config"))
    } else {
        (data, config)
    };
    #[cfg(target_os = "android")]
    let android_root = android::files_directory()?;
    #[cfg(target_os = "android")]
    let data = android_root.join("data");
    #[cfg(target_os = "android")]
    let config = android_root.join("config");
    let root = match projects {
        Some(p) => p,
        None => {
            let store = crate::settings::SettingsStore::open(&config)?;
            let prefs = store.load()?;
            prefs.data_folder.unwrap_or_else(|| data.join("projects"))
        }
    };
    let archive = Archive::new(root.clone())?;
    if let Some(id) = &project {
        if uuid::Uuid::parse_str(id)?.to_string() != *id
            || !root.join(format!("{id}.sqlite3")).is_file()
        {
            return Err("Проект не найден".into());
        }
    }
    let files = match exchange {
        Some(folder) => Some(files_folder(&root, &folder)?),
        None => None,
    };
    let level = if allow_delete {
        2
    } else if write {
        1
    } else {
        0
    };
    let ctx = Context {
        archive,
        root,
        project,
        files,
        level,
    };
    rpc::serve(&ctx)
}
