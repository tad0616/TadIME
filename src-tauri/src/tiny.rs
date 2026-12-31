//! 輕量本機辨識：TinyASR 的中文模型。只用 CPU，直接在 TadIME 裡執行，不需要另外的引擎。
use crate::local::{fetch, sha256, OnChange, View};
use flate2::read::GzDecoder;
use std::fs::{self, File};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Mutex;
use tinyasr::{Models, Transcription, DEFAULT_BEAM};

/// 要下載的檔案。網址固定在同一次提交，內容不會變。
struct Source {
    file: &'static str,
    url: &'static str,
    /// 壓縮檔的大小和 SHA-256
    size: u64,
    sha256: &'static str,
    /// 解開後的大小，用來確認檔案完整
    unpacked: u64,
}

const MODEL: Source = Source {
    file: "tinyasr-zh.tzf",
    url: "https://raw.githubusercontent.com/dkaraush/tinyasr/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/models/zh.tzf.gz",
    size: 37_248_441,
    sha256: "5c381dab6ed388ac485c957835e3fe0d67edaebf00c98163b0666dabab478eea",
    unpacked: 49_852_403,
};
/// 判斷哪裡有人聲
const VAD: Source = Source {
    file: "tinyasr-vad.onnx",
    url: "https://raw.githubusercontent.com/dkaraush/tinyasr/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/models/silero_vad.onnx.gz",
    size: 1_936_861,
    sha256: "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
    unpacked: 2_204_103,
};

pub struct Tiny {
    dir: PathBuf,
    models: Mutex<Option<Models>>,
    view: Mutex<View>,
    downloading: AtomicBool,
    on_change: OnChange,
}

impl Tiny {
    pub fn new(dir: PathBuf, on_change: OnChange) -> Self {
        let t = Self {
            dir,
            models: Mutex::new(None),
            view: Mutex::new(View::Missing),
            downloading: AtomicBool::new(false),
            on_change,
        };
        if t.installed() {
            *t.view.lock().unwrap() = View::Stopped;
        }
        t
    }

    pub fn view(&self) -> View {
        self.view.lock().unwrap().clone()
    }

    fn set(&self, v: View) {
        *self.view.lock().unwrap() = v.clone();
        (self.on_change)(v);
    }

    pub fn installed(&self) -> bool {
        [MODEL, VAD].iter().all(|s| self.has(s))
    }

    fn has(&self, s: &Source) -> bool {
        fs::metadata(self.dir.join(s.file)).is_ok_and(|m| m.len() == s.unpacked)
    }

    /// 先載入模型，第一次說話才不用等。
    pub fn load(&self) -> Result<(), String> {
        self.load_locked(&mut self.models.lock().unwrap())
    }

    /// 不用時釋放記憶體。
    pub fn unload(&self) {
        *self.models.lock().unwrap() = None;
    }

    fn load_locked(&self, slot: &mut Option<Models>) -> Result<(), String> {
        if slot.is_some() {
            return Ok(());
        }
        if !self.installed() {
            return Err("還沒下載輕量本機模型".into());
        }
        let mut models = Models::load_file(self.dir.join(MODEL.file), self.dir.join(VAD.file))
            .map_err(|e| format!("輕量本機模型無法載入：{e}"))?;
        models.set_threads(std::thread::available_parallelism().map_or(1, |n| n.get().min(4)));
        *slot = Some(models);
        Ok(())
    }

    pub fn transcribe(&self, samples: &[f32], vocabulary: &[String]) -> Result<Option<String>, String> {
        let mut slot = self.models.lock().unwrap();
        self.load_locked(&mut slot)?;
        let models = slot.as_ref().unwrap();
        // 辨識函式庫還很新，萬一出錯只算這次失敗，不要讓整個 TadIME 卡住
        match catch_unwind(AssertUnwindSafe(|| listen(models, samples))) {
            Ok(result) => Ok(tidy(&result?).map(|t| crate::accent::match_vocabulary(&t, vocabulary))),
            Err(_) => {
                *slot = None;
                Err("輕量本機辨識中斷".into())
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
        let total = MODEL.size + VAD.size;
        let mut before = 0;
        for s in [VAD, MODEL] {
            if !self.has(&s) {
                let part = self.dir.join(format!("{}.gz.part", s.file));
                fetch(s.url, &part, s.size, |done| self.set(View::Downloading { percent: (before + done) * 100 / total }))?;
                self.set(View::Verifying);
                if sha256(&part).map_err(|e| e.to_string())? != s.sha256 {
                    let _ = fs::remove_file(&part);
                    return Err("下載的模型內容不正確，請再試一次".into());
                }
                unpack(&part, &self.dir.join(s.file)).map_err(|e| format!("模型寫入失敗，請確認磁碟空間：{e}"))?;
                let _ = fs::remove_file(&part);
            }
            before += s.size;
        }
        Ok(())
    }
}

/// 先解到暫存檔，完成後才改成正式檔名，中斷時不會留下半個模型。
fn unpack(gz: &Path, target: &Path) -> io::Result<()> {
    let temp = target.with_extension("tmp");
    let mut out = File::create(&temp)?;
    io::copy(&mut GzDecoder::new(File::open(gz)?), &mut out)?;
    out.sync_all()?;
    drop(out);
    fs::rename(temp, target)
}

fn listen(models: &Models, samples: &[f32]) -> Result<String, String> {
    let mut t = Transcription::new(models, "zh-Hant", DEFAULT_BEAM)?;
    t.push(samples);
    t.finish();
    let mut text = String::new();
    for word in t.flatten() {
        // 中文一次一個字，join 代表和前面相連；全形標點後面也不用空白
        if !word.join && !text.ends_with(is_wide_mark) {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
    Ok(text)
}

fn is_wide_mark(c: char) -> bool {
    "。，、？！；：".contains(c)
}

/// 拿掉「嗯、呃」。拿掉後連在一起的標點只留一個，句尾沒說完的逗號也去掉。
fn tidy(raw: &str) -> Option<String> {
    let mut out = String::new();
    for c in raw.trim().chars().filter(|c| !"嗯呃".contains(*c)) {
        if is_wide_mark(c) {
            match out.chars().last() {
                None => continue,
                Some('，' | '、') => drop(out.pop()),
                Some(last) if is_wide_mark(last) => continue,
                _ => {}
            }
        }
        out.push(c);
    }
    let out = out.trim_end_matches(['，', '、', ' ']);
    (!out.is_empty()).then(|| out.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn fillers_leave_clean_punctuation() {
        assert_eq!(tidy("嗯，明天四點開會，呃，記得帶筆電。").as_deref(), Some("明天四點開會，記得帶筆電。"));
        assert_eq!(tidy("我有興趣呢，嗯。").as_deref(), Some("我有興趣呢。"));
        assert_eq!(tidy("好。嗯。再見").as_deref(), Some("好。再見"));
        assert_eq!(tidy(" Yesterday was 星期一。Today is Tuesday，").as_deref(), Some("Yesterday was 星期一。Today is Tuesday"));
        assert_eq!(tidy("嗯。"), None);
        assert_eq!(tidy(""), None);
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tadime-tiny-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn missing_or_damaged_model_is_explained() {
        let dir = temp("missing");
        let t = Tiny::new(dir.clone(), Box::new(|_| ()));
        assert_eq!(t.view(), View::Missing);
        assert!(t.transcribe(&[0.0], &[]).unwrap_err().contains("還沒下載"));
        // 大小對、內容不對的檔案
        for s in [MODEL, VAD] {
            File::create(dir.join(s.file)).unwrap().set_len(s.unpacked).unwrap();
        }
        assert!(t.installed());
        assert!(t.transcribe(&[0.0], &[]).unwrap_err().contains("無法載入"));
    }

    #[test]
    fn unpacks_into_place() {
        let dir = temp("gz");
        let (gz, target) = (dir.join("a.gz"), dir.join("a.bin"));
        let mut e = flate2::write::GzEncoder::new(File::create(&gz).unwrap(), flate2::Compression::fast());
        e.write_all("模型內容".as_bytes()).unwrap();
        e.finish().unwrap();
        unpack(&gz, &target).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "模型內容");
        assert!(!dir.join("a.tmp").exists());
    }

    /// 真的下載一次並辨識。需要設定 TADIME_TINY_WAV（16 kHz、單聲道、16 位元的 WAV，中文檔名也可以）。
    #[test]
    fn downloads_and_listens() {
        let Ok(wav) = std::env::var("TADIME_TINY_WAV") else { return };
        let dir = temp("下載");
        let t = Tiny::new(dir.clone(), Box::new(|v| eprintln!("{v:?}")));
        t.download().unwrap();
        assert_eq!(t.view(), View::Stopped);
        let bytes = fs::read(wav).unwrap();
        let samples: Vec<f32> =
            bytes[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let text = t.transcribe(&samples, &[]).unwrap();
        eprintln!("{text:?}");
        assert!(text.is_some());
        assert_eq!(t.transcribe(&vec![0.0; 32_000], &[]), Ok(None));
        t.unload();
        assert!(t.transcribe(&samples, &[]).unwrap().is_some());
        let mut left: Vec<_> = fs::read_dir(&dir).unwrap().map(|f| f.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["tinyasr-vad.onnx", "tinyasr-zh.tzf"]);
    }
}
