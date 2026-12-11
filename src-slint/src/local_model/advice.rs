use super::{
    capture_command, command, gguf, model_args, validate_context, JobControl, LocalProfile,
    CONTEXT_MAX, CONTEXT_STEP,
};
use crate::settings::Result;
use std::{path::Path, time::Duration};

#[cfg(any(target_os = "windows", target_os = "macos"))]
const MIB: u64 = 1024 * 1024;
const RAM_RESERVE: u64 = 1024;

pub struct Assessment {
    pub summary: String,
    pub recommended: Option<LocalProfile>,
}

pub(super) struct Gpu {
    pub id: String,
    name: String,
    total: Option<u64>,
    pub(super) available: Option<u64>,
}

impl Gpu {
    pub(super) fn reserve_mib(&self, reserve: u8) -> u64 {
        if reserve == 0 {
            return 1024;
        }
        self.total
            .map_or(1024, |total| (total * u64::from(reserve)).div_ceil(100))
    }
}

#[derive(Default)]
struct Ram {
    total: Option<u64>,
    available: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
struct Memory {
    ram: u64,
    vram: u64,
}

pub(super) fn find_gpu(engine: &Path, control: &JobControl) -> Result<Option<Gpu>> {
    let (success, output) = capture_command(
        command(engine).arg("--list-devices"),
        control,
        Duration::from_secs(15),
    )?;
    Ok(success.then(|| parse_gpu(&output)).flatten())
}

fn parse_gpu(output: &str) -> Option<Gpu> {
    output
        .lines()
        .skip_while(|line| !line.to_ascii_lowercase().contains("available devices:"))
        .skip(1)
        .filter_map(|line| line.trim().split_once(':'))
        .find_map(|(id, description)| {
            if id.is_empty()
                || id.eq_ignore_ascii_case("CPU")
                || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return None;
            }
            let (name, memory) = description
                .trim()
                .rsplit_once(" (")
                .unwrap_or((description.trim(), ""));
            let mut numbers = memory.trim_end_matches(')').split(',').map(|part| {
                part.split_whitespace()
                    .next()
                    .and_then(|value| value.parse::<u64>().ok())
            });
            Some(Gpu {
                id: id.into(),
                name: name.into(),
                total: numbers.next().flatten().filter(|value| *value > 0),
                available: numbers.next().flatten(),
            })
        })
}

fn parse_memory(output: &str, gpu: Option<&Gpu>) -> Option<Memory> {
    let mut ram = None;
    let mut vram = gpu.is_none().then_some(0);
    for line in output
        .lines()
        .filter(|line| line.contains("common_memory_breakdown_print:"))
    {
        let mut columns = line.split('|').skip(1);
        let Some((device, values)) = columns.next().zip(columns.next()) else {
            continue;
        };
        let Some(device) = device.trim().strip_prefix("- ") else {
            continue;
        };
        if device == "Host" {
            ram = values
                .split_once('=')
                .and_then(|(size, _)| size.trim().parse().ok());
        } else if gpu.is_some_and(|gpu| device.split_whitespace().next() == Some(&gpu.id)) {
            vram = values
                .split_once('(')
                .and_then(|(_, data)| data.split_once('='))
                .and_then(|(size, _)| size.trim().parse().ok());
        }
        if let Some((ram, vram)) = ram.zip(vram) {
            return Some(Memory { ram, vram });
        }
    }
    None
}

fn suggest(
    engine: &Path,
    profile: &LocalProfile,
    gpu: Option<&Gpu>,
    control: &JobControl,
) -> Result<Option<Memory>> {
    let flags = profile.launch_flags()?;
    let mut process = command(engine);
    process.args(["--offline", "--verbose"]);
    model_args(
        &mut process,
        &profile.model,
        profile.context,
        1,
        gpu,
        profile,
        &flags,
        super::lean_gpu_loading(&profile.model, gpu, profile, &flags),
    );
    let result = capture_command(&mut process, control, Duration::from_secs(25));
    control.check()?;
    Ok(result
        .ok()
        .and_then(|(_, output)| parse_memory(&output, gpu)))
}

fn gib(mib: u64) -> String {
    let metric = format!("{:.1} ГиБ", mib as f64 / 1024.0);
    let translated = crate::i18n::text(&metric);
    if translated == metric {
        metric.replace('.', ",")
    } else {
        translated
    }
}

fn budget(total: Option<u64>, available: Option<u64>) -> Option<u64> {
    available.or_else(|| total.map(|total| total.saturating_mul(4) / 5))
}

fn fits(memory: &Memory, ram: &Ram, gpu: Option<&Gpu>, unified: bool, reserve: u8) -> bool {
    let host = memory.ram + if unified { memory.vram } else { 0 };
    let host_fits = budget(ram.total, ram.available)
        .is_none_or(|available| host <= available.saturating_sub(RAM_RESERVE));
    let device_fits = gpu.is_none_or(|gpu| {
        budget(gpu.total, gpu.available).is_none_or(|available| {
            memory.vram <= available.saturating_sub(gpu.reserve_mib(reserve))
        })
    });
    host_fits && device_fits
}

impl Memory {
    fn label(&self, unified: bool) -> String {
        let shared = if unified && self.vram > 0 {
            format!(" · общий пул ≈ {}", gib(self.ram + self.vram))
        } else {
            String::new()
        };
        format!(
            "RAM ≈ {} · VRAM ≈ {}{shared}",
            gib(self.ram),
            gib(self.vram)
        )
    }
}

pub fn assess(profile: &LocalProfile, control: &JobControl) -> Result<Assessment> {
    let mut current = profile.clone();
    validate_context(current.context)?;
    current.launch_flags()?;
    let engine = super::validate_server(&current.server)?;
    current.model = super::validate_model(&current.model)?;
    let model_limit = gguf::context_length(&current.model).unwrap_or(CONTEXT_MAX);
    current.context = current.context.min(model_limit);
    let ram = system_ram();
    let threads = std::thread::available_parallelism().map_or(2, |value| value.get());
    let gpu = find_gpu(&engine, control).unwrap_or(None);
    control.check()?;
    let unified = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let gpu_label = gpu.as_ref().map_or_else(
        || crate::i18n::text("GPU не обнаружен выбранной сборкой"),
        |gpu| {
            format!(
                "{} · VRAM {}",
                gpu.name,
                memory_available(gpu.total, gpu.available)
            )
        },
    );
    let mut summary = format!(
        "Логических потоков CPU — {threads} · RAM {}\n{gpu_label}",
        memory_available(ram.total, ram.available)
    );
    let helper = engine.with_file_name(if cfg!(windows) {
        "llama-fit-params.exe"
    } else {
        "llama-fit-params"
    });
    if !helper.is_file() {
        summary.push_str("\nДля оценки буферов и подбора профиля нужен llama-fit-params из той же сборки. Установите полный комплект llama.cpp.");
        return Ok(Assessment {
            summary,
            recommended: None,
        });
    }
    let device = if current.gpu { gpu.as_ref() } else { None };
    if current.gpu && device.is_none() {
        summary.push_str("\nТекущий профиль GPU недоступен. Проверьте драйвер или выберите CPU.");
    } else if let Some(memory) = suggest(&helper, &current, device, control)? {
        let reserve = if fits(&memory, &ram, device, unified, current.reserve) {
            ""
        } else {
            " · мало свободной памяти"
        };
        let reserve = crate::i18n::text(reserve);
        summary.push_str(&format!(
            "\nТекущий профиль · {} токенов · {}{reserve}",
            current.context,
            memory.label(unified)
        ));
    } else {
        summary.push_str(
            "\nНе удалось оценить текущий профиль. Проверьте флаги, формат GGUF и версию сборки.",
        );
    }
    // Keep an explicitly selected long window when it fits. A smaller starting point leaves room for other apps.
    let starting_context = super::normalize_context(profile.context);
    let selectable_limit = model_limit / CONTEXT_STEP * CONTEXT_STEP;
    let mut recommended = None;
    for device in gpu
        .as_ref()
        .into_iter()
        .map(Some)
        .chain(std::iter::once(None))
    {
        let is_gpu = device.is_some();
        let mut candidate = current.clone();
        candidate.gpu = is_gpu;
        candidate.cache = "q8_0".into();
        let (batch, micro) = if is_gpu { (512, 128) } else { (384, 96) };
        candidate.flags = format!(
            "--threads {}\n--threads-batch {}\n--batch-size {batch}\n--ubatch-size {micro}",
            (threads / 2).clamp(1, 32),
            super::thread_budget(threads as u32, candidate.reserve),
        );
        let top = starting_context;
        let mut last = None;
        for context in
            [top, top.min(16_384), top.min(8192), 4096].map(|size| size.min(selectable_limit))
        {
            if context < 4096 || last == Some(context) {
                continue;
            }
            last = Some(context);
            candidate.context = context;
            let memory = suggest(&helper, &candidate, device, control)?;
            if let Some(memory) =
                memory.filter(|memory| fits(memory, &ram, device, unified, candidate.reserve))
            {
                summary.push_str(&format!(
                    "\nРекомендация · {} · {} токенов · {} · {}",
                    if is_gpu { "GPU" } else { "CPU" },
                    context,
                    candidate.cache.to_uppercase(),
                    memory.label(unified)
                ));
                recommended = Some(candidate);
                break;
            }
        }
        if recommended.is_some() {
            break;
        }
    }
    if recommended.is_none() {
        summary.push_str("\nПодходящий профиль не найден. Попробуйте меньший квант весов, модель меньшего размера или освободите память.");
    }
    summary.push_str("\nОценка llama.cpp учитывает веса, KV-кэш и вычислительные буферы. Потребление при запуске может отличаться.");
    Ok(Assessment {
        summary,
        recommended,
    })
}

fn memory_available(total: Option<u64>, available: Option<u64>) -> String {
    match (total, available) {
        (Some(total), Some(available)) => {
            crate::i18n::text(&format!("{} из {} свободно", gib(available), gib(total)))
        }
        (Some(total), None) => crate::i18n::text(&format!("{} всего", gib(total))),
        (None, Some(available)) => crate::i18n::text(&format!("{} свободно", gib(available))),
        (None, None) => crate::i18n::text("объём не определён"),
    }
}

#[cfg(target_os = "windows")]
fn system_ram() -> Ram {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // The structure contains its byte length and remains live and writable for this Win32 call.
    if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 {
        Ram {
            total: Some(status.ullTotalPhys / MIB),
            available: Some(status.ullAvailPhys / MIB),
        }
    } else {
        Ram::default()
    }
}

#[cfg(target_os = "linux")]
fn system_ram() -> Ram {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mib = |name| {
        text.lines().find_map(|line| {
            line.strip_prefix(name)?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
                .map(|kb| kb / 1024)
        })
    };
    Ram {
        total: mib("MemTotal:"),
        available: mib("MemAvailable:"),
    }
}

#[cfg(target_os = "macos")]
fn system_ram() -> Ram {
    let total = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            String::from_utf8_lossy(&output.stdout)
                .trim()
                .parse::<u64>()
                .ok()
        })
        .map(|bytes| bytes / MIB);
    Ram {
        total,
        available: None,
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn system_ram() -> Ram {
    Ram::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_discrete_and_cpu_memory_from_llama_cpp_report() {
        let gpu = parse_gpu(
            "Available devices:\n  Vulkan0: AMD Radeon RX 9070 XT (16304 MiB, 15419 MiB free)",
        )
        .unwrap();
        assert_eq!(gpu.id, "Vulkan0");
        assert_eq!(gpu.available, Some(15419));
        let host = "common_memory_breakdown_print: | - Host | 915 = 787 + 0 + 127 |";
        let device = "common_memory_breakdown_print: | - Vulkan0 (RX 9070 XT) | 16304 = 15419 + (9865 = 8136 + 1089 + 639) + -8980 |";
        assert_eq!(parse_memory(host, None), Some(Memory { ram: 915, vram: 0 }));
        assert_eq!(
            parse_memory(&format!("{device}\n{host}"), Some(&gpu)),
            Some(Memory {
                ram: 915,
                vram: 9865
            })
        );
        assert_eq!(parse_memory(host, Some(&gpu)), None);
    }

    #[test]
    #[ignore = "requires a local llama.cpp bundle, GGUF, and compatible GPU"]
    fn real_hardware_assessment_and_flagged_launch() -> Result<()> {
        let mut profile = LocalProfile {
            server: std::env::var_os("WRITER_ARCHIVE_TEST_LLAMA")
                .ok_or("Missing test llama-server")?
                .into(),
            model: std::env::var_os("WRITER_ARCHIVE_TEST_GGUF")
                .ok_or("Missing test GGUF")?
                .into(),
            flags: "--threads 6\n--threads-batch 12\n--batch-size 1024\n--ubatch-size 256".into(),
            ..LocalProfile::default()
        };
        let control = JobControl::default();
        let cpu = assess(&profile, &control)?;
        println!("CPU\n{}", cpu.summary);
        assert!(cpu
            .summary
            .contains("Текущий профиль · 40960 токенов · RAM ≈"));
        assert!(cpu.summary.contains("VRAM ≈ 0,0 ГиБ"));

        profile.gpu = true;
        profile.context = 96 * 1024;
        profile.cache = "q8_0".into();
        let gpu = assess(&profile, &control)?;
        println!("GPU\n{}", gpu.summary);
        assert!(gpu
            .summary
            .contains("Текущий профиль · 98304 токенов · RAM ≈"));
        let recommended = gpu
            .recommended
            .ok_or("A GPU recommendation should fit the test hardware")?;
        assert!(recommended.gpu);
        use crate::connections::{self, Service};
        let server = super::super::Server::open(&recommended, &control)?;
        assert_eq!(server.context, recommended.context);
        let endpoint = connections::endpoint(&format!("{}/v1", server.base))?;
        let model = super::super::ALIAS;
        let models = connections::probe(
            Service::Api,
            endpoint.clone(),
            "",
            &server.secret,
            model,
            false,
        )?;
        assert!(models.contains("найдена"), "{models}");
        let completion =
            connections::probe(Service::Api, endpoint, "", &server.secret, model, true)?;
        println!("{models}\n{completion}");
        assert!(completion.contains("ответила"), "{completion}");
        Ok(())
    }
}
