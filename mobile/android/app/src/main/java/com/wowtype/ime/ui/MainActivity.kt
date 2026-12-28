package com.wowtype.ime.ui

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import android.text.InputType
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import android.widget.Toast
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import com.wowtype.ime.core.AssetDownloadManager
import com.wowtype.ime.core.TranslateEngine
import com.wowtype.ime.core.WebDavSyncManager
import com.wowtype.ime.core.WowtypeBridge
import com.wowtype.ime.core.WowtypePrefs
import com.wowtype.ime.core.WowtypeSettings
import com.wowtype.ime.voice.AiNoteStore
import com.wowtype.ime.voice.WtLocalModelManager
import java.io.File
import java.util.concurrent.Executors

/**
 * 微信风格设置页：
 * - 浅灰底色 + 纯白圆角分组卡片 + 0.5dp 缩进细分割线 + 右侧状态值与箭头；
 * - 枚举项采用 AlertDialog 列表选择，高频开关直接内联微信绿 Switch；
 * - 低频高级表单（自定义直链/本地导入、WebDAV、AI 录音笔 API）默认折叠，点击展开。
 */
class MainActivity : AppCompatActivity() {

    private val ioExecutor = Executors.newSingleThreadExecutor()

    private lateinit var scrollView: ScrollView
    private lateinit var translateSectionHeader: TextView
    private lateinit var translateUrlEdit: EditText

    private lateinit var headerBadgeView: TextView
    private lateinit var recorderCountValue: TextView
    private lateinit var micValueView: TextView
    private lateinit var voiceModelValueView: TextView
    private lateinit var voiceProgressBox: LinearLayout
    private lateinit var downloadProgressBar: ProgressBar
    private lateinit var downloadStageView: TextView

    private lateinit var heightValueView: TextView
    private lateinit var hapticValueView: TextView

    private lateinit var assetSummaryView: TextView
    private lateinit var webdavValueView: TextView
    private lateinit var syncStatusView: TextView
    private lateinit var aiRecorderValueView: TextView
    private lateinit var footerStatusView: TextView

    private var busyDownloading = false
    private var busySyncing = false
    private var pendingImportFileName: String = WowtypePrefs.FILE_LEXICON
    private var selectedDownloadTarget: String = WowtypePrefs.FILE_LEXICON
    private var settings: WowtypeSettings = WowtypeSettings()

    private var isDarkMode = false
    private var pageBg = Color.parseColor("#EDEDED")
    private var cardBg = Color.parseColor("#FFFFFF")
    private var textPrimary = Color.parseColor("#191919")
    private var textSecondary = Color.parseColor("#7F7F7F")
    private var chevronColor = Color.parseColor("#C7C7CC")
    private var dividerColor = Color.parseColor("#EAEAEA")
    private var inputBg = Color.parseColor("#F7F7F7")
    private var secondaryBtnBg = Color.parseColor("#F2F2F2")
    private var rippleColor = Color.parseColor("#14000000")
    private val wechatGreen = WeTypeTheme.WECHAT_GREEN
    private val wechatRed = Color.parseColor("#FA5151")

    private val openDocumentLauncher = registerForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri: Uri? ->
        if (uri != null) {
            importSelectedAsset(uri, pendingImportFileName)
        }
    }

    private val micPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        refreshStatus()
        Toast.makeText(
            this,
            if (granted) "麦克风权限已授予，可使用语音输入与 AI 录音笔" else "未授予麦克风权限",
            Toast.LENGTH_SHORT
        ).show()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        initThemeColors()
        settings = WowtypePrefs.load(applicationContext)

        val dp = resources.displayMetrics.density
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(pageBg)
        }

        // 顶部微信风格导航栏
        val topBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(pageBg)
            setPadding((16 * dp).toInt(), (12 * dp).toInt(), (16 * dp).toInt(), (10 * dp).toInt())
        }
        val titleView = TextView(this).apply {
            text = "WowType 设置"
            setTextColor(textPrimary)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 19f)
            setTypeface(typeface, Typeface.BOLD)
        }
        headerBadgeView = TextView(this).apply {
            text = "引擎就绪"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
            setTextColor(wechatGreen)
            setPadding((10 * dp).toInt(), (4 * dp).toInt(), (10 * dp).toInt(), (4 * dp).toInt())
            background = roundedDrawable(
                if (isDarkMode) Color.parseColor("#133322") else Color.parseColor("#E7F8EE"),
                12f
            )
        }
        topBar.addView(titleView, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        topBar.addView(headerBadgeView)
        ViewCompat.setOnApplyWindowInsetsListener(topBar) { v, insets ->
            val top = insets.getInsets(WindowInsetsCompat.Type.statusBars()).top
            v.setPadding((16 * dp).toInt(), top + (12 * dp).toInt(), (16 * dp).toInt(), (10 * dp).toInt())
            insets
        }
        root.addView(topBar, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        root.addView(View(this).apply { setBackgroundColor(dividerColor) }, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 1))

        val content = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding((12 * dp).toInt(), (10 * dp).toInt(), (12 * dp).toInt(), (16 * dp).toInt())
        }

        // 1. 试打体验卡片
        val testCard = makeCardContainer().apply {
            setPadding((14 * dp).toInt(), (10 * dp).toInt(), (14 * dp).toInt(), (10 * dp).toInt())
        }
        val testBox = EditText(this).apply {
            hint = "点此试打：26键/9键拼音、联想、边打边译、语音输入"
            setHintTextColor(textSecondary)
            setTextColor(textPrimary)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            minLines = 2
            background = null
            setPadding(0, (2 * dp).toInt(), 0, (2 * dp).toInt())
        }
        testCard.addView(testBox, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        content.addView(testCard, cardParams(bottomMarginDp = 10))

        // 2. AI 录音笔独立卡片
        val recorderCard = makeCardContainer()
        val recorderRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding((14 * dp).toInt(), (13 * dp).toInt(), (14 * dp).toInt(), (13 * dp).toInt())
            background = rippleCardBg(12f)
            setOnClickListener {
                startActivity(Intent(this@MainActivity, AiRecorderActivity::class.java))
            }
        }
        val recorderIcon = TextView(this).apply {
            text = "🎙"
            gravity = Gravity.CENTER
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f)
            background = roundedDrawable(
                if (isDarkMode) Color.parseColor("#133322") else Color.parseColor("#E7F8EE"),
                10f
            )
        }
        val recorderTextCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding((12 * dp).toInt(), 0, (8 * dp).toInt(), 0)
        }
        recorderTextCol.addView(TextView(this).apply {
            text = "AI 录音笔"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(textPrimary)
        })
        recorderTextCol.addView(TextView(this).apply {
            text = "实时转写 · 提炼待办 · 交互纪要网页"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            setTextColor(textSecondary)
            setPadding(0, (2 * dp).toInt(), 0, 0)
        })
        recorderCountValue = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
            setTextColor(textSecondary)
        }
        recorderRow.addView(recorderIcon, LinearLayout.LayoutParams((38 * dp).toInt(), (38 * dp).toInt()))
        recorderRow.addView(recorderTextCol, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        recorderRow.addView(recorderCountValue)
        recorderRow.addView(makeChevron())
        recorderCard.addView(recorderRow)
        content.addView(recorderCard, cardParams(bottomMarginDp = 12))

        // 3. 分组：输入法启用与语音
        content.addView(makeSectionHeader("启用与语音"))
        val setupCard = makeCardContainer()
        setupCard.addView(makeActionRow(
            title = "在系统设置中启用 WowType",
            value = "去开启",
            onClick = { startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS)) }
        ))
        setupCard.addView(makeDivider())
        setupCard.addView(makeActionRow(
            title = "切换当前输入法",
            value = "选择",
            onClick = {
                val imm = getSystemService(INPUT_METHOD_SERVICE) as InputMethodManager
                imm.showInputMethodPicker()
            }
        ))
        setupCard.addView(makeDivider())
        val (micRow, micVal) = makeActionRowWithValue(
            title = "麦克风权限",
            subtitle = "用于语音输入与 AI 录音笔",
            onClick = {
                val granted = ContextCompat.checkSelfPermission(
                    this,
                    Manifest.permission.RECORD_AUDIO
                ) == PackageManager.PERMISSION_GRANTED
                if (granted) {
                    startActivity(Intent(this, AiRecorderActivity::class.java))
                } else {
                    micPermissionLauncher.launch(Manifest.permission.RECORD_AUDIO)
                }
            }
        )
        micValueView = micVal
        setupCard.addView(micRow)
        setupCard.addView(makeDivider())
        val (voiceRow, voiceVal) = makeActionRowWithValue(
            title = "离线语音模型 (wtlocal)",
            subtitle = "微信同源离线识别，约 98 MB",
            onClick = { handleVoiceModelButtonClick() }
        )
        voiceModelValueView = voiceVal
        setupCard.addView(voiceRow)

        // 共用下载进度条容器（平时隐藏，下载语音或词库/模型时自动展开）
        voiceProgressBox = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            setPadding((16 * dp).toInt(), (4 * dp).toInt(), (16 * dp).toInt(), (12 * dp).toInt())
        }
        downloadStageView = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(wechatGreen)
        }
        downloadProgressBar = ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
            max = 100
            progress = 0
            progressTintList = ColorStateList.valueOf(wechatGreen)
        }
        voiceProgressBox.addView(downloadStageView)
        voiceProgressBox.addView(
            downloadProgressBar,
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, (8 * dp).toInt()).apply {
                topMargin = (4 * dp).toInt()
            }
        )
        setupCard.addView(voiceProgressBox)
        content.addView(setupCard, cardParams(bottomMarginDp = 12))

        // 4. 分组：键盘与输入
        content.addView(makeSectionHeader("键盘与输入"))
        val inputCard = makeCardContainer()

        val (heightRow, heightVal) = makeActionRowWithValue(
            title = "键盘高度",
            onClick = {
                val labels = arrayOf("紧凑", "标准", "舒适")
                AlertDialog.Builder(this)
                    .setTitle("选择键盘高度")
                    .setSingleChoiceItems(labels, settings.keyboardHeightMode) { dlg, which ->
                        settings = settings.copy(keyboardHeightMode = which)
                        WowtypePrefs.save(applicationContext, settings)
                        heightValueView.text = labels[which]
                        dlg.dismiss()
                    }
                    .show()
            }
        )
        heightValueView = heightVal
        heightValueView.text = formatHeightShort(settings.keyboardHeightMode)
        inputCard.addView(heightRow)
        inputCard.addView(makeDivider())

        val (hapticRow, hapticVal) = makeActionRowWithValue(
            title = "按键震动",
            onClick = {
                val labels = arrayOf("关闭", "轻柔", "标准", "强劲")
                AlertDialog.Builder(this)
                    .setTitle("选择按键震动强度")
                    .setSingleChoiceItems(labels, settings.hapticStrength) { dlg, which ->
                        settings = settings.copy(hapticStrength = which)
                        WowtypePrefs.save(applicationContext, settings)
                        hapticValueView.text = labels[which]
                        dlg.dismiss()
                    }
                    .show()
            }
        )
        hapticValueView = hapticVal
        hapticValueView.text = formatHapticShort(settings.hapticStrength)
        inputCard.addView(hapticRow)
        inputCard.addView(makeDivider())

        inputCard.addView(makeSwitchRow(
            title = "按键音效",
            subtitle = "点击键盘时播放轻柔敲击声",
            checked = settings.keySoundEnabled
        ) { checked ->
            settings = settings.copy(keySoundEnabled = checked)
            WowtypePrefs.save(applicationContext, settings)
        })
        inputCard.addView(makeDivider())

        inputCard.addView(makeSwitchRow(
            title = "小鹤双拼",
            subtitle = "开启后空格键显示「空格 · 双拼」",
            checked = settings.shuangpin
        ) { checked ->
            settings = settings.copy(shuangpin = checked, shuangpinScheme = "xiaohe")
            WowtypePrefs.save(applicationContext, settings)
        })
        inputCard.addView(makeDivider())

        inputCard.addView(makeSwitchRow(
            title = "模糊音",
            subtitle = "平翘舌与前后鼻音容错",
            checked = settings.fuzzy
        ) { checked ->
            settings = settings.copy(fuzzy = checked)
            WowtypePrefs.save(applicationContext, settings)
        })
        inputCard.addView(makeDivider())

        inputCard.addView(makeSwitchRow(
            title = "输出繁体中文",
            checked = settings.traditional
        ) { checked ->
            settings = settings.copy(traditional = checked)
            WowtypePrefs.save(applicationContext, settings)
        })
        inputCard.addView(makeDivider())

        inputCard.addView(makeSwitchRow(
            title = "语音智能整理",
            subtitle = "自动去除口水词并补全标点",
            checked = settings.voiceAutoClean
        ) { checked ->
            settings = settings.copy(voiceAutoClean = checked)
            WowtypePrefs.save(applicationContext, settings)
        })
        content.addView(inputCard, cardParams(bottomMarginDp = 12))

        // 5. 分组：边打边译（翻译引擎）
        translateSectionHeader = makeSectionHeader("边打边译")
        content.addView(translateSectionHeader)
        val translateCard = makeCardContainer()

        lateinit var engineValueView: TextView
        lateinit var biliModelRow: View
        lateinit var biliModelDivider: View
        lateinit var biliModelValueView: TextView
        lateinit var customFormBox: LinearLayout
        lateinit var customDivider: View
        lateinit var translateNoteView: TextView
        lateinit var translateTestStatusView: TextView

        var providerIdx = TranslateEngine.providerIndexForUrl(settings.translateBaseUrl)
        lateinit var providerValueView: TextView

        fun refreshTranslateUi() {
            val isBili = settings.translateEngine != TranslateEngine.ENGINE_CUSTOM
            engineValueView.text = if (isBili) "哔哩哔哩（免费）" else "自定义服务"
            val biliOpt = TranslateEngine.BILIBILI_MODELS.firstOrNull { it.id == settings.translateBilibiliModel }
                ?: TranslateEngine.BILIBILI_MODELS.first()
            biliModelValueView.text = biliOpt.displayName.removePrefix("Index-Translate-")
            biliModelRow.visibility = if (isBili) View.VISIBLE else View.GONE
            biliModelDivider.visibility = if (isBili) View.VISIBLE else View.GONE
            customFormBox.visibility = if (isBili) View.GONE else View.VISIBLE
            customDivider.visibility = if (isBili) View.GONE else View.VISIBLE
            translateNoteView.text = if (isBili) {
                "${TranslateEngine.BILIBILI_PRIVACY}。免注册、免 API Key，一句话不到 1 秒。"
            } else {
                "支持 DeepSeek、通义千问、Ollama 等 OpenAI 兼容接口；本地或免 Key 接口可留空 API Key。"
            }
        }

        val (engineRow, engVal) = makeActionRowWithValue(
            title = "翻译引擎",
            onClick = {
                val options = arrayOf("哔哩哔哩（免费，免 Key）", "自定义翻译服务（OpenAI 格式）")
                val cur = if (settings.translateEngine == TranslateEngine.ENGINE_CUSTOM) 1 else 0
                AlertDialog.Builder(this)
                    .setTitle("选择翻译引擎")
                    .setSingleChoiceItems(options, cur) { dlg, which ->
                        val next = if (which == 1) TranslateEngine.ENGINE_CUSTOM else TranslateEngine.ENGINE_BILIBILI
                        settings = settings.copy(translateEngine = next)
                        WowtypePrefs.save(applicationContext, settings)
                        refreshTranslateUi()
                        dlg.dismiss()
                    }
                    .show()
            }
        )
        engineValueView = engVal
        translateCard.addView(engineRow)
        translateCard.addView(makeDivider())

        val (bRow, bVal) = makeActionRowWithValue(
            title = "哔哩哔哩模型",
            onClick = {
                val labels = TranslateEngine.BILIBILI_MODELS.map { it.displayName }.toTypedArray()
                val cur = TranslateEngine.BILIBILI_MODELS.indexOfFirst {
                    it.id == settings.translateBilibiliModel
                }.takeIf { it >= 0 } ?: 0
                AlertDialog.Builder(this)
                    .setTitle("选择 Index-Translate 模型")
                    .setSingleChoiceItems(labels, cur) { dlg, which ->
                        settings = settings.copy(translateBilibiliModel = TranslateEngine.BILIBILI_MODELS[which].id)
                        WowtypePrefs.save(applicationContext, settings)
                        refreshTranslateUi()
                        dlg.dismiss()
                    }
                    .show()
            }
        )
        biliModelRow = bRow
        biliModelValueView = bVal
        biliModelDivider = makeDivider()
        translateCard.addView(biliModelRow)
        translateCard.addView(biliModelDivider)

        // 自定义翻译表单区
        customFormBox = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding((16 * dp).toInt(), (8 * dp).toInt(), (16 * dp).toInt(), (12 * dp).toInt())
        }
        translateUrlEdit = makeStyledEditText(
            hintText = "接口 Base URL（如 https://api.deepseek.com/v1）",
            initial = settings.translateBaseUrl
        )
        val translateKeyEdit = makeStyledEditText(
            hintText = "API Key（可留空，如本地 Ollama）",
            initial = settings.translateApiKey,
            isPassword = true
        )
        val translateModelEdit = makeStyledEditText(
            hintText = "模型名称（如 deepseek-chat / qwen-plus）",
            initial = settings.translateModel
        )
        val (provRow, provVal) = makeActionRowWithValue(
            title = "服务商预设",
            horizontalPaddingDp = 0,
            onClick = {
                val labels = TranslateEngine.PROVIDERS.map { it.name }.toTypedArray()
                AlertDialog.Builder(this)
                    .setTitle("选择服务商预设")
                    .setSingleChoiceItems(labels, providerIdx) { dlg, which ->
                        providerIdx = which
                        val preset = TranslateEngine.PROVIDERS[which]
                        providerValueView.text = preset.name
                        if (preset.url.isNotEmpty()) translateUrlEdit.setText(preset.url)
                        if (preset.model.isNotEmpty()) translateModelEdit.setText(preset.model)
                        dlg.dismiss()
                    }
                    .show()
            }
        )
        providerValueView = provVal
        providerValueView.text = TranslateEngine.PROVIDERS[providerIdx].name
        customFormBox.addView(provRow)
        customFormBox.addView(translateUrlEdit, formFieldParams())
        customFormBox.addView(translateKeyEdit, formFieldParams())
        customFormBox.addView(translateModelEdit, formFieldParams())
        customFormBox.addView(
            makePillButton("保存自定义翻译配置", primary = true) {
                settings = settings.copy(
                    translateEngine = TranslateEngine.ENGINE_CUSTOM,
                    translateBaseUrl = translateUrlEdit.text.toString().trim(),
                    translateApiKey = translateKeyEdit.text.toString().trim(),
                    translateModel = translateModelEdit.text.toString().trim(),
                )
                WowtypePrefs.save(applicationContext, settings)
                providerIdx = TranslateEngine.providerIndexForUrl(settings.translateBaseUrl)
                providerValueView.text = TranslateEngine.PROVIDERS[providerIdx].name
                Toast.makeText(this@MainActivity, "翻译配置已保存", Toast.LENGTH_SHORT).show()
            },
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, (40 * dp).toInt()).apply {
                topMargin = (8 * dp).toInt()
            }
        )
        customDivider = makeDivider()
        translateCard.addView(customFormBox)
        translateCard.addView(customDivider)

        translateCard.addView(makeSwitchRow(
            title = "正式书面语气",
            subtitle = "关闭时使用自然随意的聊天口吻",
            checked = settings.translateFormal
        ) { checked ->
            settings = settings.copy(translateFormal = checked)
            WowtypePrefs.save(applicationContext, settings)
        })
        translateCard.addView(makeDivider())

        translateCard.addView(makeActionRow(
            title = "测试翻译连接",
            value = "立即测试",
            valueColor = wechatGreen,
            onClick = {
                if (settings.translateEngine == TranslateEngine.ENGINE_CUSTOM) {
                    settings = settings.copy(
                        translateBaseUrl = translateUrlEdit.text.toString().trim(),
                        translateApiKey = translateKeyEdit.text.toString().trim(),
                        translateModel = translateModelEdit.text.toString().trim(),
                    )
                    WowtypePrefs.save(applicationContext, settings)
                }
                val resolved = TranslateEngine.resolve(settings, overrideTarget = "en")
                if (!resolved.isReady) {
                    translateTestStatusView.visibility = View.VISIBLE
                    translateTestStatusView.text = "测试失败：请先填写 Base URL 与模型名称"
                    return@makeActionRow
                }
                translateTestStatusView.visibility = View.VISIBLE
                translateTestStatusView.text = "正在测试 ${resolved.engineSummary}..."
                ioExecutor.execute {
                    val res = runCatching { TranslateEngine.translate(resolved, "你好，世界") }
                    runOnUiThread {
                        res.onSuccess { out ->
                            translateTestStatusView.text = "测试成功（${resolved.engineSummary}）：$out"
                        }.onFailure { err ->
                            translateTestStatusView.text = "测试失败：${err.message}"
                        }
                    }
                }
            }
        ))

        translateTestStatusView = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(wechatGreen)
            visibility = View.GONE
            setPadding((16 * dp).toInt(), 0, (16 * dp).toInt(), (10 * dp).toInt())
        }
        translateCard.addView(translateTestStatusView)
        content.addView(translateCard, cardParams(bottomMarginDp = 4))

        translateNoteView = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(textSecondary)
            setPadding((6 * dp).toInt(), (2 * dp).toInt(), (6 * dp).toInt(), (12 * dp).toInt())
        }
        content.addView(translateNoteView)
        refreshTranslateUi()

        // 6. 分组：词库与语言模型
        content.addView(makeSectionHeader("词库与语言模型"))
        val assetCard = makeCardContainer()

        assetSummaryView = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            setTextColor(textSecondary)
            setLineSpacing(4 * dp, 1f)
            setPadding((16 * dp).toInt(), (12 * dp).toInt(), (16 * dp).toInt(), (10 * dp).toInt())
        }
        assetCard.addView(assetSummaryView)
        assetCard.addView(makeDivider())

        assetCard.addView(makeActionRow(
            title = "万象词库包",
            subtitle = "从官方 GitHub Release 获取最新版",
            value = "下载切换",
            onClick = { startWanxiangDownload() }
        ))
        assetCard.addView(makeDivider())

        assetCard.addView(makeActionRow(
            title = "更新官方语言模型",
            subtitle = "已内置 words.lm 与 nnlm.bin，可按需重新拉取",
            value = "选择模型",
            onClick = {
                val items = arrayOf(
                    "词级语言模型 (words.lm, 36.7 MB)",
                    "整句增强神经模型 (nnlm.bin, 8.2 MB)"
                )
                AlertDialog.Builder(this)
                    .setTitle("下载官方语言模型")
                    .setItems(items) { _, which ->
                        if (which == 0) {
                            startAssetUrlDownload(
                                AssetDownloadManager.OFFICIAL_WORDS_LM_URL,
                                WowtypePrefs.FILE_WORD_LM
                            )
                        } else {
                            startAssetUrlDownload(
                                AssetDownloadManager.OFFICIAL_NNLM_URL,
                                WowtypePrefs.FILE_NNLM
                            )
                        }
                    }
                    .show()
            }
        ))
        assetCard.addView(makeDivider())

        // 可折叠：直链下载与本地导入
        val importDrawer = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            setPadding((16 * dp).toInt(), (8 * dp).toInt(), (16 * dp).toInt(), (12 * dp).toInt())
        }
        val assetUrlEdit = makeStyledEditText(
            hintText = "粘贴直链（支持 .tsv/.lm/.bin/.xz/.tar.gz/.gz/.zip）",
            initial = ""
        )
        val dlBtnRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        lateinit var targetBtn: TextView
        targetBtn = makePillButton("目标：$selectedDownloadTarget", primary = false) {
            selectedDownloadTarget = when (selectedDownloadTarget) {
                WowtypePrefs.FILE_LEXICON -> WowtypePrefs.FILE_WORD_LM
                WowtypePrefs.FILE_WORD_LM -> WowtypePrefs.FILE_NNLM
                else -> WowtypePrefs.FILE_LEXICON
            }
            targetBtn.text = "目标：$selectedDownloadTarget"
        }
        val startDlBtn = makePillButton("下载并应用", primary = true) {
            val url = assetUrlEdit.text.toString().trim()
            if (url.isEmpty()) {
                Toast.makeText(this@MainActivity, "请先粘贴下载地址", Toast.LENGTH_SHORT).show()
                return@makePillButton
            }
            startAssetUrlDownload(url, selectedDownloadTarget)
        }
        dlBtnRow.addView(targetBtn, LinearLayout.LayoutParams(0, (38 * dp).toInt(), 1f).apply { marginEnd = (8 * dp).toInt() })
        dlBtnRow.addView(startDlBtn, LinearLayout.LayoutParams(0, (38 * dp).toInt(), 1f))

        val localRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        localRow.addView(
            makePillButton("导入词库", primary = false) {
                pendingImportFileName = WowtypePrefs.FILE_LEXICON
                openDocumentLauncher.launch(arrayOf("*/*"))
            },
            LinearLayout.LayoutParams(0, (36 * dp).toInt(), 1f).apply { marginEnd = (6 * dp).toInt() }
        )
        localRow.addView(
            makePillButton("导入 words.lm", primary = false) {
                pendingImportFileName = WowtypePrefs.FILE_WORD_LM
                openDocumentLauncher.launch(arrayOf("*/*"))
            },
            LinearLayout.LayoutParams(0, (36 * dp).toInt(), 1f).apply { marginEnd = (6 * dp).toInt() }
        )
        localRow.addView(
            makePillButton("导入 nnlm", primary = false) {
                pendingImportFileName = WowtypePrefs.FILE_NNLM
                openDocumentLauncher.launch(arrayOf("*/*"))
            },
            LinearLayout.LayoutParams(0, (36 * dp).toInt(), 1f)
        )
        importDrawer.addView(assetUrlEdit, formFieldParams())
        importDrawer.addView(dlBtnRow, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
            topMargin = (8 * dp).toInt()
        })
        importDrawer.addView(localRow, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
            topMargin = (8 * dp).toInt()
        })

        lateinit var importToggleVal: TextView
        val (importRow, impVal) = makeActionRowWithValue(
            title = "自定义直链与本地导入",
            onClick = {
                val show = importDrawer.visibility != View.VISIBLE
                importDrawer.visibility = if (show) View.VISIBLE else View.GONE
                importToggleVal.text = if (show) "收起" else "展开"
            }
        )
        importToggleVal = impVal
        importToggleVal.text = "展开"
        assetCard.addView(importRow)
        assetCard.addView(importDrawer)
        assetCard.addView(makeDivider())

        assetCard.addView(TextView(this).apply {
            text = "恢复内置词库与模型"
            gravity = Gravity.CENTER
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            setTextColor(wechatRed)
            setPadding((16 * dp).toInt(), (13 * dp).toInt(), (16 * dp).toInt(), (13 * dp).toInt())
            background = rippleCardBg(0f)
            setOnClickListener {
                AlertDialog.Builder(this@MainActivity)
                    .setTitle("恢复内置词库与模型")
                    .setMessage("将清除自定义导入的词库与模型，并重新释放 APK 内置的雾凇词库、words.lm 与 nnlm.bin。")
                    .setNegativeButton("取消", null)
                    .setPositiveButton("恢复") { _, _ ->
                        ioExecutor.execute {
                            WowtypePrefs.resetCustomAssets(applicationContext)
                            runOnUiThread {
                                refreshStatus()
                                Toast.makeText(this@MainActivity, "已恢复内置词库、words.lm 与 nnlm.bin", Toast.LENGTH_SHORT).show()
                            }
                        }
                    }
                    .show()
            }
        })
        content.addView(assetCard, cardParams(bottomMarginDp = 12))

        // 7. 分组：跨端同步与高级服务
        content.addView(makeSectionHeader("跨端同步与高级服务"))
        val advCard = makeCardContainer()

        // WebDAV 可折叠区
        val webdavDrawer = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            setPadding((16 * dp).toInt(), (6 * dp).toInt(), (16 * dp).toInt(), (12 * dp).toInt())
        }
        val webdavUrlEdit = makeStyledEditText("WebDAV 目录地址（坚果云 / Nextcloud / AList）", settings.webdavUrl)
        val webdavUserEdit = makeStyledEditText("WebDAV 用户名 / 邮箱", settings.webdavUser)
        val webdavPassEdit = makeStyledEditText("WebDAV 应用专用密码", settings.webdavPass, isPassword = true)
        syncStatusView = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(textSecondary)
            setPadding(0, (6 * dp).toInt(), 0, (4 * dp).toInt())
        }
        val syncBtnRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        syncBtnRow.addView(
            makePillButton("保存并测试", primary = false) {
                settings = settings.copy(
                    webdavUrl = webdavUrlEdit.text.toString().trim(),
                    webdavUser = webdavUserEdit.text.toString().trim(),
                    webdavPass = webdavPassEdit.text.toString(),
                )
                WowtypePrefs.save(applicationContext, settings)
                ioExecutor.execute {
                    val res = WebDavSyncManager.testConnection(
                        settings.webdavUrl,
                        settings.webdavUser,
                        settings.webdavPass
                    )
                    runOnUiThread {
                        val msg = res.getOrElse { "测试失败：${it.message}" }
                        syncStatusView.text = "WebDAV 状态：$msg"
                        Toast.makeText(this@MainActivity, msg, Toast.LENGTH_LONG).show()
                    }
                }
            },
            LinearLayout.LayoutParams(0, (38 * dp).toInt(), 1f).apply { marginEnd = (8 * dp).toInt() }
        )
        syncBtnRow.addView(
            makePillButton("立即双向同步", primary = true) {
                if (busySyncing) return@makePillButton
                settings = settings.copy(
                    webdavUrl = webdavUrlEdit.text.toString().trim(),
                    webdavUser = webdavUserEdit.text.toString().trim(),
                    webdavPass = webdavPassEdit.text.toString(),
                )
                WowtypePrefs.save(applicationContext, settings)
                busySyncing = true
                syncStatusView.text = "正在与 WebDAV 双向合并同步..."
                ioExecutor.execute {
                    val res = WebDavSyncManager.syncNow(applicationContext)
                    runOnUiThread {
                        busySyncing = false
                        refreshStatus()
                        if (res.isSuccess) {
                            val r = res.getOrThrow()
                            Toast.makeText(
                                this@MainActivity,
                                "同步完成：用户词 ${r.userDictEntries} 条，历史 ${r.historyEntries} 条",
                                Toast.LENGTH_LONG
                            ).show()
                        } else {
                            val err = res.exceptionOrNull()?.message ?: "未知错误"
                            syncStatusView.text = "同步失败：$err"
                            Toast.makeText(this@MainActivity, "同步失败：$err", Toast.LENGTH_LONG).show()
                        }
                    }
                }
            },
            LinearLayout.LayoutParams(0, (38 * dp).toInt(), 1f)
        )
        webdavDrawer.addView(webdavUrlEdit, formFieldParams())
        webdavDrawer.addView(webdavUserEdit, formFieldParams())
        webdavDrawer.addView(webdavPassEdit, formFieldParams())
        webdavDrawer.addView(syncStatusView)
        webdavDrawer.addView(syncBtnRow, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
            topMargin = (4 * dp).toInt()
        })

        val (webdavRow, wdVal) = makeActionRowWithValue(
            title = "WebDAV 跨端词库同步",
            subtitle = "双向合并 user_dict 与输入历史",
            onClick = {
                webdavDrawer.visibility = if (webdavDrawer.visibility == View.VISIBLE) View.GONE else View.VISIBLE
            }
        )
        webdavValueView = wdVal
        advCard.addView(webdavRow)
        advCard.addView(webdavDrawer)
        advCard.addView(makeDivider())

        // AI 录音笔接口可折叠区
        val aiDrawer = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            setPadding((16 * dp).toInt(), (6 * dp).toInt(), (16 * dp).toInt(), (12 * dp).toInt())
        }
        val apiUrlEdit = makeStyledEditText("OpenAI 兼容 API Base URL（以 /v1 结尾）", settings.aiApiBaseUrl)
        val apiKeyEdit = makeStyledEditText("API Key（用于 AI 录音笔摘要）", settings.aiApiKey, isPassword = true)
        val apiModelEdit = makeStyledEditText("模型名称（默认 gpt-4o-mini / deepseek-chat）", settings.aiModel)
        aiDrawer.addView(apiUrlEdit, formFieldParams())
        aiDrawer.addView(apiKeyEdit, formFieldParams())
        aiDrawer.addView(apiModelEdit, formFieldParams())
        aiDrawer.addView(
            makePillButton("保存 AI 录音笔配置", primary = true) {
                settings = settings.copy(
                    aiApiBaseUrl = apiUrlEdit.text.toString().trim(),
                    aiApiKey = apiKeyEdit.text.toString().trim(),
                    aiModel = apiModelEdit.text.toString().trim().ifEmpty { "gpt-4o-mini" },
                )
                WowtypePrefs.save(applicationContext, settings)
                refreshStatus()
                Toast.makeText(this@MainActivity, "AI 录音笔配置已保存", Toast.LENGTH_SHORT).show()
            },
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, (38 * dp).toInt()).apply {
                topMargin = (8 * dp).toInt()
            }
        )

        val (aiRow, aiVal) = makeActionRowWithValue(
            title = "AI 录音笔大模型接口",
            subtitle = "用于录音纪要摘要与待办提炼（可选）",
            onClick = {
                aiDrawer.visibility = if (aiDrawer.visibility == View.VISIBLE) View.GONE else View.VISIBLE
            }
        )
        aiRecorderValueView = aiVal
        advCard.addView(aiRow)
        advCard.addView(aiDrawer)
        content.addView(advCard, cardParams(bottomMarginDp = 12))

        // 底部注脚状态
        footerStatusView = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(textSecondary)
            gravity = Gravity.CENTER_HORIZONTAL
            setLineSpacing(3 * dp, 1f)
            setPadding((8 * dp).toInt(), (4 * dp).toInt(), (8 * dp).toInt(), (12 * dp).toInt())
        }
        content.addView(footerStatusView)

        scrollView = ScrollView(this).apply {
            clipToPadding = false
            addView(content)
        }
        ViewCompat.setOnApplyWindowInsetsListener(scrollView) { v, insets ->
            val sys = insets.getInsets(WindowInsetsCompat.Type.navigationBars() or WindowInsetsCompat.Type.ime())
            v.setPadding(0, 0, 0, sys.bottom + (16 * dp).toInt())
            insets
        }

        root.addView(scrollView, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f))
        setContentView(root)
        refreshStatus()
        handleIntentExtras(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIntentExtras(intent)
    }

    override fun onResume() {
        super.onResume()
        refreshStatus()
    }

    override fun onDestroy() {
        super.onDestroy()
        ioExecutor.shutdownNow()
    }

    private fun handleIntentExtras(intent: Intent?) {
        if (intent?.getBooleanExtra("request_mic", false) == true) {
            micPermissionLauncher.launch(Manifest.permission.RECORD_AUDIO)
        }
        if (intent?.getBooleanExtra("scroll_to_ai", false) == true && ::scrollView.isInitialized && ::translateSectionHeader.isInitialized) {
            scrollView.post {
                scrollView.smoothScrollTo(0, translateSectionHeader.top)
                if (::translateUrlEdit.isInitialized && translateUrlEdit.visibility == View.VISIBLE) {
                    translateUrlEdit.requestFocus()
                }
            }
        }
    }

    private fun initThemeColors() {
        isDarkMode = WeTypeTheme.isDark(this)
        if (isDarkMode) {
            pageBg = Color.parseColor("#111111")
            cardBg = Color.parseColor("#1C1C1E")
            textPrimary = Color.parseColor("#E6E6E6")
            textSecondary = Color.parseColor("#8E8E93")
            chevronColor = Color.parseColor("#545458")
            dividerColor = Color.parseColor("#2C2C2E")
            inputBg = Color.parseColor("#262629")
            secondaryBtnBg = Color.parseColor("#2C2C2E")
            rippleColor = Color.parseColor("#22FFFFFF")
        } else {
            pageBg = Color.parseColor("#EDEDED")
            cardBg = Color.parseColor("#FFFFFF")
            textPrimary = Color.parseColor("#191919")
            textSecondary = Color.parseColor("#7F7F7F")
            chevronColor = Color.parseColor("#C7C7CC")
            dividerColor = Color.parseColor("#EAEAEA")
            inputBg = Color.parseColor("#F5F6F8")
            secondaryBtnBg = Color.parseColor("#F2F2F2")
            rippleColor = Color.parseColor("#14000000")
        }
    }

    private fun makeSectionHeader(title: String): TextView {
        val dp = resources.displayMetrics.density
        return TextView(this).apply {
            text = title
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
            setTextColor(textSecondary)
            setPadding((6 * dp).toInt(), (4 * dp).toInt(), (6 * dp).toInt(), (6 * dp).toInt())
        }
    }

    private fun makeCardContainer(): LinearLayout {
        return LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = roundedDrawable(cardBg, 12f)
            clipToOutline = true
        }
    }

    private fun cardParams(bottomMarginDp: Int): LinearLayout.LayoutParams {
        val dp = resources.displayMetrics.density
        return LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply {
            bottomMargin = (bottomMarginDp * dp).toInt()
        }
    }

    private fun formFieldParams(): LinearLayout.LayoutParams {
        val dp = resources.displayMetrics.density
        return LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply {
            topMargin = (6 * dp).toInt()
        }
    }

    private fun makeDivider(): View {
        val dp = resources.displayMetrics.density
        return View(this).apply {
            setBackgroundColor(dividerColor)
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 1).apply {
                marginStart = (16 * dp).toInt()
            }
        }
    }

    private fun makeChevron(): TextView {
        val dp = resources.displayMetrics.density
        return TextView(this).apply {
            text = "›"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 20f)
            setTextColor(chevronColor)
            setPadding((6 * dp).toInt(), 0, 0, (1 * dp).toInt())
        }
    }

    private fun makeActionRow(
        title: String,
        subtitle: String? = null,
        value: String = "",
        valueColor: Int = textSecondary,
        onClick: () -> Unit,
    ): LinearLayout {
        val (row, valView) = makeActionRowWithValue(title, subtitle, onClick = onClick)
        valView.text = value
        valView.setTextColor(valueColor)
        return row
    }

    private fun makeActionRowWithValue(
        title: String,
        subtitle: String? = null,
        horizontalPaddingDp: Int = 16,
        onClick: () -> Unit,
    ): Pair<LinearLayout, TextView> {
        val dp = resources.displayMetrics.density
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(
                (horizontalPaddingDp * dp).toInt(),
                (13 * dp).toInt(),
                (horizontalPaddingDp * dp).toInt(),
                (13 * dp).toInt()
            )
            background = rippleCardBg(0f)
            setOnClickListener { onClick() }
        }
        val left = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        left.addView(TextView(this).apply {
            text = title
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15.5f)
            setTextColor(textPrimary)
        })
        if (!subtitle.isNullOrBlank()) {
            left.addView(TextView(this).apply {
                text = subtitle
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                setTextColor(textSecondary)
                setPadding(0, (2 * dp).toInt(), 0, 0)
            })
        }
        val valueView = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
            setTextColor(textSecondary)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            setPadding((8 * dp).toInt(), 0, 0, 0)
        }
        row.addView(left, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        row.addView(valueView)
        row.addView(makeChevron())
        return row to valueView
    }

    private fun makeSwitchRow(
        title: String,
        subtitle: String? = null,
        checked: Boolean,
        onChanged: (Boolean) -> Unit,
    ): LinearLayout {
        val dp = resources.displayMetrics.density
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding((16 * dp).toInt(), (11 * dp).toInt(), (16 * dp).toInt(), (11 * dp).toInt())
        }
        val left = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        left.addView(TextView(this).apply {
            text = title
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15.5f)
            setTextColor(textPrimary)
        })
        if (!subtitle.isNullOrBlank()) {
            left.addView(TextView(this).apply {
                text = subtitle
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                setTextColor(textSecondary)
                setPadding(0, (2 * dp).toInt(), 0, 0)
            })
        }
        val sw = Switch(this).apply {
            isChecked = checked
            thumbTintList = ColorStateList.valueOf(Color.WHITE)
            trackTintList = ColorStateList(
                arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf()),
                intArrayOf(wechatGreen, if (isDarkMode) Color.parseColor("#3A3A3C") else Color.parseColor("#D9D9D9"))
            )
            setOnCheckedChangeListener { _, isChecked -> onChanged(isChecked) }
        }
        row.addView(left, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        row.addView(sw)
        return row
    }

    private fun makeStyledEditText(hintText: String, initial: String, isPassword: Boolean = false): EditText {
        val dp = resources.displayMetrics.density
        return EditText(this).apply {
            hint = hintText
            setHintTextColor(textSecondary)
            setTextColor(textPrimary)
            setText(initial)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            isSingleLine = true
            if (isPassword) {
                inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            }
            background = roundedDrawable(inputBg, 8f)
            setPadding((12 * dp).toInt(), (10 * dp).toInt(), (12 * dp).toInt(), (10 * dp).toInt())
        }
    }

    private fun makePillButton(label: String, primary: Boolean, onClick: () -> Unit): TextView {
        return TextView(this).apply {
            text = label
            gravity = Gravity.CENTER
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setTypeface(typeface, if (primary) Typeface.BOLD else Typeface.NORMAL)
            setTextColor(if (primary) Color.WHITE else textPrimary)
            background = RippleDrawable(
                ColorStateList.valueOf(rippleColor),
                roundedDrawable(if (primary) wechatGreen else secondaryBtnBg, 8f),
                null
            )
            setOnClickListener { onClick() }
        }
    }

    private fun roundedDrawable(color: Int, radiusDp: Float): GradientDrawable {
        val dp = resources.displayMetrics.density
        return GradientDrawable().apply {
            setColor(color)
            cornerRadius = radiusDp * dp
        }
    }

    private fun rippleCardBg(radiusDp: Float): RippleDrawable {
        return RippleDrawable(
            ColorStateList.valueOf(rippleColor),
            roundedDrawable(cardBg, radiusDp),
            null
        )
    }

    private fun formatHeightShort(mode: Int): String = when (mode) {
        0 -> "紧凑"
        2 -> "舒适"
        else -> "标准"
    }

    private fun formatHapticShort(strength: Int): String = when (strength) {
        0 -> "关闭"
        1 -> "轻柔"
        2 -> "标准"
        else -> "强劲"
    }

    private fun showDownloadProgress(visible: Boolean, percent: Int = 0, stage: String = "") {
        voiceProgressBox.visibility = if (visible) View.VISIBLE else View.GONE
        if (visible) {
            downloadProgressBar.progress = percent.coerceIn(0, 100)
            downloadStageView.text = "$stage ($percent%)"
        }
    }

    private fun startAssetUrlDownload(url: String, targetFileName: String) {
        if (busyDownloading) {
            Toast.makeText(this, "当前已有下载任务进行中", Toast.LENGTH_SHORT).show()
            return
        }
        busyDownloading = true
        showDownloadProgress(true, 0, "准备下载 $targetFileName...")
        ioExecutor.execute {
            val res = AssetDownloadManager.downloadAsset(applicationContext, url, targetFileName) { pct, stage ->
                runOnUiThread { showDownloadProgress(true, pct, stage) }
            }
            runOnUiThread {
                busyDownloading = false
                showDownloadProgress(false)
                refreshStatus()
                if (res.isSuccess) {
                    Toast.makeText(this, "$targetFileName 下载并应用成功！", Toast.LENGTH_LONG).show()
                } else {
                    Toast.makeText(this, "下载失败：${res.exceptionOrNull()?.message}", Toast.LENGTH_LONG).show()
                }
            }
        }
    }

    private fun startWanxiangDownload() {
        if (busyDownloading) {
            Toast.makeText(this, "当前已有下载任务进行中", Toast.LENGTH_SHORT).show()
            return
        }
        busyDownloading = true
        showDownloadProgress(true, 0, "正在查询官方最新万象词库包...")
        ioExecutor.execute {
            val res = AssetDownloadManager.downloadLatestWanxiangLexicon(applicationContext) { pct, stage ->
                runOnUiThread { showDownloadProgress(true, pct, stage) }
            }
            runOnUiThread {
                busyDownloading = false
                showDownloadProgress(false)
                refreshStatus()
                if (res.isSuccess) {
                    Toast.makeText(this, "万象词库下载并应用成功！", Toast.LENGTH_LONG).show()
                } else {
                    Toast.makeText(this, "下载失败：${res.exceptionOrNull()?.message}", Toast.LENGTH_LONG).show()
                }
            }
        }
    }

    private fun importSelectedAsset(uri: Uri, targetFileName: String) {
        Toast.makeText(this, "正在导入 $targetFileName...", Toast.LENGTH_SHORT).show()
        ioExecutor.execute {
            val result = WowtypePrefs.importAssetFile(applicationContext, uri, targetFileName)
            runOnUiThread {
                refreshStatus()
                if (result.isSuccess) {
                    Toast.makeText(this, "已导入 $targetFileName，输入法已自动重载", Toast.LENGTH_LONG).show()
                } else {
                    Toast.makeText(this, "导入失败：${result.exceptionOrNull()?.message}", Toast.LENGTH_LONG).show()
                }
            }
        }
    }

    private fun refreshStatus() {
        val abi = WowtypeBridge.abiVersion()
        val paths = WowtypePrefs.preparePaths(applicationContext)
        settings = WowtypePrefs.load(applicationContext)
        val micGranted = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.RECORD_AUDIO
        ) == PackageManager.PERMISSION_GRANTED
        val recCount = AiNoteStore.loadAll(applicationContext).size
        val wtReady = WtLocalModelManager.isReady(applicationContext)
        val wtBytes = WtLocalModelManager.installedSizeBytes(applicationContext)

        headerBadgeView.text = if (abi > 0) "核心已就绪" else "核心未加载"
        recorderCountValue.text = "${recCount} 条纪要"

        micValueView.text = if (micGranted) "已授权" else "去授权"
        micValueView.setTextColor(if (micGranted) wechatGreen else textSecondary)

        if (!busyDownloading) {
            voiceModelValueView.text = if (wtReady) "已就绪 ${formatBytes(wtBytes)}" else "未下载"
            voiceModelValueView.setTextColor(if (wtReady) wechatGreen else textSecondary)
        }

        val dotLex = if (paths.isCustomLexicon) "●" else "○"
        val dotLm = if (paths.lmFile != null) "●" else "○"
        val dotNnlm = if (paths.nnlmFile != null) "●" else "○"
        assetSummaryView.text = buildString {
            appendLine("$dotLex 词库 (lexicon.tsv)：${if (paths.isCustomLexicon) formatSize(paths.lexiconFile) else "演示词库"}")
            appendLine("$dotLm 词级模型 (words.lm)：${formatOptional(paths.lmFile)}")
            append("$dotNnlm 神经模型 (nnlm.bin)：${formatOptional(paths.nnlmFile)}")
        }

        webdavValueView.text = when {
            settings.webdavLastSync.isNotEmpty() -> "已同步"
            settings.webdavUrl.isNotBlank() -> "已配置"
            else -> "未配置"
        }
        webdavValueView.setTextColor(if (settings.webdavLastSync.isNotEmpty()) wechatGreen else textSecondary)

        syncStatusView.text = if (settings.webdavLastSync.isNotEmpty()) {
            "上次同步：${settings.webdavLastSync}"
        } else {
            "尚未同步（支持坚果云 / Nextcloud / AList 等标准 WebDAV）"
        }

        val hasAi = settings.aiApiBaseUrl.isNotBlank() && settings.aiApiKey.isNotBlank()
        aiRecorderValueView.text = if (hasAi) settings.aiModel else "未配置"
        aiRecorderValueView.setTextColor(if (hasAi) wechatGreen else textSecondary)

        val userDictText = paths.userDictFile.takeIf { it.exists() }?.let { formatSize(it) } ?: "暂无记录"
        val historyText = paths.historyFile.takeIf { it.exists() }?.let { formatSize(it) } ?: "暂无记录"
        footerStatusView.text = "WowType · 用户词 $userDictText · 历史 $historyText"
    }

    private fun handleVoiceModelButtonClick() {
        if (busyDownloading) return
        if (WtLocalModelManager.isReady(applicationContext)) {
            Toast.makeText(this, "正在预热验证 wtlocal 离线语音模型...", Toast.LENGTH_SHORT).show()
            ioExecutor.execute {
                val ok = WowtypeBridge.warmupVoiceModel(WtLocalModelManager.modelDir(applicationContext).absolutePath)
                runOnUiThread {
                    Toast.makeText(
                        this,
                        if (ok) "wtlocal 离线语音引擎验证通过" else "验证失败：${WowtypeBridge.lastError()}",
                        Toast.LENGTH_LONG
                    ).show()
                }
            }
            return
        }
        busyDownloading = true
        voiceModelValueView.text = "下载中..."
        showDownloadProgress(true, 0, "正在连接离线语音模型 CDN...")
        ioExecutor.execute {
            val res = WtLocalModelManager.downloadAndInstall(applicationContext) { pct, stage ->
                runOnUiThread {
                    voiceModelValueView.text = "$pct%"
                    showDownloadProgress(true, pct, stage)
                }
            }
            runOnUiThread {
                busyDownloading = false
                showDownloadProgress(false)
                refreshStatus()
                if (res.isSuccess) {
                    Toast.makeText(this, "wtlocal 离线语音模型下载并验证完成！", Toast.LENGTH_LONG).show()
                } else {
                    Toast.makeText(this, "下载失败：${res.exceptionOrNull()?.message}", Toast.LENGTH_LONG).show()
                }
            }
        }
    }

    private fun formatBytes(bytes: Long): String {
        return when {
            bytes >= 1024L * 1024L -> String.format("%.1f MB", bytes / (1024.0 * 1024.0))
            bytes >= 1024L -> String.format("%.1f KB", bytes / 1024.0)
            else -> "$bytes B"
        }
    }

    private fun formatSize(file: File): String = formatBytes(file.length())

    private fun formatOptional(file: File?): String = if (file != null && file.exists()) formatSize(file) else "未安装"
}
