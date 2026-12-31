mod accent;
mod audio;
mod compare;
mod fix;
mod gemini;
mod local;
mod session;
mod settings;
mod system;
mod tiny;
mod vocab;

use audio::Recorder;
use local::{Local, View};
use serde::Serialize;
use session::{Action, Mode, Session};
use settings::Settings;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, WindowEvent};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;
use tiny::Tiny;

/// 單次錄音上限。內嵌音訊的請求不能超過 20 MB。
const MAX_RECORDING: Duration = Duration::from_secs(5 * 60);

struct App {
    path: PathBuf,
    settings: Mutex<Settings>,
    last_text: Mutex<Option<String>>,
    /// 上一次修正或修改前的原文，改壞了可以從系統匣拿回來
    last_original: Mutex<Option<String>>,
    /// 辨識失敗的錄音留著，可以從系統匣重試
    failed: Mutex<Option<Vec<f32>>>,
    /// 本機 Breeze
    local: Local,
    /// 輕量本機 TinyASR
    tiny: Tiny,
    comparing: compare::Comparing,
    /// 每次處理的編號；取消時加一，晚到的結果就會被丟掉
    job: AtomicU64,
}

impl App {
    /// 用選定的本機模型辨識。
    fn listen_locally(&self, s: &Settings, samples: &[f32]) -> Result<Option<String>, String> {
        if s.engine == "tiny" {
            self.tiny.transcribe(samples, &s.vocabulary)
        } else {
            self.local.transcribe(samples, &s.vocabulary)
        }
    }

    /// 釋放沒有選用的本機模型。
    fn release_unused(&self, engine: &str) {
        if engine != "local" {
            self.local.stop();
        }
        if engine != "tiny" {
            self.tiny.unload();
        }
    }
}

#[derive(Clone, Serialize)]
struct Status {
    state: &'static str,
    message: Option<String>,
}

fn status(app: &AppHandle, state: &'static str) {
    let _ = app.emit_to("overlay", "status", Status { state, message: None });
}

fn status_text(app: &AppHandle, state: &'static str, message: &str) {
    let _ = app.emit_to("overlay", "status", Status { state, message: Some(message.into()) });
}

fn notice(app: &AppHandle, message: impl Into<String>) {
    let _ = app.emit_to("overlay", "status", Status { state: "error", message: Some(message.into()) });
}

fn info(app: &AppHandle, message: impl Into<String>) {
    let _ = app.emit_to("overlay", "status", Status { state: "info", message: Some(message.into()) });
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Loaded {
    settings: Settings,
    has_key: bool,
    local: View,
    tiny: View,
    version: &'static str,
}

#[tauri::command]
fn get_settings(app: State<App>) -> Loaded {
    Loaded {
        settings: app.settings.lock().unwrap().clone(),
        has_key: settings::api_key().is_some(),
        local: app.local.view(),
        tiny: app.tiny.view(),
        version: env!("CARGO_PKG_VERSION"),
    }
}

#[tauri::command]
fn save_settings(handle: AppHandle, app: State<App>, settings: Settings) -> Result<(), String> {
    settings.save(&app.path)?;
    system::set_keys(&settings.hotkey, &settings.editkey, &settings.fixkey);
    let auto = handle.autolaunch();
    if auto.is_enabled().unwrap_or(false) != settings.autostart {
        let r = if settings.autostart { auto.enable() } else { auto.disable() };
        r.map_err(|e| format!("無法變更自動啟動：{e}"))?;
    }
    let engine = settings.engine.clone();
    let before = std::mem::replace(&mut *app.settings.lock().unwrap(), settings).engine;
    if before != engine {
        switch_engine(&handle, engine);
    }
    Ok(())
}

/// 先載入選用的本機模型，並釋放另一個占用的記憶體。
fn switch_engine(app: &AppHandle, engine: String) {
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<App>();
        state.release_unused(&engine);
        // 載入失敗的原因，會顯示在設定畫面或下次說話時
        if engine == "local" && state.local.installed() {
            let _ = state.local.start();
        } else if engine == "tiny" && state.tiny.installed() {
            let _ = state.tiny.load();
        }
    });
}

#[tauri::command(async)]
fn download_model(handle: AppHandle, app: State<App>, engine: String) -> Result<(), String> {
    if engine == "tiny" {
        app.tiny.download()?;
    } else {
        app.local.download()?;
    }
    if app.settings.lock().unwrap().engine == engine {
        switch_engine(&handle, engine);
    }
    Ok(())
}

#[tauri::command(async)]
fn set_api_key(app: State<App>, key: String) -> Result<(), String> {
    let model = app.settings.lock().unwrap().model.clone();
    if key.is_empty() {
        return gemini::check_key(&settings::api_key().ok_or("請先貼上金鑰")?, &model);
    }
    gemini::check_key(&key, &model)?;
    settings::store_api_key(&key)
}

/// 回傳 false 代表使用者按了取消。
#[tauri::command(async)]
fn export_vocabulary(window: tauri::WebviewWindow, words: Vec<String>) -> Result<bool, String> {
    let chosen = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("匯出常用詞")
        .add_filter("文字檔", &["txt"])
        .set_file_name("TadIME常用詞.txt")
        .blocking_save_file();
    let Some(file) = chosen else { return Ok(false) };
    let path = file.into_path().map_err(|e| e.to_string())?;
    std::fs::write(path, vocab::export(&words)).map_err(|e| format!("無法寫入檔案：{e}"))?;
    Ok(true)
}

#[derive(Serialize)]
struct Imported {
    words: Vec<String>,
    added: usize,
}

/// 讀取檔案並和現有的詞合併。回傳 None 代表使用者按了取消。
#[tauri::command(async)]
fn import_vocabulary(window: tauri::WebviewWindow, words: Vec<String>) -> Result<Option<Imported>, String> {
    let chosen = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("匯入常用詞")
        .add_filter("文字檔", &["txt"])
        .blocking_pick_file();
    let Some(file) = chosen else { return Ok(None) };
    let path = file.into_path().map_err(|e| e.to_string())?;
    let bytes = std::fs::read(path).map_err(|e| format!("無法讀取檔案：{e}"))?;
    let (words, added) = vocab::import(&words, &bytes)?;
    Ok(Some(Imported { words, added }))
}

/// 使用說明和程式放在同一個資料夾。
#[tauri::command]
fn open_help() -> Result<(), String> {
    let file = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("使用說明.html");
    if !file.is_file() {
        return Err("找不到「使用說明.html」，它應該和 TadIME.exe 放在一起".into());
    }
    system::open(&file)
}

fn show_settings(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// 把狀態列移到滑鼠所在螢幕的下方中央。
fn place_overlay(app: &AppHandle) {
    let (Some(w), Ok(cursor)) = (app.get_webview_window("overlay"), app.cursor_position()) else { return };
    let monitor = app
        .monitor_from_point(cursor.x, cursor.y)
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten());
    if let (Some(m), Ok(size)) = (monitor, w.outer_size()) {
        let area = m.work_area();
        let x = area.position.x + (area.size.width as i32 - size.width as i32) / 2;
        let y = area.position.y + area.size.height as i32 - size.height as i32 - 24;
        let _ = w.set_position(PhysicalPosition::new(x, y));
    }
}

#[derive(Clone, Serialize)]
struct Timing {
    engine: String,
    audio: f32,
    took: f32,
}

fn recognize(app: &AppHandle, samples: &[f32]) -> Result<Option<String>, String> {
    let state = app.state::<App>();
    let s = state.settings.lock().unwrap().clone();
    let started = Instant::now();
    let text = if s.is_cloud() {
        let key = settings::api_key().ok_or("還沒設定 API 金鑰")?;
        gemini::transcribe(&key, &s, &audio::to_wav(samples))?
    } else {
        state.listen_locally(&s, samples)?
    };
    let timing = Timing {
        engine: s.engine,
        audio: samples.len() as f32 / audio::RATE as f32,
        took: started.elapsed().as_secs_f32(),
    };
    let _ = app.emit_to("settings", "timing", timing);
    Ok(text)
}

/// 現在的辨識方式還缺金鑰或模型嗎？
fn needs_setup(app: &App) -> bool {
    match app.settings.lock().unwrap().engine.as_str() {
        "local" => !app.local.installed(),
        "tiny" => !app.tiny.installed(),
        _ => settings::api_key().is_none(),
    }
}

enum Event {
    Key(session::Key),
    Done(u64),
}

/// 要修改的原文。按下按鍵就開始複製，和錄音同時進行，才不會漏掉開頭的話。
enum Selection {
    Waiting(Receiver<Result<String, String>>),
    Ready(String),
}

/// 錄音主迴圈。麥克風串流只能待在同一個執行緒，所以全部在這裡處理。
fn control(app: AppHandle, events: Receiver<Event>, done: Arc<dyn Fn(u64) + Send + Sync>) {
    let state = app.state::<App>();
    let mut session = Session::new();
    let mut recorder: Option<(Recorder, Instant)> = None;
    // 口述修改用：選取的文字，以及它所在的視窗
    let mut selection: Option<(Selection, isize)> = None;

    loop {
        let event = if recorder.is_some() {
            events.recv_timeout(Duration::from_millis(60))
        } else {
            events.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let mut action = match event {
            Ok(Event::Key(k)) => session.on_key(k, Instant::now()),
            Ok(Event::Done(id)) => {
                if id == state.job.load(SeqCst) {
                    session.reset();
                    system::set_active(false);
                }
                Action::None
            }
            Err(RecvTimeoutError::Timeout) => Action::None,
            Err(RecvTimeoutError::Disconnected) => return,
        };

        if let Some((r, started)) = &recorder {
            let _ = app.emit_to("overlay", "level", r.level());
            if let Some(mode) = session.mode().filter(|_| started.elapsed() > MAX_RECORDING) {
                session.processing();
                action = Action::Finish(mode);
            }
        }
        // 沒有選取文字就馬上說，不要讓使用者白講
        if let Some((Selection::Waiting(rx), window)) = &selection {
            match rx.try_recv() {
                Ok(Ok(text)) => selection = Some((Selection::Ready(text), *window)),
                Ok(Err(e)) => {
                    (selection, recorder) = (None, None);
                    session.reset();
                    system::set_active(false);
                    notice(&app, e);
                    continue;
                }
                Err(_) => {}
            }
        }

        match action {
            Action::None => {}
            Action::Start(mode) => {
                place_overlay(&app);
                if needs_setup(&state) || (mode == Mode::Edit && settings::api_key().is_none()) {
                    session.reset();
                    show_settings(&app);
                    continue;
                }
                selection = (mode == Mode::Edit).then(|| {
                    let (tx, rx) = channel();
                    let window = system::foreground();
                    std::thread::spawn(move || tx.send(selected_text("修改")));
                    (Selection::Waiting(rx), window)
                });
                match Recorder::start() {
                    Ok(r) => {
                        recorder = Some((r, Instant::now()));
                        system::set_active(true);
                        match mode {
                            Mode::Dictate => status(&app, "recording"),
                            Mode::Edit => status_text(&app, "recording", "說出要怎麼改，放開結束"),
                        }
                    }
                    Err(e) => {
                        selection = None;
                        session.reset();
                        notice(&app, e);
                    }
                }
            }
            Action::Latch(Mode::Dictate) => status(&app, "latched"),
            Action::Latch(Mode::Edit) => status_text(&app, "latched", "說出要怎麼改，再按一下結束"),
            Action::Cancel => {
                (selection, recorder) = (None, None);
                state.job.fetch_add(1, SeqCst);
                system::set_active(false);
                status(&app, "idle");
            }
            Action::Fix => {
                place_overlay(&app);
                if settings::api_key().is_none() {
                    session.reset();
                    show_settings(&app);
                    continue;
                }
                system::set_active(true);
                status_text(&app, "processing", "修正選字中…");
                let id = state.job.fetch_add(1, SeqCst) + 1;
                let (app, done, target) = (app.clone(), done.clone(), system::foreground());
                std::thread::spawn(move || {
                    let text = fix_selection(&app, id, target);
                    done(id);
                    if let Some(Err(e)) = text.map(|t| system::paste(&t)) {
                        notice(&app, e);
                    }
                });
            }
            Action::Finish(mode) => {
                let samples = recorder.take().map(|(r, _)| r.finish()).unwrap_or_default();
                let selection = selection.take();
                if !audio::has_speech(&samples) {
                    session.reset();
                    system::set_active(false);
                    notice(&app, "沒有聽到聲音");
                    continue;
                }
                match mode {
                    Mode::Dictate => status(&app, "processing"),
                    Mode::Edit => status_text(&app, "processing", "修改文字中…"),
                }
                let id = state.job.fetch_add(1, SeqCst) + 1;
                let (app, done, target) = (app.clone(), done.clone(), system::foreground());
                std::thread::spawn(move || {
                    let text = match selection {
                        Some((selection, window)) => edit_selection(&app, id, window, selection, &samples),
                        None => process(&app, id, target, samples),
                    };
                    // 先放行，貼上後等待還原剪貼簿的期間就能講下一句
                    done(id);
                    if let Some(text) = text {
                        if let Err(e) = system::paste(&text) {
                            notice(&app, e);
                        }
                    }
                });
            }
        }
    }
}

/// 辨識並處理各種結果；回傳值是可以直接貼上的文字。
fn process(app: &AppHandle, id: u64, target: isize, samples: Vec<f32>) -> Option<String> {
    let state = app.state::<App>();
    let result = recognize(app, &samples);
    if state.job.load(SeqCst) != id {
        return None; // 已取消
    }
    match result {
        Ok(Some(text)) => {
            *state.last_text.lock().unwrap() = Some(text.clone());
            if window_changed(app, target, &text) {
                return None;
            }
            status(app, "idle");
            return Some(text);
        }
        Ok(None) => notice(app, "沒有聽到說話"),
        Err(e) => {
            *state.failed.lock().unwrap() = Some(samples);
            notice(app, format!("{e}。可從系統匣重試"));
        }
    }
    None
}

/// 等待時換了視窗，直接貼可能會貼錯地方，改放剪貼簿。
fn window_changed(app: &AppHandle, target: isize, text: &str) -> bool {
    if system::foreground() == target {
        return false;
    }
    match system::copy(text) {
        Ok(()) => info(app, "視窗已切換，文字放在剪貼簿"),
        Err(e) => notice(app, e),
    }
    true
}

/// 取得選取的文字並修正選字；回傳值是可以直接貼上、取代選取範圍的文字。
fn fix_selection(app: &AppHandle, id: u64, target: isize) -> Option<String> {
    let state = app.state::<App>();
    let result = (|| {
        let original = selected_text("修正")?;
        let key = settings::api_key().ok_or("還沒設定 API 金鑰")?;
        let s = state.settings.lock().unwrap().clone();
        let fixed = gemini::fix(&key, &s, original.trim())?;
        Ok::<_, String>((fix::restore_layout(&original, &fixed), original))
    })();
    if state.job.load(SeqCst) != id {
        return None; // 已取消
    }
    let (fixed, original) = match result {
        Ok(r) => r,
        Err(e) => {
            notice(app, e);
            return None;
        }
    };
    if fixed == original {
        info(app, "沒有發現選錯的字");
        return None;
    }
    if !fix::is_plausible(&original, &fixed) {
        notice(app, "修正結果和原文差太多，沒有更動");
        return None;
    }
    replace_selection(app, target, original, fixed, |a, b| fix::summary(a, b))
}

/// 修正和口述修改共同的最後一步：留下備份，決定直接貼上還是放剪貼簿。
/// 回傳值是可以直接貼上、取代選取範圍的文字。
fn replace_selection(
    app: &AppHandle,
    target: isize,
    original: String,
    new: String,
    summary: impl Fn(&str, &str) -> String,
) -> Option<String> {
    let state = app.state::<App>();
    let summary = summary(&original, &new);
    let whole_line = fix::is_whole_line(&original);
    *state.last_text.lock().unwrap() = Some(new.clone());
    *state.last_original.lock().unwrap() = Some(original);
    if window_changed(app, target, &new) {
        return None;
    }
    if whole_line {
        match system::copy(&new) {
            Ok(()) => info(app, format!("{summary}。請按 Ctrl+V 貼上")),
            Err(e) => notice(app, e),
        }
        return None;
    }
    info(app, summary);
    Some(new)
}

/// 取得選取的文字；沒有選取或太長時回傳要顯示的說明。
fn selected_text(purpose: &str) -> Result<String, String> {
    let text = system::copy_selection()?.ok_or(format!("請先選取要{purpose}的文字"))?;
    if text.chars().count() > fix::MAX_CHARS {
        return Err(format!("一次最多{purpose} {} 個字", fix::MAX_CHARS));
    }
    Ok(text)
}

/// 依口述的指示修改選取的文字；回傳值是可以直接貼上、取代選取範圍的文字。
fn edit_selection(app: &AppHandle, id: u64, target: isize, selection: Selection, samples: &[f32]) -> Option<String> {
    let state = app.state::<App>();
    let result = (|| {
        let original = match selection {
            Selection::Ready(text) => text,
            Selection::Waiting(rx) => rx.recv().map_err(|e| e.to_string())??,
        };
        let key = settings::api_key().ok_or("還沒設定 API 金鑰")?;
        let s = state.settings.lock().unwrap().clone();
        let text = original.trim();
        let edited = if s.is_cloud() {
            gemini::edit(&key, &s, text, gemini::Instruction::Audio(&audio::to_wav(samples)))?
        } else {
            // 選了本機辨識，錄音就不送出去，只送辨識後的文字
            let spoken = state.listen_locally(&s, samples)?.ok_or("沒有聽到說話")?;
            gemini::edit(&key, &s, text, gemini::Instruction::Text(&spoken))?
        };
        let edited = edited.ok_or("聽不出要怎麼改，請再說一次")?;
        Ok::<_, String>((fix::restore_layout(&original, &edited), original))
    })();
    if state.job.load(SeqCst) != id {
        return None; // 已取消
    }
    match result {
        Ok((new, original)) if new == original => info(app, "內容沒有改變"),
        Ok((new, original)) => {
            return replace_selection(app, target, original, new, |_, _| "已修改，不滿意可按 Ctrl+Z".into());
        }
        Err(e) => notice(app, e),
    }
    None
}

fn retry(app: AppHandle) {
    std::thread::spawn(move || {
        let state = app.state::<App>();
        place_overlay(&app);
        let Some(samples) = state.failed.lock().unwrap().clone() else {
            return notice(&app, "沒有需要重試的錄音");
        };
        status(&app, "processing");
        match recognize(&app, &samples) {
            Ok(text) => {
                *state.failed.lock().unwrap() = None;
                let Some(text) = text else { return notice(&app, "沒有聽到說話") };
                let copied = system::copy(&text);
                *state.last_text.lock().unwrap() = Some(text);
                match copied {
                    Ok(()) => info(&app, "完成，文字放在剪貼簿"),
                    Err(e) => notice(&app, e),
                }
            }
            Err(e) => notice(&app, e),
        }
    });
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let item = |id, text| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[
            &item("settings", "設定")?,
            &item("help", "使用說明")?,
            &item("copy", "複製上一次的文字")?,
            &item("original", "複製修改前的原文")?,
            &item("retry", "重試失敗的錄音")?,
            &PredefinedMenuItem::separator(app)?,
            &item("quit", "結束")?,
        ],
    )?;
    TrayIconBuilder::new()
        .icon(app.default_window_icon().expect("缺少圖示").clone())
        .tooltip(concat!("TadIME ", env!("CARGO_PKG_VERSION")))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "settings" => show_settings(app),
            id @ ("copy" | "original") => {
                place_overlay(app);
                let state = app.state::<App>();
                let saved = if id == "copy" { &state.last_text } else { &state.last_original };
                let last = saved.lock().unwrap().clone();
                match last.map(|t| system::copy(&t)) {
                    Some(Ok(())) => info(app, "已複製"),
                    Some(Err(e)) => notice(app, e),
                    None => notice(app, "還沒有文字可以複製"),
                }
            }
            "help" => {
                if let Err(e) = open_help() {
                    place_overlay(app);
                    notice(app, e);
                }
            }
            "retry" => retry(app.clone()),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show_settings(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

/// 啟動時的程式檔位置和版本特徵（大小、修改時間）
static STARTED_AS: OnceLock<(PathBuf, FileId)> = OnceLock::new();
type FileId = (u64, Option<SystemTime>);

fn file_id(path: &Path) -> Option<FileId> {
    std::fs::metadata(path).ok().map(|m| (m.len(), m.modified().ok()))
}

/// 又被打開一次時：如果同一個位置的程式檔已經換成別的版本，就讓新版接手。
/// 回傳 true 代表新版已啟動，這一版會結束。
fn hand_over(app: &AppHandle) -> bool {
    let Some((path, id)) = STARTED_AS.get() else { return false };
    if file_id(path).is_none_or(|now| now == *id) {
        return false;
    }
    let pid = std::process::id().to_string();
    if std::process::Command::new(path).args([REPLACE, &pid]).spawn().is_err() {
        return false;
    }
    app.exit(0);
    true
}

/// 新版接手時的參數，後面接舊版的程序編號
const REPLACE: &str = "--replace";

/// 安裝和移除程式用這個參數請執行中的 TadIME 結束
const QUIT: &str = "--quit";

pub fn run() {
    if let Ok(path) = std::env::current_exe() {
        if let Some(id) = file_id(&path) {
            let _ = STARTED_AS.set((path, id));
        }
    }
    let args: Vec<String> = std::env::args().collect();
    let quit = args.iter().any(|a| a == QUIT);
    let replacing = args.iter().position(|a| a == REPLACE).and_then(|i| args.get(i + 1)?.parse().ok());
    if let Some(pid) = replacing {
        system::wait_for_exit(pid);
        // 剛才被使用者打開、負責通知舊版的那個程式也要結束，才不會被當成重複執行
        std::thread::sleep(Duration::from_millis(300));
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if args.iter().any(|a| a == QUIT) {
                app.exit(0);
            } else if !hand_over(app) {
                show_settings(app);
            }
        }))
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![get_settings, save_settings, set_api_key, download_model, export_vocabulary, import_vocabulary, open_help, compare::compare_start, compare::compare_stop])
        .on_window_event(|w, e| {
            // 關閉設定視窗只是收到系統匣
            if let WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                if w.label() == "settings" {
                    let _ = w.hide();
                }
            }
        })
        .setup(move |app| {
            if quit {
                // 走到這裡代表沒有其他 TadIME 在執行，沒事可做
                std::process::exit(0);
            }
            let handle = app.handle().clone();
            let path = app.path().app_config_dir()?.join("settings.json");
            let settings = Settings::load(&path);
            system::set_keys(&settings.hotkey, &settings.editkey, &settings.fixkey);
            let notify = |event: &'static str| {
                let handle = handle.clone();
                Box::new(move |v: View| drop(handle.emit_to("settings", event, v)))
            };
            let models = app.path().app_local_data_dir()?.join("models");
            let exe = std::env::current_exe()?.with_file_name("engine").join("breeze-engine.exe");
            let engine = settings.engine.clone();
            app.manage(App {
                path,
                settings: Mutex::new(settings),
                last_text: Mutex::new(None),
                last_original: Mutex::new(None),
                failed: Mutex::new(None),
                local: Local::new(exe, models.clone(), notify("local")),
                tiny: Tiny::new(models, notify("tiny")),
                comparing: Default::default(),
                job: AtomicU64::new(0),
            });
            // 視窗一定要在上面的狀態準備好之後才建立。
            // Windows 會在建立視窗時就載入頁面並讀取設定，太早建立會讀不到。
            for config in &app.config().app.windows {
                tauri::WebviewWindowBuilder::from_config(&handle, config)?.build()?;
            }
            tray(&handle)?;
            if let Some(w) = app.get_webview_window("settings") {
                w.set_title(concat!("TadIME 設定（", env!("CARGO_PKG_VERSION"), "）"))?;
            }
            if let Some(w) = app.get_webview_window("overlay") {
                w.set_ignore_cursor_events(true)?;
            }
            place_overlay(&handle);
            if replacing.is_some() || needs_setup(&app.state::<App>()) {
                show_settings(&handle);
            }
            switch_engine(&handle, engine);

            let (tx, rx) = channel();
            let (key_tx, key_rx) = channel();
            system::listen(key_tx);
            let forward = tx.clone();
            std::thread::spawn(move || {
                for k in key_rx {
                    let _ = forward.send(Event::Key(k));
                }
            });
            let done = Arc::new(move |id| {
                let _ = tx.send(Event::Done(id));
            });
            std::thread::spawn(move || control(handle, rx, done));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("TadIME 無法啟動");
}
