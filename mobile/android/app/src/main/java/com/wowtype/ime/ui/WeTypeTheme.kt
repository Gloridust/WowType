package com.wowtype.ime.ui

import android.content.Context
import android.content.res.Configuration
import android.graphics.Color

/**
 * 微信输入法（WeType）风格的浅色 / 深色视觉配色规范。
 */
data class WeTypePalette(
    val keyboardBg: Int,
    val toolbarBg: Int,
    val keyBg: Int,
    val keyShadow: Int,
    val specialKeyBg: Int,
    val keyPressedBg: Int,
    val accentGreen: Int,
    val accentGreenPressed: Int,
    val textPrimary: Int,
    val textSecondary: Int,
    val hintSubLabel: Int,
    val divider: Int,
    val popupBg: Int,
    val popupStroke: Int,
) {
    val funcKeyBg: Int get() = specialKeyBg
    val accentBg: Int get() = accentGreen
    val accentText: Int get() = accentGreen
}

object WeTypeTheme {
    val WECHAT_GREEN: Int = Color.parseColor("#07C160")
    private val LIGHT = WeTypePalette(
        keyboardBg = Color.parseColor("#ECEEF2"),
        toolbarBg = Color.parseColor("#F7F8FA"),
        keyBg = Color.parseColor("#FFFFFF"),
        keyShadow = Color.parseColor("#C8CDD6"),
        specialKeyBg = Color.parseColor("#D8DDE6"),
        keyPressedBg = Color.parseColor("#CFD6E2"),
        accentGreen = Color.parseColor("#07C160"),
        accentGreenPressed = Color.parseColor("#06AD56"),
        textPrimary = Color.parseColor("#191919"),
        textSecondary = Color.parseColor("#5C626B"),
        hintSubLabel = Color.parseColor("#8D95A0"),
        divider = Color.parseColor("#E1E4E8"),
        popupBg = Color.parseColor("#FFFFFF"),
        popupStroke = Color.parseColor("#D0D5DD"),
    )

    private val DARK = WeTypePalette(
        keyboardBg = Color.parseColor("#181818"),
        toolbarBg = Color.parseColor("#1F1F1F"),
        keyBg = Color.parseColor("#313131"),
        keyShadow = Color.parseColor("#101010"),
        specialKeyBg = Color.parseColor("#242424"),
        keyPressedBg = Color.parseColor("#474747"),
        accentGreen = Color.parseColor("#07C160"),
        accentGreenPressed = Color.parseColor("#06AD56"),
        textPrimary = Color.parseColor("#E6E6E6"),
        textSecondary = Color.parseColor("#A0A4AA"),
        hintSubLabel = Color.parseColor("#7D828A"),
        divider = Color.parseColor("#2C2C2C"),
        popupBg = Color.parseColor("#424242"),
        popupStroke = Color.parseColor("#5A5A5A"),
    )

    fun isDark(context: Context): Boolean {
        return (context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
            Configuration.UI_MODE_NIGHT_YES
    }

    fun of(context: Context): WeTypePalette {
        return if (isDark(context)) DARK else LIGHT
    }
}
