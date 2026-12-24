//! 本機辨識的口音補救：聽出來的字和常用詞「差一點點」時，換成常用詞。
//! 只處理台灣口音常混的音：ㄓㄗ、ㄔㄘ、ㄕㄙ、ㄖㄌㄋ、ㄣㄥ。聲調要相同。
use pinyin::ToPinyinMulti;

/// 兩個字的詞同音詞太多（例如程式／城市），硬換容易換錯，留給前後文判斷。
const MIN_CHARS: usize = 3;

/// 把容易混的音歸成同一個
fn blur(syllable: &str) -> String {
    // 尾端是聲調數字，沒有數字的是輕聲
    let tone_at = syllable.find(|c: char| c.is_ascii_digit()).unwrap_or(syllable.len());
    let (sound, tone) = syllable.split_at(tone_at);
    let sound = match sound.as_bytes() {
        [b'z' | b'c' | b's', b'h', ..] => format!("{}{}", &sound[..1], &sound[2..]),
        [b'r' | b'n', _, ..] => format!("l{}", &sound[1..]),
        _ => sound.to_string(),
    };
    let sound = match sound.strip_suffix("ing").or(sound.strip_suffix("eng")) {
        Some(_) => sound[..sound.len() - 1].to_string(),
        None => sound,
    };
    sound + tone
}

/// 一個字的所有讀音；不是中文字時為 None
fn readings(c: char) -> Option<Vec<String>> {
    let multi = c.to_pinyin_multi()?;
    Some(multi.into_iter().map(|p| blur(p.with_tone_num_end())).collect())
}

pub fn match_vocabulary(text: &str, vocabulary: &[String]) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    let mut sounds: Vec<_> = chars.iter().map(|&c| readings(c)).collect();
    for word in vocabulary {
        let target: Vec<char> = word.chars().collect();
        let Some(want) = target.iter().map(|&c| readings(c)).collect::<Option<Vec<_>>>() else { continue };
        let n = target.len();
        if n < MIN_CHARS {
            continue;
        }
        for i in 0..(chars.len() + 1).saturating_sub(n) {
            let same = sounds[i..i + n]
                .iter()
                .zip(&want)
                .all(|(heard, want)| heard.as_ref().is_some_and(|h| h.iter().any(|s| want.contains(s))));
            if same {
                chars[i..i + n].copy_from_slice(&target);
                for (s, w) in sounds[i..i + n].iter_mut().zip(&want) {
                    *s = Some(w.clone());
                }
            }
        }
    }
    chars.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(text: &str, words: &[&str]) -> String {
        match_vocabulary(text, &words.iter().map(|w| w.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn blurs_only_confusable_sounds() {
        assert_eq!(blur("zhong1"), blur("zong1"));
        assert_eq!(blur("cheng2"), blur("cen2"));
        assert_eq!(blur("ying1"), blur("yin1"));
        assert_eq!(blur("re4"), blur("le4"));
        assert_ne!(blur("shi4"), blur("shi2"));
        assert_ne!(blur("dang1"), blur("dan1"));
        assert_ne!(blur("en1"), blur("n1"));
    }

    #[test]
    fn restores_names_heard_with_an_accent() {
        // ㄣㄥ、ㄓㄗ 不分
        assert_eq!(fix("請陳志明老師過來", &["程自銘"]), "請程自銘老師過來");
        assert_eq!(fix("林欣怡，林欣儀", &["林星宜"]), "林星宜，林星宜");
        assert_eq!(fix("用 XOOPS 架站", &["XOOPS", "程自銘"]), "用 XOOPS 架站");
    }

    #[test]
    fn leaves_other_text_alone() {
        assert_eq!(fix("這個城市很大", &["程式"]), "這個城市很大");
        assert_eq!(fix("陳志名", &["陳大文"]), "陳志名");
        assert_eq!(fix("好", &["程自銘"]), "好");
        assert_eq!(fix("", &["程自銘"]), "");
    }
}
