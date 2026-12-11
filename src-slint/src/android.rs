#![cfg(target_os = "android")]

use crate::{settings::Result, App, ArchiveWindow, Style};
use jni::{
    objects::{JFloatArray, JObject, JString, JValue},
    EnvUnowned, JavaVM,
};
use slint::{android::android_activity::AndroidApp, ComponentHandle};
use std::{
    path::{Path, PathBuf},
    sync::{mpsc, RwLock},
};

static APP: RwLock<Option<AndroidApp>> = RwLock::new(None);
static EVENTS: RwLock<Option<mpsc::Sender<AndroidFileResult>>> = RwLock::new(None);
static NEXT_REQUEST: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1000);

pub struct AndroidFileResult {
    pub request: i32,
    pub paths: std::result::Result<Vec<PathBuf>, String>,
}

pub type FileAction = Box<
    dyn FnOnce(&mut App, &ArchiveWindow, std::result::Result<Vec<PathBuf>, String>) -> Result<()>,
>;

pub fn install(app: &AndroidApp) {
    *APP.write().unwrap() = Some(app.clone());
}

pub fn uninstall() {
    *APP.write().unwrap() = None;
    *EVENTS.write().unwrap() = None;
}

pub fn event_channel() -> mpsc::Receiver<AndroidFileResult> {
    let (sender, receiver) = mpsc::channel();
    *EVENTS.write().unwrap() = Some(sender);
    receiver
}

fn with_activity<T>(
    operation: impl FnOnce(&mut jni::Env, &JObject) -> jni::errors::Result<T>,
) -> Result<T> {
    let app = APP
        .read()
        .unwrap()
        .clone()
        .ok_or("Активность Android недоступна.")?;
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as _) };
    vm.attach_current_thread(|env| {
        let raw = app.activity_as_ptr() as jni::sys::jobject;
        let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
        operation(env, &activity)
    })
    .map_err(|error| format!("Операция Android не выполнена: {error}").into())
}

pub fn pick_documents(mime_types: &[String], multiple: bool) -> Result<i32> {
    let request = NEXT_REQUEST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    with_activity(|env, activity| {
        let class = env.find_class(jni::jni_str!("java/lang/String"))?;
        let array = env.new_object_array(mime_types.len() as i32, class, JObject::null())?;
        for (index, value) in mime_types.iter().enumerate() {
            let value = JString::from_str(env, value)?;
            array.set_element(env, index, value)?;
        }
        env.call_method(
            activity,
            jni::jni_str!("pickDocuments"),
            jni::jni_sig!("(I[Ljava/lang/String;Z)V"),
            &[
                JValue::Int(request),
                JValue::Object(array.as_ref()),
                JValue::Bool(multiple.into()),
            ],
        )?
        .v()
    })?;
    Ok(request)
}

pub fn create_document(mime_type: &str, name: &str) -> Result<i32> {
    let request = NEXT_REQUEST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    with_activity(|env, activity| {
        let mime_type = JString::from_str(env, mime_type)?;
        let name = JString::from_str(env, name)?;
        env.call_method(
            activity,
            jni::jni_str!("createDocument"),
            jni::jni_sig!("(ILjava/lang/String;Ljava/lang/String;)V"),
            &[
                JValue::Int(request),
                JValue::Object(mime_type.as_ref()),
                JValue::Object(name.as_ref()),
            ],
        )?
        .v()
    })?;
    Ok(request)
}

pub fn commit_document(path: &Path) -> Result<()> {
    with_activity(|env, activity| {
        let path = JString::from_str(env, path.to_string_lossy())?;
        env.call_method(
            activity,
            jni::jni_str!("commitDocument"),
            jni::jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(path.as_ref())],
        )?
        .v()
    })
}

pub fn install_package(path: &Path) -> Result<()> {
    with_activity(|env, activity| {
        let path = JString::from_str(env, path.to_string_lossy())?;
        env.call_method(
            activity,
            jni::jni_str!("installPackage"),
            jni::jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(path.as_ref())],
        )?
        .v()
    })
}

pub fn keep_screen_on(enabled: bool) -> Result<()> {
    with_activity(|env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("setKeepScreenOn"),
            jni::jni_sig!("(Z)V"),
            &[JValue::Bool(enabled.into())],
        )?
        .v()
    })
}

pub fn files_directory() -> Result<PathBuf> {
    with_activity(|env, activity| {
        let value = env.call_method(
            activity,
            jni::jni_str!("filesDirectory"),
            jni::jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
        JString::cast_local(env, value).map(|value| PathBuf::from(value.to_string()))
    })
}

pub fn cache_directory() -> Result<PathBuf> {
    with_activity(|env, activity| {
        let value = env.call_method(
            activity,
            jni::jni_str!("cacheDirectory"),
            jni::jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
        JString::cast_local(env, value).map(|value| PathBuf::from(value.to_string()))
    })
}

pub fn write_secret(name: &str, value: &str) -> Result<()> {
    with_activity(|env, activity| {
        let name = JString::from_str(env, name)?;
        let value = JString::from_str(env, value)?;
        env.call_method(
            activity,
            jni::jni_str!("writeSecret"),
            jni::jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
            &[
                JValue::Object(name.as_ref()),
                JValue::Object(value.as_ref()),
            ],
        )?
        .v()
    })
}

pub fn read_secret(name: &str) -> Result<String> {
    with_activity(|env, activity| {
        let name = JString::from_str(env, name)?;
        let value = env
            .call_method(
                activity,
                jni::jni_str!("readSecret"),
                jni::jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(name.as_ref())],
            )?
            .l()?;
        JString::cast_local(env, value).map(|value| value.to_string())
    })
}

pub fn delete_secret(name: &str) -> Result<()> {
    with_activity(|env, activity| {
        let name = JString::from_str(env, name)?;
        env.call_method(
            activity,
            jni::jni_str!("deleteSecret"),
            jni::jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(name.as_ref())],
        )?
        .v()
    })
}

pub fn set_dark_system_bars(dark: bool) -> Result<()> {
    with_activity(|env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("setDarkSystemBars"),
            jni::jni_sig!("(Z)V"),
            &[JValue::Bool(dark.into())],
        )?;
        Ok(())
    })
}

fn sync_window_insets(window: &ArchiveWindow) {
    let insets = with_activity(|env, activity| {
        let value = env.call_method(
            activity,
            jni::jni_str!("windowInsets"),
            jni::jni_sig!("()[F"),
            &[],
        )?.l()?;
        let array = JFloatArray::cast_local(env, value)?;
        let mut insets = [0.0; 5];
        array.get_region(env, 0, &mut insets)?;
        Ok(insets)
    });
    if let Ok([left, top, right, bottom, keyboard]) = insets {
        let style = window.global::<Style>();
        style.set_safe_left(left);
        style.set_safe_top(top);
        style.set_safe_right(right);
        style.set_safe_bottom(bottom);
        style.set_keyboard_open(keyboard > 0.0);
    }
}

impl App {
    pub(crate) fn poll_android_files(&mut self, window: &ArchiveWindow) {
        sync_window_insets(window);
        loop {
            let event = match self.android_file_events.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => return,
            };
            if let Some(action) = self.android_file_actions.remove(&event.request) {
                if let Err(error) = action(self, window, event.paths) {
                    window.set_status(crate::i18n::text(&error.to_string()).into());
                }
            }
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_app_writerarchive_desktop_WorkshopActivity_onFileResult(
    mut env: EnvUnowned<'_>,
    _activity: JObject<'_>,
    request: i32,
    paths: JString<'_>,
    error: JString<'_>,
) {
    let outcome = env.with_env(|_| -> jni::errors::Result<()> {
        let sender = EVENTS.read().unwrap().clone();
        if let Some(sender) = sender {
            let error = error.to_string();
            let paths = if error.is_empty() {
                serde_json::from_str::<Vec<PathBuf>>(&paths.to_string())
                    .map_err(|error| error.to_string())
            } else {
                Err(error)
            };
            let _ = sender.send(AndroidFileResult { request, paths });
        }
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}
