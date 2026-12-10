export function 输入法按键(event: Pick<KeyboardEvent, "isComposing" | "key" | "keyCode">) {
  // 部分 WebView 会先结束组合输入，再派发标记为 229 的候选确认键。
  return event.isComposing || event.key === "Process" || event.keyCode === 229;
}
