use std::{env, fs, path::PathBuf};
use writer_archive_core::storage::Archive;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [root, project_id, title, source, reviewed] = args.as_slice() else {
        return Err(
            "Аргументы: папка-проектов ID-проекта заголовок-источника текст.txt разбор.json".into(),
        );
    };
    let root = PathBuf::from(root);
    if !root.is_dir() {
        return Err("Папка проектов не найдена.".into());
    }
    let archive = Archive::new(root)?;
    let result = archive.apply_reviewed_analysis(
        project_id
            .to_str()
            .ok_or("Неверный идентификатор проекта.")?,
        title
            .to_str()
            .ok_or("Неверный заголовок источника.")?
            .to_owned(),
        fs::read_to_string(source)?,
        serde_json::from_slice(&fs::read(reviewed)?)?,
    )?;
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
