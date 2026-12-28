package com.wowtype.ime.core

import android.content.Context
import android.util.Base64
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * 轻量级 WebDAV 跨端用户词库双向同步器（零第三方依赖）：
 * - 同步文件：user_dict.tsv（自造词/词频）与 history.tsv（个人搭配与习惯）
 * - 支持任意标准 WebDAV 服务（坚果云 / Nextcloud / AList / 自建 WebDAV）
 * - 采用按主键合并（保留较高权重/最新记录）避免多端互相覆盖丢失学习数据
 */
object WebDavSyncManager {

    data class SyncReport(
        val userDictEntries: Int,
        val historyEntries: Int,
        val pulledRemote: Boolean,
        val timestamp: String,
    )

    private fun normalizeBaseUrl(raw: String): String {
        val trimmed = raw.trim().trimEnd('/')
        require(trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
            "WebDAV 地址必须以 http:// 或 https:// 开头"
        }
        return trimmed
    }

    private fun authHeader(user: String, pass: String): String? {
        if (user.isBlank() && pass.isBlank()) return null
        val token = Base64.encodeToString("$user:$pass".toByteArray(Charsets.UTF_8), Base64.NO_WRAP)
        return "Basic $token"
    }

    fun testConnection(url: String, user: String, pass: String): Result<String> = runCatching {
        val base = normalizeBaseUrl(url)
        val conn = (URL("$base/").openConnection() as HttpURLConnection).apply {
            requestMethod = "OPTIONS"
            connectTimeout = 10_000
            readTimeout = 10_000
            authHeader(user, pass)?.let { setRequestProperty("Authorization", it) }
        }
        val code = conn.responseCode
        conn.disconnect()
        if (code in 200..299 || code == 207) {
            "连接成功（HTTP $code）"
        } else if (code == 401 || code == 403) {
            error("认证失败（HTTP $code），请检查用户名或应用专用密码")
        } else {
            error("服务器返回 HTTP $code")
        }
    }

    fun syncNow(context: Context): Result<SyncReport> = runCatching {
        val settings = WowtypePrefs.load(context)
        val base = normalizeBaseUrl(settings.webdavUrl)
        val auth = authHeader(settings.webdavUser, settings.webdavPass)
        val paths = WowtypePrefs.preparePaths(context)

        // 尝试创建远程目录（已存在时通常返回 405/301/200，忽略即可）
        runCatching {
            val mk = (URL("$base/").openConnection() as HttpURLConnection).apply {
                requestMethod = "MKCOL"
                connectTimeout = 10_000
                readTimeout = 10_000
                auth?.let { setRequestProperty("Authorization", it) }
            }
            mk.responseCode
            mk.disconnect()
        }

        val remoteUserDict = downloadText("$base/user_dict.tsv", auth)
        val remoteHistory = downloadText("$base/history.tsv", auth)
        val pulledRemote = remoteUserDict != null || remoteHistory != null

        val localUserDict = if (paths.userDictFile.exists()) paths.userDictFile.readText(Charsets.UTF_8) else ""
        val localHistory = if (paths.historyFile.exists()) paths.historyFile.readText(Charsets.UTF_8) else ""

        val mergedUserDict = mergeTsvKeepingMaxNumeric(localUserDict, remoteUserDict.orEmpty())
        val mergedHistory = mergeTsvKeepingMaxNumeric(localHistory, remoteHistory.orEmpty())

        paths.userDir.mkdirs()
        if (mergedUserDict.isNotEmpty()) {
            paths.userDictFile.writeText(mergedUserDict, Charsets.UTF_8)
            uploadText("$base/user_dict.tsv", auth, mergedUserDict)
        }
        if (mergedHistory.isNotEmpty()) {
            paths.historyFile.writeText(mergedHistory, Charsets.UTF_8)
            uploadText("$base/history.tsv", auth, mergedHistory)
        }

        val ts = SimpleDateFormat("MM-dd HH:mm:ss", Locale.getDefault()).format(Date())
        val userCount = countNonCommentLines(mergedUserDict)
        val histCount = countNonCommentLines(mergedHistory)
        WowtypePrefs.save(
            context,
            settings.copy(webdavLastSync = "$ts（词条 $userCount · 历史 $histCount）")
        )
        WowtypePrefs.bumpAssetVersion(context)
        SyncReport(
            userDictEntries = userCount,
            historyEntries = histCount,
            pulledRemote = pulledRemote,
            timestamp = ts,
        )
    }

    private fun downloadText(fileUrl: String, auth: String?): String? {
        val conn = (URL(fileUrl).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = 12_000
            readTimeout = 20_000
            auth?.let { setRequestProperty("Authorization", it) }
        }
        return try {
            when (val code = conn.responseCode) {
                in 200..299 -> conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
                404 -> null
                401, 403 -> error("WebDAV 认证失败（HTTP $code）")
                else -> error("拉取 $fileUrl 失败（HTTP $code）")
            }
        } finally {
            conn.disconnect()
        }
    }

    private fun uploadText(fileUrl: String, auth: String?, content: String) {
        val bytes = content.toByteArray(Charsets.UTF_8)
        val conn = (URL(fileUrl).openConnection() as HttpURLConnection).apply {
            requestMethod = "PUT"
            doOutput = true
            connectTimeout = 12_000
            readTimeout = 20_000
            setRequestProperty("Content-Type", "text/tab-separated-values; charset=utf-8")
            auth?.let { setRequestProperty("Authorization", it) }
            setFixedLengthStreamingMode(bytes.size)
        }
        try {
            conn.outputStream.use { it.write(bytes) }
            val code = conn.responseCode
            check(code in 200..299) { "上传 $fileUrl 失败（HTTP $code）" }
        } finally {
            conn.disconnect()
        }
    }

    /**
     * 对 TSV 文件按前两列（或整行非数值列）作为主键合并，数值列取较大值，注释行保留在头部。
     */
    internal fun mergeTsvKeepingMaxNumeric(local: String, remote: String): String {
        val comments = LinkedHashSet<String>()
        val rows = LinkedHashMap<String, Pair<Double, String>>()

        fun ingest(text: String) {
            for (rawLine in text.lineSequence()) {
                val line = rawLine.trimEnd('\r')
                if (line.isBlank()) continue
                if (line.startsWith("#")) {
                    comments.add(line)
                    continue
                }
                val cols = line.split('\t')
                val key: String
                val score: Double
                if (cols.size >= 3) {
                    val lastNum = cols.last().toDoubleOrNull()
                    if (lastNum != null) {
                        key = cols.dropLast(1).joinToString("\t")
                        score = lastNum
                    } else {
                        key = cols.take(2).joinToString("\t")
                        score = cols.getOrNull(2)?.toDoubleOrNull() ?: 0.0
                    }
                } else {
                    key = line
                    score = 0.0
                }
                val prev = rows[key]
                if (prev == null || score >= prev.first) {
                    rows[key] = score to line
                }
            }
        }

        ingest(remote)
        ingest(local)

        if (comments.isEmpty() && rows.isEmpty()) return ""
        return buildString {
            for (c in comments) appendLine(c)
            for ((_, line) in rows.values) appendLine(line)
        }
    }

    private fun countNonCommentLines(text: String): Int {
        return text.lineSequence().count { it.isNotBlank() && !it.startsWith("#") }
    }
}
