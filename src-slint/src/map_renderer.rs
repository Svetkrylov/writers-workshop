use crate::{
    local_model::{self, JobControl},
    model_assets,
    settings::Result,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const RELEASE: &str = "master-1163-0915ceb";
pub const RELEASES: &str = "https://github.com/leejet/stable-diffusion.cpp/releases";
pub const INSTALL_GUIDE: &str =
    "https://github.com/leejet/stable-diffusion.cpp/blob/0915ceb/docs/guides/backend.md";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub enabled: bool,
    pub model: usize,
    pub engine: Option<PathBuf>,
    pub backend: String,
}

struct Asset {
    location: &'static str,
    bytes: u64,
    sha256: &'static str,
}

impl Asset {
    fn file(&self) -> &str {
        self.location.rsplit('/').next().unwrap()
    }

    fn model_path(&self, root: &Path) -> PathBuf {
        let revision = self
            .location
            .split("/resolve/")
            .nth(1)
            .unwrap()
            .split('/')
            .next()
            .unwrap();
        root.join("models").join(revision).join(self.file())
    }

    fn install(
        &self,
        url: &str,
        target: &Path,
        control: &JobControl,
        mut progress: impl FnMut(u64),
    ) -> Result<()> {
        let folder = target.parent().ok_or("Не найдена папка загрузки.")?;
        fs::create_dir_all(folder)?;
        if target.is_file()
            && model_assets::transfer(
                &mut fs::File::open(target)?,
                &mut std::io::sink(),
                self.bytes,
                self.sha256,
                control,
                &mut progress,
            )
            .is_ok()
        {
            return Ok(());
        }
        control.check()?;
        let mut staging = tempfile::NamedTempFile::new_in(folder)?;
        model_assets::download(
            url,
            staging.as_file_mut(),
            self.bytes,
            self.sha256,
            control,
            &mut progress,
        )?;
        control.check()?;
        staging.persist(target)?;
        Ok(())
    }
}

const SD: Asset = Asset {
    location: "Comfy-Org/stable-diffusion-1.5/resolve/9cfd069101959ca3828bf9c04a4419870832b74f/v1-5-pruned-emaonly-fp16.safetensors",
    bytes: 2132696762, sha256: "e9476a13728cd75d8279f6ec8bad753a66a1957ca375a1464dc63b37db6e3916",
};
const DREAM: Asset = Asset {
    location: "Lykon/DreamShaper/resolve/228d79cb20811466f5c5710aa91f05dabd0b8a14/DreamShaper_8_pruned.safetensors",
    bytes: 2132625894, sha256: "879db523c30d3b9017143d56705015e15a2cb5628762c11d086fed9538abd7fd",
};
const CANNY: Asset = Asset {
    location: "comfyanonymous/ControlNet-v1-1_fp16_safetensors/resolve/ab830a51c5c573a5b85bfdbaa3ae0ab7e1baf5f7/control_v11p_sd15_canny_fp16.safetensors",
    bytes: 722601100, sha256: "8932b66e15aae835b3490dbf989f56c253104cee08a88bf21283762f557c9f10",
};
const ANIMA: Asset = Asset {
    location: "Abiray/Anima-base-v1.0-GGUF/resolve/23bc46e07aa50a57b8c15a733bbcdf10889e62b0/anima-base-v1.0-Q4_K_M.gguf",
    bytes: 1384407168, sha256: "bd56586c0d40bddc52395de1a2cab5dab2344d13012b0a8677fdca5905a4bcdc",
};
const ENCODER: Asset = Asset {
    location: "circlestone-labs/Anima/resolve/6e0b2da2112573380abfb6a1435a60a994b254f2/split_files/text_encoders/qwen_3_06b_base.safetensors",
    bytes: 1192135096, sha256: "cd2a512003e2f9f3cd3c32a9c3573f820bb28c940f73c57b1ddaa983d9223eba",
};
const VAE: Asset = Asset {
    location: "circlestone-labs/Anima/resolve/6e0b2da2112573380abfb6a1435a60a994b254f2/split_files/vae/qwen_image_vae.safetensors",
    bytes: 253806246, sha256: "a70580f0213e67967ee9c95f05bb400e8fb08307e017a924bf3441223e023d1f",
};

pub struct Model {
    pub name: &'static str,
    pub description: &'static str,
    pub source: &'static str,
    assets: &'static [Asset],
    pub sketch: bool,
    split: bool,
}

pub const MODELS: &[Model] = &[
    Model { name: "Stable Diffusion 1.5 FP16", description: "Базовая модель для карт по текстовому описанию. Веса 2,13 ГБ.",
        source: "https://huggingface.co/Comfy-Org/stable-diffusion-1.5", assets: &[SD], sketch: false, split: false },
    Model { name: "DreamShaper 8 pruned", description: "Художественная модель для рисованных карт и фэнтези-атласов. Веса 2,13 ГБ.",
        source: "https://huggingface.co/Lykon/DreamShaper", assets: &[DREAM], sketch: false, split: false },
    Model { name: "SD 1.5 + ControlNet Canny", description: "Генерирует по описанию и контурам исходного эскиза. Подходит для заданных берегов, дорог и границ. Веса 2,85 ГБ.",
        source: "https://huggingface.co/comfyanonymous/ControlNet-v1-1_fp16_safetensors", assets: &[SD, CANNY], sketch: true, split: false },
    Model { name: "Anima Base 1.0 Q4_K_M", description: "Вариант для стилизованных, рисованных карт. Веса с кодировщиком и VAE 2,83 ГБ. Условия исходной модели ограничивают коммерческое использование.",
        source: "https://huggingface.co/circlestone-labs/Anima", assets: &[ANIMA, ENCODER, VAE], sketch: false, split: true },
];

impl Model {
    pub fn installed(&self, root: &Path) -> bool {
        self.assets.iter().all(|asset| {
            fs::metadata(asset.model_path(root))
                .is_ok_and(|info| info.is_file() && info.len() == asset.bytes)
        })
    }

    pub fn download(
        &self,
        root: &Path,
        control: &JobControl,
        mut progress: impl FnMut(String),
    ) -> Result<()> {
        for (index, asset) in self.assets.iter().enumerate() {
            let path = asset.model_path(root);
            let operation = if path.exists() {
                "Проверка"
            } else {
                "Загрузка"
            };
            let url = format!("https://huggingface.co/{}?download=true", asset.location);
            asset.install(&url, &path, control, |percent| {
                progress(format!(
                    "{operation} весов · файл {} из {} · {percent}%",
                    index + 1,
                    self.assets.len()
                ));
            })?;
        }
        Ok(())
    }
}

pub struct Build {
    pub label: &'static str,
    pub description: &'static str,
    pub backend: &'static str,
    asset: Asset,
}

pub fn builds() -> &'static [Build] {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        &[
            Build {
                label: "stable-diffusion.cpp · CPU",
                description: "Windows x64. Работает на процессоре.",
                backend: "cpu",
                asset: Asset {
                    location: "sd-master-0915ceb-bin-win-cpu-x64.zip",
                    bytes: 19177692,
                    sha256: "d614a3e70b6f4bce6a8d0232deb1b4dee63b2e77601dfb2c8882eecfa3bdc3e7",
                },
            },
            Build {
                label: "stable-diffusion.cpp · Vulkan",
                description: "Windows x64. Нужна видеокарта и драйвер с поддержкой Vulkan.",
                backend: "vulkan0",
                asset: Asset {
                    location: "sd-master-0915ceb-bin-win-vulkan-x64.zip",
                    bytes: 31201602,
                    sha256: "d80bee487de133f62f8fff672030791cca8b8c8a8cc9e2dfc18c956a5e0f0512",
                },
            },
        ]
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        &[
            Build { label: "stable-diffusion.cpp · CPU", description: "Сборка для Ubuntu 26.04 x64. Для других дистрибутивов можно указать собственную сборку.", backend: "cpu",
                asset: Asset { location: "sd-master-0915ceb-bin-Linux-Ubuntu-26.04-x86_64.zip", bytes: 31821229, sha256: "03a5a63ac8c13f591bdb11de1fbaa8ab1e2f78434c395accb423bbd1362629e0" } },
            Build { label: "stable-diffusion.cpp · Vulkan", description: "Сборка для Ubuntu 26.04 x64. Нужны драйвер Vulkan и совместимая видеокарта.", backend: "vulkan0",
                asset: Asset { location: "sd-master-0915ceb-bin-Linux-Ubuntu-26.04-x86_64-vulkan.zip", bytes: 45015694, sha256: "ee22b9fc233a2088eeb1d581fc5171a88a8478377057c0c563238765db965dc5" } },
        ]
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        &[
            Build { label: "stable-diffusion.cpp · Apple Silicon", description: "Сборка для macOS на Apple Silicon с автоматическим выбором вычислительного устройства.", backend: "",
                asset: Asset { location: "sd-master-0915ceb-bin-Darwin-macOS-26.7.2-arm64.zip", bytes: 43380364, sha256: "f1f2304ef04385440bf2f781b32c21a44f53876e2be25f2df7662e20593ff39a" } },
        ]
    } else {
        &[]
    }
}

impl Build {
    pub fn install(
        &self,
        root: &Path,
        control: &JobControl,
        mut progress: impl FnMut(String),
    ) -> Result<PathBuf> {
        let root = root.join("engines");
        fs::create_dir_all(&root)?;
        let target = root.join(self.asset.file().trim_end_matches(".zip"));
        let executable = if cfg!(windows) {
            "sd-cli.exe"
        } else {
            "sd-cli"
        };
        if target.is_dir() {
            let program = model_assets::find_program(&target, executable)?;
            validate_engine(&program, control)?;
            return Ok(program);
        }
        let stage = tempfile::tempdir_in(&root)?;
        let bundle = stage.path().join("engine.zip");
        let url = format!("{RELEASES}/download/{RELEASE}/{}", self.asset.file());
        self.asset.install(&url, &bundle, control, |percent| {
            progress(format!("Загрузка движка карт · {percent}%"))
        })?;
        let files = stage.path().join("files");
        fs::create_dir(&files)?;
        model_assets::extract_zip(fs::File::open(bundle)?, &files, control)?;
        let program = model_assets::find_program(&files, executable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        }
        validate_engine(&program, control)?;
        control.check()?;
        let relative = program.strip_prefix(&files)?.to_owned();
        fs::rename(files, &target)?;
        Ok(target.join(relative))
    }
}

pub fn validate_engine(path: &Path, control: &JobControl) -> Result<()> {
    let path = fs::canonicalize(path)?;
    let (ok, output) = local_model::capture_command(
        local_model::command(&path).arg("--help"),
        control,
        Duration::from_secs(12),
    )?;
    if !ok
        || !output.contains("--prompt-file")
        || !output.contains("--control-net")
        || !output.contains("--llm")
    {
        return Err("Нужна актуальная сборка stable-diffusion.cpp с программой sd-cli.".into());
    }
    Ok(())
}

pub struct RenderInput {
    pub positive: String,
    pub negative: String,
    pub outline: Option<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
}

pub struct Rendered {
    pub folder: tempfile::TempDir,
}

impl Rendered {
    pub fn path(&self) -> PathBuf {
        self.folder.path().join("Сгенерированная карта.png")
    }
}

pub fn render(
    root: &Path,
    profile: &Profile,
    input: RenderInput,
    control: &JobControl,
    mut progress: impl FnMut(String),
) -> Result<Rendered> {
    let model = MODELS
        .get(profile.model)
        .ok_or("Выберите модель генерации карты.")?;
    let engine = fs::canonicalize(profile.engine.as_ref().ok_or("Подключите движок карт.")?)?;
    if !profile.enabled || !model.installed(root) {
        return Err("Включите генерацию и скачайте выбранную модель в настройках.".into());
    }
    if input.positive.trim().is_empty() || input.positive.len() + input.negative.len() > 32768 {
        return Err("Введите промпт карты общим объёмом до 32 КиБ.".into());
    }
    let valid_side = |side: u32| (256..=1024).contains(&side) && side % 64 == 0;
    if !valid_side(input.width) || !valid_side(input.height) || !(1..=60).contains(&input.steps) {
        return Err(
            "Выберите размер карты от 256 до 1024 с шагом 64 и от 1 до 60 шагов генерации.".into(),
        );
    }
    fs::create_dir_all(root)?;
    let result = Rendered {
        folder: tempfile::tempdir_in(root)?,
    };
    let folder = result.folder.path();
    fs::write(folder.join("prompt.txt"), input.positive.trim())?;
    fs::write(folder.join("negative.txt"), input.negative.trim())?;
    if model.sketch {
        let outline = input
            .outline
            .ok_or("Для ControlNet Canny нужен эскиз карты.")?;
        progress("Подготовка контуров эскиза…".into());
        let outline = image::load_from_memory_with_format(&outline, image::ImageFormat::Png)?;
        outline
            .resize_exact(
                input.width,
                input.height,
                image::imageops::FilterType::Lanczos3,
            )
            .save(folder.join("sketch.png"))?;
        fs::write(folder.join("outline.dgl"), "fn main() {\n source = image::load(\"sketch.png\")\n edges = image::canny(source)\n image::save(\"edges.png\", edges)\n return edges\n}\n")?;
        run(
            local_model::command(&engine).current_dir(folder).args([
                "-M",
                "dgl",
                "--script",
                "outline.dgl",
            ]),
            control,
            Duration::from_secs(60),
        )?;
    }
    let mut command = local_model::command(&engine);
    command.current_dir(folder).args([
        "--prompt-file",
        "prompt.txt",
        "--negative-prompt-file",
        "negative.txt",
        "-o",
        "result.png",
        "--seed",
        "-1",
        "--disable-image-metadata",
        "--width",
        &input.width.to_string(),
        "--height",
        &input.height.to_string(),
        "--steps",
        &input.steps.to_string(),
    ]);
    if matches!(profile.backend.as_str(), "cpu" | "vulkan0") {
        command.args(["--backend", &profile.backend]);
    }
    if model.split {
        command
            .arg("--diffusion-model")
            .arg(model.assets[0].model_path(root));
        command.arg("--llm").arg(model.assets[1].model_path(root));
        command.arg("--vae").arg(model.assets[2].model_path(root));
        command.args(["--cfg-scale", "6", "--sampling-method", "euler"]);
    } else {
        command.arg("--model").arg(model.assets[0].model_path(root));
    }
    if model.sketch {
        command
            .arg("--control-net")
            .arg(model.assets[1].model_path(root));
        command.args(["--control-image", "edges.png"]);
    }
    progress(format!(
        "Генерация карты · {} · {} × {}",
        model.name, input.width, input.height
    ));
    run(&mut command, control, Duration::from_secs(3600))?;
    let image = folder.join("result.png");
    if !image.is_file() {
        return Err("Движок завершился без изображения карты.".into());
    }
    fs::rename(image, result.path())?;
    Ok(result)
}

fn run(command: &mut std::process::Command, control: &JobControl, timeout: Duration) -> Result<()> {
    let (ok, log) = local_model::capture_command(command, control, timeout)?;
    if ok {
        return Ok(());
    }
    let detail = log
        .lines()
        .rev()
        .find(|line| {
            ["error", "failed", "unsupported"]
                .iter()
                .any(|needle| line.to_ascii_lowercase().contains(needle))
        })
        .unwrap_or("Проверьте сборку и драйвер в настройках движка.")
        .chars()
        .take(240)
        .collect::<String>();
    Err(format!("stable-diffusion.cpp завершился с ошибкой. {detail}").into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "downloads one official build and an image-model component"]
    fn installs_verified_map_engine_and_weights() -> Result<()> {
        let root = tempfile::tempdir()?;
        let build = builds()
            .iter()
            .find(|build| build.backend == "vulkan0")
            .ok_or("Missing Windows Vulkan build")?;
        let control = JobControl::default();
        let installed = build.install(root.path(), &control, |message| eprintln!("{message}"))?;
        assert!(installed.is_file());
        assert_eq!(build.install(root.path(), &control, |_| {})?, installed);
        let path = VAE.model_path(root.path());
        let url = format!("https://huggingface.co/{}?download=true", VAE.location);
        VAE.install(&url, &path, &control, |_| {})?;
        assert_eq!(fs::metadata(path)?.len(), VAE.bytes);
        Ok(())
    }

    #[test]
    #[ignore = "requires verified image weights and the Windows Vulkan renderer"]
    fn renders_all_map_models_through_vulkan() -> Result<()> {
        let root = PathBuf::from(
            std::env::var_os("WRITER_ARCHIVE_MAP_QA").ok_or("Missing test assets folder")?,
        );
        let engine = root.join("vulkan/sd-cli.exe");
        let control = JobControl::default();
        validate_engine(&engine, &control)?;
        for (index, model) in MODELS.iter().enumerate() {
            assert!(model.installed(&root), "missing model {}", model.name);
            let mut outline = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(256, 256, |x, y| {
                if y < 72 + x / 3 {
                    image::Rgb([240, 240, 240])
                } else {
                    image::Rgb([40, 40, 40])
                }
            }))
            .write_to(&mut outline, image::ImageFormat::Png)?;
            let profile = Profile {
                enabled: true,
                model: index,
                engine: Some(engine.clone()),
                backend: "vulkan0".into(),
            };
            let generated = render(
                &root, &profile,
                RenderInput {
                    positive: "Top-down map of a fictional mountain pass and medieval town, watercolor atlas, parchment, no labels".into(),
                    negative: "text, labels, photorealism".into(), outline: model.sketch.then(|| outline.into_inner()),
                    width: 512, height: 384, steps: 12,
                },
                &control, |message| eprintln!("{message}"),
            )?;
            let output = image::open(generated.path())?;
            assert_eq!((output.width(), output.height()), (512, 384));
            let output = output.into_rgb8();
            let first = output.get_pixel(0, 0);
            assert!(output.pixels().any(|pixel| pixel != first));
            fs::copy(generated.path(), root.join(format!("model-{index}.png")))?;
        }
        Ok(())
    }
}
