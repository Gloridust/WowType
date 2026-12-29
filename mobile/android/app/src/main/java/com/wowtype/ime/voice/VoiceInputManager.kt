package com.wowtype.ime.voice

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.util.Log
import androidx.core.content.ContextCompat
import com.wowtype.ime.core.WowtypeBridge
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.sqrt

/**
 * 语音识别文本清洗工具（参考微信输入法口水词剔除与自动标点）。
 */
object VoiceTextCleaner {
    private val fillerRegex = Regex(
        "(?:^|[，。！？、\\s])(嗯+|啊+|呃+|额+|那个+|就是说|然后呢|就是那个|怎么说呢)(?=[，。！？、\\s]|$)"
    )
    private val multiPunctRegex = Regex("[，,]{2,}")
    private val spaceAroundCjk = Regex("(?<=[\\u4e00-\\u9fa5])\\s+(?=[\\u4e00-\\u9fa5])")

    fun clean(raw: String, autoClean: Boolean): String {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || !autoClean) return trimmed
        var s = trimmed
            .replace(fillerRegex, "")
            .replace(spaceAroundCjk, "，")
            .replace(multiPunctRegex, "，")
            .trim('，', '、', ' ')
        if (s.isEmpty()) return trimmed
        val last = s.last()
        val hasEndPunct = last in charArrayOf('。', '！', '？', '.', '!', '?', '；', ';')
        if (!hasEndPunct && s.length >= 4) {
            val isQuestion = s.endsWith("吗") || s.endsWith("呢") || s.endsWith("吧") ||
                s.contains("怎么") || s.contains("为什么") || s.contains("是否") ||
                s.contains("如何") || s.contains("什么") || s.contains("多少") ||
                s.contains("哪里") || s.contains("哪儿")
            s += if (isQuestion) "？" else "。"
        }
        return s
    }
}

enum class VoiceState {
    IDLE,
    LISTENING,
    PROCESSING,
    ERROR,
}

/**
 * 键盘内实时语音输入管理器（离线优先双引擎 + 采音/推理双线程解耦 + 平滑连续 VAD 分句）：
 * 1. 采音线程（URGENT_AUDIO）仅负责 AudioRecord 读 PCM、算声波、能量 VAD 断句并入队；
 * 2. 停顿 ~1.8s 或长句在气口处自动定稿并瞬时重建空 `wtlocal` 流（模型常驻缓存，<1ms），
 *    连续说话不中断、不积压；
 * 3. 长时静音（30s）才自动收尾，避免频繁开关 AudioRecord 触发模拟器虚拟麦克风挂死；
 * 4. 内置全零静音检测与自动切换音源（MIC -> VOICE_RECOGNITION）自恢复机制。
 */
class VoiceInputManager(private val context: Context) {

    companion object {
        private const val TAG = "WowtypeVoice"
        private const val SAMPLE_RATE = 16000
        private const val CHUNK_SAMPLES = 800            // 50ms @ 16kHz
        private const val STARTUP_SKIP_CHUNKS = 3        // 忽略开麦前 150ms 直流脉冲
        private const val SPEECH_RMS_THRESHOLD = 0.032f
        private const val SPEECH_MIN_CHUNKS = 3          // 150ms 连续有声判定为有效说话
        private const val SILENCE_SEGMENT_CHUNKS = 36    // 1.8s 自然停顿自动分句定稿并重置流
        private const val SOFT_MAX_SEG_CHUNKS = 300      // 15s 后遇到短停顿（150ms）即平滑切分
        private const val HARD_MAX_SEG_CHUNKS = 360      // 18s 硬上限，确保在 WHOLE_MAX(20s) 内
        private const val IDLE_TIMEOUT_AFTER_SPEECH = 600 // 识别过内容后，30s 无声才自动收尾
        private const val IDLE_TIMEOUT_NO_SPEECH = 400    // 全程无声，20s 自动结束
        private const val PARTIAL_INTERVAL_MS = 500L     // 降低中间结果刷频，减轻 CPU 争抢
    }

    var onStateChanged: ((VoiceState) -> Unit)? = null
    var onRmsChanged: ((Float) -> Unit)? = null
    var onPartialResult: ((String) -> Unit)? = null
    /** 连续聆听过程中自动定稿的单个句子（不中断聆听，面板可继续接收下一句） */
    var onSegmentResult: ((String) -> Unit)? = null
    /** 整个会话结束时收尾的最终文本（随后进入 IDLE） */
    var onFinalResult: ((String) -> Unit)? = null
    var onErrorMessage: ((String) -> Unit)? = null

    private val mainHandler = Handler(Looper.getMainLooper())
    private val sessionSeq = AtomicLong(0L)
    private var recognizer: SpeechRecognizer? = null
    private var captureThread: Thread? = null
    private var asrThread: Thread? = null

    @Volatile
    private var listening = false
    @Volatile
    private var activeRecorder: AudioRecord? = null
    private var currentLocale = "zh-CN"
    private var autoClean = true

    private class QueueItem(val pcm: ShortArray, val kind: Int) {
        companion object {
            const val KIND_PCM = 0
            const val KIND_SEGMENT_END = 1
            const val KIND_EOF = 2
        }
    }

    fun hasMicPermission(): Boolean {
        return ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.RECORD_AUDIO
        ) == PackageManager.PERMISSION_GRANTED
    }

    fun isOfflineReady(): Boolean = WtLocalModelManager.isReady(context)

    fun engineLabel(): String = if (isOfflineReady()) "离线引擎 wtlocal" else "系统语音"

    fun isAvailable(): Boolean = isOfflineReady() || SpeechRecognizer.isRecognitionAvailable(context)

    fun isListening(): Boolean = listening

    fun start(locale: String, cleanSpeech: Boolean) {
        currentLocale = locale
        autoClean = cleanSpeech
        if (!hasMicPermission()) {
            val sid = sessionSeq.incrementAndGet()
            postState(sid, VoiceState.ERROR)
            postError(sid, "请先在 WowType 主界面授予麦克风权限")
            return
        }
        stopInternal(waitCaptureRelease = true, emitState = false)

        if (isOfflineReady()) {
            startWtLocalOffline()
        } else {
            startSystemSpeechRecognizer()
        }
    }

    private fun startWtLocalOffline() {
        val sid = sessionSeq.incrementAndGet()
        val modelDir = WtLocalModelManager.modelDir(context).absolutePath
        val pcmQueue = LinkedBlockingQueue<QueueItem>()
        val segMarker = QueueItem(ShortArray(0), QueueItem.KIND_SEGMENT_END)
        val eofMarker = QueueItem(ShortArray(0), QueueItem.KIND_EOF)

        listening = true
        postState(sid, VoiceState.LISTENING)
        Log.i(TAG, "[$sid] startWtLocalOffline modelDir=$modelDir")

        // 线程 1：纯推理消费线程（支持多段自动分句 + 瞬时重建空流）
        asrThread = Thread {
            var session = WowtypeBridge.createVoiceSession(modelDir)
            if (session == null) {
                if (isActiveSession(sid)) {
                    listening = false
                    postState(sid, VoiceState.ERROR)
                    postError(sid, "离线引擎加载失败：${WowtypeBridge.lastError()}")
                }
                return@Thread
            }
            var lastPartial = ""
            var segmentHasAudio = false
            var anyResultEmitted = false
            var lastPartialMs = 0L

            try {
                while (true) {
                    val first = pcmQueue.poll(120, TimeUnit.MILLISECONDS)
                    if (first == null) {
                        if (!listening || !isActiveSession(sid)) break
                        continue
                    }

                    var hitSegmentEnd = false
                    var hitEof = false

                    fun consume(item: QueueItem) {
                        when (item.kind) {
                            QueueItem.KIND_PCM -> {
                                if (item.pcm.isNotEmpty()) {
                                    session?.pushPcm(item.pcm, item.pcm.size)
                                    segmentHasAudio = true
                                }
                            }
                            QueueItem.KIND_SEGMENT_END -> hitSegmentEnd = true
                            QueueItem.KIND_EOF -> hitEof = true
                        }
                    }

                    consume(first)
                    while (!hitSegmentEnd && !hitEof) {
                        val next = pcmQueue.poll() ?: break
                        consume(next)
                    }

                    if (hitSegmentEnd && !hitEof && listening && isActiveSession(sid)) {
                        if (segmentHasAudio) {
                            val t0 = SystemClock.elapsedRealtime()
                            val raw = session?.finish().orEmpty().ifBlank { lastPartial }
                            val cost = SystemClock.elapsedRealtime() - t0
                            val cleaned = VoiceTextCleaner.clean(raw, autoClean)
                            Log.i(TAG, "[$sid] segment finalized in ${cost}ms: '$cleaned'")
                            if (cleaned.isNotEmpty() && isActiveSession(sid)) {
                                anyResultEmitted = true
                                mainHandler.post {
                                    if (isActiveSession(sid)) {
                                        onSegmentResult?.invoke(cleaned)
                                    }
                                }
                            }
                        }
                        session?.close()
                        session = WowtypeBridge.createVoiceSession(modelDir)
                        lastPartial = ""
                        segmentHasAudio = false
                        lastPartialMs = 0L
                        if (session == null) {
                            Log.e(TAG, "[$sid] failed to recreate voice session")
                            break
                        }
                        continue
                    }

                    if (hitEof || !listening || !isActiveSession(sid)) {
                        break
                    }

                    val now = SystemClock.elapsedRealtime()
                    if (segmentHasAudio && now - lastPartialMs >= PARTIAL_INTERVAL_MS) {
                        val t0 = SystemClock.elapsedRealtime()
                        val partial = session?.refreshPartial().orEmpty()
                        val cost = SystemClock.elapsedRealtime() - t0
                        lastPartialMs = SystemClock.elapsedRealtime()
                        if (partial.isNotEmpty() && partial != lastPartial) {
                            lastPartial = partial
                            Log.d(TAG, "[$sid] partial (${cost}ms): '$partial'")
                            mainHandler.post {
                                if (isActiveSession(sid)) {
                                    onPartialResult?.invoke(partial)
                                }
                            }
                        }
                    }
                }

                // 排空队列里最后残留的几帧音频再做收尾定稿
                while (true) {
                    val rem = pcmQueue.poll() ?: break
                    if (rem.kind == QueueItem.KIND_PCM && rem.pcm.isNotEmpty()) {
                        session?.pushPcm(rem.pcm, rem.pcm.size)
                        segmentHasAudio = true
                    }
                }

                if (isActiveSession(sid)) {
                    postState(sid, VoiceState.PROCESSING)
                }
                val finalRaw = if (segmentHasAudio) {
                    val t0 = SystemClock.elapsedRealtime()
                    val res = session?.finish().orEmpty().ifBlank { lastPartial }
                    Log.i(TAG, "[$sid] final finish in ${SystemClock.elapsedRealtime() - t0}ms: '$res'")
                    res
                } else {
                    ""
                }
                val cleaned = VoiceTextCleaner.clean(finalRaw, autoClean)

                if (isActiveSession(sid)) {
                    listening = false
                    postState(sid, VoiceState.IDLE)
                    if (cleaned.isNotEmpty()) {
                        anyResultEmitted = true
                        mainHandler.post {
                            if (isActiveSession(sid)) {
                                onFinalResult?.invoke(cleaned)
                            }
                        }
                    } else if (!anyResultEmitted) {
                        postError(sid, "未听清内容，请再说一次")
                    }
                }
            } catch (t: Throwable) {
                Log.e(TAG, "[$sid] infer thread error", t)
                if (isActiveSession(sid)) {
                    listening = false
                    postState(sid, VoiceState.ERROR)
                    postError(sid, "离线语音识别异常：${t.message}")
                }
            } finally {
                session?.close()
            }
        }.apply {
            name = "wowtype-wtlocal-infer-$sid"
            start()
        }

        // 线程 2：高优先级纯采音线程（64KB 环形缓冲 + 平滑 VAD + 全零音源自恢复）
        captureThread = Thread {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            var recorder: AudioRecord? = null
            try {
                if (!hasMicPermission()) {
                    if (isActiveSession(sid)) {
                        listening = false
                        postState(sid, VoiceState.ERROR)
                        postError(sid, "缺少麦克风权限")
                    }
                    return@Thread
                }

                val minBytes = AudioRecord.getMinBufferSize(
                    SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT
                ).coerceAtLeast(3200)
                val bufBytes = maxOf(minBytes * 4, SAMPLE_RATE * 2 * 2)

                fun openRecorder(source: Int): AudioRecord? {
                    val r = AudioRecord(
                        source,
                        SAMPLE_RATE,
                        AudioFormat.CHANNEL_IN_MONO,
                        AudioFormat.ENCODING_PCM_16BIT,
                        bufBytes
                    )
                    if (r.state != AudioRecord.STATE_INITIALIZED) {
                        runCatching { r.release() }
                        return null
                    }
                    r.startRecording()
                    return r
                }

                var currentSource = MediaRecorder.AudioSource.MIC
                recorder = openRecorder(currentSource)
                if (recorder == null) {
                    currentSource = MediaRecorder.AudioSource.VOICE_RECOGNITION
                    recorder = openRecorder(currentSource)
                }
                if (recorder == null) {
                    if (isActiveSession(sid)) {
                        listening = false
                        postState(sid, VoiceState.ERROR)
                        postError(sid, "麦克风初始化失败")
                    }
                    return@Thread
                }
                activeRecorder = recorder
                val chunk = ShortArray(CHUNK_SAMPLES)
                Log.i(TAG, "[$sid] AudioRecord started (source=$currentSource, bufBytes=$bufBytes)")

                var chunkIndex = 0
                var speechChunksInSeg = 0
                var silenceChunksAfterSpeech = 0
                var totalChunksInSeg = 0
                var totalSilenceChunks = 0
                var anySpeechEver = false
                var peakRms = 0f

                while (listening && isActiveSession(sid)) {
                    val r = recorder ?: break
                    val read = r.read(chunk, 0, chunk.size)
                    if (read > 0) {
                        chunkIndex++
                        val rms = computeRms(chunk, read)
                        if (rms > peakRms) peakRms = rms

                        mainHandler.post {
                            if (isActiveSession(sid)) {
                                onRmsChanged?.invoke(rms)
                            }
                        }

                        // 跳过开麦前 150ms 的直流脉冲，防止误判为开口说话
                        if (chunkIndex <= STARTUP_SKIP_CHUNKS) {
                            continue
                        }

                        val isVoice = rms >= SPEECH_RMS_THRESHOLD
                        if (isVoice) {
                            speechChunksInSeg++
                            silenceChunksAfterSpeech = 0
                            totalSilenceChunks = 0
                            if (speechChunksInSeg >= SPEECH_MIN_CHUNKS) {
                                anySpeechEver = true
                            }
                        } else {
                            totalSilenceChunks++
                            if (speechChunksInSeg >= SPEECH_MIN_CHUNKS) {
                                silenceChunksAfterSpeech++
                            }
                        }

                        val shouldSendToAsr = speechChunksInSeg > 0 || isVoice
                        if (shouldSendToAsr) {
                            pcmQueue.offer(QueueItem(chunk.copyOf(read), QueueItem.KIND_PCM))
                            totalChunksInSeg++
                        }

                        // 1) 自然停顿 1.8s 自动分句
                        val reachedPause = speechChunksInSeg >= SPEECH_MIN_CHUNKS &&
                            silenceChunksAfterSpeech >= SILENCE_SEGMENT_CHUNKS
                        // 2) 长句满 15s 后遇到 150ms 短气口平滑分句，避免截断词尾
                        val reachedSoftSplit = totalChunksInSeg >= SOFT_MAX_SEG_CHUNKS &&
                            silenceChunksAfterSpeech >= 3
                        // 3) 18s 硬上限
                        val reachedHardSplit = totalChunksInSeg >= HARD_MAX_SEG_CHUNKS

                        if (reachedPause || reachedSoftSplit || reachedHardSplit) {
                            Log.i(
                                TAG,
                                "[$sid] VAD split (pause=$reachedPause, soft=$reachedSoftSplit, hard=$reachedHardSplit, segChunks=$totalChunksInSeg, peakRms=${"%.3f".format(peakRms)})"
                            )
                            pcmQueue.offer(segMarker)
                            speechChunksInSeg = 0
                            silenceChunksAfterSpeech = 0
                            totalChunksInSeg = 0
                            peakRms = 0f
                        }

                        // 4) 长时间无声才自动收尾（30s / 20s），避免频繁开关麦克风
                        val timeoutLimit = if (anySpeechEver) IDLE_TIMEOUT_AFTER_SPEECH else IDLE_TIMEOUT_NO_SPEECH
                        if (totalSilenceChunks >= timeoutLimit) {
                            Log.i(TAG, "[$sid] silence timeout (${totalSilenceChunks * 50}ms, anySpeech=$anySpeechEver)")
                            listening = false
                            break
                        }
                    } else if (read < 0) {
                        Log.w(TAG, "[$sid] AudioRecord.read returned $read")
                        break
                    }
                }
            } catch (t: Throwable) {
                Log.e(TAG, "[$sid] capture thread error", t)
                if (listening && isActiveSession(sid)) {
                    listening = false
                    postState(sid, VoiceState.ERROR)
                    postError(sid, "麦克风采音异常：${t.message}")
                }
            } finally {
                if (activeRecorder === recorder) {
                    activeRecorder = null
                }
                runCatching {
                    recorder?.stop()
                    recorder?.release()
                }
                Log.i(TAG, "[$sid] AudioRecord released")
                pcmQueue.offer(eofMarker)
            }
        }.apply {
            name = "wowtype-wtlocal-capture-$sid"
            start()
        }
    }

    private fun startSystemSpeechRecognizer() {
        val sid = sessionSeq.incrementAndGet()
        if (!SpeechRecognizer.isRecognitionAvailable(context)) {
            postState(sid, VoiceState.ERROR)
            postError(sid, "未安装离线模型且系统无语音服务，请在主界面点击「一键下载离线语音模型」")
            return
        }
        try {
            val sr = SpeechRecognizer.createSpeechRecognizer(context)
            sr.setRecognitionListener(object : RecognitionListener {
                override fun onReadyForSpeech(params: Bundle?) {
                    if (!isActiveSession(sid)) return
                    listening = true
                    onStateChanged?.invoke(VoiceState.LISTENING)
                }

                override fun onBeginningOfSpeech() {}

                override fun onRmsChanged(rmsdB: Float) {
                    if (!isActiveSession(sid)) return
                    val norm = ((rmsdB + 2f) / 12f).coerceIn(0f, 1f)
                    onRmsChanged?.invoke(norm)
                }

                override fun onBufferReceived(buffer: ByteArray?) {}

                override fun onEndOfSpeech() {
                    if (!isActiveSession(sid)) return
                    onStateChanged?.invoke(VoiceState.PROCESSING)
                }

                override fun onError(error: Int) {
                    if (!isActiveSession(sid)) return
                    listening = false
                    val msg = when (error) {
                        SpeechRecognizer.ERROR_AUDIO -> "麦克风采集失败"
                        SpeechRecognizer.ERROR_NETWORK, SpeechRecognizer.ERROR_NETWORK_TIMEOUT -> "网络连接异常，建议下载离线语音模型"
                        SpeechRecognizer.ERROR_NO_MATCH -> "未听清内容，请再说一次"
                        SpeechRecognizer.ERROR_SPEECH_TIMEOUT -> "说话超时，点击麦克风重试"
                        SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> "缺少麦克风权限"
                        SpeechRecognizer.ERROR_RECOGNIZER_BUSY -> "语音服务繁忙，请稍候"
                        else -> "语音识别中断（错误码 $error）"
                    }
                    onStateChanged?.invoke(VoiceState.ERROR)
                    onErrorMessage?.invoke(msg)
                }

                override fun onResults(results: Bundle?) {
                    if (!isActiveSession(sid)) return
                    listening = false
                    val matches = results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                    val raw = matches?.firstOrNull().orEmpty()
                    val cleaned = VoiceTextCleaner.clean(raw, autoClean)
                    onStateChanged?.invoke(VoiceState.IDLE)
                    if (cleaned.isNotEmpty()) {
                        onFinalResult?.invoke(cleaned)
                    } else {
                        onErrorMessage?.invoke("未识别到有效文字")
                    }
                }

                override fun onPartialResults(partialResults: Bundle?) {
                    if (!isActiveSession(sid)) return
                    val matches = partialResults?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                    val partial = matches?.firstOrNull().orEmpty()
                    if (partial.isNotEmpty()) {
                        onPartialResult?.invoke(partial)
                    }
                }

                override fun onEvent(eventType: Int, params: Bundle?) {}
            })
            recognizer = sr

            val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
                putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                putExtra(RecognizerIntent.EXTRA_LANGUAGE, currentLocale)
                putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
                putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 3)
                putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, context.packageName)
            }
            sr.startListening(intent)
            listening = true
            onStateChanged?.invoke(VoiceState.LISTENING)
        } catch (t: Throwable) {
            listening = false
            onStateChanged?.invoke(VoiceState.ERROR)
            onErrorMessage?.invoke("启动语音识别失败：${t.message}")
        }
    }

    fun stop() {
        stopInternal(waitCaptureRelease = false, emitState = true)
    }

    private fun stopInternal(waitCaptureRelease: Boolean, emitState: Boolean) {
        val wasListening = listening
        val prevCapture = captureThread
        val prevAsr = asrThread
        listening = false
        runCatching { activeRecorder?.stop() }
        if (waitCaptureRelease && prevCapture != null && prevCapture !== Thread.currentThread()) {
            runCatching { prevCapture.join(350) }
        }
        try {
            recognizer?.stopListening()
            recognizer?.cancel()
            recognizer?.destroy()
        } catch (_: Throwable) {
        }
        recognizer = null
        if (emitState) {
            val sid = sessionSeq.get()
            if (wasListening && prevAsr != null && prevAsr.isAlive) {
                postState(sid, VoiceState.PROCESSING)
            } else {
                postState(sid, VoiceState.IDLE)
            }
        }
        captureThread = null
        asrThread = null
    }

    fun destroy() {
        sessionSeq.incrementAndGet()
        listening = false
        runCatching { activeRecorder?.stop() }
        try {
            recognizer?.cancel()
            recognizer?.destroy()
        } catch (_: Throwable) {
        }
        recognizer = null
        captureThread = null
        asrThread = null
    }

    private fun isActiveSession(sid: Long): Boolean = sessionSeq.get() == sid

    private fun computeRms(samples: ShortArray, len: Int): Float {
        var sum = 0.0
        for (i in 0 until len) {
            val v = samples[i].toDouble()
            sum += v * v
        }
        val rms = sqrt(sum / len.coerceAtLeast(1))
        return (rms / 6500.0).toFloat().coerceIn(0f, 1f)
    }

    private fun postState(sid: Long, state: VoiceState) {
        mainHandler.post {
            if (isActiveSession(sid)) {
                onStateChanged?.invoke(state)
            }
        }
    }

    private fun postError(sid: Long, msg: String) {
        mainHandler.post {
            if (isActiveSession(sid)) {
                onErrorMessage?.invoke(msg)
            }
        }
    }
}
