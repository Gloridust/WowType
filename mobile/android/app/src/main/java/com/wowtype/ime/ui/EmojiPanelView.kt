package com.wowtype.ime.ui

import android.content.Context
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

/**
 * 微信输入法风格多分类 Emoji 与颜文字面板（与 236dp 软键盘等高）：
 * 支持 最近使用（持久化）/ 表情 / 手势 / 生活 / 符号 / 颜文字 + 退格与返回键盘。
 */
class EmojiPanelView(context: Context) : LinearLayout(context) {

    var onSelectText: ((String) -> Unit)? = null
    var onBackspace: (() -> Unit)? = null
    var onCloseToKeyboard: (() -> Unit)? = null

    private data class Category(val label: String, val items: List<String>, val cols: Int = 8)

    private val prefs = context.getSharedPreferences("wowtype_emoji_recent", Context.MODE_PRIVATE)
    private val gridContainer: LinearLayout
    private val gridScroll: ScrollView
    private val tabRow: LinearLayout
    private val tabButtons = ArrayList<TextView>()
    private var activeTab = 1 // 默认进入「表情」

    private val staticCategories = listOf(
        Category(
            "表情",
            listOf(
                "😀", "😃", "😄", "😁", "😆", "😅", "🤣", "😂",
                "🙂", "🙃", "😉", "😊", "😇", "🥰", "😍", "🤩",
                "😘", "😗", "😋", "😛", "😜", "🤪", "😝", "🤑",
                "🤗", "🤭", "🤫", "🤔", "🤐", "🤨", "😐", "😑",
                "😶", "😏", "😒", "🙄", "😬", "😌", "😔", "😪",
                "😴", "😷", "🤒", "🤕", "🤢", "🤮", "🥵", "🥶",
                "😵", "🤯", "🤠", "🥳", "😎", "🤓", "🧐", "😕",
                "😟", "🙁", "😮", "😯", "😲", "😳", "🥺", "😭",
                "😤", "😠", "😡", "🤬", "😱", "😨", "😰", "😓",
            )
        ),
        Category(
            "手势",
            listOf(
                "👍", "👎", "👏", "🙌", "👐", "🤲", "🤝", "🙏",
                "✌️", "🤞", "🤟", "🤘", "👌", "🤌", "🤏", "👈",
                "👉", "👆", "👇", "☝️", "✋", "🤚", "🖐️", "🖖",
                "👋", "🤙", "💪", "🦾", "✍️", "🤳", "💅", "👀",
                "❤️", "🧡", "💛", "💚", "💙", "💜", "🖤", "🤍",
                "💔", "❣️", "💕", "💞", "💓", "💗", "💖", "💯",
            )
        ),
        Category(
            "生活",
            listOf(
                "☕", "🍵", "🧋", "🍺", "🍻", "🥂", "🍷", "🥤",
                "🍎", "🍊", "🍋", "🍉", "🍓", "🍑", "🍒", "🥑",
                "🍔", "🍟", "🍕", "🍜", "🍣", "🥟", "🎂", "🍰",
                "🚗", "🚕", "🚆", "✈️", "🚀", "🛸", "🏠", "🏢",
                "💻", "📱", "⌨️", "🎧", "📷", "🎬", "🎮", "⚽",
                "🏀", "🎵", "🎸", "📚", "📝", "📅", "⏰", "💡",
            )
        ),
        Category(
            "符号",
            listOf(
                "✨", "🔥", "⭐", "🌟", "💫", "⚡", "☀️", "🌙",
                "☁️", "🌧️", "❄️", "🌈", "🎉", "🎊", "🎈", "🎁",
                "🏆", "🥇", "🎯", "✅", "❌", "⚠️", "❗", "❓",
                "➡️", "⬅️", "⬆️", "⬇️", "🔄", "➕", "➖", "✖️",
                "•", "·", "—", "…", "「", "」", "『", "』",
                "【", "】", "《", "》", "★", "☆", "♪", "♫",
            )
        ),
        Category(
            "颜文字",
            listOf(
                "(・ω・)", "(≧▽≦)", "(*/ω＼*)", "(╯°□°）╯",
                "(´･_･`)", "(T_T)", "(ง •̀_•́)ง", "ヽ(✿ﾟ▽ﾟ)ノ",
                "(つД`)", "(๑•̀ㅂ•́)و✧", "φ(゜▽゜*)♪", "(눈_눈)",
                "¯\\_(ツ)_/¯", "(⊙_⊙;)", "o(*￣︶￣*)o", "(*^▽^*)",
                "QAQ", "Orz", "(*￣3￣)╭", "(づ｡◕‿‿◕｡)づ",
            ),
            cols = 4
        )
    )

    init {
        orientation = VERTICAL
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)
        setBackgroundColor(palette.keyboardBg)
        setPadding((6 * dp).toInt(), (4 * dp).toInt(), (6 * dp).toInt(), (4 * dp).toInt())

        gridContainer = LinearLayout(context).apply {
            orientation = VERTICAL
        }
        gridScroll = ScrollView(context).apply {
            isVerticalScrollBarEnabled = false
            addView(gridContainer, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
        }
        addView(gridScroll, LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f))

        tabRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, (4 * dp).toInt(), 0, (2 * dp).toInt())
        }
        buildTabs()
        addView(tabRow, LayoutParams(LayoutParams.MATCH_PARENT, (38 * dp).toInt()))

        if (loadRecent().isNotEmpty()) {
            activeTab = 0
        }
        renderActiveCategory()
    }

    fun applyTheme() {
        val palette = WeTypeTheme.of(context)
        setBackgroundColor(palette.keyboardBg)
        buildTabs()
        renderActiveCategory()
    }

    private fun loadRecent(): List<String> {
        val raw = prefs.getString("items", "").orEmpty()
        if (raw.isBlank()) return emptyList()
        return raw.split("\u001F").filter { it.isNotEmpty() }
    }

    private fun recordRecent(item: String) {
        val cur = loadRecent().toMutableList()
        cur.remove(item)
        cur.add(0, item)
        prefs.edit().putString("items", cur.take(32).joinToString("\u001F")).apply()
    }

    private fun buildTabs() {
        tabRow.removeAllViews()
        tabButtons.clear()
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)

        val backBtn = TextView(context).apply {
            text = "⌨"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
            setTextColor(palette.textPrimary)
            gravity = Gravity.CENTER
            background = roundedBg(palette.funcKeyBg, 8f)
            setOnClickListener { onCloseToKeyboard?.invoke() }
        }
        tabRow.addView(backBtn, LayoutParams((40 * dp).toInt(), (32 * dp).toInt()).apply { marginEnd = (4 * dp).toInt() })

        val labels = listOf("最近") + staticCategories.map { it.label }
        labels.forEachIndexed { idx, label ->
            val tv = TextView(context).apply {
                text = label
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                gravity = Gravity.CENTER
                setOnClickListener {
                    activeTab = idx
                    refreshTabStyles()
                    renderActiveCategory()
                }
            }
            tabButtons.add(tv)
            tabRow.addView(tv, LayoutParams(0, (32 * dp).toInt(), 1f).apply { marginEnd = (2 * dp).toInt() })
        }

        val delBtn = TextView(context).apply {
            text = "⌫"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
            setTextColor(palette.textPrimary)
            gravity = Gravity.CENTER
            background = roundedBg(palette.funcKeyBg, 8f)
            setOnClickListener { onBackspace?.invoke() }
        }
        tabRow.addView(delBtn, LayoutParams((42 * dp).toInt(), (32 * dp).toInt()))
        refreshTabStyles()
    }

    private fun refreshTabStyles() {
        val palette = WeTypeTheme.of(context)
        tabButtons.forEachIndexed { idx, tv ->
            val selected = idx == activeTab
            tv.setTextColor(if (selected) palette.accentText else palette.textSecondary)
            tv.setTypeface(null, if (selected) Typeface.BOLD else Typeface.NORMAL)
            tv.background = if (selected) roundedBg(palette.keyBg, 8f) else null
        }
    }

    private fun renderActiveCategory() {
        gridContainer.removeAllViews()
        gridScroll.scrollTo(0, 0)
        val dp = resources.displayMetrics.density
        val palette = WeTypeTheme.of(context)

        val (items, cols) = if (activeTab == 0) {
            val recent = loadRecent()
            if (recent.isEmpty()) {
                val empty = TextView(context).apply {
                    text = "暂无最近使用表情，点选后会自动记录在这里"
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
                    setTextColor(palette.textSecondary)
                    gravity = Gravity.CENTER
                    setPadding(0, (48 * dp).toInt(), 0, (48 * dp).toInt())
                }
                gridContainer.addView(empty, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
                return
            }
            recent to 8
        } else {
            val cat = staticCategories[(activeTab - 1).coerceIn(0, staticCategories.lastIndex)]
            cat.items to cat.cols
        }

        var i = 0
        while (i < items.size) {
            val row = LinearLayout(context).apply {
                orientation = HORIZONTAL
                weightSum = cols.toFloat()
            }
            for (c in 0 until cols) {
                if (i < items.size) {
                    val item = items[i++]
                    val tv = TextView(context).apply {
                        text = item
                        setTextSize(TypedValue.COMPLEX_UNIT_SP, if (cols <= 4) 12.5f else 22f)
                        setTextColor(palette.textPrimary)
                        gravity = Gravity.CENTER
                        setPadding((2 * dp).toInt(), (8 * dp).toInt(), (2 * dp).toInt(), (8 * dp).toInt())
                        setOnClickListener {
                            recordRecent(item)
                            onSelectText?.invoke(item)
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

    private fun roundedBg(color: Int, radiusDp: Float): GradientDrawable {
        val dp = resources.displayMetrics.density
        return GradientDrawable().apply {
            setColor(color)
            cornerRadius = radiusDp * dp
        }
    }
}
