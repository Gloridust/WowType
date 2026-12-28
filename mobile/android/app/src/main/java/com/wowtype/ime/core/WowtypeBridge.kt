package com.wowtype.ime.core

import org.json.JSONArray
import org.json.JSONObject
import java.io.Closeable

data class T9DecodeDto(
    val preedit: String,
    val bestPinyin: String,
    val syllables: List<String>,
    val candidates: List<CandidateDto>,
) {
    companion object {
        fun fromJson(raw: String?): T9DecodeDto? {
            if (raw.isNullOrBlank()) return null
            return runCatching {
                val obj = JSONObject(raw)
                val sylArr = obj.optJSONArray("syllables") ?: JSONArray()
                val syls = ArrayList<String>(sylArr.length())
                for (i in 0 until sylArr.length()) { syls.add(sylArr.optString(i)) }
                val candArr = obj.optJSONArray("candidates") ?: JSONArray()
                val cands = ArrayList<CandidateDto>(candArr.length())
                for (i in 0 until candArr.length()) {
                    val c = candArr.getJSONObject(i)
                    cands.add(
                        CandidateDto(
                            index = c.optInt("index", i),
                            text = c.optString("text", ""),
                            comment = c.optString("comment", ""),
                            emoji = c.optString("emoji", ""),
                        )
                    )
                }
                T9DecodeDto(
                    preedit = obj.optString("preedit", ""),
                    bestPinyin = obj.optString("bestPinyin", ""),
                    syllables = syls,
                    candidates = cands,
                )
            }.getOrNull()
        }
    }
}

/**
 * 纯 Rust 微信同源离线流式语音识别会话（`wowtype_voice::wtlocal`）。
 */
class WtLocalAsrSession internal constructor(private var handle: Long) : Closeable {

    val isOpen: Boolean
        get() = handle != 0L

    fun feedPcm(pcm: ShortArray, len: Int = pcm.size): String {
        val h = handle
        if (h == 0L || len <= 0) return ""
        return WowtypeBridge.voiceFeedPcm(h, pcm, len)
    }

    fun pushPcm(pcm: ShortArray, len: Int = pcm.size) {
        val h = handle
        if (h != 0L && len > 0) {
            WowtypeBridge.voicePushPcm(h, pcm, len)
        }
    }

    fun refreshPartial(): String {
        val h = handle
        if (h == 0L) return ""
        return WowtypeBridge.voiceRefreshPartial(h)
    }

    fun finish(): String {
        val h = handle
        if (h == 0L) return ""
        return WowtypeBridge.voiceFinish(h)
    }

    override fun close() {
        val h = handle
        if (h != 0L) {
            handle = 0L
            WowtypeBridge.voiceDestroy(h)
        }
    }
}

/**
 * Rust `wowtype-android-jni` 原生桥接封装（拼音引擎 + wtlocal 离线语音识别）。
 */
class WowtypeBridge private constructor(private var handle: Long) : Closeable {

    val isOpen: Boolean
        get() = handle != 0L

    fun key(
        keysym: Int,
        modifiers: Int = 0,
        release: Boolean = false,
        prevChar: Char? = null,
        hints: Int = 0,
    ): FrameDto? {
        val h = handle
        if (h == 0L) return null
        val prevCode = prevChar?.code ?: 0
        return FrameDto.fromJson(nativeKey(h, keysym, modifiers, release, prevCode, hints))
    }

    fun choose(index: Int): FrameDto? {
        val h = handle
        if (h == 0L) return null
        return FrameDto.fromJson(nativeChoose(h, index))
    }

    fun reset(commitPending: Boolean = false): FrameDto? {
        val h = handle
        if (h == 0L) return null
        return FrameDto.fromJson(nativeReset(h, commitPending))
    }

    fun setMode(mode: Int): FrameDto? {
        val h = handle
        if (h == 0L) return null
        return FrameDto.fromJson(nativeSetMode(h, mode))
    }

    fun setContext(context: String) {
        val h = handle
        if (h != 0L) {
            nativeSetContext(h, context)
        }
    }

    fun applySettings(
        shuangpin: Boolean,
        shuangpinScheme: String,
        fuzzy: Boolean,
        traditional: Boolean,
    ) {
        val h = handle
        if (h != 0L) {
            nativeApplySettings(h, shuangpin, shuangpinScheme, fuzzy, traditional)
        }
    }

    fun releaseMemory() {
        val h = handle
        if (h != 0L) {
            nativeReleaseMemory(h)
        }
    }

    fun saveUserData(): Boolean {
        val h = handle
        return if (h != 0L) nativeSaveUserData(h) else false
    }

    /** 无拼音上下文联想预测（基于用户个人搭配 + words.lm + nnlm.bin） */
    fun predict(prevText: String, limit: Int = 10): List<String> {
        val h = handle
        if (h == 0L || prevText.isBlank()) return emptyList()
        val raw = nativePredict(h, prevText, limit) ?: return emptyList()
        return runCatching {
            val arr = JSONArray(raw)
            val out = ArrayList<String>(arr.length())
            for (i in 0 until arr.length()) {
                val w = arr.optString(i)
                if (w.isNotEmpty()) out.add(w)
            }
            out
        }.getOrDefault(emptyList())
    }

    /** Rust 原生 T9 九宫格多路径解码聚合 */
    fun t9Decode(lockedPrefix: String, digits: String, limit: Int = 24): T9DecodeDto? {
        val h = handle
        if (h == 0L) return null
        return T9DecodeDto.fromJson(nativeT9Decode(h, lockedPrefix, digits, limit))
    }

    override fun close() {
        val h = handle
        if (h != 0L) {
            handle = 0L
            nativeDestroy(h)
        }
    }

    companion object {
        @Volatile
        private var libraryLoaded = false

        @Synchronized
        fun ensureLibraryLoaded(): Boolean {
            if (libraryLoaded) return true
            return runCatching {
                System.loadLibrary("wowtype_android_jni")
                libraryLoaded = true
                true
            }.getOrDefault(false)
        }

        fun abiVersion(): Int {
            if (!ensureLibraryLoaded()) return -1
            return nativeAbiVersion()
        }

        fun lastError(): String {
            if (!ensureLibraryLoaded()) return "native library not loaded"
            return nativeLastError().orEmpty()
        }

        fun create(config: WowtypeInitConfig): WowtypeBridge? {
            if (!ensureLibraryLoaded()) return null
            val handle = nativeCreate(config.toJson())
            return if (handle != 0L) WowtypeBridge(handle) else null
        }

        fun isVoiceModelReady(modelDir: String): Boolean {
            if (!ensureLibraryLoaded()) return false
            return nativeVoiceModelReady(modelDir)
        }

        fun warmupVoiceModel(modelDir: String): Boolean {
            if (!ensureLibraryLoaded()) return false
            return nativeVoiceWarmup(modelDir)
        }

        fun createVoiceSession(modelDir: String): WtLocalAsrSession? {
            if (!ensureLibraryLoaded()) return null
            val handle = nativeVoiceCreate(modelDir)
            return if (handle != 0L) WtLocalAsrSession(handle) else null
        }

        internal fun voiceFeedPcm(handle: Long, pcm: ShortArray, len: Int): String {
            return nativeVoiceFeedPcm(handle, pcm, len).orEmpty()
        }

        internal fun voicePushPcm(handle: Long, pcm: ShortArray, len: Int) {
            nativeVoicePushPcm(handle, pcm, len)
        }

        internal fun voiceRefreshPartial(handle: Long): String {
            return nativeVoiceRefreshPartial(handle).orEmpty()
        }

        internal fun voiceFinish(handle: Long): String {
            return nativeVoiceFinish(handle).orEmpty()
        }

        internal fun voiceDestroy(handle: Long) {
            nativeVoiceDestroy(handle)
        }

        @JvmStatic
        private external fun nativeAbiVersion(): Int

        @JvmStatic
        private external fun nativeLastError(): String?

        @JvmStatic
        private external fun nativeCreate(configJson: String): Long

        @JvmStatic
        private external fun nativeDestroy(handle: Long)

        @JvmStatic
        private external fun nativeKey(
            handle: Long,
            keysym: Int,
            modifiers: Int,
            release: Boolean,
            prevChar: Int,
            hints: Int,
        ): String?

        @JvmStatic
        private external fun nativeChoose(handle: Long, index: Int): String?

        @JvmStatic
        private external fun nativeReset(handle: Long, commitPending: Boolean): String?

        @JvmStatic
        private external fun nativeSetMode(handle: Long, mode: Int): String?

        @JvmStatic
        private external fun nativeSetContext(handle: Long, context: String)

        @JvmStatic
        private external fun nativeApplySettings(
            handle: Long,
            shuangpin: Boolean,
            shuangpinScheme: String,
            fuzzy: Boolean,
            traditional: Boolean,
        )

        @JvmStatic
        private external fun nativeReleaseMemory(handle: Long)

        @JvmStatic
        private external fun nativeSaveUserData(handle: Long): Boolean

        @JvmStatic
        private external fun nativePredict(handle: Long, prevText: String, limit: Int): String?

        @JvmStatic
        private external fun nativeT9Decode(handle: Long, lockedPrefix: String, digits: String, limit: Int): String?

        @JvmStatic
        private external fun nativeVoiceModelReady(modelDir: String): Boolean

        @JvmStatic
        private external fun nativeVoiceWarmup(modelDir: String): Boolean

        @JvmStatic
        private external fun nativeVoiceCreate(modelDir: String): Long

        @JvmStatic
        private external fun nativeVoiceFeedPcm(handle: Long, pcm: ShortArray, len: Int): String?

        @JvmStatic
        private external fun nativeVoicePushPcm(handle: Long, pcm: ShortArray, len: Int)

        @JvmStatic
        private external fun nativeVoiceRefreshPartial(handle: Long): String?

        @JvmStatic
        private external fun nativeVoiceFinish(handle: Long): String?

        @JvmStatic
        private external fun nativeVoiceDestroy(handle: Long)
    }
}
