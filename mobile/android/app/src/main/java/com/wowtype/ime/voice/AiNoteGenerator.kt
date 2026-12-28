package com.wowtype.ime.voice

import android.content.Context
import com.wowtype.ime.core.WowtypePrefs
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * AI 录音笔内容梳理与可交互 HTML 网页生成器（参考微信输入法 4.0 AI 录音笔）：
 * - 已配置 OpenAI 兼容 API 时，优先调用云端/本地大模型提炼标题、摘要、核心观点、待办与关键指标；
 * - 未配置或离线时，自动使用内置中文结构化引擎去口水词、抽待办、提关键词，并渲染可交互 HTML5 纪要页。
 */
object AiNoteGenerator {

    private data class StructuredResult(
        val title: String,
        val summary: String,
        val keyPoints: List<String>,
        val todoItems: List<String>,
        val keywords: List<String>,
        val metrics: List<Pair<String, String>>,
        val cleanedText: String,
        val modeLabel: String,
    )

    private val todoPattern = Regex("(需要|待办|记得|确认|安排|负责|明天|下周|本周|截止|提交|跟进|尽快|同步|上线|修复|完成|TODO)")
    private val metricPattern = Regex("([\\u4e00-\\u9fa5A-Za-z]{2,8})[是为达约：:\\s]*(\\d+(?:\\.\\d+)?(?:%|万|亿|元|美元|天|周|月|小时|分钟|ms|MB|GB|人|次|个))")
    private val stopWords = setOf(
        "我们", "你们", "他们", "这个", "那个", "然后", "就是", "因为", "所以", "如果",
        "但是", "还是", "已经", "可以", "应该", "需要", "进行", "通过", "关于", "以及",
        "一个", "一些", "这种", "那样", "这里", "那里", "现在", "今天", "其实", "感觉"
    )

    fun generateAndSave(
        context: Context,
        id: String,
        createdAt: Long,
        durationSec: Int,
        audioPath: String,
        rawTranscript: String,
    ): AiRecordingNote {
        val dir = AiNoteStore.noteDir(context, id)
        val settings = WowtypePrefs.load(context)
        val cleanedLocal = cleanTranscript(rawTranscript)

        val structured = if (settings.aiApiBaseUrl.isNotBlank() && settings.aiApiKey.isNotBlank()) {
            tryCloudLlm(
                baseUrl = settings.aiApiBaseUrl,
                apiKey = settings.aiApiKey,
                model = settings.aiModel,
                raw = rawTranscript,
                cleanedLocal = cleanedLocal,
            ) ?: buildOfflineStructure(cleanedLocal)
        } else {
            buildOfflineStructure(cleanedLocal)
        }

        val htmlFile = File(dir, "note.html")
        val html = renderInteractiveHtml(
            title = structured.title,
            createdAt = createdAt,
            durationSec = durationSec,
            modeLabel = structured.modeLabel,
            summary = structured.summary,
            keyPoints = structured.keyPoints,
            todoItems = structured.todoItems,
            keywords = structured.keywords,
            metrics = structured.metrics,
            cleanedText = structured.cleanedText,
            rawText = rawTranscript.ifBlank { structured.cleanedText },
        )
        htmlFile.writeText(html, Charsets.UTF_8)

        val note = AiRecordingNote(
            id = id,
            title = structured.title,
            createdAt = createdAt,
            durationSec = durationSec,
            audioPath = audioPath,
            rawTranscript = rawTranscript,
            cleanedTranscript = structured.cleanedText,
            summary = structured.summary,
            keyPoints = structured.keyPoints,
            todoItems = structured.todoItems,
            keywords = structured.keywords,
            htmlPath = htmlFile.absolutePath,
        )
        AiNoteStore.save(context, note)
        return note
    }

    private fun cleanTranscript(raw: String): String {
        if (raw.isBlank()) return ""
        val lines = raw.lines()
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .map { line ->
                val tsMatch = Regex("^(\\[\\d{2}:\\d{2}])\\s*(.*)$").find(line)
                if (tsMatch != null) {
                    val ts = tsMatch.groupValues[1]
                    val body = VoiceTextCleaner.clean(tsMatch.groupValues[2], true)
                    "$ts $body"
                } else {
                    VoiceTextCleaner.clean(line, true)
                }
            }
        return lines.joinToString("\n")
    }

    private fun buildOfflineStructure(cleaned: String): StructuredResult {
        val plain = cleaned.replace(Regex("\\[\\d{2}:\\d{2}]\\s*"), "").trim()
        val sentences = plain
            .split(Regex("[。！？!?\\n]+"))
            .map { it.trim() }
            .filter { it.length >= 2 }

        val title = sentences.firstOrNull()?.let { first ->
            val short = first.replace(Regex("^(大家好|今天|这次|我们)"), "").trim('，', '、', ' ')
            val base = if (short.length >= 4) short else first
            if (base.length > 20) base.take(20) + "…" else base
        } ?: "语音记录纪要"

        val todos = sentences.filter { todoPattern.containsMatchIn(it) }.distinct().take(8)
        val keyPoints = sentences
            .filterNot { it in todos }
            .sortedByDescending { it.length.coerceAtMost(48) }
            .take(6)
            .ifEmpty { sentences.take(4) }

        val summary = when {
            sentences.isEmpty() -> "本次录音暂无可识别文本，可直接在上方编辑补充文字后点击「重新生成」。"
            sentences.size <= 2 -> sentences.joinToString("。") + "。"
            else -> buildString {
                append("本次共记录 ")
                append(sentences.size)
                append(" 条核心语句")
                if (todos.isNotEmpty()) {
                    append("，识别出 ")
                    append(todos.size)
                    append(" 项待办跟进")
                }
                append("。重点聚焦：")
                append(sentences.first().take(36))
                if (sentences.size > 2) {
                    append("；收尾结论：")
                    append(sentences.last().take(36))
                }
                append("。")
            }
        }

        val metrics = metricPattern.findAll(plain)
            .map { it.groupValues[1] to it.groupValues[2] }
            .distinctBy { it.first }
            .take(6)
            .toList()

        val keywords = extractKeywords(plain)

        return StructuredResult(
            title = title,
            summary = summary,
            keyPoints = keyPoints,
            todoItems = todos,
            keywords = keywords,
            metrics = metrics,
            cleanedText = cleaned.ifBlank { "（暂无转写内容）" },
            modeLabel = "离线智能整理",
        )
    }

    private fun extractKeywords(text: String): List<String> {
        val freq = LinkedHashMap<String, Int>()
        val cjkRuns = Regex("[\\u4e00-\\u9fa5]{2,}").findAll(text).map { it.value }.toList()
        for (run in cjkRuns) {
            val len = run.length
            for (n in 2..minOf(4, len)) {
                for (i in 0..(len - n)) {
                    val token = run.substring(i, i + n)
                    if (token !in stopWords) {
                        freq[token] = (freq[token] ?: 0) + 1
                    }
                }
            }
        }
        val repeated = freq.entries
            .filter { it.value >= 2 }
            .sortedWith(compareByDescending<Map.Entry<String, Int>> { it.value }.thenByDescending { it.key.length })
            .map { it.key }
        val picked = ArrayList<String>()
        for (cand in repeated) {
            if (picked.none { it.contains(cand) || cand.contains(it) }) {
                picked.add(cand)
                if (picked.size >= 8) break
            }
        }
        if (picked.size < 4) {
            val enTokens = Regex("[A-Za-z][A-Za-z0-9_-]{2,15}").findAll(text).map { it.value }.distinct()
            for (t in enTokens) {
                if (picked.size >= 8) break
                if (t !in picked) picked.add(t)
            }
        }
        return picked
    }

    private fun tryCloudLlm(
        baseUrl: String,
        apiKey: String,
        model: String,
        raw: String,
        cleanedLocal: String,
    ): StructuredResult? {
        if (raw.isBlank()) return null
        return runCatching {
            val endpoint = baseUrl.trimEnd('/') + "/chat/completions"
            val conn = (URL(endpoint).openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                connectTimeout = 12_000
                readTimeout = 35_000
                doOutput = true
                setRequestProperty("Content-Type", "application/json; charset=utf-8")
                setRequestProperty("Authorization", "Bearer $apiKey")
            }

            val systemPrompt = "你是微信输入法 AI 录音笔助手。请将用户的口述/会议转写内容去口水词、修正错别字、梳理逻辑，严格返回 JSON 对象（不要包含 Markdown 代码块），字段包含：" +
                "title(字符串,<=20字), summary(字符串,60-120字核心总结), keyPoints(字符串数组,3-6条要点), " +
                "todoItems(字符串数组,可执行待办事项), keywords(字符串数组,4-8个核心关键词), " +
                "metrics(对象数组,每项含label和value), cleanedText(去口水词并分段后的清晰原文)。"

            val reqBody = JSONObject().apply {
                put("model", model.ifBlank { "gpt-4o-mini" })
                put("temperature", 0.3)
                put("messages", JSONArray().apply {
                    put(JSONObject().put("role", "system").put("content", systemPrompt))
                    put(JSONObject().put("role", "user").put("content", raw.take(12_000)))
                })
            }

            conn.outputStream.use { it.write(reqBody.toString().toByteArray(Charsets.UTF_8)) }
            if (conn.responseCode !in 200..299) return null

            val respText = conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
            val content = JSONObject(respText)
                .getJSONArray("choices")
                .getJSONObject(0)
                .getJSONObject("message")
                .getString("content")
                .trim()
                .removePrefix("```json")
                .removePrefix("```")
                .removeSuffix("```")
                .trim()

            val parsed = JSONObject(content)
            val metricsArr = parsed.optJSONArray("metrics")
            val metrics = ArrayList<Pair<String, String>>()
            if (metricsArr != null) {
                for (i in 0 until metricsArr.length()) {
                    val m = metricsArr.optJSONObject(i) ?: continue
                    val l = m.optString("label")
                    val v = m.optString("value")
                    if (l.isNotEmpty() && v.isNotEmpty()) metrics.add(l to v)
                }
            }

            StructuredResult(
                title = parsed.optString("title").ifBlank { "AI 录音纪要" },
                summary = parsed.optString("summary").ifBlank { cleanedLocal.take(100) },
                keyPoints = jsonStringList(parsed.optJSONArray("keyPoints")),
                todoItems = jsonStringList(parsed.optJSONArray("todoItems")),
                keywords = jsonStringList(parsed.optJSONArray("keywords")),
                metrics = metrics,
                cleanedText = parsed.optString("cleanedText").ifBlank { cleanedLocal },
                modeLabel = "AI 大模型精炼",
            )
        }.getOrNull()
    }

    private fun jsonStringList(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        val out = ArrayList<String>(arr.length())
        for (i in 0 until arr.length()) {
            val s = arr.optString(i).trim()
            if (s.isNotEmpty()) out.add(s)
        }
        return out
    }

    private fun esc(s: String): String {
        return s.replace("&", "&amp;")
            .replace("<", "&lt;")
            .replace(">", "&gt;")
            .replace("\"", "&quot;")
    }

    private fun renderInteractiveHtml(
        title: String,
        createdAt: Long,
        durationSec: Int,
        modeLabel: String,
        summary: String,
        keyPoints: List<String>,
        todoItems: List<String>,
        keywords: List<String>,
        metrics: List<Pair<String, String>>,
        cleanedText: String,
        rawText: String,
    ): String {
        val timeStr = SimpleDateFormat("yyyy-MM-dd HH:mm", Locale.getDefault()).format(Date(createdAt))
        val durStr = String.format(Locale.US, "%02d:%02d", durationSec / 60, durationSec % 60)

        val metricsHtml = if (metrics.isEmpty()) "" else buildString {
            append("<div class=\"card\"><div class=\"sec-title\">关键数据提取</div><div class=\"metrics\">")
            for ((k, v) in metrics) {
                append("<div class=\"metric\"><div class=\"m-val\">${esc(v)}</div><div class=\"m-lbl\">${esc(k)}</div></div>")
            }
            append("</div></div>")
        }

        val pointsHtml = if (keyPoints.isEmpty()) {
            "<p class=\"muted\">暂无要点提炼</p>"
        } else {
            "<ul class=\"points\">" + keyPoints.joinToString("") { "<li>${esc(it)}</li>" } + "</ul>"
        }

        val todosHtml = if (todoItems.isEmpty()) {
            "<p class=\"muted\">本次内容未检测到明确待办事项。</p>"
        } else {
            todoItems.mapIndexed { idx, item ->
                "<label class=\"todo-item\"><input type=\"checkbox\" onchange=\"toggleTodo(this)\" /><span>${esc(item)}</span></label>"
            }.joinToString("")
        }

        val chipsHtml = if (keywords.isEmpty()) "" else buildString {
            append("<div class=\"chips\"><button class=\"chip active\" onclick=\"filterKw('', this)\">全部</button>")
            for (kw in keywords) {
                append("<button class=\"chip\" onclick=\"filterKw('${esc(kw)}', this)\">${esc(kw)}</button>")
            }
            append("</div>")
        }

        val parasHtml = cleanedText.lines()
            .filter { it.isNotBlank() }
            .joinToString("") { line ->
                "<p class=\"para\" data-raw=\"${esc(line)}\">${esc(line)}</p>"
            }

        return """<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>${esc(title)}</title>
<style>
  :root {
    --bg: #f5f6f8; --card: #ffffff; --text: #191919; --sub: #666c75;
    --accent: #07c160; --accent-soft: #e8f8ef; --border: #e7eaef;
  }
  @media (prefers-color-scheme: dark) {
    :root {
      --bg: #121212; --card: #1f1f1f; --text: #f0f0f0; --sub: #9ea4ad;
      --accent: #07c160; --accent-soft: #123322; --border: #2e2e2e;
    }
  }
  * { box-sizing: border-box; }
  body { margin: 0; padding: 14px; font-family: -apple-system, BlinkMacSystemFont, "PingFang SC", sans-serif; background: var(--bg); color: var(--text); line-height: 1.6; }
  .hero { background: linear-gradient(135deg, #07c160, #059b4c); color: #fff; border-radius: 14px; padding: 16px; margin-bottom: 12px; }
  .hero h1 { margin: 0 0 6px; font-size: 19px; line-height: 1.35; }
  .meta { font-size: 12px; opacity: .9; display: flex; flex-wrap: wrap; gap: 10px; }
  .badge { background: rgba(255,255,255,.22); padding: 2px 8px; border-radius: 99px; }
  .tabs { display: flex; gap: 8px; margin-bottom: 12px; }
  .tab { flex: 1; border: 1px solid var(--border); background: var(--card); color: var(--sub); border-radius: 10px; padding: 9px 6px; font-size: 13px; font-weight: 600; cursor: pointer; }
  .tab.active { background: var(--accent); color: #fff; border-color: var(--accent); }
  .panel { display: none; }
  .panel.active { display: block; }
  .card { background: var(--card); border-radius: 12px; padding: 14px; margin-bottom: 10px; border: 1px solid var(--border); }
  .sec-title { font-size: 14px; font-weight: 700; margin-bottom: 8px; color: var(--accent); }
  .points { margin: 0; padding-left: 18px; }
  .points li { margin-bottom: 6px; font-size: 14px; }
  .metrics { display: grid; grid-template-columns: repeat(2, 1fr); gap: 8px; }
  .metric { background: var(--accent-soft); border-radius: 10px; padding: 10px; }
  .m-val { font-size: 17px; font-weight: 700; color: var(--accent); }
  .m-lbl { font-size: 12px; color: var(--sub); }
  .todo-item { display: flex; align-items: flex-start; gap: 8px; padding: 8px 0; border-bottom: 1px dashed var(--border); font-size: 14px; }
  .todo-item:last-child { border-bottom: none; }
  .todo-item.done span { text-decoration: line-through; color: var(--sub); }
  .chips { display: flex; flex-wrap: wrap; gap: 6px; margin-bottom: 10px; }
  .chip { border: 1px solid var(--border); background: var(--card); color: var(--sub); border-radius: 99px; padding: 4px 10px; font-size: 12px; cursor: pointer; }
  .chip.active { background: var(--accent); color: #fff; border-color: var(--accent); }
  .para { margin: 0 0 8px; font-size: 14px; padding: 8px 10px; border-radius: 8px; background: var(--bg); }
  .para.dim { opacity: .35; }
  mark { background: var(--accent-soft); color: var(--accent); font-weight: 700; padding: 0 2px; border-radius: 3px; }
  .muted { color: var(--sub); font-size: 13px; margin: 0; }
</style>
</head>
<body>
  <div class="hero">
    <h1>${esc(title)}</h1>
    <div class="meta">
      <span>${esc(timeStr)}</span>
      <span>时长 ${esc(durStr)}</span>
      <span class="badge">${esc(modeLabel)}</span>
    </div>
  </div>
  <div class="tabs">
    <button class="tab active" onclick="showTab('summary', this)">智能纪要</button>
    <button class="tab" onclick="showTab('todo', this)">待办 (${todoItems.size})</button>
    <button class="tab" onclick="showTab('transcript', this)">结构化原文</button>
  </div>
  <div id="tab-summary" class="panel active">
    <div class="card">
      <div class="sec-title">核心摘要</div>
      <div style="font-size:14px">${esc(summary)}</div>
    </div>
    $metricsHtml
    <div class="card">
      <div class="sec-title">逻辑要点</div>
      $pointsHtml
    </div>
  </div>
  <div id="tab-todo" class="panel">
    <div class="card">
      <div class="sec-title">可执行待办清单（可点选勾选）</div>
      $todosHtml
    </div>
  </div>
  <div id="tab-transcript" class="panel">
    <div class="card">
      <div class="sec-title">关键词联动检索</div>
      $chipsHtml
      <div id="para-list">$parasHtml</div>
    </div>
    <div class="card">
      <div class="sec-title">原始逐字稿</div>
      <div class="muted" style="white-space:pre-wrap">${esc(rawText)}</div>
    </div>
  </div>
<script>
function showTab(name, btn) {
  document.querySelectorAll('.panel').forEach(p => p.classList.remove('active'));
  document.querySelectorAll('.tab').forEach(t => t.classList.remove('active'));
  document.getElementById('tab-' + name).classList.add('active');
  btn.classList.add('active');
}
function toggleTodo(cb) {
  cb.parentElement.classList.toggle('done', cb.checked);
}
function filterKw(kw, btn) {
  document.querySelectorAll('.chip').forEach(c => c.classList.remove('active'));
  btn.classList.add('active');
  document.querySelectorAll('.para').forEach(p => {
    const raw = p.getAttribute('data-raw') || '';
    if (!kw) {
      p.textContent = raw;
      p.classList.remove('dim');
    } else if (raw.indexOf(kw) >= 0) {
      p.classList.remove('dim');
      p.innerHTML = raw.split(kw).map(s => s.replace(/</g,'&lt;')).join('<mark>' + kw + '</mark>');
    } else {
      p.textContent = raw;
      p.classList.add('dim');
    }
  });
}
</script>
</body>
</html>"""
    }
}
