package com.fastmojo.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.webkit.CookieManager
import kotlin.math.abs
import android.webkit.DownloadListener
import android.webkit.MimeTypeMap
import android.webkit.PermissionRequest
import android.webkit.URLUtil
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.Tracks
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.ui.AspectRatioFrameLayout
import androidx.media3.ui.PlayerView
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException

/**
 * Native Android `WebView` host launching the embedded Rust HTTP server + offline Dioxus UI.
 *
 * Security & memory boundaries:
 * - Restricts WebView navigation and origin-scoped `WebMessageListener` (`FastMojoNative`) strictly
 *   to `http://127.0.0.1:<serverPort>` (never global `@JavascriptInterface`).
 * - Streams HTTP, `data:`, and `blob:` downloads via bounded chunks (`ShareCastBridge.BlobTransferManager`)
 *   into scoped `MediaStore.Downloads` (API 29+) or runtime-permitted `Downloads` (API 26-28).
 */
class MainActivity : AppCompatActivity() {

    enum class NavigationAction {
        ALLOW_IN_WEBVIEW,
        BLOCK_IN_WEBVIEW,
        OPEN_EXTERNAL,
    }

    private sealed class PendingDownload {
        data class HttpUrl(
            val url: String,
            val userAgent: String,
            val fileName: String,
            val mimeType: String?,
        ) : PendingDownload()

        data class DataUrl(
            val fileName: String,
            val mimeType: String?,
            val url: String,
        ) : PendingDownload()

        data class BlobFile(val completed: ShareCastBridge.CompletedBlob) : PendingDownload()
    }

    private data class ExoAspectMode(
        val label: String,
        val resizeMode: Int,
        val aspectRatio: Float? = null,
    )

    /**
     * PlayerView normally resets the content frame aspect ratio to the source video size on every
     * video-size update. Keep an optional preset ratio override pinned so exact ratios such as
     * 2.39:1 Scope remain applied for the current video.
     */
    private class FastMojoPlayerView(context: Context) : PlayerView(context) {
        private var aspectRatioOverride: Float? = null
        private var naturalAspectRatio = 0f
        private var contentFrame: AspectRatioFrameLayout? = null

        override fun onContentAspectRatioChanged(
            contentFrame: AspectRatioFrameLayout?,
            aspectRatio: Float,
        ) {
            this.contentFrame = contentFrame
            if (aspectRatio > 0f) {
                naturalAspectRatio = aspectRatio
            }
            super.onContentAspectRatioChanged(contentFrame, aspectRatioOverride ?: aspectRatio)
        }

        fun applyAspectRatioOverride(ratio: Float?) {
            aspectRatioOverride = ratio
            val frame = contentFrame ?: findContentFrame(this)
            contentFrame = frame
            frame?.setAspectRatio(ratio ?: naturalAspectRatio)
        }

        private fun findContentFrame(view: View): AspectRatioFrameLayout? {
            if (view is AspectRatioFrameLayout) return view
            if (view is ViewGroup) {
                for (index in 0 until view.childCount) {
                    val found = findContentFrame(view.getChildAt(index))
                    if (found != null) return found
                }
            }
            return null
        }
    }

    private lateinit var webView: WebView
    private lateinit var exoPlayerView: FastMojoPlayerView
    private var exoPlayer: ExoPlayer? = null

    // ---- Native ExoPlayer gesture state ----
    private var exoGestureStartX = 0f
    private var exoGestureStartY = 0f
    private var exoGestureStartTime = 0L
    private var exoIsDragging = false
    private var exoDragMode: String? = null // "seek" | "volume" | "brightness"
    private var exoGestureStartVolume = 1.0f
    private var exoGestureStartBrightness = -1f
    private var exoLastTapTime = 0L
    private var exoLastTapX = 0f
    private var exoLastTapY = 0f
    private var exoAspectRatioIndex = 0
    private val exoAspectModes = arrayOf(
        ExoAspectMode("Fit", AspectRatioFrameLayout.RESIZE_MODE_FIT),
        ExoAspectMode("Zoom", AspectRatioFrameLayout.RESIZE_MODE_ZOOM),
        ExoAspectMode("Fixed Width", AspectRatioFrameLayout.RESIZE_MODE_FIXED_WIDTH),
        ExoAspectMode("Fixed Height", AspectRatioFrameLayout.RESIZE_MODE_FIXED_HEIGHT),
        ExoAspectMode("1.43:1 IMAX", AspectRatioFrameLayout.RESIZE_MODE_FIT, 1.43f),
        ExoAspectMode("1.90:1 IMAX", AspectRatioFrameLayout.RESIZE_MODE_FIT, 1.90f),
        ExoAspectMode("16:9", AspectRatioFrameLayout.RESIZE_MODE_FIT, 16f / 9f),
        ExoAspectMode("4:3", AspectRatioFrameLayout.RESIZE_MODE_FIT, 4f / 3f),
        ExoAspectMode("21:9", AspectRatioFrameLayout.RESIZE_MODE_FIT, 21f / 9f),
        ExoAspectMode("2.39:1 Scope", AspectRatioFrameLayout.RESIZE_MODE_FIT, 2.39f),
    )

    private lateinit var splashOverlay: FrameLayout
    private lateinit var blobTransferManager: ShareCastBridge.BlobTransferManager

    private val mainHandler = Handler(Looper.getMainLooper())
    private var splashShownAtMs: Long = 0L
    private var splashDismissScheduled = false
    private var splashDismissed = false
    private val splashFallbackRunnable = Runnable { dismissSplashOverlay() }
    private val splashHardCapRunnable = Runnable { dismissSplashOverlay() }

    private val ioExecutor = Executors.newCachedThreadPool()
    private val blobExecutor = Executors.newSingleThreadExecutor()
    private val blobNames = ConcurrentHashMap<String, String>()
    private val failedBlobIds = ConcurrentHashMap.newKeySet<String>()

    @Volatile
    private var serverPort: Int = -1

    @Volatile
    private var bridgeAttachedPort: Int = -1

    // Navigation stack for proper step-by-step Android Back behavior.
    // Mirrors in-app route changes so Back goes to the previous screen
    // (e.g. video → Media list, subfolder → parent folder) instead of
    // jumping straight to Home.
    private val navStack = mutableListOf<String>()

    private var fileUploadCallback: ValueCallback<Array<Uri>>? = null

    private val pendingDownloadLock = Any()

    @Volatile
    private var pendingLegacyDownload: PendingDownload? = null

    private val fileChooserLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        val callback = fileUploadCallback
        fileUploadCallback = null
        if (callback == null) return@registerForActivityResult

        if (result.resultCode != Activity.RESULT_OK || result.data == null) {
            callback.onReceiveValue(null)
            return@registerForActivityResult
        }

        val data = result.data!!
        val uris = mutableListOf<Uri>()
        val clip = data.clipData
        if (clip != null) {
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i).uri?.let { uris.add(it) }
            }
        } else {
            data.data?.let { uris.add(it) }
        }
        callback.onReceiveValue(if (uris.isEmpty()) null else uris.toTypedArray())
    }

    private val notificationPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) {
        // Chain missing local media permission prompt once notification dialog completes.
        requestMediaPermissionsIfNeeded()
    }

    private val localMediaPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions(),
    ) {
        val granted = LocalMediaBridge.hasMediaPermission(this)
        runOnUiThread {
            if (!isDestroyed && !isFinishing) {
                webView.evaluateJavascript(
                    "window.dispatchEvent(new CustomEvent('fma-local-media-permission', { detail: { granted: $granted } })); " +
                        "if (window.__fma_on_local_permission) window.__fma_on_local_permission($granted);",
                    null,
                )
            }
        }
    }

    private val storagePermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        val pending = synchronized(pendingDownloadLock) {
            val current = pendingLegacyDownload
            pendingLegacyDownload = null
            current
        }
        if (pending == null) return@registerForActivityResult

        if (granted) {
            if (!submitIo { executeDownload(pending) }) {
                cleanupPendingDownload(pending)
            }
        } else {
            cleanupPendingDownload(pending)
            Toast.makeText(
                this,
                "Storage permission required to save downloads",
                Toast.LENGTH_SHORT,
            ).show()
        }
    }

    private val keepAwakeListener: (Boolean) -> Unit = { enabled ->
        runOnUiThread {
            if (enabled) {
                window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            } else {
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            }
        }
        StreamingService.setKeepAwake(applicationContext, enabled)
    }

    private val mediaCommandListener: (String, Long) -> Unit = { cmd, posSec ->
        runOnUiThread {
            if (!isDestroyed && !isFinishing && ::webView.isInitialized) {
                val safeCmd = JSONObject.quote(cmd)
                webView.evaluateJavascript(
                    "if (window.__fma_music_cmd) window.__fma_music_cmd($safeCmd, $posSec);",
                    null,
                )
            }
        }
    }

    private val audioStateListener: (String) -> Unit = { jsonPayload ->
        runOnUiThread {
            if (!isDestroyed && !isFinishing && ::webView.isInitialized) {
                val safeJson = JSONObject.quote(jsonPayload)
                webView.evaluateJavascript(
                    "if (window.__fma_music_native_sync) window.__fma_music_native_sync($safeJson);",
                    null,
                )
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        CoreBridge.setUiAttached(true)
        handleIncomingFileIntent(intent)
        blobTransferManager = ShareCastBridge.BlobTransferManager(File(cacheDir, "blob_downloads"))
        val bgColor = ContextCompat.getColor(this, R.color.fastmojo_bg)
        val rootLayout = FrameLayout(this).apply {
            setBackgroundColor(bgColor)
        }
        webView = WebView(this).apply {
            // Paint WebView dark immediately so it never flashes white while core boots / WASM loads.
            setBackgroundColor(bgColor)
        }
        rootLayout.addView(
            webView,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            ),
        )
        exoPlayerView = FastMojoPlayerView(this).apply {
            visibility = View.GONE
            setBackgroundColor(Color.BLACK)
            useController = true
            setShowSubtitleButton(true)
        }
        rootLayout.addView(
            exoPlayerView,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            ),
        )
        splashOverlay = buildSplashOverlay(bgColor)
        rootLayout.addView(
            splashOverlay,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            ),
        )
        setContentView(rootLayout)
        splashShownAtMs = SystemClock.elapsedRealtime()
        mainHandler.postDelayed(splashHardCapRunnable, SPLASH_MAX_DURATION_MS)
        // Android 15 (targetSdk 35) enforces edge-to-edge; apply system bar, cutout, and IME insets
        // as WebView margins (Chromium WebView ignores View.setPadding for viewport layout) and consume
        // them so CSS env(safe-area-inset-*) does not double-pad, while splashOverlay stays full-bleed.
        ViewCompat.setOnApplyWindowInsetsListener(rootLayout) { _, insets ->
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or
                    WindowInsetsCompat.Type.displayCutout() or
                    WindowInsetsCompat.Type.ime(),
            )
            val lp = webView.layoutParams as FrameLayout.LayoutParams
            if (lp.leftMargin != bars.left ||
                lp.topMargin != bars.top ||
                lp.rightMargin != bars.right ||
                lp.bottomMargin != bars.bottom
            ) {
                lp.setMargins(bars.left, bars.top, bars.right, bars.bottom)
                webView.layoutParams = lp
                webView.requestLayout()
            }
            WindowInsetsCompat.CONSUMED
        }
        ViewCompat.requestApplyInsets(rootLayout)
        configureWebView()
        registerBackNavigation()
        requestNotificationPermissionIfNeeded()
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) ==
                PackageManager.PERMISSION_GRANTED
        ) {
            requestMediaPermissionsIfNeeded()
        }

        CoreBridge.registerKeepAwakeListener(keepAwakeListener)
        StreamingService.setMediaCommandListener(mediaCommandListener)
        StreamingService.setAudioStateListener(audioStateListener)
        PdfOcrBridge.attach(applicationContext)
        LocalMediaBridge.attach(applicationContext) {
            runOnUiThread {
                if (!isDestroyed && !isFinishing) {
                    localMediaPermissionLauncher.launch(LocalMediaBridge.requiredPermissions())
                }
            }
        }
        bootLocalCoreAndLoad()
    }

    override fun onResume() {
        super.onResume()
        submitIo {
            val ip = ShareCastBridge.getDeviceLanIp(applicationContext)
            CoreBridge.updateLanIp(ip)
        }
        val queuedApk = pendingApkInstallPath
        if (queuedApk != null &&
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            packageManager.canRequestPackageInstalls()
        ) {
            pendingApkInstallPath = null
            launchDownloadedApkInstaller(queuedApk)
        }
    }

    override fun onPause() {
        super.onPause()
        // Keep WebView audio/timers running in background while music is actively playing.
        if (StreamingService.isMediaPlayingNow && ::webView.isInitialized) {
            webView.resumeTimers()
        }
    }

    override fun onStop() {
        super.onStop()
        if (StreamingService.isMediaPlayingNow && ::webView.isInitialized) {
            webView.resumeTimers()
        }
    }

    override fun onDestroy() {
        mainHandler.removeCallbacksAndMessages(null)
        if (::splashOverlay.isInitialized) {
            splashOverlay.animate().cancel()
        }
        exoPlayer?.release()
        exoPlayer = null
        CoreBridge.unregisterKeepAwakeListener(keepAwakeListener)
        StreamingService.setMediaCommandListener(null)
        StreamingService.setAudioStateListener(null)
        fileUploadCallback?.onReceiveValue(null)
        fileUploadCallback = null
        synchronized(pendingDownloadLock) {
            cleanupPendingDownload(pendingLegacyDownload)
            pendingLegacyDownload = null
        }
        blobTransferManager.close()
        blobNames.clear()
        failedBlobIds.clear()

        if (bridgeAttachedPort > 0 && WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
            runCatching { WebViewCompat.removeWebMessageListener(webView, NATIVE_BRIDGE_NAME) }
        }
        webView.destroy()

        if (isFinishing) {
            CoreBridge.setUiAttached(false)
            if (!CoreBridge.isKeepAwakeActive && !StreamingService.isNativeAudioActive) {
                PdfOcrBridge.detach()
                LocalMediaBridge.detach()
                StreamingService.setKeepAwake(applicationContext, false)
                CoreBridge.stopLocalServer()
            }
        }
        blobExecutor.shutdown()
        ioExecutor.shutdown()
        super.onDestroy()
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun configureWebView() {
        webView.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            databaseEnabled = true
            mediaPlaybackRequiresUserGesture = false
            allowFileAccess = false
            allowContentAccess = true
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            useWideViewPort = true
            loadWithOverviewMode = true
        }

        webView.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?): Boolean {
                val uri = request?.url ?: return true
                return when (classifyNavigation(uri.scheme, uri.host, uri.port, serverPort)) {
                    NavigationAction.ALLOW_IN_WEBVIEW -> false
                    NavigationAction.BLOCK_IN_WEBVIEW -> true
                    NavigationAction.OPEN_EXTERNAL -> {
                        runCatching { startActivity(Intent(Intent.ACTION_VIEW, uri)) }
                        // Never fall back to loading external schemes/origins inside the privileged WebView.
                        true
                    }
                }
            }

            override fun onPageFinished(view: WebView?, url: String?) {
                super.onPageFinished(view, url)
                if (isTrustedPageUrl(url, serverPort)) {
                    injectNativeWebShims()
                    scheduleSplashFallback(SPLASH_PAGE_FALLBACK_MS)
                }
            }
        }

        webView.webChromeClient = object : WebChromeClient() {
            override fun onShowFileChooser(
                webView: WebView?,
                filePathCallback: ValueCallback<Array<Uri>>?,
                fileChooserParams: FileChooserParams?,
            ): Boolean {
                fileUploadCallback?.onReceiveValue(null)
                fileUploadCallback = filePathCallback

                val intent = buildSafPickerIntent(fileChooserParams)
                return try {
                    fileChooserLauncher.launch(intent)
                    true
                } catch (_: ActivityNotFoundException) {
                    fileUploadCallback?.onReceiveValue(null)
                    fileUploadCallback = null
                    Toast.makeText(this@MainActivity, "No file picker available", Toast.LENGTH_SHORT).show()
                    false
                }
            }

            override fun onPermissionRequest(request: PermissionRequest?) {
                val req = request ?: return
                val origin = req.origin
                if (!isTrustedOrigin(origin?.scheme, origin?.host, origin?.port ?: -1, serverPort)) {
                    req.deny()
                    return
                }
                val granted = filterPermittedWebResources(req.resources)
                if (granted.isEmpty()) {
                    req.deny()
                } else {
                    req.grant(granted)
                }
            }
        }

        webView.setDownloadListener(DownloadListener { url, userAgent, contentDisposition, mimeType, _ ->
            handleDownloadRequest(url, userAgent, contentDisposition, mimeType)
        })
    }

    private fun filterPermittedWebResources(resources: Array<String>?): Array<String> {
        if (resources.isNullOrEmpty()) return emptyArray()
        val allowed = mutableListOf<String>()
        for (res in resources) {
            when (res) {
                PermissionRequest.RESOURCE_VIDEO_CAPTURE -> {
                    if (hasPermission(Manifest.permission.CAMERA)) allowed.add(res)
                }
                PermissionRequest.RESOURCE_AUDIO_CAPTURE -> {
                    if (hasPermission(Manifest.permission.RECORD_AUDIO)) allowed.add(res)
                }
            }
        }
        return allowed.toTypedArray()
    }

    private fun hasPermission(permission: String): Boolean =
        ContextCompat.checkSelfPermission(this, permission) == PackageManager.PERMISSION_GRANTED

    private fun attachOriginScopedWebBridge(port: Int) {
        if (bridgeAttachedPort == port) return
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return

        if (bridgeAttachedPort > 0) {
            runCatching { WebViewCompat.removeWebMessageListener(webView, NATIVE_BRIDGE_NAME) }
        }

        val allowedOrigin = "http://127.0.0.1:$port"
        WebViewCompat.addWebMessageListener(
            webView,
            NATIVE_BRIDGE_NAME,
            setOf(allowedOrigin),
        ) { _, message, sourceOrigin, isMainFrame, _ ->
            if (!isMainFrame || !isTrustedOrigin(sourceOrigin.scheme, sourceOrigin.host, sourceOrigin.port, port)) {
                return@addWebMessageListener
            }
            val raw = message.data ?: return@addWebMessageListener
            handleNativeWebMessage(raw)
        }
        bridgeAttachedPort = port
    }

    private fun handleNativeWebMessage(rawJson: String) {
        val msg = runCatching { JSONObject(rawJson) }.getOrNull() ?: return
        when (msg.optString("type")) {
            "app_ready" -> {
                runOnUiThread { markAppReadyForSplashDismiss() }
            }
            "route_change" -> {
                val route = msg.optString("route", "/").trim()
                runOnUiThread { onRouteChanged(route) }
            }
            "set_brightness" -> {
                val normalized = normalizeScreenBrightness(msg.optDouble("value", -1.0).toFloat())
                runOnUiThread {
                    if (!isDestroyed && !isFinishing) {
                        val lp = window.attributes
                        lp.screenBrightness = normalized
                        window.attributes = lp
                    }
                }
            }
            "media_state" -> {
                StreamingService.updateMediaPlayback(
                    applicationContext,
                    active = msg.optBoolean("active", false),
                    playing = msg.optBoolean("playing", false),
                    title = msg.optString("title", ""),
                    artist = msg.optString("artist", ""),
                    positionMs = msg.optLong("positionMs", 0L),
                    durationMs = msg.optLong("durationMs", 0L),
                )
            }
            "native_audio" -> {
                val queueArr = msg.optJSONArray("queue")
                StreamingService.controlNativeAudio(
                    applicationContext,
                    cmd = msg.optString("action", ""),
                    url = msg.optString("url", ""),
                    title = msg.optString("title", ""),
                    artist = msg.optString("artist", ""),
                    positionMs = msg.optLong("positionMs", 0L),
                    volumePct = msg.optDouble("volume", 100.0),
                    queueJson = queueArr?.toString().orEmpty(),
                    serverPort = serverPort,
                )
            }
            "share" -> {
                val title = msg.optString("title", "")
                val text = msg.optString("text", "")
                val url = msg.optString("url", "")
                runOnUiThread {
                    ShareCastBridge.shareTextOrUrl(this@MainActivity, title, text, url)
                }
            }
            "install_apk" -> {
                val rawPath = msg.optString("path", "").trim()
                if (rawPath.isNotEmpty()) {
                    runOnUiThread { launchDownloadedApkInstaller(rawPath) }
                }
            }
            "request_all_files" -> {
                runOnUiThread { openAllFilesAccessSettings() }
            }
            "share_media" -> {
                val itemId = msg.optString("itemId", "").trim()
                if (itemId.isNotEmpty()) {
                    runOnUiThread { shareLocalMediaItem(itemId) }
                }
            }
            "google_lens" -> {
                val itemId = msg.optString("itemId", "").trim()
                if (itemId.isNotEmpty()) {
                    runOnUiThread { openLocalMediaInGoogleLens(itemId) }
                }
            }
            "open_external_file" -> {
                val rawPath = msg.optString("path", "").trim()
                val mime = msg.optString("mime", "").trim()
                if (rawPath.isNotEmpty()) {
                    runOnUiThread { openFileInExternalApp(rawPath, mime) }
                }
            }
            "share_external_file" -> {
                val rawPath = msg.optString("path", "").trim()
                val mime = msg.optString("mime", "").trim()
                if (rawPath.isNotEmpty()) {
                    runOnUiThread { shareFileInExternalApp(rawPath, mime) }
                }
            }
            "print_external_file" -> {
                val rawPath = msg.optString("path", "").trim()
                val mime = msg.optString("mime", "").trim()
                runOnUiThread { printFileOrWebView(rawPath, mime) }
            }
            "set_orientation" -> {
                val mode = msg.optString("mode", "portrait").trim().lowercase()
                runOnUiThread {
                    requestedOrientation = when (mode) {
                        "landscape" -> android.content.pm.ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                        "sensor" -> android.content.pm.ActivityInfo.SCREEN_ORIENTATION_SENSOR
                        else -> android.content.pm.ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
                    }
                }
            }
            "native_player_open" -> {
                val url = msg.optString("url", "").trim()
                val posMs = (msg.optDouble("positionSec", 0.0) * 1000.0).toLong().coerceAtLeast(0L)
                val audioTrack = if (msg.has("audioTrack")) msg.optInt("audioTrack", -1) else -1
                if (url.isNotEmpty()) {
                    runOnUiThread { openExoPlayer(url, posMs, audioTrack) }
                }
            }
            "native_player_control" -> {
                val action = msg.optString("action", "")
                val value = msg.optDouble("value", 0.0)
                runOnUiThread { controlExoPlayer(action, value) }
            }
            "blob_start" -> {
                val id = msg.optString("id", "")
                val name = msg.optString("name", "download.bin")
                val mime = msg.optString("mime", "application/octet-stream")
                val safeName = ShareCastBridge.sanitizeDisplayName(name)
                failedBlobIds.remove(id)
                blobNames[id] = safeName
                submitBlob {
                    if (runCatching { blobTransferManager.start(id, name, mime) }.isFailure) {
                        recordBlobFailure(id)
                        blobNames.remove(id)
                        notifyDownloadResult(safeName, false)
                    }
                }
            }
            "blob_chunk" -> {
                val id = msg.optString("id", "")
                val chunk = msg.optString("chunk", "")
                submitBlob {
                    if (failedBlobIds.contains(id)) return@submitBlob
                    try {
                        blobTransferManager.appendBase64Chunk(id, chunk)
                    } catch (_: Throwable) {
                        blobTransferManager.abort(id)
                        recordBlobFailure(id)
                        val displayName = blobNames.remove(id) ?: "download.bin"
                        notifyDownloadResult(displayName, false)
                    }
                }
            }
            "blob_end" -> {
                val id = msg.optString("id", "")
                submitBlob {
                    val displayName = blobNames.remove(id) ?: "download.bin"
                    if (failedBlobIds.remove(id)) return@submitBlob
                    val completed = runCatching { blobTransferManager.finishToTempFile(id) }.getOrNull()
                    if (completed != null) {
                        scheduleOrRequestPermission(PendingDownload.BlobFile(completed))
                    } else {
                        blobTransferManager.abort(id)
                        notifyDownloadResult(displayName, false)
                    }
                }
            }
            "blob_abort" -> {
                val id = msg.optString("id", "")
                val name = msg.optString("name", "download.bin")
                val alreadyFailed = !failedBlobIds.add(id)
                val displayName = blobNames.remove(id) ?: ShareCastBridge.sanitizeDisplayName(name)
                submitBlob {
                    blobTransferManager.abort(id)
                }
                if (!alreadyFailed) {
                    notifyDownloadResult(displayName, false)
                }
            }
        }
    }

    private fun buildSafPickerIntent(params: WebChromeClient.FileChooserParams?): Intent {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
        }
        if (params?.mode == WebChromeClient.FileChooserParams.MODE_OPEN_MULTIPLE) {
            intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }
        val mimeMap = MimeTypeMap.getSingleton()
        val mimeList = ShareCastBridge.resolveAcceptMimeTypes(params?.acceptTypes) { ext ->
            mimeMap.getMimeTypeFromExtension(ext)
        }
        if (mimeList.isNotEmpty()) {
            intent.putExtra(Intent.EXTRA_MIME_TYPES, mimeList)
        }
        return intent
    }

    private fun handleDownloadRequest(
        url: String,
        userAgent: String,
        contentDisposition: String?,
        mimeType: String?,
    ) {
        val suggestedName = ShareCastBridge.sanitizeDisplayName(
            URLUtil.guessFileName(url, contentDisposition, mimeType),
        )
        when {
            url.startsWith("blob:") -> {
                val transferId = "b_${System.nanoTime()}"
                val fallbackMime = mimeType ?: "application/octet-stream"
                val js = """
                    (async function() {
                        const bridge = window.$NATIVE_BRIDGE_NAME;
                        if (!bridge) return;
                        const id = ${JSONObject.quote(transferId)};
                        const name = ${JSONObject.quote(suggestedName)};
                        function abToBase64(buf) {
                            const bytes = new Uint8Array(buf);
                            let bin = '';
                            for (let i = 0; i < bytes.length; i += 0x8000) {
                                bin += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
                            }
                            return btoa(bin);
                        }
                        try {
                            const resp = await fetch(${JSONObject.quote(url)});
                            const blob = await resp.blob();
                            if (blob.size > ${ShareCastBridge.MAX_BLOB_DOWNLOAD_BYTES}) {
                                bridge.postMessage(JSON.stringify({ type: 'blob_abort', id, name }));
                                return;
                            }
                            const mime = blob.type || ${JSONObject.quote(fallbackMime)};
                            bridge.postMessage(JSON.stringify({ type: 'blob_start', id, name, mime }));
                            const chunkSize = 262144;
                            for (let offset = 0; offset < blob.size; offset += chunkSize) {
                                const slice = blob.slice(offset, Math.min(offset + chunkSize, blob.size));
                                const buf = await slice.arrayBuffer();
                                bridge.postMessage(JSON.stringify({ type: 'blob_chunk', id, chunk: abToBase64(buf) }));
                            }
                            bridge.postMessage(JSON.stringify({ type: 'blob_end', id }));
                        } catch (e) {
                            bridge.postMessage(JSON.stringify({ type: 'blob_abort', id, name }));
                        }
                    })();
                """.trimIndent()
                webView.evaluateJavascript(js, null)
            }
            url.startsWith("data:", ignoreCase = true) -> {
                scheduleOrRequestPermission(PendingDownload.DataUrl(suggestedName, mimeType, url))
            }
            else -> {
                val parsed = runCatching { Uri.parse(url) }.getOrNull()
                if (parsed == null || !isTrustedOrigin(parsed.scheme, parsed.host, parsed.port, serverPort)) {
                    notifyDownloadResult(suggestedName, false)
                    return
                }
                scheduleOrRequestPermission(PendingDownload.HttpUrl(url, userAgent, suggestedName, mimeType))
            }
        }
    }

    private fun scheduleOrRequestPermission(pending: PendingDownload) {
        if (ShareCastBridge.needsLegacyWritePermission() &&
            !hasPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE)
        ) {
            synchronized(pendingDownloadLock) {
                cleanupPendingDownload(pendingLegacyDownload)
                pendingLegacyDownload = pending
            }
            runOnUiThread {
                storagePermissionLauncher.launch(Manifest.permission.WRITE_EXTERNAL_STORAGE)
            }
            return
        }
        if (!submitIo { executeDownload(pending) }) {
            cleanupPendingDownload(pending)
        }
    }

    private fun executeDownload(pending: PendingDownload) {
        when (pending) {
            is PendingDownload.HttpUrl -> {
                val ok = downloadHttpToDownloads(pending.url, pending.userAgent, pending.fileName, pending.mimeType)
                notifyDownloadResult(pending.fileName, ok)
            }
            is PendingDownload.DataUrl -> {
                val saved = runCatching {
                    ShareCastBridge.saveDataUrlToDownloads(
                        applicationContext,
                        pending.fileName,
                        pending.mimeType,
                        pending.url,
                    ) != null
                }.getOrDefault(false)
                notifyDownloadResult(pending.fileName, saved)
            }
            is PendingDownload.BlobFile -> {
                val blob = pending.completed
                val saved = try {
                    blob.tempFile.inputStream().use { input ->
                        ShareCastBridge.saveStreamToDownloads(
                            applicationContext,
                            blob.fileName,
                            blob.mimeType,
                            input,
                        ) != null
                    }
                } catch (_: Throwable) {
                    false
                } finally {
                    runCatching { blob.tempFile.delete() }
                }
                notifyDownloadResult(blob.fileName, saved)
            }
        }
    }

    private fun cleanupPendingDownload(pending: PendingDownload?) {
        if (pending is PendingDownload.BlobFile) {
            runCatching { pending.completed.tempFile.delete() }
        }
    }

    private fun downloadHttpToDownloads(
        url: String,
        userAgent: String,
        fileName: String,
        mimeType: String?,
    ): Boolean {
        val parsed = runCatching { Uri.parse(url) }.getOrNull() ?: return false
        if (!isTrustedOrigin(parsed.scheme, parsed.host, parsed.port, serverPort)) return false

        val conn = (URL(url).openConnection() as? HttpURLConnection) ?: return false
        return try {
            conn.connectTimeout = 10_000
            conn.readTimeout = 60_000
            if (userAgent.isNotBlank()) {
                conn.setRequestProperty("User-Agent", userAgent)
            }
            val cookies = CookieManager.getInstance().getCookie(url)
            if (!cookies.isNullOrBlank()) {
                conn.setRequestProperty("Cookie", cookies)
            }
            if (conn.responseCode !in 200..299) {
                return false
            }
            val resolvedMime = mimeType ?: conn.contentType?.substringBefore(';')?.trim()
            conn.inputStream.use { input ->
                ShareCastBridge.saveStreamToDownloads(applicationContext, fileName, resolvedMime, input) != null
            }
        } catch (_: Throwable) {
            false
        } finally {
            conn.disconnect()
        }
    }

    private fun notifyDownloadResult(fileName: String, ok: Boolean) {
        runOnUiThread {
            if (!isDestroyed) {
                val msg = if (ok) "Saved to Downloads: $fileName" else "Download failed: $fileName"
                Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
            }
        }
    }

    private fun injectNativeWebShims() {
        val js = """
            (function() {
                if (window.$NATIVE_BRIDGE_NAME && !navigator.share) {
                    navigator.share = async function(data) {
                        const d = data || {};
                        window.$NATIVE_BRIDGE_NAME.postMessage(JSON.stringify({
                            type: 'share',
                            title: String(d.title || ''),
                            text: String(d.text || ''),
                            url: String(d.url || '')
                        }));
                    };
                }
            })();
        """.trimIndent()
        webView.evaluateJavascript(js, null)
    }

    private fun submitIo(task: () -> Unit): Boolean = submitSafely(ioExecutor, task)

    private fun submitBlob(task: () -> Unit): Boolean = submitSafely(blobExecutor, task)

    private fun submitSafely(executor: ExecutorService, task: () -> Unit): Boolean {
        if (executor.isShutdown) return false
        return try {
            executor.execute(task)
            true
        } catch (_: RejectedExecutionException) {
            false
        }
    }

    private fun recordBlobFailure(id: String) {
        if (failedBlobIds.size > 128) {
            failedBlobIds.clear()
        }
        failedBlobIds.add(id)
    }

    private fun bootLocalCoreAndLoad() {
        submitIo {
            if (isDestroyed || isFinishing) return@submitIo
            val assetStamp = "${BuildConfig.VERSION_NAME}+${BuildConfig.VERSION_CODE}"
            val webDir = runCatching {
                WebAssetExtractor.extractWebAssets(applicationContext, assetStamp)
            }.getOrNull()
            if (isDestroyed || isFinishing) return@submitIo
            val port = runCatching {
                CoreBridge.startLocalServer(
                    rootDir = filesDir.absolutePath,
                    webDir = webDir?.absolutePath.orEmpty(),
                    preferredPort = 8765,
                )
            }.getOrDefault(-1)

            if (port > 0) {
                if (isDestroyed || isFinishing) {
                    // Do not tear down an active foreground projector during an Activity restart.
                    if (!CoreBridge.isKeepAwakeActive) {
                        CoreBridge.stopLocalServer()
                    }
                    return@submitIo
                }
                serverPort = port
                val lanIp = ShareCastBridge.getDeviceLanIp(applicationContext)
                CoreBridge.updateLanIp(lanIp)
                runOnUiThread {
                    if (!isDestroyed && !isFinishing) {
                        attachOriginScopedWebBridge(port)
                        val route = pendingIncomingRoute ?: "/"
                        pendingIncomingRoute = null
                        webView.loadUrl("http://127.0.0.1:$port$route")
                    }
                }
            } else {
                runOnUiThread {
                    if (!isDestroyed && !isFinishing) {
                        dismissSplashOverlay()
                        Toast.makeText(
                            this,
                            "Failed to start local FastMojo core",
                            Toast.LENGTH_LONG,
                        ).show()
                    }
                }
            }
        }
    }

    private fun buildSplashOverlay(bgColor: Int): FrameLayout {
        val density = resources.displayMetrics.density
        fun dp(v: Int): Int = (v * density).toInt()

        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            val logo = ImageView(this@MainActivity).apply {
                setImageResource(R.drawable.ic_launcher_foreground)
                scaleType = ImageView.ScaleType.FIT_CENTER
                contentDescription = getString(R.string.app_name)
            }
            addView(logo, LinearLayout.LayoutParams(dp(220), dp(220)))

            val tagline = TextView(this@MainActivity).apply {
                text = getString(R.string.splash_tagline)
                textSize = 13f
                setTextColor(Color.parseColor("#94A3B8"))
                gravity = Gravity.CENTER
            }
            addView(
                tagline,
                LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                ).apply { topMargin = dp(4) },
            )

            val versionBadge = TextView(this@MainActivity).apply {
                text = "v${BuildConfig.VERSION_NAME}"
                textSize = 11f
                setTextColor(Color.parseColor("#C7D2FE"))
                gravity = Gravity.CENTER
                setPadding(dp(10), dp(3), dp(10), dp(3))
                background = android.graphics.drawable.GradientDrawable().apply {
                    shape = android.graphics.drawable.GradientDrawable.RECTANGLE
                    cornerRadius = dp(999).toFloat()
                    setColor(Color.parseColor("#296366F1"))
                    setStroke(dp(1), Color.parseColor("#596366F1"))
                }
            }
            addView(
                versionBadge,
                LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                ).apply { topMargin = dp(8) },
            )

            val spinner = ProgressBar(this@MainActivity).apply {
                isIndeterminate = true
                indeterminateTintList = ColorStateList.valueOf(
                    ContextCompat.getColor(this@MainActivity, R.color.fastmojo_accent),
                )
            }
            addView(
                spinner,
                LinearLayout.LayoutParams(dp(24), dp(24)).apply { topMargin = dp(20) },
            )
        }

        return FrameLayout(this).apply {
            setBackgroundColor(bgColor)
            isClickable = true
            isFocusable = true
            addView(
                column,
                FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    Gravity.CENTER,
                ),
            )
        }
    }

    private fun scheduleSplashFallback(delayMs: Long) {
        if (splashDismissed || splashDismissScheduled) return
        mainHandler.removeCallbacks(splashFallbackRunnable)
        mainHandler.postDelayed(splashFallbackRunnable, delayMs)
    }

    private fun markAppReadyForSplashDismiss() {
        if (splashDismissed || splashDismissScheduled || isDestroyed || isFinishing) return
        splashDismissScheduled = true
        mainHandler.removeCallbacks(splashFallbackRunnable)
        mainHandler.removeCallbacks(splashHardCapRunnable)
        val elapsed = SystemClock.elapsedRealtime() - splashShownAtMs
        val remaining = computeSplashHideDelayMs(elapsed, SPLASH_MIN_DURATION_MS)
        if (remaining <= 0L) {
            dismissSplashOverlay()
        } else {
            mainHandler.postDelayed({ dismissSplashOverlay() }, remaining)
        }
    }

    private fun dismissSplashOverlay() {
        if (splashDismissed || isDestroyed || isFinishing) return
        splashDismissed = true
        mainHandler.removeCallbacks(splashFallbackRunnable)
        mainHandler.removeCallbacks(splashHardCapRunnable)
        if (!::splashOverlay.isInitialized) return
        splashOverlay.animate()
            .alpha(0f)
            .setDuration(260L)
            .withEndAction {
                splashOverlay.visibility = View.GONE
            }
            .start()
    }

    // ---- Navigation stack for proper step-by-step Android Back ----

    /** Called by the frontend whenever the in-app route changes. Mirrors the
     *  route trail so Back goes to the previous screen instead of Home. */
    private fun onRouteChanged(route: String) {
        val normalized = if (route.isEmpty() || route == "/") "/" else route
        // Ensure "/" (Home) is always the bottom of the stack.
        if (navStack.isEmpty()) {
            navStack.add("/")
            if (normalized != "/") {
                navStack.add(normalized)
            }
            return
        }
        when {
            navStack.last() == normalized -> {
                // Same route as top, nothing to do.
            }
            navStack.size >= 2 && navStack[navStack.size - 2] == normalized -> {
                // Navigating back to a previous route (e.g. forward then back).
                navStack.removeAt(navStack.size - 1)
            }
            else -> {
                navStack.add(normalized)
            }
        }
    }

    /** Navigate the WebView to an in-app route. */
    private fun navigateToRoute(route: String) {
        if (serverPort <= 0) return
        val url = "http://127.0.0.1:$serverPort$route"
        runOnUiThread {
            webView.loadUrl(url)
        }
    }

    private fun registerBackNavigation() {
        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    if (!::webView.isInitialized) {
                        isEnabled = false
                        onBackPressedDispatcher.onBackPressed()
                        return
                    }
                    val js = "(function(){" +
                        "var bd=document.querySelector('.fma-del-backdrop,.fma-upcoming-backdrop,.fs-plus-backdrop,.media-sel-more-backdrop,.fs-quicklook-backdrop');" +
                        "if(bd){bd.click();return '1';}" +
                        "var tb=document.getElementById('theatre-back-btn');" +
                        "if(tb){tb.click();return '1';}" +
                        "var gv=document.querySelector('.gv-overlay .gv-topbar button,.gv-overlay .gv-back');" +
                        "if(gv){gv.click();return '1';}" +
                        "var r=document.getElementById('fs-explorer-root');" +
                        "if(r&&r.getAttribute('data-can-handle-back')==='1'){var b=document.getElementById('fs-back-intercept-btn');if(b){b.click();return '1';}}" +
                        "var lf=document.querySelector('.lf-shell .lf-topbar-left button,.lf-shell .lf-icon-btn');" +
                        "if(lf){lf.click();return '1';}" +
                        "return '0';" +
                        "})()"
                    webView.evaluateJavascript(js) { res ->
                        if (res != "\"1\"") {
                            // Use the navigation stack instead of WebView history so Back goes
                            // to the previous screen (e.g. video → Media list) rather than
                            // jumping straight to Home.
                            if (navStack.size > 1) {
                                navStack.removeAt(navStack.size - 1)
                                val prev = navStack.lastOrNull() ?: "/"
                                navigateToRoute(prev)
                            } else if (StreamingService.isMediaPlayingNow) {
                                // Exit to home screen without destroying WebView so background audio keeps playing.
                                moveTaskToBack(true)
                            } else {
                                isEnabled = false
                                onBackPressedDispatcher.onBackPressed()
                            }
                        }
                    }
                }
            },
        )
    }

    private fun requestNotificationPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            !hasPermission(Manifest.permission.POST_NOTIFICATIONS)
        ) {
            notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }

    private var mediaPermissionPrompted: Boolean = false

    private fun requestMediaPermissionsIfNeeded() {
        if (mediaPermissionPrompted || isDestroyed || isFinishing) return
        val missing = LocalMediaBridge.missingPermissions(this)
        if (missing.isNotEmpty()) {
            mediaPermissionPrompted = true
            localMediaPermissionLauncher.launch(missing)
            return
        }
        requestAllFilesAccessOnceIfNeeded()
    }

    private fun requestAllFilesAccessOnceIfNeeded() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        if (android.os.Environment.isExternalStorageManager()) return
        val prefs = getSharedPreferences("fastmojo_perms", MODE_PRIVATE)
        if (prefs.getBoolean("all_files_prompted", false)) return
        prefs.edit().putBoolean("all_files_prompted", true).apply()
        openAllFilesAccessSettings()
    }

    private fun openAllFilesAccessSettings() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        if (android.os.Environment.isExternalStorageManager()) return
        Toast.makeText(
            this,
            "Enable All files access to scan PDFs & Documents",
            Toast.LENGTH_LONG,
        ).show()
        val intent = Intent(
            android.provider.Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
            Uri.parse("package:$packageName"),
        ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val fallback = Intent(android.provider.Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        runCatching { startActivity(intent) }.onFailure { runCatching { startActivity(fallback) } }
    }

    private fun resolveMediaStoreUri(itemId: String): Pair<Uri, String>? {
        if (!LocalMediaBridge.isValidItemId(itemId)) return null
        val prefix = itemId.substringBefore('_')
        val rawId = itemId.substringAfter('_').toLongOrNull() ?: return null
        if (rawId < 0L) return null
        val collection = when (prefix) {
            "v" -> android.provider.MediaStore.Video.Media.EXTERNAL_CONTENT_URI
            "i" -> android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI
            else -> android.provider.MediaStore.Audio.Media.EXTERNAL_CONTENT_URI
        }
        val uri = android.content.ContentUris.withAppendedId(collection, rawId)
        val mime = contentResolver.getType(uri) ?: when (prefix) {
            "v" -> "video/*"
            "i" -> "image/*"
            else -> "audio/*"
        }
        return uri to mime
    }

    private fun resolveExternalMime(file: java.io.File, requestedMime: String): String {
        val ext = file.extension.lowercase()
        return requestedMime.takeIf { it.isNotBlank() }
            ?: android.webkit.MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)
            ?: when (ext) {
                "pdf" -> "application/pdf"
                "doc" -> "application/msword"
                "docx" -> "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                "xls" -> "application/vnd.ms-excel"
                "xlsx" -> "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                "ppt" -> "application/vnd.ms-powerpoint"
                "pptx" -> "application/vnd.openxmlformats-officedocument.presentationml.presentation"
                "csv" -> "text/csv"
                else -> "*/*"
            }
    }

    private fun shareFileInExternalApp(rawPath: String, requestedMime: String) {
        val file = java.io.File(rawPath)
        if (!file.exists() || !file.isFile) {
            Toast.makeText(this, "File not found on device", Toast.LENGTH_SHORT).show()
            return
        }
        val uri = runCatching {
            androidx.core.content.FileProvider.getUriForFile(
                this,
                "${packageName}.fileprovider",
                file
            )
        }.getOrElse {
            Toast.makeText(this, "Cannot share this file location", Toast.LENGTH_SHORT).show()
            return
        }
        val sendIntent = Intent(Intent.ACTION_SEND).apply {
            type = resolveExternalMime(file, requestedMime)
            putExtra(Intent.EXTRA_STREAM, uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        runCatching {
            startActivity(Intent.createChooser(sendIntent, "Share via"))
        }.onFailure {
            Toast.makeText(this, "Unable to open share sheet", Toast.LENGTH_SHORT).show()
        }
    }

    private fun printFileOrWebView(rawPath: String, requestedMime: String) {
        val printManager = getSystemService(android.content.Context.PRINT_SERVICE) as? android.print.PrintManager
        if (printManager == null) {
            Toast.makeText(this, "Print service unavailable", Toast.LENGTH_SHORT).show()
            return
        }
        val file = if (rawPath.isNotEmpty()) java.io.File(rawPath) else null
        val jobName = file?.name?.takeIf { it.isNotBlank() } ?: "FastMojoApp Document"
        val isPdf = file != null && file.exists() && file.isFile &&
            (file.extension.equals("pdf", ignoreCase = true) || requestedMime.equals("application/pdf", ignoreCase = true))

        if (isPdf && file != null) {
            val adapter = object : android.print.PrintDocumentAdapter() {
                override fun onLayout(
                    oldAttributes: android.print.PrintAttributes?,
                    newAttributes: android.print.PrintAttributes,
                    cancellationSignal: android.os.CancellationSignal?,
                    callback: LayoutResultCallback,
                    extras: android.os.Bundle?,
                ) {
                    if (cancellationSignal?.isCanceled == true) {
                        callback.onLayoutCancelled()
                        return
                    }
                    val info = android.print.PrintDocumentInfo.Builder(file.name)
                        .setContentType(android.print.PrintDocumentInfo.CONTENT_TYPE_DOCUMENT)
                        .setPageCount(android.print.PrintDocumentInfo.PAGE_COUNT_UNKNOWN)
                        .build()
                    callback.onLayoutFinished(info, true)
                }

                override fun onWrite(
                    pages: Array<out android.print.PageRange>?,
                    destination: android.os.ParcelFileDescriptor,
                    cancellationSignal: android.os.CancellationSignal?,
                    callback: WriteResultCallback,
                ) {
                    try {
                        java.io.FileInputStream(file).use { input ->
                            java.io.FileOutputStream(destination.fileDescriptor).use { output ->
                                input.copyTo(output)
                            }
                        }
                        if (cancellationSignal?.isCanceled == true) {
                            callback.onWriteCancelled()
                        } else {
                            callback.onWriteFinished(arrayOf(android.print.PageRange.ALL_PAGES))
                        }
                    } catch (e: Exception) {
                        callback.onWriteFailed(e.message)
                    }
                }
            }
            printManager.print(jobName, adapter, android.print.PrintAttributes.Builder().build())
        } else if (::webView.isInitialized) {
            val adapter = webView.createPrintDocumentAdapter(jobName)
            printManager.print(jobName, adapter, android.print.PrintAttributes.Builder().build())
        }
    }

    private fun openFileInExternalApp(rawPath: String, requestedMime: String) {
        val file = java.io.File(rawPath)
        if (!file.exists() || !file.isFile) {
            Toast.makeText(this, "File not found on device", Toast.LENGTH_SHORT).show()
            return
        }
        val uri = runCatching {
            androidx.core.content.FileProvider.getUriForFile(
                this,
                "${packageName}.fileprovider",
                file
            )
        }.getOrElse {
            Toast.makeText(this, "Cannot share this file location", Toast.LENGTH_SHORT).show()
            return
        }
        val ext = file.extension.lowercase()
        val resolvedMime = requestedMime.takeIf { it.isNotBlank() }
            ?: android.webkit.MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)
            ?: when (ext) {
                "doc" -> "application/msword"
                "docx" -> "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                "xls" -> "application/vnd.ms-excel"
                "xlsx" -> "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                "ppt" -> "application/vnd.ms-powerpoint"
                "pptx" -> "application/vnd.openxmlformats-officedocument.presentationml.presentation"
                "csv" -> "text/csv"
                else -> "*/*"
            }
        val viewIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, resolvedMime)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        runCatching {
            startActivity(Intent.createChooser(viewIntent, "Open with"))
        }.onFailure {
            Toast.makeText(this, "No app installed to open .$ext files", Toast.LENGTH_SHORT).show()
        }
    }

    private fun shareLocalMediaItem(itemId: String) {
        val (uri, mime) = resolveMediaStoreUri(itemId) ?: return
        val send = Intent(Intent.ACTION_SEND).apply {
            type = mime
            putExtra(Intent.EXTRA_STREAM, uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        runCatching {
            startActivity(Intent.createChooser(send, "Share via"))
        }.onFailure {
            Toast.makeText(this, "Unable to open share sheet", Toast.LENGTH_SHORT).show()
        }
    }

    private fun openLocalMediaInGoogleLens(itemId: String) {
        val (uri, mime) = resolveMediaStoreUri(itemId) ?: return
        val lensIntent = Intent(Intent.ACTION_SEND).apply {
            type = mime
            putExtra(Intent.EXTRA_STREAM, uri)
            setPackage("com.google.ar.lens")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        val googleAppIntent = Intent(Intent.ACTION_SEND).apply {
            type = mime
            putExtra(Intent.EXTRA_STREAM, uri)
            setPackage("com.google.android.googlequicksearchbox")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        val launchedLens = runCatching { startActivity(lensIntent) }.isSuccess
        if (launchedLens) return
        val launchedGoogle = runCatching { startActivity(googleAppIntent) }.isSuccess
        if (launchedGoogle) return
        // Graceful fallback to system chooser if Google Lens is not installed.
        Toast.makeText(this, "Google Lens not installed — choose an app", Toast.LENGTH_SHORT).show()
        shareLocalMediaItem(itemId)
    }

    private var pendingAudioTrack: Int = -1

    private fun openExoPlayer(url: String, positionMs: Long, audioTrack: Int = -1) {
        if (isDestroyed || isFinishing) return
        pendingAudioTrack = audioTrack
        val player = exoPlayer ?: ExoPlayer.Builder(this)
            .setRenderersFactory(DefaultRenderersFactory(this))
            .build().also { p ->
            p.addListener(object : Player.Listener {
                override fun onTracksChanged(tracks: Tracks) {
                    val wanted = pendingAudioTrack
                    if (wanted >= 0) {
                        val audioGroups = tracks.groups.filter { it.type == C.TRACK_TYPE_AUDIO }
                        if (wanted < audioGroups.size) {
                            pendingAudioTrack = -1
                            val group = audioGroups[wanted].mediaTrackGroup
                            p.trackSelectionParameters = p.trackSelectionParameters
                                .buildUpon()
                                .setOverrideForType(TrackSelectionOverride(group, 0))
                                .build()
                        }
                    }
                    dispatchExoTracksToWebView(tracks)
                }
            })
            exoPlayer = p
            exoPlayerView.player = p
        }
        exoPlayerView.visibility = View.VISIBLE
        requestedOrientation = android.content.pm.ActivityInfo.SCREEN_ORIENTATION_SENSOR
        setupExoPlayerGestures(player)
        player.setMediaItem(MediaItem.fromUri(url))
        if (positionMs > 0L) {
            player.seekTo(positionMs)
        }
        player.prepare()
        player.playWhenReady = true
    }

    private fun controlExoPlayer(action: String, value: Double) {
        val player = exoPlayer ?: return
        when (action) {
            "play" -> player.playWhenReady = true
            "pause" -> player.playWhenReady = false
            "seek" -> player.seekTo((value * 1000.0).toLong().coerceAtLeast(0L))
            "rate" -> if (value > 0.0) player.playbackParameters = PlaybackParameters(value.toFloat())
            "audio_track" -> {
                val targetIdx = value.toInt().coerceAtLeast(0)
                val audioGroups = player.currentTracks.groups.filter { it.type == C.TRACK_TYPE_AUDIO }
                if (targetIdx < audioGroups.size) {
                    val group = audioGroups[targetIdx].mediaTrackGroup
                    player.trackSelectionParameters = player.trackSelectionParameters
                        .buildUpon()
                        .setOverrideForType(TrackSelectionOverride(group, 0))
                        .build()
                }
            }
            "close" -> {
                player.playWhenReady = false
                player.stop()
                player.clearMediaItems()
                exoPlayerView.visibility = View.GONE
                requestedOrientation = android.content.pm.ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
                val lp = window.attributes
                lp.preferredRefreshRate = 0f
                window.attributes = lp
            }
            "aspect_ratio" -> cycleExoPlayerAspectRatio()
            "frame_rate" -> {
                val targetHz = if (value > 0.0) value.toFloat() else 0f
                val lp = window.attributes
                lp.preferredRefreshRate = targetHz
                window.attributes = lp
                val label = if (targetHz > 0f) "${targetHz.toInt()} Hz" else "Auto"
                exoShowGestureHud("Refresh: $label")
            }
            "volume" -> player.volume = (value / 100.0).coerceIn(0.0, 1.0).toFloat()
            "brightness" -> {
                val lp = window.attributes
                lp.screenBrightness = (value / 100.0).coerceIn(0.0, 1.0).toFloat()
                window.attributes = lp
            }
        }
    }

    /** Wire native touch gestures onto the ExoPlayer PlayerView so swipe gestures work
     *  when the hardware player is active (horizontal: seek, vertical: volume/brightness,
     *  double-tap: play/pause). */
    private fun setupExoPlayerGestures(player: ExoPlayer) {
        exoPlayerView.setOnTouchListener { _, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    exoGestureStartX = event.x
                    exoGestureStartY = event.y
                    exoGestureStartTime = event.eventTime
                    exoIsDragging = false
                    exoDragMode = null
                    val now = System.currentTimeMillis()
                    if (now - exoLastTapTime < 300L &&
                        abs(event.x - exoLastTapX) < 100f &&
                        abs(event.y - exoLastTapY) < 100f) {
                        // Double-tap -> play/pause
                        player.playWhenReady = !player.playWhenReady
                        exoShowGestureHud(if (player.playWhenReady) "Playing" else "Paused")
                        exoLastTapTime = 0
                        return@setOnTouchListener true
                    }
                    exoLastTapTime = now
                    exoLastTapX = event.x
                    exoLastTapY = event.y
                    false
                }
                MotionEvent.ACTION_MOVE -> {
                    if (!exoIsDragging) {
                        val dx = abs(event.x - exoGestureStartX)
                        val dy = abs(event.y - exoGestureStartY)
                        if (dx > 30f || dy > 30f) {
                            exoIsDragging = true
                            if (dx > dy) {
                                exoDragMode = "seek"
                            } else {
                                exoDragMode = if (event.rawX < resources.displayMetrics.widthPixels.toFloat() / 2f) "brightness" else "volume"
                            }
                            exoGestureStartVolume = player.volume
                            exoGestureStartBrightness = if (window.attributes.screenBrightness < 0f) 0.7f else window.attributes.screenBrightness
                        }
                    }
                    if (exoIsDragging) {
                        handleExoPlayerDrag(player, event)
                        true
                    } else {
                        false
                    }
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    if (exoIsDragging && exoDragMode == "seek") {
                        commitExoPlayerSeek(player, event.x)
                    }
                    exoIsDragging = false
                    exoDragMode = null
                    false
                }
                else -> false
            }
        }
    }

    private fun handleExoPlayerDrag(player: ExoPlayer, event: MotionEvent) {
        when (exoDragMode) {
            "volume" -> {
                val dy = exoGestureStartY - event.y
                val delta = dy / exoPlayerView.height.toFloat() * 2.0f
                val newVol = (exoGestureStartVolume + delta).coerceIn(0f, 1f)
                player.volume = newVol
                exoShowGestureHud("Volume ${(newVol * 100).toInt()}%")
            }
            "brightness" -> {
                val dy = exoGestureStartY - event.y
                val delta = dy / exoPlayerView.height.toFloat() * 2.0f
                var newBright = exoGestureStartBrightness + delta
                newBright = newBright.coerceIn(0.05f, 1.0f)
                val lp = window.attributes
                lp.screenBrightness = newBright
                window.attributes = lp
                exoShowGestureHud("Brightness ${(newBright * 100).toInt()}%")
            }
            "seek" -> {
                // Visual preview only; commit on ACTION_UP
                val dx = event.x - exoGestureStartX
                val duration = player.duration
                if (duration > 0 && exoPlayerView.width > 0) {
                    val dxSec = ((dx / exoPlayerView.width.toFloat()) * duration.toFloat()).toLong().coerceAtLeast(0L)
                    val target = (player.currentPosition + dxSec).coerceIn(0L, duration)
                    exoShowGestureHud("${fmtTime(target / 1000)} / ${fmtTime(duration / 1000)}")
                }
            }
        }
    }

    private fun commitExoPlayerSeek(player: ExoPlayer, endX: Float) {
        val dx = endX - exoGestureStartX
        val duration = player.duration
        if (duration > 0 && exoPlayerView.width > 0) {
            val dxSec = ((dx / exoPlayerView.width.toFloat()) * duration.toFloat()).toLong().coerceAtLeast(0L)
            val target = (player.currentPosition + dxSec).coerceIn(0L, duration)
            player.seekTo(target)
            exoShowGestureHud("${fmtTime(target / 1000)} / ${fmtTime(duration / 1000)}")
        }
    }

    /** Cycle through native aspect-ratio modes and exact presets (including 2.39:1 Scope). */
    private fun cycleExoPlayerAspectRatio() {
        exoAspectRatioIndex = (exoAspectRatioIndex + 1) % exoAspectModes.size
        val mode = exoAspectModes[exoAspectRatioIndex]
        exoPlayerView.applyAspectRatioOverride(mode.aspectRatio)
        exoPlayerView.resizeMode = mode.resizeMode
        exoShowGestureHud("Aspect: ${mode.label}")
    }

    private fun exoShowGestureHud(label: String) {
        runOnUiThread {
            Toast.makeText(this@MainActivity, label, Toast.LENGTH_SHORT).show()
        }
    }

    private fun fmtTime(sec: Long): String {
        val s = sec.coerceAtLeast(0L)
        return "${s / 60}:${s % 60}"
    }

    private fun dispatchExoTracksToWebView(tracks: Tracks) {
        val arr = org.json.JSONArray()
        var audioIdx = 0
        for (group in tracks.groups) {
            if (group.type != C.TRACK_TYPE_AUDIO) continue
            val fmt = group.mediaTrackGroup.getFormat(0)
            arr.put(
                JSONObject().apply {
                    put("audio_index", audioIdx)
                    put("stream_index", audioIdx)
                    put("language", fmt.language ?: "und")
                    put("title", fmt.label ?: "")
                    put("codec", (fmt.sampleMimeType ?: "").removePrefix("audio/").uppercase())
                    put("channels", fmt.channelCount.coerceAtLeast(0))
                },
            )
            audioIdx++
        }
        val js = "if (window.__fastmojo_native_tracks) window.__fastmojo_native_tracks(${arr});"
        webView.evaluateJavascript(js, null)
    }

    private var pendingIncomingRoute: String? = null

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingFileIntent(intent)
        val route = pendingIncomingRoute ?: return
        val port = serverPort
        if (port > 0 && !isDestroyed && !isFinishing) {
            pendingIncomingRoute = null
            runOnUiThread {
                webView.loadUrl("http://127.0.0.1:$port$route")
            }
        }
    }

    @Volatile
    private var pendingApkInstallPath: String? = null

    private fun launchDownloadedApkInstaller(rawPath: String) {
        val target = File(rawPath)
        val canonTarget = runCatching { target.canonicalFile }.getOrNull() ?: return
        val allowedRoots = listOfNotNull(
            runCatching { filesDir.canonicalFile }.getOrNull(),
            runCatching { cacheDir.canonicalFile }.getOrNull(),
        )
        val insideAllowed = allowedRoots.any { root ->
            canonTarget.path.startsWith(root.path + File.separator) || canonTarget.path == root.path
        }
        if (!insideAllowed || !canonTarget.isFile || !canonTarget.name.endsWith(".apk", ignoreCase = true)) {
            Toast.makeText(this, "Downloaded APK not found", Toast.LENGTH_SHORT).show()
            return
        }
        val isZipHeader = runCatching {
            if (canonTarget.length() < 4L) {
                false
            } else {
                canonTarget.inputStream().use { ins ->
                    val b = ByteArray(2)
                    ins.read(b) == 2 && b[0] == 0x50.toByte() && b[1] == 0x4B.toByte()
                }
            }
        }.getOrDefault(false)
        if (!isZipHeader) {
            Toast.makeText(this, "APK download incomplete — please retry update", Toast.LENGTH_LONG).show()
            return
        }
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O && !packageManager.canRequestPackageInstalls()) {
            pendingApkInstallPath = canonTarget.absolutePath
            Toast.makeText(this, "Allow Install unknown apps — installer will resume automatically", Toast.LENGTH_LONG).show()
            val settingsIntent = Intent(
                android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                android.net.Uri.parse("package:$packageName"),
            ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            runCatching { startActivity(settingsIntent) }
            return
        }
        pendingApkInstallPath = null
        val uri = androidx.core.content.FileProvider.getUriForFile(
            this,
            "${packageName}.fileprovider",
            canonTarget,
        )
        val installIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        runCatching { startActivity(installIntent) }.onFailure {
            Toast.makeText(this, "Unable to launch APK installer", Toast.LENGTH_SHORT).show()
        }
    }

    private fun handleIncomingFileIntent(incoming: Intent?) {
        if (incoming?.action != Intent.ACTION_VIEW) return
        val uri = incoming.data ?: return
        val mime = (incoming.type ?: contentResolver.getType(uri) ?: "").lowercase()
        val rawName = runCatching {
            contentResolver.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        }.getOrNull() ?: uri.lastPathSegment ?: "shared_document.pdf"
        val safeName = rawName.replace(Regex("[^A-Za-z0-9._ -]"), "_").trim().ifEmpty { "shared_document.pdf" }
        val uploadsDir = File(filesDir, "uploads").apply { mkdirs() }
        val dest = File(uploadsDir, safeName)
        val maxBytes = 100L * 1024L * 1024L
        Thread {
            val copied = runCatching {
                contentResolver.openInputStream(uri)?.use { input ->
                    dest.outputStream().use { output ->
                        val buf = ByteArray(16 * 1024)
                        var total = 0L
                        while (true) {
                            val n = input.read(buf)
                            if (n <= 0) break
                            total += n
                            if (total > maxBytes) error("File exceeds 100 MB limit")
                            output.write(buf, 0, n)
                        }
                    }
                } ?: error("Unable to open shared file")
                true
            }.getOrDefault(false)
            runOnUiThread {
                if (!isDestroyed && !isFinishing) {
                    if (copied) {
                        Toast.makeText(this, "Imported $safeName", Toast.LENGTH_SHORT).show()
                    } else {
                        Toast.makeText(this, "Could not import shared file", Toast.LENGTH_SHORT).show()
                    }
                }
            }
        }.start()
        if (mime.contains("pdf") || mime.contains("word") || safeName.endsWith(".pdf", true) || safeName.endsWith(".docx", true) || safeName.endsWith(".doc", true)) {
            pendingIncomingRoute = "/convert"
        }
    }

    companion object {
        internal const val NATIVE_BRIDGE_NAME = "FastMojoNative"
        internal const val SPLASH_MIN_DURATION_MS = 1800L
        internal const val SPLASH_PAGE_FALLBACK_MS = 4500L
        internal const val SPLASH_MAX_DURATION_MS = 8000L

        /** Maps JS brightness requests to WindowManager screenBrightness (negative/NaN resets to system). */
        internal fun normalizeScreenBrightness(raw: Float): Float {
            if (raw.isNaN() || raw < 0f) {
                return WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
            }
            return raw.coerceIn(0.05f, 1.0f)
        }

        /** Computes remaining splash dwell time so launch feels intentional without exceeding [minDurationMs]. */
        internal fun computeSplashHideDelayMs(elapsedMs: Long, minDurationMs: Long): Long {
            val safeElapsed = elapsedMs.coerceAtLeast(0L)
            val safeMin = minDurationMs.coerceAtLeast(0L)
            return (safeMin - safeElapsed).coerceAtLeast(0L)
        }

        /** Checks whether `(scheme, host, port)` matches the active local FastMojo origin. */
        internal fun isTrustedOrigin(
            scheme: String?,
            host: String?,
            port: Int,
            trustedPort: Int,
        ): Boolean {
            if (trustedPort <= 0) return false
            return scheme.equals("http", ignoreCase = true) &&
                host == "127.0.0.1" &&
                port == trustedPort
        }

        /** Parses [url] safely and checks whether it belongs to the trusted local server origin. */
        internal fun isTrustedPageUrl(url: String?, trustedPort: Int): Boolean {
            if (url.isNullOrBlank() || trustedPort <= 0) return false
            return runCatching {
                val parsed = java.net.URI(url)
                isTrustedOrigin(parsed.scheme, parsed.host, parsed.port, trustedPort)
            }.getOrDefault(false)
        }

        /**
         * Routes WebView top-level navigation strictly:
         * - `http://127.0.0.1:<trustedPort>` stays in WebView.
         * - `about:`, `data:`, `blob:`, `javascript:`, `file:` are blocked in WebView.
         * - All external URLs (`http`, `https`, `mailto`, `tel`, other LAN hosts/ports) open externally.
         */
        internal fun classifyNavigation(
            scheme: String?,
            host: String?,
            port: Int,
            trustedPort: Int,
        ): NavigationAction {
            if (isTrustedOrigin(scheme, host, port, trustedPort)) {
                return NavigationAction.ALLOW_IN_WEBVIEW
            }
            val lower = scheme?.lowercase().orEmpty()
            if (lower in setOf("about", "data", "blob", "javascript", "file", "")) {
                return NavigationAction.BLOCK_IN_WEBVIEW
            }
            return NavigationAction.OPEN_EXTERNAL
        }
    }
}
