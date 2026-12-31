//! 本機 Breeze 語音辨識：下載 Breeze ASR 25 模型，並管理辨識引擎（engine/breeze-engine.exe）。
//! 引擎是獨立程式，只透過標準輸入輸出溝通；格式見 engine/main.cpp。
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::Duration;

const MODEL_FILE: &str = "breeze-asr-25-q5_0.bin";
/// 聯發科 Breeze ASR 25 的 q5_0 版。兩個來源各自轉檔，內容完全相同，互為備援。
const SOURCES: [&str; 2] = [
    "https://huggingface.co/BRlin/Breeze-ASR-25-ggml/resolve/aa88f4e80790f72efe7c7352993097b7cfde6ff0/ggml-breeze-q5_0.bin",
    "https://huggingface.co/tecxmate/VoiceTecx-models/resolve/86ca2a1ce7f73a0eef4edc00db47b2d0aa2bd14f/ggml-breeze-asr-25-q5_0.bin",
];
const MODEL_SIZE: u64 = 1_080_732_108;
const MODEL_SHA256: &str = "9be65cda66ee424a261cae9e9864e5aceb2f1be63cc01e5b670e57d022fdf335";

/// 給設定畫面看的狀態
#[derive(Clone, Serialize, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum View {
    /// 還沒下載模型
    Missing,
    Downloading { percent: u64 },
    Verifying,
    /// 模型已就緒，引擎沒有執行
    Stopped,
    Starting,
    Ready { device: String },
    Error { message: String },
}

struct Engine {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub type OnChange = Box<dyn Fn(View) + Send + Sync>;

pub struct Local {
    exe: PathBuf,
    /// 放模型和記錄檔的資料夾
    dir: PathBuf,
    model_size: u64,
    engine: Mutex<Option<Engine>>,
    view: Mutex<View>,
    downloading: AtomicBool,
    on_change: OnChange,
}

impl Local {
    pub fn new(exe: PathBuf, dir: PathBuf, on_change: OnChange) -> Self {
        Self::with_size(exe, dir, MODEL_SIZE, on_change)
    }

    fn with_size(exe: PathBuf, dir: PathBuf, model_size: u64, on_change: OnChange) -> Self {
        let l = Self {
            exe,
            dir,
            model_size,
            engine: Mutex::new(None),
            view: Mutex::new(View::Missing),
            downloading: AtomicBool::new(false),
            on_change,
        };
        if l.installed() {
            *l.view.lock().unwrap() = View::Stopped;
        }
        l
    }

    pub fn view(&self) -> View {
        self.view.lock().unwrap().clone()
    }

    fn set(&self, v: View) {
        *self.view.lock().unwrap() = v.clone();
        (self.on_change)(v);
    }

    pub fn installed(&self) -> bool {
        fs::metadata(self.dir.join(MODEL_FILE)).is_ok_and(|m| m.len() == self.model_size)
    }

    pub fn start(&self) -> Result<(), String> {
        self.start_locked(&mut self.engine.lock().unwrap())
    }

    pub fn stop(&self) {
        if self.engine.lock().unwrap().take().is_some() {
            self.set(View::Stopped);
        }
    }

    fn start_locked(&self, slot: &mut Option<Engine>) -> Result<(), String> {
        if slot.is_some() {
            return Ok(());
        }
        if !self.installed() {
            return Err("還沒下載本機模型".into());
        }
        self.set(View::Starting);
        match spawn(&self.exe, &self.dir) {
            Ok((engine, device)) => {
                *slot = Some(engine);
                self.set(View::Ready { device });
                Ok(())
            }
            Err(message) => {
                self.set(View::Error { message: message.clone() });
                Err(message)
            }
        }
    }

    pub fn transcribe(&self, samples: &[f32], vocabulary: &[String]) -> Result<Option<String>, String> {
        let mut slot = self.engine.lock().unwrap();
        self.start_locked(&mut slot)?;
        let engine = slot.as_mut().unwrap();
        match exchange(engine, &vocabulary.join("、"), samples) {
            Ok(raw) => Ok(tidy(&raw).map(|t| crate::accent::match_vocabulary(&t, vocabulary))),
            Err(e) => {
                // 引擎可能已經結束；丟掉它，下次會重新啟動
                *slot = None;
                self.set(View::Stopped);
                Err(format!("本機辨識中斷（{e}）"))
            }
        }
    }

    pub fn download(&self) -> Result<(), String> {
        if self.downloading.swap(true, SeqCst) {
            return Ok(());
        }
        let result = self.download_inner();
        self.downloading.store(false, SeqCst);
        match &result {
            Ok(()) => self.set(View::Stopped),
            Err(message) => self.set(View::Error { message: message.clone() }),
        }
        result
    }

    fn download_inner(&self) -> Result<(), String> {
        fs::create_dir_all(&self.dir).map_err(|e| format!("無法建立模型資料夾：{e}"))?;
        let part = self.dir.join(format!("{MODEL_FILE}.part"));
        let mut last = String::new();
        for url in SOURCES {
            let progress = |done: u64| self.set(View::Downloading { percent: done * 100 / self.model_size });
            match fetch(url, &part, self.model_size, progress) {
                Ok(()) => {
                    self.set(View::Verifying);
                    if sha256(&part).map_err(|e| e.to_string())? != MODEL_SHA256 {
                        let _ = fs::remove_file(&part);
                        last = "下載的模型內容不正確，請再試一次".into();
                        continue;
                    }
                    return fs::rename(&part, self.dir.join(MODEL_FILE)).map_err(|e| format!("無法儲存模型：{e}"));
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}

fn spawn(exe: &Path, dir: &Path) -> Result<(Engine, String), String> {
    if !exe.is_file() {
        return Err("找不到 engine 資料夾裡的 breeze-engine.exe，請和 TadIME.exe 放在一起".into());
    }
    let log = File::create(dir.join("engine.log")).map_err(|e| format!("無法建立記錄檔：{e}"))?;
    let mut cmd = Command::new(exe);
    // 在模型資料夾執行、只傳檔名，路徑有中文也不會出錯
    cmd.arg(MODEL_FILE).current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(log);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("本機辨識引擎無法啟動：{e}"))?;
    let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let mut engine = Engine { child, stdin, stdout: BufReader::new(stdout) };
    let mut line = String::new();
    let _ = engine.stdout.read_line(&mut line);
    match line.trim_end().split_once('\t') {
        Some(("ready", device)) => Ok((engine, device.to_string())),
        _ => Err("本機辨識引擎無法啟動，原因記錄在 engine.log".into()),
    }
}

fn exchange(e: &mut Engine, prompt: &str, samples: &[f32]) -> io::Result<String> {
    let mut msg = Vec::with_capacity(8 + prompt.len() + samples.len() * 4);
    msg.extend((prompt.len() as u32).to_le_bytes());
    msg.extend(prompt.as_bytes());
    msg.extend((samples.len() as u32).to_le_bytes());
    for s in samples {
        msg.extend(s.to_le_bytes());
    }
    e.stdin.write_all(&msg)?;
    e.stdin.flush()?;
    let mut head = [0u8; 8];
    e.stdout.read_exact(&mut head)?;
    let status = u32::from_le_bytes(head[..4].try_into().unwrap());
    let mut text = vec![0u8; u32::from_le_bytes(head[4..].try_into().unwrap()) as usize];
    e.stdout.read_exact(&mut text)?;
    if status != 0 {
        return Err(io::Error::other("引擎回報錯誤"));
    }
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// 下載到 part；檔案已有一部分時從中斷處接續。
pub fn fetch(url: &str, part: &Path, size: u64, progress: impl Fn(u64)) -> Result<(), String> {
    let net = |_| "下載中斷，請檢查網路後再按一次，會從中斷處繼續".to_string();
    let mut done = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if done > size {
        done = 0;
    }
    if done == size {
        return Ok(());
    }
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(None)
        .build()
        .map_err(|e| e.to_string())?;
    let mut r = client.get(url).header("Range", format!("bytes={done}-")).send().map_err(net)?;
    let resume = match r.status().as_u16() {
        206 => true,
        200 => false,
        s => return Err(format!("模型下載失敗（HTTP {s}）")),
    };
    let disk = |e: io::Error| format!("模型寫入失敗，請確認磁碟空間：{e}");
    let mut file = OpenOptions::new().create(true).write(true).append(resume).truncate(!resume).open(part).map_err(disk)?;
    if !resume {
        done = 0;
    }
    let mut buf = vec![0u8; 1 << 18];
    let mut shown = u64::MAX;
    loop {
        let n = r.read(&mut buf).map_err(|_| "下載中斷，請檢查網路後再按一次，會從中斷處繼續".to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(disk)?;
        done += n as u64;
        if done * 100 / size != shown {
            shown = done * 100 / size;
            progress(done);
        }
    }
    file.sync_all().map_err(disk)?;
    if done == size {
        Ok(())
    } else {
        Err("下載中斷，請檢查網路後再按一次，會從中斷處繼續".into())
    }
}

pub fn sha256(path: &Path) -> io::Result<String> {
    let mut h = Sha256::new();
    io::copy(&mut File::open(path)?, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

/// Whisper 系列模型遇到雜音時，常會冒出訓練資料裡的字幕署名
const HALLUCINATIONS: [&str; 6] = ["Zither Harp", "Amara.org", "字幕志愿者", "字幕志願者", "明镜与点点", "明鏡與點點"];

/// Breeze 不加標點，停頓處是空格或分段。這裡把停頓換成逗號，並拿掉單獨的「嗯、呃」。
fn tidy(raw: &str) -> Option<String> {
    let mut out = String::new();
    let lines = raw.lines().filter(|l| !HALLUCINATIONS.iter().any(|h| l.contains(h)));
    for part in lines.flat_map(split_pauses) {
        let part = part.replace(['嗯', '呃'], "");
        let part = part.trim_matches(|c: char| c.is_whitespace() || "，、,".contains(c));
        if part.is_empty() {
            continue;
        }
        if out.chars().last().is_some_and(|c| !"。，、？！；：.,?!;:".contains(c)) {
            out.push('，');
        }
        out.push_str(part);
    }
    (!out.is_empty()).then_some(out)
}

/// 在兩個中文字之間的空白處切開；英文單字之間的空白保留。
fn split_pauses(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.trim().chars().collect();
    let mut parts = vec![String::new()];
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            let end = (i..chars.len()).find(|&j| !chars[j].is_whitespace()).unwrap_or(chars.len());
            if i > 0 && end < chars.len() && is_cjk(chars[i - 1]) && is_cjk(chars[end]) {
                parts.push(String::new());
            } else {
                parts.last_mut().unwrap().push(' ');
            }
            i = end;
        } else {
            parts.last_mut().unwrap().push(chars[i]);
            i += 1;
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tadime-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn pauses_become_commas_and_fillers_go() {
        assert_eq!(tidy(" 嗯 明天四點開會\n記得帶筆電\n").as_deref(), Some("明天四點開會，記得帶筆電"));
        assert_eq!(tidy("用 XOOPS 的 tad tools 模組 呃 就可以").as_deref(), Some("用 XOOPS 的 tad tools 模組，就可以"));
        assert_eq!(tidy("好。\n再見").as_deref(), Some("好。再見"));
        assert_eq!(tidy(" 嗯\n"), None);
        assert_eq!(tidy("字幕製作人Zither Harp\n"), None);
    }

    /// 支援續傳的假檔案伺服器
    fn serve(body: &'static [u8], hits: usize, cut: Option<usize>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for i in 0..hits {
                let (mut s, _) = l.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let from: usize = req.split("bytes=").nth(1).unwrap().split('-').next().unwrap().parse().unwrap();
                let rest = &body[from..];
                write!(s, "HTTP/1.1 206 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", rest.len()).unwrap();
                let end = if i == 0 { cut.unwrap_or(rest.len()) } else { rest.len() };
                let _ = s.write_all(&rest[..end]);
            }
        });
        url
    }

    #[test]
    fn download_resumes_after_interruption() {
        let part = temp("dl").join("m.part");
        let url = serve(b"0123456789", 2, Some(4));
        assert!(fetch(&url, &part, 10, |_| ()).unwrap_err().contains("繼續"));
        assert_eq!(fs::read(&part).unwrap(), b"0123");
        fetch(&url, &part, 10, |_| ()).unwrap();
        assert_eq!(fs::read(&part).unwrap(), b"0123456789");
        assert_eq!(sha256(&part).unwrap(), "84d89877f0d4041efb6bf91a16f0248f2fd573e6af05c19f96bedb9f882f7882");
    }

    #[test]
    fn missing_model_and_engine_are_explained() {
        let dir = temp("missing");
        let l = Local::with_size(dir.join("no.exe"), dir.clone(), 3, Box::new(|_| ()));
        assert_eq!(l.view(), View::Missing);
        assert!(l.transcribe(&[0.0], &[]).unwrap_err().contains("還沒下載"));
        fs::write(dir.join(MODEL_FILE), "abc").unwrap();
        assert!(l.transcribe(&[0.0], &[]).unwrap_err().contains("breeze-engine.exe"));
        assert!(matches!(l.view(), View::Error { .. }));
    }

    /// 用真的引擎跑一次。需要設定 TADIME_ENGINE 和 TADIME_MODEL。
    #[test]
    fn talks_to_real_engine() {
        let (Ok(exe), Ok(model)) = (std::env::var("TADIME_ENGINE"), std::env::var("TADIME_MODEL")) else { return };
        let dir = temp("模型");
        let size = fs::copy(model, dir.join(MODEL_FILE)).unwrap();
        let l = Local::with_size(exe.into(), dir, size, Box::new(|v| eprintln!("{v:?}")));
        let tone: Vec<f32> = (0..32_000).map(|i| (i as f32 * 0.17).sin() * 0.3).collect();
        for _ in 0..2 {
            eprintln!("{:?}", l.transcribe(&tone, &["XOOPS".into()]).unwrap());
        }
        assert!(matches!(l.view(), View::Ready { .. }));
        // 引擎意外結束後，下一次會自動重新啟動
        l.engine.lock().unwrap().as_mut().unwrap().child.kill().unwrap();
        assert!(l.transcribe(&tone, &[]).is_err());
        assert!(l.transcribe(&tone, &[]).is_ok());
        l.stop();
        assert_eq!(l.view(), View::Stopped);
    }
}
