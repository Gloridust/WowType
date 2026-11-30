import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { canonicalTag, languageOptionNames, messagesFor, systemLocale } from "./locale";
import "./styles.css";

type Settings = {
  layout: string; pageSize: number; fontSize: number; arrowKeys: string;
  pageKeysMinusEqual: boolean; pageKeysBracket: boolean; pageKeysCommaPeriod: boolean;
  pageKeysTab: boolean; selectKeys: string; pickChar: boolean; association: boolean;
  inputScheme: string; shuangpinScheme: string; shuangpinShowKeys: boolean; shuangpinAbbrev: boolean;
  wubiAutoCommit: boolean; wubiHint: boolean; shiftToggle: string; initialMode: string; windowMode: string;
  traditional: boolean; punctuationStyle: string; fuzzy: boolean; fuzzyPairs: Record<string, boolean>;
  typoCorrection: boolean; rareExtChars: boolean; inlineSpaceSeparator: boolean;
  emojiSuggest: boolean; emojiKey: string;
  voice: boolean; voiceKey: string; voiceSilenceTimeout: number; voiceCopy: boolean;
  typingStats: boolean;
  settingsTheme: string; settingsAccent: string; fontSizeEditable: boolean; platform: string;
};
type CustomWord = { code: string; word: string };
type StatsReport = { enabled: boolean; days: Array<{date:string;chars:number;activeMs:number}>; totalChars:number; activeMs:number };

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
let currentPage: "candidates" | "input" | "emoji" | "voice" | "words" | "stats" = "candidates";
let customWords: CustomWord[] = [];
let statsReport: StatsReport = { enabled: false, days: [], totalChars: 0, activeMs: 0 };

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
  root.querySelectorAll<HTMLElement>(".select-control.open").forEach((item) => {
    item.classList.remove("open");
    item.querySelector(".select-trigger")?.setAttribute("aria-expanded", "false");
  });
});

root.addEventListener("keydown", (event) => {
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

const options = (values: Array<[string, string]>, selected: string) => values.map(([value, label]) =>
  `<option value="${escape(value)}" ${value === selected ? "selected" : ""}>${escape(t(label))}</option>`).join("");

function dropdown(id: string, key: string, label: string, values: Array<[string, string]>, selected: string, compact = false) {
  const selectedLabel = values.find(([value]) => value === selected)?.[1] ?? selected;
  const accessibleLabel = t(label);
  return `<span class="select-control ${compact ? "compact-select" : ""}">
    <select ${id ? `id="${id}"` : ""} ${key ? `data-key="${key}"` : ""} tabindex="-1" aria-hidden="true">${options(values, selected)}</select>
    <button type="button" class="select-trigger" aria-label="${escape(accessibleLabel)}" aria-haspopup="listbox" aria-expanded="false">${escape(t(selectedLabel))}${icon("expand_more")}</button>
    <span class="select-menu" role="listbox" aria-label="${escape(accessibleLabel)}" hidden>${values.map(([value, optionLabel]) => `<button type="button" class="select-option" role="option" data-value="${escape(value)}" aria-selected="${value === selected}">${escape(t(optionLabel))}</button>`).join("")}</span>
  </span>`;
}

function selectRow(key: string, label: string, help: string, values: Array<[string, string]>, selected: string) {
  return `<label class="setting-row"><span class="row-copy"><span class="row-title">${t(label)}</span>${help ? `<span class="row-help">${t(help)}</span>` : ""}</span><span class="control-wrap">${dropdown("", key, label, values, selected)}</span></label>`;
}

function switchRow(key: string, label: string, checked: boolean, help = "") {
  return `<label class="setting-row switch-row"><span class="row-copy"><span class="row-title">${t(label)}</span>${help ? `<span class="row-help">${t(help)}</span>` : ""}</span><span class="control-wrap"><input class="switch" type="checkbox" data-key="${key}" aria-label="${t(label)}" ${checked ? "checked" : ""}><span class="switch-visual" aria-hidden="true"></span></span></label>`;
}

function numberRow(key: string, label: string, help: string, value: number, min: number, max: number, disabled = false) {
  return `<div class="setting-row number-row"><span class="row-copy"><span class="row-title">${t(label)}</span>${help ? `<span class="row-help">${t(help)}</span>` : ""}</span><span class="control-wrap stepper"><button type="button" data-step="-1" data-target="${key}" aria-label="${t("action.decrease")}" ${disabled || value <= min ? "disabled" : ""}>${icon("remove")}</button><output aria-live="polite">${value}</output><button type="button" data-step="1" data-target="${key}" aria-label="${t("action.increase")}" ${disabled || value >= max ? "disabled" : ""}>${icon("add")}</button></span></div>`;
}

function candidatesPage() {
  return `<section class="card"><h2>${icon("view_agenda")}<span>${t("group.layout")}</span></h2>
    ${selectRow("CandidateLayout", "field.layout", "", [["Horizontal","option.horizontal"],["Vertical","option.vertical"]], settings.layout)}
    ${numberRow("PageSize", "field.pageSize", "", settings.pageSize, 3, 9)}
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
  </section>`;
}

function inputPage() {
  const fuzzyKeys: Array<[string, string]> = [["FuzzyZh","z / zh"],["FuzzyCh","c / ch"],["FuzzySh","s / sh"],["FuzzyNL","n / l"],["FuzzyFH","f / h"],["FuzzyRL","r / l"],["FuzzyAn","an / ang"],["FuzzyEn","en / eng"],["FuzzyIn","in / ing"],["FuzzyIan","ian / iang"],["FuzzyUan","uan / uang"],["FuzzyUn","un / ong"],["FuzzyAnAi","an / ai"],["FuzzyHuangWang","huang / wang"],["FuzzyUnIong","un / iong"],["FuzzyEngOng","eng / ong"]];
  return `<section class="card"><h2>${icon("keyboard")}<span>${t("group.scheme")}</span></h2>
    ${selectRow("InputScheme", "field.inputScheme", "help.inputScheme", [["Quanpin","option.quanpin"],["Shuangpin","option.shuangpin"],["Wubi86","option.wubi"]], settings.inputScheme)}
    ${settings.inputScheme === "Shuangpin" ? `${selectRow("ShuangpinScheme","field.shuangpinScheme","help.shuangpinScheme",[["Ziranma","option.ziranma"],["Xiaohe","option.xiaohe"],["Microsoft","option.microsoft"],["Sogou","option.sogou"],["ABC","option.abc"],["Ziguang","option.ziguang"],["PinyinJiajia","option.pinyinJiajia"]],settings.shuangpinScheme)}${switchRow("ShuangpinShowKeys","switch.shuangpinShowKeys",settings.shuangpinShowKeys)}${switchRow("ShuangpinAbbrev","switch.shuangpinAbbrev",settings.shuangpinAbbrev)}` : ""}
    ${settings.inputScheme === "Wubi86" ? `${switchRow("WubiAutoCommit","switch.wubiAutoCommit",settings.wubiAutoCommit)}${switchRow("WubiHint","switch.wubiHint",settings.wubiHint)}` : ""}
  </section>
  <section class="card"><h2>${icon("tune")}<span>${t("group.inputBehavior")}</span></h2>
    ${selectRow("ShiftToggle","field.shiftToggle","help.shiftToggle",[["Both","option.bothShifts"],["Left","option.leftShift"],["Right","option.rightShift"],["Off","option.off"]],settings.shiftToggle)}
    ${selectRow("InitialMode","field.initialMode","",[["Chinese","option.chinese"],["English","option.english"],["Last","option.lastUsed"]],settings.initialMode)}
    ${selectRow("WindowMode","field.windowMode","help.windowMode",[["Same","option.sameAsInput"],["Chinese","option.chinese"],["English","option.english"]],settings.windowMode)}
    ${switchRow("Traditional","switch.traditional",settings.traditional)}
    ${selectRow("PunctuationStyle","field.punctuationStyle","",[["Fullwidth","option.fullwidth"],["Halfwidth","option.halfwidth"]],settings.punctuationStyle)}
  </section>
  <section class="card"><h2>${icon("spellcheck")}<span>${t("group.fuzzy")}</span></h2>
    ${switchRow("Fuzzy","switch.fuzzy",settings.fuzzy)}
    ${settings.fuzzy ? fuzzyKeys.map(([key,label])=>switchRow(key,`fuzzy.${key}`,settings.fuzzyPairs[key] ?? false)).join("") : ""}
    ${switchRow("TypoCorrection","switch.typoCorrection",settings.typoCorrection)}
  </section>
  <section class="card"><h2>${icon("more_horiz")}<span>${t("group.advancedInput")}</span></h2>
    ${switchRow("RareExtChars","switch.rareExtChars",settings.rareExtChars)}
    ${switchRow("InlineSpaceSeparator","switch.inlineSpaceSeparator",settings.inlineSpaceSeparator)}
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

function wordsPage() {
  const query = (document.querySelector<HTMLInputElement>("#word-search")?.value ?? "").trim().toLocaleLowerCase(locale);
  const visible = [...customWords].reverse().filter(({ code, word }) =>
    !query || word.toLocaleLowerCase(locale).includes(query) || code.replaceAll(" ", "").toLocaleLowerCase(locale).includes(query.replaceAll(" ", "")));
  return `<section class="card"><h2>${icon("playlist_add")}<span>${t("group.addWord")}</span></h2>
    <p class="card-intro">${t("help.customWords")}</p>
    <div class="word-form"><label><span>${t("field.word")}</span><input id="new-word" type="text" maxlength="512" autocomplete="off"></label>
    <label><span>${t("field.wordCode")}</span><input id="new-code" type="text" maxlength="128" autocomplete="off"></label>
    <button id="add-word" type="button">${icon("add")}<span>${t("action.add")}</span></button></div></section>
    <section class="card"><div class="card-heading"><h2>${icon("menu_book")}<span>${t("group.customWords")} (${customWords.length})</span></h2><div class="word-actions"><button type="button" id="import-words">${icon("file_upload")}<span>${t("action.import")}</span></button><button type="button" id="export-words">${icon("file_download")}<span>${t("action.export")}</span></button><input id="word-file" type="file" accept=".tsv,.txt,text/plain" hidden></div></div>
    <label class="word-search">${icon("search")}<input id="word-search" type="search" placeholder="${t("field.searchWords")}" aria-label="${t("field.searchWords")}"></label>
    <div class="word-list">${visible.length ? visible.slice(0, 500).map(({code, word}) =>
      `<div class="word-item"><span class="word-item-copy"><span class="row-title">${escape(word.replaceAll("\\n", "↵"))}</span><span class="row-help">${escape(code)}</span></span><button type="button" class="icon-button" data-remove-word="${escape(word)}" aria-label="${t("action.delete")}">${icon("delete")}</button></div>`
    ).join("") : `<p class="empty-state">${t(customWords.length ? "status.noSearchMatches" : "status.noCustomWords")}</p>`}</div>
    </section>`;
}

function statsPage() {
  const number = (value: number) => new Intl.NumberFormat(locale).format(value);
  const activeMinutes = Math.floor(statsReport.activeMs / 60_000);
  const maxChars = Math.max(1, ...statsReport.days.map((day) => day.chars));
  const rows = statsReport.days.map(({date, chars, activeMs}) => {
    const day = new Intl.DateTimeFormat(locale, { dateStyle: "medium" }).format(new Date(date + "T12:00:00"));
    const minutes = Math.floor(activeMs / 60_000);
    const width = Math.round(chars / maxChars * 100);
    return `<div class="stats-day"><span>${escape(day)}</span><div class="stats-bar"><i style="width:${width}%"></i></div><strong>${number(chars)}</strong><span class="row-help">${t("label.activeMinutes").replace("{minutes}", number(minutes))}</span></div>`;
  }).join("");
  return `<section class="card"><h2>${icon("bar_chart")}<span>${t("group.typingStats")}</span></h2>
    ${switchRow("TypingStats", "switch.typingStats", statsReport.enabled, "help.typingStats")}
    <div class="stats-summary"><div><span>${t("field.totalCharacters")}</span><strong>${number(statsReport.totalChars)}</strong></div><div><span>${t("field.activeTime")}</span><strong>${t("format.minutes").replace("{minutes}", number(activeMinutes))}</strong></div></div>
    <p class="card-intro">${t("help.statsPrivacy")}</p>
    <button type="button" id="clear-stats" class="text-button" ${statsReport.days.length ? "" : "disabled"}>${icon("delete")}<span>${t("action.clearStats")}</span></button>
  </section><section class="card"><h2>${icon("calendar_month")}<span>${t("group.dailyStats")}</span></h2>
    <div class="stats-days">${rows || `<p class="empty-state">${t("status.noStats")}</p>`}</div></section>`;
}

function render() {
  text = messagesFor(locale);
  const isMac = settings.platform === "macos";
  const pageKeys = {
    candidates: { title: "page.candidates.title", description: "page.candidates.description" },
    input: { title: "page.input.title", description: "page.input.description" },
    emoji: { title: "page.emoji.title", description: "page.emoji.description" },
    voice: { title: "page.voice.title", description: "page.voice.description" },
    words: { title: "page.words.title", description: "page.words.description" },
    stats: { title: "page.stats.title", description: "page.stats.description" },
  }[currentPage];
  document.documentElement.lang = canonicalTag(locale);
  root.innerHTML = `<div class="window">
    <header class="titlebar" data-tauri-drag-region>
      <div class="brand" data-tauri-drag-region><img src="/wowtype.png" alt=""><span>${t("app.name")}</span></div>
      <div class="title-actions" data-tauri-drag-region="false">
        <div class="compact-field" title="${t("field.theme")}">${icon("contrast")}${dropdown("theme", "", "field.theme", [["System","option.system"],["Light","option.light"],["Dark","option.dark"]], settings.settingsTheme, true)}</div>
        <div class="compact-field" title="${t("field.accent")}">${icon("palette")}${dropdown("accent", "", "field.accent", [["Green","accent.Green"],["Blue","accent.Blue"],["Purple","accent.Purple"],["Orange","accent.Orange"],["Pink","accent.Pink"]], settings.settingsAccent, true)}</div>
        <div class="compact-field language-field" title="Language">${icon("language")}<span class="compact-label">Language</span>${dropdown("locale", "", "field.language", [["system","System Default"], ...localeChoices.map((tag) => [tag, languageOptionNames()[tag] ?? tag] as [string, string])], manualLanguage, true)}</div>
        ${isMac ? "" : `<div class="window-buttons"><button data-window="minimize" aria-label="${t("window.minimize")}" title="${t("window.minimize")}">${icon("remove")}</button><button data-window="maximize" aria-label="${t("window.maximize")}" title="${t("window.maximize")}">${icon("crop_square")}</button><button data-window="close" aria-label="${t("window.close")}" title="${t("window.close")}">${icon("close")}</button></div>`}
      </div>
    </header>
    <div class="shell">
      <aside class="sidebar"><div class="sidebar-caption">${t("nav.settings")}</div>
        <button class="nav-item ${currentPage === "candidates" ? "active" : ""}" data-page="candidates" ${currentPage === "candidates" ? 'aria-current="page"' : ""}>${icon("tune")}<span>${t("nav.candidates")}</span></button>
        <button class="nav-item ${currentPage === "input" ? "active" : ""}" data-page="input" ${currentPage === "input" ? 'aria-current="page"' : ""}>${icon("keyboard")}<span>${t("nav.input")}</span></button>
        <button class="nav-item ${currentPage === "emoji" ? "active" : ""}" data-page="emoji" ${currentPage === "emoji" ? 'aria-current="page"' : ""}>${icon("emoji_emotions")}<span>${t("nav.emoji")}</span></button>
        <button class="nav-item ${currentPage === "voice" ? "active" : ""}" data-page="voice" ${currentPage === "voice" ? 'aria-current="page"' : ""}>${icon("mic")}<span>${t("nav.voice")}</span></button>
        <button class="nav-item ${currentPage === "words" ? "active" : ""}" data-page="words" ${currentPage === "words" ? 'aria-current="page"' : ""}>${icon("menu_book")}<span>${t("nav.words")}</span></button>
        <button class="nav-item ${currentPage === "stats" ? "active" : ""}" data-page="stats" ${currentPage === "stats" ? 'aria-current="page"' : ""}>${icon("bar_chart")}<span>${t("nav.stats")}</span></button>
      </aside>
      <main class="content"><div class="page-heading"><div><h1>${t(pageKeys.title)}</h1><p>${t(pageKeys.description)}</p></div><span id="save-status" role="status" aria-live="polite"></span></div>
        ${currentPage === "candidates" ? candidatesPage() : currentPage === "input" ? inputPage() : currentPage === "emoji" ? emojiPage() : currentPage === "voice" ? voicePage() : currentPage === "words" ? wordsPage() : statsPage()}
      </main>
    </div>
  </div>`;
  document.documentElement.dataset.theme = settings.settingsTheme.toLowerCase();
  document.documentElement.dataset.accent = settings.settingsAccent.toLowerCase();
  root.classList.toggle("mac-shell", isMac);
  bind();
  void refreshMaximizeButton();
}

async function save(key: string, value: string) {
  pending.add(key);
  status(t("status.saving"));
  try {
    await invoke("save_setting", { key, value });
    pending.delete(key);
    status(pending.size ? t("status.saving") : t("status.saved"));
  } catch {
    pending.delete(key);
    status(t("status.saveFailed"));
  }
}
function status(value: string) { const node = document.querySelector<HTMLElement>("#save-status"); if (node) node.textContent = value; }

function bind() {
  root.querySelectorAll<HTMLButtonElement>("[data-page]").forEach((button) => button.addEventListener("click", () => {
    currentPage = button.dataset.page as "candidates" | "input" | "emoji" | "voice" | "words" | "stats";
    render();
  }));
  root.querySelectorAll<HTMLSelectElement>("select[data-key]").forEach((element) => element.addEventListener("change", () => {
    const key = element.dataset.key!;
    const property = ({ CandidateLayout: "layout", ArrowKeys: "arrowKeys", SelectKeys: "selectKeys", InputScheme: "inputScheme", ShuangpinScheme: "shuangpinScheme", ShiftToggle: "shiftToggle", InitialMode: "initialMode", WindowMode: "windowMode", PunctuationStyle: "punctuationStyle", EmojiKey: "emojiKey", VoiceKey: "voiceKey", VoiceSilenceTimeout: "voiceSilenceTimeout" } as Record<string, string>)[key];
    if (key === "VoiceSilenceTimeout") settings.voiceSilenceTimeout = Number(element.value);
    if (property) (settings as unknown as Record<string, unknown>)[property] = element.value;
    if (key === "InputScheme") { render(); }
    void save(key, element.value);
  }));
  root.querySelectorAll<HTMLInputElement>(".switch[data-key]").forEach((element) => element.addEventListener("change", () => {
    const key = element.dataset.key!;
    const property = ({ PageKeysMinusEqual: "pageKeysMinusEqual", PageKeysBracket: "pageKeysBracket", PageKeysCommaPeriod: "pageKeysCommaPeriod", PageKeysTab: "pageKeysTab", PickChar: "pickChar", Association: "association", ShuangpinShowKeys: "shuangpinShowKeys", ShuangpinAbbrev: "shuangpinAbbrev", WubiAutoCommit: "wubiAutoCommit", WubiHint: "wubiHint", Traditional: "traditional", Fuzzy: "fuzzy", TypoCorrection: "typoCorrection", RareExtChars: "rareExtChars", InlineSpaceSeparator: "inlineSpaceSeparator", EmojiSuggest: "emojiSuggest", Voice: "voice", VoiceCopy: "voiceCopy", TypingStats: "typingStats" } as Record<string, keyof Settings>)[key];
    if (key.startsWith("Fuzzy") && key !== "Fuzzy") settings.fuzzyPairs[key] = element.checked;
    else if (property) (settings[property] as boolean) = element.checked;
    if (key === "Fuzzy") render();
    if (key === "TypingStats") { statsReport.enabled = element.checked; render(); }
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
    document.documentElement.dataset.theme = settings.settingsTheme.toLowerCase();
    void save("SettingsTheme", settings.settingsTheme);
  });
  root.querySelector<HTMLSelectElement>("#accent")!.addEventListener("change", (event) => {
    settings.settingsAccent = (event.currentTarget as HTMLSelectElement).value;
    document.documentElement.dataset.accent = settings.settingsAccent.toLowerCase();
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
    if (button.dataset.window === "minimize") void win.minimize();
    else if (button.dataset.window === "maximize") void win.toggleMaximize().then(refreshMaximizeButton);
    else void win.close();
  }));
  root.querySelector<HTMLInputElement>("#word-search")?.addEventListener("input", () => {
    const search = document.querySelector<HTMLInputElement>("#word-search")!;
    const query = search.value;
    const position = search.selectionStart;
    render();
    const replacement = document.querySelector<HTMLInputElement>("#word-search")!;
    replacement.value = query;
    replacement.focus();
    if (position !== null) replacement.setSelectionRange(position, position);
  });
  root.querySelector<HTMLButtonElement>("#add-word")?.addEventListener("click", () => {
    const word = document.querySelector<HTMLInputElement>("#new-word")!.value.trim();
    const code = document.querySelector<HTMLInputElement>("#new-code")!.value.trim();
    if (!word || !code || /[\t\r\n]/.test(word) || /[\t\r\n]/.test(code)) {
      status(t("status.wordRequired"));
      return;
    }
    customWords = customWords.filter((entry) => entry.word !== word);
    customWords.push({ code, word });
    void persistCustomWords();
  });
  root.querySelectorAll<HTMLButtonElement>("[data-remove-word]").forEach((button) => button.addEventListener("click", () => {
    customWords = customWords.filter((entry) => entry.word !== button.dataset.removeWord);
    void persistCustomWords();
  }));
  root.querySelector<HTMLButtonElement>("#clear-stats")?.addEventListener("click", async () => {
    if (!window.confirm(t("confirm.clearStats"))) return;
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
    const file = input.files?.[0];
    if (!file) return;
    try {
      const rows = (await file.text()).replace(/^\uFEFF/, "").split(/\r?\n/).flatMap((line) => {
        if (!line.trim() || line.startsWith("#")) return [];
        const separator = line.indexOf("\t");
        if (separator < 1) return [];
        const code = line.slice(0, separator).trim();
        const word = line.slice(separator + 1).trim();
        return code && word && !/[\t\r\n]/.test(word) ? [{ code, word }] : [];
      });
      if (!rows.length) {
        status(t("status.importEmpty"));
        return;
      }
      for (const row of rows) customWords = customWords.filter((entry) => entry.word !== row.word);
      customWords.push(...rows);
      await persistCustomWords();
    } catch {
      status(t("status.importFailed"));
    } finally {
      input.value = "";
    }
  });
  root.querySelector<HTMLButtonElement>("#export-words")?.addEventListener("click", () => {
    const contents = ["# WowType custom words: code<TAB>word", ...customWords.map(({code, word}) => code + "\t" + word)].join("\n") + "\n";
    const url = URL.createObjectURL(new Blob([contents], { type: "text/tab-separated-values;charset=utf-8" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = "wowtype-custom-words.tsv";
    link.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  });
}

async function persistCustomWords() {
  try {
    await invoke("save_custom_words", { words: customWords });
    status(t("status.saved"));
    render();
  } catch {
    status(t("status.saveFailed"));
  }
}

async function start() {
  try {
    [settings, customWords, statsReport] = await Promise.all([
      invoke<Settings>("load_settings"),
      invoke<CustomWord[]>("load_custom_words"),
      invoke<StatsReport>("load_stats"),
    ]);
    render();
  } catch {
    root.innerHTML = `<main class="startup-error"><h1>${t("status.loadFailedTitle")}</h1><p>${t("status.loadFailed")}</p></main>`;
  }
}
void start();
