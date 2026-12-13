package com.fastmojo.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import java.util.concurrent.Executors

/**
 * Foreground `mediaPlayback` service keeping local HTTP streams, Wireless Cast, and Movie Party
 * sockets alive when the screen turns off or the user switches apps.
 */
class StreamingService : Service() {

    enum class DispatchAction {
        START_FOREGROUND_SERVICE,
        SEND_STOP_ACTION,
        NO_OP,
    }

    /**
     * Pure-JVM testable state machine ensuring WakeLock and WifiLock acquisitions are idempotent,
     * re-acquire cleanly if the OS auto-releases a timed-out WakeLock, and release both locks
     * cleanly when streaming stops.
     */
    class KeepAwakeTracker(
        private val onAcquire: () -> Unit = {},
        private val onRelease: () -> Unit = {},
        private val isOsLockHeld: (() -> Boolean)? = null,
    ) {
        var wakeLockHeld: Boolean = false
            private set
        var wifiLockHeld: Boolean = false
            private set
        var acquireCount: Int = 0
            private set
        var releaseCount: Int = 0
            private set

        @Synchronized
        fun setKeepAwake(enabled: Boolean): Boolean {
            val osHeld = isOsLockHeld?.invoke() ?: true
            val effectivelyHeld = wakeLockHeld && osHeld
            if (enabled && !effectivelyHeld) {
                if (wakeLockHeld && !osHeld) {
                    // OS timed out one or both locks; clean up before re-acquiring.
                    onRelease()
                }
                onAcquire()
                wakeLockHeld = true
                wifiLockHeld = true
                acquireCount++
                return true
            } else if (!enabled && (wakeLockHeld || (isOsLockHeld?.invoke() == true))) {
                onRelease()
                wakeLockHeld = false
                wifiLockHeld = false
                releaseCount++
                return true
            }
            return false
        }
    }

    /**
     * Coordinates `setKeepAwake(true/false)` dispatch against service lifecycle so rapid
     * enable -> disable transitions before `onCreate()` never leave a stuck WakeLock or
     * crash with `ForegroundServiceDidNotStartInTimeException`.
     */
    class ServiceDispatchState {
        var desiredActive: Boolean = false
            private set
        var serviceRunning: Boolean = false
            private set

        @Synchronized
        fun requestKeepAwake(enabled: Boolean): DispatchAction {
            desiredActive = enabled
            return when {
                enabled -> DispatchAction.START_FOREGROUND_SERVICE
                serviceRunning -> DispatchAction.SEND_STOP_ACTION
                else -> DispatchAction.NO_OP
            }
        }

        @Synchronized
        fun onServiceCreated() {
            serviceRunning = true
        }

        @Synchronized
        fun shouldContinueAfterStartForeground(): Boolean = desiredActive

        @Synchronized
        fun onServiceDestroyed() {
            serviceRunning = false
        }
    }

    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var mediaSession: MediaSession? = null
    private val jniExecutor = Executors.newSingleThreadExecutor()

    private val lockTracker = KeepAwakeTracker(
        onAcquire = ::acquireSystemLocks,
        onRelease = ::releaseSystemLocks,
        isOsLockHeld = {
            val wlOk = wakeLock == null || wakeLock?.isHeld == true
            val wflOk = wifiLock == null || wifiLock?.isHeld == true
            (wakeLock != null || wifiLock != null) && wlOk && wflOk
        },
    )

    override fun onCreate() {
        super.onCreate()
        dispatchState.onServiceCreated()
        ensureNotificationChannel()
        initMediaSession()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        return when (intent?.action) {
            ACTION_STOP_FROM_NOTIFICATION -> {
                dispatchState.requestKeepAwake(false)
                stopAndRelease(notifyRustStop = true)
                START_NOT_STICKY
            }
            ACTION_RELEASE_AND_STOP -> {
                dispatchState.requestKeepAwake(false)
                stopAndRelease(notifyRustStop = false)
                START_NOT_STICKY
            }
            else -> {
                // Always enter foreground immediately to satisfy Android 8+ startForegroundService contract.
                val notification = buildNotification()
                ServiceCompat.startForeground(
                    this,
                    NOTIFICATION_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK,
                )
                if (!dispatchState.shouldContinueAfterStartForeground()) {
                    stopAndRelease(notifyRustStop = false)
                    START_NOT_STICKY
                } else {
                    lockTracker.setKeepAwake(true)
                    updateMediaSessionState(playing = true)
                    START_STICKY
                }
            }
        }
    }

    override fun onDestroy() {
        dispatchState.onServiceDestroyed()
        lockTracker.setKeepAwake(false)
        updateMediaSessionState(playing = false)
        mediaSession?.release()
        mediaSession = null
        jniExecutor.shutdown()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun stopAndRelease(notifyRustStop: Boolean) {
        lockTracker.setKeepAwake(false)
        updateMediaSessionState(playing = false)
        if (notifyRustStop) {
            jniExecutor.execute {
                CoreBridge.stopProjectorFromService()
            }
        }
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun acquireSystemLocks() {
        val powerMgr = getSystemService(Context.POWER_SERVICE) as? PowerManager
        if (wakeLock == null && powerMgr != null) {
            wakeLock = powerMgr.newWakeLock(
                PowerManager.PARTIAL_WAKE_LOCK,
                "FastMojoApp:StreamingWakeLock",
            ).apply {
                setReferenceCounted(false)
            }
        }
        wakeLock?.let { wl ->
            if (!wl.isHeld) {
                // 12-hour bounded acquire avoids Android Lint WakeLockTimeout warnings;
                // KeepAwakeTracker checks actual OS isHeld so expiry is recovered cleanly.
                wl.acquire(12 * 60 * 60 * 1000L)
            }
        }

        val wifiMgr = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
        if (wifiLock == null && wifiMgr != null) {
            val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                WifiManager.WIFI_MODE_FULL_LOW_LATENCY
            } else {
                @Suppress("DEPRECATION")
                WifiManager.WIFI_MODE_FULL_HIGH_PERF
            }
            wifiLock = wifiMgr.createWifiLock(mode, "FastMojoApp:StreamingWifiLock").apply {
                setReferenceCounted(false)
            }
        }
        wifiLock?.let { wfl ->
            if (!wfl.isHeld) {
                wfl.acquire()
            }
        }
    }

    private fun releaseSystemLocks() {
        wakeLock?.let { wl ->
            if (wl.isHeld) {
                runCatching { wl.release() }
            }
        }
        wifiLock?.let { wfl ->
            if (wfl.isHeld) {
                runCatching { wfl.release() }
            }
        }
    }

    private fun initMediaSession() {
        mediaSession = MediaSession(this, "FastMojoStreamingSession").apply {
            setMetadata(
                MediaMetadata.Builder()
                    .putString(MediaMetadata.METADATA_KEY_TITLE, getString(R.string.app_name))
                    .putString(MediaMetadata.METADATA_KEY_ARTIST, getString(R.string.streaming_channel_name))
                    .build(),
            )
            isActive = true
        }
    }

    private fun updateMediaSessionState(playing: Boolean) {
        val session = mediaSession ?: return
        val stateCode = if (playing) PlaybackState.STATE_PLAYING else PlaybackState.STATE_STOPPED
        val state = PlaybackState.Builder()
            .setActions(PlaybackState.ACTION_STOP or PlaybackState.ACTION_PAUSE)
            .setState(stateCode, PlaybackState.PLAYBACK_POSITION_UNKNOWN, 1.0f)
            .build()
        session.setPlaybackState(state)
        session.isActive = playing
    }

    private fun ensureNotificationChannel() {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        if (nm.getNotificationChannel(CHANNEL_ID) == null) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                getString(R.string.streaming_channel_name),
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = getString(R.string.streaming_channel_desc)
                setShowBadge(false)
            }
            nm.createNotificationChannel(channel)
        }
    }

    private fun buildNotification(): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val contentPending = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val stopIntent = Intent(this, StreamingService::class.java).apply {
            action = ACTION_STOP_FROM_NOTIFICATION
        }
        val stopPending = PendingIntent.getService(
            this,
            1,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_stream)
            .setContentTitle(getString(R.string.streaming_notif_title))
            .setContentText(getString(R.string.streaming_notif_text))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(contentPending)
            .addAction(0, getString(R.string.streaming_action_stop), stopPending)
            .build()
    }

    companion object {
        const val CHANNEL_ID = "fastmojo_streaming"
        const val NOTIFICATION_ID = 3231
        const val ACTION_START_STREAMING = "com.fastmojo.app.ACTION_START_STREAMING"
        const val ACTION_STOP_FROM_NOTIFICATION = "com.fastmojo.app.ACTION_STOP_FROM_NOTIFICATION"
        const val ACTION_RELEASE_AND_STOP = "com.fastmojo.app.ACTION_RELEASE_AND_STOP"

        private val dispatchState = ServiceDispatchState()

        val isServiceRunning: Boolean
            get() = dispatchState.serviceRunning

        /**
         * Starts or stops [StreamingService] cleanly without racing `startForegroundService()`
         * against immediate cancellation or triggering `ForegroundServiceDidNotStartInTimeException`.
         */
        fun setKeepAwake(context: Context, enabled: Boolean) {
            val appCtx = context.applicationContext
            when (dispatchState.requestKeepAwake(enabled)) {
                DispatchAction.START_FOREGROUND_SERVICE -> {
                    val intent = Intent(appCtx, StreamingService::class.java).apply {
                        action = ACTION_START_STREAMING
                    }
                    runCatching { ContextCompat.startForegroundService(appCtx, intent) }
                }
                DispatchAction.SEND_STOP_ACTION -> {
                    val stopIntent = Intent(appCtx, StreamingService::class.java).apply {
                        action = ACTION_RELEASE_AND_STOP
                    }
                    runCatching { appCtx.startService(stopIntent) }.onFailure {
                        runCatching { appCtx.stopService(Intent(appCtx, StreamingService::class.java)) }
                    }
                }
                DispatchAction.NO_OP -> Unit
            }
        }
    }
}
