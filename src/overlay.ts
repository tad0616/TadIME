import { listen } from "@tauri-apps/api/event";

type State = "idle" | "recording" | "latched" | "processing" | "info" | "error";

const pill = document.getElementById("pill")!;
const text = document.getElementById("text")!;
const bars = [...document.querySelectorAll<HTMLElement>("#bars i")];
const weights = [0.5, 0.8, 1, 0.8, 0.5];
const labels: Record<State, string> = {
  idle: "",
  recording: "聆聽中，放開結束",
  latched: "聆聽中，再按一下結束",
  processing: "整理文字中…",
  info: "",
  error: "",
};
let hideTimer: number | undefined;

function show(state: State, message?: string) {
  clearTimeout(hideTimer);
  pill.dataset.state = state;
  text.textContent = message ?? labels[state];
  if (state === "info" || state === "error") hideTimer = window.setTimeout(() => show("idle"), state === "info" ? 3000 : 5000);
}

void listen<{ state: State; message?: string }>("status", (e) => show(e.payload.state, e.payload.message ?? undefined));
void listen<number>("level", (e) => {
  bars.forEach((bar, i) => (bar.style.transform = `scaleY(${Math.max(0.15, Math.min(1, e.payload * weights[i]))})`));
});
