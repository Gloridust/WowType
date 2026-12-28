package com.wowtype.ime.voice

import android.content.Context
import com.wowtype.ime.core.WowtypeBridge
import com.wowtype.ime.core.WowtypePrefs
import java.io.BufferedInputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.zip.ZipInputStream

/**
 * 微信输入法同源离线语音模型包（wtlocal）下载、MD5 校验与纯 Java 双层解包器。
 * 常量与 `voice/src/wtlocal/pack.rs` 保持严格一致，不随 APK 分发。
 */
object WtLocalModelManager {

    const val PACK_URL =
        "https://download.z.weixin.qq.com/publish_words/v1/ime_asr_decoder_model/20260710220526250_ime_asr_decoder_model.apk"
    const val EXPECTED_SIZE = 102_920_639L
    const val EXPECTED_MD5 = "28386481eb94ff73b28ee3949c0cf690"
    private const val INNER_ZIP = "ime_asr_decoder_model.zip"
    private const val DICT_NAME = "dict.decoder.utf8.txt"

    fun modelDir(context: Context): File {
        val root = File(context.filesDir, "wowtype")
        return File(root, "wtlocal").apply { mkdirs() }
    }

    fun isReady(context: Context): Boolean {
        val dir = modelDir(context)
        return WowtypeBridge.isVoiceModelReady(dir.absolutePath)
    }

    fun installedSizeBytes(context: Context): Long {
        val dir = modelDir(context)
        return dir.listFiles()?.sumOf { if (it.isFile) it.length() else 0L } ?: 0L
    }

    fun deleteModel(context: Context) {
        val dir = modelDir(context)
        dir.listFiles()?.forEach { it.deleteRecursively() }
    }

    /**
     * 从官方 CDN 下载模型包、校验 MD5 并解压出 `.xnet` + `dict.decoder.utf8.txt`。
     */
    fun downloadAndInstall(
        context: Context,
        onProgress: (percent: Int, stage: String) -> Unit,
    ): Result<File> = runCatching {
        val root = File(context.filesDir, "wowtype").apply { mkdirs() }
        val targetDir = modelDir(context)
        val tmpDir = File(root, "wtlocal.tmp")
        val packFile = File(root, "wtlocal.apk.part")

        onProgress(0, "正在连接语音模型 CDN...")
        val conn = (URL(PACK_URL).openConnection() as HttpURLConnection).apply {
            connectTimeout = 15_000
            readTimeout = 30_000
            instanceFollowRedirects = true
        }
        val code = conn.responseCode
        check(code in 200..299) { "下载失败，HTTP $code" }
        val total = conn.contentLengthLong.takeIf { it > 0 } ?: EXPECTED_SIZE

        val md5 = MessageDigest.getInstance("MD5")
        var downloaded = 0L
        var lastPct = -1
        conn.inputStream.use { ins ->
            FileOutputStream(packFile).use { outs ->
                val buf = ByteArray(64 * 1024)
                while (true) {
                    val read = ins.read(buf)
                    if (read <= 0) break
                    outs.write(buf, 0, read)
                    md5.update(buf, 0, read)
                    downloaded += read
                    val pct = ((downloaded * 90L) / total).toInt().coerceIn(0, 90)
                    if (pct != lastPct) {
                        lastPct = pct
                        val mb = downloaded / (1024.0 * 1024.0)
                        onProgress(pct, String.format("正在下载离线语音模型 %.1f / %.1f MB", mb, total / (1024.0 * 1024.0)))
                    }
                }
            }
        }

        val actualMd5 = md5.digest().joinToString("") { "%02x".format(it) }
        if (!actualMd5.equals(EXPECTED_MD5, ignoreCase = true)) {
            packFile.delete()
            error("模型包 MD5 校验失败（$actualMd5）")
        }

        onProgress(92, "校验通过，正在解压模型...")
        tmpDir.deleteRecursively()
        tmpDir.mkdirs()

        val innerFile = File(tmpDir, INNER_ZIP)
        ZipInputStream(BufferedInputStream(FileInputStream(packFile))).use { zis ->
            while (true) {
                val entry = zis.nextEntry ?: break
                if (entry.name.endsWith(INNER_ZIP)) {
                    FileOutputStream(innerFile).use { out -> zis.copyTo(out, 64 * 1024) }
                    break
                }
            }
        }
        check(innerFile.exists() && innerFile.length() > 0L) { "外层模型包缺少 $INNER_ZIP" }

        ZipInputStream(BufferedInputStream(FileInputStream(innerFile))).use { zis ->
            while (true) {
                val entry = zis.nextEntry ?: break
                if (entry.isDirectory) continue
                val baseName = File(entry.name).name
                if (baseName.endsWith(".xnet") || baseName == DICT_NAME) {
                    val dest = File(tmpDir, baseName)
                    FileOutputStream(dest).use { out -> zis.copyTo(out, 64 * 1024) }
                }
            }
        }
        innerFile.delete()
        packFile.delete()

        onProgress(97, "正在验证离线语音模型...")
        check(WowtypeBridge.warmupVoiceModel(tmpDir.absolutePath)) {
            "模型加载验证失败：${WowtypeBridge.lastError()}"
        }

        targetDir.deleteRecursively()
        check(tmpDir.renameTo(targetDir)) { "无法移动模型目录到正式位置" }
        WowtypePrefs.bumpAssetVersion(context)
        onProgress(100, "离线语音模型已就绪")
        targetDir
    }
}
