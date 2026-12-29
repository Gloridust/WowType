package com.wowtype.ime.voice

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import android.speech.SpeechRecognizer
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import com.wowtype.ime.core.WowtypeBridge
import com.wowtype.ime.core.WowtypePrefs
import com.wowtype.ime.core.WtLocalAsrSession
import com.wowtype.ime.ui.AiRecorderActivity
import java.io.File
import java.io.RandomAccessFile
import java.util.Locale
import java.util.concurrent.CopyOnWriteArraySet
import kotlin.math.sqrt

data class RecorderSnapshot(
    val isRecording: Boolean = false,
    val noteId: String = "",
    val elapsedSec: Int = 0,
    val amplitude: Float = 0f,
    val transcript: String = "",
    val partialText: String = "",
    val statusHint: String = "点击下方按钮开始录音，支持熄屏与切出后台持续转写",
    val lastFinishedNoteId: String? = null,
)

object RecorderSessionBus {
    @Volatile
    var snapshot: RecorderSnapshot = RecorderSnapshot()
        private set

    private val listeners = CopyOnWriteArraySet<(RecorderSnapshot) -> Unit>()
    private val mainHandler = Handler(Looper.getMainLooper())

    fun addListener(listener: (RecorderSnapshot) -> Unit) {
        listeners.add(listener)
        listener(snapshot)
    }

    fun removeListener(listener: (RecorderSnapshot) -> Unit) {
        listeners.remove(listener)
    }

    fun update(transform: (RecorderSnapshot) -> RecorderSnapshot) {
        val next = transform(snapshot)
        snapshot = next
        mainHandler.post {
            for (l in listeners) l(next)
        }
    }
}

/**
 * AI 录音笔前台服务（支持后台/熄屏持续录制 16kHz WAV + 离线 wtlocal 流式分段转写）：
 * - 已安装 wtlocal 离线模型时：从同一条 AudioRecord 16kHz PCM 流直喂纯 Rust INT8 引擎，
 *   按静音停顿或 15 秒窗口自动切段出带时间戳逐字稿，100% 离线零提示音零网络依赖；
 * - 未安装离线模型时：自动回退系统 SpeechRecognizer 循环转写。
 */
class AiRecorderService : Service() {

    companion object {
        const val ACTION_START = "com.wowtype.ime.action.AI_REC_START"
        const val ACTION_STOP = "com.wowtype.ime.action.AI_REC_STOP"
        private const val CHANNEL_ID = "wowtype_ai_recorder"
        private const val NOTIF_ID = 4108
        private const val SAMPLE_RATE = 16000

        fun startRecording(context: Context) {
            val intent = Intent(context, AiRecorderService::class.java).setAction(ACTION_START)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }

        fun stopRecording(context: Context) {
            val intent = Intent(context, AiRecorderService::class.java).setAction(ACTION_STOP)
            context.startService(intent)
        }
    }

    private val mainHandler = Handler(Looper.getMainLooper())
    private var recordingThread: Thread? = null
    private var voiceManager: VoiceInputManager? = null

    @Volatile
    private var running = false
    private var startElapsedMs = 0L
    private var currentNoteId = ""
    private var currentCreatedAt = 0L
    private var currentAudioFile: File? = null
    private val transcriptLines = StringBuilder()

    private val ticker = object : Runnable {
        override fun run() {
            if (!running) return
            val sec = ((SystemClock.elapsedRealtime() - startElapsedMs) / 1000L).toInt().coerceAtLeast(0)
            RecorderSessionBus.update { it.copy(elapsedSec = sec) }
            updateNotification(sec)
            mainHandler.postDelayed(this, 1000L)
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_START -> beginSession()
            ACTION_STOP -> finishSession()
        }
        return START_NOT_STICKY
    }

    private fun beginSession() {
        if (running) return
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            RecorderSessionBus.update {
                it.copy(isRecording = false, statusHint = "未获得麦克风权限，无法启动录音")
            }
            stopSelf()
            return
        }

        ensureChannel()
        val notif = buildNotification(0)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
        } else {
            startForeground(NOTIF_ID, notif)
        }

        currentCreatedAt = System.currentTimeMillis()
        currentNoteId = "rec_$currentCreatedAt"
        startElapsedMs = SystemClock.elapsedRealtime()
        transcriptLines.setLength(0)
        val dir = AiNoteStore.noteDir(applicationContext, currentNoteId)
        currentAudioFile = File(dir, "audio.wav")
        running = true

        val offlineReady = WtLocalModelManager.isReady(applicationContext)
        RecorderSessionBus.update {
            RecorderSnapshot(
                isRecording = true,
                noteId = currentNoteId,
                elapsedSec = 0,
                amplitude = 0f,
                transcript = "",
                partialText = "",
                statusHint = if (offlineReady) {
                    "离线 wtlocal 引擎实时转写中（切出页面或熄屏不中断）..."
                } else {
                    "正在录音与实时转写（建议下载 wtlocal 离线模型获得更稳定体验）..."
                },
                lastFinishedNoteId = it.lastFinishedNoteId,
            )
        }

        mainHandler.post(ticker)
        startWavCaptureAndOfflineAsr(currentAudioFile!!, offlineReady)
        if (!offlineReady) {
            startContinuousSpeechLoop()
        }
    }

    private fun startWavCaptureAndOfflineAsr(wavFile: File, useWtLocal: Boolean) {
        val minBytes = AudioRecord.getMinBufferSize(
            SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT
        ).coerceAtLeast(3200)
        val modelDir = WtLocalModelManager.modelDir(applicationContext).absolutePath
        val autoClean = WowtypePrefs.load(applicationContext).voiceAutoClean

        recordingThread = Thread {
            var recorder: AudioRecord? = null
            var asr: WtLocalAsrSession? = if (useWtLocal) WowtypeBridge.createVoiceSession(modelDir) else null
            try {
                if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                    return@Thread
                }
                val bufBytes = maxOf(minBytes * 4, SAMPLE_RATE * 2 * 2)
                recorder = AudioRecord(
                    MediaRecorder.AudioSource.MIC,
                    SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    bufBytes
                )
                if (recorder.state != AudioRecord.STATE_INITIALIZED) {
                    return@Thread
                }
                val raf = RandomAccessFile(wavFile, "rw")
                raf.setLength(0L)
                raf.write(ByteArray(44))

                val shorts = ShortArray(1600) // 100ms @ 16kHz
                val bytes = ByteArray(shorts.size * 2)
                var totalBytes = 0L
                var segSamples = 0
                var silenceChunks = 0
                var segHasSpeech = false
                var segStartSec = 0
                var lastPartial = ""

                recorder.startRecording()

                while (running) {
                    val read = recorder.read(shorts, 0, shorts.size)
                    if (read <= 0) continue

                    // 写入 16-bit LE PCM 到 WAV
                    for (i in 0 until read) {
                        val s = shorts[i].toInt()
                        bytes[i * 2] = (s and 0xFF).toByte()
                        bytes[i * 2 + 1] = ((s shr 8) and 0xFF).toByte()
                    }
                    raf.write(bytes, 0, read * 2)
                    totalBytes += read * 2L

                    val amp = computeAmplitudeShorts(shorts, read)
                    RecorderSessionBus.update { s ->
                        if (s.isRecording) s.copy(amplitude = amp) else s
                    }

                    val curAsr = asr
                    if (curAsr != null) {
                        if (amp > 0.045f) {
                            if (!segHasSpeech) {
                                segStartSec = ((SystemClock.elapsedRealtime() - startElapsedMs) / 1000L).toInt().coerceAtLeast(0)
                            }
                            segHasSpeech = true
                            silenceChunks = 0
                        } else if (segHasSpeech) {
                            silenceChunks++
                        }

                        val partial = curAsr.feedPcm(shorts, read)
                        segSamples += read
                        if (partial.isNotEmpty() && partial != lastPartial) {
                            lastPartial = partial
                            RecorderSessionBus.update { it.copy(partialText = partial) }
                        }

                        // 静音 >= 1.2s 或单段满 15s 自动定稿切段
                        val shouldCut = segHasSpeech && (
                            (silenceChunks >= 12 && segSamples >= SAMPLE_RATE * 2) ||
                                segSamples >= SAMPLE_RATE * 15
                        )
                        if (shouldCut) {
                            val rawText = curAsr.finish().ifBlank { lastPartial }
                            curAsr.close()
                            appendSegment(segStartSec, rawText, autoClean)
                            asr = WowtypeBridge.createVoiceSession(modelDir)
                            segSamples = 0
                            silenceChunks = 0
                            segHasSpeech = false
                            lastPartial = ""
                        }
                    }
                }

                // 收尾最后一段离线转写
                asr?.let { curAsr ->
                    if (segSamples > 0) {
                        val rawText = curAsr.finish().ifBlank { lastPartial }
                        appendSegment(segStartSec, rawText, autoClean)
                    }
                    curAsr.close()
                    asr = null
                }

                writeWavHeader(raf, totalBytes)
                raf.close()
            } catch (_: Throwable) {
            } finally {
                runCatching { asr?.close() }
                runCatching {
                    recorder?.stop()
                    recorder?.release()
                }
            }
        }.apply {
            name = "wowtype-ai-recorder"
            start()
        }
    }

    private fun appendSegment(sec: Int, rawText: String, autoClean: Boolean) {
        val cleaned = VoiceTextCleaner.clean(rawText, autoClean)
        if (cleaned.isBlank()) return
        val ts = String.format(Locale.US, "[%02d:%02d]", sec / 60, sec % 60)
        synchronized(transcriptLines) {
            if (transcriptLines.isNotEmpty()) transcriptLines.append('\n')
            transcriptLines.append(ts).append(' ').append(cleaned)
            val snapshotText = transcriptLines.toString()
            RecorderSessionBus.update {
                it.copy(transcript = snapshotText, partialText = "")
            }
        }
    }

    private fun startContinuousSpeechLoop() {
        if (!SpeechRecognizer.isRecognitionAvailable(applicationContext)) {
            RecorderSessionBus.update {
                it.copy(statusHint = "正在录制音频（请在主界面下载 wtlocal 离线模型开启离线实时转写）")
            }
            return
        }
        val settings = WowtypePrefs.load(applicationContext)
        val mgr = VoiceInputManager(applicationContext).apply {
            onPartialResult = { partial ->
                RecorderSessionBus.update { it.copy(partialText = partial) }
            }
            onFinalResult = { text ->
                val sec = ((SystemClock.elapsedRealtime() - startElapsedMs) / 1000L).toInt().coerceAtLeast(0)
                appendSegment(sec, text, settings.voiceAutoClean)
                if (running) {
                    mainHandler.postDelayed({
                        if (running) start(settings.voiceLocale, settings.voiceAutoClean)
                    }, 220L)
                }
            }
            onErrorMessage = {
                if (running) {
                    mainHandler.postDelayed({
                        if (running) start(settings.voiceLocale, settings.voiceAutoClean)
                    }, 550L)
                }
            }
        }
        voiceManager = mgr
        mainHandler.post {
            if (running) mgr.start(settings.voiceLocale, settings.voiceAutoClean)
        }
    }

    private fun finishSession() {
        if (!running) {
            stopSelf()
            return
        }
        running = false
        mainHandler.removeCallbacks(ticker)
        voiceManager?.destroy()
        voiceManager = null
        val thread = recordingThread
        recordingThread = null

        val noteId = currentNoteId
        val createdAt = currentCreatedAt
        val durationSec = ((SystemClock.elapsedRealtime() - startElapsedMs) / 1000L).toInt().coerceAtLeast(1)
        val audioPath = currentAudioFile?.absolutePath.orEmpty()

        RecorderSessionBus.update {
            it.copy(
                isRecording = false,
                amplitude = 0f,
                partialText = "",
                statusHint = "正在梳理逻辑并生成可交互 AI 纪要网页...",
            )
        }

        Thread {
            runCatching { thread?.join(2500L) }
            val finalRaw = synchronized(transcriptLines) { transcriptLines.toString() }
            val note = AiNoteGenerator.generateAndSave(
                context = applicationContext,
                id = noteId,
                createdAt = createdAt,
                durationSec = durationSec,
                audioPath = audioPath,
                rawTranscript = finalRaw,
            )
            RecorderSessionBus.update {
                it.copy(
                    isRecording = false,
                    transcript = note.cleanedTranscript,
                    statusHint = "AI 纪要网页已生成",
                    lastFinishedNoteId = note.id,
                )
            }
            mainHandler.post {
                stopForeground(STOP_FOREGROUND_REMOVE)
                stopSelf()
            }
        }.start()
    }

    override fun onDestroy() {
        running = false
        mainHandler.removeCallbacks(ticker)
        voiceManager?.destroy()
        super.onDestroy()
    }

    private fun computeAmplitudeShorts(buf: ShortArray, read: Int): Float {
        var sum = 0.0
        for (i in 0 until read) {
            val v = buf[i].toDouble()
            sum += v * v
        }
        val rms = sqrt(sum / read.coerceAtLeast(1))
        return (rms / 8000.0).toFloat().coerceIn(0f, 1f)
    }

    private fun writeWavHeader(raf: RandomAccessFile, totalAudioLen: Long) {
        val totalDataLen = totalAudioLen + 36
        val byteRate = SAMPLE_RATE * 2L
        val header = ByteArray(44)
        header[0] = 'R'.code.toByte(); header[1] = 'I'.code.toByte()
        header[2] = 'F'.code.toByte(); header[3] = 'F'.code.toByte()
        writeIntLE(header, 4, totalDataLen.toInt())
        header[8] = 'W'.code.toByte(); header[9] = 'A'.code.toByte()
        header[10] = 'V'.code.toByte(); header[11] = 'E'.code.toByte()
        header[12] = 'f'.code.toByte(); header[13] = 'm'.code.toByte()
        header[14] = 't'.code.toByte(); header[15] = ' '.code.toByte()
        writeIntLE(header, 16, 16)
        writeShortLE(header, 20, 1)
        writeShortLE(header, 22, 1)
        writeIntLE(header, 24, SAMPLE_RATE)
        writeIntLE(header, 28, byteRate.toInt())
        writeShortLE(header, 32, 2)
        writeShortLE(header, 34, 16)
        header[36] = 'd'.code.toByte(); header[37] = 'a'.code.toByte()
        header[38] = 't'.code.toByte(); header[39] = 'a'.code.toByte()
        writeIntLE(header, 40, totalAudioLen.toInt())
        raf.seek(0L)
        raf.write(header)
    }

    private fun writeIntLE(dst: ByteArray, offset: Int, value: Int) {
        dst[offset] = (value and 0xFF).toByte()
        dst[offset + 1] = ((value shr 8) and 0xFF).toByte()
        dst[offset + 2] = ((value shr 16) and 0xFF).toByte()
        dst[offset + 3] = ((value shr 24) and 0xFF).toByte()
    }

    private fun writeShortLE(dst: ByteArray, offset: Int, value: Int) {
        dst[offset] = (value and 0xFF).toByte()
        dst[offset + 1] = ((value shr 8) and 0xFF).toByte()
    }

    private fun ensureChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val nm = getSystemService(NotificationManager::class.java)
            val channel = NotificationChannel(
                CHANNEL_ID,
                "WowType AI 录音笔",
                NotificationManager.IMPORTANCE_LOW
            )
            nm.createNotificationChannel(channel)
        }
    }

    private fun buildNotification(elapsedSec: Int): Notification {
        val openIntent = Intent(this, AiRecorderActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        }
        val piFlags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        val openPi = PendingIntent.getActivity(this, 1, openIntent, piFlags)

        val stopIntent = Intent(this, AiRecorderService::class.java).setAction(ACTION_STOP)
        val stopPi = PendingIntent.getService(this, 2, stopIntent, piFlags)

        val dur = String.format(Locale.US, "%02d:%02d", elapsedSec / 60, elapsedSec % 60)
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_btn_speak_now)
            .setContentTitle("WowType AI 录音笔录制中")
            .setContentText("已录制 $dur · 离线实时转写中，点击返回查看")
            .setOngoing(true)
            .setContentIntent(openPi)
            .addAction(android.R.drawable.ic_media_pause, "停止并生成纪要", stopPi)
            .build()
    }

    private fun updateNotification(elapsedSec: Int) {
        val nm = getSystemService(NotificationManager::class.java)
        nm.notify(NOTIF_ID, buildNotification(elapsedSec))
    }
}
