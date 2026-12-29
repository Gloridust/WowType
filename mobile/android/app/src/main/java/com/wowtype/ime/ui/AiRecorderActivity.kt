package com.wowtype.ime.ui

import android.Manifest
import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Bundle
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.webkit.JavascriptInterface
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import com.wowtype.ime.voice.AiNoteGenerator
import com.wowtype.ime.voice.AiNoteStore
import com.wowtype.ime.voice.AiRecordingNote
import com.wowtype.ime.voice.AiRecorderService
import com.wowtype.ime.voice.RecorderSessionBus
import com.wowtype.ime.voice.RecorderSnapshot
import java.io.File
import java.util.Locale
import java.util.concurrent.Executors

/**
 * 微信输入法 4.0 风格「AI 录音笔」页面：
 * - 支持前台服务后台/熄屏持续录音 + 实时流式转写
 * - 支持手动编辑/粘贴转写内容并一键生成可交互结构化 HTML 网页纪要
 * - 内嵌 WebView 实时预览（智能纪要 / 可勾选待办 / 关键词联动原文高亮）
 * - 支持历史记录回看、复制与系统分享
 */
class AiRecorderActivity : AppCompatActivity() {

    private val ioExecutor = Executors.newSingleThreadExecutor()

    private lateinit var timerView: TextView
    private lateinit var statusView: TextView
    private lateinit var recordBtn: Button
    private lateinit var generateBtn: Button
    private lateinit var transcriptEditor: EditText
    private lateinit var webView: WebView
    private lateinit var previewSection: LinearLayout
    private lateinit var historyContainer: LinearLayout
    private lateinit var tabStudioBtn: TextView
    private lateinit var tabHistoryBtn: TextView
    private lateinit var studioScroll: ScrollView
    private lateinit var historyScroll: ScrollView

    private var currentNote: AiRecordingNote? = null
    private var lastLoadedFinishedId: String? = null

    private val permissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) { grants ->
        val micOk = grants[Manifest.permission.RECORD_AUDIO] == true || hasMicPermission()
        if (micOk) {
            AiRecorderService.startRecording(applicationContext)
        } else {
            Toast.makeText(this, "需要麦克风权限才能启动 AI 录音笔", Toast.LENGTH_LONG).show()
        }
    }

    private val sessionListener: (RecorderSnapshot) -> Unit = { snap ->
        renderSnapshot(snap)
    }

    @SuppressLint("SetJavaScriptEnabled", "ClickableViewAccessibility")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val dp = resources.displayMetrics.density
        val pad = (14 * dp).toInt()
        val palette = WeTypeTheme.of(this)

        val page = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(palette.keyboardBg)
        }

        // 微信绿顶部导航栏（吃掉状态栏高度）
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(WeTypeTheme.WECHAT_GREEN)
            setPadding(pad, (12 * dp).toInt(), pad, (12 * dp).toInt())
        }
        val titleView = TextView(this).apply {
            text = "AI 录音笔"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 19f)
            setTypeface(typeface, Typeface.BOLD)
        }
        val backBtn = TextView(this).apply {
            text = "关闭"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setPadding((10 * dp).toInt(), (4 * dp).toInt(), (4 * dp).toInt(), (4 * dp).toInt())
            setOnClickListener { finish() }
        }
        header.addView(titleView, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        header.addView(backBtn)
        ViewCompat.setOnApplyWindowInsetsListener(header) { v, insets ->
            val top = insets.getInsets(WindowInsetsCompat.Type.statusBars()).top
            v.setPadding(pad, top + (12 * dp).toInt(), pad, (12 * dp).toInt())
            insets
        }
        page.addView(header, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))

        // 顶部 Tab：录音整理 / 历史纪要
        val tabBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setBackgroundColor(palette.toolbarBg)
            setPadding(pad, (8 * dp).toInt(), pad, (8 * dp).toInt())
        }
        tabStudioBtn = makeTabButton("录音与 AI 网页", true) { showTab(isStudio = true) }
        tabHistoryBtn = makeTabButton("历史记录", false) {
            refreshHistory()
            showTab(isStudio = false)
        }
        tabBar.addView(tabStudioBtn, LinearLayout.LayoutParams(0, (36 * dp).toInt(), 1f).apply { marginEnd = (8 * dp).toInt() })
        tabBar.addView(tabHistoryBtn, LinearLayout.LayoutParams(0, (36 * dp).toInt(), 1f))
        page.addView(tabBar, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))

        // 录制与实时整理页
        val studioContent = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, pad, pad, pad)
        }

        val recCard = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = GradientDrawable().apply {
                setColor(palette.toolbarBg)
                cornerRadius = 12f * dp
            }
            setPadding(pad, pad, pad, pad)
        }
        timerView = TextView(this).apply {
            text = "00:00"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 34f)
            setTypeface(Typeface.MONOSPACE, Typeface.BOLD)
            setTextColor(palette.textPrimary)
            gravity = Gravity.CENTER
        }
        statusView = TextView(this).apply {
            text = "支持熄屏/切后台持续录音与实时转写"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            setTextColor(palette.textSecondary)
            gravity = Gravity.CENTER
            setPadding(0, (4 * dp).toInt(), 0, (12 * dp).toInt())
        }
        val btnRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
        }
        recordBtn = Button(this).apply {
            text = "开始录音"
            setTextColor(Color.WHITE)
            background = GradientDrawable().apply {
                setColor(WeTypeTheme.WECHAT_GREEN)
                cornerRadius = 22f * dp
            }
            setOnClickListener {
                if (RecorderSessionBus.snapshot.isRecording) {
                    AiRecorderService.stopRecording(applicationContext)
                } else {
                    requestAndStartRecording()
                }
            }
        }
        generateBtn = Button(this).apply {
            text = "生成 AI 网页"
            setTextColor(palette.accentText)
            background = GradientDrawable().apply {
                setColor(palette.funcKeyBg)
                cornerRadius = 22f * dp
            }
            setOnClickListener {
                regenerateFromEditor()
            }
        }
        btnRow.addView(recordBtn, LinearLayout.LayoutParams(0, (44 * dp).toInt(), 1f).apply { marginEnd = (8 * dp).toInt() })
        btnRow.addView(generateBtn, LinearLayout.LayoutParams(0, (44 * dp).toInt(), 1f))

        recCard.addView(timerView)
        recCard.addView(statusView)
        recCard.addView(btnRow)
        studioContent.addView(recCard, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))

        // 可编辑逐字稿框（实时同步，也支持手动粘贴会议文本测试生成）
        studioContent.addView(TextView(this).apply {
            text = "实时转写文本（可手动编辑或粘贴口述内容后直接生成网页）"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            setTextColor(palette.textSecondary)
            setPadding(0, (12 * dp).toInt(), 0, (6 * dp).toInt())
        })
        transcriptEditor = EditText(this).apply {
            hint = "录音时将在此实时流式显示文字；也可直接粘贴一段会议/灵感口述点击「生成 AI 网页」体验交互纪要"
            minLines = 4
            maxLines = 8
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setTextColor(palette.textPrimary)
            background = GradientDrawable().apply {
                setColor(palette.toolbarBg)
                cornerRadius = 10f * dp
            }
            setPadding((12 * dp).toInt(), (10 * dp).toInt(), (12 * dp).toInt(), (10 * dp).toInt())
            setOnTouchListener { v, event ->
                if (v.canScrollVertically(1) || v.canScrollVertically(-1)) {
                    when (event.actionMasked) {
                        MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE ->
                            v.parent?.requestDisallowInterceptTouchEvent(true)
                        MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL ->
                            v.parent?.requestDisallowInterceptTouchEvent(false)
                    }
                }
                false
            }
        }
        studioContent.addView(transcriptEditor, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))

        // 可交互 AI 网页预览区
        previewSection = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            setPadding(0, (14 * dp).toInt(), 0, 0)
        }
        val previewActionRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, 0, 0, (8 * dp).toInt())
        }
        previewActionRow.addView(TextView(this).apply {
            text = "AI 交互纪要网页预览"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(palette.textPrimary)
        }, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        previewActionRow.addView(makeMiniBtn("复制纪要") { copyCurrentNote() })
        previewActionRow.addView(makeMiniBtn("分享") { shareCurrentNote() })
        previewSection.addView(previewActionRow)

        webView = WebView(this).apply {
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.cacheMode = WebSettings.LOAD_NO_CACHE
            isVerticalScrollBarEnabled = false
            overScrollMode = View.OVER_SCROLL_NEVER
            addJavascriptInterface(PreviewHeightBridge(), "WowtypePreview")
            webViewClient = object : WebViewClient() {
                override fun onPageFinished(view: WebView?, url: String?) {
                    super.onPageFinished(view, url)
                    injectHeightObserver(view)
                }
            }
        }
        previewSection.addView(webView, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, (360 * dp).toInt()))
        studioContent.addView(previewSection)

        studioScroll = ScrollView(this).apply {
            clipToPadding = false
            addView(studioContent)
        }

        // 历史记录列表
        historyContainer = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, pad, pad, pad)
        }
        historyScroll = ScrollView(this).apply {
            visibility = View.GONE
            clipToPadding = false
            addView(historyContainer)
        }

        ViewCompat.setOnApplyWindowInsetsListener(studioScroll) { v, insets ->
            val bottom = insets.getInsets(WindowInsetsCompat.Type.navigationBars() or WindowInsetsCompat.Type.ime()).bottom
            v.setPadding(0, 0, 0, bottom + (16 * dp).toInt())
            insets
        }
        ViewCompat.setOnApplyWindowInsetsListener(historyScroll) { v, insets ->
            val bottom = insets.getInsets(WindowInsetsCompat.Type.navigationBars()).bottom
            v.setPadding(0, 0, 0, bottom + (16 * dp).toInt())
            insets
        }

        page.addView(studioScroll, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f))
        page.addView(historyScroll, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f))
        setContentView(page)

        // 若已有历史纪要，默认打开最新一篇方便回看
        val latest = AiNoteStore.loadAll(applicationContext).firstOrNull()
        if (latest != null && !RecorderSessionBus.snapshot.isRecording) {
            loadNoteIntoPreview(latest)
        }
    }

    override fun onStart() {
        super.onStart()
        RecorderSessionBus.addListener(sessionListener)
    }

    override fun onStop() {
        super.onStop()
        RecorderSessionBus.removeListener(sessionListener)
    }

    override fun onDestroy() {
        super.onDestroy()
        ioExecutor.shutdownNow()
    }

    private fun hasMicPermission(): Boolean {
        return ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.RECORD_AUDIO
        ) == PackageManager.PERMISSION_GRANTED
    }

    private fun requestAndStartRecording() {
        val needed = ArrayList<String>()
        if (!hasMicPermission()) needed.add(Manifest.permission.RECORD_AUDIO)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            needed.add(Manifest.permission.POST_NOTIFICATIONS)
        }
        if (needed.isEmpty()) {
            AiRecorderService.startRecording(applicationContext)
        } else {
            permissionLauncher.launch(needed.toTypedArray())
        }
    }

    private fun renderSnapshot(snap: RecorderSnapshot) {
        val dp = resources.displayMetrics.density
        val dur = String.format(Locale.US, "%02d:%02d", snap.elapsedSec / 60, snap.elapsedSec % 60)
        timerView.text = dur
        statusView.text = snap.statusHint

        if (snap.isRecording) {
            recordBtn.text = "停止并生成纪要"
            recordBtn.background = GradientDrawable().apply {
                setColor(Color.parseColor("#FA5151"))
                cornerRadius = 22f * dp
            }
            val live = buildString {
                append(snap.transcript)
                if (snap.partialText.isNotEmpty()) {
                    if (isNotEmpty()) append('\n')
                    append("… ").append(snap.partialText)
                }
            }
            if (live.isNotEmpty()) {
                transcriptEditor.setText(live)
                transcriptEditor.setSelection(live.length)
            }
        } else {
            recordBtn.text = "开始录音"
            recordBtn.background = GradientDrawable().apply {
                setColor(WeTypeTheme.WECHAT_GREEN)
                cornerRadius = 22f * dp
            }
            val finishedId = snap.lastFinishedNoteId
            if (finishedId != null && finishedId != lastLoadedFinishedId) {
                lastLoadedFinishedId = finishedId
                AiNoteStore.loadById(applicationContext, finishedId)?.let { note ->
                    loadNoteIntoPreview(note)
                }
            }
        }
    }

    private fun regenerateFromEditor() {
        val raw = transcriptEditor.text.toString().trim()
        if (raw.isEmpty()) {
            Toast.makeText(this, "请先录音或在文本框中输入/粘贴内容", Toast.LENGTH_SHORT).show()
            return
        }
        statusView.text = "正在梳理逻辑并生成可交互 AI 纪要网页..."
        val baseNote = currentNote
        val id = baseNote?.id ?: "rec_${System.currentTimeMillis()}"
        val createdAt = baseNote?.createdAt ?: System.currentTimeMillis()
        val durationSec = baseNote?.durationSec ?: 0
        val audioPath = baseNote?.audioPath.orEmpty()

        ioExecutor.execute {
            val note = AiNoteGenerator.generateAndSave(
                context = applicationContext,
                id = id,
                createdAt = createdAt,
                durationSec = durationSec,
                audioPath = audioPath,
                rawTranscript = raw,
            )
            runOnUiThread {
                statusView.text = "AI 纪要网页已更新"
                loadNoteIntoPreview(note)
            }
        }
    }

    private inner class PreviewHeightBridge {
        @JavascriptInterface
        fun onContentHeight(cssPx: Int) {
            runOnUiThread {
                if (isFinishing || isDestroyed || cssPx <= 0) return@runOnUiThread
                val dp = resources.displayMetrics.density
                val minH = (260 * dp).toInt()
                val targetH = maxOf(minH, kotlin.math.ceil(cssPx * dp).toInt() + (20 * dp).toInt())
                val lp = webView.layoutParams
                if (lp != null && kotlin.math.abs(lp.height - targetH) > (2 * dp).toInt()) {
                    lp.height = targetH
                    webView.layoutParams = lp
                    webView.requestLayout()
                }
            }
        }
    }

    private fun injectHeightObserver(view: WebView?) {
        view?.evaluateJavascript(
            """
            (function() {
              if (window.__wtHeightObserver) {
                if (window.__wtReportHeight) window.__wtReportHeight();
                return;
              }
              window.__wtHeightObserver = true;
              var last = 0;
              function report() {
                var b = document.body;
                if (!b) return;
                var h = Math.ceil(Math.max(b.scrollHeight, b.offsetHeight, b.getBoundingClientRect().height));
                if (h > 0 && Math.abs(h - last) >= 2) {
                  last = h;
                  if (window.WowtypePreview) window.WowtypePreview.onContentHeight(h);
                }
              }
              window.__wtReportHeight = report;
              report();
              setTimeout(report, 120);
              setTimeout(report, 400);
              if (typeof ResizeObserver !== 'undefined' && document.body) {
                new ResizeObserver(report).observe(document.body);
              }
              if (typeof MutationObserver !== 'undefined' && document.body) {
                new MutationObserver(report).observe(document.body, { childList: true, subtree: true, attributes: true });
              }
              document.addEventListener('click', function() { setTimeout(report, 40); }, true);
            })();
            """.trimIndent(),
            null
        )
    }

    private fun loadNoteIntoPreview(note: AiRecordingNote) {
        currentNote = note
        if (!RecorderSessionBus.snapshot.isRecording && note.rawTranscript.isNotBlank()) {
            transcriptEditor.setText(note.rawTranscript)
        }
        val htmlFile = File(note.htmlPath)
        if (htmlFile.exists()) {
            val dp = resources.displayMetrics.density
            webView.layoutParams?.let { lp ->
                lp.height = (360 * dp).toInt()
                webView.layoutParams = lp
            }
            previewSection.visibility = View.VISIBLE
            webView.loadDataWithBaseURL(
                "file://${htmlFile.parent}/",
                htmlFile.readText(Charsets.UTF_8),
                "text/html",
                "utf-8",
                null
            )
        }
    }

    private fun refreshHistory() {
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(this)
        historyContainer.removeAllViews()
        val notes = AiNoteStore.loadAll(applicationContext)
        if (notes.isEmpty()) {
            historyContainer.addView(TextView(this).apply {
                text = "暂无历史录音笔记录"
                setTextColor(palette.textSecondary)
                gravity = Gravity.CENTER
                setPadding(0, (32 * dp).toInt(), 0, 0)
            })
            return
        }
        for (note in notes) {
            val card = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                background = GradientDrawable().apply {
                    setColor(palette.toolbarBg)
                    cornerRadius = 10f * dp
                }
                setPadding((14 * dp).toInt(), (12 * dp).toInt(), (14 * dp).toInt(), (12 * dp).toInt())
                setOnClickListener {
                    loadNoteIntoPreview(note)
                    showTab(isStudio = true)
                }
            }
            card.addView(TextView(this).apply {
                text = note.title
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 15.5f)
                setTypeface(typeface, Typeface.BOLD)
                setTextColor(palette.textPrimary)
            })
            card.addView(TextView(this).apply {
                text = "${note.formattedTime()} · 时长 ${note.formattedDuration()} · 待办 ${note.todoItems.size} 项"
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                setTextColor(palette.textSecondary)
                setPadding(0, (4 * dp).toInt(), 0, (4 * dp).toInt())
            })
            card.addView(TextView(this).apply {
                text = note.summary
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
                setTextColor(palette.textSecondary)
                maxLines = 2
            })
            historyContainer.addView(
                card,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply { bottomMargin = (10 * dp).toInt() }
            )
        }
    }

    private fun copyCurrentNote() {
        val note = currentNote ?: return
        val text = buildShareText(note)
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.setPrimaryClip(ClipData.newPlainText("WowType AI Note", text))
        Toast.makeText(this, "已复制结构化纪要到剪贴板，可在输入法一键粘贴", Toast.LENGTH_SHORT).show()
    }

    private fun shareCurrentNote() {
        val note = currentNote ?: return
        val intent = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_SUBJECT, note.title)
            putExtra(Intent.EXTRA_TEXT, buildShareText(note))
        }
        startActivity(Intent.createChooser(intent, "分享 AI 录音笔纪要"))
    }

    private fun buildShareText(note: AiRecordingNote): String {
        return buildString {
            appendLine("【${note.title}】")
            appendLine("时间：${note.formattedTime()} | 时长：${note.formattedDuration()}")
            appendLine()
            appendLine("核心摘要：")
            appendLine(note.summary)
            if (note.keyPoints.isNotEmpty()) {
                appendLine()
                appendLine("逻辑要点：")
                note.keyPoints.forEachIndexed { idx, p -> appendLine("${idx + 1}. $p") }
            }
            if (note.todoItems.isNotEmpty()) {
                appendLine()
                appendLine("待办事项：")
                note.todoItems.forEach { appendLine("- [ ] $it") }
            }
        }.trim()
    }

    private fun showTab(isStudio: Boolean) {
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(this)
        studioScroll.visibility = if (isStudio) View.VISIBLE else View.GONE
        historyScroll.visibility = if (isStudio) View.GONE else View.VISIBLE

        tabStudioBtn.background = GradientDrawable().apply {
            setColor(if (isStudio) WeTypeTheme.WECHAT_GREEN else palette.funcKeyBg)
            cornerRadius = 18f * dp
        }
        tabStudioBtn.setTextColor(if (isStudio) Color.WHITE else palette.textPrimary)

        tabHistoryBtn.background = GradientDrawable().apply {
            setColor(if (!isStudio) WeTypeTheme.WECHAT_GREEN else palette.funcKeyBg)
            cornerRadius = 18f * dp
        }
        tabHistoryBtn.setTextColor(if (!isStudio) Color.WHITE else palette.textPrimary)
    }

    private fun makeTabButton(label: String, active: Boolean, onClick: () -> Unit): TextView {
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(this)
        return TextView(this).apply {
            text = label
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(if (active) Color.WHITE else palette.textPrimary)
            gravity = Gravity.CENTER
            background = GradientDrawable().apply {
                setColor(if (active) WeTypeTheme.WECHAT_GREEN else palette.funcKeyBg)
                cornerRadius = 18f * dp
            }
            setOnClickListener { onClick() }
        }
    }

    private fun makeMiniBtn(label: String, onClick: () -> Unit): TextView {
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(this)
        return TextView(this).apply {
            text = label
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            setTextColor(palette.accentText)
            setPadding((10 * dp).toInt(), (5 * dp).toInt(), (10 * dp).toInt(), (5 * dp).toInt())
            background = GradientDrawable().apply {
                setColor(palette.toolbarBg)
                cornerRadius = 14f * dp
            }
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            ).apply { marginStart = (6 * dp).toInt() }
            setOnClickListener { onClick() }
        }
    }
}
