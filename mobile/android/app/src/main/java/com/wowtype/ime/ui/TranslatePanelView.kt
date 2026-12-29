package com.wowtype.ime.ui

import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Handler
import android.os.Looper
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import com.wowtype.ime.core.TranslateEngine
import com.wowtype.ime.core.TranslateLanguage
import com.wowtype.ime.core.WowtypePrefs
import java.util.concurrent.Executors

/**
 * 微信输入法风格内嵌「AI 边打边译」面板（与 236dp 软键盘等高）：
 * - 支持独立选择源语言（含自动检测）、目标语言（中文 + 13 种外语）及一键互换方向；
 * - 使用内嵌网格选择器（避免在 InputMethodService 中弹 AlertDialog 导致 BadTokenException）；
 * - 自动读取当前输入框前文或剪贴板文本进行翻译并支持一键上屏。
 */
class TranslatePanelView(context: Context) : LinearLayout(context) {

    private enum class PickerMode { NONE, SOURCE, TARGET }

    var onCommitText: ((String) -> Unit)? = null
    var onRequestSourceText: (() -> String)? = null
    var onOpenSettings: (() -> Unit)? = null
    var onCloseToKeyboard: (() -> Unit)? = null

    private var sourceCode: String
    private var targetCode: String
    private var pickerMode: PickerMode = PickerMode.NONE

    private val sourceBtn: TextView
    private val swapBtn: TextView
    private val targetBtn: TextView
    private val refreshBtn: TextView
    private val backBtn: TextView

    private val contentContainer: LinearLayout
    private val sourceView: TextView
    private val resultView: TextView

    private val pickerContainer: LinearLayout
    private val pickerTitleView: TextView
    private val pickerCancelBtn: TextView
    private val pickerGrid: LinearLayout

    private val statusView: TextView
    private val sendBtn: TextView

    private val executor = Executors.newSingleThreadExecutor()
    private val mainHandler = Handler(Looper.getMainLooper())
    private var lastTranslated = ""
    private var requestSeq = 0L

    init {
        orientation = VERTICAL
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)
        setBackgroundColor(palette.keyboardBg)
        setPadding((10 * dp).toInt(), (8 * dp).toInt(), (10 * dp).toInt(), (10 * dp).toInt())

        val initialSettings = WowtypePrefs.load(context)
        sourceCode = TranslateEngine.sourceLanguageOf(initialSettings.translateSource).code
        targetCode = TranslateEngine.targetLanguageOf(initialSettings.translateTarget).code

        val topRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        sourceBtn = makeChip(sourceChipLabel()) {
            setPickerMode(if (pickerMode == PickerMode.SOURCE) PickerMode.NONE else PickerMode.SOURCE)
        }
        swapBtn = makeChip("⇄") {
            swapLanguages()
        }
        targetBtn = makeChip(targetChipLabel()) {
            setPickerMode(if (pickerMode == PickerMode.TARGET) PickerMode.NONE else PickerMode.TARGET)
        }
        refreshBtn = makeChip("翻译") {
            setPickerMode(PickerMode.NONE)
            translateCurrentSource()
        }
        backBtn = makeChip("⌨") {
            setPickerMode(PickerMode.NONE)
            onCloseToKeyboard?.invoke()
        }

        val chipHeight = (30 * dp).toInt()
        val gap = (4 * dp).toInt()
        topRow.addView(sourceBtn, LayoutParams(LayoutParams.WRAP_CONTENT, chipHeight).apply { marginEnd = gap })
        topRow.addView(swapBtn, LayoutParams(LayoutParams.WRAP_CONTENT, chipHeight).apply { marginEnd = gap })
        topRow.addView(targetBtn, LayoutParams(LayoutParams.WRAP_CONTENT, chipHeight))
        topRow.addView(View(context), LayoutParams(0, 1, 1f))
        topRow.addView(refreshBtn, LayoutParams(LayoutParams.WRAP_CONTENT, chipHeight).apply { marginEnd = gap })
        topRow.addView(backBtn, LayoutParams(LayoutParams.WRAP_CONTENT, chipHeight))
        addView(topRow, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT).apply { bottomMargin = (8 * dp).toInt() })

        // 主翻译内容区域（原文 + 译文）
        contentContainer = LinearLayout(context).apply {
            orientation = VERTICAL
        }
        sourceView = TextView(context).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            setTextColor(palette.textSecondary)
            maxLines = 2
            ellipsize = TextUtils.TruncateAt.END
            text = "原文：自动读取输入框光标前文字或最近剪贴板"
            setPadding((10 * dp).toInt(), (6 * dp).toInt(), (10 * dp).toInt(), (6 * dp).toInt())
            background = roundedBg(palette.funcKeyBg, 8f)
        }
        contentContainer.addView(
            sourceView,
            LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT).apply { bottomMargin = (6 * dp).toInt() }
        )

        resultView = TextView(context).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            setTextColor(palette.textPrimary)
            gravity = Gravity.CENTER_VERTICAL
            maxLines = 3
            ellipsize = TextUtils.TruncateAt.END
            text = "点击「翻译」即可生成译文并一键上屏"
            setPadding((10 * dp).toInt(), (8 * dp).toInt(), (10 * dp).toInt(), (8 * dp).toInt())
            background = roundedBg(palette.keyBg, 10f)
        }
        contentContainer.addView(resultView, LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f))
        addView(
            contentContainer,
            LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f).apply { bottomMargin = (6 * dp).toInt() }
        )

        // 内嵌语言选择网格（安全替代 AlertDialog）
        pickerContainer = LinearLayout(context).apply {
            orientation = VERTICAL
            visibility = View.GONE
            background = roundedBg(palette.funcKeyBg, 10f)
            setPadding((8 * dp).toInt(), (6 * dp).toInt(), (8 * dp).toInt(), (6 * dp).toInt())
        }
        val pickerHeader = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        pickerTitleView = TextView(context).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(palette.textPrimary)
        }
        pickerCancelBtn = TextView(context).apply {
            text = "收起"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(palette.textSecondary)
            setPadding((8 * dp).toInt(), (2 * dp).toInt(), (4 * dp).toInt(), (2 * dp).toInt())
            setOnClickListener { setPickerMode(PickerMode.NONE) }
        }
        pickerHeader.addView(pickerTitleView, LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f))
        pickerHeader.addView(pickerCancelBtn, LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT))
        pickerContainer.addView(
            pickerHeader,
            LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT).apply { bottomMargin = (6 * dp).toInt() }
        )

        pickerGrid = LinearLayout(context).apply {
            orientation = VERTICAL
        }
        val pickerScroll = ScrollView(context).apply {
            isVerticalScrollBarEnabled = false
            addView(pickerGrid, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
        }
        pickerContainer.addView(pickerScroll, LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f))
        addView(
            pickerContainer,
            LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f).apply { bottomMargin = (6 * dp).toInt() }
        )

        val bottomRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        statusView = TextView(context).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
            setTextColor(palette.textSecondary)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            text = TranslateEngine.resolve(initialSettings).engineSummary
        }
        sendBtn = TextView(context).apply {
            text = "上屏译文"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(Color.WHITE)
            gravity = Gravity.CENTER
            background = roundedBg(palette.accentBg, 18f)
            setPadding((18 * dp).toInt(), 0, (18 * dp).toInt(), 0)
            setOnClickListener {
                if (lastTranslated.isNotBlank()) {
                    onCommitText?.invoke(lastTranslated)
                    statusView.text = "译文已上屏"
                } else {
                    val resolved = TranslateEngine.resolve(WowtypePrefs.load(context))
                    if (!resolved.isReady) {
                        onOpenSettings?.invoke()
                    } else {
                        setPickerMode(PickerMode.NONE)
                        translateCurrentSource()
                    }
                }
            }
        }
        bottomRow.addView(statusView, LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = (8 * dp).toInt() })
        bottomRow.addView(sendBtn, LayoutParams(LayoutParams.WRAP_CONTENT, (38 * dp).toInt()))
        addView(bottomRow, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
    }

    fun translateCurrentSource() {
        val settings = WowtypePrefs.load(context)
        sourceCode = TranslateEngine.sourceLanguageOf(settings.translateSource).code
        targetCode = TranslateEngine.targetLanguageOf(settings.translateTarget).code
        updateLanguageChips()

        val resolved = TranslateEngine.resolve(
            settings,
            overrideTarget = targetCode,
            overrideSource = sourceCode,
        )

        if (!resolved.isReady) {
            sourceView.text = "未配置自定义翻译服务"
            resultView.text = "请在设置页选择「哔哩哔哩（免费，免 Key）」或填写自定义接口地址与模型"
            statusView.text = "点击右侧按钮前往设置"
            sendBtn.text = "去设置"
            lastTranslated = ""
            return
        }
        sendBtn.text = "上屏译文"

        val src = onRequestSourceText?.invoke()?.trim().orEmpty()
        if (src.isEmpty()) {
            sourceView.text = "原文：（输入框光标前与剪贴板均为空）"
            resultView.text = "请先输入或复制要翻译的内容，再点「翻译」"
            statusView.text = "${TranslateEngine.directionLabel(sourceCode, targetCode)} · ${resolved.engineSummary}"
            lastTranslated = ""
            return
        }
        sourceView.text = "原文：$src"
        resultView.text = "正在翻译..."
        statusView.text = "${TranslateEngine.directionLabel(sourceCode, targetCode)} · 正在调用 ${resolved.engineSummary}..."
        val seq = ++requestSeq

        executor.execute {
            val out = runCatching {
                TranslateEngine.translate(resolved, src)
            }
            mainHandler.post {
                if (seq != requestSeq) return@post
                out.onSuccess { translated ->
                    lastTranslated = translated
                    resultView.text = translated
                    statusView.text = "${TranslateEngine.directionLabel(sourceCode, targetCode)} · 点击上屏"
                }.onFailure { err ->
                    lastTranslated = ""
                    resultView.text = "翻译失败：${err.message}"
                    statusView.text = "请检查网络或翻译引擎配置"
                }
            }
        }
    }

    fun applyTheme() {
        val palette = WeTypeTheme.of(context)
        setBackgroundColor(palette.keyboardBg)
        sourceView.setTextColor(palette.textSecondary)
        sourceView.background = roundedBg(palette.funcKeyBg, 8f)
        resultView.setTextColor(palette.textPrimary)
        resultView.background = roundedBg(palette.keyBg, 10f)
        pickerContainer.background = roundedBg(palette.funcKeyBg, 10f)
        pickerTitleView.setTextColor(palette.textPrimary)
        pickerCancelBtn.setTextColor(palette.textSecondary)
        statusView.setTextColor(palette.textSecondary)
        sendBtn.background = roundedBg(palette.accentBg, 18f)
        updateLanguageChips()
        for (chip in listOf(swapBtn, refreshBtn, backBtn)) {
            chip.background = roundedBg(palette.funcKeyBg, 14f)
            chip.setTextColor(palette.textPrimary)
        }
        if (pickerMode != PickerMode.NONE) {
            renderPickerGrid()
        }
    }

    private fun swapLanguages() {
        val (nextSrc, nextTgt) = TranslateEngine.swapPair(sourceCode, targetCode)
        sourceCode = nextSrc
        targetCode = nextTgt
        persistLanguages()
        setPickerMode(PickerMode.NONE)
        updateLanguageChips()
        translateCurrentSource()
    }

    private fun setPickerMode(mode: PickerMode) {
        pickerMode = mode
        if (mode == PickerMode.NONE) {
            pickerContainer.visibility = View.GONE
            contentContainer.visibility = View.VISIBLE
        } else {
            contentContainer.visibility = View.GONE
            pickerContainer.visibility = View.VISIBLE
            pickerTitleView.text = if (mode == PickerMode.SOURCE) "选择源语言" else "选择目标语言"
            renderPickerGrid()
        }
        updateLanguageChips()
    }

    private fun renderPickerGrid() {
        pickerGrid.removeAllViews()
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)
        val items: List<TranslateLanguage> = if (pickerMode == PickerMode.SOURCE) {
            TranslateEngine.SOURCE_LANGUAGES
        } else {
            TranslateEngine.TARGET_LANGUAGES
        }
        val activeCode = if (pickerMode == PickerMode.SOURCE) sourceCode else targetCode

        val columns = 4
        val cellGap = (5 * dp).toInt()
        val cellHeight = (32 * dp).toInt()

        var idx = 0
        while (idx < items.size) {
            val row = LinearLayout(context).apply {
                orientation = HORIZONTAL
            }
            for (col in 0 until columns) {
                if (idx < items.size) {
                    val lang = items[idx]
                    val selected = lang.code.equals(activeCode, ignoreCase = true)
                    val btn = TextView(context).apply {
                        text = if (lang.code == TranslateEngine.SOURCE_AUTO) "自动检测" else lang.chineseName
                        setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                        setTypeface(typeface, if (selected) Typeface.BOLD else Typeface.NORMAL)
                        setTextColor(if (selected) Color.WHITE else palette.textPrimary)
                        gravity = Gravity.CENTER
                        maxLines = 1
                        ellipsize = TextUtils.TruncateAt.END
                        background = roundedBg(if (selected) palette.accentBg else palette.keyBg, 8f)
                        setOnClickListener { onLanguagePicked(lang) }
                    }
                    row.addView(
                        btn,
                        LayoutParams(0, cellHeight, 1f).apply {
                            if (col < columns - 1) marginEnd = cellGap
                        }
                    )
                    idx++
                } else {
                    row.addView(
                        View(context),
                        LayoutParams(0, cellHeight, 1f).apply {
                            if (col < columns - 1) marginEnd = cellGap
                        }
                    )
                }
            }
            pickerGrid.addView(
                row,
                LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT).apply {
                    bottomMargin = cellGap
                }
            )
        }
    }

    private fun onLanguagePicked(lang: TranslateLanguage) {
        if (pickerMode == PickerMode.SOURCE) {
            val oldSource = sourceCode
            sourceCode = lang.code
            if (sourceCode != TranslateEngine.SOURCE_AUTO && sourceCode.equals(targetCode, ignoreCase = true)) {
                targetCode = if (oldSource != TranslateEngine.SOURCE_AUTO && !oldSource.equals(sourceCode, ignoreCase = true)) {
                    oldSource
                } else if (sourceCode == TranslateEngine.LANG_ZH) {
                    "en"
                } else {
                    TranslateEngine.LANG_ZH
                }
            }
        } else if (pickerMode == PickerMode.TARGET) {
            val oldTarget = targetCode
            targetCode = lang.code
            if (sourceCode != TranslateEngine.SOURCE_AUTO && sourceCode.equals(targetCode, ignoreCase = true)) {
                sourceCode = if (!oldTarget.equals(targetCode, ignoreCase = true)) {
                    oldTarget
                } else {
                    TranslateEngine.SOURCE_AUTO
                }
            }
        }
        persistLanguages()
        setPickerMode(PickerMode.NONE)
        translateCurrentSource()
    }

    private fun persistLanguages() {
        val latest = WowtypePrefs.load(context)
        WowtypePrefs.save(
            context,
            latest.copy(
                translateSource = sourceCode,
                translateTarget = targetCode,
            )
        )
    }

    private fun updateLanguageChips() {
        val palette = WeTypeTheme.of(context)
        sourceBtn.text = sourceChipLabel()
        targetBtn.text = targetChipLabel()

        val srcActive = pickerMode == PickerMode.SOURCE
        sourceBtn.background = roundedBg(if (srcActive) palette.accentBg else palette.funcKeyBg, 14f)
        sourceBtn.setTextColor(if (srcActive) Color.WHITE else palette.textPrimary)

        val tgtActive = pickerMode == PickerMode.TARGET
        targetBtn.background = roundedBg(if (tgtActive) palette.accentBg else palette.funcKeyBg, 14f)
        targetBtn.setTextColor(if (tgtActive) Color.WHITE else palette.textPrimary)
    }

    private fun sourceChipLabel(): String {
        val lang = TranslateEngine.sourceLanguageOf(sourceCode)
        val name = if (lang.code == TranslateEngine.SOURCE_AUTO) "自动" else lang.chineseName
        return "$name ▾"
    }

    private fun targetChipLabel(): String {
        val lang = TranslateEngine.targetLanguageOf(targetCode)
        return "${lang.chineseName} ▾"
    }

    private fun makeChip(label: String, onClick: () -> Unit): TextView {
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)
        return TextView(context).apply {
            text = label
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(palette.textPrimary)
            gravity = Gravity.CENTER
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            setPadding((8 * dp).toInt(), 0, (8 * dp).toInt(), 0)
            background = roundedBg(palette.funcKeyBg, 14f)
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
}
