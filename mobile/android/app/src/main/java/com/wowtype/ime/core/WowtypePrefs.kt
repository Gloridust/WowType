package com.wowtype.ime.core

import android.content.Context
import android.net.Uri
import java.io.File

data class WowtypeSettings(
    val shuangpin: Boolean = false,
    val shuangpinScheme: String = "xiaohe",
    val fuzzy: Boolean = false,
    val traditional: Boolean = false,
    val voiceAutoClean: Boolean = true,
    val voiceLocale: String = "zh-CN",
    val keyboardHeightMode: Int = 1, // 0=紧凑(212dp), 1=标准(236dp), 2=舒适(264dp)
    val hapticStrength: Int = 1,     // 0=关闭, 1=轻柔, 2=标准, 3=强劲
    val keySoundEnabled: Boolean = false,
    val aiApiBaseUrl: String = "",
    val aiApiKey: String = "",
    val aiModel: String = "gpt-4o-mini",
    val translateEngine: String = TranslateEngine.ENGINE_BILIBILI,
    val translateBilibiliModel: String = TranslateEngine.BILIBILI_DEFAULT_MODEL,
    val translateBaseUrl: String = "",
    val translateApiKey: String = "",
    val translateModel: String = "",
    val translateSource: String = TranslateEngine.SOURCE_AUTO,
    val translateTarget: String = "en",
    val translateFormal: Boolean = false,
    val webdavUrl: String = "",
    val webdavUser: String = "",
    val webdavPass: String = "",
    val webdavLastSync: String = "",
)

data class WowtypePaths(
    val dataDir: File,
    val userDir: File,
    val cacheDir: File,
    val recordingsDir: File,
    val lexiconFile: File,
    val isCustomLexicon: Boolean,
    val lmFile: File?,
    val nnlmFile: File?,
    val s2tFile: File?,
    val userDictFile: File,
    val historyFile: File,
)

object WowtypePrefs {
    private const val PREFS_NAME = "wowtype_ime_prefs"
    private const val KEY_SHUANGPIN = "shuangpin"
    private const val KEY_SHUANGPIN_SCHEME = "shuangpin_scheme"
    private const val KEY_FUZZY = "fuzzy"
    private const val KEY_TRADITIONAL = "traditional"
    private const val KEY_VOICE_AUTO_CLEAN = "voice_auto_clean"
    private const val KEY_VOICE_LOCALE = "voice_locale"
    private const val KEY_KEYBOARD_HEIGHT = "keyboard_height_mode"
    private const val KEY_HAPTIC_STRENGTH = "haptic_strength"
    private const val KEY_SOUND_ENABLED = "key_sound_enabled"
    private const val KEY_AI_API_BASE_URL = "ai_api_base_url"
    private const val KEY_AI_API_KEY = "ai_api_key"
    private const val KEY_AI_MODEL = "ai_model"
    private const val KEY_TRANSLATE_ENGINE = "translate_engine"
    private const val KEY_TRANSLATE_BILIBILI_MODEL = "translate_bilibili_model"
    private const val KEY_TRANSLATE_BASE_URL = "translate_base_url"
    private const val KEY_TRANSLATE_API_KEY = "translate_api_key"
    private const val KEY_TRANSLATE_MODEL = "translate_model"
    private const val KEY_TRANSLATE_SOURCE = "translate_source"
    private const val KEY_TRANSLATE_TARGET = "translate_target"
    private const val KEY_TRANSLATE_FORMAL = "translate_formal"
    private const val KEY_WEBDAV_URL = "webdav_url"
    private const val KEY_WEBDAV_USER = "webdav_user"
    private const val KEY_WEBDAV_PASS = "webdav_pass"
    private const val KEY_WEBDAV_LAST_SYNC = "webdav_last_sync"
    private const val KEY_ASSET_VERSION = "asset_version"

    const val FILE_LEXICON = "lexicon.tsv"
    const val FILE_WORD_LM = "words.lm"
    const val FILE_NNLM = "nnlm.bin"

    fun keyboardHeightDp(mode: Int): Int = when (mode) {
        0 -> 212
        2 -> 264
        else -> 236
    }

    fun load(context: Context): WowtypeSettings {
        val sp = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return WowtypeSettings(
            shuangpin = sp.getBoolean(KEY_SHUANGPIN, false),
            shuangpinScheme = sp.getString(KEY_SHUANGPIN_SCHEME, "xiaohe") ?: "xiaohe",
            fuzzy = sp.getBoolean(KEY_FUZZY, false),
            traditional = sp.getBoolean(KEY_TRADITIONAL, false),
            voiceAutoClean = sp.getBoolean(KEY_VOICE_AUTO_CLEAN, true),
            voiceLocale = sp.getString(KEY_VOICE_LOCALE, "zh-CN") ?: "zh-CN",
            keyboardHeightMode = sp.getInt(KEY_KEYBOARD_HEIGHT, 1).coerceIn(0, 2),
            hapticStrength = sp.getInt(KEY_HAPTIC_STRENGTH, 1).coerceIn(0, 3),
            keySoundEnabled = sp.getBoolean(KEY_SOUND_ENABLED, false),
            aiApiBaseUrl = sp.getString(KEY_AI_API_BASE_URL, "") ?: "",
            aiApiKey = sp.getString(KEY_AI_API_KEY, "") ?: "",
            aiModel = sp.getString(KEY_AI_MODEL, "gpt-4o-mini") ?: "gpt-4o-mini",
            translateEngine = sp.getString(KEY_TRANSLATE_ENGINE, TranslateEngine.ENGINE_BILIBILI)
                ?: TranslateEngine.ENGINE_BILIBILI,
            translateBilibiliModel = sp.getString(
                KEY_TRANSLATE_BILIBILI_MODEL,
                TranslateEngine.BILIBILI_DEFAULT_MODEL
            ) ?: TranslateEngine.BILIBILI_DEFAULT_MODEL,
            translateBaseUrl = sp.getString(KEY_TRANSLATE_BASE_URL, "") ?: "",
            translateApiKey = sp.getString(KEY_TRANSLATE_API_KEY, "") ?: "",
            translateModel = sp.getString(KEY_TRANSLATE_MODEL, "") ?: "",
            translateSource = sp.getString(KEY_TRANSLATE_SOURCE, TranslateEngine.SOURCE_AUTO)
                ?: TranslateEngine.SOURCE_AUTO,
            translateTarget = sp.getString(KEY_TRANSLATE_TARGET, "en") ?: "en",
            translateFormal = sp.getBoolean(KEY_TRANSLATE_FORMAL, false),
            webdavUrl = sp.getString(KEY_WEBDAV_URL, "") ?: "",
            webdavUser = sp.getString(KEY_WEBDAV_USER, "") ?: "",
            webdavPass = sp.getString(KEY_WEBDAV_PASS, "") ?: "",
            webdavLastSync = sp.getString(KEY_WEBDAV_LAST_SYNC, "") ?: "",
        )
    }

    fun save(context: Context, settings: WowtypeSettings) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_SHUANGPIN, settings.shuangpin)
            .putString(KEY_SHUANGPIN_SCHEME, settings.shuangpinScheme)
            .putBoolean(KEY_FUZZY, settings.fuzzy)
            .putBoolean(KEY_TRADITIONAL, settings.traditional)
            .putBoolean(KEY_VOICE_AUTO_CLEAN, settings.voiceAutoClean)
            .putString(KEY_VOICE_LOCALE, settings.voiceLocale)
            .putInt(KEY_KEYBOARD_HEIGHT, settings.keyboardHeightMode.coerceIn(0, 2))
            .putInt(KEY_HAPTIC_STRENGTH, settings.hapticStrength.coerceIn(0, 3))
            .putBoolean(KEY_SOUND_ENABLED, settings.keySoundEnabled)
            .putString(KEY_AI_API_BASE_URL, settings.aiApiBaseUrl.trim())
            .putString(KEY_AI_API_KEY, settings.aiApiKey.trim())
            .putString(KEY_AI_MODEL, settings.aiModel.trim().ifEmpty { "gpt-4o-mini" })
            .putString(KEY_TRANSLATE_ENGINE, settings.translateEngine)
            .putString(
                KEY_TRANSLATE_BILIBILI_MODEL,
                settings.translateBilibiliModel.trim().ifEmpty { TranslateEngine.BILIBILI_DEFAULT_MODEL }
            )
            .putString(KEY_TRANSLATE_BASE_URL, settings.translateBaseUrl.trim())
            .putString(KEY_TRANSLATE_API_KEY, settings.translateApiKey.trim())
            .putString(KEY_TRANSLATE_MODEL, settings.translateModel.trim())
            .putString(
                KEY_TRANSLATE_SOURCE,
                settings.translateSource.trim().ifEmpty { TranslateEngine.SOURCE_AUTO }
            )
            .putString(KEY_TRANSLATE_TARGET, settings.translateTarget.trim().ifEmpty { "en" })
            .putBoolean(KEY_TRANSLATE_FORMAL, settings.translateFormal)
            .putString(KEY_WEBDAV_URL, settings.webdavUrl.trim())
            .putString(KEY_WEBDAV_USER, settings.webdavUser.trim())
            .putString(KEY_WEBDAV_PASS, settings.webdavPass)
            .putString(KEY_WEBDAV_LAST_SYNC, settings.webdavLastSync)
            .apply()
    }

    fun assetVersion(context: Context): Long {
        return context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getLong(KEY_ASSET_VERSION, 0L)
    }

    fun bumpAssetVersion(context: Context): Long {
        val sp = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val next = sp.getLong(KEY_ASSET_VERSION, 0L) + 1L
        sp.edit().putLong(KEY_ASSET_VERSION, next).apply()
        return next
    }

    fun preparePaths(context: Context): WowtypePaths {
        val root = File(context.filesDir, "wowtype")
        val dataDir = File(root, "data").apply { mkdirs() }
        val userDir = File(root, "user").apply { mkdirs() }
        val cacheDir = File(context.cacheDir, "wowtype").apply { mkdirs() }
        val recordingsDir = File(root, "recordings").apply { mkdirs() }

        val demoLexicon = File(dataDir, "demo_lexicon.tsv")
        if (!demoLexicon.exists()) {
            copyAssetIfPresent(context, "wowtype/demo_lexicon.tsv", demoLexicon)
        }
        val s2tFile = File(dataDir, "s2t.tsv")
        if (!s2tFile.exists()) {
            copyAssetIfPresent(context, "wowtype/s2t.tsv", s2tFile)
        }

        // 首次启动自动释放 APK 内置的完整词库 (lexicon.tsv)、词级语言模型 (words.lm) 与整句增强神经模型 (nnlm.bin)
        val fullLexicon = File(dataDir, FILE_LEXICON)
        if (!fullLexicon.exists() || fullLexicon.length() == 0L) {
            copyAssetIfPresent(context, "wowtype/$FILE_LEXICON", fullLexicon)
        }
        val bundledLm = File(dataDir, FILE_WORD_LM)
        if (!bundledLm.exists() || bundledLm.length() == 0L) {
            copyAssetIfPresent(context, "wowtype/$FILE_WORD_LM", bundledLm)
        }
        val bundledNnlm = File(dataDir, FILE_NNLM)
        if (!bundledNnlm.exists() || bundledNnlm.length() == 0L) {
            copyAssetIfPresent(context, "wowtype/$FILE_NNLM", bundledNnlm)
        }

        val isCustom = fullLexicon.exists() && fullLexicon.length() > 0L
        val lexiconFile = if (isCustom) fullLexicon else demoLexicon
        val lmFile = bundledLm.takeIf { it.exists() && it.length() > 0L }
        val nnlmFile = bundledNnlm.takeIf { it.exists() && it.length() > 0L }

        return WowtypePaths(
            dataDir = dataDir,
            userDir = userDir,
            cacheDir = cacheDir,
            recordingsDir = recordingsDir,
            lexiconFile = lexiconFile,
            isCustomLexicon = isCustom,
            lmFile = lmFile,
            nnlmFile = nnlmFile,
            s2tFile = s2tFile.takeIf { it.exists() },
            userDictFile = File(userDir, "user_dict.tsv"),
            historyFile = File(userDir, "history.tsv"),
        )
    }

    fun importAssetFile(context: Context, sourceUri: Uri, targetFileName: String): Result<File> {
        return runCatching {
            val paths = preparePaths(context)
            val dest = File(paths.dataDir, targetFileName)
            val tmp = File(paths.dataDir, "$targetFileName.tmp")
            val input = context.contentResolver.openInputStream(sourceUri)
                ?: error("无法读取所选文件")
            input.use { ins ->
                tmp.outputStream().use { outs ->
                    ins.copyTo(outs, bufferSize = 64 * 1024)
                }
            }
            if (tmp.length() == 0L) {
                tmp.delete()
                error("导入的文件为空")
            }
            if (dest.exists()) {
                dest.delete()
            }
            check(tmp.renameTo(dest)) { "无法保存文件到私有目录" }

            if (targetFileName == FILE_LEXICON) {
                File(paths.dataDir, "$FILE_LEXICON.wcache").delete()
                paths.cacheDir.listFiles()?.forEach { f ->
                    if (f.name.endsWith(".wcache")) f.delete()
                }
            }
            bumpAssetVersion(context)
            dest
        }
    }

    fun resetCustomAssets(context: Context) {
        val paths = preparePaths(context)
        listOf(FILE_LEXICON, "$FILE_LEXICON.wcache", FILE_WORD_LM, FILE_NNLM).forEach { name ->
            File(paths.dataDir, name).delete()
        }
        paths.cacheDir.listFiles()?.forEach { f ->
            if (f.name.endsWith(".wcache")) f.delete()
        }
        // 重新释放 APK 内置的 lexicon.tsv 与 nnlm.bin
        preparePaths(context)
        bumpAssetVersion(context)
    }

    private fun copyAssetIfPresent(context: Context, assetPath: String, dest: File) {
        runCatching {
            val tmp = File(dest.parentFile, "${dest.name}.asset.tmp")
            context.assets.open(assetPath).use { input ->
                tmp.outputStream().use { output ->
                    input.copyTo(output, bufferSize = 64 * 1024)
                }
            }
            if (tmp.length() > 0L) {
                if (dest.exists()) dest.delete()
                tmp.renameTo(dest)
            } else {
                tmp.delete()
            }
        }
    }
}
