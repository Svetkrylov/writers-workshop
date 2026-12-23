use crate::{settings::Result, App, ArchiveWindow};
use std::path::{Path, PathBuf};

#[cfg(not(target_os = "android"))]
pub fn pick_file(
    app: &mut App,
    window: &ArchiveWindow,
    title: &str,
    extensions: &[&str],
    action: impl FnOnce(&mut App, &ArchiveWindow, PathBuf) -> Result<()> + 'static,
) -> Result<()> {
    let mut dialog = rfd::FileDialog::new().set_title(title);
    dialog = dialog.add_filter(crate::i18n::text("Допустимые файлы"), extensions);
    if let Some(path) = dialog.pick_file() {
        action(app, window, path)?;
    }
    Ok(())
}

#[cfg(target_os = "android")]
pub fn pick_file(
    app: &mut App,
    _window: &ArchiveWindow,
    _title: &str,
    extensions: &[&str],
    action: impl FnOnce(&mut App, &ArchiveWindow, PathBuf) -> Result<()> + 'static,
) -> Result<()> {
    let mime_types = extensions
        .iter()
        .flat_map(|extension| mime_types(extension))
        .map(|value| (*value).to_owned())
        .collect::<Vec<_>>();
    let request = crate::android::pick_documents(&mime_types, false)?;
    app.android_file_actions.insert(
        request,
        Box::new(move |app, window, result| {
            let mut paths = result?;
            if let Some(path) = paths.drain(..).next() {
                action(app, window, path)?;
            }
            Ok(())
        }),
    );
    Ok(())
}

#[cfg(not(target_os = "android"))]
pub fn pick_files(
    app: &mut App,
    window: &ArchiveWindow,
    title: &str,
    extensions: &[&str],
    action: impl FnOnce(&mut App, &ArchiveWindow, Vec<PathBuf>) -> Result<()> + 'static,
) -> Result<()> {
    let mut dialog = rfd::FileDialog::new().set_title(title);
    dialog = dialog.add_filter(crate::i18n::text("Допустимые файлы"), extensions);
    if let Some(paths) = dialog.pick_files() {
        action(app, window, paths)?;
    }
    Ok(())
}

#[cfg(target_os = "android")]
pub fn pick_files(
    app: &mut App,
    _window: &ArchiveWindow,
    _title: &str,
    extensions: &[&str],
    action: impl FnOnce(&mut App, &ArchiveWindow, Vec<PathBuf>) -> Result<()> + 'static,
) -> Result<()> {
    let mime_types = extensions
        .iter()
        .flat_map(|extension| mime_types(extension))
        .map(|value| (*value).to_owned())
        .collect::<Vec<_>>();
    let request = crate::android::pick_documents(&mime_types, true)?;
    app.android_file_actions.insert(
        request,
        Box::new(move |app, window, result| {
            let paths = result?;
            if !paths.is_empty() {
                action(app, window, paths)?;
            }
            Ok(())
        }),
    );
    Ok(())
}

#[cfg(not(target_os = "android"))]
pub fn save_file(
    app: &mut App,
    window: &ArchiveWindow,
    title: &str,
    name: &str,
    directory: Option<&Path>,
    extension: &str,
    action: impl FnOnce(&mut App, &ArchiveWindow, &Path) -> Result<()> + 'static,
) -> Result<()> {
    let mut dialog = rfd::FileDialog::new()
        .set_title(title)
        .set_file_name(name)
        .add_filter(crate::i18n::text("Допустимые файлы"), &[extension]);
    if let Some(directory) = directory {
        dialog = dialog.set_directory(directory);
    }
    if let Some(path) = dialog.save_file() {
        action(app, window, &path)?;
    }
    Ok(())
}

#[cfg(target_os = "android")]
pub fn save_file(
    app: &mut App,
    _window: &ArchiveWindow,
    _title: &str,
    name: &str,
    _directory: Option<&Path>,
    extension: &str,
    action: impl FnOnce(&mut App, &ArchiveWindow, &Path) -> Result<()> + 'static,
) -> Result<()> {
    let request = crate::android::create_document(mime_types(extension)[0], name)?;
    app.android_file_actions.insert(
        request,
        Box::new(move |app, window, result| {
            let paths = result?;
            if let Some(path) = paths.first() {
                action(app, window, path)?;
                crate::android::commit_document(path)?;
            }
            Ok(())
        }),
    );
    Ok(())
}

#[cfg(not(target_os = "android"))]
pub fn pick_folder(
    app: &mut App,
    window: &ArchiveWindow,
    title: &str,
    directory: Option<&Path>,
    action: impl FnOnce(&mut App, &ArchiveWindow, PathBuf) -> Result<()> + 'static,
) -> Result<()> {
    let mut dialog = rfd::FileDialog::new().set_title(title);
    if let Some(directory) = directory {
        dialog = dialog.set_directory(directory);
    }
    if let Some(path) = dialog.pick_folder() {
        action(app, window, path)?;
    }
    Ok(())
}

#[cfg(target_os = "android")]
pub fn pick_folder(
    _app: &mut App,
    _window: &ArchiveWindow,
    _title: &str,
    _directory: Option<&Path>,
    _action: impl FnOnce(&mut App, &ArchiveWindow, PathBuf) -> Result<()> + 'static,
) -> Result<()> {
    Err("На Android проекты хранятся во внутренней папке приложения. Экспорт выполняется через системный выбор файла.".into())
}

#[cfg(target_os = "android")]
fn mime_types(extension: &str) -> &'static [&'static str] {
    match extension
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "writerproj" => &["application/x-writer-project", "application/octet-stream"],
        "json" => &["application/json"],
        "epub" => &["application/epub+zip"],
        "fb2" | "fbz" => &["application/x-fictionbook+xml", "application/zip"],
        "zip" => &["application/zip"],
        "cbz" => &[
            "application/vnd.comicbook+zip",
            "application/zip",
            "application/octet-stream",
        ],
        "pdf" => &["application/pdf"],
        "txt" => &["text/plain"],
        "md" => &["text/markdown", "text/plain"],
        "docx" => &["application/vnd.openxmlformats-officedocument.wordprocessingml.document"],
        "png" => &["image/png"],
        "jpg" | "jpeg" => &["image/jpeg"],
        "webp" => &["image/webp"],
        "ttf" => &["font/ttf"],
        "otf" => &["font/otf"],
        _ => &["application/octet-stream"],
    }
}

#[cfg(target_os = "android")]
pub fn register_startup(app: &mut App) {
    app.android_file_actions.insert(
        0,
        Box::new(|app, window, result| {
            if let Some(path) = result?.into_iter().next() {
                app.import_project_from(window, path)?;
            }
            Ok(())
        }),
    );
}
