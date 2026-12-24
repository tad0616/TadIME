//! 常用詞的匯出與匯入。檔案是純文字，一行一個詞。

pub fn export(words: &[String]) -> Vec<u8> {
    // 加上 BOM，舊版程式才不會把 UTF-8 認成 Big5
    let mut out = "\u{feff}".to_string();
    for w in words {
        out += w;
        out += "\r\n";
    }
    out.into_bytes()
}

/// 依 BOM 判斷編碼；沒有 BOM 時先試 UTF-8，再當成 Big5。
fn decode(bytes: &[u8]) -> String {
    if let Some((encoding, _)) = encoding_rs::Encoding::for_bom(bytes) {
        return encoding.decode(bytes).0.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::BIG5.decode(bytes).0.into_owned(),
    }
}

/// 把檔案裡的詞加到現有清單後面。回傳新清單和新增的數量；重複的略過。
pub fn import(words: &[String], bytes: &[u8]) -> Result<(Vec<String>, usize), String> {
    let text = decode(bytes);
    if text.contains('\0') {
        return Err("這不是文字檔".into());
    }
    let mut all = words.to_vec();
    for line in text.lines() {
        let word = line.trim();
        if word.is_empty() || all.iter().any(|w| w == word) {
            continue;
        }
        if word.chars().count() > 50 {
            return Err("檔案裡有太長的內容。請確認是一行一個詞的文字檔".into());
        }
        all.push(word.to_string());
    }
    let added = all.len() - words.len();
    Ok((all, added))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn exported_file_can_be_imported() {
        let words = list(&["XOOPS", "程自銘", "倚天鍵盤"]);
        assert_eq!(import(&[], &export(&words)).unwrap(), (words, 3));
    }

    #[test]
    fn import_adds_without_replacing() {
        let (all, added) = import(&list(&["XOOPS"]), "\n  Tadtools \nXOOPS\nTadtools\n".as_bytes()).unwrap();
        assert_eq!((all, added), (list(&["XOOPS", "Tadtools"]), 1));
    }

    #[test]
    fn reads_common_encodings() {
        let (big5, _, _) = encoding_rs::BIG5.encode("程式\r\n網站\r\n");
        assert_eq!(import(&[], &big5).unwrap().0, list(&["程式", "網站"]));
        let utf16: Vec<u8> = "\u{feff}程式\r\n".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(import(&[], &utf16).unwrap().0, list(&["程式"]));
    }

    #[test]
    fn rejects_wrong_files() {
        assert!(import(&[], b"PK\x03\x04\0\0").is_err());
        assert!(import(&[], "很長的一段話".repeat(20).as_bytes()).is_err());
    }
}
