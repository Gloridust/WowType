package com.wowtype.ime.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import com.wowtype.ime.core.WowtypePrefs
import kotlin.math.abs

/**
 * 微信输入法（WeType）风格自定义 Canvas 软键盘：
 * - 26 键全键盘：带微投影圆角键帽、顶部灰色上滑角标（1-0 与常用符号）、上滑 26dp 直接上屏、微信绿回车键
 * - 九宫格（T9）键盘：左侧标点/音节筛选竖栏 + 中间 3x3 大键帽 + 右侧退格/重输/微信绿回车
 * - 细分符号面板：中文标点 / 英文符号 / 数学符号 / 序号箭头 4 分类即时切换
 * - 空格键状态提示（双拼时显示「空格 · 双拼」）、可调键盘高度、分级震动与按键音效
 */
class KeyboardView(context: Context) : View(context) {

    enum class LayoutMode {
        QWERTY_26,
        T9_9KEY,
        SYMBOL,
    }

    enum class SymbolCategory(val label: String) {
        ZH("中文"),
        EN("英文"),
        MATH("数学"),
        INDEX("序号"),
    }

    sealed class KeyEvent {
        data class CharKey(val ch: Char) : KeyEvent()
        data class DirectCommit(val text: String) : KeyEvent()
        data class T9Digit(val digit: Char) : KeyEvent()
        data class T9SelectSyllable(val syllable: String) : KeyEvent()
        data object Backspace : KeyEvent()
        data object ClearComposing : KeyEvent()
        data object Space : KeyEvent()
        data class MoveCursor(val delta: Int) : KeyEvent()
        data object Enter : KeyEvent()
        data object ToggleLanguage : KeyEvent()
    }

    var onKeyEvent: ((KeyEvent) -> Unit)? = null

    private data class KeySpec(
        val label: String,
        val subLabel: String? = null,
        val swipeUpText: String? = null,
        val code: KeyCode,
        val weight: Float = 1f,
        val special: Boolean = false,
        val accent: Boolean = false,
    )

    private sealed class KeyCode {
        data class CharCode(val ch: Char) : KeyCode()
        data class DirectText(val text: String) : KeyCode()
        data class T9DigitCode(val digit: Char) : KeyCode()
        data class T9SyllableCode(val syllable: String) : KeyCode()
        data class SymbolTab(val category: SymbolCategory) : KeyCode()
        data object Shift : KeyCode()
        data object Backspace : KeyCode()
        data object ClearAll : KeyCode()
        data object ModeSymbol : KeyCode()
        data object ModeLang : KeyCode()
        data object Space : KeyCode()
        data object Enter : KeyCode()
    }

    private data class KeyRect(
        val spec: KeySpec,
        val rect: RectF,
    )

    private enum class ShiftState {
        OFF,
        ONCE,
        LOCKED,
    }

    private var chineseMode = true
    private var shuangpinMode = false
    private var shiftState = ShiftState.OFF
    private var baseLayout = LayoutMode.QWERTY_26
    private var activeLayout = LayoutMode.QWERTY_26
    private var symbolCategory = SymbolCategory.ZH
    private var t9SidebarSyllables: List<String> = emptyList()

    private var keyboardHeightMode = 1
    private var hapticStrength = 1
    private var keySoundEnabled = false

    private var pressedKey: KeyRect? = null
    private val keyRects = ArrayList<KeyRect>(48)

    // 手势状态：上滑输入、空格滑光标、退格左滑清词
    private var downX = 0f
    private var downY = 0f
    private var spaceTrackX = 0f
    private var spaceDragging = false
    private var swipeUpActive = false
    private var backspaceSwipeTriggered = false

    private val handler = Handler(Looper.getMainLooper())
    private val repeatBackspace = object : Runnable {
        override fun run() {
            if (pressedKey?.spec?.code == KeyCode.Backspace && !backspaceSwipeTriggered) {
                onKeyEvent?.invoke(KeyEvent.Backspace)
                handler.postDelayed(this, 65L)
            }
        }
    }

    private var palette = WeTypeTheme.of(context)

    private val keyPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val shadowPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val specialKeyPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val pressedPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val enterPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val enterPressedPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
    }
    private val subTextPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
    }
    private val enterTextPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.WHITE
        textAlign = Paint.Align.CENTER
        typeface = Typeface.DEFAULT_BOLD
    }
    private val popupPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val popupStrokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
    }
    private val popupTextPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
    }
    private val shadowRect = RectF()
    private val popupRect = RectF()

    init {
        applyTheme()
    }

    fun applyTheme() {
        palette = WeTypeTheme.of(context)
        val dp = resources.displayMetrics.density
        keyPaint.color = palette.keyBg
        shadowPaint.color = palette.keyShadow
        specialKeyPaint.color = palette.specialKeyBg
        pressedPaint.color = palette.keyPressedBg
        enterPaint.color = palette.accentGreen
        enterPressedPaint.color = palette.accentGreenPressed
        textPaint.color = palette.textPrimary
        subTextPaint.color = palette.hintSubLabel
        popupPaint.color = palette.popupBg
        popupStrokePaint.color = palette.popupStroke
        popupStrokePaint.strokeWidth = 1f * dp
        popupTextPaint.color = palette.textPrimary
        invalidate()
    }

    fun isT9Mode(): Boolean = baseLayout == LayoutMode.T9_9KEY

    fun setT9Mode(t9: Boolean) {
        baseLayout = if (t9) LayoutMode.T9_9KEY else LayoutMode.QWERTY_26
        activeLayout = baseLayout
        rebuildKeyRects(width, height)
        invalidate()
    }

    fun setT9Syllables(syllables: List<String>) {
        if (t9SidebarSyllables != syllables) {
            t9SidebarSyllables = syllables
            if (activeLayout == LayoutMode.T9_9KEY) {
                rebuildKeyRects(width, height)
                invalidate()
            }
        }
    }

    fun setChineseMode(chinese: Boolean) {
        if (chineseMode != chinese) {
            chineseMode = chinese
            rebuildKeyRects(width, height)
            invalidate()
        }
    }

    fun setShuangpinMode(enabled: Boolean) {
        if (shuangpinMode != enabled) {
            shuangpinMode = enabled
            rebuildKeyRects(width, height)
            invalidate()
        }
    }

    fun setKeyboardHeightMode(mode: Int) {
        val clamped = mode.coerceIn(0, 2)
        if (keyboardHeightMode != clamped) {
            keyboardHeightMode = clamped
            requestLayout()
        }
    }

    fun setFeedbackOptions(hapticStrength: Int, soundEnabled: Boolean) {
        this.hapticStrength = hapticStrength.coerceIn(0, 3)
        this.keySoundEnabled = soundEnabled
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val w = MeasureSpec.getSize(widthMeasureSpec)
        val dp = resources.displayMetrics.density
        val desiredHeight = (WowtypePrefs.keyboardHeightDp(keyboardHeightMode) * dp).toInt()
        setMeasuredDimension(w, desiredHeight)
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        rebuildKeyRects(w, h)
    }

    private fun spaceLabel(): String = when (shiftState) {
        ShiftState.LOCKED -> if (chineseMode) "空格 · 大写锁定" else "CAPS LOCK"
        ShiftState.ONCE -> if (chineseMode) "空格 · 大写" else "Space · Shift"
        ShiftState.OFF -> when {
            !chineseMode -> "Space"
            shuangpinMode -> "空格 · 双拼"
            else -> "空格"
        }
    }

    private fun rebuildKeyRects(w: Int, h: Int) {
        keyRects.clear()
        if (w <= 0 || h <= 0) return

        when (activeLayout) {
            LayoutMode.T9_9KEY -> buildT9Rects(w, h)
            LayoutMode.SYMBOL -> buildRowsRects(symbolRows(), w, h, indentSecondRow = false)
            LayoutMode.QWERTY_26 -> buildRowsRects(qwertyRows(), w, h, indentSecondRow = true)
        }
    }

    private fun qwertyRows(): List<List<KeySpec>> {
        val isUpper = shiftState != ShiftState.OFF
        val caseLabel: (Char) -> String = { c ->
            if (isUpper) c.uppercaseChar().toString() else c.toString()
        }
        val caseChar: (Char) -> Char = { c ->
            if (isUpper) c.uppercaseChar() else c
        }
        val shiftKeySpec = when (shiftState) {
            ShiftState.OFF -> KeySpec("⇧", code = KeyCode.Shift, weight = 1.45f, special = true, accent = false)
            ShiftState.ONCE -> KeySpec("⬆", code = KeyCode.Shift, weight = 1.45f, special = false, accent = false)
            ShiftState.LOCKED -> KeySpec("⇪", code = KeyCode.Shift, weight = 1.45f, special = true, accent = true)
        }

        val row1Chars = "qwertyuiop"
        val row1Up = "1234567890"
        val row2Chars = "asdfghjkl"
        val row2Up = "@#$%&-+()"
        val row3Chars = "zxcvbnm"
        val row3Up = "~!\"':;?"

        val r1 = row1Chars.mapIndexed { idx, c ->
            val up = row1Up[idx].toString()
            KeySpec(caseLabel(c), subLabel = up, swipeUpText = up, code = KeyCode.CharCode(caseChar(c)))
        }
        val r2 = row2Chars.mapIndexed { idx, c ->
            val up = row2Up[idx].toString()
            KeySpec(caseLabel(c), subLabel = up, swipeUpText = up, code = KeyCode.CharCode(caseChar(c)))
        }
        val r3 = buildList {
            add(shiftKeySpec)
            row3Chars.forEachIndexed { idx, c ->
                val up = row3Up[idx].toString()
                add(KeySpec(caseLabel(c), subLabel = up, swipeUpText = up, code = KeyCode.CharCode(caseChar(c))))
            }
            add(KeySpec("⌫", code = KeyCode.Backspace, weight = 1.45f, special = true))
        }
        val r4 = listOf(
            KeySpec("123", code = KeyCode.ModeSymbol, weight = 1.45f, special = true),
            KeySpec(if (chineseMode) "中/英" else "英/中", code = KeyCode.ModeLang, weight = 1.35f, special = true),
            KeySpec(if (chineseMode) "，" else ",", code = KeyCode.CharCode(','), weight = 1.0f, special = true),
            KeySpec(spaceLabel(), code = KeyCode.Space, weight = 3.65f),
            KeySpec(if (chineseMode) "。" else ".", code = KeyCode.CharCode('.'), weight = 1.0f, special = true),
            KeySpec("回车", code = KeyCode.Enter, weight = 1.65f, special = true, accent = true),
        )
        return listOf(r1, r2, r3, r4)
    }

    private fun symbolRows(): List<List<KeySpec>> {
        val (r1Syms, r2Syms, r3Syms) = when (symbolCategory) {
            SymbolCategory.ZH -> Triple(
                listOf("，", "。", "？", "！", "、", "：", "；", "“", "”", "￥"),
                listOf("（", "）", "《", "》", "【", "】", "—", "…", "·", "~"),
                listOf("‘", "’", "「", "」", "『", "』", "℃", "%"),
            )
            SymbolCategory.EN -> Triple(
                listOf("1", "2", "3", "4", "5", "6", "7", "8", "9", "0"),
                listOf(",", ".", "?", "!", ":", ";", "'", "\"", "$", "%"),
                listOf("(", ")", "-", "_", "/", "@", "#", "&"),
            )
            SymbolCategory.MATH -> Triple(
                listOf("+", "-", "×", "÷", "=", "≠", "≈", "<", ">", "≤"),
                listOf("≥", "±", "√", "∞", "°", "‰", "^", "|", "\\", "π"),
                listOf("∑", "∫", "∈", "∀", "∃", "²", "³", "½"),
            )
            SymbolCategory.INDEX -> Triple(
                listOf("①", "②", "③", "④", "⑤", "⑥", "⑦", "⑧", "⑨", "⑩"),
                listOf("→", "←", "↑", "↓", "↔", "★", "☆", "✓", "✗", "•"),
                listOf("▪", "●", "◆", "▶", "※", "§", "©", "®"),
            )
        }

        val row1 = r1Syms.map { KeySpec(it, code = KeyCode.DirectText(it)) }
        val row2 = r2Syms.map { KeySpec(it, code = KeyCode.DirectText(it)) }
        val row3 = buildList {
            for (s in r3Syms) add(KeySpec(s, code = KeyCode.DirectText(s)))
            add(KeySpec("⌫", code = KeyCode.Backspace, weight = 1.5f, special = true))
        }
        val row4 = listOf(
            KeySpec("返回", code = KeyCode.ModeSymbol, weight = 1.45f, special = true),
            KeySpec(
                SymbolCategory.ZH.label,
                code = KeyCode.SymbolTab(SymbolCategory.ZH),
                weight = 1.2f,
                special = symbolCategory != SymbolCategory.ZH,
                accent = symbolCategory == SymbolCategory.ZH,
            ),
            KeySpec(
                SymbolCategory.EN.label,
                code = KeyCode.SymbolTab(SymbolCategory.EN),
                weight = 1.2f,
                special = symbolCategory != SymbolCategory.EN,
                accent = symbolCategory == SymbolCategory.EN,
            ),
            KeySpec(
                SymbolCategory.MATH.label,
                code = KeyCode.SymbolTab(SymbolCategory.MATH),
                weight = 1.2f,
                special = symbolCategory != SymbolCategory.MATH,
                accent = symbolCategory == SymbolCategory.MATH,
            ),
            KeySpec(
                SymbolCategory.INDEX.label,
                code = KeyCode.SymbolTab(SymbolCategory.INDEX),
                weight = 1.2f,
                special = symbolCategory != SymbolCategory.INDEX,
                accent = symbolCategory == SymbolCategory.INDEX,
            ),
            KeySpec("回车", code = KeyCode.Enter, weight = 1.55f, special = true, accent = true),
        )
        return listOf(row1, row2, row3, row4)
    }

    private fun buildRowsRects(rows: List<List<KeySpec>>, w: Int, h: Int, indentSecondRow: Boolean) {
        val dp = resources.displayMetrics.density
        val padX = 4.5f * dp
        val padTop = 7f * dp
        val padBottom = 6f * dp
        val gapX = 4.5f * dp
        val gapY = 8f * dp

        val rowHeight = (h - padTop - padBottom - gapY * (rows.size - 1)) / rows.size
        for ((rowIdx, row) in rows.withIndex()) {
            val totalWeight = row.sumOf { it.weight.toDouble() }.toFloat()
            val extraInset = if (indentSecondRow && rowIdx == 1) (w - padX * 2) / 21f else 0f
            val usableW = w - (padX + extraInset) * 2 - gapX * (row.size - 1)
            val top = padTop + rowIdx * (rowHeight + gapY)
            var left = padX + extraInset

            for (spec in row) {
                val keyW = usableW * (spec.weight / totalWeight)
                keyRects.add(KeyRect(spec, RectF(left, top, left + keyW, top + rowHeight)))
                left += keyW + gapX
            }
        }
    }

    private fun buildT9Rects(w: Int, h: Int) {
        val dp = resources.displayMetrics.density
        val padX = 5f * dp
        val padTop = 7f * dp
        val padBottom = 6f * dp
        val gapX = 5f * dp
        val gapY = 7f * dp

        val rowH = (h - padTop - padBottom - gapY * 3) / 4f
        val colWeights = floatArrayOf(0.95f, 1.35f, 1.35f, 1.35f, 1.05f)
        val totalW = colWeights.sum()
        val usableW = w - padX * 2 - gapX * 4

        val colLeft = FloatArray(5)
        val colWidth = FloatArray(5)
        var curX = padX
        for (i in 0 until 5) {
            colLeft[i] = curX
            colWidth[i] = usableW * (colWeights[i] / totalW)
            curX += colWidth[i] + gapX
        }

        fun cell(col: Int, row: Int, colSpan: Int = 1, rowSpan: Int = 1): RectF {
            val l = colLeft[col]
            val r = colLeft[col + colSpan - 1] + colWidth[col + colSpan - 1]
            val t = padTop + row * (rowH + gapY)
            val b = padTop + (row + rowSpan - 1) * (rowH + gapY) + rowH
            return RectF(l, t, r, b)
        }

        val leftItems = if (t9SidebarSyllables.isNotEmpty()) {
            t9SidebarSyllables.take(3).map { KeySpec(it, code = KeyCode.T9SyllableCode(it), special = true) }
        } else {
            listOf("，", "。", "？").map { KeySpec(it, code = KeyCode.DirectText(it), special = true) }
        }
        for (r in 0 until 3) {
            val spec = leftItems.getOrElse(r) { KeySpec("！", code = KeyCode.DirectText("！"), special = true) }
            keyRects.add(KeyRect(spec, cell(0, r)))
        }

        val t9Grid = listOf(
            Triple("分词", "1", KeyCode.T9DigitCode('\'')),
            Triple("ABC", "2", KeyCode.T9DigitCode('2')),
            Triple("DEF", "3", KeyCode.T9DigitCode('3')),
            Triple("GHI", "4", KeyCode.T9DigitCode('4')),
            Triple("JKL", "5", KeyCode.T9DigitCode('5')),
            Triple("MNO", "6", KeyCode.T9DigitCode('6')),
            Triple("PQRS", "7", KeyCode.T9DigitCode('7')),
            Triple("TUV", "8", KeyCode.T9DigitCode('8')),
            Triple("WXYZ", "9", KeyCode.T9DigitCode('9')),
        )
        for (idx in t9Grid.indices) {
            val (main, num, code) = t9Grid[idx]
            val r = idx / 3
            val c = 1 + (idx % 3)
            keyRects.add(
                KeyRect(
                    KeySpec(main, subLabel = num, swipeUpText = num, code = code),
                    cell(c, r)
                )
            )
        }

        keyRects.add(KeyRect(KeySpec("⌫", code = KeyCode.Backspace, special = true), cell(4, 0)))
        keyRects.add(KeyRect(KeySpec("重输", code = KeyCode.ClearAll, special = true), cell(4, 1)))
        keyRects.add(KeyRect(KeySpec("回车", code = KeyCode.Enter, special = true, accent = true), cell(4, 2, 1, 2)))

        keyRects.add(KeyRect(KeySpec("符", code = KeyCode.ModeSymbol, special = true), cell(0, 3)))
        keyRects.add(
            KeyRect(
                KeySpec(if (chineseMode) "中/英" else "英/中", code = KeyCode.ModeLang, special = true),
                cell(1, 3)
            )
        )
        keyRects.add(KeyRect(KeySpec(spaceLabel(), code = KeyCode.Space), cell(2, 3, 2, 1)))
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        canvas.drawColor(palette.keyboardBg)

        val dp = resources.displayMetrics.density
        val radius = 6f * dp
        val shadowOffset = 1.2f * dp

        for (kr in keyRects) {
            val isPressed = kr == pressedKey
            val isAccent = kr.spec.accent

            shadowRect.set(kr.rect.left, kr.rect.top + shadowOffset, kr.rect.right, kr.rect.bottom + shadowOffset)
            canvas.drawRoundRect(shadowRect, radius, radius, shadowPaint)

            val fill = when {
                isAccent && isPressed -> enterPressedPaint
                isAccent -> enterPaint
                isPressed -> pressedPaint
                kr.spec.special -> specialKeyPaint
                else -> keyPaint
            }
            canvas.drawRoundRect(kr.rect, radius, radius, fill)

            val sub = kr.spec.subLabel
            if (sub != null) {
                subTextPaint.textSize = 9.5f * dp
                canvas.drawText(sub, kr.rect.centerX(), kr.rect.top + 11.5f * dp, subTextPaint)
            }

            val tp = if (isAccent) enterTextPaint else textPaint
            tp.textSize = when {
                activeLayout == LayoutMode.T9_9KEY && kr.spec.label.length >= 3 -> 15f * dp
                kr.spec.label.length > 4 -> 12.5f * dp
                kr.spec.label.length > 2 -> 13f * dp
                kr.spec.label.length == 2 -> 14.5f * dp
                else -> 19f * dp
            }
            val fm = tp.fontMetrics
            val yBias = if (sub != null) 4f * dp else 0f
            val cy = kr.rect.centerY() + yBias - (fm.ascent + fm.descent) / 2f
            canvas.drawText(kr.spec.label, kr.rect.centerX(), cy, tp)
        }

        val active = pressedKey
        if (active != null && !active.spec.special && active.spec.code != KeyCode.Space && active.spec.code != KeyCode.Shift && !active.spec.accent) {
            val popText = if (swipeUpActive && active.spec.swipeUpText != null) {
                active.spec.swipeUpText
            } else {
                active.spec.label
            }
            val popW = (active.rect.width() * 1.38f).coerceAtLeast(42f * dp)
            val popH = (active.rect.height() * 1.12f).coerceAtLeast(48f * dp)
            val cx = active.rect.centerX().coerceIn(popW / 2f + 2f * dp, width - popW / 2f - 2f * dp)
            val popTop = (active.rect.top - popH - 6f * dp).coerceAtLeast(2f * dp)
            popupRect.set(cx - popW / 2f, popTop, cx + popW / 2f, popTop + popH)

            val popRadius = 8f * dp
            canvas.drawRoundRect(popupRect, popRadius, popRadius, popupPaint)
            canvas.drawRoundRect(popupRect, popRadius, popRadius, popupStrokePaint)

            popupTextPaint.color = if (swipeUpActive && active.spec.swipeUpText != null) {
                palette.accentGreen
            } else {
                palette.textPrimary
            }
            popupTextPaint.textSize = if (popText.length > 2) 17f * dp else 24f * dp
            val pfm = popupTextPaint.fontMetrics
            val pcy = popupRect.centerY() - (pfm.ascent + pfm.descent) / 2f
            canvas.drawText(popText, popupRect.centerX(), pcy, popupTextPaint)
        }
    }

    private fun triggerKeyFeedback(code: KeyCode) {
        if (hapticStrength > 0) {
            val ms = when (hapticStrength) {
                1 -> 10L
                2 -> 20L
                else -> 32L
            }
            val amp = when (hapticStrength) {
                1 -> 60
                2 -> 130
                else -> 220
            }
            val vibrated = runCatching {
                val vib: Vibrator? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    (context.getSystemService(Context.VIBRATOR_MANAGER_SERVICE) as? VibratorManager)?.defaultVibrator
                } else {
                    @Suppress("DEPRECATION")
                    context.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
                }
                if (vib != null && vib.hasVibrator()) {
                    vib.vibrate(VibrationEffect.createOneShot(ms, amp))
                    true
                } else {
                    false
                }
            }.getOrDefault(false)
            if (!vibrated) {
                performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
            }
        }

        if (keySoundEnabled) {
            runCatching {
                val am = context.getSystemService(Context.AUDIO_SERVICE) as? AudioManager ?: return
                val fx = when (code) {
                    KeyCode.Backspace -> AudioManager.FX_KEYPRESS_DELETE
                    KeyCode.Space -> AudioManager.FX_KEYPRESS_SPACEBAR
                    KeyCode.Enter -> AudioManager.FX_KEYPRESS_RETURN
                    else -> AudioManager.FX_KEYPRESS_STANDARD
                }
                am.playSoundEffect(fx, 0.5f)
            }
        }
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val dp = resources.displayMetrics.density
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                val hit = findKey(event.x, event.y)
                pressedKey = hit
                downX = event.x
                downY = event.y
                spaceTrackX = event.x
                spaceDragging = false
                swipeUpActive = false
                backspaceSwipeTriggered = false
                if (hit != null) {
                    triggerKeyFeedback(hit.spec.code)
                    if (hit.spec.code == KeyCode.Backspace) {
                        handler.removeCallbacks(repeatBackspace)
                        handler.postDelayed(repeatBackspace, 380L)
                    }
                    invalidate()
                }
                return true
            }

            MotionEvent.ACTION_MOVE -> {
                val active = pressedKey
                if (active?.spec?.code == KeyCode.Space) {
                    val stepPx = 14f * dp
                    val totalDx = event.x - downX
                    if (!spaceDragging && abs(totalDx) >= stepPx) {
                        spaceDragging = true
                    }
                    if (spaceDragging) {
                        val deltaPx = event.x - spaceTrackX
                        val steps = (deltaPx / stepPx).toInt()
                        if (steps != 0) {
                            spaceTrackX += steps * stepPx
                            if (hapticStrength > 0) {
                                performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                            }
                            onKeyEvent?.invoke(KeyEvent.MoveCursor(steps))
                        }
                    }
                    return true
                }

                if (active?.spec?.code == KeyCode.Backspace) {
                    val swipeThreshold = 48f * dp
                    if (!backspaceSwipeTriggered && (downX - event.x) >= swipeThreshold) {
                        backspaceSwipeTriggered = true
                        handler.removeCallbacks(repeatBackspace)
                        if (hapticStrength > 0) {
                            performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                        }
                        onKeyEvent?.invoke(KeyEvent.ClearComposing)
                    }
                    return true
                }

                if (active != null && active.spec.swipeUpText != null) {
                    val upDy = downY - event.y
                    val shouldSwipeUp = upDy >= 26f * dp
                    if (shouldSwipeUp != swipeUpActive) {
                        swipeUpActive = shouldSwipeUp
                        if (swipeUpActive && hapticStrength > 0) {
                            performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                        }
                        invalidate()
                    }
                    if (swipeUpActive) return true
                }

                val hit = findKey(event.x, event.y)
                if (hit != pressedKey) {
                    handler.removeCallbacks(repeatBackspace)
                    pressedKey = hit
                    swipeUpActive = false
                    invalidate()
                }
                return true
            }

            MotionEvent.ACTION_UP -> {
                handler.removeCallbacks(repeatBackspace)
                val target = pressedKey
                val wasSpaceDragging = spaceDragging
                val wasSwipeUp = swipeUpActive
                val wasBackspaceSwiped = backspaceSwipeTriggered
                pressedKey = null
                spaceDragging = false
                swipeUpActive = false
                backspaceSwipeTriggered = false
                invalidate()

                if (target != null) {
                    if (target.spec.code == KeyCode.Space && wasSpaceDragging) return true
                    if (target.spec.code == KeyCode.Backspace && wasBackspaceSwiped) return true
                    if (wasSwipeUp && target.spec.swipeUpText != null) {
                        onKeyEvent?.invoke(KeyEvent.DirectCommit(target.spec.swipeUpText))
                        return true
                    }
                    dispatchKey(target.spec.code)
                }
                return true
            }

            MotionEvent.ACTION_CANCEL -> {
                handler.removeCallbacks(repeatBackspace)
                pressedKey = null
                spaceDragging = false
                swipeUpActive = false
                backspaceSwipeTriggered = false
                invalidate()
                return true
            }
        }
        return super.onTouchEvent(event)
    }

    private fun findKey(x: Float, y: Float): KeyRect? {
        return keyRects.firstOrNull { it.rect.contains(x, y) }
    }

    private fun dispatchKey(code: KeyCode) {
        when (code) {
            is KeyCode.CharCode -> {
                onKeyEvent?.invoke(KeyEvent.CharKey(code.ch))
                if (shiftState == ShiftState.ONCE && code.ch.isLetter()) {
                    shiftState = ShiftState.OFF
                    rebuildKeyRects(width, height)
                    invalidate()
                }
            }
            is KeyCode.DirectText -> onKeyEvent?.invoke(KeyEvent.DirectCommit(code.text))
            is KeyCode.T9DigitCode -> onKeyEvent?.invoke(KeyEvent.T9Digit(code.digit))
            is KeyCode.T9SyllableCode -> onKeyEvent?.invoke(KeyEvent.T9SelectSyllable(code.syllable))
            is KeyCode.SymbolTab -> {
                if (symbolCategory != code.category) {
                    symbolCategory = code.category
                    rebuildKeyRects(width, height)
                    invalidate()
                }
            }
            KeyCode.Shift -> {
                shiftState = when (shiftState) {
                    ShiftState.OFF -> ShiftState.ONCE
                    ShiftState.ONCE -> ShiftState.LOCKED
                    ShiftState.LOCKED -> ShiftState.OFF
                }
                rebuildKeyRects(width, height)
                invalidate()
            }
            KeyCode.Backspace -> onKeyEvent?.invoke(KeyEvent.Backspace)
            KeyCode.ClearAll -> onKeyEvent?.invoke(KeyEvent.ClearComposing)
            KeyCode.Space -> onKeyEvent?.invoke(KeyEvent.Space)
            KeyCode.Enter -> onKeyEvent?.invoke(KeyEvent.Enter)
            KeyCode.ModeSymbol -> {
                activeLayout = if (activeLayout == LayoutMode.SYMBOL) baseLayout else LayoutMode.SYMBOL
                rebuildKeyRects(width, height)
                invalidate()
            }
            KeyCode.ModeLang -> {
                activeLayout = baseLayout
                onKeyEvent?.invoke(KeyEvent.ToggleLanguage)
            }
        }
    }
}
