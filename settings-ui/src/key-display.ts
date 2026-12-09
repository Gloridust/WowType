const keys: Record<string, readonly [string, string?]> = {
  control: ["Ctrl", "⌃"], ctrl: ["Ctrl", "⌃"], shift: ["Shift", "⇧"],
  alt: ["Alt", "⌥"], option: ["Alt", "⌥"], command: ["Command", "⌘"],
  meta: ["Super", "⌘"], super: ["Super", "⌘"], win: ["Win", "⌘"],
  enter: ["Enter", "↩"], return: ["Enter", "↩"], backspace: ["Backspace", "⌫"],
  delete: ["Delete", "⌦"], escape: ["Esc", "⎋"], esc: ["Esc", "⎋"],
  tab: ["Tab", "⇥"], space: ["Space", "␣"], capslock: ["Caps Lock", "⇪"],
  pageup: ["Page Up", "⇞"], pagedown: ["Page Down", "⇟"],
  home: ["Home", "↖"], end: ["End", "↘"],
  left: ["←"], right: ["→"], up: ["↑"], down: ["↓"],
  control_r: ["Right Ctrl", "右⌃"], alt_r: ["Right Alt", "右⌥"],
  period: ["."], semicolon: [";"], comma: [","], minus: ["-"], equal: ["="],
  bracketleft: ["["], bracketright: ["]"], apostrophe: ["'"], quotedbl: ['"'],
  exclam: ["!"], numbersign: ["#"], dollar: ["$"], percent: ["%"],
  ampersand: ["&"], parenleft: ["("], parenright: [")"], asterisk: ["*"],
  plus: ["+"], slash: ["/"], colon: [":"], less: ["<"], greater: [">"],
  question: ["?"], at: ["@"], backslash: ["\\"], asciicircum: ["^"],
  underscore: ["_"], grave: ["`"], braceleft: ["{"], bar: ["|"],
  braceright: ["}"], asciitilde: ["~"],
};

export function formatShortcut(value: string, platform: string, accessible = false): string {
  const mac = platform === "macos";
  const labels = value.split("+").map(part => {
    const token = part.trim();
    const entry = keys[token.toLowerCase()];
    if (accessible && mac) {
      if (entry?.[1] === "⌥") return "Option";
      if (entry?.[1] === "⌃") return "Control";
      if (entry?.[1] === "⌘") return "Command";
      if (entry?.[1] === "右⌥") return "Right Option";
      if (entry?.[1] === "右⌃") return "Right Control";
    }
    return (mac && !accessible ? entry?.[1] : undefined) ?? entry?.[0] ?? (token.length === 1 ? token.toUpperCase() : token);
  });
  return labels.join(mac && !accessible ? "" : " + ");
}
