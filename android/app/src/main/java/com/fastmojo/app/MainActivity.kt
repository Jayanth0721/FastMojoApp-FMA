package com.fastmojo.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import android.webkit.CookieManager
import android.webkit.DownloadListener
import android.webkit.JavascriptInterface
import android.webkit.MimeTypeMap
import android.webkit.PermissionRequest
import android.webkit.URLUtil
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Toast
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Executors

/**
 * Native Android `WebView` host launching the embedded Rust HTTP server + offline Dioxus UI.
 *
 * Bridges `<input type="file">` (via SAF), `DownloadListener` / `blob:` downloads (via
 * `MediaStore.Downloads`), `navigator.share` (via Android Share Sheet), and Projector Keep-Awake.
 */
class MainActivity : AppCompatActivity() {

    private lateinit var webView: WebView
    private val ioExecutor = Executors.newCachedThreadPool()

    private var fileUploadCallback: ValueCallback<Array<Uri>>? = null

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
    ) { /* Foreground notification remains functional when granted or falls back gracefully. */ }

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

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        webView = WebView(this)
        setContentView(webView)
        configureWebView()
        registerBackNavigation()
        requestNotificationPermissionIfNeeded()

        CoreBridge.registerKeepAwakeListener(keepAwakeListener)
        bootLocalCoreAndLoad()
    }

    override fun onResume() {
        super.onResume()
        ioExecutor.execute {
            val ip = ShareCastBridge.getDeviceLanIp(applicationContext)
            CoreBridge.updateLanIp(ip)
        }
    }

    override fun onDestroy() {
        CoreBridge.unregisterKeepAwakeListener(keepAwakeListener)
        fileUploadCallback?.onReceiveValue(null)
        fileUploadCallback = null
        webView.removeJavascriptInterface("FastMojoNative")
        webView.destroy()

        if (isFinishing && !CoreBridge.isKeepAwakeActive) {
            StreamingService.setKeepAwake(applicationContext, false)
            CoreBridge.stopLocalServer()
        }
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
            mixedContentMode = WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE
            useWideViewPort = true
            loadWithOverviewMode = true
        }

        webView.addJavascriptInterface(NativeWebBridge(), "FastMojoNative")

        webView.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?): Boolean {
                val uri = request?.url ?: return false
                val scheme = uri.scheme?.lowercase().orEmpty()
                if (scheme == "about" || scheme == "blob" || scheme == "data") {
                    return false
                }
                val host = uri.host?.lowercase().orEmpty()
                val isLocalHttp = (scheme == "http" || scheme == "https") &&
                    ShareCastBridge.isPrivateLanHost(host)
                if (isLocalHttp) {
                    return false
                }
                return runCatching {
                    startActivity(Intent(Intent.ACTION_VIEW, uri))
                    true
                }.getOrDefault(false)
            }

            override fun onPageFinished(view: WebView?, url: String?) {
                super.onPageFinished(view, url)
                injectNativeWebShims()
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
                val host = req.origin?.host?.lowercase().orEmpty()
                if (host == "127.0.0.1" || host == "localhost") {
                    req.grant(req.resources)
                } else {
                    req.deny()
                }
            }
        }

        webView.setDownloadListener(DownloadListener { url, userAgent, contentDisposition, mimeType, _ ->
            handleDownloadRequest(url, userAgent, contentDisposition, mimeType)
        })
    }

    private fun buildSafPickerIntent(params: WebChromeClient.FileChooserParams?): Intent {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
        }
        if (params?.mode == WebChromeClient.FileChooserParams.MODE_OPEN_MULTIPLE) {
            intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }
        val mimeList = resolveAcceptMimeTypes(params?.acceptTypes)
        if (mimeList.isNotEmpty()) {
            intent.putExtra(Intent.EXTRA_MIME_TYPES, mimeList)
        }
        return intent
    }

    private fun resolveAcceptMimeTypes(acceptTypes: Array<String>?): Array<String> {
        if (acceptTypes.isNullOrEmpty()) return emptyArray()
        val mimeMap = MimeTypeMap.getSingleton()
        val resolved = LinkedHashSet<String>()
        for (raw in acceptTypes) {
            for (token in raw.split(',')) {
                val entry = token.trim()
                if (entry.isEmpty() || entry == "*/*") continue
                if (entry.contains('/')) {
                    resolved.add(entry)
                } else if (entry.startsWith('.')) {
                    val ext = entry.removePrefix(".").lowercase()
                    val mapped = mimeMap.getMimeTypeFromExtension(ext)
                    if (!mapped.isNullOrBlank()) {
                        resolved.add(mapped)
                    } else {
                        return emptyArray()
                    }
                }
            }
        }
        return resolved.toTypedArray()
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
                val js = """
                    (async function() {
                        try {
                            const resp = await fetch(${JSONObject.quote(url)});
                            const blob = await resp.blob();
                            const reader = new FileReader();
                            reader.onloadend = function() {
                                if (window.FastMojoNative && reader.result) {
                                    window.FastMojoNative.saveDataUrl(
                                        ${JSONObject.quote(suggestedName)},
                                        blob.type || ${JSONObject.quote(mimeType ?: "application/octet-stream")},
                                        reader.result
                                    );
                                }
                            };
                            reader.readAsDataURL(blob);
                        } catch (e) {}
                    })();
                """.trimIndent()
                webView.evaluateJavascript(js, null)
            }
            url.startsWith("data:") -> {
                ioExecutor.execute {
                    val saved = runCatching {
                        ShareCastBridge.saveDataUrlToDownloads(applicationContext, suggestedName, mimeType, url)
                    }.getOrNull()
                    notifyDownloadResult(suggestedName, saved != null)
                }
            }
            else -> {
                ioExecutor.execute {
                    val saved = downloadHttpToDownloads(url, userAgent, suggestedName, mimeType)
                    notifyDownloadResult(suggestedName, saved)
                }
            }
        }
    }

    private fun downloadHttpToDownloads(
        url: String,
        userAgent: String,
        fileName: String,
        mimeType: String?,
    ): Boolean {
        val parsed = runCatching { Uri.parse(url) }.getOrNull() ?: return false
        val host = parsed.host.orEmpty()
        if (!ShareCastBridge.isPrivateLanHost(host)) return false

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
            val msg = if (ok) "Saved to Downloads: $fileName" else "Download failed: $fileName"
            Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
        }
    }

    private fun injectNativeWebShims() {
        val js = """
            (function() {
                if (window.FastMojoNative && !navigator.share) {
                    navigator.share = async function(data) {
                        const d = data || {};
                        window.FastMojoNative.shareLink(d.title || '', d.text || '', d.url || '');
                    };
                }
            })();
        """.trimIndent()
        webView.evaluateJavascript(js, null)
    }

    private fun bootLocalCoreAndLoad() {
        ioExecutor.execute {
            val webDir = runCatching {
                WebAssetExtractor.extractWebAssets(applicationContext, BuildConfig.VERSION_NAME)
            }.getOrNull()
            val port = runCatching {
                CoreBridge.startLocalServer(
                    rootDir = filesDir.absolutePath,
                    webDir = webDir?.absolutePath.orEmpty(),
                    preferredPort = 8765,
                )
            }.getOrDefault(-1)

            if (port > 0) {
                val lanIp = ShareCastBridge.getDeviceLanIp(applicationContext)
                CoreBridge.updateLanIp(lanIp)
                runOnUiThread {
                    if (!isDestroyed) {
                        webView.loadUrl("http://127.0.0.1:$port/")
                    }
                }
            } else {
                runOnUiThread {
                    if (!isDestroyed) {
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

    private fun registerBackNavigation() {
        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    if (::webView.isInitialized && webView.canGoBack()) {
                        webView.goBack()
                    } else {
                        isEnabled = false
                        onBackPressedDispatcher.onBackPressed()
                    }
                }
            },
        )
    }

    private fun requestNotificationPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                this,
                Manifest.permission.POST_NOTIFICATIONS,
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) {
                notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
    }

    /** JavaScript interface exposed as `window.FastMojoNative` inside the local origin WebView. */
    private inner class NativeWebBridge {
        @JavascriptInterface
        fun shareLink(title: String, text: String, url: String) {
            runOnUiThread {
                ShareCastBridge.shareTextOrUrl(this@MainActivity, title, text, url)
            }
        }

        @JavascriptInterface
        fun saveDataUrl(filename: String, mimeType: String, dataUrl: String): Boolean {
            val safeName = ShareCastBridge.sanitizeDisplayName(filename)
            val saved = runCatching {
                ShareCastBridge.saveDataUrlToDownloads(applicationContext, safeName, mimeType, dataUrl) != null
            }.getOrDefault(false)
            notifyDownloadResult(safeName, saved)
            return saved
        }
    }
}
