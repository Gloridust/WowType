package com.wowtype.ime.voice

import android.content.Context
import com.wowtype.ime.core.WowtypePrefs
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

data class AiRecordingNote(
    val id: String,
    val title: String,
    val createdAt: Long,
    val durationSec: Int,
    val audioPath: String,
    val rawTranscript: String,
    val cleanedTranscript: String,
    val summary: String,
    val keyPoints: List<String>,
    val todoItems: List<String>,
    val keywords: List<String>,
    val htmlPath: String,
) {
    fun formattedTime(): String {
        return SimpleDateFormat("MM-dd HH:mm", Locale.getDefault()).format(Date(createdAt))
    }

    fun formattedDuration(): String {
        val m = durationSec / 60
        val s = durationSec % 60
        return String.format(Locale.US, "%02d:%02d", m, s)
    }
}

/**
 * AI 录音笔本地持久化仓库（JSON 元数据 + WAV 音频 + 可交互 HTML 网页）。
 */
object AiNoteStore {

    fun noteDir(context: Context, id: String): File {
        val paths = WowtypePrefs.preparePaths(context)
        return File(paths.recordingsDir, id).apply { mkdirs() }
    }

    fun save(context: Context, note: AiRecordingNote) {
        val dir = noteDir(context, note.id)
        val json = JSONObject().apply {
            put("id", note.id)
            put("title", note.title)
            put("createdAt", note.createdAt)
            put("durationSec", note.durationSec)
            put("audioPath", note.audioPath)
            put("rawTranscript", note.rawTranscript)
            put("cleanedTranscript", note.cleanedTranscript)
            put("summary", note.summary)
            put("keyPoints", JSONArray(note.keyPoints))
            put("todoItems", JSONArray(note.todoItems))
            put("keywords", JSONArray(note.keywords))
            put("htmlPath", note.htmlPath)
        }
        File(dir, "meta.json").writeText(json.toString(2), Charsets.UTF_8)
    }

    fun loadAll(context: Context): List<AiRecordingNote> {
        val paths = WowtypePrefs.preparePaths(context)
        val dirs = paths.recordingsDir.listFiles()?.filter { it.isDirectory } ?: return emptyList()
        return dirs.mapNotNull { dir ->
            val meta = File(dir, "meta.json")
            if (!meta.exists()) return@mapNotNull null
            runCatching { parseJson(JSONObject(meta.readText(Charsets.UTF_8))) }.getOrNull()
        }.sortedByDescending { it.createdAt }
    }

    fun loadById(context: Context, id: String): AiRecordingNote? {
        val meta = File(noteDir(context, id), "meta.json")
        if (!meta.exists()) return null
        return runCatching { parseJson(JSONObject(meta.readText(Charsets.UTF_8))) }.getOrNull()
    }

    fun delete(context: Context, id: String) {
        noteDir(context, id).deleteRecursively()
    }

    private fun parseJson(obj: JSONObject): AiRecordingNote {
        return AiRecordingNote(
            id = obj.optString("id"),
            title = obj.optString("title", "未命名录音纪要"),
            createdAt = obj.optLong("createdAt", System.currentTimeMillis()),
            durationSec = obj.optInt("durationSec", 0),
            audioPath = obj.optString("audioPath", ""),
            rawTranscript = obj.optString("rawTranscript", ""),
            cleanedTranscript = obj.optString("cleanedTranscript", ""),
            summary = obj.optString("summary", ""),
            keyPoints = obj.optJSONArray("keyPoints").toStringList(),
            todoItems = obj.optJSONArray("todoItems").toStringList(),
            keywords = obj.optJSONArray("keywords").toStringList(),
            htmlPath = obj.optString("htmlPath", ""),
        )
    }

    private fun JSONArray?.toStringList(): List<String> {
        if (this == null) return emptyList()
        val out = ArrayList<String>(length())
        for (i in 0 until length()) {
            val s = optString(i)
            if (s.isNotEmpty()) out.add(s)
        }
        return out
    }
}
