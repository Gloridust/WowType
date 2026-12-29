package com.wowtype.ime.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.TextView
import com.wowtype.ime.core.WowtypePrefs
import com.wowtype.ime.voice.VoiceInputManager
import com.wowtype.ime.voice.VoiceState

/**
 * 微信输入法风格内嵌语音输入面板（与 236dp 软键盘等高）：
 * - 顶部：语言切换（普通话/粤语/EN）、智能润色开关、AI录音笔跳转、返回键盘
 * - 中部：实时流式转写预览 + 微信绿动态声波条
 * - 底部：清空 / 开始或停止说话主按钮 / 发送上屏
 */
class VoiceInputPanelView(context: Context) : LinearLayout(context) {

    var onCommitText: ((String) -> Unit)? = null
    var onCloseToKeyboard: (() -> Unit)? = null
    var onOpenAiRecorder: (() -> Unit)? = null
    var onNeedMicPermission: (() -> Unit)? = null

    private val voiceManager = VoiceInputManager(context)
    private val langBtn: TextView
    private val cleanBtn: TextView
    private val recorderBtn: TextView
    private val backBtn: TextView
    private val previewView: TextView
    private val statusView: TextView
    private val waveView: WaveformBarView
    private val clearBtn: TextView
    private val micBtn: TextView
    private val sendBtn: TextView

    private val locales = listOf("zh-CN" to "普通话", "zh-HK" to "粤语", "en-US" to "English")
    private var localeIndex = 0
    private var autoClean = true
    private val buffer = StringBuilder()
    private var currentPartial = ""

    init {
        orientation = VERTICAL
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)
        setBackgroundColor(palette.keyboardBg)
        setPadding((12 * dp).toInt(), (8 * dp).toInt(), (12 * dp).toInt(), (10 * dp).toInt())

        val settings = WowtypePrefs.load(context)
        autoClean = settings.voiceAutoClean
        localeIndex = locales.indexOfFirst { it.first == settings.voiceLocale }.coerceAtLeast(0)

        // 顶部控制条
        val topRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        langBtn = makeChip(locales[localeIndex].second) {
            localeIndex = (localeIndex + 1) % locales.size
            langBtn.text = locales[localeIndex].second
            val cur = WowtypePrefs.load(context)
            WowtypePrefs.save(context, cur.copy(voiceLocale = locales[localeIndex].first))
        }
        cleanBtn = makeChip(if (autoClean) "润色:开" else "润色:关") {
            autoClean = !autoClean
            cleanBtn.text = if (autoClean) "润色:开" else "润色:关"
            val cur = WowtypePrefs.load(context)
            WowtypePrefs.save(context, cur.copy(voiceAutoClean = autoClean))
        }
        recorderBtn = makeChip("AI录音笔 ↗") {
            voiceManager.stop()
            onOpenAiRecorder?.invoke()
        }
        backBtn = makeChip("⌨ 键盘") {
            voiceManager.stop()
            onCloseToKeyboard?.invoke()
        }

        topRow.addView(langBtn, LayoutParams(LayoutParams.WRAP_CONTENT, (30 * dp).toInt()).apply { marginEnd = (6 * dp).toInt() })
        topRow.addView(cleanBtn, LayoutParams(LayoutParams.WRAP_CONTENT, (30 * dp).toInt()).apply { marginEnd = (6 * dp).toInt() })
        topRow.addView(View(context), LayoutParams(0, 1, 1f))
        topRow.addView(recorderBtn, LayoutParams(LayoutParams.WRAP_CONTENT, (30 * dp).toInt()).apply { marginEnd = (6 * dp).toInt() })
        topRow.addView(backBtn, LayoutParams(LayoutParams.WRAP_CONTENT, (30 * dp).toInt()))
        addView(topRow, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))

        // 转写预览区
        previewView = TextView(context).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            setTextColor(palette.textPrimary)
            gravity = Gravity.CENTER
            maxLines = 3
            text = "点击下方绿色按钮开始说话，支持边说边转文字"
            setPadding((8 * dp).toInt(), (6 * dp).toInt(), (8 * dp).toInt(), (4 * dp).toInt())
        }
        addView(previewView, LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f))

        // 动态声波条
        waveView = WaveformBarView(context)
        addView(waveView, LayoutParams(LayoutParams.MATCH_PARENT, (22 * dp).toInt()))

        statusView = TextView(context).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
            setTextColor(palette.textSecondary)
            gravity = Gravity.CENTER
            maxLines = 2
            ellipsize = android.text.TextUtils.TruncateAt.END
            text = if (voiceManager.isOfflineReady()) "离线引擎 wtlocal 已就绪（自动分句与标点）" else "系统语音已就绪（可在设置下载离线模型）"
            setPadding((6 * dp).toInt(), (2 * dp).toInt(), (6 * dp).toInt(), (8 * dp).toInt())
        }
        addView(statusView, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))

        // 底部操作条
        val bottomRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        clearBtn = makeActionBtn("清空", palette.funcKeyBg, palette.textPrimary) {
            buffer.setLength(0)
            currentPartial = ""
            previewView.text = "点击下方绿色按钮开始说话"
        }
        micBtn = makeActionBtn("🎙 点击说话", palette.accentBg, Color.WHITE) {
            toggleListening()
        }
        sendBtn = makeActionBtn("发送", palette.funcKeyBg, palette.accentText) {
            val combined = (buffer.toString() + currentPartial).trim()
            if (combined.isNotEmpty()) {
                voiceManager.stop()
                onCommitText?.invoke(combined)
                buffer.setLength(0)
                currentPartial = ""
                previewView.text = "已上屏，可继续说话"
                statusView.text = "已发送到输入框"
            }
        }

        bottomRow.addView(clearBtn, LayoutParams((72 * dp).toInt(), (44 * dp).toInt()).apply { marginEnd = (10 * dp).toInt() })
        bottomRow.addView(micBtn, LayoutParams(0, (44 * dp).toInt(), 1f).apply { marginEnd = (10 * dp).toInt() })
        bottomRow.addView(sendBtn, LayoutParams((72 * dp).toInt(), (44 * dp).toInt()))
        addView(bottomRow, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))

        bindVoiceCallbacks()
    }

    private fun bindVoiceCallbacks() {
        voiceManager.onStateChanged = { state ->
            post {
                val palette = WeTypeTheme.of(context)
                when (state) {
                    VoiceState.LISTENING -> {
                        micBtn.text = "⏹ 正在聆听（点击结束）"
                        micBtn.background = roundedBg(Color.parseColor("#FA5151"), 22f)
                        statusView.text = "正在实时识别，停顿自动分句..."
                    }
                    VoiceState.PROCESSING -> {
                        micBtn.text = "识别整理中..."
                        statusView.text = "正在智能润色与加标点..."
                    }
                    VoiceState.IDLE -> {
                        micBtn.text = "🎙 点击说话"
                        micBtn.background = roundedBg(palette.accentBg, 22f)
                        waveView.setLevel(0f)
                        if (buffer.isNotEmpty()) {
                            statusView.text = "识别完成，点击「发送」上屏或继续说话"
                        }
                    }
                    VoiceState.ERROR -> {
                        micBtn.text = "🎙 重试说话"
                        micBtn.background = roundedBg(palette.accentBg, 22f)
                        waveView.setLevel(0f)
                    }
                }
            }
        }
        voiceManager.onRmsChanged = { norm ->
            post { waveView.setLevel(norm) }
        }
        voiceManager.onPartialResult = { partial ->
            post {
                currentPartial = partial
                val combined = if (buffer.isEmpty()) partial else "$buffer$partial"
                previewView.text = combined
            }
        }
        voiceManager.onSegmentResult = { text ->
            post {
                currentPartial = ""
                buffer.append(text)
                previewView.text = buffer.toString()
                statusView.text = "已自动断句，可继续说下一句或点「发送」"
            }
        }
        voiceManager.onFinalResult = { text ->
            post {
                currentPartial = ""
                buffer.append(text)
                previewView.text = buffer.toString()
                statusView.text = "识别完成，点击「发送」上屏或继续补充"
            }
        }
        voiceManager.onErrorMessage = { msg ->
            post { statusView.text = msg }
        }
    }

    fun startListeningIfPermitted() {
        if (!voiceManager.hasMicPermission()) {
            statusView.text = "需要麦克风权限，正在打开授权页..."
            onNeedMicPermission?.invoke()
            return
        }
        voiceManager.start(locales[localeIndex].first, autoClean)
    }

    fun stopListening() {
        voiceManager.stop()
    }

    fun release() {
        voiceManager.destroy()
    }

    fun applyTheme() {
        val palette = WeTypeTheme.of(context)
        setBackgroundColor(palette.keyboardBg)
        previewView.setTextColor(palette.textPrimary)
        statusView.setTextColor(palette.textSecondary)
        for (chip in listOf(langBtn, cleanBtn, recorderBtn, backBtn)) {
            chip.background = roundedBg(palette.funcKeyBg, 14f)
            chip.setTextColor(palette.textPrimary)
        }
        clearBtn.background = roundedBg(palette.funcKeyBg, 22f)
        clearBtn.setTextColor(palette.textPrimary)
        sendBtn.background = roundedBg(palette.funcKeyBg, 22f)
        sendBtn.setTextColor(palette.accentText)
        if (!voiceManager.isListening()) {
            micBtn.background = roundedBg(palette.accentBg, 22f)
        }
    }

    private fun toggleListening() {
        if (voiceManager.isListening()) {
            voiceManager.stop()
        } else {
            startListeningIfPermitted()
        }
    }

    private fun makeChip(label: String, onClick: () -> Unit): TextView {
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)
        return TextView(context).apply {
            text = label
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(palette.textPrimary)
            gravity = Gravity.CENTER
            setPadding((10 * dp).toInt(), 0, (10 * dp).toInt(), 0)
            background = roundedBg(palette.funcKeyBg, 14f)
            setOnClickListener { onClick() }
        }
    }

    private fun makeActionBtn(label: String, bgColor: Int, textColor: Int, onClick: () -> Unit): TextView {
        return TextView(context).apply {
            text = label
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(textColor)
            gravity = Gravity.CENTER
            background = roundedBg(bgColor, 22f)
            setOnClickListener { onClick() }
        }
    }

    private fun roundedBg(color: Int, radiusDp: Float): GradientDrawable {
        val dp = resources.displayMetrics.density
        return GradientDrawable().apply {
            setColor(color)
            cornerRadius = radiusDp * dp
        }
    }

    private class WaveformBarView(context: Context) : View(context) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = WeTypeTheme.WECHAT_GREEN
        }
        private val barRect = RectF()
        private var level = 0f
        private val weights = floatArrayOf(0.35f, 0.6f, 0.85f, 1.0f, 0.9f, 1.0f, 0.85f, 0.6f, 0.35f)

        fun setLevel(norm: Float) {
            level = norm.coerceIn(0f, 1f)
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val dp = resources.displayMetrics.density
            val count = weights.size
            val barW = 4.5f * dp
            val gap = 6f * dp
            val totalW = count * barW + (count - 1) * gap
            var left = (width - totalW) / 2f
            val midY = height / 2f
            val maxHalfH = (height * 0.45f).coerceAtLeast(4f * dp)
            val minHalfH = 2.5f * dp
            for (w in weights) {
                val h = minHalfH + (maxHalfH - minHalfH) * level * w
                barRect.set(left, midY - h, left + barW, midY + h)
                canvas.drawRoundRect(barRect, barW / 2f, barW / 2f, paint)
                left += barW + gap
            }
        }
    }
}
