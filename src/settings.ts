import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

interface Settings {
  engine: string;
  hotkey: string;
  fixkey: string;
  editkey: string;
  model: string;
  vocabulary: string[];
  instructions: string;
  autostart: boolean;
}

type Local =
  | { state: "missing" | "verifying" | "stopped" | "starting" }
  | { state: "downloading"; percent: number }
  | { state: "ready"; device: string }
  | { state: "error"; message: string };

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const keyInput = $<HTMLInputElement>("api-key");
const keyStatus = $("key-status");
const hotkey = $<HTMLSelectElement>("hotkey");
const fixkey = $<HTMLSelectElement>("fixkey");
const editkey = $<HTMLSelectElement>("editkey");
const model = $<HTMLSelectElement>("model");
const vocabulary = $<HTMLTextAreaElement>("vocabulary");
const vocabStatus = $("vocab-status");
const instructions = $<HTMLTextAreaElement>("instructions");
const autostart = $<HTMLInputElement>("autostart");
const saveStatus = $("save-status");
const engineForm = $<HTMLFormElement>("engine-form");
const engine = engineForm.elements.namedItem("engine") as RadioNodeList;
const localStatus = $("local-status");
const progress = $<HTMLProgressElement>("local-progress");
const download = $<HTMLButtonElement>("download");
let hasKey = false;
let loadedOk = false;
let modelReady = false;

function say(el: HTMLElement, text: string, error = false) {
  el.textContent = text;
  el.classList.toggle("error", error);
}

function showKeys() {
  $("hotkey-label").textContent = hotkey.selectedOptions[0]?.text ?? "";
  $("fixkey-label").textContent = fixkey.selectedOptions[0]?.text ?? "";
  $("editkey-label").textContent = editkey.selectedOptions[0]?.text ?? "";
  $("fix-help").hidden = fixkey.value === "none";
  $("edit-help").hidden = editkey.value === "none";
  // 同一個鍵只能有一種用途
  const keys = [hotkey, fixkey, editkey];
  for (const select of keys) {
    const taken = keys.filter((k) => k !== select).map((k) => k.value);
    for (const o of select.options) o.disabled = o.value !== "none" && taken.includes(o.value);
  }
}

function showLocal(v: Local) {
  const text = {
    missing: "要先下載模型，只要下載一次。",
    downloading: "下載中，完成後會自動切換到本機。中斷的話，下次會接續。",
    verifying: "檢查檔案中…",
    stopped: "模型已下載。",
    starting: "載入模型中…",
    ready: v.state === "ready" ? `可以使用了。執行於 ${v.device}` : "",
    error: v.state === "error" ? v.message : "",
  }[v.state];
  // 進度每 1% 更新一次，文字沒變就不要重寫，免得螢幕報讀器一直唸
  if (localStatus.textContent !== text) say(localStatus, text, v.state === "error");
  progress.hidden = v.state !== "downloading";
  if (v.state === "downloading") progress.value = v.percent;
  download.hidden = v.state !== "missing" && !(v.state === "error" && !modelReady);
  if (v.state === "stopped" || v.state === "starting" || v.state === "ready") modelReady = true;
}
const words = () => vocabulary.value.split("\n").map((w) => w.trim()).filter(Boolean);

function showEngine() {
  // 只顯示圓點，不把金鑰傳到畫面上
  $("key-form").classList.toggle("stored", hasKey);
  keyInput.placeholder = hasKey ? "●".repeat(16) : "";
  const local = engine.value === "local";
  if (hasKey) say(keyStatus, "✓ 已設定金鑰。要更換時，直接貼上新的。");
  else if (local) say(keyStatus, "本機辨識不需要金鑰，修正選字和用說的修改才會用到。");
  else say(keyStatus, "還沒有金鑰。申請方法請按右上角的「使用說明」。");
}

async function load() {
  const loaded = await invoke<{ settings: Settings; hasKey: boolean; local: Local; version: string }>("get_settings");
  const { settings } = loaded;
  hasKey = loaded.hasKey;
  engine.value = settings.engine;
  showLocal(loaded.local);
  $("version").textContent = `版本 ${loaded.version}`;
  hotkey.value = settings.hotkey;
  fixkey.value = settings.fixkey;
  editkey.value = settings.editkey;
  model.value = settings.model;
  vocabulary.value = settings.vocabulary.join("\n");
  instructions.value = settings.instructions;
  $<HTMLDetailsElement>("advanced").open = settings.instructions !== "";
  autostart.checked = settings.autostart;
  showKeys();
  showEngine();
  loadedOk = true;
}

async function save() {
  // 沒讀到原本的設定時不要存，免得用空白蓋掉
  if (!loadedOk) return;
  try {
    await invoke("save_settings", {
      settings: {
        engine: engine.value,
        hotkey: hotkey.value,
        fixkey: fixkey.value,
        editkey: editkey.value,
        model: model.value,
        vocabulary: words(),
        instructions: instructions.value.trim(),
        autostart: autostart.checked,
      } satisfies Settings,
    });
    say(saveStatus, "已儲存");
  } catch (e) {
    say(saveStatus, String(e), true);
  }
}

$<HTMLFormElement>("key-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const button = (ev.currentTarget as HTMLFormElement).querySelector("button")!;
  button.disabled = true;
  say(keyStatus, "測試中…");
  try {
    // 欄位留空時，測試已儲存的金鑰
    await invoke("set_api_key", { key: keyInput.value.trim() });
    keyInput.value = "";
    hasKey = true;
    showEngine();
    say(keyStatus, "✓ 金鑰可以用，已儲存。");
  } catch (e) {
    say(keyStatus, String(e), true);
  } finally {
    button.disabled = false;
  }
});

const form = $<HTMLFormElement>("settings-form");
form.addEventListener("submit", (ev) => ev.preventDefault());
form.addEventListener("change", () => {
  showKeys();
  void save();
});
// 打字停下來就存，直接關視窗也不會漏存
let timer: number | undefined;
for (const box of [vocabulary, instructions]) {
  box.addEventListener("input", () => {
    clearTimeout(timer);
    timer = window.setTimeout(save, 600);
  });
}

$("help").addEventListener("click", () => {
  invoke("open_help").catch((e) => {
    $("load-error").hidden = false;
    $("load-error").textContent = String(e);
  });
});

$("export").addEventListener("click", async () => {
  const list = words();
  if (!list.length) return say(vocabStatus, "還沒有常用詞可以匯出。", true);
  try {
    if (await invoke<boolean>("export_vocabulary", { words: list })) say(vocabStatus, `已匯出 ${list.length} 個詞。`);
  } catch (e) {
    say(vocabStatus, String(e), true);
  }
});
$("import").addEventListener("click", async () => {
  try {
    const result = await invoke<{ words: string[]; added: number } | null>("import_vocabulary", { words: words() });
    if (!result) return;
    vocabulary.value = result.words.join("\n");
    await save();
    const many = result.words.length > 100 ? `目前共 ${result.words.length} 個，超過 100 個可能反而容易聽錯。` : "";
    say(vocabStatus, (result.added ? `已加入 ${result.added} 個詞。` : "檔案裡的詞都已經有了。") + many);
  } catch (e) {
    say(vocabStatus, String(e), true);
  }
});

engineForm.addEventListener("change", () => {
  showEngine();
  void save();
});
download.addEventListener("click", () => {
  invoke("download_model").then(
    () => {
      engine.value = "local";
      showEngine();
      return save();
    },
    () => {}, // 失敗原因由 local 事件顯示
  );
});
void listen<Local>("local", (e) => showLocal(e.payload));
void listen<{ local: boolean; audio: number; took: number }>("timing", ({ payload: t }) => {
  say($("timing"), `${t.local ? "本機 Breeze" : "雲端 Gemini"}：錄音 ${t.audio.toFixed(1)} 秒，處理 ${t.took.toFixed(1)} 秒`);
});

load().catch((e) => {
  const box = $("load-error");
  box.hidden = false;
  box.textContent = `設定讀取失敗，請結束 TadIME 再重新開啟。（${e}）`;
});
