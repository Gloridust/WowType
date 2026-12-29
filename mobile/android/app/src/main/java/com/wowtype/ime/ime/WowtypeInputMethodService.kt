package com.wowtype.ime.ime

import android.content.ClipboardManager
import android.content.ComponentCallbacks2
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.res.Configuration
import android.inputmethodservice.InputMethodService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import android.view.KeyEvent as AndroidKeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.LinearLayout
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import com.wowtype.ime.core.CandidateDto
import com.wowtype.ime.core.ClipboardHistoryStore
import com.wowtype.ime.core.FrameDto
import com.wowtype.ime.core.T9PinyinMapper
import com.wowtype.ime.core.WowtypeBridge
import com.wowtype.ime.core.WowtypeInitConfig
import com.wowtype.ime.core.WowtypeKeysym
import com.wowtype.ime.core.WowtypeMemoryProfile
import com.wowtype.ime.core.WowtypeMode
import com.wowtype.ime.core.WowtypePrefs
import com.wowtype.ime.ui.AiRecorderActivity
import com.wowtype.ime.ui.CandidateBarView
import com.wowtype.ime.ui.ClipboardPanelView
import com.wowtype.ime.ui.EmojiPanelView
import com.wowtype.ime.ui.KeyboardView
import com.wowtype.ime.ui.MainActivity
import com.wowtype.ime.ui.TranslatePanelView
import com.wowtype.ime.ui.VoiceInputPanelView
import com.wowtype.ime.ui.WeTypeTheme
import java.io.File
import java.util.concurrent.Executors
import kotlin.math.abs

/**
 * WowType Android 系统输入法服务（微信输入法风格完整版）：
 * - 根治 Android 15 底部导航栏重叠：合并 visible / ignoringVisibility / cutout insets + 微信风底部安全下巴垫片
 * - 26 键上滑数字符号 + Rust 原生多路径九宫格 T9 解码 + 左侧音节筛选栏
 * - 无拼音上下文链式联想预测（用户习惯 + words.lm + nnlm.bin）
 * - 离线语音输入（wtlocal）+ AI 录音笔 + 剪贴板历史/常用语 + 多分类 Emoji/颜文字 + AI 边打边译
 */
class WowtypeInputMethodService : InputMethodService() {

    companion object {
        private const val TAG = "WowtypeIME"
    }

    private enum class ActivePanel {
        KEYBOARD,
        VOICE,
        CLIPBOARD,
        EMOJI,
        TRANSLATE,
    }

    private val mainHandler = Handler(Looper.getMainLooper())
    private val workerExecutor = Executors.newSingleThreadExecutor()

    @Volatile
    private var bridge: WowtypeBridge? = null
    @Volatile
    private var loadedAssetVersion: Long = -1L
    @Volatile
    private var dirtyUserData: Boolean = false
    @Volatile
    private var isLoading: Boolean = false
    @Volatile
    private var statusMessage: String? = null

    private var chineseMode = true
    private var hasActivePreedit = false
    private var activePanel = ActivePanel.KEYBOARD

    // 九宫格 T9 当前输入状态（已锁定拼音前缀 + 未锁定数字串 + 原生多路径候选）
    private var t9LockedPrefix = StringBuilder()
    private var t9Digits = StringBuilder()
    private var t9Candidates: List<CandidateDto> = emptyList()

    private lateinit var rootContainer: LinearLayout
    private lateinit var candidateBar: CandidateBarView
    private lateinit var keyboardView: KeyboardView
    private lateinit var voicePanel: VoiceInputPanelView
    private lateinit var clipboardPanel: ClipboardPanelView
    private lateinit var emojiPanel: EmojiPanelView
    private lateinit var translatePanel: TranslatePanelView
    private lateinit var bottomSpacer: View

    private val clipListener = ClipboardManager.OnPrimaryClipChangedListener {
        captureSystemClipboard()
    }

    private val prefsListener = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
        if (key == "asset_version") {
            reloadBridgeAsync()
        } else {
            val settings = WowtypePrefs.load(applicationContext)
            bridge?.applySettings(
                shuangpin = settings.shuangpin,
                shuangpinScheme = settings.shuangpinScheme,
                fuzzy = settings.fuzzy,
                traditional = settings.traditional,
            )
            mainHandler.post { applyKeyboardPreferences() }
        }
    }

    override fun onCreate() {
        super.onCreate()
        applicationContext
            .getSharedPreferences("wowtype_ime_prefs", Context.MODE_PRIVATE)
            .registerOnSharedPreferenceChangeListener(prefsListener)
        runCatching {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            cm?.addPrimaryClipChangedListener(clipListener)
        }
        reloadBridgeAsync()
    }

    private fun captureSystemClipboard() {
        runCatching {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
            val clip = cm.primaryClip ?: return
            if (clip.itemCount <= 0) return
            val text = clip.getItemAt(0).coerceToText(this)?.toString().orEmpty()
            if (text.isNotBlank()) {
                ClipboardHistoryStore.record(applicationContext, text)
                if (activePanel == ActivePanel.CLIPBOARD && ::clipboardPanel.isInitialized) {
                    mainHandler.post { clipboardPanel.refresh() }
                }
            }
        }
    }

    private fun postStatus(msg: String?) {
        statusMessage = msg
        mainHandler.post {
            if (::candidateBar.isInitialized && !hasActivePreedit) {
                candidateBar.showStatus(msg)
            }
        }
    }

    private fun reloadBridgeAsync() {
        val targetVersion = WowtypePrefs.assetVersion(applicationContext)
        isLoading = true
        postStatus("正在加载词库...")
        workerExecutor.execute {
            val startMs = SystemClock.elapsedRealtime()
            val old = bridge
            if (old != null && dirtyUserData) {
                old.saveUserData()
                dirtyUserData = false
            }
            val paths = WowtypePrefs.preparePaths(applicationContext)
            val settings = WowtypePrefs.load(applicationContext)
            Log.i(
                TAG,
                "Loading engine: lexicon=${paths.lexiconFile.name} (${paths.lexiconFile.length()} B), " +
                    "lm=${paths.lmFile?.name}, nnlm=${paths.nnlmFile?.name}"
            )
            val cfg = WowtypeInitConfig(
                lexiconPath = paths.lexiconFile.absolutePath,
                lmPath = paths.lmFile?.absolutePath,
                nnlmPath = paths.nnlmFile?.absolutePath,
                s2tPath = paths.s2tFile?.absolutePath,
                userDictPath = paths.userDictFile.absolutePath,
                historyPath = paths.historyFile.absolutePath,
                readonlyDataDir = paths.dataDir.absolutePath,
                writableUserDir = paths.userDir.absolutePath,
                cacheDir = paths.cacheDir.absolutePath,
                memoryProfile = WowtypeMemoryProfile.MOBILE_STANDARD,
                nnlmCacheCap = 1000,
                pageSize = 9,
                shuangpin = settings.shuangpin,
                shuangpinScheme = settings.shuangpinScheme,
                fuzzy = settings.fuzzy,
                traditional = settings.traditional,
            )
            var next = WowtypeBridge.create(cfg)
            var errMsg: String? = null
            if (next == null) {
                errMsg = WowtypeBridge.lastError()
                Log.e(TAG, "Failed to load primary lexicon: $errMsg")
                val demoFile = File(paths.dataDir, "demo_lexicon.tsv")
                if (paths.isCustomLexicon && demoFile.exists()) {
                    Log.w(TAG, "Falling back to demo_lexicon.tsv")
                    next = WowtypeBridge.create(
                        cfg.copy(
                            lexiconPath = demoFile.absolutePath,
                            lmPath = null,
                            nnlmPath = null,
                        )
                    )
                }
            }
            val elapsed = SystemClock.elapsedRealtime() - startMs
            if (next != null) {
                bridge = next
                loadedAssetVersion = targetVersion
                old?.close()
                isLoading = false
                Log.i(TAG, "Engine ready in ${elapsed}ms (fallback=${errMsg != null})")
                if (errMsg != null) {
                    postStatus("主词库加载失败，已回退演示词库：$errMsg")
                } else {
                    postStatus(null)
                }
            } else {
                isLoading = false
                val finalErr = errMsg ?: WowtypeBridge.lastError()
                Log.e(TAG, "Engine initialization completely failed in ${elapsed}ms: $finalErr")
                postStatus("引擎初始化失败：$finalErr")
            }
        }
    }

    private fun flushUserDataAsync() {
        if (!dirtyUserData) return
        val current = bridge ?: return
        dirtyUserData = false
        workerExecutor.execute {
            current.saveUserData()
        }
    }

    private fun syncNavigationBarColor() {
        val palette = WeTypeTheme.of(this)
        window?.window?.let { win ->
            @Suppress("DEPRECATION")
            win.navigationBarColor = palette.keyboardBg
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                win.isNavigationBarContrastEnforced = false
            }
        }
    }

    private fun applySafeBottomHeight(insets: WindowInsetsCompat?) {
        val dp = resources.displayMetrics.density
        val minChinPx = (28 * dp).toInt()
        val insetBottom = if (insets != null) {
            val navVisible = insets.getInsets(WindowInsetsCompat.Type.navigationBars()).bottom
            val navIgnoring = insets.getInsetsIgnoringVisibility(WindowInsetsCompat.Type.navigationBars()).bottom
            val cutout = insets.getInsets(WindowInsetsCompat.Type.displayCutout()).bottom
            maxOf(navVisible, navIgnoring, cutout)
        } else {
            0
        }
        val finalBottom = maxOf(insetBottom, minChinPx)
        val lp = bottomSpacer.layoutParams
        if (lp != null && lp.height != finalBottom) {
            lp.height = finalBottom
            bottomSpacer.layoutParams = lp
        }
    }

    override fun onCreateInputView(): View {
        val palette = WeTypeTheme.of(this)
        val dp = resources.displayMetrics.density
        syncNavigationBarColor()

        rootContainer = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(palette.keyboardBg)
        }

        candidateBar = CandidateBarView(this).apply {
            onCandidateSelected = { index ->
                if (t9Candidates.isNotEmpty()) {
                    val chosen = t9Candidates.getOrNull(index)
                    if (chosen != null) {
                        commitDirectAndPredict(chosen.text)
                        clearT9State()
                        hasActivePreedit = false
                    }
                } else {
                    val frame = bridge?.choose(index)
                    if (frame != null && !frame.commit.isNullOrEmpty() && frame.preedit.isEmpty()) {
                        clearT9State()
                    }
                    applyFrame(frame)
                }
            }
            onPredictionSelected = { word ->
                commitDirectAndPredict(word)
            }
            onDismissPredictions = {
                bridge?.reset(commitPending = false)
            }
            onToggleLayout = {
                switchPanel(ActivePanel.KEYBOARD)
                val nextT9 = !keyboardView.isT9Mode()
                clearT9State()
                bridge?.reset(commitPending = false)
                hasActivePreedit = false
                currentInputConnection?.finishComposingText()
                candidateBar.clear()
                keyboardView.setT9Mode(nextT9)
                candidateBar.setT9Mode(nextT9)
            }
            onOpenVoice = {
                val target = if (activePanel == ActivePanel.VOICE) ActivePanel.KEYBOARD else ActivePanel.VOICE
                switchPanel(target, autoStartVoice = true)
            }
            onOpenAiRecorder = {
                switchPanel(ActivePanel.KEYBOARD)
                openAiRecorder()
            }
            onOpenTranslate = {
                val target = if (activePanel == ActivePanel.TRANSLATE) ActivePanel.KEYBOARD else ActivePanel.TRANSLATE
                switchPanel(target)
            }
            onOpenEmoji = {
                val target = if (activePanel == ActivePanel.EMOJI) ActivePanel.KEYBOARD else ActivePanel.EMOJI
                switchPanel(target)
            }
            onOpenClipboard = {
                val target = if (activePanel == ActivePanel.CLIPBOARD) ActivePanel.KEYBOARD else ActivePanel.CLIPBOARD
                switchPanel(target)
            }
            onOpenSettings = {
                openSettings()
            }
            onDismissKeyboard = {
                switchPanel(ActivePanel.KEYBOARD)
                requestHideSelf(0)
            }
        }

        keyboardView = KeyboardView(this).apply {
            setChineseMode(chineseMode)
            onKeyEvent = { event -> handleSoftKey(event) }
        }

        voicePanel = VoiceInputPanelView(this).apply {
            visibility = View.GONE
            onCommitText = { text ->
                commitDirectAndPredict(text)
            }
            onCloseToKeyboard = {
                switchPanel(ActivePanel.KEYBOARD)
            }
            onOpenAiRecorder = {
                switchPanel(ActivePanel.KEYBOARD)
                openAiRecorder()
            }
            onNeedMicPermission = {
                val intent = Intent(this@WowtypeInputMethodService, MainActivity::class.java).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    putExtra("request_mic", true)
                }
                startActivity(intent)
            }
        }

        clipboardPanel = ClipboardPanelView(this).apply {
            visibility = View.GONE
            onSelectText = { text ->
                commitDirectAndPredict(text)
            }
            onCloseToKeyboard = {
                switchPanel(ActivePanel.KEYBOARD)
            }
        }

        emojiPanel = EmojiPanelView(this).apply {
            visibility = View.GONE
            onSelectText = { text ->
                currentInputConnection?.commitText(text, 1)
            }
            onBackspace = {
                currentInputConnection?.deleteSurroundingText(1, 0)
            }
            onCloseToKeyboard = {
                switchPanel(ActivePanel.KEYBOARD)
            }
        }

        translatePanel = TranslatePanelView(this).apply {
            visibility = View.GONE
            onCommitText = { text ->
                commitDirectAndPredict(text)
            }
            onRequestSourceText = {
                val before = currentInputConnection?.getTextBeforeCursor(200, 0)?.toString()?.trim().orEmpty()
                if (before.isNotEmpty()) {
                    before
                } else {
                    captureSystemClipboard()
                    ClipboardHistoryStore.list(applicationContext).firstOrNull()?.text.orEmpty()
                }
            }
            onOpenSettings = {
                openSettings(scrollToAi = true)
            }
            onCloseToKeyboard = {
                switchPanel(ActivePanel.KEYBOARD)
            }
        }

        bottomSpacer = View(this).apply {
            setBackgroundColor(palette.keyboardBg)
        }

        ViewCompat.setOnApplyWindowInsetsListener(rootContainer) { _, insets ->
            applySafeBottomHeight(insets)
            insets
        }

        val panelHeightPx = (236 * dp).toInt()
        rootContainer.addView(
            candidateBar,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
        )
        rootContainer.addView(
            keyboardView,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
        )
        rootContainer.addView(voicePanel, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, panelHeightPx))
        rootContainer.addView(clipboardPanel, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, panelHeightPx))
        rootContainer.addView(emojiPanel, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, panelHeightPx))
        rootContainer.addView(translatePanel, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, panelHeightPx))
        rootContainer.addView(
            bottomSpacer,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                (28 * dp).toInt()
            )
        )
        statusMessage?.let { candidateBar.showStatus(it) }
        return rootContainer
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        applyThemeAll()
    }

    private fun switchPanel(target: ActivePanel, autoStartVoice: Boolean = false) {
        if (activePanel == ActivePanel.VOICE && target != ActivePanel.VOICE && ::voicePanel.isInitialized) {
            voicePanel.stopListening()
        }
        activePanel = target
        if (!::keyboardView.isInitialized) return

        candidateBar.closeSubPanels()
        keyboardView.visibility = if (target == ActivePanel.KEYBOARD) View.VISIBLE else View.GONE
        voicePanel.visibility = if (target == ActivePanel.VOICE) View.VISIBLE else View.GONE
        clipboardPanel.visibility = if (target == ActivePanel.CLIPBOARD) View.VISIBLE else View.GONE
        emojiPanel.visibility = if (target == ActivePanel.EMOJI) View.VISIBLE else View.GONE
        translatePanel.visibility = if (target == ActivePanel.TRANSLATE) View.VISIBLE else View.GONE

        candidateBar.setActiveTool(
            when (target) {
                ActivePanel.VOICE -> "voice"
                ActivePanel.CLIPBOARD -> "clipboard"
                ActivePanel.EMOJI -> "emoji"
                ActivePanel.TRANSLATE -> "translate"
                ActivePanel.KEYBOARD -> null
            }
        )

        when (target) {
            ActivePanel.VOICE -> if (autoStartVoice) voicePanel.startListeningIfPermitted()
            ActivePanel.CLIPBOARD -> {
                captureSystemClipboard()
                clipboardPanel.refresh()
            }
            ActivePanel.TRANSLATE -> translatePanel.translateCurrentSource()
            else -> Unit
        }
    }

    private fun openSettings(scrollToAi: Boolean = false) {
        requestHideSelf(0)
        val intent = Intent(this, MainActivity::class.java).apply {
            addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or
                    Intent.FLAG_ACTIVITY_SINGLE_TOP or
                    Intent.FLAG_ACTIVITY_CLEAR_TOP
            )
            putExtra("scroll_to_ai", scrollToAi)
        }
        startActivity(intent)
    }

    private fun openAiRecorder() {
        val intent = Intent(this, AiRecorderActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        startActivity(intent)
    }

    private fun applyKeyboardPreferences() {
        val settings = WowtypePrefs.load(applicationContext)
        if (::keyboardView.isInitialized) {
            keyboardView.setShuangpinMode(settings.shuangpin)
            keyboardView.setKeyboardHeightMode(settings.keyboardHeightMode)
            keyboardView.setFeedbackOptions(settings.hapticStrength, settings.keySoundEnabled)
        }
        val panelH = (WowtypePrefs.keyboardHeightDp(settings.keyboardHeightMode) * resources.displayMetrics.density).toInt()
        for (panel in listOfNotNull(
            if (::voicePanel.isInitialized) voicePanel else null,
            if (::clipboardPanel.isInitialized) clipboardPanel else null,
            if (::emojiPanel.isInitialized) emojiPanel else null,
            if (::translatePanel.isInitialized) translatePanel else null,
        )) {
            val lp = panel.layoutParams
            if (lp != null && lp.height != panelH) {
                lp.height = panelH
                panel.layoutParams = lp
            }
        }
    }

    private fun applyThemeAll() {
        val palette = WeTypeTheme.of(this)
        syncNavigationBarColor()
        if (::rootContainer.isInitialized) rootContainer.setBackgroundColor(palette.keyboardBg)
        if (::bottomSpacer.isInitialized) bottomSpacer.setBackgroundColor(palette.keyboardBg)
        if (::candidateBar.isInitialized) candidateBar.applyTheme()
        if (::keyboardView.isInitialized) keyboardView.applyTheme()
        if (::voicePanel.isInitialized) voicePanel.applyTheme()
        if (::clipboardPanel.isInitialized) clipboardPanel.applyTheme()
        if (::emojiPanel.isInitialized) emojiPanel.applyTheme()
        if (::translatePanel.isInitialized) translatePanel.applyTheme()
        applyKeyboardPreferences()
    }

    override fun onStartInputView(info: EditorInfo?, restarting: Boolean) {
        super.onStartInputView(info, restarting)
        captureSystemClipboard()
        val latestVersion = WowtypePrefs.assetVersion(applicationContext)
        if (!isLoading && (bridge == null || latestVersion != loadedAssetVersion)) {
            reloadBridgeAsync()
        } else {
            val b = bridge
            if (b != null) {
                val settings = WowtypePrefs.load(applicationContext)
                b.applySettings(
                    shuangpin = settings.shuangpin,
                    shuangpinScheme = settings.shuangpinScheme,
                    fuzzy = settings.fuzzy,
                    traditional = settings.traditional,
                )
                b.reset(commitPending = false)
                val before = currentInputConnection?.getTextBeforeCursor(20, 0)?.toString().orEmpty()
                b.setContext(before)
            }
        }
        clearT9State()
        hasActivePreedit = false
        switchPanel(ActivePanel.KEYBOARD)
        applyThemeAll()
        if (::rootContainer.isInitialized) {
            applySafeBottomHeight(ViewCompat.getRootWindowInsets(rootContainer))
            ViewCompat.requestApplyInsets(rootContainer)
        }
        if (::candidateBar.isInitialized) {
            candidateBar.clear()
            statusMessage?.let { candidateBar.showStatus(it) }
        }
    }

    override fun onFinishInputView(finishingInput: Boolean) {
        super.onFinishInputView(finishingInput)
        clearT9State()
        switchPanel(ActivePanel.KEYBOARD)
        bridge?.reset(commitPending = false)
        hasActivePreedit = false
        currentInputConnection?.finishComposingText()
        if (::candidateBar.isInitialized) {
            candidateBar.clear()
        }
        flushUserDataAsync()
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (level >= ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN) {
            bridge?.releaseMemory()
            flushUserDataAsync()
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        applicationContext
            .getSharedPreferences("wowtype_ime_prefs", Context.MODE_PRIVATE)
            .unregisterOnSharedPreferenceChangeListener(prefsListener)
        runCatching {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            cm?.removePrimaryClipChangedListener(clipListener)
        }
        if (::voicePanel.isInitialized) {
            voicePanel.release()
        }
        val current = bridge
        bridge = null
        if (current != null) {
            if (dirtyUserData) {
                current.saveUserData()
                dirtyUserData = false
            }
            current.close()
        }
        workerExecutor.shutdownNow()
    }

    /** 直接上屏文本并自动触发无拼音上下文链式联想 */
    private fun commitDirectAndPredict(text: String) {
        val ic = currentInputConnection ?: return
        ic.finishComposingText()
        ic.commitText(text, 1)
        val b = bridge ?: return
        val before = (ic.getTextBeforeCursor(20, 0)?.toString().orEmpty()).ifEmpty { text }
        b.setContext(before)
        if (chineseMode && activePanel == ActivePanel.KEYBOARD) {
            val preds = b.predict(before, 10)
            if (preds.isNotEmpty()) {
                candidateBar.showPredictions(preds)
            } else {
                candidateBar.clear()
            }
        }
    }

    private fun clearT9State() {
        t9LockedPrefix.setLength(0)
        t9Digits.setLength(0)
        t9Candidates = emptyList()
        if (::keyboardView.isInitialized) {
            keyboardView.setT9Syllables(emptyList())
        }
    }

    private fun syncT9ToBridge() {
        val b = bridge
        if (b == null) {
            candidateBar.showStatus(statusMessage ?: "词库加载中，请稍候...")
            return
        }
        val locked = t9LockedPrefix.toString()
        val digits = t9Digits.toString()
        if (locked.isEmpty() && digits.isEmpty()) {
            clearT9State()
            hasActivePreedit = false
            currentInputConnection?.finishComposingText()
            candidateBar.clear()
            return
        }
        // 优先走 Rust 原生多路径 T9 聚合解码（全词库 + LM 联合重排）
        val t9Res = b.t9Decode(locked, digits, 24)
        if (t9Res != null && t9Res.candidates.isNotEmpty()) {
            t9Candidates = t9Res.candidates
            hasActivePreedit = t9Res.preedit.isNotEmpty()
            if (hasActivePreedit) {
                currentInputConnection?.setComposingText(t9Res.preedit, 1)
            }
            keyboardView.setT9Syllables(t9Res.syllables)
            candidateBar.renderT9(t9Res.preedit, t9Res.candidates)
            return
        }
        // 兜底回退单路径会话
        t9Candidates = emptyList()
        val fullPinyin = locked + T9PinyinMapper.decodeToBestPinyin(digits)
        b.reset(commitPending = false)
        var lastFrame: FrameDto? = null
        for (ch in fullPinyin) {
            lastFrame = b.key(ch.code, prevChar = prevChar())
        }
        keyboardView.setT9Syllables(T9PinyinMapper.leadingSyllables(digits))
        applyFrame(lastFrame)
    }

    private fun handleSoftKey(event: KeyboardView.KeyEvent) {
        val ic = currentInputConnection ?: return
        val b = bridge
        if (b == null && chineseMode &&
            (event is KeyboardView.KeyEvent.CharKey && event.ch in 'a'..'z' || event is KeyboardView.KeyEvent.T9Digit)
        ) {
            candidateBar.showStatus(statusMessage ?: "词库加载中，请稍候...")
            return
        }

        when (event) {
            is KeyboardView.KeyEvent.DirectCommit -> {
                if (t9Candidates.isNotEmpty()) {
                    val top = t9Candidates.first().text
                    ic.finishComposingText()
                    ic.commitText(top, 1)
                    clearT9State()
                    hasActivePreedit = false
                } else if (hasActivePreedit) {
                    val commitFrame = b?.reset(commitPending = true)
                    clearT9State()
                    applyFrame(commitFrame)
                }
                ic.commitText(event.text, 1)
            }

            is KeyboardView.KeyEvent.T9Digit -> {
                if (!chineseMode) {
                    ic.commitText(event.digit.toString(), 1)
                    return
                }
                t9Digits.append(event.digit)
                syncT9ToBridge()
            }

            is KeyboardView.KeyEvent.T9SelectSyllable -> {
                val len = minOf(event.syllable.length, t9Digits.length)
                if (len > 0) {
                    t9LockedPrefix.append(event.syllable).append('\'')
                    t9Digits.delete(0, len)
                    syncT9ToBridge()
                }
            }

            KeyboardView.KeyEvent.ToggleLanguage -> {
                clearT9State()
                chineseMode = !chineseMode
                keyboardView.setChineseMode(chineseMode)
                val nextMode = if (chineseMode) WowtypeMode.CHINESE else WowtypeMode.ENGLISH
                val frame = b?.setMode(nextMode)
                applyFrame(frame)
            }

            KeyboardView.KeyEvent.Backspace -> {
                if (keyboardView.isT9Mode() && (t9Digits.isNotEmpty() || t9LockedPrefix.isNotEmpty())) {
                    if (t9Digits.isNotEmpty()) {
                        t9Digits.deleteCharAt(t9Digits.length - 1)
                    } else if (t9LockedPrefix.isNotEmpty()) {
                        t9LockedPrefix.deleteCharAt(t9LockedPrefix.length - 1)
                    }
                    if (t9Digits.isEmpty() && t9LockedPrefix.isEmpty()) {
                        val frame = b?.reset(commitPending = false)
                        clearT9State()
                        applyFrame(frame)
                    } else {
                        syncT9ToBridge()
                    }
                    return
                }
                val frame = b?.key(WowtypeKeysym.BACKSPACE, prevChar = prevChar())
                if (frame != null && frame.handled) {
                    applyFrame(frame)
                } else {
                    candidateBar.clear()
                    ic.deleteSurroundingText(1, 0)
                }
            }

            KeyboardView.KeyEvent.ClearComposing -> {
                clearT9State()
                if (hasActivePreedit) {
                    val frame = b?.reset(commitPending = false)
                    applyFrame(frame)
                } else {
                    ic.deleteSurroundingText(10, 0)
                }
            }

            KeyboardView.KeyEvent.Space -> {
                if (t9Candidates.isNotEmpty()) {
                    val top = t9Candidates.first().text
                    clearT9State()
                    hasActivePreedit = false
                    commitDirectAndPredict(top)
                    return
                }
                val frame = b?.key(WowtypeKeysym.SPACE, prevChar = prevChar())
                if (frame != null && frame.handled) {
                    if (!frame.commit.isNullOrEmpty() && frame.preedit.isEmpty()) {
                        clearT9State()
                    }
                    applyFrame(frame)
                } else {
                    ic.commitText(" ", 1)
                }
            }

            is KeyboardView.KeyEvent.MoveCursor -> {
                val count = abs(event.delta)
                val goingRight = event.delta > 0
                if (hasActivePreedit && t9Candidates.isEmpty()) {
                    val keysym = if (goingRight) WowtypeKeysym.RIGHT else WowtypeKeysym.LEFT
                    var last: FrameDto? = null
                    repeat(count) {
                        last = b?.key(keysym, prevChar = prevChar())
                    }
                    if (last != null) {
                        applyFrame(last)
                    }
                } else {
                    val keyCode = if (goingRight) {
                        AndroidKeyEvent.KEYCODE_DPAD_RIGHT
                    } else {
                        AndroidKeyEvent.KEYCODE_DPAD_LEFT
                    }
                    repeat(count) {
                        sendDownUpKeyEvents(keyCode)
                    }
                }
            }

            KeyboardView.KeyEvent.Enter -> {
                if (t9Candidates.isNotEmpty()) {
                    val raw = t9LockedPrefix.toString().replace("'", "") + t9Digits.toString()
                    clearT9State()
                    hasActivePreedit = false
                    ic.finishComposingText()
                    ic.commitText(raw, 1)
                    candidateBar.clear()
                    return
                }
                val frame = b?.key(WowtypeKeysym.RETURN, prevChar = prevChar())
                if (frame != null && frame.handled) {
                    if (frame.preedit.isEmpty()) clearT9State()
                    applyFrame(frame)
                } else {
                    if (!sendDefaultEditorAction(true)) {
                        ic.commitText("\n", 1)
                    }
                }
            }

            is KeyboardView.KeyEvent.CharKey -> {
                if (event.ch in 'A'..'Z') {
                    if (t9Candidates.isNotEmpty()) {
                        val top = t9Candidates.first().text
                        ic.finishComposingText()
                        ic.commitText(top, 1)
                        clearT9State()
                        hasActivePreedit = false
                    } else if (hasActivePreedit) {
                        val commitFrame = b?.reset(commitPending = true)
                        clearT9State()
                        applyFrame(commitFrame)
                    }
                    ic.commitText(event.ch.toString(), 1)
                    return
                }
                val frame = b?.key(event.ch.code, prevChar = prevChar())
                if (frame != null && frame.handled) {
                    applyFrame(frame)
                } else {
                    ic.commitText(event.ch.toString(), 1)
                }
            }
        }
    }

    private fun prevChar(): Char? {
        val before = currentInputConnection?.getTextBeforeCursor(1, 0)
        return if (!before.isNullOrEmpty()) before[before.length - 1] else null
    }

    private fun applyFrame(frame: FrameDto?) {
        val ic = currentInputConnection ?: return
        if (frame == null) {
            hasActivePreedit = false
            candidateBar.clear()
            return
        }

        if (frame.learned) {
            dirtyUserData = true
        }

        if (!frame.commit.isNullOrEmpty()) {
            ic.commitText(frame.commit, 1)
        }

        hasActivePreedit = frame.preedit.isNotEmpty()
        if (hasActivePreedit) {
            ic.setComposingText(frame.preedit, 1)
        } else {
            ic.finishComposingText()
        }

        val isZh = frame.mode == WowtypeMode.CHINESE
        if (chineseMode != isZh) {
            chineseMode = isZh
            keyboardView.setChineseMode(isZh)
        }

        candidateBar.render(frame)
    }
}
