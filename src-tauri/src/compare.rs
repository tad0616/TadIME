//! 比較辨識方式：錄一次音，交給每一種已經設定好的辨識方式，列出結果和時間。
use crate::{audio, gemini, settings, App};
use serde::Serialize;
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

/// 比較用的錄音不用太長
const LIMIT: Duration = Duration::from_secs(60);

/// 正在比較時，用來結束錄音的通道
#[derive(Default)]
pub struct Comparing(Mutex<Option<Sender<()>>>);

#[derive(Clone, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
enum Progress {
    Recording,
    Working { engine: &'static str },
    Result { engine: &'static str, text: Option<String>, error: Option<String>, took: f32 },
    Done,
    Error { message: String },
}

fn send(app: &AppHandle, p: Progress) {
    let _ = app.emit_to("settings", "compare", p);
}

/// 開始錄音，結果陸續用 compare 事件送回。cloud 代表同意把錄音送到 Google。
#[tauri::command]
pub fn compare_start(handle: AppHandle, app: State<App>, cloud: bool) {
    let mut slot = app.comparing.0.lock().unwrap();
    if slot.is_some() {
        return;
    }
    let (stop, stopped) = channel();
    *slot = Some(stop);
    std::thread::spawn(move || {
        let wait = || {
            let _ = stopped.recv_timeout(LIMIT);
        };
        let end = match run(&handle, cloud, wait) {
            Ok(()) => Progress::Done,
            Err(message) => Progress::Error { message },
        };
        *handle.state::<App>().comparing.0.lock().unwrap() = None;
        send(&handle, end);
    });
}

#[tauri::command]
pub fn compare_stop(app: State<App>) {
    if let Some(stop) = &*app.comparing.0.lock().unwrap() {
        let _ = stop.send(());
    }
}

fn run(handle: &AppHandle, cloud: bool, wait: impl FnOnce()) -> Result<(), String> {
    let app = handle.state::<App>();
    let s = app.settings.lock().unwrap().clone();
    let key = settings::api_key().filter(|_| cloud);
    if key.is_none() && !app.local.installed() && !app.tiny.installed() {
        return Err("還沒有可以比較的辨識方式，請先下載本機模型".into());
    }

    let recorder = audio::Recorder::start()?;
    send(handle, Progress::Recording);
    wait();
    let samples = recorder.finish();
    if !audio::has_speech(&samples) {
        return Err("沒有聽到聲音，請再試一次".into());
    }

    let try_one = |engine: &'static str, listen: &dyn Fn() -> Result<Option<String>, String>| {
        let started = Instant::now();
        let (text, error) = match listen() {
            Ok(text) => (text, None),
            Err(e) => (None, Some(e)),
        };
        send(handle, Progress::Result { engine, text, error, took: started.elapsed().as_secs_f32() });
    };
    if let Some(key) = key {
        send(handle, Progress::Working { engine: "cloud" });
        try_one("cloud", &|| gemini::transcribe(&key, &s, &audio::to_wav(&samples)));
    }
    // 本機模型先載入再計時，因為平常說話時模型已經載入好了
    if app.local.installed() {
        send(handle, Progress::Working { engine: "local" });
        let _ = app.local.start();
        try_one("local", &|| app.local.transcribe(&samples, &s.vocabulary));
    }
    if app.tiny.installed() {
        send(handle, Progress::Working { engine: "tiny" });
        let _ = app.tiny.load();
        try_one("tiny", &|| app.tiny.transcribe(&samples, &s.vocabulary));
    }
    // 沒有選用的模型不要留在記憶體裡。比較期間可能改了設定，所以重新讀一次
    let engine = app.settings.lock().unwrap().engine.clone();
    app.release_unused(&engine);
    Ok(())
}
