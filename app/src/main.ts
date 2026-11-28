import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./style.css";

// ---------------------------------------------------------------------------------------------
// Rust tarafıyla birebir tipler (camelCase)

type StateName = "idle" | "starting" | "running" | "stopping" | "error";

interface Snapshot {
  state: StateName;
  message: string | null;
  detail: string | null;
  startedAt: number | null;
  profile: string;
  profileName: string;
  dns: string | null;
  mode: string;
  args: string;
  locked: boolean;
}

type DnsMode = "yandex" | "custom" | "off";

interface DnsServer {
  addr: string;
  port: number;
}

interface Settings {
  version: number;
  profile: string;
  dns: { mode: DnsMode; v4: DnsServer; v6: DnsServer | null };
  blockQuic: boolean;
  siteList: { enabled: boolean; domains: string[] };
  autostart: boolean;
}

interface SettingsView {
  settings: Settings;
  restartNeeded: boolean;
  blacklistPath: string;
  repaired: boolean;
}

interface SaveError {
  message: string;
  fields: Record<string, string>;
}

interface ProfileInfo {
  id: string;
  name: string;
  description: string;
  args: string;
  blocksQuic: boolean;
  cmd: string;
}

interface Preview {
  profileName: string;
  dns: string | null;
  mode: string;
  command: string;
}

type RowStatus = "pending" | "active" | "ok" | "fail" | "skipped";

interface ProbeRow {
  id: string;
  name: string;
  sameAs: string[];
  args: string;
  status: RowStatus;
  ms: number | null;
  detail: string | null;
}

interface ProbeReport {
  address: string;
  running: boolean;
  cancelled: boolean;
  rows: ProbeRow[];
  recommended: string | null;
  error: string | null;
}

const STATE_EVENT = "gdpi://state";
const PROBE_EVENT = "gdpi://probe";
const REFERENCE_ROW = "off";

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

// ---------------------------------------------------------------------------------------------
// DOM

function el<T extends HTMLElement>(id: string): T {
  const node = document.getElementById(id);
  if (!node) throw new Error(`#${id} bulunamadı`);
  return node as T;
}

const views = el("views");
const viewMain = el("view-main");
const viewSettings = el("view-settings");
const openSettings = el<HTMLButtonElement>("open-settings");
const backButton = el<HTMLButtonElement>("back");

const toggle = el<HTMLButtonElement>("toggle");
const profileNameEl = el("profile-name");
const statusEl = el("status");
const hintEl = el("hint");
const uptimeRow = el("uptime-row");
const uptimeEl = el("uptime");
const errorBox = el("error");
const errorMessage = el("error-message");
const errorDetail = el("error-detail");
const techDns = el("tech-dns");
const techMode = el("tech-mode");
const mainNotice = el("main-notice");
const mainRestart = el<HTMLButtonElement>("main-restart");

const saveStateEl = el("save-state");
const restartNotice = el("restart-notice");
const settingsRestart = el<HTMLButtonElement>("settings-restart");
const repairedNote = el("repaired-note");
const profileList = el("profile-list");
const dnsCustom = el("dns-custom");
const dnsOffNote = el("dns-off-note");
const v4Addr = el<HTMLInputElement>("dns-v4-addr");
const v4Port = el<HTMLInputElement>("dns-v4-port");
const v6Addr = el<HTMLInputElement>("dns-v6-addr");
const v6Port = el<HTMLInputElement>("dns-v6-port");
const blockQuic = el<HTMLInputElement>("block-quic");
const quicNote = el("quic-note");
const siteEnabled = el<HTMLInputElement>("sitelist-enabled");
const siteText = el<HTMLTextAreaElement>("sitelist");
const siteMarks = el("sitelist-marks");
const autostart = el<HTMLInputElement>("autostart");
const probeForm = el<HTMLFormElement>("probe-form");
const probeAddress = el<HTMLInputElement>("probe-address");
const probeRun = el<HTMLButtonElement>("probe-run");
const probeResults = el("probe-results");
const probeSummary = el("probe-summary");
const cmdPreview = el("cmd-preview");

/** Alan anahtarı (Rust `FieldErrors`) → hata paragrafı ve işaretlenecek denetim. */
const FIELD_TARGETS: Record<string, [string, HTMLElement | null]> = {
  "dns.v4.addr": ["err-dns-v4-addr", v4Addr],
  "dns.v4.port": ["err-dns-v4-port", v4Port],
  "dns.v6.addr": ["err-dns-v6-addr", v6Addr],
  "dns.v6.port": ["err-dns-v6-port", v6Port],
  "siteList.domains": ["err-sitelist", siteText],
  autostart: ["err-autostart", autostart],
};

// ---------------------------------------------------------------------------------------------
// Durum

let current: Snapshot = {
  state: "idle",
  message: null,
  detail: null,
  startedAt: null,
  profile: "default",
  profileName: "Türkiye (varsayılan)",
  dns: "77.88.8.8:1253",
  mode: "-5 --set-ttl 5",
  args: "-5 --set-ttl 5 --dns-addr 77.88.8.8 --dns-port 1253 --dnsv6-addr 2a02:6b8::feed:0ff --dnsv6-port 1253",
  locked: false,
};
let saved: Settings | null = null;
let preview: Preview | null = null;
let profiles: ProfileInfo[] = [];
let restartNeeded = false;
let probe: ProbeReport | null = null;
let uptimeTimer: number | null = null;
let busy = false;

const isActive = (s: StateName) => s === "starting" || s === "running" || s === "stopping";

// ---------------------------------------------------------------------------------------------
// Ana panel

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
  const previous = current.state;
  current = snap;
  const { state } = snap;
  // Yeni bir başlatma kayıtlı ayarlarla yapılır; kapanınca da bekleyen değişiklik kalmaz.
  if (state !== previous && (state === "starting" || state === "idle")) restartNeeded = false;

  viewMain.dataset.state = state;
  viewMain.dataset.locked = String(snap.locked);
  statusEl.textContent = STATUS_TEXT[state];

  toggle.setAttribute("aria-checked", String(state === "running" || state === "starting"));
  toggle.setAttribute("aria-label", SWITCH_LABEL[state]);
  toggle.disabled = state === "stopping" || snap.locked;

  const hint = snap.locked ? "Profil sınağı sürüyor; şalter kilitli." : HINT_TEXT[state];
  hintEl.textContent = hint;
  hintEl.hidden = hint === "";

  const showUptime = state === "running" && snap.startedAt !== null && !snap.locked;
  uptimeRow.hidden = !showUptime;
  if (showUptime) tickUptime();
  syncUptimeTimer();

  const showError = state === "error" && !!snap.message;
  errorBox.hidden = !showError;
  errorMessage.textContent = showError ? snap.message : "";
  errorDetail.hidden = !(showError && snap.detail);
  errorDetail.textContent = snap.detail ?? "";

  renderTech();
  renderRestartNotice();
  renderProbeControls();
}

/** Çalışırken çalışan komut, değilse kayıtlı ayarların oluşturacağı komut gösterilir. */
function renderTech(): void {
  const live = isActive(current.state) || !preview;
  const name = live ? current.profileName : preview!.profileName;
  const dns = live ? current.dns : preview!.dns;
  const mode = live ? current.mode : preview!.mode;
  profileNameEl.textContent = name;
  techDns.textContent = dns ?? "Windows DNS'i";
  techMode.textContent = mode || "—";
}

function renderRestartNotice(): void {
  const show = restartNeeded && (current.state === "running" || current.state === "starting");
  mainNotice.hidden = !show;
  restartNotice.hidden = !show;
  mainRestart.disabled = current.locked;
  settingsRestart.disabled = current.locked;
}

function failure(message: string): Snapshot {
  return { ...current, state: "error", message, detail: null, startedAt: null };
}

async function onToggle(): Promise<void> {
  if (busy || current.state === "stopping" || current.locked) return;
  busy = true;
  try {
    const next =
      current.state === "idle" || current.state === "error"
        ? await invoke<Snapshot>("start")
        : await invoke<Snapshot>("stop");
    render(next);
  } catch (e) {
    render(failure(typeof e === "string" ? e : "Komut çalıştırılamadı."));
  } finally {
    busy = false;
  }
}

async function onRestart(): Promise<void> {
  try {
    await invoke("restart");
    restartNeeded = false;
    renderRestartNotice();
  } catch (e) {
    showSaveState(typeof e === "string" ? e : "Yeniden başlatılamadı.", "error");
  }
}

// ---------------------------------------------------------------------------------------------
// Görünüm geçişi

function showView(name: "main" | "settings"): void {
  const toSettings = name === "settings";
  views.dataset.view = name;
  viewMain.classList.toggle("is-hidden", toSettings);
  viewSettings.classList.toggle("is-hidden", !toSettings);
  viewMain.inert = toSettings;
  viewSettings.inert = !toSettings;
  if (toSettings) {
    backButton.focus();
    void refreshSettings();
  } else {
    openSettings.focus();
  }
}

function goBack(): void {
  // Odaktaki alanın "change" olayı (ve kaydı) görünüm değişmeden önce gelsin.
  const active = document.activeElement;
  if (active instanceof HTMLElement && viewSettings.contains(active)) active.blur();
  showView("main");
}

// ---------------------------------------------------------------------------------------------
// Ayarlar formu

let saveStateTimer: number | null = null;

function showSaveState(text: string, kind: "ok" | "error" | "busy" = "ok"): void {
  saveStateEl.textContent = text;
  saveStateEl.dataset.kind = kind;
  if (saveStateTimer !== null) window.clearTimeout(saveStateTimer);
  saveStateTimer =
    kind === "ok"
      ? window.setTimeout(() => {
          saveStateEl.textContent = "";
        }, 2500)
      : null;
}

function setFieldErrors(keys: string[], fields: Record<string, string>): void {
  for (const key of keys) {
    const [errId, control] = FIELD_TARGETS[key];
    const errEl = el(errId);
    const message = fields[key];
    errEl.textContent = message ?? "";
    errEl.hidden = !message;
    control?.setAttribute("aria-invalid", String(!!message));
  }
}

const DNS_KEYS = ["dns.v4.addr", "dns.v4.port", "dns.v6.addr", "dns.v6.port"];

function renderProfiles(): void {
  profileList.replaceChildren(
    ...profiles.map((p) => {
      const label = document.createElement("label");
      label.className = "choice";
      const input = document.createElement("input");
      input.type = "radio";
      input.name = "profile";
      input.value = p.id;
      const text = document.createElement("span");
      text.className = "choice-text";
      const name = document.createElement("span");
      name.className = "choice-name";
      name.textContent = p.name;
      const desc = document.createElement("span");
      desc.className = "choice-desc";
      desc.textContent = p.description;
      const args = document.createElement("span");
      args.className = "choice-args mono";
      args.textContent = p.args;
      args.title = `windows\\${p.cmd}`;
      text.append(name, desc, args);
      label.append(input, text);
      return label;
    }),
  );
}

function selectedProfile(): ProfileInfo | undefined {
  return profiles.find((p) => p.id === saved?.profile);
}

function fillForm(s: Settings): void {
  for (const input of profileList.querySelectorAll<HTMLInputElement>("input[name=profile]")) {
    input.checked = input.value === s.profile;
  }
  for (const input of viewSettings.querySelectorAll<HTMLInputElement>("input[name=dns]")) {
    input.checked = input.value === s.dns.mode;
  }
  v4Addr.value = s.dns.v4.addr;
  v4Port.value = String(s.dns.v4.port || 53);
  v6Addr.value = s.dns.v6?.addr ?? "";
  v6Port.value = String(s.dns.v6?.port ?? 53);
  blockQuic.checked = s.blockQuic;
  siteEnabled.checked = s.siteList.enabled;
  siteText.value = s.siteList.domains.join("\n");
  autostart.checked = s.autostart;
  setFieldErrors(Object.keys(FIELD_TARGETS), {});
  syncDnsSection();
  syncQuicNote();
  renderMarks();
}

function syncDnsSection(): void {
  const mode = formDnsMode();
  dnsCustom.hidden = mode !== "custom";
  dnsOffNote.hidden = mode !== "off";
}

function syncQuicNote(): void {
  const blocks = selectedProfile()?.blocksQuic ?? false;
  quicNote.hidden = !blocks;
}

function formDnsMode(): DnsMode {
  const checked = viewSettings.querySelector<HTMLInputElement>("input[name=dns]:checked");
  return (checked?.value as DnsMode) ?? "yandex";
}

function parsePort(value: string): number {
  const trimmed = value.trim();
  if (trimmed === "") return 0;
  return /^\d+$/.test(trimmed) ? Number(trimmed) : 0;
}

function formDns(): Settings["dns"] {
  const v6 = v6Addr.value.trim();
  return {
    mode: formDnsMode(),
    v4: { addr: v4Addr.value.trim(), port: parsePort(v4Port.value) },
    v6: v6 === "" ? null : { addr: v6, port: parsePort(v6Port.value) },
  };
}

function formDomains(): string[] {
  return siteText.value
    .split("\n")
    .map((l) => l.trim().toLowerCase())
    .filter((l) => l !== "");
}

/** Rust `settings::validate_domain` ile aynı kural (en az bir nokta, küçük harf, 2–253). */
function domainValid(d: string): boolean {
  if (d.length < 2 || d.length > 253) return false;
  const labels = d.split(".");
  if (labels.length < 2) return false;
  return labels.every((l) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(l));
}

/** Geçersiz satırları textarea arkasındaki katmanda işaretler; imlecin olduğu satır yazılırken
 * işaretlenmez. */
function renderMarks(): void {
  const lines = siteText.value.split("\n");
  const focused = document.activeElement === siteText;
  const caretLine = focused
    ? siteText.value.slice(0, siteText.selectionStart).split("\n").length - 1
    : -1;
  siteMarks.replaceChildren(
    ...lines.map((line, i) => {
      const span = document.createElement("span");
      const value = line.trim().toLowerCase();
      span.className = "line";
      if (value !== "" && i !== caretLine && !domainValid(value)) span.classList.add("bad");
      span.textContent = line;
      return span;
    }),
  );
  syncMarksScroll();
}

function syncMarksScroll(): void {
  siteMarks.style.transform = `translate(${-siteText.scrollLeft}px, ${-siteText.scrollTop}px)`;
}

/** Bölüm bazlı kayıt: kayıtlı ayarlara yalnız değişen bölüm eklenir; başka bölümdeki yarım kalmış
 * geçersiz bir giriş bu kaydı engellemez. */
async function save(patch: Partial<Settings>, keys: string[]): Promise<boolean> {
  if (!saved) return false;
  const draft: Settings = { ...saved, ...patch };
  showSaveState("Kaydediliyor…", "busy");
  try {
    const view = await invoke<SettingsView>("save_settings", { settings: draft });
    applyView(view, false);
    setFieldErrors(keys, {});
    showSaveState("Kaydedildi");
    return true;
  } catch (e) {
    const err = toSaveError(e);
    setFieldErrors(keys, err.fields);
    showSaveState("Kaydedilmedi", "error");
    if ("autostart" in err.fields) {
      // Diğer alanlar kaydedildi; anahtar gerçek görev durumuna döner.
      await refreshSettings(false);
      setFieldErrors(["autostart"], err.fields);
    }
    return false;
  }
}

function toSaveError(e: unknown): SaveError {
  if (e && typeof e === "object" && "message" in e) {
    const err = e as SaveError;
    return { message: err.message, fields: err.fields ?? {} };
  }
  return { message: typeof e === "string" ? e : "Kaydedilemedi.", fields: {} };
}

function applyView(view: SettingsView, fill: boolean): void {
  saved = view.settings;
  restartNeeded = view.restartNeeded;
  repairedNote.hidden = !view.repaired;
  if (fill) fillForm(view.settings);
  syncQuicNote();
  renderRestartNotice();
  void refreshPreview();
}

async function refreshSettings(fill = true): Promise<void> {
  try {
    applyView(await invoke<SettingsView>("get_settings"), fill);
  } catch {
    // Tauri dışında: form başlangıç değerleriyle kalır.
  }
}

async function refreshPreview(): Promise<void> {
  if (!saved) return;
  try {
    preview = await invoke<Preview>("preview_args", { settings: saved });
    cmdPreview.textContent = preview.command;
    delete cmdPreview.dataset.kind;
  } catch (e) {
    preview = null;
    cmdPreview.textContent = toSaveError(e).message;
    cmdPreview.dataset.kind = "error";
  }
  renderTech();
}

function saveSiteList(): void {
  const domains = formDomains();
  const bad = domains.filter((d) => !domainValid(d));
  renderMarks();
  if (bad.length > 0) {
    const shown = bad.slice(0, 3).join(", ");
    const more = bad.length > 3 ? ` ve ${bad.length - 3} satır daha` : "";
    setFieldErrors(["siteList.domains"], {
      "siteList.domains": `Geçersiz alan adı: ${shown}${more}`,
    });
    showSaveState("Kaydedilmedi", "error");
    return;
  }
  void save(
    { siteList: { enabled: siteEnabled.checked, domains } },
    ["siteList.domains"],
  ).then((ok) => {
    if (ok && saved) {
      // Kırpılmış, küçük harfe çevrilmiş ve tekrarları atılmış hâli göster.
      siteText.value = saved.siteList.domains.join("\n");
      renderMarks();
      if (saved.siteList.enabled && saved.siteList.domains.length === 0) {
        setFieldErrors(["siteList.domains"], {
          "siteList.domains": "Liste boş; bu hâliyle GoodbyeDPI başlatılamaz.",
        });
      }
    }
  });
}

function bindSettings(): void {
  profileList.addEventListener("change", (e) => {
    const target = e.target as HTMLInputElement;
    if (target.name !== "profile") return;
    void save({ profile: target.value }, []).then(syncQuicNote);
  });

  for (const input of viewSettings.querySelectorAll<HTMLInputElement>("input[name=dns]")) {
    input.addEventListener("change", () => {
      syncDnsSection();
      void save({ dns: formDns() }, DNS_KEYS);
    });
  }
  for (const input of [v4Addr, v4Port, v6Addr, v6Port]) {
    input.addEventListener("change", () => void save({ dns: formDns() }, DNS_KEYS));
  }

  blockQuic.addEventListener("change", () => void save({ blockQuic: blockQuic.checked }, []));

  siteEnabled.addEventListener("change", saveSiteList);
  siteText.addEventListener("change", saveSiteList);
  siteText.addEventListener("input", renderMarks);
  siteText.addEventListener("blur", renderMarks);
  siteText.addEventListener("scroll", syncMarksScroll);

  autostart.addEventListener("change", () => {
    autostart.disabled = true;
    void save({ autostart: autostart.checked }, ["autostart"]).finally(() => {
      autostart.disabled = false;
    });
  });

  mainRestart.addEventListener("click", () => void onRestart());
  settingsRestart.addEventListener("click", () => void onRestart());
}

// ---------------------------------------------------------------------------------------------
// Profil sınağı

function formatMs(ms: number | null): string {
  return ms === null ? "" : `${ms.toLocaleString("tr-TR")} ms`;
}

function rowValue(row: ProbeRow): string {
  switch (row.status) {
    case "pending":
      return "sırada";
    case "active":
      return "deneniyor";
    case "skipped":
      return "atlandı";
    case "ok":
      return formatMs(row.ms);
    case "fail":
      return row.ms === null ? "başarısız" : formatMs(row.ms);
  }
}

function rowDetail(row: ProbeRow): string {
  if (row.id === REFERENCE_ROW) {
    if (row.status === "ok") return "GoodbyeDPI olmadan da açılıyor.";
    if (row.status === "fail") return `Engel var: ${row.detail ?? "bağlanılamadı"}.`;
    return "Engel olup olmadığını görmek için önce GoodbyeDPI kapalıyken denenir.";
  }
  const parts: string[] = [];
  if (row.status === "ok") parts.push(row.detail ? `Açıldı (${row.detail})` : "Açıldı");
  if (row.status === "fail" && row.detail) parts.push(row.detail);
  if (row.args) parts.push(row.args);
  return parts.join(" · ");
}

function renderProbe(): void {
  renderProbeControls();
  const report = probe;
  if (!report) {
    probeResults.hidden = true;
    probeSummary.hidden = true;
    return;
  }
  probeResults.hidden = false;
  probeResults.replaceChildren(
    ...report.rows.map((row) => {
      const li = document.createElement("li");
      li.className = "result";
      li.dataset.status = row.status;

      const name = document.createElement("span");
      name.className = "result-name";
      name.textContent = row.name;
      if (row.sameAs.length > 0) {
        const same = document.createElement("span");
        same.className = "result-same";
        same.textContent = ` · ${row.sameAs.join(", ")} ile aynı`;
        name.append(same);
      }

      const value = document.createElement("span");
      value.className = "result-value mono";
      value.textContent = rowValue(row);

      const detail = document.createElement("span");
      detail.className = "result-detail";
      detail.textContent = rowDetail(row);

      li.append(name, value, detail);

      if (!report.running && row.id === report.recommended) {
        const actions = document.createElement("div");
        actions.className = "result-actions";
        const tag = document.createElement("span");
        tag.className = "tag";
        tag.textContent = "Önerilen";
        actions.append(tag);
        if (saved?.profile === row.id) {
          const note = document.createElement("span");
          note.className = "result-same";
          note.textContent = "Şu an seçili";
          actions.append(note);
        } else {
          const use = document.createElement("button");
          use.type = "button";
          use.className = "button button-small";
          use.textContent = "Bu profili kullan";
          use.addEventListener("click", () => void useProfile(row.id));
          actions.append(use);
        }
        li.append(actions);
      }
      return li;
    }),
  );

  const summary = probeSummaryText(report);
  probeSummary.textContent = summary;
  probeSummary.hidden = summary === "";
}

function probeSummaryText(r: ProbeReport): string {
  if (r.running) return "";
  if (r.error) return `Sınak durdu: ${r.error}`;
  if (r.cancelled) return "Sınak iptal edildi.";
  const reference = r.rows.find((row) => row.id === REFERENCE_ROW);
  const best = r.rows.find((row) => row.id === r.recommended);
  if (!best) {
    return reference?.status === "ok"
      ? "Adres GoodbyeDPI kapalıyken açılıyor ama hiçbir profille açılmadı."
      : "Hiçbir profil bu adresi açamadı. DNS ayarını değiştirip yeniden deneyin.";
  }
  const lead = `${r.address} için en hızlı profil: ${best.name} (${formatMs(best.ms)}).`;
  return reference?.status === "ok"
    ? `${lead} Adres GoodbyeDPI kapalıyken de açıldı; bu bağlantıda engel görünmüyor.`
    : lead;
}

function renderProbeControls(): void {
  const running = probe?.running ?? false;
  probeRun.textContent = running ? "İptal" : "Sına";
  probeAddress.disabled = running;
}

async function useProfile(id: string): Promise<void> {
  const ok = await save({ profile: id }, []);
  if (ok && saved) {
    for (const input of profileList.querySelectorAll<HTMLInputElement>("input[name=profile]")) {
      input.checked = input.value === id;
    }
    syncQuicNote();
    renderProbe();
  }
}

function bindProbe(): void {
  probeForm.addEventListener("submit", (e) => {
    e.preventDefault();
    void onProbe();
  });
}

async function onProbe(): Promise<void> {
  const errEl = el("err-probe");
  if (probe?.running) {
    await invoke("probe_cancel").catch(() => undefined);
    return;
  }
  errEl.hidden = true;
  probeAddress.removeAttribute("aria-invalid");
  try {
    probe = await invoke<ProbeReport>("probe_start", { address: probeAddress.value });
    probeAddress.value = probe.address;
    renderProbe();
  } catch (e) {
    errEl.textContent = typeof e === "string" ? e : "Sınak başlatılamadı.";
    errEl.hidden = false;
    probeAddress.setAttribute("aria-invalid", "true");
  }
}

// ---------------------------------------------------------------------------------------------
// Başlangıç

async function init(): Promise<void> {
  render(current);
  toggle.addEventListener("click", () => void onToggle());
  openSettings.addEventListener("click", () => showView("settings"));
  backButton.addEventListener("click", goBack);
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && views.dataset.view === "settings") {
      e.preventDefault();
      goBack();
    }
  });
  bindSettings();
  bindProbe();

  try {
    await listen<Snapshot>(STATE_EVENT, (event) => render(event.payload));
    await listen<ProbeReport>(PROBE_EVENT, (event) => {
      probe = event.payload;
      renderProbe();
    });
    profiles = await invoke<ProfileInfo[]>("list_profiles");
    renderProfiles();
    await refreshSettings();
    render(await invoke<Snapshot>("status"));
    probe = await invoke<ProbeReport | null>("probe_status");
    renderProbe();
  } catch {
    // Tauri dışında (düz tarayıcıda) açıldıysa başlangıç durumuyla kal.
  }
}

void init();
