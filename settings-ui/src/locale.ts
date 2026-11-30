import enUS from "./locales/en-US.json";
import zhHans from "./locales/zh-Hans.json";
import zhHant from "./locales/zh-Hant.json";
import zhCN from "./locales/zh-CN.json";
import zhTW from "./locales/zh-TW.json";
import zhHK from "./locales/zh-HK.json";
import zhMO from "./locales/zh-MO.json";
import zhSG from "./locales/zh-SG.json";
import zhMY from "./locales/zh-MY.json";
import languageNames from "./locales/language-names.json";

type Messages = Record<string, string>;
export const SYSTEM_DEFAULT_LABEL = "System default";
const LANGUAGE_LABEL_HANS = "语言 / Language";
const LANGUAGE_LABEL_HANT = "語言 / Language";
const resources: Record<string, Messages> = {
  "en-US": enUS,
  "zh-Hans": zhHans,
  "zh-Hant": zhHant,
  "zh-CN": zhCN,
  "zh-TW": zhTW,
  "zh-HK": zhHK,
  "zh-MO": zhMO,
  "zh-SG": zhSG,
  "zh-MY": zhMY,
};

const regionScript: Record<string, "Hans" | "Hant"> = {
  CN: "Hans", SG: "Hans", MY: "Hans",
  TW: "Hant", HK: "Hant", MO: "Hant",
};

const specialChineseFallbacks = new Set([
  "bo", "mn", "za", "ko", "ja", "ii", "cmn", "yue", "nan", "hak", "wuu", "gan", "hsn",
  "cdo", "cjy", "cpx", "czh", "czo", "mnp", "lzh",
]);
const chineseDialects = new Set([
  "cmn", "yue", "nan", "hak", "wuu", "gan", "hsn", "cdo", "cjy", "cpx", "czh", "czo", "mnp", "lzh",
]);

export function canonicalTag(tag: string): string {
  try {
    return Intl.getCanonicalLocales(tag.replaceAll("_", "-"))[0] ?? "en-US";
  } catch {
    return "en-US";
  }
}

function parsedTag(tag: string): { language: string; script?: string; region?: string } {
  const parts = canonicalTag(tag).split("-");
  return {
    language: parts[0]?.toLowerCase() ?? "en",
    script: parts.find((part) => /^[A-Z][a-z]{3}$/.test(part)),
    region: parts.find((part) => /^([A-Z]{2}|\d{3})$/.test(part)),
  };
}

function likelyChineseScript(region?: string): "Hans" | "Hant" {
  try {
    return new Intl.Locale(region ? `zh-${region}` : "zh").maximize().script === "Hant" ? "Hant" : "Hans";
  } catch {
    return region ? regionScript[region] ?? "Hans" : "Hans";
  }
}

function chineseScript(tag: string, language: string, region?: string, script?: string): "Hans" | "Hant" {
  if (script === "Hans" || script === "Hant") return script;
  if (language === "lzh") return "Hant";
  if (chineseDialects.has(language) && region && regionScript[region]) return regionScript[region];
  if (language === "zh" && region && regionScript[region]) return regionScript[region];
  if (language === "zh") return likelyChineseScript(region);
  return "Hans";
}

function normalizedChineseChain(tag: string): string[] {
  const canonical = canonicalTag(tag);
  const parsed = parsedTag(canonical);
  const parts = canonical.split("-");
  const dialect = parsed.language !== "zh" && specialChineseFallbacks.has(parsed.language);
  const nestedDialect = parsed.language === "zh" && parts.some((part) => chineseDialects.has(part.toLowerCase()));
  if (parsed.language !== "zh" && !dialect) return [];
  const language = dialect ? parsed.language : nestedDialect ? parts.find((part) => chineseDialects.has(part.toLowerCase()))!.toLowerCase() : "zh";
  const script = chineseScript(canonical, language, parsed.region, parsed.script);
  const regionLocale = parsed.region ? `zh-${parsed.region}` : undefined;
  const candidates = [
    parsed.region ? `zh-${script}-${parsed.region}` : undefined,
    regionLocale && parsed.region && regionScript[parsed.region] === script ? regionLocale : undefined,
    `zh-${script}`,
  ].filter((candidate): candidate is string => Boolean(candidate));
  return [...new Set(candidates)];
}

export function resolveChineseTag(tag: string): string {
  const parsed = parsedTag(tag);
  const chain = normalizedChineseChain(tag);
  if (!chain.length) return "zh-Hans";
  const match = chain.find((candidate) => candidate in resources);
  return match ?? `zh-${chineseScript(tag, parsed.language, parsed.region, parsed.script)}`;
}

export function localeFallbackChain(tag: string): string[] {
  const parsed = parsedTag(tag);
  const chain = normalizedChineseChain(tag);
  if (chain.length) return chain;
  if (parsed.language === "zh") return ["zh-Hans"];
  if (parsed.language === "en") return ["en-US"];
  return ["en-US"];
}

export function messagesFor(tag: string): Messages {
  const canonical = canonicalTag(tag);
  const parsed = parsedTag(canonical);
  const chinese = normalizedChineseChain(canonical);
  const chain = chinese.length
    ? [...chinese.slice().reverse()]
    : parsed.language === "en" ? ["en-US"] : localeFallbackChain(canonical);
  return Object.assign({}, resources["en-US"], ...chain.map((locale) => resources[locale] ?? {}));
}

function systemCandidate(tag: string): string | undefined {
  const canonical = canonicalTag(tag);
  const parsed = parsedTag(canonical);
  if (parsed.language === "en") return "en-US";
  if (parsed.language === "zh") return resolveChineseTag(canonical);
  if (specialChineseFallbacks.has(parsed.language)) return resolveChineseTag(canonical);
  if (canonical in resources) return canonical;
  return undefined;
}

export function matchSystemLanguages(preferences: readonly string[]): string {
  const systemLanguage = preferences.find((tag) => tag.trim().length > 0);
  return systemLanguage ? systemCandidate(systemLanguage) ?? "en-US" : "en-US";
}

export function systemLocale(): string {
  const preferred = navigator.language ? [navigator.language] : navigator.languages ?? ["en-US"];
  return matchSystemLanguages(preferred);
}

export function languageOptionNames(): Record<string, string> {
  return languageNames;
}

export function languageEntryLabel(tag: string): string {
  const canonical = canonicalTag(tag);
  const parsed = parsedTag(canonical);
  const chain = normalizedChineseChain(canonical);
  if (chain.length) {
    const resolved = chain.find((candidate) => candidate in resources)
      ?? `zh-${chineseScript(canonical, parsed.language, parsed.region, parsed.script)}`;
    if (resolved.includes("-Hant")) return LANGUAGE_LABEL_HANT;
    if (resolved === "zh-Hant") return LANGUAGE_LABEL_HANT;
    if (/^zh-(CN|SG|MY)$/.test(resolved)) return LANGUAGE_LABEL_HANS;
    if (/^zh-(TW|HK|MO)$/.test(resolved)) return LANGUAGE_LABEL_HANT;
  }
  return LANGUAGE_LABEL_HANS;
}
