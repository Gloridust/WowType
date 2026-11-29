import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { canonicalTag, languageOptionNames, messagesFor, systemLocale } from "./locale";
import "./styles.css";

type Settings = {
  layout: string; pageSize: number; fontSize: number; arrowKeys: string;
  pageKeysMinusEqual: boolean; pageKeysBracket: boolean; pageKeysCommaPeriod: boolean;
  pageKeysTab: boolean; selectKeys: string; pickChar: boolean; association: boolean;
  settingsTheme: string; settingsAccent: string; fontSizeEditable: boolean; platform: string;
};

const root = document.querySelector<HTMLElement>("#app")!;
const localeChoices: string[] = [
  "en-US", "zh", "zh-Hans", "zh-Hant",
  "zh-CN", "zh-TW", "zh-HK", "zh-MO", "zh-SG", "zh-MY",
  ...(["CN", "TW", "HK", "MO", "SG", "MY"] as const).flatMap((region) => [
    `zh-Hans-${region}`,
    `zh-Hant-${region}`,
  ]),
];
let manualLanguage = localStorage.getItem("wowtype.locale") || "system";
let locale = manualLanguage === "system" ? systemLocale() : manualLanguage;
let text = messagesFor(locale);
let settings: Settings;
let pending = new Set<string>();

function t(key: string): string { return text[key] ?? key; }
function icon(name: string): string { return `<span class="icon" aria-hidden="true">${name}</span>`; }
function escape(value: string): string { return value.replace(/[&<>"']/g, (char) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[char]!); }

const options = (values: Array<[string, string]>, selected: string) => values.map(([value, label]) =>
  `<option value="${escape(value)}" ${value === selected ? "selected" : ""}>${t(label)}</option>`).join("");

function selectRow(key: string, label: string, help: string, values: Array<[string, string]>, selected: string) {
  return `<label class="setting-row"><span class="row-copy"><span class="row-title">${t(label)}</span><span class="row-help">${t(help)}</span></span><span class="control-wrap"><span class="select-control"><select data-key="${key}" aria-label="${t(label)}">${options(values, selected)}</select>${icon("expand_more")}</span></span></label>`;
}

function switchRow(key: string, label: string, checked: boolean) {
  return `<label class="setting-row switch-row"><span class="row-copy"><span class="row-title">${t(label)}</span></span><span class="control-wrap"><input class="switch" type="checkbox" data-key="${key}" aria-label="${t(label)}" ${checked ? "checked" : ""}><span class="switch-visual" aria-hidden="true"></span></span></label>`;
}

function numberRow(key: string, label: string, help: string, value: number, min: number, max: number, disabled = false) {
  return `<div class="setting-row number-row"><span class="row-copy"><span class="row-title">${t(label)}</span>${help ? `<span class="row-help">${t(help)}</span>` : ""}</span><span class="control-wrap stepper"><button type="button" data-step="-1" data-target="${key}" aria-label="−" ${disabled || value <= min ? "disabled" : ""}>${icon("remove")}</button><output>${value}</output><button type="button" data-step="1" data-target="${key}" aria-label="+" ${disabled || value >= max ? "disabled" : ""}>${icon("add")}</button></span></div>`;
}

function render() {
  text = messagesFor(locale);
  const isMac = settings.platform === "macos";
  document.documentElement.lang = canonicalTag(locale);
  root.innerHTML = `<div class="window">
    <header class="titlebar" data-tauri-drag-region>
      <div class="brand" data-tauri-drag-region><img src="/wowtype.png" alt=""><span>${t("app.name")}</span></div>
      <div class="title-actions" data-tauri-drag-region="false">
        <label class="compact-field" title="${t("field.theme")}">${icon("contrast")}<select id="theme" aria-label="${t("field.theme")}">${options([["System","option.system"],["Light","option.light"],["Dark","option.dark"]], settings.settingsTheme)}</select></label>
        <label class="compact-field" title="${t("field.accent")}">${icon("palette")}<select id="accent" aria-label="${t("field.accent")}">${options([["Green","accent.Green"],["Blue","accent.Blue"],["Purple","accent.Purple"],["Orange","accent.Orange"],["Pink","accent.Pink"]], settings.settingsAccent)}</select></label>
        <label class="compact-field language-field" title="Language">${icon("language")}<span class="compact-label">Language</span><select id="locale" aria-label="Language"><option value="system" ${manualLanguage === "system" ? "selected" : ""}>System Default</option>${localeChoices.map((tag) => `<option value="${tag}" ${tag === manualLanguage ? "selected" : ""}>${languageOptionNames()[tag] ?? tag}</option>`).join("")}</select></label>
        ${isMac ? "" : `<div class="window-buttons"><button data-window="minimize" aria-label="${t("window.minimize")}">${icon("remove")}</button><button data-window="close" aria-label="${t("window.close")}">${icon("close")}</button></div>`}
      </div>
    </header>
    <div class="shell">
      <aside class="sidebar"><div class="sidebar-caption">${t("nav.settings")}</div><button class="nav-item active" aria-current="page">${icon("tune")}<span>${t("nav.candidates")}</span></button></aside>
      <main class="content"><div class="page-heading"><div><div class="eyebrow">${t("nav.candidates")}</div><h1>${t("page.candidates.title")}</h1><p>${t("page.candidates.description")}</p></div><span id="save-status" role="status" aria-live="polite"></span></div>
        <section class="card"><h2>${icon("view_agenda")}<span>${t("group.layout")}</span></h2>
          ${selectRow("CandidateLayout", "field.layout", "help.layout", [["Horizontal","option.horizontal"],["Vertical","option.vertical"]], settings.layout)}
          ${numberRow("PageSize", "field.pageSize", "help.pageSize", settings.pageSize, 3, 9)}
          ${settings.fontSizeEditable ? numberRow("CandidateFontSize", "field.fontSize", "help.fontSize", settings.fontSize, 10, 40) : ""}
          ${selectRow("ArrowKeys", "field.arrowKeys", "help.arrowKeys", [["Candidates","option.candidates"],["Caret","option.caret"]], settings.arrowKeys)}
        </section>
        <section class="card"><h2>${icon("keyboard")}<span>${t("group.pageKeys")}</span></h2>
          ${switchRow("PageKeysMinusEqual", "switch.minusEqual", settings.pageKeysMinusEqual)}
          ${switchRow("PageKeysBracket", "switch.brackets", settings.pageKeysBracket)}
          ${switchRow("PageKeysCommaPeriod", "switch.commaPeriod", settings.pageKeysCommaPeriod)}
          ${switchRow("PageKeysTab", "switch.tab", settings.pageKeysTab)}
        </section>
        <section class="card"><h2>${icon("ads_click")}<span>${t("group.selection")}</span></h2>
          ${selectRow("SelectKeys", "field.selectKeys", "", [["Off","option.selectOff"],["Semicolon","option.semicolon"],["SemicolonQuote","option.semicolonQuote"]], settings.selectKeys)}
          ${switchRow("PickChar", "switch.pickChar", settings.pickChar)}
          ${switchRow("Association", "switch.association", settings.association)}
        </section>
      </main>
    </div>
  </div>`;
  root.dataset.theme = settings.settingsTheme.toLowerCase();
  root.dataset.accent = settings.settingsAccent.toLowerCase();
  root.classList.toggle("mac-shell", isMac);
  bind();
}

async function save(key: string, value: string) {
  pending.add(key);
  status(t("status.saving"));
  try {
    await invoke("save_candidate_setting", { key, value });
    pending.delete(key);
    status(pending.size ? t("status.saving") : t("status.saved"));
  } catch {
    pending.delete(key);
    status(t("status.saveFailed"));
  }
}
function status(value: string) { const node = document.querySelector<HTMLElement>("#save-status"); if (node) node.textContent = value; }

function bind() {
  root.querySelectorAll<HTMLSelectElement>("select[data-key]").forEach((element) => element.addEventListener("change", () => {
    const key = element.dataset.key!;
    (settings as unknown as Record<string, unknown>)[({ CandidateLayout: "layout", ArrowKeys: "arrowKeys", SelectKeys: "selectKeys" } as Record<string, string>)[key] ?? key] = element.value;
    void save(key, element.value);
  }));
  root.querySelectorAll<HTMLInputElement>(".switch[data-key]").forEach((element) => element.addEventListener("change", () => {
    const key = element.dataset.key!;
    const property = ({ PageKeysMinusEqual: "pageKeysMinusEqual", PageKeysBracket: "pageKeysBracket", PageKeysCommaPeriod: "pageKeysCommaPeriod", PageKeysTab: "pageKeysTab", PickChar: "pickChar", Association: "association" } as Record<string, keyof Settings>)[key]!;
    (settings[property] as boolean) = element.checked;
    void save(key, element.checked ? "True" : "False");
  }));
  root.querySelectorAll<HTMLButtonElement>("[data-step]").forEach((element) => element.addEventListener("click", () => {
    const key = element.dataset.target!;
    const property = key === "PageSize" ? "pageSize" : "fontSize";
    const next = Math.max(key === "PageSize" ? 3 : 10, Math.min(key === "PageSize" ? 9 : 40, settings[property] + Number(element.dataset.step)));
    settings[property] = next;
    const card = element.closest(".stepper")!;
    card.querySelector("output")!.textContent = String(next);
    card.querySelector<HTMLButtonElement>('[data-step="-1"]')!.disabled = next <= (key === "PageSize" ? 3 : 10);
    card.querySelector<HTMLButtonElement>('[data-step="1"]')!.disabled = next >= (key === "PageSize" ? 9 : 40);
    void save(key, String(next));
  }));
  root.querySelector<HTMLSelectElement>("#theme")!.addEventListener("change", (event) => {
    settings.settingsTheme = (event.currentTarget as HTMLSelectElement).value;
    root.dataset.theme = settings.settingsTheme.toLowerCase();
    void save("SettingsTheme", settings.settingsTheme);
  });
  root.querySelector<HTMLSelectElement>("#accent")!.addEventListener("change", (event) => {
    settings.settingsAccent = (event.currentTarget as HTMLSelectElement).value;
    root.dataset.accent = settings.settingsAccent.toLowerCase();
    void save("SettingsAccent", settings.settingsAccent);
  });
  root.querySelector<HTMLSelectElement>("#locale")!.addEventListener("change", (event) => {
    manualLanguage = (event.currentTarget as HTMLSelectElement).value;
    localStorage.setItem("wowtype.locale", manualLanguage);
    locale = manualLanguage === "system" ? systemLocale() : manualLanguage;
    render();
  });
  root.querySelectorAll<HTMLButtonElement>("[data-window]").forEach((button) => button.addEventListener("click", () => {
    const win = getCurrentWindow();
    if (button.dataset.window === "minimize") void win.minimize(); else void win.close();
  }));
}

async function start() {
  try {
    settings = await invoke<Settings>("load_candidate_settings");
    render();
  } catch {
    root.innerHTML = `<main class="startup-error"><h1>${t("status.loadFailedTitle")}</h1><p>${t("status.loadFailed")}</p></main>`;
  }
}
void start();
