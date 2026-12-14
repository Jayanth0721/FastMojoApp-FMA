package com.fastmojo.app

import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import com.google.android.gms.tasks.Tasks
import com.google.mlkit.vision.common.InputImage
import com.google.mlkit.vision.text.TextRecognition
import com.google.mlkit.vision.text.TextRecognizer
import com.google.mlkit.vision.text.latin.TextRecognizerOptions
import java.io.File
import java.util.concurrent.TimeUnit

/**
 * Offline Google ML Kit Text Recognition bridge for PDF Studio OCR endpoints.
 *
 * All recognition executes locally on-device using the bundled Latin model so OCR works
 * completely offline after APK installation.
 */
object PdfOcrBridge {
    private const val DEFAULT_TIMEOUT_MS = 15_000L

    private val recognizerLock = Any()

    @Volatile
    private var recognizer: TextRecognizer? = null
    private var detached: Boolean = false

    /** Normalized bounding box in percentage coordinates [0, 100]. */
    data class NormBox(
        val xPct: Float,
        val yPct: Float,
        val wPct: Float,
        val hPct: Float,
    )

    /**
     * Clamps pixel coordinates into normalized percentage coordinates in [0, 100].
     * Returns an empty zero box if the image dimensions are non-positive.
     */
    fun normalizeOcrBox(
        left: Float,
        top: Float,
        right: Float,
        bottom: Float,
        imgW: Float,
        imgH: Float,
    ): NormBox {
        if (!imgW.isFinite() || !imgH.isFinite() || imgW <= 0f || imgH <= 0f) {
            return NormBox(0f, 0f, 0f, 0f)
        }
        val x1 = (left / imgW).coerceIn(0f, 1f)
        val y1 = (top / imgH).coerceIn(0f, 1f)
        val x2 = (right / imgW).coerceIn(x1, 1f)
        val y2 = (bottom / imgH).coerceIn(y1, 1f)
        return NormBox(x1 * 100f, y1 * 100f, (x2 - x1) * 100f, (y2 - y1) * 100f)
    }

    /** Registers this bridge as the JNI OCR callback invoked by Rust `PdfOcrHook`. */
    fun attach(context: Context) {
        val appContext = context.applicationContext
        synchronized(recognizerLock) {
            detached = false
        }
        CoreBridge.registerOcrHandler { imagePath ->
            recognizeFile(appContext, imagePath)
        }
    }

    /** Detaches the JNI callback and closes the cached ML Kit recognizer client. */
    fun detach() {
        CoreBridge.registerOcrHandler(null)
        synchronized(recognizerLock) {
            detached = true
            runCatching { recognizer?.close() }
            recognizer = null
        }
    }

    /** Recognizes text from a local image file path with a bounded wait timeout. */
    fun recognizeFile(
        context: Context,
        imagePath: String,
        timeoutMs: Long = DEFAULT_TIMEOUT_MS,
    ): String {
        val file = File(imagePath)
        if (!file.isFile) return ""
        return try {
            val image = InputImage.fromFilePath(context, Uri.fromFile(file))
            awaitRecognition(image, timeoutMs)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
            ""
        } catch (_: Exception) {
            ""
        }
    }

    /** Recognizes text from an in-memory [Bitmap] with a bounded wait timeout. */
    fun recognizeBitmap(
        bitmap: Bitmap,
        timeoutMs: Long = DEFAULT_TIMEOUT_MS,
    ): String {
        return try {
            val image = InputImage.fromBitmap(bitmap, 0)
            awaitRecognition(image, timeoutMs)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
            ""
        } catch (_: Exception) {
            ""
        }
    }

    private fun clientLocked(): TextRecognizer {
        return recognizer ?: TextRecognition.getClient(TextRecognizerOptions.DEFAULT_OPTIONS).also {
            recognizer = it
        }
    }

    private fun awaitRecognition(image: InputImage, timeoutMs: Long): String {
        val boundedMs = timeoutMs.coerceIn(1_000L, 60_000L)
        // Invoke process() under recognizerLock so detach() cannot close the client mid-call,
        // and refuse lazy recreation once detached while keeping Tasks.await() outside the lock.
        val task = synchronized(recognizerLock) {
            if (detached) return ""
            clientLocked().process(image)
        }
        val result = Tasks.await(task, boundedMs, TimeUnit.MILLISECONDS)
        return result.text.trim()
    }
}
