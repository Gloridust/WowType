package com.wowtype.ime.core

import android.content.Context
import org.json.JSONArray
import org.tukaani.xz.XZInputStream
import java.io.BufferedInputStream
import java.io.EOFException
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.zip.GZIPInputStream
import java.util.zip.ZipInputStream

/**
 * 词库与语言模型在线下载管理器：
 * - 支持直接下载原始文件（.tsv / .lm / .bin）或自动流式解压 .xz / .tar.gz / .tgz / .gz / .zip
 * - 内置官方 words.lm、nnlm.bin 直链及 GitHub Release 万象词库包自动发现
 * - 原子替换至 App 私有 data 目录并清理旧 .wcache，随后递增 asset_version 触发输入法热重载
 */
object AssetDownloadManager {

    const val DEFAULT_GITHUB_MIRROR = "https://gh-proxy.com/"
    const val OFFICIAL_WORDS_LM_URL =
        "https://github.com/Gloridust/WowType/releases/download/lm-2026.11.09/words.lm.xz"
    const val OFFICIAL_NNLM_URL =
        "https://github.com/Gloridust/WowType/releases/download/nnlm-2026.11.17/nnlm.bin.xz"
    private const val GITHUB_RELEASES_API =
        "https://api.github.com/repos/Gloridust/WowType/releases?per_page=30"
    private const val WANXIANG_PREFIX = "wowtype-data-wanxiang-"
    private const val WANXIANG_SUFFIX = ".tar.gz"
    private val VERSION_REGEX = Regex("^[0-9][0-9A-Za-z.]*$")

    private val GITHUB_DOWNLOAD_HOSTS = setOf(
        "github.com",
        "raw.githubusercontent.com",
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
        "codeload.github.com",
    )

    fun isGitHubDownloadUrl(url: String): Boolean {
        val host = TranslateEngine.urlHost(url).lowercase()
        return host in GITHUB_DOWNLOAD_HOSTS
    }

    fun applyGitHubMirror(url: String, mirrorPrefix: String = DEFAULT_GITHUB_MIRROR): String {
        val trimmed = url.trim()
        val prefix = mirrorPrefix.trim().trimEnd('/') + "/"
        if (trimmed.startsWith(prefix, ignoreCase = true)) return trimmed
        return if (isGitHubDownloadUrl(trimmed)) "$prefix$trimmed" else trimmed
    }

    private fun buildCandidateUrls(url: String, preferMirror: Boolean): List<Pair<String, Boolean>> {
        val trimmed = url.trim()
        val prefix = DEFAULT_GITHUB_MIRROR.trimEnd('/') + "/"
        if (trimmed.startsWith(prefix, ignoreCase = true)) {
            return listOf(trimmed to true)
        }
        val host = TranslateEngine.urlHost(trimmed).lowercase()
        val canMirror = host in GITHUB_DOWNLOAD_HOSTS || host == "api.github.com"
        if (!canMirror) return listOf(trimmed to false)
        val mirrored = "$prefix$trimmed"
        return if (preferMirror) {
            listOf(mirrored to true, trimmed to false)
        } else {
            listOf(trimmed to false, mirrored to true)
        }
    }

    fun downloadLatestWanxiangLexicon(
        context: Context,
        onProgress: (percent: Int, stage: String) -> Unit,
    ): Result<File> = runCatching {
        onProgress(0, "正在查询官方最新万象词库包...")
        var jsonText: String? = null
        var lastErr: Throwable? = null
        for ((apiUrl, viaMirror) in buildCandidateUrls(GITHUB_RELEASES_API, preferMirror = false)) {
            val attempt = runCatching {
                val conn = (URL(apiUrl).openConnection() as HttpURLConnection).apply {
                    connectTimeout = 15_000
                    readTimeout = 20_000
                    instanceFollowRedirects = true
                    setRequestProperty("Accept", "application/vnd.github+json")
                    setRequestProperty("User-Agent", "WowType-Android/1.0")
                }
                val code = conn.responseCode
                check(code in 200..299) {
                    "查询 GitHub Release 失败（${if (viaMirror) "镜像" else "直连"}），HTTP $code"
                }
                conn.inputStream.bufferedReader().use { it.readText() }
            }
            if (attempt.isSuccess) {
                jsonText = attempt.getOrThrow()
                break
            } else {
                lastErr = attempt.exceptionOrNull()
            }
        }
        val releases = JSONArray(jsonText ?: throw (lastErr ?: IllegalStateException("查询 GitHub Release 失败")))

        var bestName: String? = null
        var bestVersion: String? = null
        var bestUrl: String? = null

        for (i in 0 until releases.length()) {
            val rel = releases.optJSONObject(i) ?: continue
            val assets = rel.optJSONArray("assets") ?: continue
            for (j in 0 until assets.length()) {
                val asset = assets.optJSONObject(j) ?: continue
                val name = asset.optString("name", "")
                val url = asset.optString("browser_download_url", "")
                val ver = parseWanxiangVersion(name) ?: continue
                if (url.isBlank()) continue
                if (bestVersion == null || compareVersions(ver, bestVersion) > 0) {
                    bestName = name
                    bestVersion = ver
                    bestUrl = url
                }
            }
        }

        val downloadUrl = bestUrl
            ?: error("未在官方 GitHub Release 中找到万象词库包（wowtype-data-wanxiang-*.tar.gz）")
        onProgress(5, "已找到 ${bestName ?: "万象词库"}，开始下载...")
        downloadAsset(context, downloadUrl, WowtypePrefs.FILE_LEXICON, onProgress).getOrThrow()
    }

    fun downloadAsset(
        context: Context,
        urlString: String,
        targetFileName: String,
        onProgress: (percent: Int, stage: String) -> Unit,
    ): Result<File> = runCatching {
        val trimmed = urlString.trim()
        require(trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
            "请输入合法的 http/https 下载地址"
        }

        val paths = WowtypePrefs.preparePaths(context)
        val dest = File(paths.dataDir, targetFileName)
        val rawPart = File(paths.dataDir, "$targetFileName.download.part")
        val extractedPart = File(paths.dataDir, "$targetFileName.extract.part")
        rawPart.delete()
        extractedPart.delete()

        val candidates = buildCandidateUrls(trimmed, preferMirror = true)
        var lastDownloadErr: Throwable? = null
        var downloadedOk = false
        for ((idx, pair) in candidates.withIndex()) {
            val (fetchUrl, _) = pair
            rawPart.delete()
            onProgress(
                0,
                if (idx == 0) "正在连接下载 $targetFileName..."
                else "正在切换线路重试下载 $targetFileName..."
            )
            val attempt = runCatching {
                val conn = (URL(fetchUrl).openConnection() as HttpURLConnection).apply {
                    connectTimeout = 15_000
                    readTimeout = 45_000
                    instanceFollowRedirects = true
                    setRequestProperty("User-Agent", "WowType-Android/1.0")
                }
                val code = conn.responseCode
                check(code in 200..299) { "下载失败，HTTP $code" }
                val total = conn.contentLengthLong

                var downloaded = 0L
                var lastPct = -1
                conn.inputStream.use { ins ->
                    FileOutputStream(rawPart).use { outs ->
                        val buf = ByteArray(64 * 1024)
                        while (true) {
                            val read = ins.read(buf)
                            if (read <= 0) break
                            outs.write(buf, 0, read)
                            downloaded += read
                            val pct = if (total > 0L) {
                                ((downloaded * 85L) / total).toInt().coerceIn(1, 85)
                            } else {
                                ((downloaded / (256 * 1024L)).toInt() % 80).coerceIn(5, 80)
                            }
                            if (pct != lastPct) {
                                lastPct = pct
                                val mb = downloaded / (1024.0 * 1024.0)
                                val msg = if (total > 0L) {
                                    String.format("正在下载 %s %.1f / %.1f MB", targetFileName, mb, total / (1024.0 * 1024.0))
                                } else {
                                    String.format("正在下载 %s %.1f MB", targetFileName, mb)
                                }
                                onProgress(pct, msg)
                            }
                        }
                    }
                }
                check(rawPart.exists() && rawPart.length() > 0L) { "下载文件为空" }
            }
            if (attempt.isSuccess) {
                downloadedOk = true
                break
            } else {
                lastDownloadErr = attempt.exceptionOrNull()
            }
        }
        if (!downloadedOk) {
            throw (lastDownloadErr ?: IllegalStateException("下载失败"))
        }

        val cleanPath = trimmed.substringBefore('?').substringBefore('#').lowercase()
        val finalCandidate: File = when {
            cleanPath.endsWith(".tar.gz") || cleanPath.endsWith(".tgz") -> {
                onProgress(90, "正在解压 TAR.GZ 归档...")
                GZIPInputStream(BufferedInputStream(FileInputStream(rawPart))).use { gzis ->
                    extractFromTar(gzis, targetFileName, extractedPart)
                }
                rawPart.delete()
                extractedPart
            }
            cleanPath.endsWith(".xz") -> {
                onProgress(90, "正在解压 XZ 文件...")
                XZInputStream(BufferedInputStream(FileInputStream(rawPart))).use { xzis ->
                    FileOutputStream(extractedPart).use { out ->
                        xzis.copyTo(out, 64 * 1024)
                    }
                }
                rawPart.delete()
                check(extractedPart.exists() && extractedPart.length() > 0L) { "XZ 解压结果为空" }
                extractedPart
            }
            cleanPath.endsWith(".gz") -> {
                onProgress(90, "正在解压 GZIP 文件...")
                GZIPInputStream(BufferedInputStream(FileInputStream(rawPart))).use { gzis ->
                    FileOutputStream(extractedPart).use { out ->
                        gzis.copyTo(out, 64 * 1024)
                    }
                }
                rawPart.delete()
                extractedPart
            }
            cleanPath.endsWith(".zip") -> {
                onProgress(90, "正在解压 ZIP 文件...")
                var found = false
                ZipInputStream(BufferedInputStream(FileInputStream(rawPart))).use { zis ->
                    while (true) {
                        val entry = zis.nextEntry ?: break
                        if (entry.isDirectory) continue
                        val base = File(entry.name).name
                        if (base.equals(targetFileName, ignoreCase = true) || !found) {
                            FileOutputStream(extractedPart).use { out ->
                                zis.copyTo(out, 64 * 1024)
                            }
                            found = true
                            if (base.equals(targetFileName, ignoreCase = true)) break
                        }
                    }
                }
                rawPart.delete()
                check(found && extractedPart.length() > 0L) { "ZIP 中未找到有效文件" }
                extractedPart
            }
            else -> rawPart
        }

        onProgress(96, "正在校验并应用 $targetFileName...")
        if (dest.exists()) dest.delete()
        check(finalCandidate.renameTo(dest)) { "无法写入目标文件 $targetFileName" }

        if (targetFileName == WowtypePrefs.FILE_LEXICON) {
            File(paths.dataDir, "${WowtypePrefs.FILE_LEXICON}.wcache").delete()
            paths.cacheDir.listFiles()?.forEach { f ->
                if (f.name.endsWith(".wcache")) f.delete()
            }
        }
        WowtypePrefs.bumpAssetVersion(context)
        onProgress(100, "$targetFileName 已就绪")
        dest
    }

    /**
     * 轻量 POSIX / USTAR tar 流式提取器，按 spec/lexicon-pack.json 校验安全路径并提取目标文件。
     */
    private fun extractFromTar(tarStream: InputStream, targetFileName: String, outFile: File) {
        val header = ByteArray(512)
        val buf = ByteArray(64 * 1024)
        var extracted = false

        while (true) {
            val readHeader = readFullyOrEof(tarStream, header)
            if (readHeader == 0 || header.all { it == 0.toByte() }) break
            check(readHeader == 512) { "TAR 归档头不完整" }

            val name = readTarString(header, 0, 100)
            val prefix = readTarString(header, 345, 155)
            val fullName = if (prefix.isNotEmpty()) "$prefix/$name" else name
            val typeFlag = header[156].toInt().toChar()
            val size = parseTarOctal(header, 124, 12)
            val normalized = normalizeTarEntryName(fullName)

            val isRegular = typeFlag == '0' || typeFlag == '\u0000'
            val matched = isRegular &&
                normalized != null &&
                File(normalized).name.equals(targetFileName, ignoreCase = true)

            if (matched) {
                FileOutputStream(outFile).use { out ->
                    var remaining = size
                    while (remaining > 0L) {
                        val toRead = minOf(remaining, buf.size.toLong()).toInt()
                        val n = tarStream.read(buf, 0, toRead)
                        if (n <= 0) throw EOFException("TAR 条目数据不完整")
                        out.write(buf, 0, n)
                        remaining -= n
                    }
                }
                extracted = true
                break
            } else {
                skipExact(tarStream, size)
            }

            val pad = ((512L - (size % 512L)) % 512L)
            if (pad > 0L) {
                skipExact(tarStream, pad)
            }
        }

        check(extracted && outFile.exists() && outFile.length() > 0L) {
            "TAR.GZ 中未找到 $targetFileName"
        }
    }

    private fun normalizeTarEntryName(raw: String): String? {
        var s = raw.trim()
        if (s == "." || s == "./") return ""
        if (s.startsWith("./")) s = s.removePrefix("./")
        if (s.isEmpty() || s.startsWith("/") || s.contains("..")) return null
        return s
    }

    private fun readTarString(buf: ByteArray, offset: Int, len: Int): String {
        var end = offset
        val limit = offset + len
        while (end < limit && buf[end] != 0.toByte()) end++
        return String(buf, offset, end - offset, Charsets.UTF_8).trim()
    }

    private fun parseTarOctal(buf: ByteArray, offset: Int, len: Int): Long {
        val str = readTarString(buf, offset, len).trim()
        if (str.isEmpty()) return 0L
        return str.toLongOrNull(8) ?: 0L
    }

    private fun readFullyOrEof(ins: InputStream, dst: ByteArray): Int {
        var total = 0
        while (total < dst.size) {
            val n = ins.read(dst, total, dst.size - total)
            if (n < 0) break
            total += n
        }
        return total
    }

    private fun skipExact(ins: InputStream, bytes: Long) {
        var remaining = bytes
        val sink = ByteArray(8192)
        while (remaining > 0L) {
            val toRead = minOf(remaining, sink.size.toLong()).toInt()
            val n = ins.read(sink, 0, toRead)
            if (n <= 0) throw EOFException("TAR 归档提前结束")
            remaining -= n
        }
    }

    private fun parseWanxiangVersion(name: String): String? {
        if (!name.startsWith(WANXIANG_PREFIX) || !name.endsWith(WANXIANG_SUFFIX)) return null
        val ver = name.removePrefix(WANXIANG_PREFIX).removeSuffix(WANXIANG_SUFFIX)
        if (ver.isEmpty() || !VERSION_REGEX.matches(ver)) return null
        return ver
    }

    private fun compareVersions(a: String, b: String): Int {
        val pa = a.split('.')
        val pb = b.split('.')
        val n = maxOf(pa.size, pb.size)
        for (i in 0 until n) {
            val sa = pa.getOrElse(i) { "0" }
            val sb = pb.getOrElse(i) { "0" }
            val na = sa.toLongOrNull()
            val nb = sb.toLongOrNull()
            val cmp = if (na != null && nb != null) na.compareTo(nb) else sa.compareTo(sb)
            if (cmp != 0) return cmp
        }
        return 0
    }
}
