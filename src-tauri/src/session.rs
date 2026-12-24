//! 按鍵 → 錄音動作的狀態機。不碰系統 API，方便測試。
use std::time::{Duration, Instant};

/// 按住不到這個時間就算「短按」，改為免按住模式。
const TAP: Duration = Duration::from_millis(350);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// 說話輸入
    Dictate,
    /// 選取文字後，用說的修改
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Key {
    Down(Mode),
    Up(Mode),
    Esc,
    /// 按了修正選字鍵
    Fix,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    None,
    Start(Mode),
    /// 短按，切換成免按住
    Latch(Mode),
    Finish(Mode),
    Cancel,
    Fix,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Idle,
    Holding(Instant, Mode),
    Latched(Mode),
    Processing,
}

pub struct Session(State);

impl Session {
    pub fn new() -> Self {
        Session(State::Idle)
    }

    /// 正在錄哪一種；沒有在錄音時為 None
    pub fn mode(&self) -> Option<Mode> {
        match self.0 {
            State::Holding(_, m) | State::Latched(m) => Some(m),
            _ => None,
        }
    }

    pub fn reset(&mut self) {
        self.0 = State::Idle;
    }

    /// 錄音已結束（放開、再按一下、或到時間上限）
    pub fn processing(&mut self) {
        self.0 = State::Processing;
    }

    pub fn on_key(&mut self, key: Key, now: Instant) -> Action {
        let (next, action) = match (self.0, key) {
            (State::Idle, Key::Down(m)) => (State::Holding(now, m), Action::Start(m)),
            (State::Idle, Key::Fix) => (State::Processing, Action::Fix),
            (State::Holding(t, m), Key::Up(k)) if k == m && now - t < TAP => (State::Latched(m), Action::Latch(m)),
            (State::Holding(_, m), Key::Up(k)) | (State::Latched(m), Key::Down(k)) if k == m => {
                (State::Processing, Action::Finish(m))
            }
            (State::Idle, _) => (State::Idle, Action::None),
            (_, Key::Esc) => (State::Idle, Action::Cancel),
            (s, _) => (s, Action::None),
        };
        self.0 = next;
        action
    }
}

/// 判斷修正鍵是不是「單獨點一下」。
/// 右 Ctrl 平常要能照樣搭配其他鍵，所以按住太久或中途按了別的鍵都不算。
pub struct Tap {
    down_at: Option<Instant>,
    alone: bool,
}

impl Tap {
    pub const fn new() -> Self {
        Tap { down_at: None, alone: false }
    }

    /// 回傳 true 代表剛完成一次單獨點按。
    pub fn on_key(&mut self, is_fix_key: bool, down: bool, now: Instant) -> bool {
        match (is_fix_key, down) {
            (true, true) => {
                // 按住時系統會重複送出按下事件，只記第一次
                if self.down_at.is_none() {
                    self.down_at = Some(now);
                    self.alone = true;
                }
                false
            }
            (true, false) => {
                let quick = self.down_at.take().is_some_and(|t| now - t < Duration::from_millis(500));
                quick && self.alone
            }
            (false, true) => {
                self.alone = false;
                false
            }
            (false, false) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOWN: Key = Key::Down(Mode::Dictate);
    const UP: Key = Key::Up(Mode::Dictate);

    fn taps(events: &[(bool, bool, u64)]) -> Vec<bool> {
        let t0 = Instant::now();
        let mut t = Tap::new();
        events.iter().map(|&(f, d, ms)| t.on_key(f, d, t0 + Duration::from_millis(ms))).collect()
    }

    #[test]
    fn fix_key_fires_only_when_tapped_alone() {
        // 單獨點一下
        assert_eq!(taps(&[(true, true, 0), (true, false, 100)]), [false, true]);
        // 右 Ctrl + 其他鍵
        assert_eq!(taps(&[(true, true, 0), (false, true, 50), (false, false, 80), (true, false, 120)]), [false; 4]);
        // 按太久（含重複事件），之後仍能正常使用
        assert_eq!(
            taps(&[(true, true, 0), (true, true, 400), (true, false, 900), (true, true, 1000), (true, false, 1100)]),
            [false, false, false, false, true]
        );
    }

    #[test]
    fn fix_waits_for_its_turn() {
        assert_eq!(run(&[(Key::Fix, 0), (Key::Fix, 100), (DOWN, 200), (Key::Esc, 300)]),
            [Action::Fix, Action::None, Action::None, Action::Cancel]);
        assert_eq!(run(&[(DOWN, 0), (Key::Fix, 100), (UP, 900)]), [Action::Start(Mode::Dictate), Action::None, Action::Finish(Mode::Dictate)]);
    }

    fn run(keys: &[(Key, u64)]) -> Vec<Action> {
        let t0 = Instant::now();
        let mut s = Session::new();
        keys.iter().map(|&(k, ms)| s.on_key(k, t0 + Duration::from_millis(ms))).collect()
    }

    #[test]
    fn edit_key_works_the_same_and_ignores_the_talk_key() {
        let (down, up) = (Key::Down(Mode::Edit), Key::Up(Mode::Edit));
        assert_eq!(
            run(&[(down, 0), (DOWN, 100), (UP, 200), (up, 2000)]),
            [Action::Start(Mode::Edit), Action::None, Action::None, Action::Finish(Mode::Edit)]
        );
        assert_eq!(
            run(&[(down, 0), (up, 100), (DOWN, 1000), (UP, 1100), (down, 2000)]),
            [Action::Start(Mode::Edit), Action::Latch(Mode::Edit), Action::None, Action::None, Action::Finish(Mode::Edit)]
        );
    }

    #[test]
    fn hold_to_talk() {
        assert_eq!(run(&[(DOWN, 0), (UP, 2000)]), [Action::Start(Mode::Dictate), Action::Finish(Mode::Dictate)]);
    }

    #[test]
    fn tap_then_tap() {
        assert_eq!(
            run(&[(DOWN, 0), (UP, 100), (DOWN, 5000), (UP, 5100)]),
            [Action::Start(Mode::Dictate), Action::Latch(Mode::Dictate), Action::Finish(Mode::Dictate), Action::None]
        );
    }

    #[test]
    fn esc_cancels_and_leftover_up_is_ignored() {
        assert_eq!(
            run(&[(Key::Esc, 0), (DOWN, 10), (Key::Esc, 900), (UP, 1000)]),
            [Action::None, Action::Start(Mode::Dictate), Action::Cancel, Action::None]
        );
    }

    #[test]
    fn key_is_ignored_while_processing_but_esc_works() {
        assert_eq!(
            run(&[(DOWN, 0), (UP, 900), (DOWN, 1000), (UP, 1100), (Key::Esc, 1200)]),
            [Action::Start(Mode::Dictate), Action::Finish(Mode::Dictate), Action::None, Action::None, Action::Cancel]
        );
    }
}
