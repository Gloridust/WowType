import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { canonicalTag, languageEntryLabel, languageOptionNames, messagesFor, systemLocale } from "./locale";
import configSpec from "../../spec/config.json";
import { formatShortcut } from "./key-display";
import { 输入法按键 } from "./input-method";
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
type CustomWord = { code: string; word: string };
type CustomWordEdit =
  | { kind: "add"; word: string; code: string }
  | { kind: "delete"; word: string; expectedRevision?: string }
  | { kind: "restore"; word: string; lines: string[] };
type CustomWordsSnapshot = { rows: CustomWord[]; revision: string | null };
type CustomWordEditResult = CustomWordsSnapshot & { removed: string[]; sourceRevision: string | null };
type DictionarySource = {
  kind: "rimeIce" | "wanxiang" | "demo" | "unknown"; version?: string; homepage?: string;
  author?: string; license?: string; licenseText?: string;
};
type UpdateCheck = { installed: string; latest: string; prerelease: boolean; newer: boolean; canInstall: boolean; notes: string };
type UpdateState = { kind: "idle" | "checking" | "error" } | { kind: "checked"; result: UpdateCheck };
type StatsReport = { enabled: boolean; days: Array<{date:string;chars:number;activeMs:number}>; totalChars:number; activeMs:number };
type SettingsPage = "general" | "candidates" | "input" | "appearance" | "shortcuts" | "tools" | "words" | "personalData" | "update";

const root = document.querySelector<HTMLElement>("#app")!;
let 组字输入框: EventTarget | null = null;
let 组字后刷新 = false;
let 候选确认按键 = false;
let 待清理词条草稿: (() => boolean) | undefined;

function 输入法处理(event: KeyboardEvent) {
  return (组字输入框 !== null && event.target === 组字输入框) || 输入法按键(event);
}

function 清理已保存词条草稿() {
  if (组字输入框 instanceof HTMLInputElement && 组字输入框.form?.matches(".word-form")) return false;
  const 清理 = 待清理词条草稿;
  待清理词条草稿 = undefined;
  return 清理?.() ?? false;
}

document.addEventListener("compositionstart", event => {
  组字输入框 = event.target;
}, true);

function 结束组字(event: Event) {
  if (event.target !== 组字输入框) return;
  组字输入框 = null;
  const 需要刷新 = 组字后刷新;
  组字后刷新 = false;
  if (!需要刷新 && !待清理词条草稿) return;
  // 等浏览器处理最终的输入值及选区，再清理草稿或刷新设置。
  requestAnimationFrame(() => {
    清理已保存词条草稿();
    if (需要刷新) render();
  });
}
document.addEventListener("compositionend", 结束组字, true);
document.addEventListener("focusout", event => {
  候选确认按键 = false;
  结束组字(event);
}, true);
document.addEventListener("keydown", event => {
  if (event.key === "Enter" || event.code === "Enter" || event.code === "NumpadEnter") {
    if (!event.repeat || 输入法处理(event)) 候选确认按键 = 输入法处理(event);
  }
}, true);
document.addEventListener("keyup", event => {
  if (event.key === "Enter" || event.code === "Enter" || event.code === "NumpadEnter") 候选确认按键 = false;
}, true);
document.addEventListener("pointerdown", () => { 候选确认按键 = false; }, true);
// 快捷键录入和确认对话框挂在设置根节点之外，同样拦截候选确认触发的提交。
document.addEventListener("submit", event => {
  if (组字输入框 !== null || 候选确认按键) {
    event.preventDefault();
    event.stopPropagation();
  }
}, true);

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
let currentPage: SettingsPage = "general";
const pageOffsets = new Map<SettingsPage, number>();
let advancedInputOpen = false;
let navigationOpen = false;
let locatedSetting: string | undefined;
let customWords: CustomWord[] = [];
let customWordsRevision: string | null = null;
let dictionarySources: DictionarySource[] | undefined;
let wordEditMessage = "";
let wordImportMessage = "";
let wordExportMessage = "";
let wordExportFailureVersion = 0;
let wordImportVersion = 0;
let wordImportFailureVersion = 0;
let installedVersion: string | undefined;
let updateState: UpdateState = { kind: "idle" };
let updateInstallerOpening = false;
let updateInstallerError = "";
let statsReport: StatsReport = { enabled: false, days: [], totalChars: 0, activeMs: 0 };
let searchQuery = "";
let wordQuery = "";
let windowsWordSelection = -1;
let windowsWordScroll = 0;
let windowsWordScrollOrigin = 0;
const windowsWordRowHeight = 46;
const windowsWordMaxScrollHeight = 16_000_000;
let newWordDraft = "";
let newCodeDraft = "";
let removedWord: { word: string; lines: string[] } | undefined;
let wordWriteQueue: Promise<void> = Promise.resolve();
let wordExportJob: Promise<void> | undefined;
let wordEditorOpened = false;
let wordEditorRefreshing = false;
let wordImportsInFlight = 0;
let wordOperationVersion = 0;
let saveMessage = "";
let retryWordEdit: (() => Promise<void>) | undefined;
const saveFailures = new Map<string, { value: string; reason: string }>();
const shortcutResetKey = "ShortcutReset";
type SettingChange = { key: string; value: string; previous?: string };
let retryShortcutReset: SettingChange[] | undefined;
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
  { target: "locale", label: "field.language", help: "", page: "general" },
  { target: "SettingsTheme", label: "field.theme", help: "", page: "appearance" },
  { target: "SettingsAccent", label: "field.accent", help: "", page: "appearance" },
  { target: "CheckUpdate", label: "switch.checkUpdate", help: "help.checkUpdate", page: "update" },
  { target: "BetaUpdates", label: "switch.betaUpdates", help: "help.betaUpdates", page: "update" },
  { target: "CandidateLayout", label: "field.layout", help: "", page: "candidates" },
  { target: "PageSize", label: "field.pageSize", help: "", page: "candidates" },
  { target: "CandidateFontSize", label: "field.fontSize", help: "help.fontSize", page: "candidates" },
  { target: "ArrowKeys", label: "field.arrowKeys", help: "help.arrowKeys", page: "candidates" },
  { target: "group.pageKeys", label: "group.pageKeys", help: "", page: "candidates" },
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
  { target: "ShiftToggle", label: "field.shiftToggle", help: "help.shiftToggle", page: "shortcuts" },
  { target: "ToggleKey", label: "field.toggleKey", help: "help.toggleKey", page: "shortcuts" },
  { target: "TranslateModeKey", label: "field.translateModeKey", help: "help.translateModeKey", page: "shortcuts" },
  { target: "InitialMode", label: "field.initialMode", help: "", page: "general" },
  { target: "WindowMode", label: "field.windowMode", help: "help.windowMode", page: "general" },
  { target: "Traditional", label: "field.outputScript", help: "help.outputScript", page: "input" },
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
  { target: "Toolbar", label: "switch.toolbar", help: "help.toolbar", page: "general" },
  { target: "ClipboardHistory", label: "switch.clipboardHistory", help: "help.clipboardHistory", page: "personalData" },
  { target: "EmojiSuggest", label: "switch.emojiSuggest", help: "help.emojiSuggest", page: "input" },
  { target: "EmojiKey", label: "field.emojiKey", help: "help.emojiKey", page: "shortcuts" },
  { target: "Voice", label: "switch.voice", help: "help.voice", page: "tools" },
  { target: "VoiceKey", label: "field.voiceKey", help: "help.voiceKey", page: "shortcuts" },
  { target: "VoiceCopy", label: "switch.voiceCopy", help: "help.voiceCopy", page: "tools" },
  { target: "VoiceSilenceTimeout", label: "field.voiceSilenceTimeout", help: "help.voiceSilenceTimeout", page: "tools" },
  { target: "Translate", label: "switch.translate", help: "", page: "tools" },
  { target: "TranslateTarget", label: "field.translateTarget", help: "help.translateTarget", page: "tools" },
  { target: "TranslateFormal", label: "switch.translateFormal", help: "", page: "tools" },
  { target: "TranslateOneShot", label: "switch.translateOneShot", help: "help.translateOneShot", page: "tools" },
  { target: "CustomWords", label: "group.customWords", help: "help.customWords", page: "words" },
  { target: "DictionarySources", label: "dictionary.sources", help: "", page: "words" },
  { target: "TypingStats", label: "switch.typingStats", help: "help.statsPrivacy", page: "personalData" },
  { target: "ClearStats", label: "action.clearStats", help: "help.statsPrivacy", page: "personalData" },
  { target: "group.fuzzyPairs", label: "group.fuzzyPairs", help: "", page: "input" },
  { target: "group.autoSpaceTypes", label: "group.autoSpaceTypes", help: "", page: "input" },
  { target: "ManualUpdate", label: "update.check", help: "update.installed", page: "update" },
];

root.addEventListener("click", (event) => {
  const target = event.target as HTMLElement;
  const trigger = target.closest<HTMLButtonElement>(".select-trigger");
  if (trigger) {
    if (trigger.getAttribute("aria-disabled") === "true") {
      event.preventDefault();
      return;
    }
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
    const triggerButton = wrapper.querySelector<HTMLButtonElement>(".select-trigger")!;
    wrapper.classList.remove("open");
    triggerButton.setAttribute("aria-expanded", "false");
    triggerButton.focus();
    event.preventDefault();
    if (triggerButton.getAttribute("aria-disabled") === "true") return;
    if (option.hasAttribute("data-custom-shortcut")) {
      recordShortcut(select.dataset.key!, triggerButton);
      return;
    }
    const nextValue = option.dataset.value!;
    const key = select.dataset.key;
    if (select.value === nextValue) {
      if (key && Object.hasOwn(shortcutSettingLabels, key)) {
        cancelShortcutRetry(key);
      }
      return;
    }
    if (key && Object.hasOwn(shortcutSettingLabels, key) && shortcutBinding(select.value) !== shortcutBinding(nextValue)) {
      const usedBy = shortcutConflict(key, nextValue);
      if (usedBy) {
        status(t("shortcut.conflict").replace("{setting}", usedBy));
        return;
      }
    }
    select.value = nextValue;
    wrapper.querySelectorAll<HTMLButtonElement>(".select-option").forEach((item) => item.setAttribute("aria-selected", String(item === option)));
    updateSelectLabel(triggerButton, option.textContent ?? "", option.getAttribute("aria-label") ?? undefined);
    select.dispatchEvent(new Event("change", { bubbles: true }));
    return;
  }
  const searchResult = target.closest<HTMLButtonElement>(".search-result");
  if (searchResult) {
    const setting = searchResult.dataset.searchTarget!;
    navigate(searchResult.dataset.searchPage as SettingsPage, setting);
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
  if (event.defaultPrevented || 输入法处理(event)) return;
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
  if (event.defaultPrevented || 输入法处理(event)) return;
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

window.addEventListener("resize", () => {
  void refreshMaximizeButton();
  const list = root.querySelector<HTMLElement>(".windows-word-list");
  if (list) {
    scrollWindowsWordList(list, windowsWordScroll);
    paintWindowsWordList(list);
  }
});
root.addEventListener("dblclick", (event) => {
  const target = event.target as HTMLElement;
  if (settings?.platform === "macos" || !target.closest("[data-tauri-drag-region]") || target.closest(".title-actions")) return;
  void getCurrentWindow().toggleMaximize();
});

function t(key: string, accessible = false): string {
  return (text[key] ?? key).replace(/\{key:([^}]+)\}/g, (_match, value: string) => shortcutDisplay(value, accessible));
}
function platformActionLabel(key: string): string {
  return (settings.platform === "windows" ? text[`${key}.windows`] : undefined) ?? t(key);
}
type MaterialSymbol =
  | "add" | "ads_click" | "close" | "close_fullscreen" | "content_copy" | "crop_square"
  | "delete" | "expand_more" | "extension" | "file_download" | "file_upload" | "folder"
  | "keyboard" | "keyboard_command_key" | "menu" | "menu_book" | "open_in_new" | "palette"
  | "playlist_add" | "refresh" | "remove" | "restart_alt" | "search" | "settings"
  | "tune" | "update" | "view_agenda";

function icon(name: MaterialSymbol): string {
  return `<span class="icon" aria-hidden="true">${name}</span>`;
}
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
  if (key === "BetaUpdates" && updateState.kind !== "checking") {
    updateState = { kind: "idle" };
    refreshUpdatePage();
  }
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
  root.querySelectorAll<HTMLInputElement>(`input[data-segment-key="${CSS.escape(key)}"]`)
    .forEach(option => { option.checked = option.value === value; });
  const select = root.querySelector<HTMLSelectElement>(`select[data-key="${CSS.escape(key)}"]`)
    ?? (key === "SettingsTheme" ? root.querySelector<HTMLSelectElement>("#theme") : key === "SettingsAccent" ? root.querySelector<HTMLSelectElement>("#accent") : null);
  if (select) {
    const wrapper = select.closest<HTMLElement>(".select-control");
    const isShortcut = Object.hasOwn(shortcutSettingLabels, key);
    const selectedValue = isShortcut ? matchingShortcutPreset([...select.options].map(option => option.value), value) : value;
    let selectedOption = wrapper?.querySelector<HTMLButtonElement>(`.select-option[data-value="${CSS.escape(selectedValue)}"]`);
    if (!selectedOption && wrapper && isShortcut) {
      select.add(new Option(value, value));
      selectedOption = document.createElement("button");
      selectedOption.type = "button";
      selectedOption.className = "select-option";
      selectedOption.setAttribute("role", "option");
      selectedOption.dataset.value = value;
      selectedOption.textContent = shortcutDisplay(value);
      selectedOption.setAttribute("aria-label", shortcutDisplay(value, true));
      const custom = wrapper.querySelector("[data-custom-shortcut]");
      if (custom) custom.before(selectedOption);
      else wrapper.querySelector(".select-menu")?.append(selectedOption);
    }
    select.value = selectedValue;
    const trigger = wrapper?.querySelector<HTMLButtonElement>(".select-trigger");
    if (trigger && selectedOption) {
      updateSelectLabel(trigger, selectedOption.textContent ?? "", selectedOption.getAttribute("aria-label") ?? undefined);
      wrapper!.querySelectorAll<HTMLButtonElement>(".select-option").forEach((item) => item.setAttribute("aria-selected", String(item === selectedOption)));
    }
  }
  const stepper = root.querySelector<HTMLElement>(`.stepper [data-target="${CSS.escape(key)}"]`)?.closest<HTMLElement>(".stepper");
  if (stepper) {
    const number = Number(value);
    const input = stepper.querySelector<HTMLInputElement>("[data-number]");
    if (input) {
      input.value = String(number / numberPresentation(key).scale);
      if (input.getAttribute("role") === "spinbutton") input.setAttribute("aria-valuenow", input.value);
    }
    const { min, max } = numberBounds(key);
    stepper.querySelector<HTMLButtonElement>('[data-step^="-"]')!.disabled = number <= min;
    stepper.querySelector<HTMLButtonElement>('[data-step]:not([data-step^="-"])')!.disabled = number >= max;
  }
  if (["CandidateLayout", "PageSize", "CandidateFontSize"].includes(key)) {
    const preview = root.querySelector<HTMLElement>(".candidate-layout-preview");
    if (preview) preview.innerHTML = candidatePreview();
  }
}

function focusRetrySetting(key: string) {
  const row = root.querySelector<HTMLElement>(`[data-setting="${CSS.escape(key)}"]`);
  row?.focus({ preventScroll: true });
  if (!row || document.activeElement !== row) {
    root.querySelector<HTMLElement>("#save-status")?.focus({ preventScroll: true });
  }
}

function retryableWordImportError(reason?: string) {
  return reason === "custom-word-import-write" || reason === "custom-word-import-conflict";
}

function renderStatus() {
  refreshResetControls();
  const savingShortcuts = String(shortcutSavePending());
  for (const key of Object.keys(shortcutSettingLabels)) {
    root.querySelector(`[data-setting="${key}"] .select-trigger`)?.setAttribute("aria-disabled", savingShortcuts);
  }
  const wordEditingUnavailable = pending.has("CustomWords") || Boolean(retryWordEdit);
  root.querySelectorAll<HTMLButtonElement>("#add-word, #import-words, #undo-word-delete, [data-remove-word]")
    .forEach(button => { button.disabled = wordEditingUnavailable; });
  const cancelImport = root.querySelector<HTMLButtonElement>("#cancel-word-import");
  if (cancelImport) {
    cancelImport.hidden = pending.has("CustomWords") ||
      !retryableWordImportError(saveFailures.get("CustomWords")?.reason);
  }
  updateWindowsWordAction();
  const exportButton = root.querySelector<HTMLButtonElement>("#export-words");
  if (exportButton) exportButton.disabled = Boolean(wordExportJob) || pending.has("CustomWords");
  const node = root.querySelector<HTMLElement>("#save-status");
  if (!node) return;
  const previousRetry = node.querySelector<HTMLButtonElement>(".status-retry");
  const focusedKey = previousRetry === document.activeElement ? previousRetry?.dataset.retryKey : undefined;
  node.replaceChildren();
  node.dataset.state = saveFailures.size ? "error" : pending.size ? "saving" : saveMessage ? "saved" : "idle";
  node.textContent = saveFailures.size
    ? t(saveFailures.size === 1 && saveFailures.has("CustomWords") ? "status.wordSaveFailed" : "status.saveFailed")
    : pending.size ? t("status.saving") : saveMessage;
  if (saveFailures.size) {
    let blockedShortcut: string | undefined;
    const [retryableFailure] = [...saveFailures.entries()].filter(([key, { value }]) => {
      if (key === "CustomWords") return Boolean(retryWordEdit) && !pending.has(key);
      if (key === shortcutResetKey || Object.hasOwn(shortcutSettingLabels, key)) {
        if (shortcutSavePending()) return false;
        const usedBy = shortcutConflict(key, value);
        const conflict = key === shortcutResetKey
          ? (retryShortcutReset && shortcutResetConflict(retryShortcutReset))
          : usedBy && t("shortcut.conflict").replace("{setting}", usedBy);
        if (conflict) blockedShortcut ??= conflict;
        return !conflict;
      }
      return !pending.has(key) && !writeQueues.has(key);
    });
    if (saveMessage) node.append(" ", saveMessage);
    if (blockedShortcut && blockedShortcut !== saveMessage) node.append(" ", blockedShortcut);
    const retry = document.createElement("button");
    retry.className = "status-retry";
    retry.type = "button";
    retry.textContent = t("action.retry");
    retry.disabled = !retryableFailure;
    if (retryableFailure) {
      const [key, { value }] = retryableFailure;
      retry.dataset.retryKey = key;
      retry.addEventListener("click", () => {
        const hadFocus = document.activeElement === retry;
        if (key === "CustomWords") {
          if (retryWordEdit && !pending.has(key)) void queueWordOperation(retryWordEdit);
        } else if (key === shortcutResetKey) {
          if (retryShortcutReset) void saveShortcutReset(retryShortcutReset);
        } else {
          applySettingValue(key, value);
          if (!networkAllowed && isNetworkSetting(key)) {
            syncNetworkSettingHint(key);
            applyNetworkPolicyLocks();
          }
          void save(key, value);
        }
        if (hadFocus) focusRetrySetting(key);
      });
    }
    node.append(" ", retry);
    if (focusedKey && focusedKey === retry.dataset.retryKey) {
      retry.focus({ preventScroll: true });
      return;
    }
  }
  if (focusedKey) focusRetrySetting(focusedKey);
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
    const keys = button.dataset.resetKeys!.split(" ");
    const changes = keys.filter(key => resetValue(key) !== undefined);
    button.disabled = !changes.length || (shortcutSavePending() && changes.some(key => Object.hasOwn(shortcutSettingLabels, key)));
  });
}

function addResetControl(anchor: HTMLElement, label: string, keys: string[], pageReset = false) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "setting-reset";
  button.dataset.resetKeys = keys.join(" ");
  button.title = `${t("action.restoreDefault")} · ${label}`;
  button.setAttribute("aria-label", button.title);
  button.innerHTML = icon("restart_alt");
  if (pageReset) {
    button.classList.add("page-reset");
    button.append(document.createTextNode(t("action.resetPage")));
  }
  button.addEventListener("click", async () => {
    const page = currentPage;
    if (pageReset && (!await confirmAction(t("confirm.resetPage").replace("{page}", label)) || page !== currentPage)) return;
    const changes = keys.flatMap(key => {
      const value = resetValue(key);
      return value === undefined ? [] : [{key, value, previous: key === "locale" ? manualLanguage : currentConfigValue(key)}];
    });
    const shortcuts = changes.filter(({key}) => Object.hasOwn(shortcutSettingLabels, key));
    if (shortcuts.length && shortcutSavePending()) return;
    const conflict = shortcutResetConflict(shortcuts);
    if (conflict) { status(conflict); return; }
    for (const {key, value, previous} of changes) {
      if (shortcuts.length > 1 && Object.hasOwn(shortcutSettingLabels, key)) continue;
      if (key === "locale") {
        setLanguage(value);
        continue;
      }
      if (Object.hasOwn(shortcutSettingLabels, key)) supersedeShortcutReset(key);
      applySettingValue(key, value);
      if (isNetworkSetting(key)) {
        syncNetworkSettingHint(key);
        applyNetworkPolicyLocks();
      }
      void save(key, value, previous);
    }
    if (shortcuts.length > 1) await saveShortcutReset(shortcuts);
    if (button.disabled && anchor.isConnected && (document.activeElement === button || document.activeElement === document.body)) {
      anchor.querySelector<HTMLElement>("input, .select-trigger")?.focus({ preventScroll: true });
    }
  });
  anchor.after(button);
}

function mountResetControls() {
  const pageKeys: string[] = [];
  root.querySelectorAll<HTMLElement>(".content [data-setting]").forEach(row => {
    const key = row.dataset.setting!;
    if (key !== "locale" && (!defaults || currentConfigValue(key, defaults) === undefined)) return;
    const label = (row.querySelector(".row-title") ?? (row.matches(".checkbox-option") ? row.querySelector("span") : null))?.textContent;
    if (!label) return;
    const wrapper = document.createElement("div");
    wrapper.className = row.classList.contains("checkbox-option") ? "reset-row reset-option" : "reset-row";
    row.before(wrapper);
    wrapper.append(row);
    addResetControl(row, label, [key]);
    pageKeys.push(key);
  });
  root.querySelectorAll<HTMLElement>(".checkbox-group").forEach(group => {
    const legend = group.querySelector<HTMLElement>("legend");
    const title = legend?.firstElementChild;
    if (title instanceof HTMLElement) {
      addResetControl(title, title.textContent ?? "", [...group.querySelectorAll<HTMLElement>("[data-key]")].map(item => item.dataset.key!));
    }
  });
  const heading = root.querySelector<HTMLElement>(".page-heading-copy");
  if (heading && pageKeys.length) addResetControl(heading, t(pageTitleKeys[currentPage]), pageKeys, true);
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

function updateSelectLabel(trigger: HTMLButtonElement, label: string, accessibleLabel = label) {
  trigger.querySelector<HTMLElement>(".select-value")!.textContent = label;
  trigger.title = label;
  trigger.querySelector<HTMLElement>(".select-accessible-value")!.textContent = accessibleLabel;
}

function dropdown(id: string, key: string, label: string, values: Array<[string, string]>, selected: string, compact = false, displayValue?: string, customShortcut = false) {
  const selectedLabel = values.find(([value]) => value === selected)?.[1] ?? selected;
  const rawLabel = displayValue ?? selectedLabel;
  const valueLabel = escape(t(rawLabel));
  const spokenValue = escape(t(rawLabel, true));
  const valueId = `${id || key}-selected-value`;
  return `<span class="select-control ${compact ? "compact-select" : ""}">
    <select ${id ? `id="${id}"` : ""} ${key ? `data-key="${key}"` : ""} tabindex="-1" aria-hidden="true">${options(values, selected)}</select>
    <button type="button" class="select-trigger" aria-label="${escape(t(label, true))}" aria-describedby="${valueId}" aria-haspopup="listbox" aria-expanded="false" title="${valueLabel}"><span class="select-value" aria-hidden="true">${valueLabel}</span><span id="${valueId}" class="select-accessible-value visually-hidden">${spokenValue}</span>${icon("expand_more")}</button>
    <span class="select-menu" role="listbox" aria-label="${escape(t(label, true))}" hidden>${values.map(([value, optionLabel]) => `<button type="button" class="select-option" role="option" data-value="${escape(value)}" aria-label="${escape(t(optionLabel, true))}" aria-selected="${value === selected}">${escape(t(optionLabel))}</button>`).join("")}${customShortcut ? `<button type="button" class="select-option select-custom-shortcut" role="option" data-custom-shortcut aria-selected="false">${platformActionLabel("shortcut.custom")}</button>` : ""}</span>
  </span>`;
}

function selectRow(key: string, label: string, help: string, values: Array<[string, string]>, selected: string) {
  return `<label class="setting-row" data-setting="${key}" tabindex="-1"><span class="row-copy"><span class="row-title">${t(label)}</span>${help ? `<span class="row-help">${t(help)}</span>` : ""}</span><span class="control-wrap">${dropdown("", key, label, values, selected)}</span></label>`;
}

function segmentedRow(key: string, label: string, help: string, values: Array<[string, string]>, selected: string) {
  return `<div class="setting-row" data-setting="${key}" tabindex="-1"><span class="row-copy">
    <span class="row-title">${t(label)}</span>${help ? `<span class="row-help">${t(help)}</span>` : ""}</span>
    <div class="segmented-control" role="radiogroup" aria-label="${escape(t(label))}">${values.map(([value, caption]) =>
      `<label><input type="radio" name="segment-${key}" data-segment-key="${key}" value="${escape(value)}" ${value === selected ? "checked" : ""}><span>${t(caption)}</span></label>`
    ).join("")}</div></div>`;
}

function shortcutRow(key: string, label: string, help: string, values: Array<[string, string]>, selected: string) {
  return `<div class="setting-row" data-setting="${key}" tabindex="-1"><span class="row-copy"><span class="row-title">${t(label)}</span><span class="row-help">${t(help)}</span></span><span class="control-wrap">${dropdown("", key, label, values, selected, false, selected ? `{key:${selected}}` : undefined, true)}</span></div>`;
}

function shortcutKeyName(key: string) {
  const names = ["space", "exclam", "quotedbl", "numbersign", "dollar", "percent", "ampersand", "apostrophe", "parenleft", "parenright", "asterisk", "plus", "comma", "minus", "period", "slash"];
  const symbols: Record<string, string> = { ":": "colon", ";": "semicolon", "<": "less", "=": "equal", ">": "greater", "?": "question", "@": "at", "[": "bracketleft", "\\": "backslash", "]": "bracketright", "^": "asciicircum", "_": "underscore", "`": "grave", "{": "braceleft", "|": "bar", "}": "braceright", "~": "asciitilde" };
  const code = key.charCodeAt(0);
  return code >= 32 && code <= 47 ? names[code - 32] : symbols[key] ?? key;
}

function shortcutFromKey(event: KeyboardEvent): string | undefined {
  if (event.metaKey || event.getModifierState("AltGraph") || !(event.ctrlKey || event.altKey || event.shiftKey)) return undefined;
  if (event.key.length !== 1 || event.key.charCodeAt(0) < 32 || event.key.charCodeAt(0) > 126) return undefined;
  const key = shortcutKeyName(event.key);
  return [event.ctrlKey ? "Control" : "", event.altKey ? "Alt" : "", event.shiftKey ? "Shift" : "", key].filter(Boolean).join("+");
}

function shortcutDisplay(value: string, accessible = false) {
  const platform = settings?.platform ?? "";
  // The Windows and macOS input engines read legacy Super modifiers as Control.
  const parts = value.split("+").map(part => part.trim());
  const key = parts.pop()!;
  const modifiers = parts.map(part => {
    const name = part.toLowerCase();
    if (name === "ctrl" || (name === "super" && (platform === "windows" || platform === "macos"))) return "control";
    if (name === "option") return "alt";
    return name;
  });
  const unique = [...new Set(modifiers)];
  if (platform === "macos") {
    const order = ["control", "alt", "shift", "command"];
    const rank = (name: string) => order.includes(name) ? order.indexOf(name) : order.length;
    unique.sort((a, b) => rank(a) - rank(b));
  }
  return formatShortcut([...unique, key].join("+"), platform, accessible);
}

const shortcutSettingLabels: Record<string, string> = {
  ToggleKey: "field.toggleKey", TranslateModeKey: "field.translateModeKey",
  EmojiKey: "field.emojiKey", VoiceKey: "field.voiceKey",
};

function shortcutBinding(value: string) {
  if (settings.platform === "linux") {
    // Fcitx 按大小写解析键名和修饰键。只归并可确认等价的单字符键名和修饰键顺序。
    const modifiers = value.split("+");
    const key = modifiers.pop()!;
    if (!key || key.trim() !== key || new Set(modifiers).size !== modifiers.length
        || modifiers.some(part => !["Control", "Alt", "Shift", "Super", "Hyper"].includes(part))) {
      return value;
    }
    return [...modifiers.sort(), key.length === 1 ? shortcutKeyName(key) : key].join("+");
  }
  const parts = value.trim().toLowerCase().split("+").map(part => part.trim());
  const button = parts.pop()!;
  const aliases: Record<string, string> = { ctrl: "control", super: "control", option: "alt" };
  const modifiers = [...new Set(parts.map(part => aliases[part] ?? part))].sort();
  return [...modifiers, button.length === 1 ? shortcutKeyName(button) : button].join("+");
}

function matchingShortcutPreset(presets: string[], value: string) {
  if (presets.includes(value)) return value;
  const binding = shortcutBinding(value);
  return presets.find(option => shortcutBinding(option) === binding) ?? value;
}

function shortcutConflict(key: string, value: string, overrides?: ReadonlyMap<string, string>) {
  if (!value.trim() || !Object.hasOwn(shortcutSettingLabels, key)) return undefined;
  const binding = shortcutBinding(value);
  for (const [other, label] of Object.entries(shortcutSettingLabels)) {
    if (other !== key && shortcutBinding(overrides?.get(other) ?? currentConfigValue(other) ?? "") === binding) return t(label);
  }
}

function shortcutSavePending() {
  return pending.has(shortcutResetKey) || Object.keys(shortcutSettingLabels).some(key => pending.has(key));
}

function shortcutResetConflict(changes: SettingChange[]) {
  const bindings = new Map(changes.map(({key, value}) => [key, value]));
  for (const {key, value} of changes) {
    if (shortcutBinding(value) === shortcutBinding(currentConfigValue(key) ?? "")) continue;
    const conflict = shortcutConflict(key, value, bindings);
    if (conflict) {
      return t("shortcut.resetConflict").replace("{setting}", t(shortcutSettingLabels[key])).replace("{other}", conflict);
    }
  }
}

function supersedeShortcutReset(key: string) {
  if (!retryShortcutReset) return;
  const remaining = retryShortcutReset.filter(change => change.key !== key);
  retryShortcutReset = remaining.length ? remaining : undefined;
  if (!retryShortcutReset) saveFailures.delete(shortcutResetKey);
}

function cancelShortcutRetry(key: string) {
  supersedeShortcutReset(key);
  saveFailures.delete(key);
  renderStatus();
}

function saveShortcutReset(changes: SettingChange[]) {
  if (shortcutSavePending()) return;
  const conflict = shortcutResetConflict(changes);
  if (conflict) { status(conflict); return; }
  pending.add(shortcutResetKey);
  saveFailures.delete(shortcutResetKey);
  saveMessage = "";
  renderStatus();
  const operation = (async () => {
    try {
      await invoke("save_shortcut_settings", {
        updates: Object.fromEntries(changes.map(({key, value}) => [key, value])),
      });
      retryShortcutReset = undefined;
      for (const {key, value} of changes) {
        persistedValues.set(key, value);
        saveFailures.delete(key);
        applySettingValue(key, value);
      }
      if (!saveFailures.size) saveMessage = t("status.saved");
      return true;
    } catch (error) {
      retryShortcutReset = changes;
      saveFailures.set(shortcutResetKey, { value: "", reason: String(error || "") });
      return false;
    } finally {
      pending.delete(shortcutResetKey);
      writeQueues.delete(shortcutResetKey);
      renderStatus();
    }
  })();
  writeQueues.set(shortcutResetKey, operation);
  return operation;
}

function recordShortcut(key: string, trigger: HTMLButtonElement) {
  const dialog = document.createElement("dialog");
  dialog.className = "confirm-dialog shortcut-dialog";
  dialog.setAttribute("aria-labelledby", "record-shortcut-title");
  dialog.innerHTML = `<form method="dialog">
    <h2 id="record-shortcut-title">${t("shortcut.custom")}</h2>
    <p class="row-help">${escape(trigger.getAttribute("aria-label") ?? "")}</p>
    <button type="button" class="shortcut-capture" aria-describedby="record-shortcut-feedback">${t("shortcut.press")}</button>
    <p id="record-shortcut-feedback" class="row-help" role="status" aria-live="polite">${t("shortcut.hint")}</p>
    <div class="confirm-actions">
      <button class="shortcut-retry" type="button">${t("shortcut.rerecord")}</button>
      <button type="submit" value="cancel">${t("action.cancel")}</button>
      <button type="submit" value="confirm" class="confirm-primary" disabled>${t("action.confirm")}</button>
    </div>
  </form>`;
  document.body.append(dialog);
  const capture = dialog.querySelector<HTMLButtonElement>(".shortcut-capture")!;
  const confirm = dialog.querySelector<HTMLButtonElement>('[value="confirm"]')!;
  const feedback = dialog.querySelector<HTMLElement>("#record-shortcut-feedback")!;
  let value: string | undefined;
  function pendingValue(next?: string, message = t("shortcut.hint"), error = false) {
    value = next;
    capture.textContent = next ? shortcutDisplay(next) : t("shortcut.press");
    if (next) capture.setAttribute("aria-label", shortcutDisplay(next, true));
    else capture.removeAttribute("aria-label");
    feedback.textContent = message;
    feedback.dataset.error = String(error);
    confirm.disabled = !next || error;
  }
  function showConflict(next: string, conflict: string) {
    pendingValue(next, t("shortcut.conflict").replace("{setting}", conflict), true);
  }
  dialog.querySelector(".shortcut-retry")!.addEventListener("click", () => {
    pendingValue();
    capture.focus();
  });
  capture.addEventListener("keydown", event => {
    if (event.key === "Tab" || event.key === "Escape" || event.repeat || 输入法处理(event)) return;
    event.preventDefault();
    event.stopPropagation();
    if (["Control", "Alt", "Shift", "Meta"].includes(event.key)) return;
    if (event.location === KeyboardEvent.DOM_KEY_LOCATION_NUMPAD || event.code.startsWith("Numpad")) {
      pendingValue(undefined, t("shortcut.noNumpad"), true);
      return;
    }
    const next = shortcutFromKey(event);
    if (!next) { pendingValue(undefined, t("shortcut.invalid"), true); return; }
    const conflict = shortcutConflict(key, next);
    if (conflict) showConflict(next, conflict);
    else pendingValue(next, t("shortcut.captured"));
  });
  dialog.querySelector("form")!.addEventListener("submit", event => {
    if ((event as SubmitEvent).submitter !== confirm) return;
    if (!value || shortcutSavePending()) { event.preventDefault(); return; }
    const conflict = shortcutConflict(key, value);
    if (conflict) { event.preventDefault(); showConflict(value, conflict); return; }
    const previous = currentConfigValue(key);
    if (previous === value) {
      cancelShortcutRetry(key);
      return;
    }
    supersedeShortcutReset(key);
    applySettingValue(key, value);
    void save(key, value, previous);
  });
  dialog.addEventListener("close", () => { dialog.remove(); trigger.focus({ preventScroll: true }); }, { once: true });
  dialog.showModal();
  capture.focus();
}

function switchRow(key: string, label: string, checked: boolean, help = "") {
  const networkSetting = ["Translate", "TranslateFormal", "TranslateOneShot", "CheckUpdate", "BetaUpdates"].includes(key);
  const paused = networkSetting && !networkAllowed && checked;
  const pausedId = `setting-${key}-paused`;
  return `<label class="setting-row switch-row" data-setting="${key}" tabindex="-1"><span class="row-copy"><span class="row-title">${t(label)}</span>${help ? `<span class="row-help">${t(help)}</span>` : ""}${paused ? `<span id="${pausedId}" class="row-help offline-policy">${t("network.settingPaused")}</span>` : ""}</span><span class="control-wrap"><input id="setting-${key}" class="switch" type="checkbox" data-key="${key}" aria-label="${escape(t(label, true))}" ${paused ? `aria-describedby="${pausedId}"` : ""} ${checked ? "checked" : ""}><span class="switch-visual" aria-hidden="true"></span></span></label>`;
}

function numberBounds(key: string): { min: number; max: number } {
  const definition = configSpec.settings.find(item => item.key === key);
  if (definition?.min === undefined || definition.max === undefined) throw new Error(`Missing numeric bounds for ${key}`);
  return { min: definition.min, max: definition.max };
}

function numberPresentation(key: string) {
  return key === "VoiceSilenceTimeout"
    ? { scale: 1000, increment: 100, unit: "unit.seconds" }
    : { scale: 1, increment: 1, unit: "" };
}

function numberRow(key: string, label: string, help: string, value: number) {
  const { min, max } = numberBounds(key);
  const { scale, increment, unit } = numberPresentation(key);
  const unitId = `unit-${key}`;
  const inputAttributes = scale === 1 ? `type="number" min="${min}" max="${max}" step="1"`
    : `type="text" inputmode="decimal" role="spinbutton" aria-describedby="${unitId}" aria-valuemin="${min / scale}" aria-valuemax="${max / scale}" aria-valuenow="${value / scale}"`;
  return `<div class="setting-row number-row" data-setting="${key}" tabindex="-1"><span class="row-copy"><span class="row-title">${t(label)}</span>${help ? `<span class="row-help">${t(help)}</span>` : ""}</span>
    <span class="control-wrap stepper">
      <button type="button" data-step="-${increment}" data-target="${key}" aria-label="${t("action.decrease")}" title="${t("action.decrease")}" ${value <= min ? "disabled" : ""}>${icon("remove")}</button>
      <input ${inputAttributes} id="setting-${key}" data-number="${key}" aria-label="${t(label)}" value="${value / scale}">
      <button type="button" data-step="${increment}" data-target="${key}" aria-label="${t("action.increase")}" title="${t("action.increase")}" ${value >= max ? "disabled" : ""}>${icon("add")}</button>
      ${unit ? `<span class="number-unit row-help" id="${unitId}">${t(unit)}</span>` : ""}
    </span></div>`;
}


const pageTitleKeys: Record<SettingsPage, string> = {
  general: "page.general.title", shortcuts: "page.shortcuts.title", personalData: "page.personalData.title",
  candidates: "page.candidates.title", input: "page.input.title", appearance: "page.appearance.title", tools: "page.tools.title",
  words: "page.dictionary.title", update: "group.updates",
};

function searchResultMarkup() {
  const query = searchQuery.trim().toLocaleLowerCase(locale);
  if (!query) return "";
  const items = searchCatalog.filter(({ target, label, help, page }) => {
    if (target === "ClearStats" && !statsReport.days.length) return false;
    if (target === "CandidateFontSize" && !settings.fontSizeEditable) return false;
    if ((target.startsWith("Shuangpin") || target === "ShuangpinScheme") && settings.inputScheme !== "Shuangpin") return false;
    if (target.startsWith("Wubi") && settings.inputScheme !== "Wubi86") return false;
    if ((target.startsWith("Fuzzy") && target !== "Fuzzy" || target === "group.fuzzyPairs") && !settings.fuzzy) return false;
    const pageTitle = t(pageTitleKeys[page]);
    return [t(label), help ? t(help) : "", pageTitle].join(" ").toLocaleLowerCase(locale).includes(query);
  }).slice(0, 8);
  return items.length
    ? items.map(({ target, label, help, page }) => `<button type="button" class="search-result" data-search-page="${page}" data-search-target="${target}"><span>${escape(t(label))}</span><small>${escape(t(pageTitleKeys[page]))}${help ? ` · ${escape(t(help))}` : ""}</small></button>`).join("")
    : `<p class="search-empty">${t("search.empty")}</p>`;
}

function candidatesPage() {
  return `<section class="card"><h2>${icon("view_agenda")}<span>${t("group.layout")}</span></h2>
    ${segmentedRow("CandidateLayout", "field.layout", "", [["Horizontal","option.horizontal"],["Vertical","option.vertical"]], settings.layout)}
    ${numberRow("PageSize", "field.pageSize", "", settings.pageSize)}
    ${settings.fontSizeEditable ? numberRow("CandidateFontSize", "field.fontSize", "help.fontSize", settings.fontSize) : ""}
    ${segmentedRow("ArrowKeys", "field.arrowKeys", "help.arrowKeys", [["Candidates","option.candidates"],["Caret","option.caret"]], settings.arrowKeys)}
  </section>
  <section class="candidate-layout-preview" aria-labelledby="candidate-preview-title">${candidatePreview()}</section>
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

function candidatePreview() {
  // 固定示例只展示每页数量、排列和字号，不进入输入会话。
  const words = ["示例甲", "示例乙", "示例丙", "示例丁", "示例戊", "示例己", "示例庚", "示例辛", "示例壬"];
  const font = settings.fontSizeEditable ? `style="--candidate-size:${settings.fontSize}px"` : "";
  const sample = words.slice(0, settings.pageSize).map((word, index) =>
    `<li ${index === 0 ? 'class="current"' : ""}><span>${index + 1}</span> ${word}</li>`).join("");
  return `<h2 id="candidate-preview-title">${t("preview.layout")}</h2>
    <div class="candidate-preview-scroll">
      <ol class="candidate-preview-cells" data-platform="${settings.platform}" data-layout="${settings.layout.toLowerCase()}" ${font}>${sample}</ol>
    </div>
    ${settings.platform === "linux" ? `<p class="row-help">${t("preview.fcitxLook")}</p>` : ""}`;
}

function checkboxGroup(title: string, options: Array<[key: string, label: string, checked: boolean]>) {
  return `<fieldset class="checkbox-group" data-setting="${title}" tabindex="-1"><legend><span>${t(title)}</span></legend><div class="checkbox-options">${options.map(([key, label, checked]) =>
    `<label class="checkbox-option" data-setting="${key}" tabindex="-1"><input id="setting-${key}" type="checkbox" data-key="${key}" ${checked ? "checked" : ""}><span>${escape(t(label))}</span></label>`
  ).join("")}</div></fieldset>`;
}

function inputPage() {
  const fuzzyKeys: Array<[string, string]> = [["FuzzyZh","z / zh"],["FuzzyCh","c / ch"],["FuzzySh","s / sh"],["FuzzyNL","n / l"],["FuzzyFH","f / h"],["FuzzyRL","r / l"],["FuzzyAn","an / ang"],["FuzzyEn","en / eng"],["FuzzyIn","in / ing"],["FuzzyIan","ian / iang"],["FuzzyUan","uan / uang"],["FuzzyUn","un / ong"],["FuzzyAnAi","an / ai"],["FuzzyHuangWang","huang / wang"],["FuzzyUnIong","un / iong"],["FuzzyEngOng","eng / ong"]];
  return `<section class="card"><h2>${icon("keyboard")}<span>${t("group.scheme")}</span></h2>
    ${selectRow("InputScheme", "field.inputScheme", "help.inputScheme", [["Quanpin","option.quanpin"],["Shuangpin","option.shuangpin"],["Wubi86","option.wubi"]], settings.inputScheme)}
    ${settings.inputScheme === "Shuangpin" ? `${selectRow("ShuangpinScheme","field.shuangpinScheme","help.shuangpinScheme",[["Ziranma","option.ziranma"],["Xiaohe","option.xiaohe"],["Microsoft","option.microsoft"],["Sogou","option.sogou"],["ABC","option.abc"],["Ziguang","option.ziguang"],["PinyinJiajia","option.pinyinJiajia"]],settings.shuangpinScheme)}${switchRow("ShuangpinShowKeys","switch.shuangpinShowKeys",settings.shuangpinShowKeys)}${switchRow("ShuangpinAbbrev","switch.shuangpinAbbrev",settings.shuangpinAbbrev)}` : ""}
    ${settings.inputScheme === "Wubi86" ? `${switchRow("WubiAutoCommit","switch.wubiAutoCommit",settings.wubiAutoCommit)}${switchRow("WubiHint","switch.wubiHint",settings.wubiHint)}` : ""}
  </section>
  <section class="card"><h2>${icon("tune")}<span>${t("group.inputBehavior")}</span></h2>
    ${segmentedRow("Traditional", "field.outputScript", "help.outputScript", [["False", "option.simplifiedChinese"], ["True", "option.traditionalChinese"]], settings.traditional ? "True" : "False")}
    ${segmentedRow("PunctuationStyle","field.punctuationStyle","",[["Fullwidth","option.fullwidth"],["Halfwidth","option.halfwidth"]],settings.punctuationStyle)}
  </section>
  <section class="card"><h2>${t("page.emoji.title")}</h2>
    ${switchRow("EmojiSuggest", "switch.emojiSuggest", settings.emojiSuggest, "help.emojiSuggest")}
  </section>
  <section class="card" aria-label="${t("group.fuzzy")}">
    ${switchRow("Fuzzy","switch.fuzzy",settings.fuzzy)}
    ${settings.fuzzy ? checkboxGroup("group.fuzzyPairs", fuzzyKeys.map(([key]) => [key, `fuzzy.${key}`, settings.fuzzyPairs[key] ?? false])) : ""}
    ${switchRow("TypoCorrection","switch.typoCorrection",settings.typoCorrection)}
  </section>
  <details class="card advanced-settings" data-expanded="input" ${advancedInputOpen ? "open" : ""}>
    <summary>${t("group.advancedInput")}</summary>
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
  </details>`;
}

function generalPage() {
  const languageLabel = languageEntryLabel(locale);
  const names = languageOptionNames();
  const languages: Array<[string, string]> = [[DEFAULT_LANGUAGE, "option.systemLanguage"], ...localeChoices.map(tag => [tag, names[tag] ?? tag] as [string, string])];
  return `<section class="card" aria-label="${t("field.language")}">
    <div class="setting-row" data-setting="locale" tabindex="-1">
      <span class="row-copy"><span class="row-title">${languageLabel}</span></span>
      <span class="control-wrap">${dropdown("locale", "", languageLabel, languages, manualLanguage)}</span>
    </div>
    ${switchRow("Toolbar", "switch.toolbar", settings.toolbar, "help.toolbar")}
  </section>
  <section class="card"><h2>${t("group.inputBehavior")}</h2>
    ${selectRow("InitialMode", "field.initialMode", "", [["Chinese","option.chinese"],["English","option.english"],["Last","option.lastUsed"]], settings.initialMode)}
    ${selectRow("WindowMode", "field.windowMode", "help.windowMode", [["Same","option.sameAsInput"],["Chinese","option.chinese"],["English","option.english"]], settings.windowMode)}
  </section>`;
}

function clipboardPage() {
  return `<section class="card personal-data-group" aria-label="${t("page.clipboard.title")}">${switchRow("ClipboardHistory", "switch.clipboardHistory", settings.clipboardHistory, settings.platform === "linux" ? "help.clipboardHistoryLinux" : "help.clipboardHistory")}</section>`;
}

function appearancePage() {
  return `<section class="card">
    ${segmentedRow("SettingsTheme", "field.theme", "", [["System","option.system"],["Light","option.light"],["Dark","option.dark"]], settings.settingsTheme)}
    ${selectRow("SettingsAccent", "field.accent", "", [["Green","accent.Green"],["Blue","accent.Blue"],["Purple","accent.Purple"],["Orange","accent.Orange"],["Pink","accent.Pink"]], settings.settingsAccent)}
  </section>`;
}

function updatePage() {
  const checking = updateState.kind === "checking";
  const result = updateState.kind === "checked" ? updateState.result : undefined;
  const channel = result && t(result.prerelease ? "update.prerelease" : "update.stable");
  const feedback = !networkAllowed ? t("update.offline")
    : checking ? t("update.checking")
    : updateState.kind === "error" ? t("update.checkFailed")
    : result?.newer ? t("update.available").replace("{version}", result.latest).replace("{channel}", channel ?? "")
    : result && (!result.installed || !/^v?\d+\.\d+/.test(result.installed) || result.installed.includes("~git"))
      ? t("update.latestRelease").replace("{version}", result.latest).replace("{channel}", channel ?? "")
      : result ? t("update.upToDate") : "";
  return `<section class="card">
    <div class="setting-row" data-setting="ManualUpdate" tabindex="-1">
      <span class="row-copy"><span class="row-title">${t("update.installed")}</span>
        <span class="row-help">${escape(installedVersion === undefined ? t("update.readingVersion") : installedVersion || t("update.unknownVersion"))}</span>
      </span>
      <button type="button" class="md3-update-button" id="manual-update" ${!networkAllowed || checking ? "disabled" : ""}>
        ${icon("refresh")}${t(updateState.kind === "error" ? "update.retry" : "update.check")}
      </button>
    </div>
    <p class="row-help update-feedback" role="status" aria-live="polite">${escape(feedback)}</p>
    ${result?.newer && networkAllowed ? `<div class="update-result">
      <h2>${t("update.notes")}</h2>
      <p class="update-notes">${escape(result.notes || t("update.notesUnavailable"))}</p>
      ${result.canInstall || settings.platform === "linux" ? `<button type="button" class="md3-update-button" id="open-update-installer"
        ${updateInstallerOpening ? "disabled" : ""}>${t(result.canInstall ? "update.install" : "update.guide")}</button>`
        : `<p class="row-help">${t("update.noPackage")}</p>`}
      <p class="row-help" role="alert" ${updateInstallerError ? "" : "hidden"}>${t(updateInstallerError)}</p>
    </div>` : ""}
    ${switchRow("CheckUpdate", "switch.checkUpdate", settings.checkUpdate, "help.checkUpdate")}
    ${switchRow("BetaUpdates", "switch.betaUpdates", settings.betaUpdates, "help.betaUpdates")}
  </section>`;
}

function refreshUpdatePage(focus?: string) {
  if (currentPage !== "update") return;
  render();
  if (focus) root.querySelector<HTMLElement>(focus)?.focus({ preventScroll: true });
}

async function checkForUpdate() {
  if (!networkAllowed || updateState.kind === "checking") return;
  updateState = { kind: "checking" };
  updateInstallerError = "";
  refreshUpdatePage();
  try {
    await writeQueues.get("BetaUpdates");
    if (saveFailures.has("BetaUpdates")) {
      updateState = { kind: "idle" };
      status(t("update.saveFailed"));
      return;
    }
    const beta = settings.betaUpdates;
    const result = await invoke<UpdateCheck>("check_for_update", { beta });
    if (result.installed) installedVersion = result.installed;
    updateState = beta === settings.betaUpdates ? { kind: "checked", result } : { kind: "idle" };
  } catch {
    updateState = { kind: "error" };
  } finally {
    refreshUpdatePage("#manual-update");
  }
}

async function openUpdateInstaller() {
  if (!networkAllowed || updateInstallerOpening || updateState.kind !== "checked" || !updateState.result.newer) return;
  updateInstallerOpening = true;
  updateInstallerError = "";
  refreshUpdatePage();
  try {
    while (pending.size) await Promise.all([...writeQueues.values(), wordWriteQueue]);
    if (saveFailures.size) updateInstallerError = "update.saveFailed";
    else if (updateState.kind === "checked") await invoke("open_update_installer");
  } catch {
    updateInstallerError = "update.openFailed";
  } finally {
    updateInstallerOpening = false;
    refreshUpdatePage("#open-update-installer");
  }
}

function shortcutsPage() {
  const toggleKeys: Array<[string, string]> = [["", "option.noShortcut"], ["Control+Shift+space", "{key:Control+Shift+space}"]];
  const translateKeys: Array<[string, string]> = [["", "option.noShortcut"], ["Control+Shift+Y", "{key:Control+Shift+Y}"]];
  const emojiKeys: Array<[string, string]> = [
    ["Control+period", "option.controlPeriod"], ["Control+semicolon", "option.controlSemicolon"],
    ["Control+Shift+E", "option.controlShiftE"], ["", "option.noShortcut"],
  ];
  if (settings.platform === "linux") {
    emojiKeys.unshift(["Super+period", "option.superPeriod"]);
  }
  const selectedEmojiKey = matchingShortcutPreset(emojiKeys.map(([key]) => key), settings.emojiKey);
  const voiceKeys: Array<[string, string]> = [
    ["Alt_R", "option.altRight"], ["Control_R", "option.controlRight"], ["Menu", "option.menuKey"], ["F8", "F8"], ["F9", "F9"], ["F10", "F10"],
  ];
  if (settings.platform === "macos") voiceKeys.splice(2, 1);
  for (const [options, value] of [[toggleKeys, settings.toggleKey], [translateKeys, settings.translateModeKey],
    [emojiKeys, selectedEmojiKey], [voiceKeys, settings.voiceKey]] as const) {
    if (!options.some(([option]) => option === value)) options.push([value, `{key:${value}}`]);
  }
  return `<section class="card">
    ${selectRow("ShiftToggle", "field.shiftToggle", "help.shiftToggle", [["Both","option.bothShifts"],["Left","option.leftShift"],["Right","option.rightShift"],["Off","option.off"]], settings.shiftToggle)}
    ${shortcutRow("ToggleKey", "field.toggleKey", "help.toggleKey", toggleKeys, settings.toggleKey)}
    ${shortcutRow("TranslateModeKey", "field.translateModeKey", "help.translateModeKey", translateKeys, settings.translateModeKey)}
    ${selectRow("EmojiKey", "field.emojiKey", "help.emojiKey", emojiKeys, selectedEmojiKey)}
    ${selectRow("VoiceKey", "field.voiceKey", "help.voiceKey", voiceKeys, settings.voiceKey)}
  </section>`;
}

function voicePage() {
  return `<section class="card" aria-label="${t("page.voice.title")}">
    ${switchRow("Voice", "switch.voice", settings.voice, "help.voice")}
    ${switchRow("VoiceCopy", "switch.voiceCopy", settings.voiceCopy)}
    ${numberRow("VoiceSilenceTimeout", "field.voiceSilenceTimeout", "help.voiceTimeoutRange", settings.voiceSilenceTimeout)}
  </section>`;
}

function translatePage() {
  const names = new Intl.DisplayNames([locale], { type: "language" });
  const languages: Array<[string, string]> = ["en", "ja", "ko", "fr", "de", "es", "ru", "pt", "it", "vi", "th", "id", "ar"].map((code) => [code, names.of(code) ?? code]);
  return `<section class="card" aria-label="${t("page.translate.title")}">
    ${networkAllowed ? "" : `<p class="row-help offline-policy" role="status">${t("network.offlineNotice")}</p>`}
    ${switchRow("Translate", "switch.translate", settings.translate)}
    ${selectRow("TranslateTarget", "field.translateTarget", "help.translateTarget", languages, settings.translateTarget)}
    ${switchRow("TranslateFormal", "switch.translateFormal", settings.translateFormal)}
    ${switchRow("TranslateOneShot", "switch.translateOneShot", settings.translateOneShot, "help.translateOneShot")}
  </section>`;
}

function displayedWords() {
  const query = customWords.length > 8 ? wordQuery.trim().toLowerCase() : "";
  const codeQuery = query.replaceAll(" ", "");
  const shown: CustomWord[] = [];
  for (let index = customWords.length - 1; index >= 0 && shown.length < 500; index--) {
    const entry = customWords[index];
    if (!query || entry.word.toLowerCase().includes(query)
        || entry.code.toLowerCase().replaceAll(" ", "").includes(codeQuery)) shown.push(entry);
  }
  return shown;
}

function wordListMarkup() {
  return displayedWords().map(({code, word}) =>
    `<div class="word-item"><span class="word-item-copy"><span class="row-title">${escape(word.replaceAll("\\n", "↵"))}</span><span class="row-help">${escape(code)}</span></span><button type="button" class="icon-button" data-remove-word="${escape(word)}" aria-label="${t("action.delete")} · ${escape(word)}" title="${t("action.delete")}">${icon("delete")}</button></div>`
  ).join("") || `<p class="empty-state">${t(customWords.length ? "status.noSearchMatches" : "status.noCustomWords")}</p>`;
}

function updateWindowsWordAction() {
  const button = root.querySelector<HTMLButtonElement>("#delete-selected-word");
  const description = root.querySelector<HTMLElement>("#windows-word-selection");
  if (!button || !description) return;
  const entry = customWords[windowsWordSelection];
  button.disabled = pending.has("CustomWords") || Boolean(retryWordEdit) || !entry || !customWordsRevision;
  description.hidden = !entry;
  if (!entry) {
    description.textContent = "";
    return;
  }
  const message = t("status.selectedWord").replace(/\{(word|code)\}/g,
    (_, field) => field === "word" ? entry.word.replaceAll("\\n", "↵") : entry.code);
  if (description.textContent !== message) description.textContent = message;
}

function sizeWindowsWordList(list: HTMLElement) {
  const content = list.firstElementChild as HTMLElement;
  content.style.height = `${Math.min(customWords.length * windowsWordRowHeight, windowsWordMaxScrollHeight)}px`;
  list.hidden = !customWords.length;
}

function windowsWordScrollBounds(list: HTMLElement) {
  const range = Math.max(0, list.scrollHeight - list.clientHeight);
  const last = Math.max(0, customWords.length * windowsWordRowHeight - list.clientHeight);
  return { range, last, lastOrigin: Math.max(0, last - range) };
}

function scrollWindowsWordList(list: HTMLElement, target: number, recenter = false) {
  const { range, last, lastOrigin } = windowsWordScrollBounds(list);
  const top = Math.max(0, Math.min(target, last));
  windowsWordScrollOrigin = Math.min(windowsWordScrollOrigin, lastOrigin);
  const offset = top - windowsWordScrollOrigin;
  if (recenter || offset < 0 || offset > range) {
    // Rebase only the visible segment, keeping its scroll distances at one CSS pixel per pixel.
    windowsWordScrollOrigin = Math.max(0, Math.min(Math.floor(top - range / 2), lastOrigin));
  }
  list.scrollTop = top - windowsWordScrollOrigin;
  windowsWordScroll = top;
}

function windowsWordScrollPosition(list: HTMLElement) {
  const { range, last } = windowsWordScrollBounds(list);
  // Fractional DPI can put WebView2 one CSS pixel short at the lower edge.
  const offset = range > 1 && list.scrollTop >= range - 1 ? range : list.scrollTop;
  return Math.min(last, windowsWordScrollOrigin + offset);
}

function paintWindowsWordList(list: HTMLElement) {
  const content = list.firstElementChild as HTMLElement;
  const strip = content.firstElementChild as HTMLElement;
  const top = windowsWordScrollPosition(list);
  const first = Math.max(0, Math.floor(top / windowsWordRowHeight) - 2);
  const end = Math.min(customWords.length, Math.ceil((top + list.clientHeight) / windowsWordRowHeight) + 2);
  const selectedIndex = windowsWordSelection;
  const rows = customWords.slice(first, end).map(({code, word}, offset) => {
    const index = first + offset;
    const shown = word.replaceAll("\\n", "↵");
    return `<div id="custom-word-${index}" class="word-item windows-word-row" role="option" data-word-index="${index}"
      aria-posinset="${index + 1}" aria-setsize="${customWords.length}" aria-selected="${index === selectedIndex}">
      <span class="row-title" title="${escape(shown)}">${escape(shown)}</span>
      <span class="row-help" title="${escape(code)}">${escape(code)}</span></div>`;
  });
  strip.style.top = `${list.scrollTop + first * windowsWordRowHeight - top}px`;
  strip.innerHTML = rows.join("");
  if (selectedIndex >= first && selectedIndex < end) {
    list.setAttribute("aria-activedescendant", `custom-word-${selectedIndex}`);
  } else {
    list.removeAttribute("aria-activedescendant");
  }
  const empty = root.querySelector<HTMLElement>("#windows-word-empty");
  if (empty) empty.hidden = Boolean(customWords.length);
  updateWindowsWordAction();
}

function bindWindowsWordList(list: HTMLElement) {
  sizeWindowsWordList(list);
  scrollWindowsWordList(list, windowsWordScroll);
  paintWindowsWordList(list);
  let renderFrame = 0;
  list.addEventListener("scroll", () => {
    if (renderFrame) return;
    renderFrame = requestAnimationFrame(() => {
      renderFrame = 0;
      if (!list.isConnected) return;
      const { range, lastOrigin } = windowsWordScrollBounds(list);
      const edge = 2 * list.clientHeight;
      const nearStart = windowsWordScrollOrigin > 0 && list.scrollTop < edge;
      const nearEnd = windowsWordScrollOrigin < lastOrigin && list.scrollTop > range - edge;
      windowsWordScroll = windowsWordScrollPosition(list);
      if (nearStart || nearEnd) scrollWindowsWordList(list, windowsWordScroll, true);
      paintWindowsWordList(list);
    });
  }, { passive: true });
  function select(index: number) {
    const selectedIndex = Math.max(0, Math.min(index, customWords.length - 1));
    if (!customWords[selectedIndex]) return;
    windowsWordSelection = selectedIndex;
    const top = selectedIndex * windowsWordRowHeight;
    const viewport = windowsWordScrollPosition(list);
    if (top < viewport) scrollWindowsWordList(list, top);
    else if (top + windowsWordRowHeight > viewport + list.clientHeight) {
      scrollWindowsWordList(list, top + windowsWordRowHeight - list.clientHeight);
    }
    windowsWordScroll = windowsWordScrollPosition(list);
    paintWindowsWordList(list);
  }
  list.addEventListener("click", event => {
    const row = (event.target as HTMLElement).closest<HTMLElement>("[data-word-index]");
    if (!row) return;
    list.focus({ preventScroll: true });
    select(Number(row.dataset.wordIndex));
  });
  list.addEventListener("keydown", event => {
    if (输入法处理(event) || event.altKey || event.ctrlKey || event.metaKey) return;
    const page = Math.max(1, Math.floor(list.clientHeight / windowsWordRowHeight));
    const selectedIndex = windowsWordSelection;
    const index = Math.max(0, selectedIndex);
    const destinations: Record<string, number> = {
      ArrowDown: selectedIndex + 1, ArrowUp: index - 1,
      Home: 0, End: customWords.length - 1,
      PageDown: index + page, PageUp: index - page,
    };
    if (!Object.hasOwn(destinations, event.key)) return;
    event.preventDefault();
    select(destinations[event.key]!);
  });
  root.querySelector<HTMLButtonElement>("#delete-selected-word")?.addEventListener("click", () => {
    const entry = customWords[windowsWordSelection];
    const expectedRevision = customWordsRevision;
    if (!entry || !expectedRevision || pending.has("CustomWords") || retryWordEdit) return;
    list.focus({ preventScroll: true });
    void editWords({ kind: "delete", word: entry.word, expectedRevision });
  });
}

function wordsPage() {
  return `<section class="card"><h2>${icon("playlist_add")}<span>${t("group.addWord")}</span></h2>
    <p class="card-intro">${t("help.customWords")}</p>
    <form class="word-form"><label><span>${t("field.word")}</span><input id="new-word" type="text" maxlength="512" autocomplete="off" value="${escape(newWordDraft)}"></label>
    <label><span>${t("field.wordCode")}</span><input id="new-code" type="text" maxlength="128" autocomplete="off" aria-describedby="word-code-help" value="${escape(newCodeDraft)}"></label>
    <button id="add-word" type="submit">${icon("add")}<span>${t("action.add")}</span></button></form>
    <p id="word-code-help" class="row-help">${t("help.wordCodeOnAdd")}</p>
    <p id="word-edit-status" class="word-import-status" role="status">${wordEditMessage ? escape(t(wordEditMessage)) : ""}</p></section>
  <section class="card" data-setting="CustomWords" tabindex="-1"><div class="card-heading"><h2>${icon("menu_book")}<span id="word-count">${t("group.customWords")} (${customWords.length})</span></h2><div class="word-actions"><button type="button" id="import-words">${icon("file_upload")}<span>${platformActionLabel("action.importWords")}</span></button><button type="button" id="export-words">${icon("file_download")}<span>${t("action.exportWords")}</span></button><button type="button" id="open-custom-words">${icon("open_in_new")}<span>${t("action.openCustomWords")}</span></button><input id="word-file" type="file" accept=".tsv,.txt,text/plain" hidden></div></div>
    <p id="word-import-status" class="word-import-status" role="status" aria-live="polite">${escape(wordImportMessage)}</p>
    <p id="word-export-status" class="word-import-status" role="status">${escape(wordExportMessage)}</p>
    <button type="button" id="cancel-word-import" class="status-retry" hidden>${t("action.cancelImport")}</button>
    <button type="button" id="undo-word-delete" class="status-retry" ${removedWord ? "" : "hidden"}>${t("action.undoDelete")}</button>
    ${settings.platform !== "windows" ? `<label class="word-search" ${customWords.length > 8 ? "" : "hidden"}>${icon("search")}<input id="word-search" type="search" value="${escape(wordQuery)}" placeholder="${t("field.searchWords")}" aria-label="${t("field.searchWords")}"></label>` : ""}
    ${settings.platform === "windows" ? `
      <div class="word-list windows-word-list" id="word-list" role="listbox" aria-labelledby="word-count"
        tabindex="0" ${customWords.length ? "" : "hidden"}><div><div></div></div></div>
      <p id="windows-word-empty" class="empty-state" ${customWords.length ? "hidden" : ""}>${t("status.noCustomWords")}</p>
      <div class="word-actions windows-word-actions"><span id="windows-word-selection" class="row-help" hidden></span>
        <button type="button" id="delete-selected-word" aria-describedby="windows-word-selection" disabled>
          ${icon("delete")}<span>${t("action.deleteSelectedWord")}</span></button></div>`
      : `<div class="word-list" id="word-list" tabindex="-1" role="group" aria-labelledby="word-count">${wordListMarkup()}</div>`}
    </section>
    <section class="card dictionary-sources" data-setting="DictionarySources" tabindex="-1">
      <h2>${t("dictionary.sources")}</h2><div id="dictionary-source-content">${dictionarySourceMarkup()}</div>
    </section>`;
}

function dictionarySourceMarkup() {
  if (!dictionarySources) return `<p class="row-help">${t("dictionary.checking")}</p>`;
  if (!dictionarySources.length) return `<p class="row-help">${t("dictionary.notFound")}</p>`;
  return dictionarySources.map(({kind, version, homepage, author, license, licenseText}) => {
    const details = [version ? `${t("dictionary.version")} ${version}` : "", author ?? "", license ?? ""].filter(Boolean);
    return `<div class="dictionary-source"><h3>${t(`dictionary.${kind}`)}</h3>
      <p class="row-help">${[t("dictionary.available"), ...details].map(escape).join(" · ")}</p>
      ${homepage ? `<div class="dictionary-link"><input type="url" aria-label="${t("dictionary.address")}" readonly value="${escape(homepage)}">
        <div class="word-actions"><button type="button" data-copy-source>${icon("content_copy")}${t("dictionary.copy")}</button>
          ${networkAllowed ? `<button type="button" data-open-source="${kind}">${icon("open_in_new")}${t("dictionary.open")}</button>` : ""}</div>
        <span class="row-help" role="status" data-source-status></span></div>` : ""}
      ${licenseText ? `<details><summary>${t("dictionary.localLicense")}</summary><pre>${escape(licenseText)}</pre></details>` : ""}
    </div>`;
  }).join("");
}

function bindDictionarySourceActions() {
  root.querySelectorAll<HTMLButtonElement>("[data-copy-source], [data-open-source]").forEach(button =>
    button.addEventListener("click", async () => {
      const row = button.closest<HTMLElement>(".dictionary-link")!;
      const feedback = row.querySelector<HTMLElement>("[data-source-status]")!;
      const input = row.querySelector<HTMLInputElement>("input")!;
      try {
        if (button.dataset.openSource) {
          await invoke("open_dictionary_homepage", { kind: button.dataset.openSource });
          feedback.textContent = "";
        } else {
          await navigator.clipboard.writeText(input.value);
          feedback.textContent = t("dictionary.copied");
        }
      } catch {
        if (!button.dataset.openSource) { input.focus(); input.select(); }
        feedback.textContent = t(button.dataset.openSource ? "dictionary.openFailed" : "dictionary.copyFailed");
      }
    }));
}

function statsPage() {
  const number = (value: number) => new Intl.NumberFormat(locale).format(value);
  const duration = (milliseconds: number) => {
    const inMinutes = milliseconds >= 60_000;
    const unit = inMinutes ? "minute" : "second";
    return new Intl.NumberFormat(locale, { style: "unit", unit, unitDisplay: "long" })
      .format(Math.floor(milliseconds / (inMinutes ? 60_000 : 1000)));
  };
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
    const width = Math.round(chars / maxChars * 100);
    return `<div class="stats-day"><span>${escape(day)}</span><div class="stats-bar"><i style="width:${width}%"></i></div><strong>${number(chars)}</strong><span class="row-help">${t("label.inputDuration").replace("{duration}", duration(activeMs))}</span></div>`;
  }).join("");
  return `<section class="card personal-data-group" aria-label="${t("group.typingStats")}">
    ${switchRow("TypingStats", "switch.typingStats", statsReport.enabled, "help.statsPrivacy")}
    ${rows ? `<div class="stats-detail">
      ${statsReport.enabled ? "" : `<p class="row-help">${t("status.statsPaused")}</p>`}
      <h2>${t("group.cumulativeStats")}</h2>
      <div class="stats-summary">
        <div><span>${t("field.totalCharacters")}</span><strong>${number(statsReport.totalChars)}</strong></div>
        <div><span>${t("field.activeTime")}</span><strong>${duration(statsReport.activeMs)}</strong></div>
      </div>
      <p class="row-help stats-method">${t("help.inputDuration")}</p>
      <h2>${t("group.dailyStats")}</h2>
      <p class="row-help">${t("help.dailyStats")}</p>
      <div class="stats-days">${rows}</div>
      <button type="button" id="clear-stats" class="text-button" data-setting="ClearStats" tabindex="-1">${icon("delete")}<span>${t("action.clearStats")}</span></button>
    </div>` : statsReport.enabled ? `<p class="row-help stats-method">${t("status.noStats")}</p>` : ""}
  </section>`;
}

const navigationGroups: Array<{ label: string; pages: SettingsPage[] }> = [
  { label: "nav.basic", pages: ["general", "input", "candidates", "appearance", "shortcuts"] },
  { label: "nav.extensions", pages: ["words", "tools"] },
  { label: "nav.maintenance", pages: ["personalData", "update"] },
];

const pageContent: Record<SettingsPage, { icon: MaterialSymbol; render: () => string }> = {
  general: { icon: "settings", render: generalPage },
  input: { icon: "keyboard", render: inputPage },
  candidates: { icon: "view_agenda", render: candidatesPage },
  appearance: { icon: "palette", render: appearancePage },
  shortcuts: { icon: "keyboard_command_key", render: shortcutsPage },
  words: { icon: "menu_book", render: wordsPage },
  tools: { icon: "extension", render: () => voicePage() + translatePage() },
  personalData: { icon: "folder", render: () => clipboardPage() + statsPage() },
  update: { icon: "update", render: updatePage },
};

function navigate(page: SettingsPage, setting?: string) {
  if (!Object.hasOwn(pageContent, page)) return;
  currentPage = page;
  locatedSetting = setting;
  searchQuery = "";
  navigationOpen = false;
  localStorage.setItem("wowtype.settings.page", currentPage);
  render();
  if (!setting) root.querySelector<HTMLElement>(".page-heading h1")?.focus({ preventScroll: true });
  if (page === "words") refreshWordsAfterEditor();
}

function render() {
  if (组字输入框 instanceof Node && root.contains(组字输入框)) {
    组字后刷新 = true;
    return;
  }
  const outgoing = root.querySelector<HTMLElement>(".content[data-current-page]");
  if (outgoing) pageOffsets.set(outgoing.dataset.currentPage as SettingsPage, outgoing.scrollTop);
  const oldActive = outgoing?.dataset.currentPage === currentPage && document.activeElement instanceof HTMLInputElement
    ? document.activeElement : null;
  const oldActiveId = oldActive?.id;
  const oldSelection = oldActive ? [oldActive.selectionStart, oldActive.selectionEnd] as const : null;
  text = messagesFor(locale);
  const isMac = settings.platform === "macos";
  const nav = navigationGroups.map(({ label, pages }) => `<div class="nav-group"><div class="sidebar-caption">${t(label)}</div>
    ${pages.map(page => {
      const title = t(pageTitleKeys[page]);
      return `<button type="button" class="nav-item" data-page="${page}" title="${escape(title)}"
        aria-label="${escape(title)}" ${currentPage === page ? 'aria-current="page"' : ""}>${icon(pageContent[page].icon)}<span>${title}</span></button>`;
    }).join("")}</div>`).join("");
  document.documentElement.lang = canonicalTag(locale);
  root.innerHTML = `<div class="window">
    <header class="titlebar" data-tauri-drag-region>
      <div class="brand" data-tauri-drag-region><img src="/wowtype.png" alt=""><span>${t("app.name")}</span></div>
      ${isMac ? "" : `<div class="window-buttons"><button type="button" data-window="minimize" aria-label="${t("window.minimize")}" title="${t("window.minimize")}">${icon("remove")}</button><button type="button" data-window="maximize" aria-label="${t("window.maximize")}" title="${t("window.maximize")}">${icon("crop_square")}</button><button type="button" data-window="close" aria-label="${t("window.close")}" title="${t("window.close")}">${icon("close")}</button></div>`}
    </header>
    <div class="settings-toolbar">
      <button id="toggle-navigation" class="icon-button" type="button" aria-controls="settings-navigation"
        aria-expanded="${navigationOpen}" aria-label="${t("nav.settings")}" title="${t("nav.settings")}">${icon("menu")}</button>
      <div class="global-search">${icon("search")}<input id="settings-search" type="search" value="${escape(searchQuery)}" placeholder="${t("search.placeholder")}" aria-label="${t("search.label")}" aria-controls="search-results" aria-expanded="${Boolean(searchQuery.trim())}">
        <kbd aria-label="${shortcutDisplay(isMac ? "Command+F" : "Control+F", true)}">${shortcutDisplay(isMac ? "Command+F" : "Control+F")}</kbd><div id="search-results" class="search-results" aria-label="${t("search.label")}" ${searchQuery.trim() ? "" : "hidden"}>${searchResultMarkup()}</div>
      </div>
      <span id="save-status" role="status" aria-live="polite" tabindex="-1"></span>
    </div>
    <div class="shell" data-nav-open="${navigationOpen}">
      <nav class="sidebar" id="settings-navigation" aria-label="${t("nav.settings")}">${nav}</nav>
      <main class="content" data-current-page="${currentPage}">
        <div class="page-heading"><div class="page-heading-copy"><h1 tabindex="-1">${t(pageTitleKeys[currentPage])}</h1></div></div>
        ${pageContent[currentPage].render()}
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
  if (content) content.scrollTop = pageOffsets.get(currentPage) ?? 0;
  if (locatedSetting) {
    const target = root.querySelector<HTMLElement>(`[data-setting="${CSS.escape(locatedSetting)}"]`);
    target?.classList.add("setting-located");
    const details = target?.closest("details");
    if (details) details.open = true;
  }
  if (oldActiveId) {
    const replacement = root.querySelector<HTMLInputElement>(`#${CSS.escape(oldActiveId)}`);
    if (replacement?.disabled) replacement.closest<HTMLElement>("[data-setting]")?.focus({ preventScroll: true });
    else replacement?.focus({ preventScroll: true });
    if (replacement && oldSelection?.[0] != null) replacement.setSelectionRange(oldSelection[0], oldSelection[1] ?? oldSelection[0]);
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

function numberInStorageUnits(input: HTMLInputElement, scale: number) {
  if (scale === 1) return input.valueAsNumber;
  const decimal = input.value.trim()
    .replace(/[０-９＋－]/g, character => String.fromCharCode(character.charCodeAt(0) - 0xfee0))
    .replace(/[,，．。]/g, ".");
  if (!/^[+-]?(?:\d+\.?\d*|\.\d+)$/.test(decimal)) return NaN;
  return Number(`${decimal}e${Math.log10(scale)}`);
}

function commitNumber(key: string, raw: number) {
  if (!Number.isFinite(raw)) { syncSettingControl(key); return; }
  const { min, max } = numberBounds(key);
  const previous = currentConfigValue(key);
  const value = String(Math.min(max, Math.max(min, Math.round(raw))));
  applySettingValue(key, value);
  if (value !== previous) void save(key, value, previous);
}

function bind() {
  root.querySelector<HTMLDetailsElement>('[data-expanded="input"]')?.addEventListener("toggle", event => {
    advancedInputOpen = (event.currentTarget as HTMLDetailsElement).open;
  });
  const search = root.querySelector<HTMLInputElement>("#settings-search")!;
    search.addEventListener("input", () => {
    searchQuery = search.value;
    const results = root.querySelector<HTMLElement>("#search-results")!;
    results.innerHTML = searchResultMarkup();
    results.hidden = !searchQuery.trim();
    search.setAttribute("aria-expanded", String(Boolean(searchQuery.trim())));
  });
  search.addEventListener("keydown", (event) => {
    if (输入法处理(event)) return;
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
  root.querySelectorAll<HTMLButtonElement>("[data-page]").forEach(button => button.addEventListener("click", () => {
    navigate(button.dataset.page as SettingsPage);
  }));
  root.querySelector<HTMLButtonElement>("#toggle-navigation")?.addEventListener("click", event => {
    const button = event.currentTarget as HTMLButtonElement;
    navigationOpen = !navigationOpen;
    button.setAttribute("aria-expanded", String(navigationOpen));
    root.querySelector<HTMLElement>(".shell")!.dataset.navOpen = String(navigationOpen);
    if (navigationOpen) root.querySelector<HTMLButtonElement>(".nav-item[aria-current]")?.focus();
  });
  root.querySelector<HTMLElement>("#settings-navigation")?.addEventListener("keydown", event => {
    if (event.key !== "Escape" || !navigationOpen || 输入法处理(event)) return;
    root.querySelector<HTMLButtonElement>("#toggle-navigation")?.click();
    root.querySelector<HTMLButtonElement>("#toggle-navigation")?.focus();
  });
  root.querySelector<HTMLButtonElement>("#manual-update")?.addEventListener("click", () => void checkForUpdate());
  root.querySelector<HTMLButtonElement>("#open-update-installer")?.addEventListener("click", () => void openUpdateInstaller());
  root.querySelectorAll<HTMLSelectElement>("select[data-key]").forEach((element) => element.addEventListener("change", () => {
    const key = element.dataset.key!;
    if (Object.hasOwn(shortcutSettingLabels, key)) supersedeShortcutReset(key);
    const previous = persistedValues.get(key) ?? currentConfigValue(key) ?? "";
    const property = selectProperties[key];
    if (key === "SettingsTheme") settings.settingsTheme = element.value;
    else if (key === "SettingsAccent") settings.settingsAccent = element.value;
    else if (property) (settings as unknown as Record<string, unknown>)[property] = element.value;
    document.documentElement.dataset.theme = settings.settingsTheme.toLowerCase();
    document.documentElement.dataset.accent = settings.settingsAccent.toLowerCase();
    if (key === "InputScheme") render();
    void save(key, element.value, previous);
  }));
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
    if (key === "BetaUpdates" && updateState.kind !== "checking") {
      updateState = { kind: "idle" };
      refreshUpdatePage("#setting-BetaUpdates");
    }
  }));
  root.querySelectorAll<HTMLInputElement>("input[data-segment-key]").forEach(option => option.addEventListener("change", () => {
    if (!option.checked) return;
    const key = option.dataset.segmentKey!;
    const previous = currentConfigValue(key);
    applySettingValue(key, option.value);
    void save(key, option.value, previous);
  }));
  root.querySelectorAll<HTMLButtonElement>("[data-step]").forEach(button => button.addEventListener("click", () => {
    const key = button.dataset.target!;
    commitNumber(key, Number(currentConfigValue(key)) + Number(button.dataset.step));
  }));
  root.querySelectorAll<HTMLInputElement>("input[data-number]").forEach(input => {
    const key = input.dataset.number!;
    const { scale, increment } = numberPresentation(key);
    if (scale !== 1) {
      const { min, max } = numberBounds(key);
      input.addEventListener("input", () => {
        const edited = numberInStorageUnits(input, scale);
        if (Number.isInteger(edited) && edited >= min && edited <= max) {
          input.setAttribute("aria-valuenow", String(edited / scale));
        } else {
          input.removeAttribute("aria-valuenow");
        }
      });
    }
    input.addEventListener("change", () => {
      const value = numberInStorageUnits(input, scale);
      if (scale !== 1 && !Number.isInteger(value)) {
        syncSettingControl(key);
        status(t("status.numberPrecision"));
        return;
      }
      commitNumber(key, value);
    });
    input.addEventListener("keydown", event => {
      if (输入法处理(event)) return;
      if (event.key === "Enter") input.blur();
      if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
      event.preventDefault();
      const raw = numberInStorageUnits(input, scale);
      const useEdited = scale === 1 ? Number.isFinite(raw) : Number.isInteger(raw);
      const base = useEdited ? Math.round(raw) : Number(currentConfigValue(key));
      commitNumber(key, base + (event.key === "ArrowUp" ? increment : -increment));
    });
  });
  root.querySelector<HTMLSelectElement>("#locale")?.addEventListener("change", event => {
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
  const windowsWords = root.querySelector<HTMLElement>(".windows-word-list");
  if (windowsWords) bindWindowsWordList(windowsWords);
  root.querySelector<HTMLElement>("#word-list:not(.windows-word-list)")?.addEventListener("click", (event) => {
    const word = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-remove-word]")?.dataset.removeWord;
    if (word === undefined) return;
    void editWords({ kind: "delete", word });
  });
  root.querySelector<HTMLButtonElement>("#undo-word-delete")?.addEventListener("click", () => {
    if (removedWord) void editWords({ kind: "restore", ...removedWord });
  });
  root.querySelector<HTMLInputElement>("#new-word")?.addEventListener("input", event => {
    newWordDraft = (event.currentTarget as HTMLInputElement).value;
  });
  root.querySelector<HTMLInputElement>("#new-code")?.addEventListener("input", event => {
    newCodeDraft = (event.currentTarget as HTMLInputElement).value;
  });
  root.querySelector<HTMLFormElement>(".word-form")?.addEventListener("submit", event => {
    event.preventDefault();
    if (pending.has("CustomWords") || retryWordEdit || 清理已保存词条草稿()) return;
    const word = newWordDraft.trim();
    const code = newCodeDraft.trim();
    if (!word || /[\t\r\n]/.test(word) || /[\t\r\n]/.test(code)) {
      wordEditStatus("status.wordRequired");
      return;
    }
    wordEditStatus("");
    void editWords({ kind: "add", word, code }, () => {
      待清理词条草稿 = () => {
        if (newWordDraft.trim() !== word || newCodeDraft.trim() !== code) return false;
        newWordDraft = ""; newCodeDraft = "";
        const wordInput = root.querySelector<HTMLInputElement>("#new-word");
        const codeInput = root.querySelector<HTMLInputElement>("#new-code");
        if (wordInput && codeInput) {
          wordInput.value = "";
          codeInput.value = "";
          if (event.target instanceof HTMLElement && event.target.contains(document.activeElement)) wordInput.focus();
        }
        return true;
      };
      清理已保存词条草稿();
    });
  });
  bindDictionarySourceActions();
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
  root.querySelector<HTMLInputElement>("#word-file")?.addEventListener("change", event => {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = "";
    if (file) void importWords(file);
  });
  root.querySelector<HTMLButtonElement>("#export-words")?.addEventListener("click", () => void exportWords());
  root.querySelector<HTMLButtonElement>("#open-custom-words")?.addEventListener("click", async event => {
    const 打开按钮 = event.currentTarget as HTMLButtonElement;
    打开按钮.disabled = true;
    try {
      await invoke("open_custom_words_in_editor");
      wordEditorOpened = true;
      if (document.hasFocus()) refreshWordsAfterEditor();
    } catch {
      status(t("status.openCustomWordsFailed"));
    } finally {
      打开按钮.disabled = false;
    }
  });
  root.querySelector<HTMLButtonElement>("#cancel-word-import")?.addEventListener("click", () => {
    const reason = saveFailures.get("CustomWords")?.reason;
    if (pending.has("CustomWords") || !retryableWordImportError(reason)) return;
    const version = wordImportVersion;
    retryWordEdit = undefined;
    saveFailures.delete("CustomWords");
    wordImportStatus("", version);
    if (reason !== "custom-word-import-conflict") {
      renderStatus();
      root.querySelector<HTMLButtonElement>("#import-words")?.focus();
      return;
    }
    void queueWordOperation(async () => {
      try {
        await reloadCustomWords();
        refreshWordList();
      } catch {
        wordImportStatus(t("status.reloadWordsFailed"), version);
      }
    }).then(() => {
      if (document.activeElement === document.body) root.querySelector<HTMLButtonElement>("#import-words")?.focus();
    });
  });
}

function exportWords() {
  if (wordExportJob || pending.has("CustomWords")) return;
  const setMessage = (message: string) => {
    wordExportMessage = message;
    const node = root.querySelector<HTMLElement>("#word-export-status");
    if (node) node.textContent = message;
  };
  setMessage(t("status.exporting"));
  wordExportJob = invoke<string>("export_custom_words").then(name => {
    setMessage(t("status.exportSaved").replace("{file}", name));
  }).catch(error => {
    wordExportFailureVersion += 1;
    const invalidCode = /^invalid-backup-code:(\d+)$/.exec(String(error));
    setMessage(invalidCode
      ? t("status.exportInvalidCode").replace("{line}", invalidCode[1]!)
      : t("status.exportFailed"));
  }).finally(() => {
    wordExportJob = undefined;
    renderStatus();
  });
  renderStatus();
}

function importWords(file: File) {
  if (pending.has("CustomWords") || retryWordEdit) return;
  const version = ++wordImportVersion;
  const run = async () => {
    wordImportsInFlight += 1;
    retryWordEdit = undefined;
    saveFailures.delete("CustomWords");
    wordImportStatus("", version);
    try {
      if (file.size > MAX_CUSTOM_WORD_IMPORT_BYTES && !await isCustomWordBackup(file)) {
        wordImportStatus(t("status.importTooLarge"), version);
        return;
      }
      const contents = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
      const snapshot = await invoke<CustomWordsSnapshot>("import_custom_words", {
        contents: contents.replace(/^\uFEFF/, ""),
      });
      replaceCustomWords(snapshot);
      saveMessage = t("status.saved");
      refreshWordList();
    } catch (error) {
      const message = String(error || "");
      if (retryableWordImportError(message)) {
        // Keep the File, so large imports do not retain another decoded copy.
        retryWordEdit = run;
        saveFailures.set("CustomWords", { value: "", reason: message });
        saveMessage = "";
        wordImportStatus(t(message === "custom-word-import-conflict" ? "status.importConflict" : "status.importWriteFailed"), version);
      } else if (message === "custom-word-import-read") {
        wordImportStatus(t("status.importReadFailed"), version);
      } else if (message.startsWith("frequency-too-long:")) {
        wordImportStatus(t("status.importFrequencyTooLong").replace("{line}", message.slice("frequency-too-long:".length)), version);
      } else if (message.startsWith("invalid-backup-code:")) {
        wordImportStatus(t("status.importInvalidBackupCode").replace("{line}", message.slice("invalid-backup-code:".length)), version);
      } else if (message.includes("empty-import")) {
        wordImportStatus(t("status.importEmpty"), version);
      } else {
        wordImportStatus(t("status.importFailed"), version);
      }
    } finally {
      wordImportsInFlight -= 1;
    }
  };
  return queueWordOperation(run);
}

async function isCustomWordBackup(file: Blob): Promise<boolean> {
  // 最长前缀包含 UTF-8 BOM 和 CRLF，两者都在 Rust 导入器接受的格式内。
  const bytes = await file.slice(0, CUSTOM_WORD_BACKUP_HEADER.length + 5).arrayBuffer();
  const firstLine = new TextDecoder().decode(bytes).split(/\r?\n/, 1)[0];
  return firstLine === CUSTOM_WORD_BACKUP_HEADER;
}

function wordEditStatus(messageKey: string) {
  wordEditMessage = messageKey;
  const node = root.querySelector<HTMLElement>("#word-edit-status");
  if (node) node.textContent = messageKey ? t(messageKey) : "";
}

function refreshWordList() {
  if (currentPage !== "words") return;
  const list = root.querySelector<HTMLElement>("#word-list");
  if (!list) return;
  const focused = document.activeElement;
  const focusedWord = focused instanceof HTMLButtonElement && list.contains(focused)
    ? focused.dataset.removeWord : undefined;
  const count = root.querySelector<HTMLElement>("#word-count");
  if (count) count.textContent = `${t("group.customWords")} (${customWords.length})`;
  if (settings.platform === "windows") {
    sizeWindowsWordList(list);
    scrollWindowsWordList(list, windowsWordScroll);
    paintWindowsWordList(list);
  } else {
    list.innerHTML = wordListMarkup();
  }
  const search = root.querySelector<HTMLElement>(".word-search");
  if (search) search.hidden = customWords.length <= 8;
  const undo = root.querySelector<HTMLButtonElement>("#undo-word-delete");
  if (undo) undo.hidden = !removedWord;
  const wordEditingUnavailable = pending.has("CustomWords") || Boolean(retryWordEdit);
  list.querySelectorAll<HTMLButtonElement>("[data-remove-word]").forEach(button => { button.disabled = wordEditingUnavailable; });
  if (focusedWord !== undefined) {
    const original = list.querySelector<HTMLButtonElement>(`[data-remove-word="${CSS.escape(focusedWord)}"]:not(:disabled)`);
    (original ?? root.querySelector<HTMLElement>(".word-search:not([hidden]) input") ?? list)
      .focus({ preventScroll: true });
  }
}

function queueWordOperation(run: () => Promise<void>) {
  const versionOperation = ++wordOperationVersion;
  pending.add("CustomWords");
  renderStatus();
  const operation = wordWriteQueue.then(run).finally(() => {
    if (versionOperation === wordOperationVersion) pending.delete("CustomWords");
    renderStatus();
  });
  wordWriteQueue = operation;
  return operation;
}

function replaceCustomWords(snapshot: CustomWordsSnapshot) {
  customWords = snapshot.rows;
  customWordsRevision = snapshot.revision;
  windowsWordSelection = -1;
}

async function reloadCustomWords(knownRevision: string | null = null) {
  const snapshot = await invoke<CustomWordsSnapshot | null>("load_custom_words", { knownRevision });
  if (!snapshot) return false;
  replaceCustomWords(snapshot);
  return true;
}

function refreshWordsAfterEditor() {
  if (!wordEditorOpened || wordEditorRefreshing || currentPage !== "words") return;
  wordEditorRefreshing = true;
  // 与已有编辑串行，但只读刷新不禁用按钮，以免打断键盘焦点。
  wordWriteQueue = wordWriteQueue.then(async () => {
    try {
      if (await reloadCustomWords(customWordsRevision)) refreshWordList();
    } catch {
      wordEditStatus("status.reloadWordsFailed");
    }
  }).finally(() => { wordEditorRefreshing = false; });
}

window.addEventListener("focus", refreshWordsAfterEditor);

function editWords(edit: CustomWordEdit, onSaved?: () => void) {
  const run = async () => {
    if (retryWordEdit && retryWordEdit !== run) return;
    try {
      const result = await invoke<CustomWordEditResult>("edit_custom_words", { edit });
      wordEditStatus("");
      const requiresReload = !result.sourceRevision || result.sourceRevision !== customWordsRevision;
      replaceCustomWords({
        rows: customWords.filter(entry => entry.word !== edit.word).concat(result.rows),
        revision: requiresReload ? null : result.revision,
      });
      if (requiresReload) {
        try {
          await reloadCustomWords();
        } catch {
          wordEditStatus("status.wordReloadAfterEditFailed");
        }
      }
      if (edit.kind === "delete" && result.removed.length && settings.platform !== "windows") removedWord = { word: edit.word, lines: result.removed };
      else if (removedWord?.word === edit.word) removedWord = undefined;
      retryWordEdit = undefined;
      saveFailures.delete("CustomWords");
      saveMessage = t("status.saved");
      onSaved?.();
      refreshWordList();
    } catch (error) {
      if (error === "custom-word-code-required" || error === "custom-word-code-invalid") {
        wordEditStatus(error === "custom-word-code-required" ? "status.wordCodeRequired" : "status.wordCodeInvalid");
        root.querySelector<HTMLInputElement>("#new-code")?.focus();
        return;
      }
      if (error === "custom-word-edit-conflict") {
        if (edit.kind === "delete" && edit.expectedRevision) {
          retryWordEdit = undefined;
          saveFailures.delete("CustomWords");
          saveMessage = "";
          windowsWordSelection = -1;
          customWordsRevision = null;
          try {
            await reloadCustomWords();
            wordEditStatus("status.wordDeleteReselect");
          } catch {
            wordEditStatus("status.wordDeleteReloadFailed");
          }
          refreshWordList();
          return;
        }
        wordEditStatus("status.wordEditConflict");
      }
      retryWordEdit = run;
      saveFailures.set("CustomWords", { value: "", reason: String(error || "") });
      saveMessage = "";
    }
  };
  return queueWordOperation(run);
}

async function start() {
  try {
    const [settingsResult, wordsResult, statsResult, policyResult, defaultsResult] = await Promise.allSettled([
      invoke<Settings>("load_settings"),
      reloadCustomWords(),
      invoke<StatsReport>("load_stats"),
      invoke<{ networkAllowed: boolean }>("network_policy"),
      invoke<Settings>("default_settings"),
    ]);
    networkAllowed = policyResult.status === "fulfilled" && policyResult.value.networkAllowed;
    if (defaultsResult.status === "fulfilled") defaults = defaultsResult.value;
    if (settingsResult.status === "fulfilled") settings = settingsResult.value;
    else if (defaults) settings = structuredClone(defaults);
    else throw settingsResult.reason;
    if (wordsResult.status === "rejected") wordEditMessage = "status.wordLoadFailed";
    if (statsResult.status === "fulfilled") statsReport = statsResult.value;
    rememberLoadedValues();
    const storedPage = localStorage.getItem("wowtype.settings.page") ?? "";
    const previousPages: Record<string, SettingsPage> = { emoji: "input", voice: "tools", translate: "tools", clipboard: "personalData", stats: "personalData" };
    const savedPage = previousPages[storedPage] ?? storedPage as SettingsPage;
    if (savedPage && Object.hasOwn(pageContent, savedPage)) currentPage = savedPage;
    installCloseGuard();
    render();
    void invoke<string>("installed_version").catch(() => "").then(version => {
      installedVersion ??= version;
      refreshUpdatePage();
    });
    void invoke<DictionarySource[]>("dictionary_sources").catch(() => []).then(sources => {
      dictionarySources = sources;
      const content = root.querySelector<HTMLElement>("#dictionary-source-content");
      if (content) {
        content.innerHTML = dictionarySourceMarkup();
        bindDictionarySourceActions();
      }
    });
  } catch {
    root.innerHTML = `<main class="startup-error"><h1>${t("status.loadFailedTitle")}</h1><p>${t("status.loadFailed")}</p></main>`;
  }
}

function installCloseGuard() {
  void getCurrentWindow().onCloseRequested((event) => {
    if (allowWindowClose || (pending.size === 0 && wordImportsInFlight === 0 && !wordExportJob && saveFailures.size === 0)) return;
    event.preventDefault();
    if (closeGuardBusy) return;
    closeGuardBusy = true;
    const importFailuresAtClose = wordImportFailureVersion;
    const exportFailuresAtClose = wordExportFailureVersion;
    const drain = async () => {
      while (pending.size || wordImportsInFlight > 0 || wordExportJob) {
        await Promise.all([...writeQueues.values(), wordWriteQueue, wordExportJob]);
      }
      if (wordImportFailureVersion > importFailuresAtClose && wordImportMessage &&
          !(await confirmAction(t("confirm.closeAfterImportError")))) {
        closeGuardBusy = false;
        return;
      }
      if (wordExportFailureVersion > exportFailuresAtClose &&
          !(await confirmAction(t("confirm.closeAfterExportError")))) {
        closeGuardBusy = false;
        return;
      }
      if (saveFailures.size && !(await confirmAction(t("status.discardFailed")))) {
        closeGuardBusy = false;
        return;
      }
      closeGuardBusy = false;
      if (pending.size === 0 && wordImportsInFlight === 0 && !wordExportJob) {
        allowWindowClose = true;
        await getCurrentWindow().close();
      }
    };
    void drain();
  });
}
void start();
