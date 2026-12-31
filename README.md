# TadIME 語音輸入

- 按住右 Alt 說話，放開後，整理好的文字就會出現在游標處。
- 注音照常用原本的輸入法打。打完選取文字，按一下右 Ctrl，AI 會依文意修正選錯的同音字。

完整的操作、設定和 API 金鑰申請步驟，請看 `app\使用說明.html`。

## 下載

到 [Releases](https://github.com/tad0616/TadIME/releases/latest) 下載安裝檔執行。需要 64 位元的 Windows 10 或 11。

## 使用

1. 執行 `app\TadIME.exe`（`WebView2Loader.dll` 和 `engine` 資料夾要放在一起）。
2. 到 <https://aistudio.google.com> 取得 Gemini API 金鑰，貼到設定視窗，按「儲存並測試」。
3. 在「試用區」試一次。

語音也可以改用本機辨識，在設定的「語音辨識」切換，下載模型後就不需要金鑰和網路。目前只聽寫，不整理文字；修正選字仍用 Gemini。

- **本機 Breeze**（1.1 GB）：為台灣華語調校，建議有獨立顯卡。
- **輕量本機 TinyASR**（39 MB，測試版）：只用 CPU，一般電腦就可以。

設定最下面的「比較辨識方式」，可以用同一段錄音比較各種方式的結果。

| 操作 | 結果 |
| --- | --- |
| 按住右 Alt | 說話，放開結束 |
| 短按右 Alt | 免按住說話，再按一下結束（最長 5 分鐘） |
| 選取文字後，單獨按一下右 Ctrl | 修正選錯的同音字；不滿意按 Ctrl+Z 復原 |
| 選取文字後，按住 F9 | 說出要怎麼改，例如「改得正式一點」；放開後直接取代 |
| Esc | 取消 |
| 系統匣圖示 | 設定、複製上一次的文字、複製修改前的原文、重試失敗的錄音、結束 |

## 資料放在哪

- 金鑰：Windows 認證管理員（名稱 TadIME）。
- 設定：`%APPDATA%\tw.tad.tadime\settings.json`。
- 本機模型和引擎記錄：`%LOCALAPPDATA%\tw.tad.tadime\models`。
- 錄音：不寫入硬碟。失敗的錄音只留在記憶體，結束程式就消失。
- 使用雲端辨識時的錄音，以及修正選字、用說的修改時選取的文字，會傳到 Google 的 Gemini API。沒按鍵時不會傳送任何內容。免費層的內容會被用來改善 Google 產品，付費層不會。學校或公務電腦請先看使用說明的注意事項。

## 限制

- 目前的視窗若以系統管理員身分執行，TadIME 收不到按鍵，也貼不進去。請先在一般視窗輸入，再複製過去。
- 說話鍵會被 TadIME 攔下，不能再當一般按鍵用。右 Ctrl 當修正鍵時，仍可照常搭配其他鍵。
- 修正後貼回的是純文字，選取範圍裡的粗體、連結等格式可能會消失。
- 只選了一整行（含換行）時，結果會放在剪貼簿，要自己按 Ctrl+V。因為有些編輯器沒選取時也會複製整行，程式分不出來。
- 一次最多修正 5000 字。

## 自己編譯

需要 Node.js、Rust、Visual Studio Build Tools（C++ 桌面開發）。

    npm install
    npm run tauri dev      # 開發
    npm run tauri build    # 產生 TadIME.exe
    cd src-tauri && cargo test

聽寫規則在 `src-tauri/src/gemini.rs` 的 `PROMPT`，修正選字的規則在 `FIX_PROMPT`，用說的修改在 `EDIT_PROMPT`。

## 發布新版

1. 更新 `app/` 裡的程式和使用說明，版本號要和 `package.json` 一致。
2. 提交後先推送程式，再推送標籤：

       git push origin main
       git tag v0.5.0
       git push origin v0.5.0

GitHub 會自動打包安裝檔，在 Windows 上試裝、試開、更新、移除，全部通過才發布到 [Releases](https://github.com/tad0616/TadIME/releases)。設定在 `.github/workflows/release.yml`。

想在自己的電腦打包時，安裝 [NSIS](https://nsis.sourceforge.io) 後執行：

    makensis -DVERSION=0.5.0 installer/TadIME.nsi

安裝檔和 `app/` 都不含金鑰、常用詞和設定，這些只存在各人的 Windows 帳號裡。

## 本機辨識引擎

本機辨識引擎的原始碼在 `engine/`，已編譯好放在 `app/engine/`，平常不用重編。要重編時需要 whisper.cpp v1.9.6 原始碼、Vulkan SDK 和 CMake：

    cmake -S engine -B build -DCMAKE_BUILD_TYPE=Release -DWHISPER_CPP_DIR=<whisper.cpp 路徑>
    cmake --build build --config Release

## 授權

本專案採 [MIT License](LICENSE)。

使用到的 whisper.cpp 也是 MIT 授權。輕量本機辨識使用 [TinyASR](https://github.com/dkaraush/tinyasr)，採 Apache License 2.0，原始碼放在 `src-tauri/vendor/tinyasr`。聲明都在 `app/engine/LICENSES.txt`。語音模型 Breeze ASR 25 由 MediaTek Research 發布，採 Apache License 2.0，由使用者自行下載，不包含在本專案裡。TinyASR 的模型也是。
