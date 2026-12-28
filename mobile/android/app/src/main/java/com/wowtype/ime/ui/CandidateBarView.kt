package com.wowtype.ime.ui

import android.content.Context
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import com.wowtype.ime.core.CandidateDto
import com.wowtype.ime.core.FrameDto

/**
 * 微信输入法风格顶部栏：
 * - 空闲态：快捷工具栏（9键/26键、语音、录音笔、翻译、表情、剪贴板、设置、收起键盘）
 * - 联想态（无拼音上下文预测）：左侧「联想」绿标 + 横向滚动联想词 + 右侧 × 退出
 * - 打字态：上方拼音 preedit 条 + 横向滑动候选栏（首选项微信绿加粗）+ 右侧展开多行网格
 */
class CandidateBarView(context: Context) : LinearLayout(context) {

    var onCandidateSelected: ((Int) -> Unit)? = null
    var onPredictionSelected: ((String) -> Unit)? = null
    var onDismissPredictions: (() -> Unit)? = null
    var onToggleLayout: (() -> Unit)? = null
    var onOpenVoice: (() -> Unit)? = null
    var onOpenAiRecorder: (() -> Unit)? = null
    var onOpenTranslate: (() -> Unit)? = null
    var onOpenEmoji: (() -> Unit)? = null
    var onOpenClipboard: (() -> Unit)? = null
    var onOpenSettings: (() -> Unit)? = null
    var onDismissKeyboard: (() -> Unit)? = null

    private val preeditView: TextView
    private val toolbarRow: LinearLayout
    private val layoutBtn: TextView
    private val voiceBtn: TextView
    private val recorderBtn: TextView
    private val translateBtn: TextView
    private val emojiBtn: TextView
    private val clipboardBtn: TextView
    private val settingsBtn: TextView
    private val hideBtn: TextView

    private val candidateRow: LinearLayout
    private val assocBadge: TextView
    private val stripScroll: HorizontalScrollView
    private val stripContainer: LinearLayout
    private val expandButton: TextView

    private val gridScroll: ScrollView
    private val gridContainer: LinearLayout
    private val dividerView: View

    private var expanded = false
    private var isT9Layout = false
    private var isPredictionMode = false
    private var isSessionAssociation = false
    private var currentCandidates: List<CandidateDto> = emptyList()
    private var currentPredictions: List<String> = emptyList()

    init {
        orientation = VERTICAL
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)
        setBackgroundColor(palette.toolbarBg)

        preeditView = TextView(context).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            setTextColor(palette.textSecondary)
            setPadding((14 * dp).toInt(), (5 * dp).toInt(), (14 * dp).toInt(), (1 * dp).toInt())
            visibility = View.GONE
        }
        addView(preeditView, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))

        // 空闲态：微信风快捷工具栏
        toolbarRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = (44 * dp).toInt()
            setPadding((4 * dp).toInt(), 0, (4 * dp).toInt(), 0)
        }

        layoutBtn = makeToolButton("9键") { onToggleLayout?.invoke() }
        voiceBtn = makeToolButton("语音") { onOpenVoice?.invoke() }
        recorderBtn = makeToolButton("录音笔") { onOpenAiRecorder?.invoke() }
        translateBtn = makeToolButton("翻译") { onOpenTranslate?.invoke() }
        emojiBtn = makeToolButton("表情") { onOpenEmoji?.invoke() }
        clipboardBtn = makeToolButton("剪贴板") { onOpenClipboard?.invoke() }
        settingsBtn = makeToolButton("设置") { onOpenSettings?.invoke() }
        hideBtn = makeToolButton("⌄") { onDismissKeyboard?.invoke() }

        toolbarRow.addView(layoutBtn, LayoutParams(0, (44 * dp).toInt(), 0.9f))
        toolbarRow.addView(voiceBtn, LayoutParams(0, (44 * dp).toInt(), 0.9f))
        toolbarRow.addView(recorderBtn, LayoutParams(0, (44 * dp).toInt(), 1.15f))
        toolbarRow.addView(translateBtn, LayoutParams(0, (44 * dp).toInt(), 0.9f))
        toolbarRow.addView(emojiBtn, LayoutParams(0, (44 * dp).toInt(), 0.9f))
        toolbarRow.addView(clipboardBtn, LayoutParams(0, (44 * dp).toInt(), 1.15f))
        toolbarRow.addView(settingsBtn, LayoutParams(0, (44 * dp).toInt(), 0.9f))
        toolbarRow.addView(hideBtn, LayoutParams((34 * dp).toInt(), (44 * dp).toInt()))
        addView(toolbarRow, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))

        // 打字态 / 联想态：横向候选栏 + 展开或关闭按钮
        candidateRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = (44 * dp).toInt()
            visibility = View.GONE
        }

        assocBadge = TextView(context).apply {
            text = "联想"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setTextColor(palette.accentText)
            gravity = Gravity.CENTER
            setPadding((7 * dp).toInt(), (2 * dp).toInt(), (7 * dp).toInt(), (2 * dp).toInt())
            background = GradientDrawable().apply {
                setColor(palette.funcKeyBg)
                cornerRadius = 10f * dp
            }
            visibility = View.GONE
        }
        candidateRow.addView(
            assocBadge,
            LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT).apply {
                marginStart = (10 * dp).toInt()
                marginEnd = (2 * dp).toInt()
            }
        )

        stripContainer = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding((6 * dp).toInt(), 0, (6 * dp).toInt(), 0)
        }

        stripScroll = HorizontalScrollView(context).apply {
            isHorizontalScrollBarEnabled = false
            addView(
                stripContainer,
                LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.MATCH_PARENT)
            )
        }
        candidateRow.addView(stripScroll, LayoutParams(0, (44 * dp).toInt(), 1f))

        expandButton = TextView(context).apply {
            text = "▾"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f)
            setTextColor(palette.textSecondary)
            gravity = Gravity.CENTER
            setOnClickListener {
                if (isPredictionMode || isSessionAssociation) {
                    clear()
                    onDismissPredictions?.invoke()
                } else {
                    expanded = !expanded
                    updatePanelsVisibility()
                }
            }
        }
        candidateRow.addView(expandButton, LayoutParams((44 * dp).toInt(), (44 * dp).toInt()))
        addView(candidateRow, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))

        // 多行候选展开网格
        gridContainer = LinearLayout(context).apply {
            orientation = VERTICAL
            setPadding((8 * dp).toInt(), (4 * dp).toInt(), (8 * dp).toInt(), (8 * dp).toInt())
        }
        gridScroll = ScrollView(context).apply {
            visibility = View.GONE
            addView(gridContainer, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
        }
        addView(gridScroll, LayoutParams(LayoutParams.MATCH_PARENT, (186 * dp).toInt()))

        // 底部分割细线
        dividerView = View(context).apply {
            setBackgroundColor(palette.divider)
        }
        addView(dividerView, LayoutParams(LayoutParams.MATCH_PARENT, (0.5f * dp).toInt().coerceAtLeast(1)))
    }

    private fun makeToolButton(label: String, onClick: () -> Unit): TextView {
        val palette = WeTypeTheme.of(context)
        return TextView(context).apply {
            text = label
            setTextSize(TypedValue.COMPLEX_UNIT_SP, if (label == "⌄") 18f else 12f)
            setTextColor(palette.textSecondary)
            gravity = Gravity.CENTER
            setOnClickListener { onClick() }
        }
    }

    fun setT9Mode(t9: Boolean) {
        isT9Layout = t9
        layoutBtn.text = if (t9) "26键" else "9键"
    }

    fun setActiveTool(tool: String?) {
        val palette = WeTypeTheme.of(context)
        val map = mapOf(
            "voice" to voiceBtn,
            "translate" to translateBtn,
            "emoji" to emojiBtn,
            "clipboard" to clipboardBtn,
        )
        for ((key, btn) in map) {
            btn.setTextColor(if (key == tool) palette.accentGreen else palette.textSecondary)
            btn.setTypeface(null, if (key == tool) Typeface.BOLD else Typeface.NORMAL)
        }
    }

    fun applyTheme() {
        val palette = WeTypeTheme.of(context)
        setBackgroundColor(palette.toolbarBg)
        preeditView.setTextColor(palette.textSecondary)
        dividerView.setBackgroundColor(palette.divider)
        expandButton.setTextColor(palette.textSecondary)
        assocBadge.setTextColor(palette.accentText)
        for (btn in listOf(layoutBtn, voiceBtn, recorderBtn, translateBtn, emojiBtn, clipboardBtn, settingsBtn, hideBtn)) {
            btn.setTextColor(palette.textSecondary)
        }
        if (isPredictionMode && currentPredictions.isNotEmpty()) {
            rebuildPredictionStrip(currentPredictions)
        } else if (currentCandidates.isNotEmpty()) {
            rebuildStrip(currentCandidates, isSessionAssociation)
            rebuildGrid(currentCandidates)
        }
    }

    fun render(frame: FrameDto?) {
        if (frame == null) {
            clear()
            return
        }
        isPredictionMode = false
        currentPredictions = emptyList()
        isSessionAssociation = frame.panel == 4 && frame.preedit.isEmpty()
        currentCandidates = frame.candidates
        if (currentCandidates.isEmpty()) {
            expanded = false
        }

        val topText = if (isSessionAssociation) {
            ""
        } else {
            buildString {
                if (frame.preedit.isNotEmpty()) append(frame.preedit)
                if (frame.aux.isNotEmpty()) {
                    if (isNotEmpty()) append("  ·  ")
                    append(frame.aux)
                }
            }
        }
        if (topText.isNotEmpty()) {
            preeditView.text = topText
            preeditView.visibility = View.VISIBLE
        } else {
            preeditView.text = ""
            preeditView.visibility = View.GONE
        }

        if (currentCandidates.isEmpty()) {
            toolbarRow.visibility = View.VISIBLE
            candidateRow.visibility = View.GONE
            assocBadge.visibility = View.GONE
            gridContainer.removeAllViews()
        } else {
            toolbarRow.visibility = View.GONE
            candidateRow.visibility = View.VISIBLE
            assocBadge.visibility = if (isSessionAssociation) View.VISIBLE else View.GONE
            rebuildStrip(currentCandidates, isSessionAssociation)
            rebuildGrid(currentCandidates)
        }
        updatePanelsVisibility()
    }

    /** 渲染 Rust 原生 T9 九宫格多路径聚合候选 */
    fun renderT9(preedit: String, candidates: List<CandidateDto>) {
        isPredictionMode = false
        isSessionAssociation = false
        currentPredictions = emptyList()
        currentCandidates = candidates
        if (preedit.isNotEmpty()) {
            preeditView.text = preedit
            preeditView.visibility = View.VISIBLE
        } else {
            preeditView.text = ""
            preeditView.visibility = View.GONE
        }
        if (candidates.isEmpty()) {
            toolbarRow.visibility = View.VISIBLE
            candidateRow.visibility = View.GONE
            assocBadge.visibility = View.GONE
            gridContainer.removeAllViews()
        } else {
            toolbarRow.visibility = View.GONE
            candidateRow.visibility = View.VISIBLE
            assocBadge.visibility = View.GONE
            rebuildStrip(candidates, isAssoc = false)
            rebuildGrid(candidates)
        }
        updatePanelsVisibility()
    }

    /** 显示独立触发的无拼音上下文联想预测（如语音/剪贴板/T9 上屏后） */
    fun showPredictions(words: List<String>) {
        if (words.isEmpty()) {
            clear()
            return
        }
        expanded = false
        isPredictionMode = true
        isSessionAssociation = false
        currentCandidates = emptyList()
        currentPredictions = words
        preeditView.text = ""
        preeditView.visibility = View.GONE
        toolbarRow.visibility = View.GONE
        candidateRow.visibility = View.VISIBLE
        assocBadge.visibility = View.VISIBLE
        gridContainer.removeAllViews()
        rebuildPredictionStrip(words)
        updatePanelsVisibility()
    }

    fun clear() {
        currentCandidates = emptyList()
        currentPredictions = emptyList()
        isPredictionMode = false
        isSessionAssociation = false
        expanded = false
        preeditView.text = ""
        preeditView.visibility = View.GONE
        toolbarRow.visibility = View.VISIBLE
        candidateRow.visibility = View.GONE
        assocBadge.visibility = View.GONE
        gridContainer.removeAllViews()
        updatePanelsVisibility()
    }

    fun closeSubPanels() {
        expanded = false
        updatePanelsVisibility()
    }

    fun showStatus(message: String?) {
        if (!message.isNullOrEmpty()) {
            preeditView.text = message
            preeditView.visibility = View.VISIBLE
        } else if (currentCandidates.isEmpty() && currentPredictions.isEmpty()) {
            preeditView.text = ""
            preeditView.visibility = View.GONE
        }
    }

    private fun updatePanelsVisibility() {
        val showGrid = expanded && currentCandidates.isNotEmpty() && !isSessionAssociation && !isPredictionMode
        gridScroll.visibility = if (showGrid) View.VISIBLE else View.GONE
        expandButton.text = when {
            isPredictionMode || isSessionAssociation -> "✕"
            expanded -> "⌃"
            else -> "▾"
        }
    }

    private fun rebuildPredictionStrip(words: List<String>) {
        stripContainer.removeAllViews()
        stripScroll.scrollTo(0, 0)
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)

        for (word in words) {
            val tv = TextView(context).apply {
                text = word
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 16.5f)
                setTextColor(palette.textPrimary)
                gravity = Gravity.CENTER
                setPadding((12 * dp).toInt(), (6 * dp).toInt(), (12 * dp).toInt(), (6 * dp).toInt())
                setOnClickListener {
                    onPredictionSelected?.invoke(word)
                }
            }
            stripContainer.addView(tv, LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.MATCH_PARENT))
        }
    }

    private fun rebuildStrip(candidates: List<CandidateDto>, isAssoc: Boolean) {
        stripContainer.removeAllViews()
        stripScroll.scrollTo(0, 0)
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)

        for ((pos, cand) in candidates.withIndex()) {
            val tv = TextView(context).apply {
                text = if (!isAssoc && cand.comment.isNotEmpty()) "${cand.text} ${cand.comment}" else cand.text
                setTextSize(TypedValue.COMPLEX_UNIT_SP, if (isAssoc) 16.5f else 17.5f)
                setTextColor(if (!isAssoc && pos == 0) palette.accentGreen else palette.textPrimary)
                if (!isAssoc && pos == 0) {
                    setTypeface(typeface, Typeface.BOLD)
                }
                gravity = Gravity.CENTER
                setPadding((13 * dp).toInt(), (6 * dp).toInt(), (13 * dp).toInt(), (6 * dp).toInt())
                setOnClickListener {
                    expanded = false
                    updatePanelsVisibility()
                    onCandidateSelected?.invoke(cand.index)
                }
            }
            stripContainer.addView(tv, LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.MATCH_PARENT))
        }
    }

    private fun rebuildGrid(candidates: List<CandidateDto>) {
        gridContainer.removeAllViews()
        if (candidates.isEmpty()) return
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)
        val columns = 5

        var idx = 0
        while (idx < candidates.size) {
            val row = LinearLayout(context).apply {
                orientation = HORIZONTAL
                weightSum = columns.toFloat()
            }
            for (c in 0 until columns) {
                if (idx < candidates.size) {
                    val cand = candidates[idx++]
                    val tv = TextView(context).apply {
                        text = cand.text
                        setTextSize(TypedValue.COMPLEX_UNIT_SP, 16.5f)
                        setTextColor(palette.textPrimary)
                        gravity = Gravity.CENTER
                        setPadding((4 * dp).toInt(), (10 * dp).toInt(), (4 * dp).toInt(), (10 * dp).toInt())
                        setOnClickListener {
                            expanded = false
                            updatePanelsVisibility()
                            onCandidateSelected?.invoke(cand.index)
                        }
                    }
                    row.addView(tv, LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f))
                } else {
                    row.addView(View(context), LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f))
                }
            }
            gridContainer.addView(row, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
        }
    }
}
