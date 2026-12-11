use crate::settings::Result;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use slint::ComponentHandle;
use std::{
    cmp::Ordering,
    fs,
    io::{Read, Write},
    path::PathBuf,
    time::{Duration, Instant},
};
use url::Url;

const LATEST: &str = "https://api.github.com/repos/Svetkrylov/writers-workshop/releases/latest";
const MAX_RELEASE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub title: String,
    pub notes: String,
    asset: Asset,
}

#[derive(Deserialize)]
struct ReleaseResponse {
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    assets: Vec<Asset>,
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(8)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(timeout))
        .build()
        .into()
}

fn compare_versions(first: &str, second: &str) -> Result<Ordering> {
    fn parse(value: &str) -> Result<(Vec<u64>, Vec<&str>)> {
        let value = value.trim().trim_start_matches(['v', 'V']);
        let value = value.split('+').next().unwrap_or(value);
        let (core, prerelease) = value
            .split_once('-')
            .map_or((value, ""), |(core, pre)| (core, pre));
        let numbers = core
            .split('.')
            .map(str::parse::<u64>)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| "GitHub вернул некорректный номер версии.")?;
        if numbers.is_empty() {
            return Err("GitHub вернул некорректный номер версии.".into());
        }
        Ok((
            numbers,
            prerelease
                .split('.')
                .filter(|part| !part.is_empty())
                .collect(),
        ))
    }
    let (mut first_numbers, first_pre) = parse(first)?;
    let (mut second_numbers, second_pre) = parse(second)?;
    let length = first_numbers.len().max(second_numbers.len());
    first_numbers.resize(length, 0);
    second_numbers.resize(length, 0);
    match first_numbers.cmp(&second_numbers) {
        Ordering::Equal => {}
        ordering => return Ok(ordering),
    }
    Ok(match (first_pre.is_empty(), second_pre.is_empty()) {
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => {
            for (first, second) in first_pre.iter().zip(&second_pre) {
                let ordering = match (first.parse::<u64>(), second.parse::<u64>()) {
                    (Ok(first), Ok(second)) => first.cmp(&second),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => first.cmp(second),
                };
                if ordering != Ordering::Equal {
                    return Ok(ordering);
                }
            }
            first_pre.len().cmp(&second_pre.len())
        }
    })
}

fn installer(response: &ReleaseResponse, version: &str) -> Result<Asset> {
    let android = cfg!(target_os = "android");
    let prefix = if android {
        format!("Writer-Workshop-{version}-Android11-arm64")
    } else {
        format!("Writer-Workshop-{version}-Windows-x64-Setup")
    };
    response
        .assets
        .iter()
        .filter(|asset| {
            asset
                .name
                .strip_prefix(&prefix)
                .is_some_and(|suffix| if android { suffix == ".apk" } else { matches!(suffix, ".exe" | "-Signed.exe") })
        })
        .min_by_key(|asset| asset.name.len())
        .cloned()
        .ok_or_else(|| if android {
            "В новом релизе нет APK Writer's Workshop для Android 11+ (arm64)."
        } else {
            "В новом релизе нет установщика Writer's Workshop для Windows x64."
        }.into())
}

fn parse_release(payload: &str, current: &str) -> Result<Option<Release>> {
    let response: ReleaseResponse = serde_json::from_str(payload)
        .map_err(|_| "GitHub вернул неизвестный формат сведений о релизе.")?;
    let version = response
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_owned();
    if compare_versions(&version, current)? != Ordering::Greater {
        return Ok(None);
    }
    let asset = installer(&response, &version)?;
    if !(2..=MAX_INSTALLER_BYTES).contains(&asset.size) {
        return Err("Установщик в релизе имеет недопустимый размер.".into());
    }
    let download = Url::parse(&asset.browser_download_url)?;
    if download.scheme() != "https" || download.host_str() != Some("github.com") {
        return Err("Релиз содержит неподдерживаемую ссылку на установщик.".into());
    }
    Ok(Some(Release {
        title: response
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map_or_else(|| format!("Writer's Workshop {version}"), str::to_owned),
        notes: crate::manuscript_projection::Projection::new(response.body.as_deref().unwrap_or(""))
            .text
            .trim()
            .to_owned(),
        version,
        asset,
    }))
}

pub fn latest(current: &str) -> Result<Option<Release>> {
    let mut response = agent(Duration::from_secs(30))
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header(
            "User-Agent",
            concat!("Writer-Workshop/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .map_err(|error| format!("Не удалось проверить обновления на GitHub: {error}"))?;
    let mut payload = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_RELEASE_BYTES + 1)
        .read_to_end(&mut payload)?;
    if payload.len() as u64 > MAX_RELEASE_BYTES {
        return Err("Ответ GitHub с описанием релиза слишком велик.".into());
    }
    parse_release(std::str::from_utf8(&payload)?, current)
}

pub fn download_installer(release: &Release, mut progress: impl FnMut(u64)) -> Result<PathBuf> {
    let expected = release
        .asset
        .digest
        .as_deref()
        .and_then(|value| value.strip_prefix("sha256:"))
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("GitHub не предоставил контрольную сумму SHA-256 установщика.")?;
    let mut response = agent(Duration::from_secs(30 * 60))
        .get(&release.asset.browser_download_url)
        .header("Accept", "application/octet-stream")
        .header(
            "User-Agent",
            concat!("Writer-Workshop/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .map_err(|error| format!("Не удалось скачать обновление: {error}"))?;
    #[cfg(target_os = "android")]
    let folder = crate::android::cache_directory()?.join("updates");
    #[cfg(not(target_os = "android"))]
    let folder = std::env::temp_dir().join("WriterWorkshopUpdates");
    fs::create_dir_all(&folder)?;
    let mut staging = tempfile::NamedTempFile::new_in(&folder)?;
    let mut digest = Sha256::new();
    let mut total = 0_u64;
    let mut buffer = vec![0_u8; 128 * 1024];
    let mut last = Instant::now();
    progress(0);
    loop {
        let count = response.body_mut().as_reader().read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > release.asset.size || total > MAX_INSTALLER_BYTES {
            return Err("Скачанный установщик превышает размер, указанный GitHub.".into());
        }
        digest.update(&buffer[..count]);
        staging.write_all(&buffer[..count])?;
        if last.elapsed() >= Duration::from_millis(250) {
            progress(total.saturating_mul(100) / release.asset.size);
            last = Instant::now();
        }
    }
    if total != release.asset.size {
        return Err("Загрузка обновления прервана: размер файла не совпадает с GitHub.".into());
    }
    let actual: String = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if !actual.eq_ignore_ascii_case(expected) {
        return Err("Контрольная сумма установщика не совпадает с GitHub.".into());
    }
    staging.as_file_mut().sync_all()?;
    let mut header = [0_u8; 4];
    staging.reopen()?.read_exact(&mut header)?;
    let valid = if cfg!(target_os = "android") {
        header.starts_with(b"PK\x03\x04")
    } else {
        header.starts_with(b"MZ")
    };
    if !valid {
        return Err(if cfg!(target_os = "android") {
            "Скачанный файл не является пакетом APK."
        } else {
            "Скачанный файл не является установщиком Windows."
        }.into());
    }
    let target = folder.join(format!(
        "Writer-Workshop-{}-{}.{}",
        release.version,
        uuid::Uuid::new_v4().simple(),
        if cfg!(target_os = "android") { "apk" } else { "exe" }
    ));
    staging.persist_noclobber(&target)?;
    progress(100);
    Ok(target)
}

pub struct UpdateJob {
    receiver: std::sync::mpsc::Receiver<UpdateEvent>,
}

enum UpdateEvent {
    Checked {
        result: std::result::Result<Option<Release>, String>,
        notify: bool,
    },
    Downloaded(std::result::Result<PathBuf, String>),
    Progress(u64),
}

impl crate::App {
    pub fn check_updates(&mut self, window: &crate::ArchiveWindow, notify: bool) {
        if window.get_update_busy() {
            return;
        }
        self.available_update = None;
        window.set_update_notification_open(false);
        window.set_update_available(false);
        window.set_update_busy(true);
        window.set_update_installing(false);
        window.set_update_status(crate::i18n::text("Проверка обновлений на GitHub…").into());
        window.set_update_notes("".into());
        let (sender, receiver) = std::sync::mpsc::channel();
        self.update_job = Some(UpdateJob { receiver });
        std::thread::spawn(move || {
            let result = latest(env!("CARGO_PKG_VERSION")).map_err(|error| error.to_string());
            let _ = sender.send(UpdateEvent::Checked { result, notify });
        });
    }

    pub fn install_update(&mut self, window: &crate::ArchiveWindow) -> Result<()> {
        if window.get_update_busy() {
            return Ok(());
        }
        if self.local_job.is_some() {
            return Err(
                "Дождитесь завершения или отмените задачу языковой модели перед обновлением."
                    .into(),
            );
        }
        self.ensure_transfer_idle()?;
        let release = self
            .available_update
            .clone()
            .ok_or("Сначала проверьте обновления.")?;
        window.set_update_busy(true);
        window.set_update_installing(true);
        window.set_update_status(crate::i18n::text("Загрузка обновления с GitHub…").into());
        let (sender, receiver) = std::sync::mpsc::channel();
        self.update_job = Some(UpdateJob { receiver });
        std::thread::spawn(move || {
            let progress = sender.clone();
            let result = download_installer(&release, |percent| {
                let _ = progress.send(UpdateEvent::Progress(percent));
            })
            .map_err(|error| error.to_string());
            let _ = sender.send(UpdateEvent::Downloaded(result));
        });
        Ok(())
    }

    pub fn poll_updates(&mut self, window: &crate::ArchiveWindow) {
        loop {
            let event = {
                let Some(job) = &self.update_job else { return };
                match job.receiver.try_recv() {
                    Ok(event) => event,
                    Err(std::sync::mpsc::TryRecvError::Empty) => return,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        self.update_job = None;
                        window.set_update_busy(false);
                        window.set_update_installing(false);
                        window.set_update_status(
                            crate::i18n::text("Задача обновления неожиданно завершилась.").into(),
                        );
                        return;
                    }
                }
            };
            match event {
                UpdateEvent::Progress(percent) => {
                    window.set_update_status(
                        crate::i18n::text(&format!("Загрузка обновления · {percent}%")).into(),
                    );
                }
                UpdateEvent::Checked { result, notify } => {
                    self.update_job = None;
                    window.set_update_busy(false);
                    match result {
                        Ok(Some(release)) => {
                            window.set_update_version(release.version.clone().into());
                            window.set_update_title(release.title.clone().into());
                            window.set_update_notes(if release.notes.is_empty() {
                                crate::i18n::text(
                                    "Автор не добавил описание изменений к этому релизу.",
                                )
                                .into()
                            } else {
                                release.notes.clone().into()
                            });
                            window.set_update_available(true);
                            window.set_update_status(
                                crate::i18n::text(&format!(
                                    "Доступна версия {}. Настройки и проекты сохранятся.",
                                    release.version
                                ))
                                .into(),
                            );
                            self.available_update = Some(release);
                            window.set_update_notification_open(notify);
                        }
                        Ok(None) => {
                            window.set_update_available(false);
                            window.set_update_status(
                                crate::i18n::text(&format!(
                                    "Обновлений нет. Установлена последняя версия {}.",
                                    env!("CARGO_PKG_VERSION")
                                ))
                                .into(),
                            );
                        }
                        Err(error) => {
                            window.set_update_available(false);
                            window.set_update_status(crate::i18n::text(&error).into());
                        }
                    }
                }
                UpdateEvent::Downloaded(result) => {
                    self.update_job = None;
                    match result {
                        Err(error) => {
                            window.set_update_busy(false);
                            window.set_update_installing(false);
                            window.set_update_status(crate::i18n::text(&error).into());
                        }
                        Ok(installer) => {
                            window.set_update_status(
                                crate::i18n::text("Сохранение работы и запуск установщика…").into(),
                            );
                            let result = (|| -> Result<()> {
                                if self.local_job.is_some() {
                                    return Err("Дождитесь завершения задачи языковой модели перед обновлением.".into());
                                }
                                self.ensure_transfer_idle()?;
                                self.flush_writing(window)?;
                                launch_installer(&installer)
                            })();
                            if let Err(error) = result {
                                window.set_update_busy(false);
                                window.set_update_installing(false);
                                window.set_update_status(
                                    crate::i18n::text(&error.to_string()).into(),
                                );
                                return;
                            }
                            let _ = window.hide();
                            let _ = slint::quit_event_loop();
                            return;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
pub fn launch_installer(installer: &std::path::Path) -> Result<()> {
    std::process::Command::new(installer)
        .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .spawn()?;
    Ok(())
}

#[cfg(target_os = "android")]
pub fn launch_installer(installer: &std::path::Path) -> Result<()> {
    crate::android::install_package(installer)
}

#[cfg(not(any(windows, target_os = "android")))]
pub fn launch_installer(_installer: &std::path::Path) -> Result<()> {
    Err("Автоматическая установка обновления доступна только в Windows.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(version: &str, asset: &str) -> String {
        serde_json::json!({
            "tag_name": version,
            "name": "Новая версия",
            "body": "- **Добавлен поиск**\n- Улучшены обновления.",
            "html_url": "https://github.com/Svetkrylov/writers-workshop/releases",
            "assets": [{"name": asset, "browser_download_url": format!("https://github.com/Svetkrylov/writers-workshop/releases/download/{version}/{asset}"), "size": 1024, "digest": null}]
        }).to_string()
    }

    #[test]
    fn compares_stable_numeric_and_prerelease_versions() -> Result<()> {
        assert_eq!(compare_versions("0.3.14", "0.3.9")?, Ordering::Greater);
        assert_eq!(compare_versions("v0.10.0", "0.9.9")?, Ordering::Greater);
        assert_eq!(compare_versions("0.3.14", "0.3.14")?, Ordering::Equal);
        assert_eq!(compare_versions("0.3.14-rc.1", "0.3.14")?, Ordering::Less);
        assert_eq!(
            compare_versions("0.3.14-rc.2", "0.3.14-rc.1")?,
            Ordering::Greater
        );
        Ok(())
    }

    #[test]
    fn accepts_only_a_newer_release_with_the_expected_windows_asset() -> Result<()> {
        let release = parse_release(
            &payload("v0.4.0", "Writer-Workshop-0.4.0-Windows-x64-Setup.exe"),
            "0.3.14",
        )?
        .unwrap();
        assert_eq!(release.version, "0.4.0");
        assert_eq!(release.title, "Новая версия");
        assert!(release.notes.contains("поиск"));
        assert!(release.notes.contains("• Добавлен поиск"));
        assert!(!release.notes.contains("**"));
        assert!(parse_release(
            &payload("0.3.14", "Writer-Workshop-0.3.14-Windows-x64-Setup.exe"),
            "0.3.14"
        )?
        .is_none());
        assert!(parse_release(&payload("0.4.0", "other.exe"), "0.3.14").is_err());
        Ok(())
    }

    #[test]
    fn refuses_to_download_an_installer_without_a_valid_digest() -> Result<()> {
        let payload = payload("v0.4.0", "Writer-Workshop-0.4.0-Windows-x64-Setup.exe");
        let mut release = parse_release(&payload, "0.3.15")?.unwrap();
        for digest in [None, Some("sha256:1234".to_owned())] {
            release.asset.digest = digest;
            let error = download_installer(&release, |_| {}).unwrap_err();
            assert!(error.to_string().contains("SHA-256"));
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn shows_and_dismisses_startup_update_notice() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (window, app) = crate::open_window(temp.path().join("data"), &temp.path().join("config"))?;
        window.show()?;
        window.window().set_size(slint::LogicalSize::new(1000.0, 700.0));
        let release = parse_release(
            &payload("v0.4.0", "Writer-Workshop-0.4.0-Windows-x64-Setup.exe"),
            env!("CARGO_PKG_VERSION"),
        )?
        .unwrap();
        let check = |notify, result| {
            let (sender, receiver) = std::sync::mpsc::channel();
            sender.send(UpdateEvent::Checked { result, notify }).unwrap();
            let mut app = app.borrow_mut();
            app.update_job = Some(UpdateJob { receiver });
            app.poll_updates(&window);
        };
        check(true, Err("offline".to_owned()));
        assert!(!window.get_update_notification_open());
        check(false, Ok(Some(release.clone())));
        assert!(window.get_update_available());
        assert!(!window.get_update_notification_open());
        check(true, Ok(Some(release)));
        assert!(window.get_update_notification_open());
        assert_eq!(window.get_update_version(), "0.4.0");
        crate::desktop_test::snapshot(&window, "update-notice-short.png")?;

        let long_notes = (1..=24)
            .map(|index| format!("• Изменение {index} с подробным описанием."))
            .collect::<Vec<_>>()
            .join("\n");
        window.set_update_notes(long_notes.into());
        crate::desktop_test::snapshot(&window, "update-notice-long.png")?;
        crate::desktop_test::drag(&window, &[(955.0, 319.0)]);
        assert!(!window.get_update_notification_open());
        assert!(window.get_update_available());
        Ok(())
    }

    #[test]
    #[ignore = "queries the public GitHub release API"]
    fn reads_the_real_latest_release() -> Result<()> {
        let release = latest("0.0.0")?;
        let release = release.expect("the project has a published release");
        assert!(!release.version.is_empty());
        assert!(release
            .asset
            .browser_download_url
            .starts_with("https://github.com/"));
        Ok(())
    }
}
