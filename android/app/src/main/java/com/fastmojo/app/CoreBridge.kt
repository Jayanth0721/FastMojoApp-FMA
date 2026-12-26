package com.fastmojo.app

import java.util.concurrent.CopyOnWriteArraySet
import java.util.concurrent.atomic.AtomicReference

/**
 * JNI bridge between Kotlin Android shell and embedded Rust `libfastmojo_core.so`.
 *
 * Native library loading is deferred until [startLocalServer], [stopLocalServer],
 * [updateLanIp], or [disableProjectorFromNative] is invoked so pure-JVM unit tests can
 * exercise callback state without requiring an Android NDK `.so` on `java.library.path`.
 */
object CoreBridge {
    private val lock = Any()

    @Volatile
    private var nativeLoaded: Boolean = false

    @Volatile
    var isKeepAwakeActive: Boolean = false
        private set

    @Volatile
    var isUiAttached: Boolean = false
        private set

    private val keepAwakeListeners = CopyOnWriteArraySet<(Boolean) -> Unit>()
    private val ocrHandlerRef = AtomicReference<((String) -> String)?>(null)
    private val localFoldersHandlerRef = AtomicReference<(() -> String)?>(null)
    private val localFolderItemsHandlerRef = AtomicReference<((String) -> String)?>(null)
    private val localOpenFdHandlerRef = AtomicReference<((String) -> Int)?>(null)
    private val localPermRequestHandlerRef = AtomicReference<(() -> Unit)?>(null)
    private val localSidecarsHandlerRef = AtomicReference<((String) -> String)?>(null)
    private val localThumbHandlerRef = AtomicReference<((String) -> ByteArray)?>(null)

    /** Loads `libfastmojo_core.so` once before any JNI call. */
    fun ensureNativeLoaded() {
        if (nativeLoaded) return
        synchronized(lock) {
            if (!nativeLoaded) {
                System.loadLibrary("fastmojo_core")
                nativeLoaded = true
            }
        }
    }

    /** Tracks whether [MainActivity] is currently active so background service stop knows if server can stay alive. */
    fun setUiAttached(attached: Boolean) {
        isUiAttached = attached
    }

    /** Starts the embedded Axum server on `0.0.0.0:<preferredPort>` (or OS ephemeral port). */
    fun startLocalServer(rootDir: String, webDir: String, preferredPort: Int = 8765): Int {
        ensureNativeLoaded()
        return startServer(rootDir, webDir, preferredPort)
    }

    /** Stops the embedded Axum server cleanly and releases any active keep-awake state. */
    fun stopLocalServer() {
        if (!nativeLoaded) return
        stopServer()
    }

    /** Updates the cached device LAN IP returned by `/api/health`, Cast, and Movie Party links. */
    fun updateLanIp(ip: String) {
        if (!nativeLoaded) return
        setLanIp(ip)
    }

    /**
     * Synchronizes Rust `AppState.projector_enabled` / `keep_awake_active` when the user taps
     * "Stop Streaming" on the Android notification, and shuts down the embedded server if no UI
     * activity remains open.
     */
    fun stopProjectorFromService() {
        onProjectorKeepAwakeChanged(false)
        if (!nativeLoaded) return
        disableProjectorKeepAwake()
        if (!isUiAttached) {
            stopLocalServer()
        }
    }

    /** Registers a listener notified whenever Rust or user action toggles projector keep-awake. */
    fun registerKeepAwakeListener(listener: (Boolean) -> Unit) {
        keepAwakeListeners.add(listener)
    }

    /** Unregisters a previously registered keep-awake listener. */
    fun unregisterKeepAwakeListener(listener: (Boolean) -> Unit) {
        keepAwakeListeners.remove(listener)
    }

    /** Registers an optional on-device OCR handler invoked by Rust `PdfOcrHook` via JNI. */
    fun registerOcrHandler(handler: ((String) -> String)?) {
        ocrHandlerRef.set(handler)
    }

    /** Registers optional local `MediaStore` folder/stream handlers invoked by Rust via JNI. */
    fun registerLocalMediaHandlers(
        listFolders: (() -> String)?,
        listItems: ((String) -> String)?,
        openFd: ((String) -> Int)?,
        requestPermission: (() -> Unit)?,
        listSidecars: ((String) -> String)? = null,
        getThumb: ((String) -> ByteArray)? = null,
    ) {
        localFoldersHandlerRef.set(listFolders)
        localFolderItemsHandlerRef.set(listItems)
        localOpenFdHandlerRef.set(openFd)
        localPermRequestHandlerRef.set(requestPermission)
        localSidecarsHandlerRef.set(listSidecars)
        localThumbHandlerRef.set(getThumb)
    }

    /** Clears all registered keep-awake listeners (primarily for isolated JVM unit tests). */
    internal fun clearKeepAwakeListeners() {
        keepAwakeListeners.clear()
        ocrHandlerRef.set(null)
        localFoldersHandlerRef.set(null)
        localFolderItemsHandlerRef.set(null)
        localOpenFdHandlerRef.set(null)
        localPermRequestHandlerRef.set(null)
        localSidecarsHandlerRef.set(null)
        localThumbHandlerRef.set(null)
        isKeepAwakeActive = false
        isUiAttached = false
    }

    @JvmStatic
    external fun startServer(rootDir: String, webDir: String, preferredPort: Int): Int

    @JvmStatic
    external fun stopServer()

    @JvmStatic
    external fun setLanIp(ip: String)

    @JvmStatic
    external fun disableProjectorKeepAwake()

    /**
     * Invoked via JNI from Rust `KeepAwakeHook` (`android/core-rs/src/lib.rs`) when
     * Projector Mode or Movie Party keep-awake toggles.
     */
    @JvmStatic
    fun onProjectorKeepAwakeChanged(enabled: Boolean) {
        isKeepAwakeActive = enabled
        for (listener in keepAwakeListeners) {
            runCatching { listener(enabled) }
        }
    }

    /**
     * Invoked via JNI from Rust `PdfOcrHook` (`android/core-rs/src/lib.rs`) to perform
     * offline Google ML Kit OCR on a workspace-staged PNG image file.
     */
    @JvmStatic
    fun runOfflineOcr(imagePath: String): String {
        val handler = ocrHandlerRef.get() ?: return ""
        return runCatching { handler(imagePath) }.getOrDefault("")
    }

    @JvmStatic
    fun listLocalMediaFolders(): String {
        val handler = localFoldersHandlerRef.get()
            ?: return """{"supported":false,"permission_required":false,"folders":[]}"""
        return runCatching { handler() }
            .getOrDefault("""{"supported":false,"permission_required":false,"folders":[]}""")
    }

    @JvmStatic
    fun listLocalMediaFolderItems(folderId: String): String {
        val handler = localFolderItemsHandlerRef.get()
            ?: return """{"folder_id":"","folder_name":"","items":[]}"""
        return runCatching { handler(folderId) }
            .getOrDefault("""{"folder_id":"","folder_name":"","items":[]}""")
    }

    @JvmStatic
    fun openLocalMediaFd(itemId: String): Int {
        val handler = localOpenFdHandlerRef.get() ?: return -1
        return runCatching { handler(itemId) }.getOrDefault(-1)
    }

    @JvmStatic
    fun listLocalMediaSidecars(itemId: String): String {
        val handler = localSidecarsHandlerRef.get()
            ?: return """{"media_name":"","sidecars":[]}"""
        return runCatching { handler(itemId) }
            .getOrDefault("""{"media_name":"","sidecars":[]}""")
    }

    @JvmStatic
    fun getLocalMediaThumb(itemId: String): ByteArray {
        val handler = localThumbHandlerRef.get() ?: return ByteArray(0)
        return runCatching { handler(itemId) }.getOrDefault(ByteArray(0))
    }

    @JvmStatic
    fun requestLocalMediaPermission() {
        runCatching { localPermRequestHandlerRef.get()?.invoke() }
    }
}
