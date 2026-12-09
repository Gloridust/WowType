import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { canonicalTag, languageEntryLabel, languageOptionNames, messagesFor, SYSTEM_DEFAULT_LABEL, systemLocale } from "./locale";
import "./styles.css";

type Settings = {
  layout: string; pageSize: number; fontSize: number; arrowKeys: string;
  pageKeysMinusEqual: boolean; pageKeysBracket: boolean; pageKeysCommaPeriod: boolean;
  pageKeysTab: boolean; selectKeys: string; pickChar: boolean; association: boolean;
  inputScheme: string; shuangpinScheme: string; shuangpinShowKeys: boolean; shuangpinAbbrev: boolean;
  wubiAutoCommit: boolean; wubiHint: boolean; shiftToggle: string; initialMode: string; windowMode: string;
  toggleKey: string; translateModeKey: string;
  traditional: boolean; punctuationStyle: string; fuzzy: boolean; fuzzyPairs: Record<string, boolean>;
  typoCorrection: boolean; rareExtChars: boolean; inlineSpaceSeparator: boolean;
  autoSpace: boolean; autoSpaceLetters: boolean; autoSpaceDigits: boolean;
  autoPairPunct: boolean; dateTime: boolean; calculator: boolean;
  toolbar: boolean; clipboardHistory: boolean;
  emojiSuggest: boolean; emojiKey: string;
  voice: boolean; voiceKey: string; voiceSilenceTimeout: number; voiceCopy: boolean;
  translate: boolean; translateTarget: string; translateFormal: boolean; translateOneShot: boolean;
  typingStats: boolean; checkUpdate: boolean; betaUpdates: boolean;
  settingsTheme: string; settingsAccent: string; fontSizeEditable: boolean; platform: string;
};
type CustomWord = { code: string; word: string; frequency?: string | null; extra_columns?: string | null };
type StatsReport = { enabled: boolean; days: Array<{date:string;chars:number;activeMs:number}>; totalChars:number; activeMs:number };
type SettingsPage = "candidates" | "input" | "appearance" | "emoji" | "voice" | "translate" | "words" | "stats" | "update";

const root = document.querySelector<HTMLElement>("#app")!;
const MAX_CUSTOM_WORD_IMPORT_BYTES = 80 * 1024 * 1024;
const CUSTOM_WORD_BACKUP_HEADER = "# WowType custom words: code<TAB>word[<TAB>frequency]";
const DEFAULT_LANGUAGE = "system";
const localeChoices: string[] = [
  "en-US", "zh-Hans", "zh-Hant", "zh-CN", "zh-Hant-CN", "zh-TW", "zh-Hans-TW",
  "zh-HK", "zh-Hans-HK", "zh-MO", "zh-Hans-MO", "zh-SG", "zh-Hant-SG", "zh-MY", "zh-Hant-MY",
];
const savedLanguage = localStorage.getItem("wowtype.locale") || DEFAULT_LANGUAGE;
let manualLanguage = savedLanguage === "zh" ? "zh-Hans" : savedLanguage === DEFAULT_LANGUAGE || localeChoices.includes(savedLanguage) ? savedLanguage : DEFAULT_LANGUAGE;
let locale = manualLanguage === DEFAULT_LANGUAGE ? systemLocale() : manualLanguage;
let text = messagesFor(locale);
let settings: Settings;
let defaults: Settings | undefined;
let networkAllowed = false;
let pending = new Set<string>();
let currentPage: SettingsPage = "candidates";
let customWords: CustomWord[] = [];
let wordImportMessage = "";
let wordImportVersion = 0;
let wordImportFailureVersion = 0;
let statsReport: StatsReport = { enabled: false, days: [], totalChars: 0, activeMs: 0 };
let previewPinyin = "nihao";
let searchQuery = "";
let wordQuery = "";
let newWordDraft = "";
let newCodeDraft = "";
let wordCodeEdited = false;
let wordCodeTimer: number | undefined;
let removedWords: CustomWord[] = [];
let wordWriteQueue: Promise<void> = Promise.resolve();
let wordImportsInFlight = 0;
let wordOperationVersion = 0;
let saveMessage = "";
let customWordRetryPending = false;
const saveFailures = new Map<string, { value: string; reason: string }>();
let retryFocusTarget: string | null = null;
let closeGuardBusy = false;
let allowWindowClose = false;
const writeQueues = new Map<string, Promise<boolean>>();
const writeVersions = new Map<string, number>();
const persistedValues = new Map<string, string>();
let selectSearch = "";
let selectSearchTimer = 0;

const selectProperties: Record<string, keyof Settings> = {
  CandidateLayout: "layout", ArrowKeys: "arrowKeys", SelectKeys: "selectKeys", InputScheme: "inputScheme",
  ShuangpinScheme: "shuangpinScheme", ShiftToggle: "shiftToggle", InitialMode: "initialMode", WindowMode: "windowMode",
  ToggleKey: "toggleKey", TranslateModeKey: "translateModeKey",
  PunctuationStyle: "punctuationStyle", EmojiKey: "emojiKey", VoiceKey: "voiceKey", VoiceSilenceTimeout: "voiceSilenceTimeout", TranslateTarget: "translateTarget",
};
const booleanProperties: Record<string, keyof Settings> = {
  PageKeysMinusEqual: "pageKeysMinusEqual", PageKeysBracket: "pageKeysBracket", PageKeysCommaPeriod: "pageKeysCommaPeriod",
  PageKeysTab: "pageKeysTab", PickChar: "pickChar", Association: "association", ShuangpinShowKeys: "shuangpinShowKeys",
  ShuangpinAbbrev: "shuangpinAbbrev", WubiAutoCommit: "wubiAutoCommit", WubiHint: "wubiHint", Traditional: "traditional",
  Fuzzy: "fuzzy", TypoCorrection: "typoCorrection", RareExtChars: "rareExtChars", InlineSpaceSeparator: "inlineSpaceSeparator",
  AutoSpace: "autoSpace", AutoSpaceLetters: "autoSpaceLetters", AutoSpaceDigits: "autoSpaceDigits",
  AutoPairPunct: "autoPairPunct", DateTime: "dateTime", Calculator: "calculator",
  Toolbar: "toolbar", ClipboardHistory: "clipboardHistory",
  EmojiSuggest: "emojiSuggest", Voice: "voice", VoiceCopy: "voiceCopy", TypingStats: "typingStats", CheckUpdate: "checkUpdate", BetaUpdates: "betaUpdates", Translate: "translate", TranslateFormal: "translateFormal", TranslateOneShot: "translateOneShot",
};

const searchCatalog: Array<{ target: string; label: string; help: string; page: SettingsPage }> = [
  { target: "SettingsTheme", label: "field.theme", help: "", page: "appearance" },
  { target: "SettingsAccent", label: "field.accent", help: "", page: "appearance" },
  { target: "CheckUpdate", label: "switch.checkUpdate", help: "help.checkUpdate", page: "update" },
  { target: "BetaUpdates", label: "switch.betaUpdates", help: "help.betaUpdates", page: "update" },
  { target: "CandidateLayout", label: "field.layout", help: "", page: "candidates" },
  { target: "PageSize", label: "field.pageSize", help: "", page: "candidates" },
  { target: "CandidateFontSize", label: "field.fontSize", help: "help.fontSize", page: "candidates" },
  { target: "ArrowKeys", label: "field.arrowKeys", help: "help.arrowKeys", page: "candidates" },
  { target: "PageKeysMinusEqual", label: "group.pageKeys", help: "", page: "candidates" },
  { target: "PageKeysMinusEqual", label: "switch.minusEqual", help: "", page: "candidates" },
  { target: "PageKeysBracket", label: "switch.brackets", help: "", page: "candidates" },
  { target: "PageKeysCommaPeriod", label: "switch.commaPeriod", help: "", page: "candidates" },
  { target: "PageKeysTab", label: "switch.tab", help: "", page: "candidates" },
  { target: "SelectKeys", label: "field.selectKeys", help: "", page: "candidates" },
  { target: "PickChar", label: "switch.pickChar", help: "", page: "candidates" },
  { target: "Association", label: "switch.association", help: "", page: "candidates" },
  { target: "InputScheme", label: "field.inputScheme", help: "help.inputScheme", page: "input" },
  { target: "ShuangpinScheme", label: "field.shuangpinScheme", help: "help.shuangpinScheme", page: "input" },
  { target: "ShuangpinShowKeys", label: "switch.shuangpinShowKeys", help: "", page: "input" },
  { target: "ShuangpinAbbrev", label: "switch.shuangpinAbbrev", help: "", page: "input" },
  { target: "WubiAutoCommit", label: "switch.wubiAutoCommit", help: "", page: "input" },
  { target: "WubiHint", label: "switch.wubiHint", help: "", page: "input" },
  { target: "ShiftToggle", label: "field.shiftToggle", help: "help.shiftToggle", page: "input" },
  { target: "ToggleKey", label: "field.toggleKey", help: "help.toggleKey", page: "input" },
  { target: "TranslateModeKey", label: "field.translateModeKey", help: "help.translateModeKey", page: "input" },
  { target: "InitialMode", label: "field.initialMode", help: "", page: "input" },
  { target: "WindowMode", label: "field.windowMode", help: "help.windowMode", page: "input" },
  { target: "Traditional", label: "switch.traditional", help: "", page: "input" },
  { target: "PunctuationStyle", label: "field.punctuationStyle", help: "", page: "input" },
  ...["FuzzyZh", "FuzzyCh", "FuzzySh", "FuzzyNL", "FuzzyFH", "FuzzyRL", "FuzzyAn", "FuzzyEn", "FuzzyIn", "FuzzyIan", "FuzzyUan", "FuzzyUn", "FuzzyAnAi", "FuzzyHuangWang", "FuzzyUnIong", "FuzzyEngOng"].map((key) => ({ target: key, label: `fuzzy.${key}`, help: "", page: "input" as const })),
  { target: "Fuzzy", label: "switch.fuzzy", help: "", page: "input" },
  { target: "TypoCorrection", label: "switch.typoCorrection", help: "", page: "input" },
  { target: "RareExtChars", label: "switch.rareExtChars", help: "", page: "input" },
  { target: "InlineSpaceSeparator", label: "switch.inlineSpaceSeparator", help: "", page: "input" },
  { target: "AutoSpace", label: "switch.autoSpace", help: "help.autoSpace", page: "input" },
  { target: "AutoSpaceLetters", label: "switch.autoSpaceLetters", help: "", page: "input" },
  { target: "AutoSpaceDigits", label: "switch.autoSpaceDigits", help: "", page: "input" },
  { target: "AutoPairPunct", label: "switch.autoPairPunct", help: "help.autoPairPunct", page: "input" },
  { target: "DateTime", label: "switch.dateTime", help: "help.dateTime", page: "input" },
  { target: "Calculator", label: "switch.calculator", help: "help.calculator", page: "input" },
  { target: "Toolbar", label: "switch.toolbar", help: "help.toolbar", page: "input" },
  { target: "ClipboardHistory", label: "switch.clipboardHistory", help: "help.clipboardHistory", page: "input" },
  { target: "EmojiSuggest", label: "switch.emojiSuggest", help: "help.emojiSuggest", page: "emoji" },
  { target: "EmojiKey", label: "field.emojiKey", help: "help.emojiKey", page: "emoji" },
  { target: "Voice", label: "switch.voice", help: "help.voice", page: "voice" },
  { target: "VoiceKey", label: "field.voiceKey", help: "help.voiceKey", page: "voice" },
  { target: "VoiceCopy", label: "switch.voiceCopy", help: "help.voiceCopy", page: "voice" },
  { target: "VoiceSilenceTimeout", label: "field.voiceSilenceTimeout", help: "help.voiceSilenceTimeout", page: "voice" },
  { target: "Translate", label: "switch.translate", help: "", page: "translate" },
  { target: "TranslateTarget", label: "field.translateTarget", help: "", page: "translate" },
  { target: "TranslateFormal", label: "switch.translateFormal", help: "", page: "translate" },
  { target: "TranslateOneShot", label: "switch.translateOneShot", help: "help.translateOneShot", page: "translate" },
  { target: "CustomWords", label: "group.customWords", help: "help.customWords", page: "words" },
  { target: "TypingStats", label: "switch.typingStats", help: "help.typingStats", page: "stats" },
  { target: "ClearStats", label: "action.clearStats", help: "help.statsPrivacy", page: "stats" },
];

root.addEventListener("click", (event) => {
  const target = event.target as HTMLElement;
  const trigger = target.closest<HTMLButtonElement>(".select-trigger");
  if (trigger) {
    const wrapper = trigger.closest<HTMLElement>(".select-control")!;
    const opening = trigger.getAttribute("aria-expanded") !== "true";
    root.querySelectorAll<HTMLElement>(".select-control.open").forEach((item) => {
      item.classList.remove("open");
      item.querySelector(".select-trigger")?.setAttribute("aria-expanded", "false");
    });
    if (opening) {
      wrapper.classList.add("open");
      trigger.setAttribute("aria-expanded", "true");
      const selected = wrapper.querySelector<HTMLButtonElement>('[role="option"][aria-selected="true"]');
      selected?.focus();
      requestAnimationFrame(() => {
        const menu = wrapper.querySelector<HTMLElement>(".select-menu")!;
        wrapper.classList.toggle("drop-up", window.innerHeight - trigger.getBoundingClientRect().bottom < menu.getBoundingClientRect().height + 8);
      });
    }
    event.preventDefault();
    return;
  }
  const option = target.closest<HTMLButtonElement>(".select-option");
  if (option) {
    const wrapper = option.closest<HTMLElement>(".select-control")!;
    const select = wrapper.querySelector<HTMLSelectElement>("select")!;
    select.value = option.dataset.value!;
    wrapper.querySelectorAll<HTMLButtonElement>(".select-option").forEach((item) => item.setAttribute("aria-selected", String(item === option)));
    const triggerButton = wrapper.querySelector<HTMLButtonElement>(".select-trigger")!;
    triggerButton.childNodes[0]!.textContent = option.textContent ?? "";
    wrapper.classList.remove("open");
    triggerButton.setAttribute("aria-expanded", "false");
    select.dispatchEvent(new Event("change", { bubbles: true }));
    triggerButton.focus();
    event.preventDefault();
    return;
  }
  const searchResult = target.closest<HTMLButtonElement>(".search-result");
  if (searchResult) {
    currentPage = searchResult.dataset.searchPage as SettingsPage;
    const setting = searchResult.dataset.searchTarget!;
    searchQuery = "";
    render();
    requestAnimationFrame(() => {
      const row = root.querySelector<HTMLElement>(`[data-setting="${CSS.escape(setting)}"]`);
      if (!row) return;
      row.scrollIntoView({ behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth", block: "center" });
      row.focus({ preventScroll: true });
    });
    event.preventDefault();
    return;
  }
  root.querySelectorAll<HTMLElement>(".select-control.open").forEach((item) => {
    item.classList.remove("open");
    item.querySelector(".select-trigger")?.setAttribute("aria-expanded", "false");
  });
});

root.addEventListener("keydown", (event) => {
  const result = (event.target as HTMLElement).closest<HTMLButtonElement>(".search-result");
  if (result && ["ArrowDown", "ArrowUp"].includes(event.key)) {
    const results = [...root.querySelectorAll<HTMLButtonElement>(".search-result")];
    const index = results.indexOf(result);
    results[(index + (event.key === "ArrowDown" ? 1 : results.length - 1)) % results.length]?.focus();
    event.preventDefault();
    return;
  }
  if (result && event.key === "Escape") {
    root.querySelector<HTMLInputElement>("#settings-search")?.focus();
    event.preventDefault();
    return;
  }
  const trigger = (event.target as HTMLElement).closest<HTMLButtonElement>(".select-trigger");
  if (trigger && ["ArrowDown", "ArrowUp"].includes(event.key)) {
    trigger.click();
    event.preventDefault();
    return;
  }
  const option = (event.target as HTMLElement).closest<HTMLButtonElement>(".select-option");
  if (!option) return;
  const wrapper = option.closest<HTMLElement>(".select-control")!;
  const options = [...wrapper.querySelectorAll<HTMLButtonElement>(".select-option")];
  const index = options.indexOf(option);
  let next = -1;
  if (event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey) {
    window.clearTimeout(selectSearchTimer);
    selectSearch = `${selectSearch}${event.key.toLocaleLowerCase(locale)}`;
    selectSearchTimer = window.setTimeout(() => { selectSearch = ""; }, 900);
    const match = options.find((item, itemIndex) => itemIndex !== index && (item.textContent ?? "").trim().toLocaleLowerCase(locale).startsWith(selectSearch))
      ?? options.find((item) => (item.textContent ?? "").trim().toLocaleLowerCase(locale).startsWith(selectSearch));
    if (match) { match.focus(); event.preventDefault(); }
    return;
  }
  if (event.key === "ArrowDown") next = (index + 1) % options.length;
  if (event.key === "ArrowUp") next = (index - 1 + options.length) % options.length;
  if (event.key === "Home") next = 0;
  if (event.key === "End") next = options.length - 1;
  if (next >= 0) { options[next]!.focus(); event.preventDefault(); }
  if (event.key === "Escape") {
    wrapper.classList.remove("open");
    const trigger = wrapper.querySelector<HTMLButtonElement>(".select-trigger")!;
    trigger.setAttribute("aria-expanded", "false");
    trigger.focus();
    event.preventDefault();
  }
});

document.addEventListener("pointerdown", (event) => {
  if (root.contains(event.target as Node)) return;
  root.querySelectorAll<HTMLElement>(".select-control.open").forEach((item) => {
    item.classList.remove("open");
    item.querySelector(".select-trigger")?.setAttribute("aria-expanded", "false");
  });
});

document.addEventListener("keydown", (event) => {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "f") {
    event.preventDefault();
    root.querySelector<HTMLInputElement>("#settings-search")?.focus();
  }
});

async function refreshMaximizeButton() {
  const button = root.querySelector<HTMLButtonElement>('[data-window="maximize"]');
  if (!button) return;
  const maximized = await getCurrentWindow().isMaximized().catch(() => false);
  const label = t(maximized ? "window.restore" : "window.maximize");
  button.setAttribute("aria-label", label);
  button.title = label;
  button.innerHTML = icon(maximized ? "close_fullscreen" : "crop_square");
}

window.addEventListener("resize", () => { void refreshMaximizeButton(); });
root.addEventListener("dblclick", (event) => {
  const target = event.target as HTMLElement;
  if (settings?.platform === "macos" || !target.closest("[data-tauri-drag-region]") || target.closest(".title-actions")) return;
  void getCurrentWindow().toggleMaximize();
});

function t(key: string): string { return text[key] ?? key; }
function icon(name: string): string { return `<span class="icon" aria-hidden="true">${name}</span>`; }
function escape(value: string): string { return value.replace(/[&<>"']/g, (char) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[char]!); }

function currentConfigValue(key: string, config = settings): string | undefined {
  if (key === "SettingsTheme") return config.settingsTheme;
  if (key === "SettingsAccent") return config.settingsAccent;
  if (key === "PageSize") return String(config.pageSize);
  if (key === "CandidateFontSize") return String(config.fontSize);
  if (key.startsWith("Fuzzy") && key !== "Fuzzy") return config.fuzzyPairs[key] ? "True" : "False";
  const property = selectProperties[key] ?? booleanProperties[key];
  if (!property) return undefined;
  const value = config[property];
  return typeof value === "boolean" ? value ? "True" : "False" : String(value);
}

function rememberLoadedValues() {
  const keys = new Set([...Object.keys(selectProperties), ...Object.keys(booleanProperties), ...Object.keys(settings.fuzzyPairs), "SettingsTheme", "SettingsAccent", "PageSize", "CandidateFontSize"]);
  for (const key of keys) {
    const value = currentConfigValue(key);
    if (value !== undefined) persistedValues.set(key, value);
  }
}

function applySettingValue(key: string, value: string) {
  if (key === "SettingsTheme") settings.settingsTheme = value;
  else if (key === "SettingsAccent") settings.settingsAccent = value;
  else if (key === "PageSize") settings.pageSize = Number(value);
  else if (key === "CandidateFontSize") settings.fontSize = Number(value);
  else if (key === "VoiceSilenceTimeout") settings.voiceSilenceTimeout = Number(value);
  else if (key.startsWith("Fuzzy") && key !== "Fuzzy") settings.fuzzyPairs[key] = value === "True";
  else {
    const property = selectProperties[key] ?? booleanProperties[key];
    if (property) (settings as unknown as Record<string, unknown>)[property] = value === "True" ? true : value === "False" ? false : value;
  }
  if (key === "TypingStats") statsReport.enabled = value === "True";
  document.documentElement.dataset.theme = settings.settingsTheme.toLowerCase();
  document.documentElement.dataset.accent = settings.settingsAccent.toLowerCase();
  if (["InputScheme", "Fuzzy", "TypingStats"].includes(key)) render();
  else syncSettingControl(key);
}

function syncSettingControl(key: string) {
  const value = currentConfigValue(key);
  if (value === undefined) return;
  const checkbox = root.querySelector<HTMLInputElement>(`input[type="checkbox"][data-key="${CSS.escape(key)}"]`);
  if (checkbox) checkbox.checked = value === "True";
  const select = root.querySelector<HTMLSelectElement>(`select[data-key="${CSS.escape(key)}"]`)
    ?? (key === "SettingsTheme" ? root.querySelector<HTMLSelectElement>("#theme") : key === "SettingsAccent" ? root.querySelector<HTMLSelectElement>("#accent") : null);
  if (select) {
    const wrapper = select.closest<HTMLElement>(".select-control");
    let selectedOption = wrapper?.querySelector<HTMLButtonElement>(`.select-option[data-value="${CSS.escape(value)}"]`);
    if (!selectedOption && wrapper && ["ToggleKey", "TranslateModeKey"].includes(key)) {
      select.add(new Option(value, value));
      selectedOption = document.createElement("button");
      selectedOption.type = "button";
      selectedOption.className = "select-option";
      selectedOption.setAttribute("role", "option");
      selectedOption.dataset.value = value;
      selectedOption.textContent = value;
      wrapper.querySelector(".select-menu")?.append(selectedOption);
    }
    select.value = value;
    const trigger = wrapper?.querySelector<HTMLButtonElement>(".select-trigger");
    if (trigger && selectedOption) {
      trigger.childNodes[0]!.textContent = selectedOption.textContent ?? "";
      wrapper!.querySelectorAll<HTMLButtonElement>(".select-option").forEach((item) => item.setAttribute("aria-selected", String(item === selectedOption)));
    }
  }
  const stepper = root.querySelector<HTMLElement>(`.stepper [data-target="${CSS.escape(key)}"]`)?.closest<HTMLElement>(".stepper");
  if (stepper) {
    const number = Number(value);
    const input = stepper.querySelector<HTMLInputElement>("input[type=number]");
    if (input) input.value = String(number);
    const min = key === "PageSize" ? 3 : 10;
    const max = key === "PageSize" ? 9 : 40;
    stepper.querySelector<HTMLButtonElement>('[data-step="-1"]')!.disabled = number <= min;
    stepper.querySelector<HTMLButtonElement>('[data-step="1"]')!.disabled = number >= max;
  }
  refreshCandidatePreview();
}

function renderStatus() {
  refreshResetControls();
  const node = root.querySelector<HTMLElement>("#save-status");
  if (!node) return;
  const activeElement = document.activeElement;
  const restoreRetryFocus = activeElement === node.querySelector(".status-retry")
    || (retryFocusTarget !== null && activeElement === node);
  if (!restoreRetryFocus) retryFocusTarget = null;
  node.replaceChildren();
  node.textContent = saveFailures.size ? t("status.saveFailed") : pending.size ? t("status.saving") : saveMessage;
  if (saveFailures.size) {
    const retryableFailure = [...saveFailures.entries()].find(([key]) =>
      key === "CustomWords" ? !customWordRetryPending : !pending.has(key) && !writeQueues.has(key));
    const retry = document.createElement("button");
    retry.className = "status-retry";
    retry.type = "button";
    retry.textContent = t("action.retry");
    retry.title = retryableFailure?.[1].reason ?? "";
    retry.disabled = !retryableFailure;
    retry.addEventListener("click", () => {
      const first = retryableFailure;
      if (!first) return;
      const [key, { value }] = first;
      if (key === "CustomWords") {
        if (customWordRetryPending) return;
        customWordRetryPending = true;
        renderStatus();
        void persistCustomWords().finally(() => {
          customWordRetryPending = false;
          renderStatus();
        });
        return;
      }
      retryFocusTarget = key;
      applySettingValue(key, value);
      if (!networkAllowed && isNetworkSetting(key)) {
        syncNetworkSettingHint(key);
        applyNetworkPolicyLocks();
      }
      void save(key, value);
    });
    node.append(" ", retry);
    if (restoreRetryFocus) {
      if (retryableFailure) retry.focus({ preventScroll: true });
      else {
        node.tabIndex = -1;
        node.focus({ preventScroll: true });
      }
    }
  } else if (restoreRetryFocus) {
    const row = retryFocusTarget
      ? root.querySelector<HTMLElement>(`.setting-row[data-setting="${CSS.escape(retryFocusTarget)}"]`)
      : null;
    if (row) row.focus({ preventScroll: true });
    else {
      node.tabIndex = -1;
      node.focus({ preventScroll: true });
    }
    retryFocusTarget = null;
  }
}

const networkSettingKeys = ["Translate", "TranslateTarget", "TranslateFormal", "TranslateOneShot", "CheckUpdate", "BetaUpdates"];
const networkToggleKeys = ["Translate", "TranslateFormal", "TranslateOneShot", "CheckUpdate", "BetaUpdates"];
function isNetworkSetting(key: string) { return networkToggleKeys.includes(key); }

function resetValue(key: string) {
  if (key === "locale") return manualLanguage === DEFAULT_LANGUAGE ? undefined : DEFAULT_LANGUAGE;
  if (!defaults) return undefined;
  const value = currentConfigValue(key, defaults);
  if (value === undefined || value === currentConfigValue(key)) return undefined;
  if (!networkAllowed && networkSettingKeys.includes(key) && !(isNetworkSetting(key) && value === "False")) return undefined;
  return value;
}

function refreshResetControls() {
  root.querySelectorAll<HTMLButtonElement>("[data-reset-keys]").forEach(button => {
    button.disabled = !button.dataset.resetKeys!.split(" ").some(key => resetValue(key) !== undefined);
  });
}

function addResetControl(anchor: HTMLElement, label: string, keys: string[]) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "setting-reset";
  button.dataset.resetKeys = keys.join(" ");
  button.title = `${t("action.restoreDefault")} · ${label}`;
  button.setAttribute("aria-label", button.title);
  button.innerHTML = icon("restart_alt");
  button.addEventListener("click", () => {
    const changes = keys.flatMap(key => {
      const value = resetValue(key);
      return value === undefined ? [] : [{key, value, previous: currentConfigValue(key)}];
    });
    for (const {key, value, previous} of changes) {
      if (key === "locale") {
        setLanguage(value);
        continue;
      }
      applySettingValue(key, value);
      if (isNetworkSetting(key)) {
        syncNetworkSettingHint(key);
        applyNetworkPolicyLocks();
      }
      void save(key, value, previous);
    }
    if (button.disabled && anchor.isConnected) {
      anchor.querySelector<HTMLElement>("input, .select-trigger")?.focus({ preventScroll: true });
    }
  });
  anchor.after(button);
}

function mountResetControls() {
  root.querySelectorAll<HTMLElement>("[data-setting]").forEach(row => {
    const key = row.dataset.setting!;
    if (!defaults || currentConfigValue(key, defaults) === undefined) return;
    const label = (row.querySelector(".row-title") ?? (row.matches(".checkbox-option") ? row.querySelector("span") : null))?.textContent;
    if (!label) return;
    const wrapper = document.createElement("div");
    wrapper.className = row.classList.contains("checkbox-option") ? "reset-row reset-option" : "reset-row";
    row.before(wrapper);
    wrapper.append(row);
    addResetControl(row, label, [key]);
  });
  root.querySelectorAll<HTMLElement>(".checkbox-group").forEach(group => {
    const legend = group.querySelector<HTMLElement>("legend");
    const title = legend?.firstElementChild;
    if (title instanceof HTMLElement) {
      addResetControl(title, title.textContent ?? "", [...group.querySelectorAll<HTMLElement>("[data-key]")].map(item => item.dataset.key!));
    }
  });
  const language = root.querySelector<HTMLElement>(".language-field .select-control");
  if (language) addResetControl(language, t("field.language"), ["locale"]);
}

function setLanguage(value: string) {
  manualLanguage = value;
  localStorage.setItem("wowtype.locale", value);
  locale = value === DEFAULT_LANGUAGE ? systemLocale() : value;
  render();
}

function syncNetworkSettingHint(key: string) {
  if (!networkToggleKeys.includes(key)) return;
  const row = root.querySelector<HTMLElement>(`[data-setting="${CSS.escape(key)}"]`);
  const checkbox = row?.querySelector<HTMLInputElement>("input[type=checkbox]");
  const copy = row?.querySelector<HTMLElement>(".row-copy");
  if (!row || !checkbox || !copy) return;
  const paused = !networkAllowed && checkbox.checked;
  let hint = row.querySelector<HTMLElement>(".offline-policy");
  if (paused && !hint) {
    hint = document.createElement("span");
    hint.id = `setting-${key}-paused`;
    hint.className = "row-help offline-policy";
    hint.textContent = t("network.settingPaused");
    copy.append(hint);
  } else if (!paused && hint) {
    hint.remove();
  }
  if (paused && hint) checkbox.setAttribute("aria-describedby", hint.id);
  else checkbox.removeAttribute("aria-describedby");
}

const options = (values: Array<[string, string]>, selected: string) => values.map(([value, label]) =>
  `<option value="${escape(value)}" ${value === selected ? "selected" : ""}>${escape(t(label))}</option>`).join("");

function dropdown(id: string, key: string, label: string, values: Array<[string, string]>, selected: string, compact = false, displayValue?: string) {
  const selectedLabel = values.find(([value]) => value === selected)?.[1] ?? selected;
  const accessibleLabel = t(label);
  return `<span class="select-control ${compact ? "compact-select" : ""}">
    <select ${id ? `id="${id}"` : ""} ${key ? `data-key="${key}"` : ""} tabindex="-1" aria-hidden="true">${options(values, selected)}</select>
    <button type="button" class="select-trigger" aria-label="${escape(accessibleLabel)}" aria-haspopup="listbox" aria-expanded="false">${escape(t(displayValue ?? selectedLabel))}${icon("expand_more")}</button>
    <span class="select-menu" role="listbox" aria-label="${escape(accessibleLabel)}" hidden>${values.map(([value, optionLabel]) => `<button type="button" class="select-option" role="option" data-value="${escape(value)}" aria-selected="${value === selected}">${escape(t(optionLabel))}</button>`).join("")}</span>
  </span>`;
}

function selectRow(key: string, label: string, help: string, values: Array<[string, string]>, selected: string) {
  return `<label class="setting-row" data-setting="${key}" tabindex="-1"><span class="row-copy"><span class="row-title">${t(label)}</span>${help ? `<span class="row-help">${t(help)}</span>` : ""}</span><span class="control-wrap">${dropdown("", key, label, values, selected)}</span></label>`;
}

function shortcutRow(key: string, label: string, help: string, values: Array<[string, string]>, selected: string) {
  return `<div class="setting-row" data-setting="${key}" tabindex="-1"><span class="row-copy"><span class="row-title">${t(label)}</span><span class="row-help">${t(help)}</span></span><span class="control-wrap shortcut-controls">${dropdown("", key, label, values, selected)}<button type="button" class="text-button" data-record-shortcut="${key}" aria-label="${escape(t("shortcut.record") + " · " + t(label))}">${t("shortcut.record")}</button></span></div>`;
}

function shortcutFromKey(event: KeyboardEvent): string | undefined {
  if (event.metaKey || !(event.ctrlKey || event.altKey || event.shiftKey)) return undefined;
  const names = ["space", "exclam", "quotedbl", "numbersign", "dollar", "percent", "ampersand", "apostrophe", "parenleft", "parenright", "asterisk", "plus", "comma", "minus", "period", "slash"];
  const symbols: Record<string, string> = { ":": "colon", ";": "semicolon", "<": "less", "=": "equal", ">": "greater", "?": "question", "@": "at", "[": "bracketleft", "\\": "backslash", "]": "bracketright", "^": "asciicircum", "_": "underscore", "`": "grave", "{": "braceleft", "|": "bar", "}": "braceright", "~": "asciitilde" };
  if (event.key.length !== 1 || event.key.charCodeAt(0) < 32 || event.key.charCodeAt(0) > 126) return undefined;
  const code = event.key.charCodeAt(0);
  const key = code <= 47 ? names[code - 32] : symbols[event.key] ?? event.key;
  return [event.ctrlKey ? "Control" : "", event.altKey ? "Alt" : "", event.shiftKey ? "Shift" : "", key].filter(Boolean).join("+");
}

function switchRow(key: string, label: string, checked: boolean, help = "") {
  const networkSetting = ["Translate", "TranslateFormal", "TranslateOneShot", "CheckUpdate", "BetaUpdates"].includes(key);
  const paused = networkSetting && !networkAllowed && checked;
  const pausedId = `setting-${key}-paused`;
  return `<label class="setting-row switch-row" data-setting="${key}" tabindex="-1"><span class="row-copy"><span class="row-title">${t(label)}</span>${help ? `<span class="row-help">${t(help)}</span>` : ""}${paused ? `<span id="${pausedId}" class="row-help offline-policy">${t("network.settingPaused")}</span>` : ""}</span><span class="control-wrap"><input id="setting-${key}" class="switch" type="checkbox" data-key="${key}" aria-label="${t(label)}" ${paused ? `aria-describedby="${pausedId}"` : ""} ${checked ? "checked" : ""}><span class="switch-visual" aria-hidden="true"></span></span></label>`;
}

function numberRow(key: string, label: string, help: string, value: number, min: number, max: number, disabled = false) {
  return `<div class="setting-row number-row" data-setting="${key}" tabindex="-1"><span class="row-copy"><span class="row-title">${t(label)}</span>${help ? `<span class="row-help">${t(help)}</span>` : ""}</span><span class="control-wrap stepper"><button type="button" data-step="-1" data-target="${key}" aria-label="${t("action.decrease")}" ${disabled || value <= min ? "disabled" : ""}>${icon("remove")}</button><input type="number" data-number="${key}" aria-label="${t(label)}" min="${min}" max="${max}" step="1" value="${value}" ${disabled ? "disabled" : ""}><button type="button" data-step="1" data-target="${key}" aria-label="${t("action.increase")}" ${disabled || value >= max ? "disabled" : ""}>${icon("add")}</button></span></div>`;
}

const previewSamples: Record<string, string[]> = {
  nihao: ["你好", "拟好", "倪好", "你号", "尼好", "泥好", "逆好", "妮好", "溺好"],
  women: ["我们", "我门", "窝们", "握闷"],
  zhongguo: ["中国", "忠国"],
  xiexie: ["谢谢", "写写", "歇歇"],
};

function previewCandidateMarkup(pinyin: string) {
  const key = pinyin.trim().toLowerCase();
  const words = Object.hasOwn(previewSamples, key) ? previewSamples[key]! : (pinyin ? [] : previewSamples.nihao);
  const shown = words.slice(0, settings.pageSize);
  return shown.map((word, index) => `<span class="preview-candidate ${index === 0 ? "selected" : ""}"><kbd>${index + 1}</kbd>${escape(word)}</span>`).join("")
    || `<span class="preview-empty">${t("preview.noCandidates")}</span>`;
}

function refreshCandidatePreview() {
  const preview = root.querySelector<HTMLElement>(".candidate-preview");
  if (!preview) return;
  preview.dataset.layout = settings.layout.toLowerCase();
  preview.style.setProperty("--preview-font-size", `${settings.fontSize}px`);
  preview.querySelector<HTMLElement>(".preview-composition")!.textContent = previewPinyin || t("preview.placeholder");
  preview.querySelector<HTMLElement>(".preview-candidates")!.innerHTML = previewCandidateMarkup(previewPinyin);
}

function candidatePreview() {
  const candidates = previewCandidateMarkup(previewPinyin);
  return `<section class="card preview-card" aria-labelledby="preview-title"><h2 id="preview-title">${icon("visibility")}<span>${t("preview.title")}</span></h2>
    <label class="preview-input"><span>${t("preview.inputLabel")}</span><input id="preview-pinyin" type="text" value="${escape(previewPinyin)}" autocomplete="off" spellcheck="false" aria-label="${t("preview.inputLabel")}"></label>
    <div class="candidate-preview" data-layout="${settings.layout.toLowerCase()}" style="--preview-font-size:${settings.fontSize}px" aria-live="polite"><div class="preview-composition">${escape(previewPinyin || t("preview.placeholder"))}</div><div class="preview-candidates">${candidates}</div></div>
    <p class="preview-caption">${t("preview.caption")}</p></section>`;
}

const pageTitleKeys: Record<SettingsPage, string> = {
  candidates: "page.candidates.title", input: "page.input.title", appearance: "page.appearance.title", emoji: "page.emoji.title",
  voice: "page.voice.title", translate: "page.translate.title", words: "page.words.title", stats: "page.stats.title", update: "group.updates",
};

function searchResultMarkup() {
  const query = searchQuery.trim().toLocaleLowerCase(locale);
  if (!query) return "";
  const items = searchCatalog.filter(({ target, label, help, page }) => {
    if (target === "CandidateFontSize" && !settings.fontSizeEditable) return false;
    if ((target.startsWith("Shuangpin") || target === "ShuangpinScheme") && settings.inputScheme !== "Shuangpin") return false;
    if (target.startsWith("Wubi") && settings.inputScheme !== "Wubi86") return false;
    if (target.startsWith("Fuzzy") && target !== "Fuzzy" && !settings.fuzzy) return false;
    const pageTitle = t(pageTitleKeys[page]);
    return [t(label), help ? t(help) : "", pageTitle].join(" ").toLocaleLowerCase(locale).includes(query);
  }).slice(0, 8);
  return items.length
    ? items.map(({ target, label, help, page }) => `<button type="button" class="search-result" data-search-page="${page}" data-search-target="${target}"><span>${escape(t(label))}</span><small>${escape(t(pageTitleKeys[page]))}${help ? ` · ${escape(t(help))}` : ""}</small></button>`).join("")
    : `<p class="search-empty">${t("search.empty")}</p>`;
}

function candidatesPage() {
  return `<section class="card"><h2>${icon("view_agenda")}<span>${t("group.layout")}</span></h2>
    ${selectRow("CandidateLayout", "field.layout", "", [["Horizontal","option.horizontal"],["Vertical","option.vertical"]], settings.layout)}
    ${numberRow("PageSize", "field.pageSize", "", settings.pageSize, 3, 9)}
    ${settings.fontSizeEditable ? numberRow("CandidateFontSize", "field.fontSize", "help.fontSize", settings.fontSize, 10, 40) : ""}
    ${selectRow("ArrowKeys", "field.arrowKeys", "help.arrowKeys", [["Candidates","option.candidates"],["Caret","option.caret"]], settings.arrowKeys)}
  </section>
  <section class="card">
    ${checkboxGroup("group.pageKeys", [
      ["PageKeysMinusEqual", "switch.minusEqual", settings.pageKeysMinusEqual],
      ["PageKeysBracket", "switch.brackets", settings.pageKeysBracket],
      ["PageKeysCommaPeriod", "switch.commaPeriod", settings.pageKeysCommaPeriod],
      ["PageKeysTab", "switch.tab", settings.pageKeysTab],
    ])}
  </section>
  <section class="card"><h2>${icon("ads_click")}<span>${t("group.selection")}</span></h2>
    ${selectRow("SelectKeys", "field.selectKeys", "", [["Off","option.selectOff"],["Semicolon","option.semicolon"],["SemicolonQuote","option.semicolonQuote"]], settings.selectKeys)}
    ${switchRow("PickChar", "switch.pickChar", settings.pickChar)}
    ${switchRow("Association", "switch.association", settings.association)}
  </section>`;
}

function checkboxGroup(title: string, options: Array<[key: string, label: string, checked: boolean]>) {
  return `<fieldset class="checkbox-group"><legend><span>${t(title)}</span></legend><div class="checkbox-options">${options.map(([key, label, checked]) =>
    `<label class="checkbox-option" data-setting="${key}" tabindex="-1"><input id="setting-${key}" type="checkbox" data-key="${key}" ${checked ? "checked" : ""}><span>${escape(t(label))}</span></label>`
  ).join("")}</div></fieldset>`;
}

function inputPage() {
  const fuzzyKeys: Array<[string, string]> = [["FuzzyZh","z / zh"],["FuzzyCh","c / ch"],["FuzzySh","s / sh"],["FuzzyNL","n / l"],["FuzzyFH","f / h"],["FuzzyRL","r / l"],["FuzzyAn","an / ang"],["FuzzyEn","en / eng"],["FuzzyIn","in / ing"],["FuzzyIan","ian / iang"],["FuzzyUan","uan / uang"],["FuzzyUn","un / ong"],["FuzzyAnAi","an / ai"],["FuzzyHuangWang","huang / wang"],["FuzzyUnIong","un / iong"],["FuzzyEngOng","eng / ong"]];
  const toggleKeys: Array<[string, string]> = [["", "option.noShortcut"], ["Control+Shift+space", "Ctrl + Shift + Space"]];
  const translateKeys: Array<[string, string]> = [["", "option.noShortcut"], ["Control+Shift+Y", "Ctrl + Shift + Y"]];
  if (!toggleKeys.some(([value]) => value === settings.toggleKey)) toggleKeys.push([settings.toggleKey, settings.toggleKey]);
  if (!translateKeys.some(([value]) => value === settings.translateModeKey)) translateKeys.push([settings.translateModeKey, settings.translateModeKey]);
  return `<section class="card"><h2>${icon("keyboard")}<span>${t("group.scheme")}</span></h2>
    ${selectRow("InputScheme", "field.inputScheme", "help.inputScheme", [["Quanpin","option.quanpin"],["Shuangpin","option.shuangpin"],["Wubi86","option.wubi"]], settings.inputScheme)}
    ${settings.inputScheme === "Shuangpin" ? `${selectRow("ShuangpinScheme","field.shuangpinScheme","help.shuangpinScheme",[["Ziranma","option.ziranma"],["Xiaohe","option.xiaohe"],["Microsoft","option.microsoft"],["Sogou","option.sogou"],["ABC","option.abc"],["Ziguang","option.ziguang"],["PinyinJiajia","option.pinyinJiajia"]],settings.shuangpinScheme)}${switchRow("ShuangpinShowKeys","switch.shuangpinShowKeys",settings.shuangpinShowKeys)}${switchRow("ShuangpinAbbrev","switch.shuangpinAbbrev",settings.shuangpinAbbrev)}` : ""}
    ${settings.inputScheme === "Wubi86" ? `${switchRow("WubiAutoCommit","switch.wubiAutoCommit",settings.wubiAutoCommit)}${switchRow("WubiHint","switch.wubiHint",settings.wubiHint)}` : ""}
  </section>
  <section class="card"><h2>${icon("tune")}<span>${t("group.inputBehavior")}</span></h2>
    ${selectRow("ShiftToggle","field.shiftToggle","help.shiftToggle",[["Both","option.bothShifts"],["Left","option.leftShift"],["Right","option.rightShift"],["Off","option.off"]],settings.shiftToggle)}
    ${shortcutRow("ToggleKey", "field.toggleKey", "help.toggleKey", toggleKeys, settings.toggleKey)}
    ${shortcutRow("TranslateModeKey", "field.translateModeKey", "help.translateModeKey", translateKeys, settings.translateModeKey)}
    ${selectRow("InitialMode","field.initialMode","",[["Chinese","option.chinese"],["English","option.english"],["Last","option.lastUsed"]],settings.initialMode)}
    ${selectRow("WindowMode","field.windowMode","help.windowMode",[["Same","option.sameAsInput"],["Chinese","option.chinese"],["English","option.english"]],settings.windowMode)}
    ${switchRow("Traditional","switch.traditional",settings.traditional)}
    ${selectRow("PunctuationStyle","field.punctuationStyle","",[["Fullwidth","option.fullwidth"],["Halfwidth","option.halfwidth"]],settings.punctuationStyle)}
  </section>
  <section class="card"><h2>${icon("spellcheck")}<span>${t("group.fuzzy")}</span></h2>
    ${switchRow("Fuzzy","switch.fuzzy",settings.fuzzy)}
    ${settings.fuzzy ? checkboxGroup("group.fuzzyPairs", fuzzyKeys.map(([key]) => [key, `fuzzy.${key}`, settings.fuzzyPairs[key] ?? false])) : ""}
    ${switchRow("TypoCorrection","switch.typoCorrection",settings.typoCorrection)}
  </section>
  <section class="card"><h2>${icon("more_horiz")}<span>${t("group.advancedInput")}</span></h2>
    ${switchRow("RareExtChars","switch.rareExtChars",settings.rareExtChars)}
    ${switchRow("InlineSpaceSeparator","switch.inlineSpaceSeparator",settings.inlineSpaceSeparator)}
    ${switchRow("AutoSpace","switch.autoSpace",settings.autoSpace,"help.autoSpace")}
    ${checkboxGroup("group.autoSpaceTypes", [
      ["AutoSpaceLetters", "switch.autoSpaceLetters", settings.autoSpaceLetters],
      ["AutoSpaceDigits", "switch.autoSpaceDigits", settings.autoSpaceDigits],
    ])}
    ${switchRow("AutoPairPunct","switch.autoPairPunct",settings.autoPairPunct,"help.autoPairPunct")}
    ${switchRow("DateTime","switch.dateTime",settings.dateTime,"help.dateTime")}
    ${switchRow("Calculator","switch.calculator",settings.calculator,"help.calculator")}
    ${switchRow("Toolbar","switch.toolbar",settings.toolbar,"help.toolbar")}
    ${switchRow("ClipboardHistory","switch.clipboardHistory",settings.clipboardHistory,"help.clipboardHistory")}
  </section>`;
}

function appearancePage() {
  return `${candidatePreview()}<section class="card"><h2>${icon("palette")}<span>${t("page.appearance.title")}</span></h2>
    ${selectRow("SettingsTheme", "field.theme", "", [["System","option.system"],["Light","option.light"],["Dark","option.dark"]], settings.settingsTheme)}
    ${selectRow("SettingsAccent", "field.accent", "", [["Green","accent.Green"],["Blue","accent.Blue"],["Purple","accent.Purple"],["Orange","accent.Orange"],["Pink","accent.Pink"]], settings.settingsAccent)}
  </section>`;
}

function updatePage() {
  return `<section class="card"><h2>${icon("update")}<span>${t("group.updates")}</span></h2>
    ${networkAllowed ? "" : `<p class="row-help offline-policy" role="status">${t("network.offlineNotice")}</p>`}
    ${switchRow("CheckUpdate", "switch.checkUpdate", settings.checkUpdate, "help.checkUpdate")}
    ${switchRow("BetaUpdates", "switch.betaUpdates", settings.betaUpdates, "help.betaUpdates")}
    ${settings.platform === "linux" ? `<div class="setting-row"><span class="row-copy"><span class="row-title">${t("update.manage")}</span><span class="row-help">${t("update.legacyHelp")}</span></span><span class="word-actions"><button type="button" id="open-legacy-update">${icon("open_in_new")}${t("update.open")}</button></span></div><p id="update-error" role="alert" hidden></p>` : ""}
  </section>`;
}

function emojiPage() {
  const shortcuts: Array<[string, string]> = [
    ["Super+period", "option.superPeriod"],
    ["Control+period", "option.controlPeriod"],
    ["Control+semicolon", "option.controlSemicolon"],
    ["Control+Shift+E", "option.controlShiftE"],
    ["", "option.noShortcut"],
  ];
  const values = shortcuts.some(([value]) => value === settings.emojiKey)
    ? shortcuts
    : [...shortcuts, [settings.emojiKey, settings.emojiKey] as [string, string]];
  return `<section class="card"><h2>${icon("emoji_emotions")}<span>${t("group.emoji")}</span></h2>
    ${switchRow("EmojiSuggest", "switch.emojiSuggest", settings.emojiSuggest, "help.emojiSuggest")}
    ${selectRow("EmojiKey", "field.emojiKey", "help.emojiKey", values, settings.emojiKey)}
  </section>`;
}

function voicePage() {
  const voiceKeys: Array<[string, string]> = [
    ["Alt_R", "option.altRight"], ["Control_R", "option.controlRight"], ["Menu", "option.menuKey"], ["F8", "F8"], ["F9", "F9"], ["F10", "F10"],
  ];
  if (settings.platform === "macos") voiceKeys.splice(2, 1);
  if (!voiceKeys.some(([key]) => key === settings.voiceKey)) voiceKeys.push([settings.voiceKey, settings.voiceKey]);
  const timeoutOptions: Array<[string, string]> = [
    ["1500", "option.timeout1500"], ["3000", "option.timeout3000"], ["5000", "option.timeout5000"],
    ["10000", "option.timeout10000"], ["30000", "option.timeout30000"], ["0", "option.timeoutNever"],
  ];
  if (!timeoutOptions.some(([value]) => Number(value) === settings.voiceSilenceTimeout)) {
    const amount = new Intl.NumberFormat(locale).format(settings.voiceSilenceTimeout);
    timeoutOptions.push([String(settings.voiceSilenceTimeout), `${amount} ${t("unit.milliseconds")}`]);
  }
  return `<section class="card"><h2>${icon("mic")}<span>${t("group.voice")}</span></h2>
    ${switchRow("Voice", "switch.voice", settings.voice, "help.voice")}
    ${selectRow("VoiceKey", "field.voiceKey", "help.voiceKey", voiceKeys, settings.voiceKey)}
    ${switchRow("VoiceCopy", "switch.voiceCopy", settings.voiceCopy, "help.voiceCopy")}
  </section>
  <section class="card"><h2>${icon("timer")}<span>${t("group.voiceBehavior")}</span></h2>
    ${selectRow("VoiceSilenceTimeout", "field.voiceSilenceTimeout", "help.voiceSilenceTimeout", timeoutOptions, String(settings.voiceSilenceTimeout))}
  </section>`;
}

function translatePage() {
  const names = new Intl.DisplayNames([locale], { type: "language" });
  const languages: Array<[string, string]> = ["en", "ja", "ko", "fr", "de", "es", "ru", "pt", "it", "vi", "th", "id", "ar"].map((code) => [code, names.of(code) ?? code]);
  return `<section class="card"><h2>${icon("translate")}<span>${t("page.translate.title")}</span></h2>
    ${networkAllowed ? "" : `<p class="row-help offline-policy" role="status">${t("network.offlineNotice")}</p>`}
    ${switchRow("Translate", "switch.translate", settings.translate)}
    ${selectRow("TranslateTarget", "field.translateTarget", "", languages, settings.translateTarget)}
    ${switchRow("TranslateFormal", "switch.translateFormal", settings.translateFormal)}
    ${switchRow("TranslateOneShot", "switch.translateOneShot", settings.translateOneShot, "help.translateOneShot")}
  </section>`;
}

function displayedWords() {
  if (settings.platform === "windows") return customWords;
  const query = customWords.length > 8 ? wordQuery.trim().toLowerCase() : "";
  const codeQuery = query.replaceAll(" ", "");
  const shown: CustomWord[] = [];
  for (let index = customWords.length - 1; index >= 0 && shown.length < 500; index--) {
    const entry = customWords[index];
    if (!query || entry.word.toLowerCase().includes(query)
        || entry.code.replaceAll(" ", "").includes(codeQuery)) shown.push(entry);
  }
  return shown;
}

function wordListMarkup() {
  return displayedWords().map(({code, word}) =>
    `<div class="word-item"><span class="word-item-copy"><span class="row-title">${escape(word.replaceAll("\\n", "↵"))}</span><span class="row-help">${escape(code)}</span></span><button type="button" class="icon-button" data-remove-word="${escape(word)}" aria-label="${t("action.delete")}">${icon("delete")}</button></div>`
  ).join("") || `<p class="empty-state">${t(customWords.length ? "status.noSearchMatches" : "status.noCustomWords")}</p>`;
}

function wordsPage() {
  return `<section class="card"><h2>${icon("playlist_add")}<span>${t("group.addWord")}</span></h2>
    <p class="card-intro">${t("help.customWords")}</p>
    <form class="word-form"><label><span>${t("field.word")}</span><input id="new-word" type="text" maxlength="512" autocomplete="off" value="${escape(newWordDraft)}"></label>
    <label><span>${t("field.wordCode")}</span><input id="new-code" type="text" maxlength="128" autocomplete="off" value="${escape(newCodeDraft)}"></label>
    <button id="add-word" type="submit">${icon("add")}<span>${t("action.add")}</span></button></form></section>
  <section class="card" data-setting="CustomWords" tabindex="-1"><div class="card-heading"><h2>${icon("menu_book")}<span id="word-count">${t("group.customWords")} (${customWords.length})</span></h2><div class="word-actions"><button type="button" id="import-words">${icon("file_upload")}<span>${t("action.import")}</span></button><button type="button" id="export-words">${icon("file_download")}<span>${t("action.export")}</span></button><input id="word-file" type="file" accept=".tsv,.txt,text/plain" hidden></div></div>
    <p id="word-import-status" class="word-import-status" role="status" aria-live="polite">${escape(wordImportMessage)}</p>
    <button type="button" id="undo-word-delete" class="status-retry" ${removedWords.length ? "" : "hidden"}>${t("action.undoDelete")}</button>
    ${settings.platform !== "windows" ? `<label class="word-search" ${customWords.length > 8 ? "" : "hidden"}>${icon("search")}<input id="word-search" type="search" value="${escape(wordQuery)}" placeholder="${t("field.searchWords")}" aria-label="${t("field.searchWords")}"></label>` : ""}
    <div class="word-list" id="word-list">${wordListMarkup()}</div>
    </section>`;
}

function statsPage() {
  const number = (value: number) => new Intl.NumberFormat(locale).format(value);
  const activeMinutes = Math.floor(statsReport.activeMs / 60_000);
  const validDays = statsReport.days.flatMap((day) => {
    const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day.date);
    if (!match) return [];
    const [, rawYear, rawMonth, rawDate] = match;
    const year = Number(rawYear);
    const month = Number(rawMonth);
    const date = Number(rawDate);
    const parsed = new Date(year, month - 1, date, 12);
    if (parsed.getFullYear() !== year || parsed.getMonth() !== month - 1 || parsed.getDate() !== date) return [];
    return [{ ...day, parsed }];
  });
  const maxChars = Math.max(1, ...validDays.map((day) => day.chars));
  const rows = validDays.map(({parsed, chars, activeMs}) => {
    const day = new Intl.DateTimeFormat(locale, { dateStyle: "medium" }).format(parsed);
    const minutes = Math.floor(activeMs / 60_000);
    const width = Math.round(chars / maxChars * 100);
    return `<div class="stats-day"><span>${escape(day)}</span><div class="stats-bar"><i style="width:${width}%"></i></div><strong>${number(chars)}</strong><span class="row-help">${t("label.activeMinutes").replace("{minutes}", number(minutes))}</span></div>`;
  }).join("");
  return `<section class="card"><h2>${icon("bar_chart")}<span>${t("group.typingStats")}</span></h2>
    ${switchRow("TypingStats", "switch.typingStats", statsReport.enabled, "help.typingStats")}
    <div class="stats-summary"><div><span>${t("field.totalCharacters")}</span><strong>${number(statsReport.totalChars)}</strong></div><div><span>${t("field.activeTime")}</span><strong>${t("format.minutes").replace("{minutes}", number(activeMinutes))}</strong></div></div>
    <p class="card-intro">${t("help.statsPrivacy")}</p>
    <button type="button" id="clear-stats" class="text-button" data-setting="ClearStats" ${statsReport.days.length ? "" : "disabled"}>${icon("delete")}<span>${t("action.clearStats")}</span></button>
  </section><section class="card"><h2>${icon("calendar_month")}<span>${t("group.dailyStats")}</span></h2>
    <div class="stats-days">${rows || `<p class="empty-state">${t("status.noStats")}</p>`}</div></section>`;
}

function render() {
  const oldScrollTop = root.querySelector<HTMLElement>(".content")?.scrollTop ?? 0;
  const oldActive = document.activeElement instanceof HTMLInputElement ? document.activeElement : null;
  const oldActiveId = oldActive?.id;
  const oldSelection = oldActive ? [oldActive.selectionStart, oldActive.selectionEnd] as const : null;
  text = messagesFor(locale);
  const isMac = settings.platform === "macos";
  const languageLabel = languageEntryLabel(locale);
  const pageKeys = {
    candidates: { title: "page.candidates.title", description: "page.candidates.description" },
    input: { title: "page.input.title", description: "page.input.description" },
    appearance: { title: "page.appearance.title", description: "page.appearance.description" },
    emoji: { title: "page.emoji.title", description: "page.emoji.description" },
    voice: { title: "page.voice.title", description: "page.voice.description" },
    translate: { title: "page.translate.title", description: "page.translate.description" },
    words: { title: "page.words.title", description: "page.words.description" },
    stats: { title: "page.stats.title", description: "page.stats.description" },
    update: { title: "group.updates", description: "page.update.description" },
  }[currentPage];
  document.documentElement.lang = canonicalTag(locale);
  root.innerHTML = `<div class="window">
    <header class="titlebar" data-tauri-drag-region>
      <div class="brand" data-tauri-drag-region><img src="/wowtype.png" alt=""><span>${t("app.name")}</span></div>
      <div class="title-actions" data-tauri-drag-region="false">
        <div class="compact-field language-field" title="${languageLabel}">${icon("language")}<span class="compact-label">${languageLabel}</span>${dropdown("locale", "", languageLabel, [["system",SYSTEM_DEFAULT_LABEL], ...localeChoices.map((tag) => [tag, languageOptionNames()[tag] ?? tag] as [string, string])], manualLanguage, true, manualLanguage === "system" ? `${SYSTEM_DEFAULT_LABEL} · ${languageOptionNames()[locale] ?? languageOptionNames()["en-US"]}` : undefined)}</div>
        ${isMac ? "" : `<div class="window-buttons"><button data-window="minimize" aria-label="${t("window.minimize")}" title="${t("window.minimize")}">${icon("remove")}</button><button data-window="maximize" aria-label="${t("window.maximize")}" title="${t("window.maximize")}">${icon("crop_square")}</button><button data-window="close" aria-label="${t("window.close")}" title="${t("window.close")}">${icon("close")}</button></div>`}
      </div>
    </header>
    <div class="shell">
      <aside class="sidebar"><div class="sidebar-caption">${t("nav.settings")}</div>
        <button class="nav-item ${currentPage === "candidates" ? "active" : ""}" data-page="candidates" title="${t("nav.candidates")}" aria-label="${t("nav.candidates")}" ${currentPage === "candidates" ? 'aria-current="page"' : ""}>${icon("tune")}<span>${t("nav.candidates")}</span></button>
        <button class="nav-item ${currentPage === "input" ? "active" : ""}" data-page="input" title="${t("nav.input")}" aria-label="${t("nav.input")}" ${currentPage === "input" ? 'aria-current="page"' : ""}>${icon("keyboard")}<span>${t("nav.input")}</span></button>
        <button class="nav-item ${currentPage === "appearance" ? "active" : ""}" data-page="appearance" title="${t("page.appearance.title")}" aria-label="${t("page.appearance.title")}" ${currentPage === "appearance" ? 'aria-current="page"' : ""}>${icon("palette")}<span>${t("page.appearance.title")}</span></button>
        <button class="nav-item ${currentPage === "emoji" ? "active" : ""}" data-page="emoji" title="${t("nav.emoji")}" aria-label="${t("nav.emoji")}" ${currentPage === "emoji" ? 'aria-current="page"' : ""}>${icon("emoji_emotions")}<span>${t("nav.emoji")}</span></button>
        <button class="nav-item ${currentPage === "voice" ? "active" : ""}" data-page="voice" title="${t("nav.voice")}" aria-label="${t("nav.voice")}" ${currentPage === "voice" ? 'aria-current="page"' : ""}>${icon("mic")}<span>${t("nav.voice")}</span></button>
        <button class="nav-item ${currentPage === "translate" ? "active" : ""}" data-page="translate" title="${t("page.translate.title")}" aria-label="${t("page.translate.title")}" ${currentPage === "translate" ? 'aria-current="page"' : ""}>${icon("translate")}<span>${t("page.translate.title")}</span></button>
        <button class="nav-item ${currentPage === "words" ? "active" : ""}" data-page="words" title="${t("nav.words")}" aria-label="${t("nav.words")}" ${currentPage === "words" ? 'aria-current="page"' : ""}>${icon("menu_book")}<span>${t("nav.words")}</span></button>
        <button class="nav-item ${currentPage === "stats" ? "active" : ""}" data-page="stats" title="${t("nav.stats")}" aria-label="${t("nav.stats")}" ${currentPage === "stats" ? 'aria-current="page"' : ""}>${icon("bar_chart")}<span>${t("nav.stats")}</span></button>
        <button class="nav-item ${currentPage === "update" ? "active" : ""}" data-page="update" title="${t("group.updates")}" aria-label="${t("group.updates")}" ${currentPage === "update" ? 'aria-current="page"' : ""}>${icon("update")}<span>${t("group.updates")}</span></button>
      </aside>
      <main class="content"><div class="global-search">${icon("search")}<input id="settings-search" type="search" value="${escape(searchQuery)}" placeholder="${t("search.placeholder")}" aria-label="${t("search.label")}" aria-controls="search-results" aria-expanded="${Boolean(searchQuery.trim())}"><kbd>${isMac ? "⌘ F" : "Ctrl F"}</kbd><div id="search-results" class="search-results" role="listbox" aria-label="${t("search.label")}" ${searchQuery.trim() ? "" : "hidden"}>${searchResultMarkup()}</div></div>
        <div class="page-heading"><div><h1>${t(pageKeys.title)}</h1><p>${t(pageKeys.description)}</p></div><span id="save-status" role="status" aria-live="polite"></span></div>
        ${currentPage === "candidates" ? candidatesPage() : currentPage === "input" ? inputPage() : currentPage === "appearance" ? appearancePage() : currentPage === "emoji" ? emojiPage() : currentPage === "voice" ? voicePage() : currentPage === "translate" ? translatePage() : currentPage === "words" ? wordsPage() : currentPage === "stats" ? statsPage() : updatePage()}
      </main>
    </div>
  </div>`;
  document.documentElement.dataset.theme = settings.settingsTheme.toLowerCase();
  document.documentElement.dataset.accent = settings.settingsAccent.toLowerCase();
  root.classList.toggle("mac-shell", isMac);
  mountResetControls();
  bind();
  applyNetworkPolicyLocks();
  const content = root.querySelector<HTMLElement>(".content");
  if (content) content.scrollTop = oldScrollTop;
  if (oldActiveId) {
    const replacement = root.querySelector<HTMLInputElement>(`#${CSS.escape(oldActiveId)}`);
    if (replacement?.disabled) replacement.closest<HTMLElement>(".setting-row")?.focus({ preventScroll: true });
    else replacement?.focus({ preventScroll: true });
    if (replacement && oldSelection?.[0] !== null && oldSelection?.[0] !== undefined) replacement.setSelectionRange(oldSelection[0], oldSelection[1] ?? oldSelection[0]);
  }
  void refreshMaximizeButton();
  renderStatus();
}

function applyNetworkPolicyLocks() {
  for (const key of networkSettingKeys) {
    const row = root.querySelector<HTMLElement>(`[data-setting="${key}"]`);
    if (!row) continue;
    const checkbox = row.querySelector<HTMLInputElement>('input[type="checkbox"]');
    const canTurnOff = !networkAllowed && checkbox?.checked === true;
    row.setAttribute("aria-disabled", String(!networkAllowed && !canTurnOff));
    row.querySelectorAll<HTMLInputElement | HTMLSelectElement | HTMLButtonElement>("input, select, button")
      .forEach((control) => {
        control.disabled = !networkAllowed && !(control === checkbox && canTurnOff);
      });
  }
  const legacyUpdate = root.querySelector<HTMLButtonElement>("#open-legacy-update");
  if (legacyUpdate) legacyUpdate.disabled = !networkAllowed;
}

function save(key: string, value: string, previousValue?: string) {
  if (!persistedValues.has(key) && previousValue !== undefined) persistedValues.set(key, previousValue);
  const version = (writeVersions.get(key) ?? 0) + 1;
  writeVersions.set(key, version);
  pending.add(key);
  saveMessage = "";
  renderStatus();
  const prior = writeQueues.get(key) ?? Promise.resolve(true);
  const operation = prior.then(async () => {
    try {
      await invoke("save_setting", { key, value });
      persistedValues.set(key, value);
      if (writeVersions.get(key) === version) {
        pending.delete(key);
        saveFailures.delete(key);
        if (!saveFailures.size) saveMessage = t("status.saved");
      }
      return true;
    } catch (error) {
      if (writeVersions.get(key) === version) {
        pending.delete(key);
        const lastSaved = persistedValues.get(key);
        if (lastSaved !== undefined) applySettingValue(key, lastSaved);
        const reason = error instanceof Error ? error.message : String(error || "");
        saveFailures.set(key, { value, reason });
        saveMessage = "";
        if (!networkAllowed && isNetworkSetting(key)) {
          syncNetworkSettingHint(key);
          applyNetworkPolicyLocks();
        }
      }
      return false;
    }
  });
  writeQueues.set(key, operation);
  void operation.then(() => {
    if (writeQueues.get(key) === operation) writeQueues.delete(key);
    renderStatus();
  });
  return operation;
}
function status(value: string) {
  if (saveFailures.size && value === t("status.saved")) return;
  saveMessage = value;
  renderStatus();
}

function wordImportStatus(value: string, version: number) {
  if (version !== wordImportVersion) return;
  wordImportMessage = value;
  if (value) wordImportFailureVersion += 1;
  const node = root.querySelector<HTMLElement>("#word-import-status");
  if (node) node.textContent = value;
}

function confirmAction(message: string): Promise<boolean> {
  const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const dialog = document.createElement("dialog");
  dialog.className = "confirm-dialog";
  document.body.append(dialog);
  dialog.innerHTML = `<form method="dialog"><p>${escape(message)}</p><div class="confirm-actions"><button value="cancel">${escape(t("action.cancel"))}</button><button class="confirm-primary" value="confirm">${escape(t("action.confirm"))}</button></div></form>`;
  return new Promise(resolve => {
    dialog!.addEventListener("close", () => {
      const confirmed = dialog!.returnValue === "confirm";
      dialog.remove();
      previous?.focus();
      resolve(confirmed);
    }, { once: true });
    dialog!.showModal();
    dialog!.querySelector<HTMLButtonElement>("button[value=cancel]")?.focus();
  });
}

function bind() {
  const search = root.querySelector<HTMLInputElement>("#settings-search")!;
    search.addEventListener("input", () => {
    searchQuery = search.value;
    const results = root.querySelector<HTMLElement>("#search-results")!;
    results.innerHTML = searchResultMarkup();
    results.hidden = !searchQuery.trim();
    search.setAttribute("aria-expanded", String(Boolean(searchQuery.trim())));
  });
  search.addEventListener("keydown", (event) => {
    if (event.key === "ArrowDown") {
      root.querySelector<HTMLButtonElement>(".search-result")?.focus();
      event.preventDefault();
    } else if (event.key === "Enter") {
      root.querySelector<HTMLButtonElement>(".search-result")?.click();
      event.preventDefault();
    } else if (event.key === "Escape") {
      searchQuery = "";
      search.value = "";
      root.querySelector<HTMLElement>("#search-results")!.hidden = true;
      search.setAttribute("aria-expanded", "false");
    }
  });
  root.querySelector<HTMLInputElement>("#preview-pinyin")?.addEventListener("input", (event) => {
    previewPinyin = (event.currentTarget as HTMLInputElement).value;
    refreshCandidatePreview();
  });
  root.querySelectorAll<HTMLButtonElement>("[data-page]").forEach((button) => button.addEventListener("click", () => {
    currentPage = button.dataset.page as SettingsPage;
    localStorage.setItem("wowtype.settings.page", currentPage);
    render();
  }));
  root.querySelector<HTMLButtonElement>("#open-legacy-update")?.addEventListener("click", async () => {
    const error = root.querySelector<HTMLElement>("#update-error")!;
    try {
      while (pending.size) await Promise.all([...writeQueues.values(), wordWriteQueue]);
      if (saveFailures.size) throw new Error(t("update.saveFailed"));
      await invoke("open_legacy_update");
      error.hidden = true;
    } catch (reason) {
      error.textContent = `${t("update.openFailed")} ${String(reason)}`;
      error.hidden = false;
    }
  });
  root.querySelectorAll<HTMLSelectElement>("select[data-key]").forEach((element) => element.addEventListener("change", () => {
    const key = element.dataset.key!;
    const previous = persistedValues.get(key) ?? currentConfigValue(key) ?? "";
    const property = selectProperties[key];
    if (key === "SettingsTheme") settings.settingsTheme = element.value;
    else if (key === "SettingsAccent") settings.settingsAccent = element.value;
    else if (key === "VoiceSilenceTimeout") settings.voiceSilenceTimeout = Number(element.value);
    else if (property) (settings as unknown as Record<string, unknown>)[property] = element.value;
    document.documentElement.dataset.theme = settings.settingsTheme.toLowerCase();
    document.documentElement.dataset.accent = settings.settingsAccent.toLowerCase();
    if (key === "InputScheme") render();
    if (key === "CandidateLayout") refreshCandidatePreview();
    void save(key, element.value, previous);
  }));
  root.querySelectorAll<HTMLButtonElement>("[data-record-shortcut]").forEach((button) => {
    const key = button.dataset.recordShortcut!;
    const label = button.getAttribute("aria-label") ?? "";
    const stop = () => {
      delete button.dataset.recording;
      button.textContent = t("shortcut.record");
      button.setAttribute("aria-label", label);
    };
    button.addEventListener("click", () => {
      button.dataset.recording = "true";
      button.textContent = t("shortcut.press");
      button.setAttribute("aria-label", t("shortcut.press"));
    });
    button.addEventListener("blur", stop);
    button.addEventListener("keydown", (event) => {
      if (!button.dataset.recording) return;
      if (event.key === "Tab" || (event.key === "Unidentified" && event.code === "Tab")) { stop(); return; }
      event.preventDefault();
      event.stopPropagation();
      if (event.key === "Escape") { stop(); return; }
      if (event.location === KeyboardEvent.DOM_KEY_LOCATION_NUMPAD || event.code.startsWith("Numpad")) {
        button.textContent = t("shortcut.noNumpad");
        button.setAttribute("aria-label", t("shortcut.noNumpad"));
        return;
      }
      const value = shortcutFromKey(event);
      if (!value || event.repeat) return;
      const previous = persistedValues.get(key) ?? currentConfigValue(key) ?? "";
      applySettingValue(key, value);
      stop();
      void save(key, value, previous);
    });
  });
  root.querySelectorAll<HTMLInputElement>('input[type="checkbox"][data-key]').forEach((element) => element.addEventListener("change", () => {
    const key = element.dataset.key!;
    const previous = persistedValues.get(key) ?? currentConfigValue(key) ?? "False";
    const property = booleanProperties[key];
    if (key.startsWith("Fuzzy") && key !== "Fuzzy") settings.fuzzyPairs[key] = element.checked;
    else if (property) (settings[property] as boolean) = element.checked;
    if (key === "Fuzzy") render();
    if (key === "TypingStats") { statsReport.enabled = element.checked; render(); }
    const networkSetting = isNetworkSetting(key);
    const nextValue = element.checked ? "True" : "False";
    if (networkSetting && !networkAllowed) {
      syncNetworkSettingHint(key);
      applyNetworkPolicyLocks();
    }
    void save(key, nextValue, previous);
  }));
  root.querySelectorAll<HTMLButtonElement>("[data-step]").forEach((element) => element.addEventListener("click", () => {
    const key = element.dataset.target!;
    const previous = persistedValues.get(key) ?? currentConfigValue(key) ?? "0";
    const property = key === "PageSize" ? "pageSize" : "fontSize";
    const next = Math.max(key === "PageSize" ? 3 : 10, Math.min(key === "PageSize" ? 9 : 40, settings[property] + Number(element.dataset.step)));
    settings[property] = next;
    const card = element.closest(".stepper")!;
    const input = card.querySelector<HTMLInputElement>("input[type=number]");
    if (input) input.value = String(next);
    card.querySelector<HTMLButtonElement>('[data-step="-1"]')!.disabled = next <= (key === "PageSize" ? 3 : 10);
    card.querySelector<HTMLButtonElement>('[data-step="1"]')!.disabled = next >= (key === "PageSize" ? 9 : 40);
    refreshCandidatePreview();
    void save(key, String(next), previous);
  }));
  root.querySelectorAll<HTMLInputElement>("input[data-number]").forEach((input) => input.addEventListener("change", () => {
    const key = input.dataset.number!;
    const min = Number(input.min);
    const max = Number(input.max);
    const raw = input.value === "" ? NaN : Number(input.value);
    if (!Number.isFinite(raw)) { syncSettingControl(key); return; }
    const next = Math.max(min, Math.min(max, Math.round(raw)));
    const previous = persistedValues.get(key) ?? currentConfigValue(key) ?? String(min);
    const property = key === "PageSize" ? "pageSize" : "fontSize";
    settings[property] = next;
    input.value = String(next);
    const stepper = input.closest<HTMLElement>(".stepper")!;
    stepper.querySelector<HTMLButtonElement>('[data-step="-1"]')!.disabled = next <= min;
    stepper.querySelector<HTMLButtonElement>('[data-step="1"]')!.disabled = next >= max;
    refreshCandidatePreview();
    void save(key, String(next), previous);
  }));
  root.querySelector<HTMLSelectElement>("#locale")!.addEventListener("change", (event) => {
    setLanguage((event.currentTarget as HTMLSelectElement).value);
  });
  root.querySelectorAll<HTMLButtonElement>("[data-window]").forEach((button) => button.addEventListener("click", () => {
    const win = getCurrentWindow();
    if (button.dataset.window === "minimize") void win.minimize();
    else if (button.dataset.window === "maximize") void win.toggleMaximize().then(refreshMaximizeButton);
    else void win.close();
  }));
  root.querySelector<HTMLInputElement>("#word-search")?.addEventListener("input", (event) => {
    wordQuery = (event.currentTarget as HTMLInputElement).value;
    refreshWordList();
  });
  root.querySelector<HTMLElement>("#word-list")?.addEventListener("click", (event) => {
    const word = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-remove-word]")?.dataset.removeWord;
    if (word === undefined) return;
    void persistCustomWords(() => {
      const removed = customWords.filter(entry => entry.word === word);
      if (!removed.length) return false;
      customWords = customWords.filter(entry => entry.word !== word);
      removedWords = settings.platform === "windows" ? [] : removed;
      return true;
    });
  });
  root.querySelector<HTMLButtonElement>("#undo-word-delete")?.addEventListener("click", () => {
    void persistCustomWords(() => {
      if (!removedWords.length) return false;
      const word = removedWords[0].word;
      if (customWords.some(entry => entry.word === word)) {
        removedWords = [];
        return false;
      }
      customWords = customWords.concat(removedWords);
      removedWords = [];
      return true;
    });
  });
  root.querySelector<HTMLInputElement>("#new-word")?.addEventListener("input", event => {
    newWordDraft = (event.currentTarget as HTMLInputElement).value;
    window.clearTimeout(wordCodeTimer);
    const word = newWordDraft.trim();
    if (!wordCodeEdited) {
      newCodeDraft = "";
      root.querySelector<HTMLInputElement>("#new-code")!.value = "";
      wordCodeTimer = window.setTimeout(() => void fillWordCode(word), 150);
    }
  });
  root.querySelector<HTMLInputElement>("#new-code")?.addEventListener("input", event => {
    newCodeDraft = (event.currentTarget as HTMLInputElement).value;
    wordCodeEdited = Boolean(newCodeDraft.trim());
    if (wordCodeEdited) window.clearTimeout(wordCodeTimer);
  });
  root.querySelector<HTMLFormElement>(".word-form")?.addEventListener("submit", async event => {
    event.preventDefault();
    const word = document.querySelector<HTMLInputElement>("#new-word")!.value.trim();
    window.clearTimeout(wordCodeTimer);
    if (!wordCodeEdited && !newCodeDraft.trim()) await fillWordCode(word);
    if (currentPage !== "words" || newWordDraft.trim() !== word) return;
    const code = newCodeDraft.trim();
    if (!word || !code || /[\t\r\n]/.test(word) || /[\t\r\n]/.test(code)) {
      status(t("status.wordRequired"));
      return;
    }
    newWordDraft = ""; newCodeDraft = "";
    wordCodeEdited = false;
    root.querySelector<HTMLInputElement>("#new-word")!.value = "";
    root.querySelector<HTMLInputElement>("#new-code")!.value = "";
    root.querySelector<HTMLInputElement>("#new-word")!.focus();
    void persistCustomWords(() => {
      customWords = customWords.filter((entry) => entry.word !== word);
      customWords.push({ code, word });
      return true;
    });
  });
  root.querySelector<HTMLButtonElement>("#clear-stats")?.addEventListener("click", async () => {
    if (!await confirmAction(t("confirm.clearStats"))) return;
    try {
      await invoke("clear_stats");
      statsReport = await invoke<StatsReport>("load_stats");
      status(t("status.statsCleared"));
      render();
    } catch {
      status(t("status.statsClearFailed"));
    }
  });
  root.querySelector<HTMLButtonElement>("#import-words")?.addEventListener("click", () => {
    root.querySelector<HTMLInputElement>("#word-file")?.click();
  });
  root.querySelector<HTMLInputElement>("#word-file")?.addEventListener("change", async (event) => {
    const input = event.currentTarget as HTMLInputElement;
    const version = ++wordImportVersion;
    const file = input.files?.[0];
    if (!file) return;
    wordImportsInFlight += 1;
    wordImportStatus("", version);
    const versionOperation = ++wordOperationVersion;
    pending.add("CustomWords");
    renderStatus();
    const operation = wordWriteQueue.then(async () => {
      try {
        if (file.size > MAX_CUSTOM_WORD_IMPORT_BYTES && !await isCustomWordBackup(file)) {
          wordImportStatus(t("status.importTooLarge"), version);
          return;
        }
        const contents = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
        const importedWords = await invoke<CustomWord[]>("import_custom_words", {
          words: customWords,
          contents: contents.replace(/^\uFEFF/, ""),
        });
        customWords = importedWords;
        await saveCustomWordsNow();
      } catch (error) {
        const message = String(error || "");
        if (message.startsWith("frequency-too-long:")) {
          wordImportStatus(t("status.importFrequencyTooLong").replace("{line}", message.slice("frequency-too-long:".length)), version);
        } else if (message.includes("word-limit") || message.includes("too large")) {
          wordImportStatus(t("status.importWordLimit"), version);
        } else if (message.includes("empty-import")) {
          wordImportStatus(t("status.importEmpty"), version);
        } else {
          wordImportStatus(t("status.importFailed"), version);
        }
      } finally {
        if (version === wordImportVersion) input.value = "";
        wordImportsInFlight -= 1;
        if (versionOperation === wordOperationVersion) pending.delete("CustomWords");
        renderStatus();
      }
    });
    wordWriteQueue = operation;
    await operation;
  });
  root.querySelector<HTMLButtonElement>("#export-words")?.addEventListener("click", () => {
    const contents = [CUSTOM_WORD_BACKUP_HEADER, ...customWords.map(({code, word, frequency, extra_columns}) => {
      const fields = [code, word];
      if (frequency != null || extra_columns != null) fields.push(frequency ?? "");
      if (extra_columns != null) fields.push(extra_columns);
      return fields.join("\t");
    })].join("\n") + "\n";
    const url = URL.createObjectURL(new Blob([contents], { type: "text/tab-separated-values;charset=utf-8" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = "wowtype-custom-words.tsv";
    link.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  });
}

async function isCustomWordBackup(file: Blob): Promise<boolean> {
  // 最长前缀包含 UTF-8 BOM 和 CRLF，两者都在 Rust 导入器接受的格式内。
  const bytes = await file.slice(0, CUSTOM_WORD_BACKUP_HEADER.length + 5).arrayBuffer();
  const firstLine = new TextDecoder().decode(bytes).split(/\r?\n/, 1)[0];
  return firstLine === CUSTOM_WORD_BACKUP_HEADER;
}

async function fillWordCode(word: string) {
  const guess = word ? await invoke<string | null>("guess_custom_word_code", { word }).catch(() => null) : null;
  if (wordCodeEdited || newWordDraft.trim() !== word) return;
  newCodeDraft = guess ?? "";
  const input = root.querySelector<HTMLInputElement>("#new-code");
  if (input) input.value = newCodeDraft;
}

function refreshWordList() {
  if (currentPage !== "words") return;
  const list = root.querySelector<HTMLElement>("#word-list");
  if (!list) return;
  const count = root.querySelector<HTMLElement>("#word-count");
  if (count) count.textContent = `${t("group.customWords")} (${customWords.length})`;
  list.innerHTML = wordListMarkup();
  const search = root.querySelector<HTMLElement>(".word-search");
  if (search) search.hidden = customWords.length <= 8;
  const undo = root.querySelector<HTMLButtonElement>("#undo-word-delete");
  if (undo) undo.hidden = !removedWords.length;
}

function persistCustomWords(update?: () => boolean | void) {
  const versionOperation = ++wordOperationVersion;
  pending.add("CustomWords");
  renderStatus();
  const operation = wordWriteQueue.then(async () => {
    const changed = update?.();
    if (changed !== false) await saveCustomWordsNow();
    else refreshWordList();
    if (versionOperation === wordOperationVersion) pending.delete("CustomWords");
    renderStatus();
  });
  wordWriteQueue = operation;
  return operation;
}

async function saveCustomWordsNow() {
  const snapshot = structuredClone(customWords);
  refreshWordList();
  try {
    await invoke("save_custom_words", { words: snapshot });
    saveFailures.delete("CustomWords");
    saveMessage = t("status.saved");
  } catch (error) {
    saveFailures.set("CustomWords", { value: "", reason: error instanceof Error ? error.message : String(error || "") });
    saveMessage = "";
  }
  renderStatus();
}

async function start() {
  try {
    const [settingsResult, wordsResult, statsResult, policyResult, defaultsResult] = await Promise.allSettled([
      invoke<Settings>("load_settings"),
      invoke<CustomWord[]>("load_custom_words"),
      invoke<StatsReport>("load_stats"),
      invoke<{ networkAllowed: boolean }>("network_policy"),
      invoke<Settings>("default_settings"),
    ]);
    networkAllowed = policyResult.status === "fulfilled" && policyResult.value.networkAllowed;
    if (defaultsResult.status === "fulfilled") defaults = defaultsResult.value;
    if (settingsResult.status === "fulfilled") settings = settingsResult.value;
    else if (defaults) settings = structuredClone(defaults);
    else throw settingsResult.reason;
    if (wordsResult.status === "fulfilled") customWords = wordsResult.value;
    if (statsResult.status === "fulfilled") statsReport = statsResult.value;
    rememberLoadedValues();
    const savedPage = localStorage.getItem("wowtype.settings.page") as SettingsPage | null;
    if (savedPage && ["candidates", "input", "appearance", "emoji", "voice", "translate", "words", "stats", "update"].includes(savedPage)) currentPage = savedPage;
    installCloseGuard();
    render();
  } catch {
    root.innerHTML = `<main class="startup-error"><h1>${t("status.loadFailedTitle")}</h1><p>${t("status.loadFailed")}</p></main>`;
  }
}

function installCloseGuard() {
  void getCurrentWindow().onCloseRequested((event) => {
    if (allowWindowClose || (pending.size === 0 && wordImportsInFlight === 0 && saveFailures.size === 0)) return;
    event.preventDefault();
    if (closeGuardBusy) return;
    closeGuardBusy = true;
    const importFailuresAtClose = wordImportFailureVersion;
    const drain = async () => {
      while (pending.size || wordImportsInFlight > 0) {
        await Promise.all([...writeQueues.values(), wordWriteQueue]);
      }
      if (wordImportFailureVersion > importFailuresAtClose && wordImportMessage &&
          !(await confirmAction(t("confirm.closeAfterImportError")))) {
        closeGuardBusy = false;
        return;
      }
      if (saveFailures.size && !(await confirmAction(t("status.discardFailed")))) {
        closeGuardBusy = false;
        return;
      }
      closeGuardBusy = false;
      if (pending.size === 0 && wordImportsInFlight === 0) {
        allowWindowClose = true;
        await getCurrentWindow().close();
      }
    };
    void drain();
  });
}
void start();
