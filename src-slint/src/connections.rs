use crate::{
    analysis_checkpoint::{AnalysisCheckpoint, CheckpointKey},
    local_model::JobControl,
    settings::Result,
};
use base64::Engine;
use serde_json::{json, Value};
use std::{io::Read, num::NonZeroU32, time::Duration};
use url::{Host, Url};
use writer_archive_core::{
    analysis::{
        pipeline::{
            self, AnalysisDraft, AnalysisInference, AnalysisOptions, AnalysisPreset,
            AnalysisScope, InferenceRequest, MAX_FRAGMENT_KIB,
        },
        AnalysisLanguage, PromptOverrides,
    },
    model::World,
};

const REMOTE_ANALYSIS_MAX_TOKENS: u32 = 3072;
const LONG_FRAGMENT_ANALYSIS_MAX_TOKENS: u32 = 6144;
const LOOPBACK_ANALYSIS_MAX_TOKENS: u32 = 8192;

#[derive(Clone, Copy)]
pub enum Service {
    WebDav,
    Api,
}

impl Service {
    fn name(self) -> &'static str {
        match self {
            Self::WebDav => "WebDAV",
            Self::Api => "API",
        }
    }
}

pub fn endpoint(value: &str) -> Result<Url> {
    let url = Url::parse(value.trim()).map_err(|_| "Укажите полный URL подключения.")?;
    if url.host().is_none() {
        return Err("В URL отсутствует адрес сервера.".into());
    }
    if url.scheme() != "https" && !(url.scheme() == "http" && is_loopback(&url)) {
        return Err("Для удалённого сервера используйте HTTPS. HTTP доступен на localhost.".into());
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Введите URL отдельно от логина, ключа запроса и фрагмента.".into());
    }
    Ok(url)
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

// Only an explicitly supplied /responses path selects the Responses protocol.
fn uses_responses(url: &Url) -> bool {
    url.path().trim_end_matches('/').ends_with("/responses")
}

fn api_route(mut url: Url, route: &str) -> Url {
    let path = url.path().trim_end_matches('/');
    let base = path
        .strip_suffix("/chat/completions")
        .or_else(|| path.strip_suffix("/responses"))
        .unwrap_or(path);
    url.set_path(&format!("{base}/{route}"));
    url
}

#[cfg(test)]
pub(crate) fn test_endpoint() -> Result<Url> {
    endpoint(&std::env::var("WORLD_API_URL")?)
}

#[cfg(test)]
pub(crate) fn test_api() -> Result<(Url, String)> {
    let model = std::env::var("WORLD_API_MODEL")?;
    if model.trim().is_empty() {
        return Err("Missing test model ID".into());
    }
    Ok((test_endpoint()?, model.trim().to_owned()))
}

fn secret_name(service: Service, url: &Url, account: &str) -> String {
    format!("{} · {} · {}", service.name(), url, account)
}

#[cfg(not(target_os = "android"))]
fn credential(service: Service, url: &Url, account: &str) -> Result<keyring::Entry> {
    Ok(keyring::Entry::new("Archive.Writer.Slint", &secret_name(service, url, account))?)
}

#[cfg(not(target_os = "android"))]
pub fn remember_secret(service: Service, url: &Url, account: &str, secret: &str) -> Result<()> {
    if !secret.is_empty() {
        credential(service, url, account)?
            .set_password(secret)
            .map_err(|_| "Не удалось сохранить ключ в системном хранилище.")?;
    }
    Ok(())
}

#[cfg(target_os = "android")]
pub fn remember_secret(service: Service, url: &Url, account: &str, secret: &str) -> Result<()> {
    if !secret.is_empty() {
        crate::android::write_secret(&secret_name(service, url, account), secret)?;
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
pub fn forget_secret(service: Service, url: &Url, account: &str) -> Result<()> {
    match credential(service, url, account)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err("Не удалось удалить ключ из системного хранилища.".into()),
    }
}

#[cfg(target_os = "android")]
pub fn forget_secret(service: Service, url: &Url, account: &str) -> Result<()> {
    crate::android::delete_secret(&secret_name(service, url, account))
}

#[cfg(not(target_os = "android"))]
fn saved_secret(service: Service, url: &Url, account: &str) -> Result<String> {
    match credential(service, url, account)?.get_password() {
        Ok(value) => Ok(value),
        Err(keyring::Error::NoEntry) => Ok(String::new()),
        Err(_) => {
            Err("Системное хранилище ключей недоступно. Проверьте сохранённое подключение.".into())
        }
    }
}

#[cfg(target_os = "android")]
fn saved_secret(service: Service, url: &Url, account: &str) -> Result<String> {
    crate::android::read_secret(&secret_name(service, url, account))
}

pub fn probe(
    service: Service,
    mut url: Url,
    account: &str,
    secret: &str,
    model: &str,
    completion: bool,
) -> Result<String> {
    let completion = completion && matches!(service, Service::Api);
    let responses = completion && uses_responses(&url);
    if completion && model.trim().is_empty() {
        return Err("Для проверки ответа укажите идентификатор модели.".into());
    }
    let saved;
    let secret = if secret.is_empty() {
        saved = saved_secret(service, &url, account)?;
        saved.as_str()
    } else {
        secret
    };
    let mut config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(if completion { 30 } else { 8 })))
        .max_redirects(0)
        .allow_non_standard_methods(matches!(service, Service::WebDav))
        .http_status_as_error(false);
    if is_loopback(&url) {
        config = config.proxy(None);
    }
    let agent: ureq::Agent = config.build().into();
    let mut response = match service {
        Service::WebDav => {
            let mut request = ureq::http::Request::builder()
                .method("PROPFIND")
                .uri(url.as_str())
                .header("Depth", "0")
                .header("Content-Type", "application/xml");
            if !account.is_empty() || !secret.is_empty() {
                let credentials =
                    base64::engine::general_purpose::STANDARD.encode(format!("{account}:{secret}"));
                request = request.header("Authorization", format!("Basic {credentials}"));
            }
            let response = agent
                .run(
                    request
                        .body("<propfind xmlns=\"DAV:\"><prop><resourcetype/></prop></propfind>")?,
                )
                .map_err(|_| {
                    "Сервер WebDAV недоступен или проверка заняла слишком много времени."
                })?;
            if response.status().as_u16() == 207 {
                return Ok("WebDAV отвечает на PROPFIND. Файлы проекта не передавались.".into());
            }
            return Err(status_error(Service::WebDav, response.status().as_u16()));
        }
        Service::Api => {
            let route = if responses {
                "responses"
            } else if completion {
                "chat/completions"
            } else {
                "models"
            };
            url = api_route(url, route);
            let auth = format!("Bearer {secret}");
            if completion {
                let mut request = agent.post(url.as_str());
                if !secret.is_empty() {
                    request = request.header("Authorization", &auth);
                }
                let check = "Connection test. Reply with ARCHIVE_OK.";
                let payload = if responses {
                    json!({"model": model.trim(), "input": check, "max_output_tokens": 64, "store": false})
                } else {
                    json!({
                        "model": model.trim(), "stream": false, "max_tokens": 64,
                        "messages": [{"role": "user", "content": check}]
                    })
                };
                request.send_json(payload)
            } else {
                let mut request = agent.get(url.as_str());
                if !secret.is_empty() {
                    request = request.header("Authorization", &auth);
                }
                request.call()
            }
            .map_err(|_| "Сервер API недоступен или проверка заняла слишком много времени.")?
        }
    };
    if !response.status().is_success() {
        return Err(status_error(Service::Api, response.status().as_u16()));
    }
    let data = api_json(&mut response)?;
    if completion {
        let content = if responses {
            response_text(&data)
        } else {
            data["choices"][0]["message"]["content"].as_str().unwrap_or_default().to_owned()
        };
        if content.trim().is_empty() {
            return Err("В пробном ответе API нет текста. Проверьте доступность модели и лимит ответа.".into());
        }
        return Ok(if content.contains("ARCHIVE_OK") {
            format!("Модель «{model}» ответила на проверочный запрос.")
        } else {
            format!("Модель «{model}» вернула текст, контрольный ответ отличается от ожидаемого.")
        });
    }
    let models = data
        .get("data")
        .and_then(serde_json::Value::as_array)
        .ok_or("В ответе /models не найден список моделей.")?;
    if model.is_empty() {
        Ok(format!("API отвечает. В списке {} моделей.", models.len()))
    } else if models
        .iter()
        .any(|item| item.get("id").and_then(serde_json::Value::as_str) == Some(model))
    {
        Ok(format!("API отвечает. Модель «{model}» найдена."))
    } else {
        Ok(format!(
            "API отвечает. Модель «{model}» отсутствует в списке."
        ))
    }
}

fn api_json(response: &mut ureq::http::Response<ureq::Body>) -> Result<Value> {
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(1024 * 1024 + 1)
        .read_to_end(&mut body)?;
    if body.len() > 1024 * 1024 {
        return Err("Ответ API превышает 1 МБ.".into());
    }
    serde_json::from_slice(&body)
        .map_err(|_| "Сервер API вернул ответ с неизвестным форматом.".into())
}

pub fn map_prompt(
    url: Url,
    model: &str,
    context: &crate::map_prompt::MapContext,
) -> Result<crate::map_prompt::MapPrompt> {
    let secret = saved_secret(Service::Api, &url, "")?;
    let client = ChatClient::new(url);
    let result = client.complete(
        model.trim(),
        &secret,
        &crate::i18n::text(crate::map_prompt::INSTRUCTION),
        &serde_json::to_string(context)?,
        None,
    )?;
    crate::map_prompt::parse(&result)
}

pub struct AnalysisRequest<'a> {
    pub checkpoint: Option<&'a AnalysisCheckpoint>,
    pub body: &'a str,
    pub prompts: &'a PromptOverrides,
    pub world: Option<&'a World>,
    pub language: AnalysisLanguage,
    pub options: AnalysisOptions,
    pub scope: &'a AnalysisScope,
    pub max_tokens: Option<NonZeroU32>,
}

pub fn analyze(
    url: Url,
    model: &str,
    request: AnalysisRequest<'_>,
    control: &JobControl,
    progress: impl FnMut(String),
) -> Result<AnalysisDraft> {
    let secret = saved_secret(Service::Api, &url, "")?;
    analyze_with_client(
        &ChatClient::new(url),
        model,
        &secret,
        request,
        control,
        progress,
    )
}

fn analyze_with_client(
    client: &ChatClient,
    model: &str,
    secret: &str,
    request: AnalysisRequest<'_>,
    control: &JobControl,
    progress: impl FnMut(String),
) -> Result<AnalysisDraft> {
    control.checkpoint()?;
    let max_tokens = request.max_tokens.map(NonZeroU32::get).unwrap_or_else(|| {
        if is_loopback(&client.url) {
            LOOPBACK_ANALYSIS_MAX_TOKENS
        } else if request.options.preset == AnalysisPreset::Quick
            && request
                .options
                .fragment_kib
                .is_some_and(|size| size > MAX_FRAGMENT_KIB)
        {
            LONG_FRAGMENT_ANALYSIS_MAX_TOKENS
        } else {
            REMOTE_ANALYSIS_MAX_TOKENS
        }
    });
    let mut inference = ApiInference {
        transport: AnalysisTransport {
            client,
            model,
            secret,
            control,
            max_tokens,
            automatic_tokens: request.max_tokens.is_none(),
        },
        checkpoint: request.checkpoint,
        progress,
        parallel: !is_loopback(&client.url),
    };
    let draft = pipeline::analyze_scoped_with_inference(
        request.body,
        request.prompts,
        None,
        request.world,
        request.language,
        request.options,
        request.scope,
        &mut inference,
    )?;
    control.checkpoint()?;
    Ok(draft)
}

struct AnalysisTransport<'a> {
    client: &'a ChatClient,
    model: &'a str,
    secret: &'a str,
    control: &'a JobControl,
    max_tokens: u32,
    automatic_tokens: bool,
}

impl AnalysisTransport<'_> {
    fn send(&self, request: InferenceRequest<'_>) -> Result<Value> {
        self.control.check()?;
        let system = format!(
            "{}\n\nReturn a JSON object matching this schema:\n{}",
            request.prompt, request.schema
        );
        let user = pipeline::request_json(request.input)?;
        let result = complete_analysis(
            self.max_tokens,
            self.automatic_tokens,
            self.control,
            |limit| {
                self.client
                    .complete(self.model, self.secret, &system, &user, Some(limit))
            },
        )?;
        let content = result.trim();
        let content = content
            .strip_prefix("```json")
            .or_else(|| content.strip_prefix("```"))
            .and_then(|code| code.strip_suffix("```"))
            .unwrap_or(content)
            .trim();
        let value: Value = serde_json::from_str(content)
            .map_err(|_| "Модель вернула ответ с недопустимой структурой JSON.")?;
        if !value.is_object() {
            return Err("Модель вернула ответ с недопустимой структурой JSON.".into());
        }
        Ok(value)
    }

    fn finish(
        &self,
        request: InferenceRequest<'_>,
        answer: Result<Value>,
    ) -> std::result::Result<Value, String> {
        self.control.check().and(answer).map_err(|error| {
            let stage = crate::i18n::text(request.stage.title());
            format!(
                "{stage} · фрагмент {} из {}. {error}",
                request.index, request.total
            )
        })
    }
}

struct ApiInference<'a, P> {
    transport: AnalysisTransport<'a>,
    checkpoint: Option<&'a AnalysisCheckpoint>,
    progress: P,
    parallel: bool,
}

impl<P: FnMut(String)> ApiInference<'_, P> {
    fn notify(&mut self, request: InferenceRequest<'_>) {
        let stage = crate::i18n::text(request.stage.title());
        (self.progress)(format!(
            "Фрагмент {} из {} · {stage}",
            request.index, request.total
        ));
    }

    fn save(&self, key: Option<&CheckpointKey>, answer: &Value) {
        if let Some((checkpoint, key)) = self.checkpoint.zip(key) {
            checkpoint.save(key, answer);
        }
    }
}

enum PairedFailure {
    RateLimited(Option<Duration>),
    Other(String),
}

impl From<Box<dyn std::error::Error>> for PairedFailure {
    fn from(error: Box<dyn std::error::Error>) -> Self {
        match error.downcast_ref::<ApiRateLimit>() {
            Some(rate) => Self::RateLimited(rate.retry_after),
            None => Self::Other(error.to_string()),
        }
    }
}

impl From<PairedFailure> for Box<dyn std::error::Error> {
    fn from(error: PairedFailure) -> Self {
        match error {
            PairedFailure::RateLimited(retry_after) => ApiRateLimit { retry_after }.into(),
            PairedFailure::Other(message) => message.into(),
        }
    }
}

impl<P: FnMut(String)> AnalysisInference for ApiInference<'_, P> {
    fn complete(&mut self, request: InferenceRequest<'_>) -> std::result::Result<Value, String> {
        self.transport
            .control
            .checkpoint()
            .map_err(|error| error.to_string())?;
        let checkpoint = self.checkpoint;
        let mut run = || {
            self.notify(request);
            self.transport.send(request)
        };
        let answer = match checkpoint {
            Some(checkpoint) => checkpoint.complete(
                request.stage,
                request.prompt,
                request.input,
                request.schema,
                run,
            ),
            None => run(),
        };
        if answer
            .as_ref()
            .is_err_and(|error| error.is::<ApiRateLimit>())
        {
            self.parallel = false;
        }
        self.transport.finish(request, answer)
    }

    fn parallel_requests(&self) -> bool {
        self.parallel
    }

    fn complete_pair(
        &mut self,
        requests: [InferenceRequest<'_>; 2],
    ) -> [std::result::Result<Value, String>; 2] {
        if let Err(error) = self.transport.control.checkpoint() {
            return std::array::from_fn(|_| Err(error.to_string()));
        }
        let keys = requests.map(|request| {
            self.checkpoint.and_then(|_| {
                CheckpointKey::new(request.stage, request.prompt, request.input, request.schema)
                    .ok()
            })
        });
        let stored = keys.each_ref().map(|key| {
            self.checkpoint
                .zip(key.as_ref())
                .and_then(|(checkpoint, key)| checkpoint.load(key))
        });
        if stored.iter().any(Option::is_some) {
            let mut results =
                requests
                    .into_iter()
                    .zip(keys)
                    .zip(stored)
                    .map(|((request, key), answer)| {
                        let result = answer.map_or_else(
                            || {
                                self.notify(request);
                                let result = self.transport.send(request);
                                if let Ok(ref value) = result {
                                    self.save(key.as_ref(), value);
                                }
                                if result
                                    .as_ref()
                                    .is_err_and(|error| error.is::<ApiRateLimit>())
                                {
                                    self.parallel = false;
                                }
                                result
                            },
                            Ok,
                        );
                        self.transport.finish(request, result)
                    });
            return std::array::from_fn(|_| results.next().unwrap());
        }

        self.notify(requests[0]);
        let transport = &self.transport;
        let results = std::thread::scope(|scope| {
            let (send, receive) = std::sync::mpsc::channel();
            for (index, request) in requests.into_iter().enumerate() {
                let send = send.clone();
                scope.spawn(move || {
                    let result = transport.send(request).map_err(PairedFailure::from);
                    let _ = send.send((index, result));
                });
            }
            drop(send);
            let mut results = [None, None];
            for (index, result) in receive {
                if let Ok(ref answer) = result {
                    self.save(keys[index].as_ref(), answer);
                }
                results[index] = Some(result);
            }
            results.map(|result| result.expect("each request worker returns its result"))
        });

        let successful_peer = results.iter().any(std::result::Result::is_ok);
        let mut answers = requests.into_iter().zip(results).map(|(request, result)| {
            if let Err(PairedFailure::RateLimited(delay)) = result {
                self.parallel = false;
                if let Some(delay) =
                    delay.filter(|delay| successful_peer && *delay <= Duration::from_secs(10))
                {
                    if wait_for_retry(self.transport.control, delay).is_ok() {
                        return self.complete(request);
                    }
                }
                return self
                    .transport
                    .finish(request, Err(ApiRateLimit { retry_after: delay }.into()));
            }
            self.transport.finish(request, result.map_err(Into::into))
        });
        std::array::from_fn(|_| answers.next().unwrap())
    }
}

fn wait_for_retry(control: &JobControl, delay: Duration) -> Result<()> {
    let deadline = std::time::Instant::now() + delay;
    while let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) {
        control.checkpoint()?;
        std::thread::sleep(remaining.min(Duration::from_millis(100)));
    }
    control.checkpoint()
}

struct ChatClient {
    agent: ureq::Agent,
    url: Url,
}

#[derive(Debug)]
pub(crate) struct AnalysisGenerationLimit;

impl std::fmt::Display for AnalysisGenerationLimit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("API достиг лимита генерации. Увеличьте лимит в настройках внешнего API или сократите текст.")
    }
}

impl std::error::Error for AnalysisGenerationLimit {}

#[derive(Debug)]
struct ApiRateLimit {
    retry_after: Option<Duration>,
}

impl std::fmt::Display for ApiRateLimit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("API отклонил запрос из-за ограничения частоты или квоты (HTTP 429).")
    }
}

impl std::error::Error for ApiRateLimit {}

#[derive(Debug)]
struct UnsupportedNoneEffort;

impl std::fmt::Display for UnsupportedNoneEffort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("API не поддерживает значение reasoning.effort \"none\".")
    }
}

impl std::error::Error for UnsupportedNoneEffort {}

pub(crate) struct WorldClient {
    client: ChatClient,
    model: String,
    secret: String,
    max: Option<u32>,
    remaining: std::sync::Mutex<Option<u32>>,
}

impl WorldClient {
    pub fn new(url: Url, model: &str, max: Option<u32>, limit: u32) -> Result<Self> {
        let model = model.trim();
        if model.is_empty() {
            return Err("Укажите модель в настройках внешнего API.".into());
        }
        let secret = saved_secret(Service::Api, &url, "")?;
        Ok(Self {
            client: ChatClient::new(url),
            model: model.into(),
            secret,
            max,
            remaining: std::sync::Mutex::new((limit > 0).then_some(limit)),
        })
    }

    pub(crate) fn uses_responses(&self) -> bool {
        uses_responses(&self.client.url)
    }

    fn debit_request(&self) -> Result<()> {
        let mut remaining = self
            .remaining
            .lock()
            .map_err(|_| "Внутренняя ошибка учёта лимита запросов API.")?;
        if let Some(left) = *remaining {
            *remaining = Some(left.checked_sub(1).ok_or("Достигнут лимит запросов внешнего API. Продолжите анализ повторным запуском.")?);
        }
        Ok(())
    }

    pub fn ask(&self, prompt: &str, input: Value, control: &JobControl) -> Result<String> {
        for attempt in 0..3 {
            let result = complete_analysis(
                self.max.unwrap_or(4096),
                self.max.is_none(),
                control,
                |limit| {
                    self.debit_request()?;
                    if self.uses_responses() {
                        self.client.analysis_response(&self.model, &self.secret, prompt, &input, limit, || {
                            control.checkpoint()?;
                            self.debit_request()
                        })
                    } else {
                        self.client.content(&self.model, &self.secret, prompt, &input, Some(limit))
                    }
                },
            );
            if attempt < 2 {
                if let Err(e) = &result {
                    if let Some(rate) = e.downcast_ref::<ApiRateLimit>() {
                        wait_for_retry(
                            control,
                            rate.retry_after.unwrap_or(Duration::from_secs(3)),
                        )?;
                        continue;
                    }
                }
            }
            return result;
        }
        unreachable!()
    }
}

#[cfg(test)]
#[test]
fn world_client_debit_is_atomic_under_concurrency() {
    let client = WorldClient {
        client: ChatClient::new(Url::parse("https://example.test/v1").unwrap()),
        model: String::new(),
        secret: String::new(),
        max: None,
        remaining: std::sync::Mutex::new(Some(3)),
    };
    let successes = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..10 {
            scope.spawn(|| {
                let result = client.debit_request();
                if result.is_ok() {
                    successes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            });
        }
    });
    assert_eq!(successes.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert!(client.debit_request().is_err());
}

impl ChatClient {
    fn new(url: Url) -> Self {
        let mut config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(90)))
            .max_redirects(0)
            .http_status_as_error(false);
        if is_loopback(&url) {
            config = config.proxy(None);
        }
        Self {
            agent: config.build().into(),
            url: if uses_responses(&url) {
                api_route(url, "responses")
            } else {
                api_route(url, "chat/completions")
            },
        }
    }

    fn complete(
        &self,
        model: &str,
        secret: &str,
        system: &str,
        user: &str,
        analysis_max_tokens: Option<u32>,
    ) -> Result<String> {
        self.content(
            model,
            secret,
            system,
            &Value::String(user.to_owned()),
            analysis_max_tokens,
        )
    }

    fn content(
        &self,
        model: &str,
        secret: &str,
        system: &str,
        user: &Value,
        analysis_max_tokens: Option<u32>,
    ) -> Result<String> {
        if model.trim().is_empty() {
            return Err("Укажите модель в настройках внешнего API.".into());
        }
        if uses_responses(&self.url) {
            if let Some(limit) = analysis_max_tokens {
                return self.analysis_response(model.trim(), secret, system, user, limit, || Ok(()));
            }
            let payload = json!({
                "model": model.trim(), "instructions": system, "input": user,
                "max_output_tokens": 1536, "store": false
            });
            let data = self.request_json(&self.url, secret, &payload, None)?;
            if data["status"] == "incomplete" {
                return Err("API обрезал ответ по лимиту. Сократите контекст карты.".into());
            }
            return checked_response_text(&data);
        }
        let mut payload = json!({
            "model": model.trim(), "stream": false, "max_tokens": analysis_max_tokens.unwrap_or(1536),
            "messages": [{"role": "system", "content": system}, {"role":"user", "content":user}]
        });
        if analysis_max_tokens.is_some() {
            payload["temperature"] = json!(0);
            payload["response_format"] = json!({"type": "json_object"});
        }
        let result = self.request_json(&self.url, secret, &payload, analysis_max_tokens)?;
        if result["choices"][0]["finish_reason"] == "length" {
            return Err(if analysis_max_tokens.is_some() {
                AnalysisGenerationLimit.into()
            } else {
                "API обрезал ответ по лимиту. Сократите контекст карты.".into()
            });
        }
        result["choices"][0]["message"]["content"]
            .as_str()
            .map(str::trim)
            .filter(|content| !content.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| "Модель вернула пустой ответ.".into())
    }

    fn analysis_response(
        &self, model: &str, secret: &str, prompt: &str, input: &Value, limit: u32,
        before_fallback: impl FnOnce() -> Result<()>,
    ) -> Result<String> {
        let content = match input {
            Value::String(text) => vec![json!({"type":"input_text","text":text})],
            Value::Array(items) => items.iter().map(|item| match item["type"].as_str() {
                Some("text") => Ok(json!({"type":"input_text","text":item["text"]})),
                Some("image_url") => Ok(json!({"type":"input_image","image_url":item["image_url"]["url"]})),
                _ => Err("Неизвестный тип мультимодальных данных.".into()),
            }).collect::<Result<Vec<_>>>()?,
            _ => return Err("Ожидаются текст и изображения.".into()),
        };
        let mut payload = json!({
            "model": model, "instructions": prompt, "max_output_tokens": limit, "store": false,
            "input": [{"role":"user","content":content}], "reasoning": {"effort":"none"},
            "text": {"format":{"type":"json_object"}}
        });
        let url = api_route(self.url.clone(), "responses");
        let result = match self.request_json(&url, secret, &payload, Some(limit)) {
            Ok(result) => result,
            Err(error) => {
                if error.is::<UnsupportedNoneEffort>() {
                    before_fallback()?;
                    payload["reasoning"]["effort"] = json!("minimal");
                    self.request_json(&url, secret, &payload, Some(limit))?
                } else {
                    return Err(error);
                }
            }
        };
        if result["status"] == "incomplete" && result["incomplete_details"]["reason"] == "max_output_tokens" {
            return Err(AnalysisGenerationLimit.into());
        }
        checked_response_text(&result)
    }

    fn request_json(
        &self, url: &Url, secret: &str, payload: &Value, analysis_max_tokens: Option<u32>,
    ) -> Result<Value> {
        let mut request = self.agent.post(url.as_str());
        if let Some(max_tokens) =
            analysis_max_tokens.filter(|limit| *limit > REMOTE_ANALYSIS_MAX_TOKENS)
        {
            // Scale the wait for non-streaming generation, allowing five minutes for 8192 tokens.
            let seconds =
                (u64::from(max_tokens) * 300).div_ceil(u64::from(LOOPBACK_ANALYSIS_MAX_TOKENS));
            request = request
                .config()
                .timeout_global(Some(Duration::from_secs(seconds.max(240))))
                .build();
        }
        if !secret.is_empty() {
            request = request.header("Authorization", format!("Bearer {secret}"));
        }
        let mut response = request
            .send_json(payload)
            .map_err(|_| "Сервер API недоступен или проверка заняла слишком много времени.")?;
        if response.status().as_u16() == 429 {
            let retry_after = response.headers().get("Retry-After").map_or(
                Some(Duration::from_secs(1)),
                |value| {
                    value
                        .to_str()
                        .ok()?
                        .trim()
                        .parse::<u64>()
                        .ok()
                        .map(Duration::from_secs)
                },
            );
            return Err(ApiRateLimit { retry_after }.into());
        }
        if !response.status().is_success() {
            if response.status().as_u16() == 400 && payload["reasoning"]["effort"] == "none" {
                if let Ok(error) = api_json(&mut response) {
                    let message = error["error"]["message"].as_str().unwrap_or("");
                    if message.contains("effort")
                        && message.contains("unknown variant `none`")
                        && message.contains("expected")
                        && message.contains("`minimal`")
                        && error["error"]["code"] == "json_parse_error"
                    {
                        return Err(UnsupportedNoneEffort.into());
                    }
                }
            }
            return Err(status_error(Service::Api, response.status().as_u16()));
        }
        api_json(&mut response)
    }
}

fn response_text(data: &Value) -> String {
    data["output"].as_array().into_iter().flatten()
        .filter(|item| item["type"] == "message")
        .flat_map(|item| item["content"].as_array().into_iter().flatten())
        .filter(|item| item["type"] == "output_text")
        .filter_map(|item| item["text"].as_str())
        .collect()
}

fn checked_response_text(data: &Value) -> Result<String> {
    let text = response_text(data);
    if text.trim().is_empty() {
        return Err("Модель вернула пустой ответ.".into());
    }
    Ok(text)
}

fn status_error(service: Service, status: u16) -> Box<dyn std::error::Error> {
    match status {
        401 | 403 => format!(
            "{} отклонил учётные данные (HTTP {status}).",
            service.name()
        )
        .into(),
        300..=399 => "Сервер перенаправляет запрос. Укажите конечный URL.".into(),
        429 if matches!(service, Service::Api) => {
            "API отклонил запрос из-за ограничения частоты или квоты (HTTP 429).".into()
        }
        _ => format!(
            "{} вернул HTTP {status}. Проверьте адрес подключения.",
            service.name()
        )
        .into(),
    }
}

fn complete_analysis(
    limit: u32,
    automatic: bool,
    control: &JobControl,
    mut send: impl FnMut(u32) -> Result<String>,
) -> Result<String> {
    match send(limit) {
        Err(error) if automatic && limit < LOOPBACK_ANALYSIS_MAX_TOKENS
            && error.is::<AnalysisGenerationLimit>() =>
        {
            control.checkpoint()?;
            send((limit * 2).min(LOOPBACK_ANALYSIS_MAX_TOKENS))
        }
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::{TcpListener, TcpStream},
        thread,
    };

    fn read_json_request(stream: &mut TcpStream) -> (String, Value) {
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut headers = String::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
            headers.push_str(&line);
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        (headers, serde_json::from_slice(&body).unwrap())
    }

    #[test]
    fn retries_once_with_minimal_effort_on_unsupported_none() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = endpoint(&format!("http://{}/v1", listener.local_addr()?))?;
        let server = thread::spawn(move || {
            for (effort, body) in [
                (
                    "none",
                    serde_json::json!({"error":{"message":"Invalid JSON data: Failed to deserialize the JSON body into the target type: reasoning.effort: unknown variant `none`, expected one of `minimal`, `low`, `medium`, `high` at line 1","type":"invalid_request_error","code":"json_parse_error"}}).to_string(),
                ),
                (
                    "minimal",
                    serde_json::json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"done"}]}]}).to_string(),
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let (headers, request) = read_json_request(&mut stream);
                assert!(headers.starts_with("POST /v1/responses HTTP/"));
                assert_eq!(request["reasoning"]["effort"], effort);
                if effort == "none" {
                    write!(stream, "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                } else {
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                }
            }
        });
        let client = ChatClient::new(url);
        let fallback_calls = std::cell::Cell::new(0);
        let output = client.analysis_response(
            "test-model",
            "",
            "prompt",
            &json!("text"),
            4096,
            || {
                fallback_calls.set(fallback_calls.get() + 1);
                Ok(())
            },
        )?;
        assert_eq!(fallback_calls.get(), 1);
        assert_eq!(output, "done");
        server.join().unwrap();
        Ok(())
    }

    #[test]
    fn does_not_retry_on_other_400_errors() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = endpoint(&format!("http://{}/v1", listener.local_addr()?))?;
        let server = thread::spawn(move || {
            let body = serde_json::json!({"error":{"message":"Invalid JSON data: Failed to deserialize the JSON body into the target type: reasoning.effort: unknown variant `none`, expected one of `minimal`, `low`, `medium`, `high` at line 1","type":"invalid_request_error","code":"invalid_request_error"}}).to_string();
            let (mut stream, _) = listener.accept().unwrap();
            let (headers, request) = read_json_request(&mut stream);
            assert!(headers.starts_with("POST /v1/responses HTTP/"));
            assert_eq!(request["reasoning"]["effort"], "none");
            write!(stream, "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let client = ChatClient::new(url);
        let result = client.analysis_response("test-model", "", "prompt", &json!("text"), 4096, || panic!("unexpected retry"));
        assert!(result.err().unwrap().to_string().contains("400"));
        server.join().unwrap();
        Ok(())
    }

    #[test]
    fn sends_default_and_custom_generation_limits_for_api_analysis() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = endpoint(&format!("http://{}/v1", listener.local_addr()?))?;
        let server = thread::spawn(move || {
            let content = json!({"cards": [], "events": [], "relations": []}).to_string();
            let body = json!({"choices": [{"finish_reason": "stop", "message": {
                "content": content, "reasoning_content": "Separate reasoning"
            }}]})
            .to_string();
            for expected in [8192, 8192, 12288, 12288] {
                let (mut stream, _) = listener.accept().unwrap();
                let (headers, request) = read_json_request(&mut stream);
                assert!(headers.starts_with("POST /v1/chat/completions HTTP/"));
                assert_eq!(request["max_tokens"], expected);
                assert_eq!(request["response_format"], json!({"type": "json_object"}));
                assert!(request.get("enable_thinking").is_none());
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let client = ChatClient::new(url);
        let prompts = PromptOverrides::default();
        for max_tokens in [None, NonZeroU32::new(12288)] {
            analyze_with_client(
                &client,
                "test-model",
                "",
                AnalysisRequest {
                    checkpoint: None,
                    body: "A short note.",
                    prompts: &prompts,
                    world: None,
                    language: AnalysisLanguage::Source,
                    options: AnalysisOptions::default(),
                    scope: &AnalysisScope::default(),
                    max_tokens,
                },
                &JobControl::default(),
                |_| {},
            )?;
        }
        server.join().expect("server checked the analysis request");
        Ok(())
    }

    #[test]
    fn resumes_api_analysis_at_the_failed_stage_after_reopening() -> Result<()> {
        use crate::analysis_checkpoint::AnalysisCheckpoint;

        const CHAPTERS: usize = 300;
        const INTERRUPTED_CHAPTER: usize = 151;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let client = ChatClient::new(endpoint(&format!("http://{}/v1", listener.local_addr()?))?);
        let server = thread::spawn(move || {
            let reply = |scene, status, content: Option<Value>| {
                let (mut stream, _) = listener.accept().unwrap();
                let (_, request) = read_json_request(&mut stream);
                let input: Value = serde_json::from_str(
                    request["messages"][1]["content"].as_str().unwrap()
                ).unwrap();
                assert_eq!(input["scene"], scene);
                let body = content.map_or_else(|| "{}".into(), |content| {
                    json!({"choices":[{"finish_reason":"stop","message":{"content":content.to_string()}}]}).to_string()
                });
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            };
            for scene in 1..=CHAPTERS {
                let catalog = if scene == 1 {
                    json!({"cards":[{
                        "kind":"character","title":"Iona Reed","aliases":[],
                        "facts":[{"field":"Role","value":"Archivist","status":"stated","evidence":[
                            {"source_id":"source","paragraph":2,"quote":"Iona Reed is an archivist."}
                        ]}]
                    }]})
                } else {
                    json!({"cards":[]})
                };
                reply(scene, "200 OK", Some(catalog));
                if scene == INTERRUPTED_CHAPTER {
                    reply(scene, "503 Service Unavailable", None);
                }
                reply(scene, "200 OK", Some(json!({"events":[],"relations":[]})));
            }
        });
        let root = tempfile::tempdir()?;
        let body = (1..=CHAPTERS).map(|chapter| {
            format!("Chapter {chapter}\nIona Reed is an archivist.")
        }).collect::<Vec<_>>().join("\n");
        let settings = json!({"model":"test-model"});
        let prompts = PromptOverrides::default();
        let scope = AnalysisScope::default();
        let control = JobControl::default();
        let run = |checkpoint: &AnalysisCheckpoint| analyze_with_client(
            &client, "test-model", "",
            AnalysisRequest {
                checkpoint: Some(checkpoint), body: &body, prompts: &prompts, world: None,
                language: AnalysisLanguage::English,
                options: AnalysisOptions { preset: AnalysisPreset::Quick, fragment_kib: None, ..AnalysisOptions::default() },
                scope: &scope, max_tokens: None,
            },
            &control, |_| {},
        );
        {
            let checkpoint = AnalysisCheckpoint::open(root.path(), "project", &body, &settings)?;
            assert!(run(&checkpoint).err().unwrap().to_string().contains("503"));
        }
        let checkpoint = AnalysisCheckpoint::open(root.path(), "project", &body, &settings)?;
        let draft = run(&checkpoint)?;
        assert_eq!(checkpoint.replayed(), INTERRUPTED_CHAPTER * 2 - 1);
        assert_eq!(draft.packet.facts.len(), 1);
        assert_eq!(draft.packet.facts[0].claim.evidence[0].paragraph, 2);
        server.join().unwrap();
        Ok(())
    }

    #[test]
    fn retries_truncated_api_output_once_and_honors_the_manual_limit() -> Result<()> {
        let control = JobControl::default();
        let mut limits = Vec::new();
        let response = complete_analysis(3072, true, &control, |limit| {
            limits.push(limit);
            if limit == 3072 { Err(AnalysisGenerationLimit.into()) } else { Ok("{}".into()) }
        })?;
        assert_eq!(response, "{}");
        assert_eq!(limits, [3072, 6144]);
        for (limit, automatic, expected) in [(6144, true, vec![6144, 8192]), (3072, false, vec![3072])] {
            limits.clear();
            assert!(complete_analysis(limit, automatic, &control, |limit| {
                limits.push(limit);
                Err(AnalysisGenerationLimit.into())
            }).is_err());
            assert_eq!(limits, expected);
        }
        Ok(())
    }

    #[test]
    fn overlaps_remote_review_batches_and_retries_only_the_limited_batch() -> Result<()> {
        const BODY: &str = "Iona Reed works with Perrin Vale at the archive.";
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let client = ChatClient::new(endpoint(&format!("http://{}/v1", listener.local_addr()?))?);
        let server = thread::spawn(move || {
            let accept = || {
                let deadline = std::time::Instant::now() + Duration::from_secs(8);
                loop {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            stream.set_nonblocking(false).unwrap();
                            let (_, request) = read_json_request(&mut stream);
                            let input: Value = serde_json::from_str(
                                request["messages"][1]["content"].as_str().unwrap(),
                            )
                            .unwrap();
                            return (stream, input);
                        }
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && std::time::Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("missing API request: {error}"),
                    }
                }
            };
            let respond = |mut stream: TcpStream, content: Value| {
                let body = json!({"choices":[{"finish_reason":"stop",
                    "message":{"content":content.to_string()}}]})
                .to_string();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            };
            let proof = json!([{"source_id":"source","paragraph":1,"quote":BODY}]);
            let cards = ["Iona Reed", "Perrin Vale"].map(|title| {
                let facts: Vec<_> = (1..=3)
                    .map(|id| {
                        json!({
                            "field":format!("Detail {id}"),"value":"Works at the archive",
                            "status":"stated","evidence":proof
                        })
                    })
                    .collect();
                json!({"kind":"character","title":title,"aliases":[],"facts":facts})
            });
            let (catalog, input) = accept();
            assert!(input.get("cards").is_none());
            respond(catalog, json!({"cards":cards}));
            let (chronology, input) = accept();
            assert_eq!(input["cards"].as_array().unwrap().len(), 2);
            respond(chronology, json!({"events":[],"relations":[]}));

            let decisions = |input: &Value| {
                let decisions: Vec<_> = input["candidates"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|candidate| {
                        json!({
                            "key":candidate["key"],"decision":"accept","evidence":proof
                        })
                    })
                    .collect();
                json!({"decisions":decisions})
            };
            let (a, a_input) = accept();
            let (b, b_input) = accept();
            let ((mut first, first_input), (second, second_input)) =
                if a_input["candidates"][0]["key"] == "fact-1" {
                    ((a, a_input), (b, b_input))
                } else {
                    ((b, b_input), (a, a_input))
                };
            assert_eq!(first_input["candidates"][0]["key"], "fact-1");
            assert_eq!(second_input["candidates"][0]["key"], "fact-5");
            respond(second, decisions(&second_input));
            write!(first, "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            let (retry, retry_input) = accept();
            assert_eq!(retry_input, first_input);
            respond(retry, decisions(&retry_input));
        });
        let root = tempfile::tempdir()?;
        let settings = json!({"model":"test-model"});
        let checkpoint = AnalysisCheckpoint::open(root.path(), "project", BODY, &settings)?;
        let control = JobControl::default();
        let mut transport = ApiInference {
            transport: AnalysisTransport {
                client: &client,
                model: "test-model",
                secret: "",
                control: &control,
                max_tokens: 3072,
                automatic_tokens: true,
            },
            checkpoint: Some(&checkpoint),
            progress: |_| {},
            parallel: true,
        };
        let run = |api: &mut ApiInference<'_, _>| {
            pipeline::analyze_scoped_with_inference(
                BODY,
                &PromptOverrides::default(),
                None,
                None,
                AnalysisLanguage::English,
                AnalysisOptions {
                    preset: AnalysisPreset::Detailed,
                    fragment_kib: None,
                    ..AnalysisOptions::default()
                },
                &AnalysisScope::default(),
                api,
            )
        };
        let draft = run(&mut transport)?;
        server.join().unwrap();
        assert!(!transport.parallel_requests());
        assert_eq!(draft.packet.facts.len(), 6);
        assert_eq!(draft.review.len(), 8);
        assert!(draft
            .review
            .values()
            .all(|note| note.starts_with("Модель подтвердила")));
        assert!(draft.notes.is_empty());
        let replayed = run(&mut transport)?;
        assert_eq!(checkpoint.replayed(), 4);
        assert_eq!(json!(replayed.packet), json!(draft.packet));
        assert_eq!(replayed.review, draft.review);
        Ok(())
    }

    #[test]
    fn prepares_map_prompt_through_configured_api() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = endpoint(&format!(
            "http://{}/v1/chat/completions",
            listener.local_addr()?
        ))?;
        let temp = tempfile::tempdir()?;
        let archive = writer_archive_core::storage::Archive::new(temp.path().to_path_buf())?;
        let project = archive.create("Проверка API карты".into(), String::new(), true)?;
        let world = archive.world(&project.id)?;
        let selected = world
            .records
            .iter()
            .filter(|card| ["Вельмар", "Северное королевство"].contains(&card.title.as_str()))
            .map(|card| card.id.clone())
            .collect();
        let context = crate::map_prompt::collect(&world, &selected, &[], 0, "Ранняя весна")?;
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (headers, request) = read_json_request(&mut stream);
            assert!(headers.starts_with("POST /v1/chat/completions HTTP/"));
            assert!(headers
                .to_ascii_lowercase()
                .contains("authorization: bearer unit-test"));
            assert_eq!(request["model"], "test-model");
            assert_eq!(request["max_tokens"], 1536);
            assert_eq!(
                request["messages"][0]["content"],
                crate::map_prompt::INSTRUCTION
            );
            let context: Value =
                serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
            assert_eq!(context["brief"], "Ранняя весна");
            assert_eq!(context["cards"].as_array().unwrap().len(), 2);
            assert_eq!(context["relations"][0]["label"], "столица");
            assert!(!context.to_string().contains("Нира Соль"));
            let result = json!({"positive":"Top-down atlas map","negative":"text","uncertainties":"Границы неизвестны"});
            let body = json!({"choices":[{"message":{"content":result.to_string()}}]}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let response = ChatClient::new(url).complete(
            "test-model",
            "unit-test",
            crate::map_prompt::INSTRUCTION,
            &serde_json::to_string(&context)?,
            None,
        )?;
        let result = crate::map_prompt::parse(&response)?;
        assert_eq!(result.positive, "Top-down atlas map");
        server
            .join()
            .expect("server checked the selected map context");
        Ok(())
    }

    #[test]
    fn explicit_responses_probe_sends_only_a_test_phrase() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = endpoint(&format!("http://{}/custom/responses/", listener.local_addr()?))?;
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (headers, request) = read_json_request(&mut stream);
            assert!(headers.starts_with("POST /custom/responses "));
            assert!(headers.to_lowercase().contains("authorization: bearer unit-test"));
            assert_eq!(request, json!({
                "model": "my-test-model",
                "input": "Connection test. Reply with ARCHIVE_OK.",
                "max_output_tokens": 64,
                "store": false
            }));
            let body = json!({"output":[{"type":"message","content":[
                {"type":"output_text","text":"ARCHIVE_OK"}
            ]}]}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let result = probe(Service::Api, url, "", "unit-test", "my-test-model", true);
        server.join().unwrap();
        assert_eq!(result?, "Модель «my-test-model» ответила на проверочный запрос.");
        Ok(())
    }

    #[test]
    fn manual_api_routes_text_by_path_without_provider_defaults() -> Result<()> {
        for (path, route) in [
            ("/proxy/v1", "/proxy/v1/chat/completions"),
            ("/proxy/v1/chat/completions/", "/proxy/v1/chat/completions"),
            ("/proxy/v1/responses/", "/proxy/v1/responses"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let url = endpoint(&format!("http://{}{path}", listener.local_addr()?))?;
            assert_eq!(api_route(url.clone(), "models").path(), "/proxy/v1/models");
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let (headers, request) = read_json_request(&mut stream);
                assert!(headers.starts_with(&format!("POST {route} ")));
                assert!(!headers.to_lowercase().contains("authorization:"));
                assert_eq!(request["model"], "my-test-model");
                let body = if route.ends_with("/responses") {
                    assert_eq!(request["store"], false);
                    assert_eq!(request["max_output_tokens"], 1024);
                    assert!(request["input"].is_array());
                    json!({"output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}]})
                } else {
                    assert_eq!(request["max_tokens"], 1024);
                    assert_eq!(request["messages"][1]["content"], "sample");
                    json!({"choices":[{"message":{"content":"ok"}}]})
                }.to_string();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            });
            let client = WorldClient {
                client: ChatClient::new(url),
                model: "my-test-model".into(),
                secret: String::new(),
                max: Some(1024),
                remaining: std::sync::Mutex::new(Some(1)),
            };
            let answer = client.ask("test", json!("sample"), &JobControl::default());
            server.join().unwrap();
            assert_eq!(answer?, "ok");
        }
        Ok(())
    }

    #[test]
    fn validates_endpoint_separately_from_credentials() {
        assert!(endpoint("https://example.org/v1").is_ok());
        assert!(endpoint("http://[::1]:8080/v1").is_ok());
        assert!(endpoint("http://example.org/v1").is_err());
        assert!(endpoint("https://account:key@example.org/v1").is_err());
        assert!(endpoint("https://example.org/v1?key=example").is_err());
        for address in [
            "https://example.org/v1",
            "https://example.org/v1/chat/completions/",
        ] {
            let url = endpoint(address).unwrap();
            assert_eq!(api_route(url.clone(), "models").path(), "/v1/models");
            assert_eq!(
                api_route(url, "chat/completions").path(),
                "/v1/chat/completions"
            );
        }
    }

    #[test]
    #[ignore = "sends two synthetic samples to an explicitly configured test endpoint"]
    fn analyzes_bilingual_samples_through_manual_api() -> Result<()> {
        use writer_archive_core::model::Kind;
        let (url, model) = test_api()?;
        let secret = saved_secret(Service::Api, &url, "")?;
        let client = ChatClient::new(url);
        let prompts = PromptOverrides::default();
        let control = JobControl::default();
        for (language, body, person, place) in [
            (
                AnalysisLanguage::Russian,
                "Весной 415 года Мира Вейл прибыла в город Лирен. Там она встретила Тарена. Мира Вейл работает картографом.",
                "Мира Вейл",
                "Лирен",
            ),
            (
                AnalysisLanguage::Source,
                "In the spring of 415, Iona Reed arrived in Northbridge. There she met Taren. Iona Reed works as an archivist.",
                "Iona Reed",
                "Northbridge",
            ),
        ] {
            let draft = analyze_with_client(
                &client,
                &model,
                &secret,
                AnalysisRequest {
                    checkpoint: None,
                    body,
                    prompts: &prompts,
                    world: None,
                    language,
                    options: AnalysisOptions::default(),
                    scope: &AnalysisScope::default(),
                    max_tokens: None,
                },
                &control,
                |_| {},
            )?;
            let records = &draft.packet.records;
            assert!(records.iter().any(|entry| entry.kind == Kind::Character && entry.title == person));
            assert!(records.iter().any(|entry| entry.kind == Kind::Place && entry.title == place));
            assert!(
                records.iter().any(|entry| entry.kind == Kind::Event),
                "missing a verified event for {person}"
            );
            assert!(records.iter().all(|entry| !entry.evidence.is_empty() && entry.evidence.iter().all(|excerpt| body.contains(&excerpt.quote))));
            eprintln!("{person} · {place} · {} records · {} facts", records.len(), draft.packet.facts.len());
        }
        Ok(())
    }

    #[test]
    #[ignore = "compares six configurations at an explicitly configured test endpoint"]
    fn compares_analysis_presets_through_manual_api() -> Result<()> {
        use std::time::Instant;
        use writer_archive_core::{
            analysis::ClaimStatus,
            model::Kind,
        };

        const BODY: &str = concat!(
            "At dawn in Northbridge, the archivist Iona Reed handed a sealed map to the courier Perrin Vale. ",
            "Perrin promised to reach Alder Gate by sunset. Iona stayed in Northbridge.\n\n",
            "The courtyard smelled of rain and timber. Three roof tiles lay beside the well, where rainwater ",
            "had collected in a shallow bowl. A shutter rattled each time the wind came across the empty yard. ",
            "Old chalk marks were nearly gone from the wall. The stone under the covered stairs remained dry.\n\n",
            "Perrin found the bridge flooded and spent the night at Lantern Inn. The sealed map stayed in his pack. ",
            "Perrin said he suspected that Iona had sold the original map. He admitted that he had no evidence.\n\n",
            "Throughout the night, rain tapped on the inn's roof. The candles burned low and wax cooled in uneven ",
            "ridges along an iron tray. A draft slipped between the boards by the door. By morning the floor near ",
            "the entrance was strewn with pale specks of sawdust. The sky had cleared but the gutters still dripped.\n\n",
            "The next morning Perrin reached Alder Gate and delivered the sealed map. The gate clerk stamped the ",
            "receipt after opening the packet. On the receipt, the clerk recorded Lantern Inn as Perrin's overnight stop. ",
            "Perrin's promise to arrive by sunset had gone unfulfilled."
        );
        assert!((1025..=1700).contains(&BODY.len()));
        let (url, model) = test_api()?;
        let secret = saved_secret(Service::Api, &url, "")?;
        let prompts = PromptOverrides::default();
        let results = thread::scope(|scope| {
            [
                AnalysisPreset::Quick,
                AnalysisPreset::Balanced,
                AnalysisPreset::Detailed,
            ]
            .map(|preset| {
                let (secret, url, prompts, model) = (&secret, url.clone(), &prompts, model.as_str());
                scope.spawn(move || {
                    let client = ChatClient::new(url);
                    [1, 2].map(|size| {
                        let mut requests = 0;
                        let started = Instant::now();
                        let result = analyze_with_client(
                            &client,
                            model,
                            secret,
                            AnalysisRequest {
                                checkpoint: None,
                                body: BODY,
                                prompts,
                                world: None,
                                language: AnalysisLanguage::English,
                                options: AnalysisOptions {
                                    preset,
                                    fragment_kib: Some(size),
                                    ..AnalysisOptions::default()
                                },
                                scope: &AnalysisScope::default(),
                                max_tokens: None,
                            },
                            &JobControl::default(),
                            |_| requests += 1,
                        );
                        (
                            preset,
                            size,
                            requests,
                            started.elapsed(),
                            result.map_err(|error| error.to_string()),
                        )
                    })
                })
            })
            .map(|job| job.join().expect("benchmark worker"))
        });
        let mut failed = 0;
        for (preset, size, requests, duration, result) in results.into_iter().flatten() {
            let draft = match result {
                Ok(draft) => draft,
                Err(error) => {
                    eprintln!(
                        "{preset:?} {size} KiB · {requests} requests · {duration:.1?} · {error}"
                    );
                    failed += 1;
                    continue;
                }
            };
            let kept = |key: &str| !draft.rejected.contains(key);
            let card = |kind, name| {
                draft
                    .packet
                    .records
                    .iter()
                    .any(|entry| kept(&entry.key) && entry.kind == kind && entry.title == name)
            };
            let event = |predicate: fn(&str) -> bool| {
                draft.packet.records.iter().any(|entry| {
                    kept(&entry.key)
                        && entry.kind == Kind::Event
                        && predicate(&format!("{} {}", entry.title, entry.summary).to_lowercase())
                })
            };
            let sale = |value: &str| {
                let value = value.to_lowercase();
                (value.contains("sold") || value.contains("sale")) && value.contains("map")
            };
            let checks = [
                ("Iona", card(Kind::Character, "Iona Reed")),
                ("Perrin", card(Kind::Character, "Perrin Vale")),
                ("Northbridge", card(Kind::Place, "Northbridge")),
                ("Alder Gate", card(Kind::Place, "Alder Gate")),
                ("Lantern Inn", card(Kind::Place, "Lantern Inn")),
                (
                    "overnight",
                    event(|s| {
                        s.contains("inn")
                            && ["night", "stay", "stop"]
                                .iter()
                                .any(|word| s.contains(word))
                    }),
                ),
                (
                    "delivery",
                    event(|s| {
                        s.contains("map") && s.contains("deliver") && s.contains("alder gate")
                    }),
                ),
                (
                    "attribution",
                    draft.packet.facts.iter().any(|fact| {
                        kept(&fact.key)
                            && sale(&fact.claim.value)
                            && fact.claim.status == ClaimStatus::Attributed
                            && fact.claim.attributed_to.as_deref() == Some("Perrin Vale")
                    }),
                ),
            ];
            let false_sale = draft.packet.facts.iter().any(|fact| {
                kept(&fact.key)
                    && sale(&fact.claim.value)
                    && fact.claim.status == ClaimStatus::Stated
            });
            let missed: Vec<_> = checks
                .iter()
                .filter_map(|(name, found)| (!found).then_some(*name))
                .collect();
            let matched = checks.len() - missed.len();
            let review_errors = draft
                .notes
                .iter()
                .filter(|note| {
                    note.starts_with("Проверка фрагмента")
                        || note.starts_with("Не удалось перепроверить исправления модели")
                })
                .count();
            for entry in &draft.packet.records {
                assert!(entry
                    .evidence
                    .iter()
                    .all(|quote| BODY.contains(&quote.quote)));
            }
            eprintln!("{preset:?} {size} KiB · {requests} requests · {duration:.1?} · {matched}/{} · missed {missed:?} · false sale {false_sale} · review errors {review_errors}", checks.len());
        }
        assert_eq!(failed, 0, "cloud configurations failed");
        Ok(())
    }

    #[test]
    fn sends_only_connection_probes() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let server = thread::spawn(move || {
            for (method, status, body) in [
                ("GET", "200 OK", r#"{"data":[{"id":"test-model"}]}"#),
                (
                    "POST",
                    "200 OK",
                    r#"{"choices":[{"message":{"content":"ARCHIVE_OK"}}]}"#,
                ),
                ("PROPFIND", "207 Multi-Status", ""),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut request = String::new();
                let mut size = 0;
                loop {
                    let mut line = String::new();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        size = value.trim().parse().unwrap();
                    }
                    request.push_str(&line);
                }
                let mut payload = vec![0; size];
                reader.read_exact(&mut payload).unwrap();
                let headers = request.to_ascii_lowercase();
                if method == "GET" {
                    assert!(request.starts_with("GET /v1/models HTTP/"));
                    assert!(headers.contains("authorization: bearer unit-test"));
                    assert!(payload.is_empty());
                } else if method == "POST" {
                    assert!(request.starts_with("POST /v1/chat/completions HTTP/"));
                    assert!(headers.contains("authorization: bearer unit-test"));
                    let data: serde_json::Value = serde_json::from_slice(&payload).unwrap();
                    assert_eq!(
                        data,
                        json!({
                            "model": "test-model", "stream": false, "max_tokens": 64,
                            "messages": [{"role": "user", "content": "Connection test. Reply with ARCHIVE_OK."}]
                        })
                    );
                } else {
                    assert!(request.starts_with("PROPFIND /dav/ HTTP/"));
                    assert!(headers.contains("depth: 0"));
                    assert!(request.contains("Basic d3JpdGVyOnVuaXQtdGVzdA=="));
                    assert_eq!(
                        payload,
                        b"<propfind xmlns=\"DAV:\"><prop><resourcetype/></prop></propfind>"
                    );
                }
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let api = endpoint(&format!("http://{address}/v1/"))?;
        let dav = endpoint(&format!("http://{address}/dav/"))?;
        assert!(probe(
            Service::Api,
            api.clone(),
            "",
            "unit-test",
            "test-model",
            false
        )?
        .contains("найдена"));
        assert!(
            probe(Service::Api, api, "", "unit-test", "test-model", true)?.contains("ответила")
        );
        assert!(
            probe(Service::WebDav, dav, "writer", "unit-test", "", false)?.contains("PROPFIND")
        );
        server.join().expect("server checked both requests");
        Ok(())
    }
}
