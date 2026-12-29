package com.fastmojo.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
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
    private var artworkBitmap: Bitmap? = null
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
                mediaActive = false
                mediaPlaying = false
                stopAndRelease(notifyRustStop = true)
                START_NOT_STICKY
            }
            ACTION_RELEASE_AND_STOP -> {
                dispatchState.requestKeepAwake(false)
                if (!mediaActive) {
                    stopAndRelease(notifyRustStop = false)
                    START_NOT_STICKY
                } else {
                    lockTracker.setKeepAwake(false)
                    refreshNotification()
                    START_STICKY
                }
            }
            ACTION_MEDIA_PREV -> {
                dispatchMediaCommand("prev", 0L)
                START_STICKY
            }
            ACTION_MEDIA_TOGGLE -> {
                dispatchMediaCommand("toggle", 0L)
                START_STICKY
            }
            ACTION_MEDIA_NEXT -> {
                dispatchMediaCommand("next", 0L)
                START_STICKY
            }
            ACTION_MEDIA_STOP -> {
                val fromNotification = intent.getBooleanExtra(EXTRA_FROM_NOTIFICATION, false)
                mediaActive = false
                mediaPlaying = false
                if (fromNotification) {
                    dispatchMediaCommand("stop", 0L)
                }
                if (!shouldKeepServiceAlive(dispatchState.desiredActive, false)) {
                    stopAndRelease(notifyRustStop = false)
                    START_NOT_STICKY
                } else {
                    refreshNotification()
                    START_STICKY
                }
            }
            ACTION_UPDATE_MEDIA -> {
                mediaActive = intent.getBooleanExtra(EXTRA_MEDIA_ACTIVE, false)
                mediaPlaying = intent.getBooleanExtra(EXTRA_MEDIA_PLAYING, false)
                mediaTitle = intent.getStringExtra(EXTRA_MEDIA_TITLE).orEmpty().ifBlank { getString(R.string.app_name) }
                mediaArtist = intent.getStringExtra(EXTRA_MEDIA_ARTIST).orEmpty()
                mediaPositionMs = intent.getLongExtra(EXTRA_MEDIA_POS_MS, 0L).coerceAtLeast(0L)
                mediaDurationMs = intent.getLongExtra(EXTRA_MEDIA_DUR_MS, 0L).coerceAtLeast(0L)
                val notification = buildNotification()
                if (mediaActive && mediaPlaying) {
                    ServiceCompat.startForeground(
                        this,
                        NOTIFICATION_ID,
                        notification,
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK,
                    )
                    lockTracker.setKeepAwake(true)
                    updateMediaSessionState(playing = true)
                    START_STICKY
                } else if (!shouldKeepServiceAlive(dispatchState.desiredActive, mediaActive)) {
                    stopAndRelease(notifyRustStop = false)
                    START_NOT_STICKY
                } else {
                    updateMediaSessionState(playing = mediaPlaying)
                    refreshNotification()
                    START_STICKY
                }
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
                if (!dispatchState.shouldContinueAfterStartForeground() && !mediaActive) {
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
        artworkBitmap?.recycle()
        artworkBitmap = null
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

    private fun getArtworkBitmap(): Bitmap? {
        if (artworkBitmap == null) {
            artworkBitmap = runCatching {
                BitmapFactory.decodeResource(resources, R.drawable.ic_launcher_foreground)
            }.getOrNull()
        }
        return artworkBitmap
    }

    private fun initMediaSession() {
        mediaSession = MediaSession(this, "FastMojoStreamingSession").apply {
            setCallback(object : MediaSession.Callback() {
                override fun onPlay() {
                    dispatchMediaCommand("play", 0L)
                }

                override fun onPause() {
                    dispatchMediaCommand("pause", 0L)
                }

                override fun onSkipToNext() {
                    dispatchMediaCommand("next", 0L)
                }

                override fun onSkipToPrevious() {
                    dispatchMediaCommand("prev", 0L)
                }

                override fun onSeekTo(pos: Long) {
                    dispatchMediaCommand("seek", (pos.coerceAtLeast(0L)) / 1000L)
                }

                override fun onStop() {
                    dispatchMediaCommand("stop", 0L)
                }
            })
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
        val title = if (mediaActive) mediaTitle else getString(R.string.app_name)
        val artist = if (mediaActive) mediaArtist else getString(R.string.streaming_channel_name)
        val metaBuilder = MediaMetadata.Builder()
            .putString(MediaMetadata.METADATA_KEY_TITLE, title)
            .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
        if (mediaActive && mediaDurationMs > 0L) {
            metaBuilder.putLong(MediaMetadata.METADATA_KEY_DURATION, mediaDurationMs)
        }
        if (mediaActive) {
            getArtworkBitmap()?.let { bmp ->
                metaBuilder.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, bmp)
            }
        }
        session.setMetadata(metaBuilder.build())

        val stateCode = when {
            playing -> PlaybackState.STATE_PLAYING
            mediaActive -> PlaybackState.STATE_PAUSED
            else -> PlaybackState.STATE_STOPPED
        }
        val actions = if (mediaActive) {
            PlaybackState.ACTION_PLAY or
                PlaybackState.ACTION_PAUSE or
                PlaybackState.ACTION_PLAY_PAUSE or
                PlaybackState.ACTION_SKIP_TO_NEXT or
                PlaybackState.ACTION_SKIP_TO_PREVIOUS or
                PlaybackState.ACTION_SEEK_TO or
                PlaybackState.ACTION_STOP
        } else {
            PlaybackState.ACTION_STOP or PlaybackState.ACTION_PAUSE
        }
        val pos = if (mediaActive) mediaPositionMs else PlaybackState.PLAYBACK_POSITION_UNKNOWN
        val state = PlaybackState.Builder()
            .setActions(actions)
            .setState(stateCode, pos, if (playing) 1.0f else 0f)
            .build()
        session.setPlaybackState(state)
        session.isActive = playing || mediaActive
    }

    private fun refreshNotification() {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        nm.notify(NOTIFICATION_ID, buildNotification())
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

        if (mediaActive) {
            fun svcPending(reqCode: Int, action: String): PendingIntent {
                val i = Intent(this, StreamingService::class.java).apply { this.action = action }
                return PendingIntent.getService(
                    this,
                    reqCode,
                    i,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
            }
            val toggleIcon = if (mediaPlaying) {
                android.R.drawable.ic_media_pause
            } else {
                android.R.drawable.ic_media_play
            }
            val builder = Notification.Builder(this, CHANNEL_ID)
                .setSmallIcon(R.drawable.ic_stat_stream)
                .setContentTitle(mediaTitle.ifBlank { getString(R.string.app_name) })
                .setContentText(mediaArtist.ifBlank { getString(R.string.app_name) })
                .setOngoing(mediaPlaying)
                .setOnlyAlertOnce(true)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setContentIntent(contentPending)
                .addAction(
                    Notification.Action.Builder(
                        android.R.drawable.ic_media_previous,
                        "Previous",
                        svcPending(11, ACTION_MEDIA_PREV),
                    ).build(),
                )
                .addAction(
                    Notification.Action.Builder(
                        toggleIcon,
                        if (mediaPlaying) "Pause" else "Play",
                        svcPending(12, ACTION_MEDIA_TOGGLE),
                    ).build(),
                )
                .addAction(
                    Notification.Action.Builder(
                        android.R.drawable.ic_media_next,
                        "Next",
                        svcPending(13, ACTION_MEDIA_NEXT),
                    ).build(),
                )
                .addAction(
                    Notification.Action.Builder(
                        android.R.drawable.ic_menu_close_clear_cancel,
                        "Close",
                        PendingIntent.getService(
                            this,
                            14,
                            Intent(this, StreamingService::class.java).apply {
                                action = ACTION_MEDIA_STOP
                                putExtra(EXTRA_FROM_NOTIFICATION, true)
                            },
                            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                        ),
                    ).build(),
                )
            getArtworkBitmap()?.let { builder.setLargeIcon(it) }
            val style = Notification.MediaStyle()
                .setShowActionsInCompactView(0, 1, 2)
            mediaSession?.sessionToken?.let { style.setMediaSession(it) }
            builder.setStyle(style)
            return builder.build()
        }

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
        const val ACTION_UPDATE_MEDIA = "com.fastmojo.app.ACTION_UPDATE_MEDIA"
        const val ACTION_MEDIA_PREV = "com.fastmojo.app.ACTION_MEDIA_PREV"
        const val ACTION_MEDIA_TOGGLE = "com.fastmojo.app.ACTION_MEDIA_TOGGLE"
        const val ACTION_MEDIA_NEXT = "com.fastmojo.app.ACTION_MEDIA_NEXT"
        const val ACTION_MEDIA_STOP = "com.fastmojo.app.ACTION_MEDIA_STOP"
        const val EXTRA_MEDIA_ACTIVE = "media_active"
        const val EXTRA_MEDIA_PLAYING = "media_playing"
        const val EXTRA_MEDIA_TITLE = "media_title"
        const val EXTRA_MEDIA_ARTIST = "media_artist"
        const val EXTRA_MEDIA_POS_MS = "media_pos_ms"
        const val EXTRA_MEDIA_DUR_MS = "media_dur_ms"
        const val EXTRA_FROM_NOTIFICATION = "from_notification"

        private val dispatchState = ServiceDispatchState()

        @Volatile
        private var mediaActive = false

        @Volatile
        private var mediaPlaying = false

        @Volatile
        private var mediaTitle = ""

        @Volatile
        private var mediaArtist = ""

        @Volatile
        private var mediaPositionMs = 0L

        @Volatile
        private var mediaDurationMs = 0L

        @Volatile
        private var mediaCommandListener: ((String, Long) -> Unit)? = null

        val isServiceRunning: Boolean
            get() = dispatchState.serviceRunning

        val isMediaPlayingNow: Boolean
            get() = mediaActive && mediaPlaying

        /** Returns true while either projector keep-awake or active audio playback needs the service. */
        internal fun shouldKeepServiceAlive(projectorActive: Boolean, audioActive: Boolean): Boolean =
            projectorActive || audioActive

        fun setMediaCommandListener(listener: ((String, Long) -> Unit)?) {
            mediaCommandListener = listener
        }

        private fun dispatchMediaCommand(command: String, positionSec: Long) {
            mediaCommandListener?.invoke(command, positionSec)
        }

        /** Updates native lock-screen / OEM Dynamic Island media card via platform MediaStyle. */
        fun updateMediaPlayback(
            context: Context,
            active: Boolean,
            playing: Boolean,
            title: String,
            artist: String,
            positionMs: Long,
            durationMs: Long,
        ) {
            val appCtx = context.applicationContext
            if (!active) {
                if (!dispatchState.serviceRunning) {
                    mediaActive = false
                    mediaPlaying = false
                    return
                }
                val stopIntent = Intent(appCtx, StreamingService::class.java).apply {
                    action = ACTION_MEDIA_STOP
                }
                runCatching { appCtx.startService(stopIntent) }
                return
            }
            val intent = Intent(appCtx, StreamingService::class.java).apply {
                action = ACTION_UPDATE_MEDIA
                putExtra(EXTRA_MEDIA_ACTIVE, true)
                putExtra(EXTRA_MEDIA_PLAYING, playing)
                putExtra(EXTRA_MEDIA_TITLE, title)
                putExtra(EXTRA_MEDIA_ARTIST, artist)
                putExtra(EXTRA_MEDIA_POS_MS, positionMs.coerceAtLeast(0L))
                putExtra(EXTRA_MEDIA_DUR_MS, durationMs.coerceAtLeast(0L))
            }
            if (playing && !dispatchState.serviceRunning) {
                runCatching { ContextCompat.startForegroundService(appCtx, intent) }
            } else if (dispatchState.serviceRunning) {
                runCatching { appCtx.startService(intent) }
            }
        }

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
