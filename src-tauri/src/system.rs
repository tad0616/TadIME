//! 直接呼叫 Windows 的部分：全域按鍵、前景視窗、複製選取和貼上文字。
use crate::session::{Key, Mode, Tap};
use std::sync::mpsc::Sender;

#[cfg(windows)]
mod imp {
    use super::*;
    use arboard::{Clipboard, SetExtWindows};
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    static KEYS: OnceLock<Sender<Key>> = OnceLock::new();
    static HOTKEY: AtomicU32 = AtomicU32::new(VK_RMENU as u32);
    /// 口述修改鍵（0 = 不使用）
    static EDITKEY: AtomicU32 = AtomicU32::new(0);
    /// 修正選字鍵（0 = 不使用）
    static FIXKEY: AtomicU32 = AtomicU32::new(0);
    static TAP: Mutex<Tap> = Mutex::new(Tap::new());
    /// 借用剪貼簿到還原為止，不讓兩個動作交錯
    static CLIPBOARD: Mutex<()> = Mutex::new(());
    /// 目前按著的說話鍵或口述修改鍵（0 = 沒按），用來濾掉長按時的重複事件
    static HELD: AtomicU32 = AtomicU32::new(0);
    /// 錄音或處理中才攔截 Esc
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    static ESC_EATEN: AtomicBool = AtomicBool::new(false);

    fn vk(name: &str) -> u32 {
        match name {
            "RAlt" => VK_RMENU as u32,
            "RCtrl" => VK_RCONTROL as u32,
            "F8" => VK_F8 as u32,
            "F9" => VK_F9 as u32,
            _ => 0,
        }
    }

    pub fn set_keys(hotkey: &str, editkey: &str, fixkey: &str) {
        // 換按鍵時若正按著舊的鍵，不要讓它卡在「按住」
        HELD.store(0, SeqCst);
        HOTKEY.store(vk(hotkey), SeqCst);
        EDITKEY.store(vk(editkey), SeqCst);
        FIXKEY.store(vk(fixkey), SeqCst);
    }

    pub fn set_active(active: bool) {
        ACTIVE.store(active, SeqCst);
    }

    // 這裡必須很快返回，否則 Windows 會移除 hook，所以只送訊息。
    unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let vk = (*(lp as *const KBDLLHOOKSTRUCT)).vkCode;
            let down = matches!(wp as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let send = |k| {
                if let Some(tx) = KEYS.get() {
                    let _ = tx.send(k);
                }
            };
            let mode = if vk == HOTKEY.load(SeqCst) {
                Some(Mode::Dictate)
            } else if vk == EDITKEY.load(SeqCst) {
                Some(Mode::Edit)
            } else {
                None
            };
            if let Some(mode) = mode {
                let held = HELD.load(SeqCst);
                if down && held == 0 {
                    HELD.store(vk, SeqCst);
                    send(Key::Down(mode));
                } else if !down && held == vk {
                    HELD.store(0, SeqCst);
                    send(Key::Up(mode));
                }
                return 1;
            }
            let is_fix = vk == FIXKEY.load(SeqCst);
            if TAP.lock().is_ok_and(|mut t| t.on_key(is_fix, down, Instant::now())) {
                send(Key::Fix);
            }
            // 右 Ctrl 要照常交給系統，功能鍵才攔下
            if is_fix && vk != VK_RCONTROL as u32 {
                return 1;
            }
            if vk == VK_ESCAPE as u32 {
                if down && ACTIVE.load(SeqCst) {
                    ESC_EATEN.store(true, SeqCst);
                    send(Key::Esc);
                    return 1;
                }
                if !down && ESC_EATEN.swap(false, SeqCst) {
                    return 1;
                }
            }
        }
        CallNextHookEx(null_mut(), code, wp, lp)
    }

    pub fn listen(tx: Sender<Key>) {
        let _ = KEYS.set(tx);
        std::thread::spawn(|| unsafe {
            let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), GetModuleHandleW(std::ptr::null()), 0);
            if h.is_null() {
                eprintln!("無法註冊全域按鍵");
                return;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&msg);
            }
        });
    }

    /// 等另一個程式結束，最多 10 秒。
    pub fn wait_for_exit(pid: u32) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !process.is_null() {
                WaitForSingleObject(process, 10_000);
                CloseHandle(process);
            }
        }
    }

    /// 用預設程式打開檔案。
    pub fn open(path: &std::path::Path) -> Result<(), String> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let null = std::ptr::null();
        let result = unsafe { ShellExecuteW(null_mut(), null, file.as_ptr(), null, null, SW_SHOWNORMAL) };
        // 回傳值大於 32 才是成功
        if result as isize > 32 {
            Ok(())
        } else {
            Err("無法打開使用說明".into())
        }
    }

    pub fn foreground() -> isize {
        unsafe { GetForegroundWindow() as isize }
    }

    pub fn copy(text: &str) -> Result<(), String> {
        Clipboard::new()
            .and_then(|mut c| c.set_text(text))
            .map_err(|e| format!("無法寫入剪貼簿：{e}"))
    }

    enum Saved {
        Files(Vec<std::path::PathBuf>),
        Html(String, Option<String>),
        Text(String),
        Image(arboard::ImageData<'static>),
        Nothing,
    }

    fn save(c: &mut Clipboard) -> Saved {
        if let Ok(f) = c.get().file_list() {
            return Saved::Files(f);
        }
        let text = c.get_text().ok();
        if let Ok(h) = c.get().html() {
            return Saved::Html(h, text);
        }
        match text {
            Some(t) => Saved::Text(t),
            None => c.get_image().map(Saved::Image).unwrap_or(Saved::Nothing),
        }
    }

    fn restore(c: &mut Clipboard, saved: Saved) {
        // 還原的內容原本就在剪貼簿記錄裡，不用再記一次
        let set = c.set().exclude_from_history();
        let _ = match saved {
            Saved::Files(f) => set.file_list(&f),
            Saved::Html(h, t) => set.html(h, t),
            Saved::Text(t) => set.text(t),
            Saved::Image(i) => set.image(i),
            Saved::Nothing => c.clear(),
        };
    }

    /// 借用剪貼簿貼上，再把原本的內容放回去。
    pub fn paste(text: &str) -> Result<(), String> {
        let err = |e: arboard::Error| format!("無法寫入剪貼簿：{e}");
        let _lock = CLIPBOARD.lock();
        let mut c = Clipboard::new().map_err(err)?;
        let saved = save(&mut c);
        c.set().exclude_from_history().text(text).map_err(err)?;
        let ours = unsafe { GetClipboardSequenceNumber() };
        std::thread::sleep(Duration::from_millis(30));
        if !send_ctrl(VK_V, 0) {
            return Err("無法自動貼上，文字已在剪貼簿，請按 Ctrl+V".into());
        }
        // 等目標程式讀完；這段時間使用者若自己複製了東西就不覆蓋
        std::thread::sleep(Duration::from_millis(700));
        if unsafe { GetClipboardSequenceNumber() } == ours {
            restore(&mut c, saved);
        }
        Ok(())
    }

    /// 取得目前選取的文字，剪貼簿會還原。沒有選取時回傳 None。
    pub fn copy_selection() -> Result<Option<String>, String> {
        let _lock = CLIPBOARD.lock();
        let mut c = Clipboard::new().map_err(|e| format!("無法讀取剪貼簿：{e}"))?;
        let saved = save(&mut c);
        // 等使用者的修正鍵完全放開
        std::thread::sleep(Duration::from_millis(50));
        let before = unsafe { GetClipboardSequenceNumber() };
        // 用 Ctrl+Insert 而不是 Ctrl+C：在終端機沒有選取時，Ctrl+C 會中斷執行中的程式
        if !send_ctrl(VK_INSERT, KEYEVENTF_EXTENDEDKEY) {
            return Err("無法複製選取的文字".into());
        }
        let deadline = Instant::now() + Duration::from_millis(600);
        while unsafe { GetClipboardSequenceNumber() } == before {
            if Instant::now() > deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // 有些程式分好幾次寫入，稍等再讀
        std::thread::sleep(Duration::from_millis(50));
        let text = c.get_text().ok();
        restore(&mut c, saved);
        Ok(text.filter(|t| !t.trim().is_empty()))
    }

    fn send_ctrl(letter: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> bool {
        let key = |vk, flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        };
        let seq = [
            key(VK_LCONTROL, 0),
            key(letter, flags),
            key(letter, flags | KEYEVENTF_KEYUP),
            key(VK_LCONTROL, KEYEVENTF_KEYUP),
        ];
        unsafe { SendInput(4, seq.as_ptr(), std::mem::size_of::<INPUT>() as i32) == 4 }
    }
}

/// 只為了能在其他系統上跑測試；程式本身只支援 Windows。
#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn set_keys(_: &str, _: &str, _: &str) {}
    pub fn wait_for_exit(pid: u32) {
        for _ in 0..100 {
            // 已結束但還沒被回收的程式，cmdline 是空的
            if std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default().is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    pub fn set_active(_: bool) {}
    pub fn listen(_: Sender<Key>) {}
    pub fn foreground() -> isize {
        0
    }
    pub fn copy(_: &str) -> Result<(), String> {
        Err("只支援 Windows".into())
    }
    pub fn open(_: &std::path::Path) -> Result<(), String> {
        Err("只支援 Windows".into())
    }
    pub fn copy_selection() -> Result<Option<String>, String> {
        Err("只支援 Windows".into())
    }
    pub fn paste(_: &str) -> Result<(), String> {
        Err("只支援 Windows".into())
    }
}

pub use imp::*;
