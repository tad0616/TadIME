//! 修正選字時，不靠 AI 的部分：檢查結果合不合理、列出改了什麼。

/// 一次最多送出的字數
pub const MAX_CHARS: usize = 5000;

/// 把模型回傳的文字套回原文的頭尾空白和換行格式。
pub fn restore_layout(original: &str, fixed: &str) -> String {
    let core = original.trim();
    let start = original.len() - original.trim_start().len();
    let mut body = fixed.trim().replace("\r\n", "\n");
    if core.contains("\r\n") {
        body = body.replace('\n', "\r\n");
    }
    format!("{}{}{}", &original[..start], body, &original[start + core.len()..])
}

/// 同音字修正幾乎不會改變字數。差太多代表模型改寫或回答了內容，不能貼。
pub fn is_plausible(original: &str, fixed: &str) -> bool {
    let (a, b) = (original.chars().count(), fixed.chars().count());
    a.abs_diff(b) <= (a / 10).max(2)
}

/// 很多編輯器沒有選取時會複製游標所在的整行。
/// 這種情況分不出使用者有沒有選取，直接貼會多出一行，所以改放剪貼簿。
pub fn is_whole_line(text: &str) -> bool {
    text.ends_with('\n') && text.trim_end().lines().count() == 1
}

/// 例如「已修正：釋→是、在→再」
pub fn summary(original: &str, fixed: &str) -> String {
    let (a, b): (Vec<char>, Vec<char>) = (original.chars().collect(), fixed.chars().collect());
    if a.len() != b.len() {
        return "已修正".into();
    }
    let mut changes: Vec<(String, String)> = Vec::new();
    let mut in_run = false;
    for (&x, &y) in a.iter().zip(&b) {
        if x == y {
            in_run = false;
            continue;
        }
        if !in_run {
            changes.push(Default::default());
            in_run = true;
        }
        let last = changes.last_mut().unwrap();
        last.0.push(x);
        last.1.push(y);
    }
    let total = changes.len();
    let mut shown: Vec<String> = Vec::new();
    for (x, y) in changes {
        let s = format!("{x}→{y}");
        if !shown.contains(&s) {
            shown.push(s);
        }
    }
    let more = shown.len() > 3;
    shown.truncate(3);
    let list = shown.join("、");
    if more {
        format!("已修正 {total} 處：{list}…")
    } else {
        format!("已修正：{list}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_surrounding_whitespace_and_line_endings() {
        assert_eq!(restore_layout("  這釋書\r\n第二行\r\n", "這是書\n第二行"), "  這是書\r\n第二行\r\n");
        assert_eq!(restore_layout("這釋書", "這是書\n"), "這是書");
    }

    #[test]
    fn rejects_answers_and_rewrites() {
        assert!(is_plausible("這釋我的書", "這是我的書"));
        assert!(!is_plausible("今天天氣如何", "今天天氣晴朗，氣溫約二十五度，適合出門。"));
        assert!(!is_plausible(&"很長的一段文字".repeat(10), "很長的一段文字"));
    }

    #[test]
    fn detects_line_copied_without_selection() {
        assert!(is_whole_line("let a = 1;\r\n"));
        assert!(!is_whole_line("這釋我的書"));
        assert!(!is_whole_line("第一行\n第二行\n"));
    }

    #[test]
    fn lists_what_changed() {
        assert_eq!(summary("這釋書，那釋筆，在來", "這是書，那是筆，再來"), "已修正：釋→是、在→再");
        assert_eq!(summary("因該", "應該的"), "已修正");
        assert_eq!(summary("甲一乙一丙一丁", "子一丑一寅一卯"), "已修正 4 處：甲→子、乙→丑、丙→寅…");
    }
}
