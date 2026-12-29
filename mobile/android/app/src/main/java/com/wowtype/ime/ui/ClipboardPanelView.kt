package com.wowtype.ime.ui

import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import com.wowtype.ime.core.ClipboardEntry
import com.wowtype.ime.core.ClipboardHistoryStore

/**
 * 微信输入法风格内嵌剪贴板历史 + 常用语固定面板（与 236dp 软键盘等高）。
 */
class ClipboardPanelView(context: Context) : LinearLayout(context) {

    var onSelectText: ((String) -> Unit)? = null
    var onCloseToKeyboard: (() -> Unit)? = null

    private val titleView: TextView
    private val clearBtn: TextView
    private val backBtn: TextView
    private val listContainer: LinearLayout

    init {
        orientation = VERTICAL
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)
        setBackgroundColor(palette.keyboardBg)
        setPadding((10 * dp).toInt(), (8 * dp).toInt(), (10 * dp).toInt(), (8 * dp).toInt())

        val topRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        titleView = TextView(context).apply {
            text = "剪贴板历史与常用语"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(palette.textPrimary)
        }
        clearBtn = makeChip("清空") {
            ClipboardHistoryStore.clearUnpinned(context)
            refresh()
        }
        backBtn = makeChip("⌨ 键盘") {
            onCloseToKeyboard?.invoke()
        }
        topRow.addView(titleView, LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f))
        topRow.addView(clearBtn, LayoutParams(LayoutParams.WRAP_CONTENT, (28 * dp).toInt()).apply { marginEnd = (6 * dp).toInt() })
        topRow.addView(backBtn, LayoutParams(LayoutParams.WRAP_CONTENT, (28 * dp).toInt()))
        addView(topRow, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT).apply { bottomMargin = (6 * dp).toInt() })

        listContainer = LinearLayout(context).apply {
            orientation = VERTICAL
        }
        val scroll = ScrollView(context).apply {
            isVerticalScrollBarEnabled = false
            addView(listContainer, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
        }
        addView(scroll, LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f))
    }

    fun refresh() {
        listContainer.removeAllViews()
        val items = ClipboardHistoryStore.list(context)
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)

        if (items.isEmpty()) {
            val empty = TextView(context).apply {
                text = "暂无剪贴板记录\n复制文字后会自动出现在这里，支持置顶为常用语"
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
                setTextColor(palette.textSecondary)
                gravity = Gravity.CENTER
                setPadding(0, (44 * dp).toInt(), 0, (44 * dp).toInt())
            }
            listContainer.addView(empty, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
            return
        }

        for (entry in items) {
            listContainer.addView(
                makeItemCard(entry),
                LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT).apply {
                    bottomMargin = (6 * dp).toInt()
                }
            )
        }
    }

    fun applyTheme() {
        val palette = WeTypeTheme.of(context)
        setBackgroundColor(palette.keyboardBg)
        titleView.setTextColor(palette.textPrimary)
        for (chip in listOf(clearBtn, backBtn)) {
            chip.background = roundedBg(palette.funcKeyBg, 14f)
            chip.setTextColor(palette.textPrimary)
        }
        refresh()
    }

    private fun makeItemCard(entry: ClipboardEntry): View {
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)
        val row = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = roundedBg(palette.keyBg, 10f)
            setPadding((10 * dp).toInt(), (8 * dp).toInt(), (8 * dp).toInt(), (8 * dp).toInt())
        }

        val textView = TextView(context).apply {
            text = if (entry.pinned) "📌 ${entry.text}" else entry.text
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setTextColor(palette.textPrimary)
            maxLines = 2
            ellipsize = TextUtils.TruncateAt.END
            setOnClickListener {
                onSelectText?.invoke(entry.text)
            }
        }

        val pinBtn = TextView(context).apply {
            text = if (entry.pinned) "取消" else "置顶"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
            setTextColor(if (entry.pinned) palette.accentText else palette.textSecondary)
            gravity = Gravity.CENTER
            setPadding((8 * dp).toInt(), (4 * dp).toInt(), (8 * dp).toInt(), (4 * dp).toInt())
            setOnClickListener {
                ClipboardHistoryStore.togglePin(context, entry.id)
                refresh()
            }
        }

        val delBtn = TextView(context).apply {
            text = "✕"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTextColor(palette.textSecondary)
            gravity = Gravity.CENTER
            setPadding((6 * dp).toInt(), (4 * dp).toInt(), (6 * dp).toInt(), (4 * dp).toInt())
            setOnClickListener {
                ClipboardHistoryStore.delete(context, entry.id)
                refresh()
            }
        }

        row.addView(textView, LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f))
        row.addView(pinBtn, LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT))
        row.addView(delBtn, LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT))
        return row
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

    private fun roundedBg(color: Int, radiusDp: Float): GradientDrawable {
        val dp = resources.displayMetrics.density
        return GradientDrawable().apply {
            setColor(color)
            cornerRadius = radiusDp * dp
        }
    }
}
