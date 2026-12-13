package com.fastmojo.app

import java.util.concurrent.CopyOnWriteArraySet

/**
 * JNI bridge between Kotlin Android shell and embedded Rust `libfastmojo_core.so`.
 *
 * Native library loading is deferred until [startLocalServer], [stopLocalServer], or
 * [updateLanIp] is invoked so pure-JVM unit tests can exercise callback state without
 * requiring an Android NDK `.so` on `java.library.path`.
 */
object CoreBridge {
    private val lock = Any()

    @Volatile
    private var nativeLoaded: Boolean = false

    @Volatile
    var isKeepAwakeActive: Boolean = false
        private set

    private val keepAwakeListeners = CopyOnWriteArraySet<(Boolean) -> Unit>()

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

    /** Registers a listener notified whenever Rust or user action toggles projector keep-awake. */
    fun registerKeepAwakeListener(listener: (Boolean) -> Unit) {
        keepAwakeListeners.add(listener)
    }

    /** Unregisters a previously registered keep-awake listener. */
    fun unregisterKeepAwakeListener(listener: (Boolean) -> Unit) {
        keepAwakeListeners.remove(listener)
    }

    /** Clears all registered keep-awake listeners (primarily for isolated JVM unit tests). */
    internal fun clearKeepAwakeListeners() {
        keepAwakeListeners.clear()
        isKeepAwakeActive = false
    }

    @JvmStatic
    external fun startServer(rootDir: String, webDir: String, preferredPort: Int): Int

    @JvmStatic
    external fun stopServer()

    @JvmStatic
    external fun setLanIp(ip: String)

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
}
