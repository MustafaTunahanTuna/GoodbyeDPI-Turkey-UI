import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./style.css";

type StateName = "idle" | "starting" | "running" | "stopping" | "error";

/** Rust tarafındaki `Snapshot` ile birebir (camelCase). */
interface Snapshot {
  state: StateName;
  message: string | null;
  detail: string | null;
  startedAt: number | null;
  method: string;
  dns: string | null;
  args: string;
}

const STATE_EVENT = "gdpi://state";
const DEFAULT_METHOD = "default";

const STATUS_TEXT: Record<StateName, string> = {
  idle: "Kapalı",
  starting: "Başlatılıyor…",
  running: "Etkin",
  stopping: "Durduruluyor…",
  error: "Hata",
};

const HINT_TEXT: Record<StateName, string> = {
  idle: "Başlatmak için anahtarı yukarı itin.",
  starting: "Sürücü yükleniyor, birkaç saniye sürebilir.",
  running: "",
  stopping: "Filtre kaldırılıyor.",
  error: "",
};

const SWITCH_LABEL: Record<StateName, string> = {
  idle: "GoodbyeDPI'ı başlat",
  starting: "Başlatmayı iptal et",
  running: "GoodbyeDPI'ı durdur",
  stopping: "GoodbyeDPI durduruluyor",
  error: "GoodbyeDPI'ı yeniden başlat",
};

function el<T extends HTMLElement>(id: string): T {
  const node = document.getElementById(id);
  if (!node) throw new Error(`#${id} bulunamadı`);
  return node as T;
}

const panel = document.querySelector<HTMLElement>(".panel")!;
const toggle = el<HTMLButtonElement>("toggle");
const statusEl = el("status");
const hintEl = el("hint");
const uptimeRow = el("uptime-row");
const uptimeEl = el("uptime");
const errorBox = el("error");
const errorMessage = el("error-message");
const errorDetail = el("error-detail");
const techDns = el("tech-dns");
const techMode = el("tech-mode");

let current: Snapshot = {
  state: "idle",
  message: null,
  detail: null,
  startedAt: null,
  method: DEFAULT_METHOD,
  dns: "77.88.8.8:1253",
  args: "-5 --set-ttl 5 --dns-addr 77.88.8.8 --dns-port 1253 --dnsv6-addr 2a02:6b8::feed:0ff --dnsv6-port 1253",
};
let uptimeTimer: number | null = null;
let busy = false;

/** Teknik satırda DNS ayrıca gösterildiği için argümanlardan --dns* çiftlerini çıkarır. */
function modeText(args: string): string {
  const tokens = args.split(" ").filter(Boolean);
  const kept: string[] = [];
  for (let i = 0; i < tokens.length; i++) {
    if (tokens[i].startsWith("--dns")) {
      i++; // değerini de atla
      continue;
    }
    kept.push(tokens[i]);
  }
  return kept.join(" ") || "varsayılan";
}

function formatUptime(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const two = (n: number) => String(n).padStart(2, "0");
  return `${two(h)}:${two(m)}:${two(s)}`;
}

function tickUptime(): void {
  if (current.startedAt !== null) {
    uptimeEl.textContent = formatUptime(Date.now() - current.startedAt);
  }
}

function syncUptimeTimer(): void {
  const running = current.state === "running" && current.startedAt !== null;
  if (running && uptimeTimer === null) {
    uptimeTimer = window.setInterval(tickUptime, 500);
  } else if (!running && uptimeTimer !== null) {
    window.clearInterval(uptimeTimer);
    uptimeTimer = null;
  }
}

function render(snap: Snapshot): void {
  current = snap;
  const { state } = snap;

  panel.dataset.state = state;
  statusEl.textContent = STATUS_TEXT[state];

  toggle.setAttribute("aria-checked", String(state === "running" || state === "starting"));
  toggle.setAttribute("aria-label", SWITCH_LABEL[state]);
  toggle.disabled = state === "stopping";

  const hint = HINT_TEXT[state];
  hintEl.textContent = hint;
  hintEl.hidden = hint === "";

  const showUptime = state === "running" && snap.startedAt !== null;
  uptimeRow.hidden = !showUptime;
  if (showUptime) tickUptime();
  syncUptimeTimer();

  const showError = state === "error" && !!snap.message;
  errorBox.hidden = !showError;
  errorMessage.textContent = showError ? snap.message : "";
  errorDetail.hidden = !(showError && snap.detail);
  errorDetail.textContent = snap.detail ?? "";

  techDns.textContent = snap.dns ?? "sistem varsayılanı";
  techMode.textContent = modeText(snap.args);
}

function failure(message: string): Snapshot {
  return { ...current, state: "error", message, detail: null, startedAt: null };
}

async function onToggle(): Promise<void> {
  if (busy || current.state === "stopping") return;
  busy = true;
  try {
    const next =
      current.state === "idle" || current.state === "error"
        ? await invoke<Snapshot>("start", { method: DEFAULT_METHOD })
        : await invoke<Snapshot>("stop");
    render(next);
  } catch (e) {
    render(failure(typeof e === "string" ? e : "Komut çalıştırılamadı."));
  } finally {
    busy = false;
  }
}

async function init(): Promise<void> {
  render(current);
  toggle.addEventListener("click", () => void onToggle());
  try {
    await listen<Snapshot>(STATE_EVENT, (event) => render(event.payload));
    render(await invoke<Snapshot>("status"));
  } catch {
    // Tauri dışında (düz tarayıcıda) açıldıysa başlangıç durumuyla kal.
  }
}

void init();
