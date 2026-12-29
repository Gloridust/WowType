package com.wowtype.ime.core

import org.json.JSONObject

object WowtypeKeysym {
    const val BACKSPACE = 0xff08
    const val TAB = 0xff09
    const val RETURN = 0xff0d
    const val ESCAPE = 0xff1b
    const val LEFT = 0xff51
    const val RIGHT = 0xff53
    const val SPACE = 0x20
}

object WowtypeMode {
    const val CHINESE = 0
    const val ENGLISH = 1
    const val TRANSLATE = 2
}

object WowtypeMemoryProfile {
    const val DESKTOP = 0
    const val MOBILE_STANDARD = 1
    const val IOS_LITE = 2
}

data class CandidateDto(
    val index: Int,
    val text: String,
    val comment: String,
    val emoji: String,
)

data class FrameDto(
    val handled: Boolean,
    val commit: String?,
    val preedit: String,
    val preeditCursor: Int,
    val aux: String,
    val mode: Int,
    val modeChanged: Boolean,
    val panel: Int,
    val candStart: Int,
    val candCount: Int,
    val totalCandidates: Int,
    val hasPrev: Boolean,
    val hasNext: Boolean,
    val learned: Boolean,
    val candidates: List<CandidateDto>,
) {
    companion object {
        fun fromJson(raw: String?): FrameDto? {
            if (raw.isNullOrEmpty()) return null
            return runCatching {
                val obj = JSONObject(raw)
                val arr = obj.optJSONArray("candidates")
                val list = ArrayList<CandidateDto>(arr?.length() ?: 0)
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val item = arr.optJSONObject(i) ?: continue
                        list.add(
                            CandidateDto(
                                index = item.optInt("index", i),
                                text = item.optString("text", ""),
                                comment = item.optString("comment", ""),
                                emoji = item.optString("emoji", ""),
                            )
                        )
                    }
                }
                val commitVal = if (obj.isNull("commit")) null else obj.optString("commit", "")
                FrameDto(
                    handled = obj.optBoolean("handled", false),
                    commit = commitVal,
                    preedit = obj.optString("preedit", ""),
                    preeditCursor = obj.optInt("preeditCursor", 0),
                    aux = obj.optString("aux", ""),
                    mode = obj.optInt("mode", WowtypeMode.CHINESE),
                    modeChanged = obj.optBoolean("modeChanged", false),
                    panel = obj.optInt("panel", 0),
                    candStart = obj.optInt("candStart", 0),
                    candCount = obj.optInt("candCount", 0),
                    totalCandidates = obj.optInt("totalCandidates", list.size),
                    hasPrev = obj.optBoolean("hasPrev", false),
                    hasNext = obj.optBoolean("hasNext", false),
                    learned = obj.optBoolean("learned", false),
                    candidates = list,
                )
            }.getOrNull()
        }
    }
}

data class WowtypeInitConfig(
    val lexiconPath: String,
    val lmPath: String? = null,
    val nnlmPath: String? = null,
    val s2tPath: String? = null,
    val userDictPath: String? = null,
    val historyPath: String? = null,
    val readonlyDataDir: String? = null,
    val writableUserDir: String? = null,
    val cacheDir: String? = null,
    val memoryProfile: Int = WowtypeMemoryProfile.MOBILE_STANDARD,
    val nnlmCacheCap: Int = 1000,
    val pageSize: Int = 9,
    val shuangpin: Boolean = false,
    val shuangpinScheme: String = "xiaohe",
    val fuzzy: Boolean = false,
    val traditional: Boolean = false,
) {
    fun toJson(): String {
        val obj = JSONObject()
        obj.put("lexiconPath", lexiconPath)
        lmPath?.let { obj.put("lmPath", it) }
        nnlmPath?.let { obj.put("nnlmPath", it) }
        s2tPath?.let { obj.put("s2tPath", it) }
        userDictPath?.let { obj.put("userDictPath", it) }
        historyPath?.let { obj.put("historyPath", it) }
        readonlyDataDir?.let { obj.put("readonlyDataDir", it) }
        writableUserDir?.let { obj.put("writableUserDir", it) }
        cacheDir?.let { obj.put("cacheDir", it) }
        obj.put("memoryProfile", memoryProfile)
        obj.put("nnlmCacheCap", nnlmCacheCap)
        obj.put("pageSize", pageSize)
        obj.put("shuangpin", shuangpin)
        obj.put("shuangpinScheme", shuangpinScheme)
        obj.put("fuzzy", fuzzy)
        obj.put("traditional", traditional)
        return obj.toString()
    }
}
