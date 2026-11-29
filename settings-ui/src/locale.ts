import en from "./locales/en.json";
import zhHans from "./locales/zh-Hans.json";
import zhHant from "./locales/zh-Hant.json";
import zhCN from "./locales/zh-CN.json";
import zhTW from "./locales/zh-TW.json";
import zhHK from "./locales/zh-HK.json";
import zhMO from "./locales/zh-MO.json";
import zhSG from "./locales/zh-SG.json";
import zhMY from "./locales/zh-MY.json";

type Messages = Record<string, string>;

const resources: Record<string, Messages> = {
  en,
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

function likelyChineseScript(region?: string): "Hans" | "Hant" {
  try {
    const locale = new Intl.Locale(region ? `zh-${region}` : "zh").maximize();
    return locale.script === "Hant" ? "Hant" : "Hans";
  } catch {
    return region ? regionScript[region] ?? "Hans" : "Hans";
  }
}

export function canonicalTag(tag: string): string {
  try {
    return Intl.getCanonicalLocales(tag.replaceAll("_", "-"))[0] ?? "en";
  } catch {
    return "en";
  }
}

function parsedTag(tag: string): { language: string; script?: string; region?: string } {
  const parts = canonicalTag(tag).split("-");
  return {
    language: parts[0]?.toLowerCase() ?? "en",
    script: parts.find((p) => /^[A-Z][a-z]{3}$/.test(p)),
    region: parts.find((p) => /^([A-Z]{2}|\d{3})$/.test(p)),
  };
}

export function resolveChineseTag(tag: string): string {
  const parsed = parsedTag(tag);
  if (parsed.language !== "zh") return "en";
  const script = parsed.script ?? (parsed.region ? regionScript[parsed.region] : undefined) ?? likelyChineseScript(parsed.region);
  const regionLocale = parsed.region ? `zh-${parsed.region}` : undefined;
  const candidates = [
    parsed.script && parsed.region ? `zh-${script}-${parsed.region}` : undefined,
    regionLocale && (!parsed.script || regionScript[parsed.region ?? ""] === script) ? regionLocale : undefined,
    `zh-${script}`,
    "zh",
  ].filter((value): value is string => Boolean(value));
  return candidates.find((candidate) => candidate in resources) ?? `zh-${script}`;
}

export function localeFallbackChain(tag: string): string[] {
  const canonical = canonicalTag(tag);
  const parsed = parsedTag(canonical);
  if (parsed.language !== "zh") return ["en"];
  const script = parsed.script ?? (parsed.region ? regionScript[parsed.region] : undefined) ?? likelyChineseScript(parsed.region);
  const chain = [
    parsed.script && parsed.region ? `zh-${script}-${parsed.region}` : undefined,
    parsed.region && (!parsed.script || regionScript[parsed.region] === script) ? `zh-${parsed.region}` : undefined,
    `zh-${script}`,
    "zh",
  ].filter((value): value is string => Boolean(value));
  return [...new Set(chain)];
}

export function messagesFor(tag: string): Messages {
  const parsed = parsedTag(tag);
  const chain = parsed.language === "zh" ? localeFallbackChain(tag) : ["en"];
  return Object.assign({}, resources.en, ...chain.map((locale) => resources[locale] ?? {}));
}

export function systemLocale(): string {
  const preferred = navigator.languages?.length ? navigator.languages : [navigator.language || "en"];
  for (const tag of preferred) {
    const parsed = parsedTag(tag);
    if (parsed.language === "zh") {
      const canonical = canonicalTag(tag);
      if (parsed.script && parsed.region && parsed.region in regionScript) return canonical;
      if (parsed.region && parsed.region in regionScript) return canonical;
      if (parsed.script) return `zh-${parsed.script}`;
      return `zh-${likelyChineseScript(parsed.region)}`;
    }
    const language = parsed.language;
    if (language === "en") return "en";
  }
  return "en";
}
