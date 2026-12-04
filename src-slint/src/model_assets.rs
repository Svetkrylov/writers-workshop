use crate::{
    local_model::{self, JobControl},
    settings::Result,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

struct Build {
    name: &'static str,
    bytes: u64,
    hash: &'static str,
}

const BUILD_TAG: &str = "b12864";
const WIN_CPU: Build = Build {
    name: "llama-b12864-bin-win-cpu-x64.zip",
    bytes: 25421270,
    hash: "758fc7c4e1d1e80e5657367c4327673045972b1d92687c6293889577c01261f0",
};
const WIN_GPU: Build = Build {
    name: "llama-b12864-bin-win-vulkan-x64.zip",
    bytes: 39437467,
    hash: "9d2ceff2e3c27cea02e6ccdacce21519e18487dd72c973d0737c386df7188e85",
};
const WIN_ARM_CPU: Build = Build {
    name: "llama-b12864-bin-win-cpu-arm64.zip",
    bytes: 13445540,
    hash: "83daad7419435e8ff2e0d01ff57b1aad71cf8ad4f9b82907feaf3dbfa5308266",
};
const WIN_ARM_GPU: Build = Build {
    name: "llama-b12864-bin-win-vulkan-arm64.zip",
    bytes: 27022230,
    hash: "a02335d77c2c4a99f6999b68e47653a95d89c01851f9eb69d1aaa46673762c65",
};
const MAC_ARM: Build = Build {
    name: "llama-b12864-bin-macos-arm64.tar.gz",
    bytes: 16968261,
    hash: "09bbd6bfbfc0566d7d53aaf29a6cf814f6147eeecd93e430c1cc7f617daf5769",
};
const LINUX_CPU: Build = Build {
    name: "llama-b12864-bin-ubuntu-x64.tar.gz",
    bytes: 23596552,
    hash: "adc3beb07284b42ebbaa836c3e894801d21e47a7a7e9497b34fc51f07fe1db03",
};

struct Model {
    label: &'static str,
    repository: &'static str,
    revision: &'static str,
    file: &'static str,
    bytes: u64,
    hash: &'static str,
}

const GEMMA_E2B: &str = "mradermacher/Huihui-gemma-4-E2B-it-abliterated-GGUF";
pub const GEMMA_E2B_DOWNLOAD: &str =
    "https://huggingface.co/mradermacher/Huihui-gemma-4-E2B-it-abliterated-GGUF/tree/main";
const GEMMA_E2B_REV: &str = "0538cae708ae060ba4fff720297b79c672c339ff";
const GEMMA_E4B: &str = "igorls/gemma-4-E4B-it-qat-q4_0-unquantized-heretic-GGUF";
const GEMMA_E4B_REV: &str = "ec364adda837e01d00a125afc6014c1fc98af1e4";
const GEMMA_CULTURE: &str = "culturerevolt/gemma-4-12b-heretic-abliterated-GGUF";
const GEMMA_CULTURE_REV: &str = "ca1e60be3a69f79a699ff85c9c3f97a1614e5617";
const GEMMA_FAN: &str = "llmfan46/gemma-4-12B-it-uncensored-heretic-GGUF";
const GEMMA_FAN_REV: &str = "ced175ef8b93b1a26797c863ad19a933df581685";
const MODELS: &[Model] = &[
    Model {
        label: "Gemma 4 12B · culturerevolt · Q4_K_M · 7,38 ГБ",
        repository: GEMMA_CULTURE,
        revision: GEMMA_CULTURE_REV,
        file: "gemma-4-12b-heretic-Q4_K_M.gguf",
        bytes: 7381382496,
        hash: "6c4067ea0210d2367b2dbdd460d2dd86032a9b6e8dcbe03b83a3ea0a0a16dbee",
    },
    Model {
        label: "Gemma 4 E4B · igorls · Q4_0 · 5,15 ГБ",
        repository: GEMMA_E4B,
        revision: GEMMA_E4B_REV,
        file: "gemma-4-E4B-it-qat-q4_0-unquantized-heretic-Q4_0.gguf",
        bytes: 5154939200,
        hash: "53c0148162ad198784ddf49caa7b1f4497085429b86482143bf898daf4f80050",
    },
    Model {
        label: "Gemma 4 E4B · igorls · Q8_0 · 7,97 ГБ",
        repository: GEMMA_E4B,
        revision: GEMMA_E4B_REV,
        file: "gemma-4-E4B-it-qat-q4_0-unquantized-heretic-Q8_0.gguf",
        bytes: 7972725056,
        hash: "1620e9153fc3908e108b4d907f7b8134681ca7671958b9dab36711027ccd2e60",
    },
    Model {
        label: "Gemma 4 12B · culturerevolt · Q5_K_M · 8,55 ГБ",
        repository: GEMMA_CULTURE,
        revision: GEMMA_CULTURE_REV,
        file: "gemma-4-12b-heretic-Q5_K_M.gguf",
        bytes: 8547267936,
        hash: "02635254d20e4732b9b2b2ae4504509195ff88e6bd9fb1fac445b20dc9416bea",
    },
    Model {
        label: "Gemma 4 12B · llmfan46 · Q4_K_M · 8,54 ГБ",
        repository: GEMMA_FAN,
        revision: GEMMA_FAN_REV,
        file: "gemma-4-12B-it-uncensored-heretic-Q4_K_M.gguf",
        bytes: 8544075936,
        hash: "0930ee39b491bfef38c2d8d843576672648b2b0460ff8bd2870a35d4f50e6735",
    },
    Model {
        label: "Gemma 4 12B · llmfan46 · Q5_K_M · 9,43 ГБ",
        repository: GEMMA_FAN,
        revision: GEMMA_FAN_REV,
        file: "gemma-4-12B-it-uncensored-heretic-Q5_K_M.gguf",
        bytes: 9428811936,
        hash: "aaadce01db729442dc5d9df2a18788ee067ca0e85bbb9f4c4c7b42cf17004294",
    },
    Model {
        label: "Gemma 4 E2B · Huihui · Q4_K_M · 3,43 ГБ",
        repository: GEMMA_E2B,
        revision: GEMMA_E2B_REV,
        file: "Huihui-gemma-4-E2B-it-abliterated.Q4_K_M.gguf",
        bytes: 3427874272,
        hash: "55044454df35c2e3b9f4ca7a52b27cc7b057b3b3547cd114183196c31f5062a8",
    },
    Model {
        label: "Gemma 4 E2B · Huihui · Q6_K · 3,85 ГБ",
        repository: GEMMA_E2B,
        revision: GEMMA_E2B_REV,
        file: "Huihui-gemma-4-E2B-it-abliterated.Q6_K.gguf",
        bytes: 3845340640,
        hash: "093da34a720d37b5a79850276df6f42ee3d9d7d7d798f6f43ac062ecf47073a0",
    },
    Model {
        label: "Gemma 4 E2B · Huihui · Q8_0 · 4,97 ГБ",
        repository: GEMMA_E2B,
        revision: GEMMA_E2B_REV,
        file: "Huihui-gemma-4-E2B-it-abliterated.Q8_0.gguf",
        bytes: 4967491040,
        hash: "c127fb9c6f3867969ceb79078e30eae3c62603aea92598400ac5a93bb2936431",
    },
];

pub fn model_labels() -> impl Iterator<Item = String> {
    MODELS.iter().map(|model| crate::i18n::text(model.label))
}

pub fn manual_downloads() -> Vec<bool> {
    MODELS
        .iter()
        .map(|model| model.repository == GEMMA_E2B)
        .collect()
}

fn build(gpu: bool) -> Result<&'static Build> {
    match (std::env::consts::OS, std::env::consts::ARCH, gpu) {
        ("windows", "x86_64", false) => Ok(&WIN_CPU),
        ("windows", "x86_64", true) => Ok(&WIN_GPU),
        ("windows", "aarch64", false) => Ok(&WIN_ARM_CPU),
        ("windows", "aarch64", true) => Ok(&WIN_ARM_GPU),
        ("macos", "aarch64", _) => Ok(&MAC_ARM),
        ("linux", "x86_64", false) => Ok(&LINUX_CPU),
        _ => Err("Для этого профиля нет встроенной сборки. Откройте справку и подключите свой llama-server.".into()),
    }
}

pub fn download_model(
    root: &Path,
    index: usize,
    control: &JobControl,
    mut progress: impl FnMut(String),
) -> Result<PathBuf> {
    let model = MODELS.get(index).ok_or("Выберите вариант модели.")?;
    if model.repository == GEMMA_E2B {
        return Err("Для Gemma 4 E2B требуется ручная загрузка с Hugging Face.".into());
    }
    let folder = root.join("models").join(model.revision);
    fs::create_dir_all(&folder)?;
    let target = folder.join(model.file);
    if target.is_file() {
        transfer(
            &mut File::open(&target)?,
            &mut io::sink(),
            model.bytes,
            model.hash,
            control,
            |percent| {
                progress(format!("Проверка сохранённой модели · {percent}%"));
            },
        )?;
    } else {
        let url = format!(
            "https://huggingface.co/{}/resolve/{}/{}?download=true",
            model.repository, model.revision, model.file
        );
        let mut staging = tempfile::NamedTempFile::new_in(&folder)?;
        download(
            &url,
            staging.as_file_mut(),
            model.bytes,
            model.hash,
            control,
            |percent| {
                progress(format!("Загрузка GGUF · {percent}%"));
            },
        )?;
        staging.persist_noclobber(&target)?;
    }
    local_model::validate_model(&target)
}

pub fn install_engine(
    root: &Path,
    gpu: bool,
    control: &JobControl,
    mut progress: impl FnMut(String),
) -> Result<PathBuf> {
    let build = build(gpu)?;
    let root = root.join("engines");
    fs::create_dir_all(&root)?;
    let target = root.join(build.name);
    let server = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    if target.is_dir() {
        return local_model::validate_server(&find_program(&target, server)?);
    }
    let url = format!(
        "https://github.com/ggml-org/llama.cpp/releases/download/{BUILD_TAG}/{}",
        build.name
    );
    let mut compressed = tempfile::NamedTempFile::new_in(&root)?;
    download(
        &url,
        compressed.as_file_mut(),
        build.bytes,
        build.hash,
        control,
        |percent| {
            progress(format!("Загрузка llama.cpp · {percent}%"));
        },
    )?;
    progress("Распаковка проверенной сборки llama.cpp…".into());
    let staging = tempfile::tempdir_in(&root)?;
    if build.name.ends_with(".zip") {
        extract_zip(compressed.reopen()?, staging.path(), control)?;
    } else {
        // The archive is pinned and verified before an OS archiver reads it.
        let status = local_model::command(Path::new("tar"))
            .arg("-xzf")
            .arg(compressed.path())
            .arg("-C")
            .arg(staging.path())
            .status()
            .map_err(|_| "Установите tar или подключите распакованный llama-server вручную.")?;
        if !status.success() {
            return Err("Не удалось распаковать сборку llama.cpp.".into());
        }
    }
    control.check()?;
    let program = find_program(staging.path(), server)?;
    let relative = program.strip_prefix(staging.path())?.to_owned();
    fs::rename(staging.path(), &target)?;
    local_model::validate_server(&target.join(relative))
}

pub(crate) fn extract_zip(input: File, folder: &Path, control: &JobControl) -> Result<()> {
    let mut archive = zip::ZipArchive::new(input)?;
    if archive
        .decompressed_size()
        .is_none_or(|size| size > 768 * 1024 * 1024)
    {
        return Err("Недопустимый размер распакованной сборки.".into());
    }
    for index in 0..archive.len() {
        control.check()?;
        let mut item = archive.by_index(index)?;
        let path = folder.join(
            item.enclosed_name()
                .ok_or("Недопустимый путь в архиве сборки.")?,
        );
        if item.is_dir() {
            fs::create_dir_all(path)?;
        } else if item.is_file() {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            io::copy(
                &mut item,
                &mut fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(path)?,
            )?;
        } else {
            return Err("Недопустимый элемент в архиве сборки.".into());
        }
    }
    Ok(())
}

pub(crate) fn find_program(folder: &Path, name: &str) -> Result<PathBuf> {
    let direct = folder.join(name);
    if direct.is_file() {
        return Ok(direct);
    }
    for item in fs::read_dir(folder)? {
        let item = item?;
        if item.file_type()?.is_dir() && item.path().join(name).is_file() {
            return Ok(item.path().join(name));
        }
    }
    Err(format!("В распакованной сборке отсутствует {name}.").into())
}

pub(crate) fn download(
    url: &str,
    file: &mut File,
    bytes: u64,
    hash: &str,
    control: &JobControl,
    progress: impl FnMut(u64),
) -> Result<()> {
    control.check()?;
    let http: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(8)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .timeout_global(Some(Duration::from_secs(3 * 60 * 60)))
        .build()
        .into();
    let mut response = http.get(url).call().map_err(|error| {
        format!("Не удалось скачать файл модели или сборки ({error}). Откройте справку для ручной установки.")
    })?;
    transfer(
        &mut response.body_mut().as_reader(),
        file,
        bytes,
        hash,
        control,
        progress,
    )?;
    file.sync_all()?;
    Ok(())
}

pub(crate) fn transfer(
    input: &mut impl Read,
    out: &mut impl Write,
    bytes: u64,
    expected: &str,
    control: &JobControl,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let mut digest = Sha256::new();
    let mut total = 0;
    let mut buffer = vec![0; 128 * 1024];
    let mut last = Instant::now();
    progress(0);
    loop {
        control.check()?;
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > bytes {
            return Err("Размер файла превышает размер в каталоге загрузок.".into());
        }
        digest.update(&buffer[..count]);
        out.write_all(&buffer[..count])?;
        if last.elapsed() > Duration::from_millis(250) {
            progress(total * 100 / bytes);
            last = Instant::now();
        }
    }
    let actual: String = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if total != bytes || actual != expected {
        return Err("Размер или SHA-256 не совпадает с каталогом. Повторите загрузку или подключите проверенный файл.".into());
    }
    progress(100);
    Ok(())
}
