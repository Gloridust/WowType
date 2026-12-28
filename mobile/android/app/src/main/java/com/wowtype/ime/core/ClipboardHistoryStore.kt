package com.wowtype.ime.core

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

data class ClipboardEntry(
    val id: String,
    val text: String,
    val pinned: Boolean = false,
    val timestampMs: Long = System.currentTimeMillis(),
)

/**
 * 微信风剪贴板历史 + 常用语固定持久化仓库（保留置顶常用语 + 最近 30 条复制历史）。
 */
object ClipboardHistoryStore {

    private const val FILE_NAME = "wowtype_clipboard.json"
    private const val MAX_UNPINNED = 30

    private fun storeFile(context: Context): File = File(context.filesDir, FILE_NAME)

    @Synchronized
    fun list(context: Context): List<ClipboardEntry> {
        val f = storeFile(context)
        if (!f.exists()) return emptyList()
        return runCatching {
            val arr = JSONArray(f.readText())
            val out = ArrayList<ClipboardEntry>(arr.length())
            for (i in 0 until arr.length()) {
                val o = arr.getJSONObject(i)
                val text = o.optString("text", "")
                if (text.isNotEmpty()) {
                    out.add(
                        ClipboardEntry(
                            id = o.optString("id", "$i"),
                            text = text,
                            pinned = o.optBoolean("pinned", false),
                            timestampMs = o.optLong("timestampMs", 0L),
                        )
                    )
                }
            }
            out.sortedWith(compareByDescending<ClipboardEntry> { it.pinned }.thenByDescending { it.timestampMs })
        }.getOrDefault(emptyList())
    }

    @Synchronized
    fun record(context: Context, rawText: String): List<ClipboardEntry> {
        val text = rawText.trim()
        if (text.isEmpty() || text.length > 4000) return list(context)
        val cur = list(context).toMutableList()
        val existingIdx = cur.indexOfFirst { it.text == text }
        val now = System.currentTimeMillis()
        if (existingIdx >= 0) {
            val old = cur.removeAt(existingIdx)
            cur.add(0, old.copy(timestampMs = now))
        } else {
            cur.add(0, ClipboardEntry(id = "cb_$now", text = text, pinned = false, timestampMs = now))
        }
        val pinned = cur.filter { it.pinned }
        val unpinned = cur.filter { !it.pinned }.take(MAX_UNPINNED)
        val finalList = (pinned + unpinned).sortedWith(
            compareByDescending<ClipboardEntry> { it.pinned }.thenByDescending { it.timestampMs }
        )
        save(context, finalList)
        return finalList
    }

    @Synchronized
    fun togglePin(context: Context, id: String): List<ClipboardEntry> {
        val updated = list(context).map {
            if (it.id == id) it.copy(pinned = !it.pinned) else it
        }.sortedWith(compareByDescending<ClipboardEntry> { it.pinned }.thenByDescending { it.timestampMs })
        save(context, updated)
        return updated
    }

    @Synchronized
    fun delete(context: Context, id: String): List<ClipboardEntry> {
        val updated = list(context).filterNot { it.id == id }
        save(context, updated)
        return updated
    }

    @Synchronized
    fun clearUnpinned(context: Context): List<ClipboardEntry> {
        val updated = list(context).filter { it.pinned }
        save(context, updated)
        return updated
    }

    private fun save(context: Context, items: List<ClipboardEntry>) {
        runCatching {
            val arr = JSONArray()
            for (item in items) {
                arr.put(
                    JSONObject().apply {
                        put("id", item.id)
                        put("text", item.text)
                        put("pinned", item.pinned)
                        put("timestampMs", item.timestampMs)
                    }
                )
            }
            storeFile(context).writeText(arr.toString())
        }
    }
}
