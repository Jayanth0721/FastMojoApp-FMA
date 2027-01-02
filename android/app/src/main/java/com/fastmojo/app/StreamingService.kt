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
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import org.json.JSONArray
import org.json.JSONObject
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

    private data class AudioQueueItem(
        val url: String,
        val title: String,
        val artist: String,
    )

    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var mediaSession: MediaSession? = null
    private var appLogoBitmap: Bitmap? = null
    private var artworkBitmap: Bitmap? = null
    private var artworkRequestKey: String = ""
    private var audioPlayer: ExoPlayer? = null
    private var audioQueue: List<AudioQueueItem> = emptyList()
    private var audioQueueIndex: Int = -1
    private var currentAudioUrl: String = ""
    private var currentServerPort: Int = -1
    private val mainHandler = Handler(Looper.getMainLooper())
    private val jniExecutor = Executors.newSingleThreadExecutor()

    private val audioTickRunnable = object : Runnable {
        override fun run() {
            val p = audioPlayer ?: return
            if (isNativeAudioActive && p.isPlaying) {
                mediaPositionMs = p.currentPosition.coerceAtLeast(0L)
                val dur = p.duration
                if (dur > 0L && dur != C.TIME_UNSET) {
                    mediaDurationMs = dur
                }
                emitAudioState(event = "tick")
                mainHandler.postDelayed(this, 800L)
            }
        }
    }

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
                if (isNativeAudioActive && audioPlayer != null) {
                    stepNativeAudio(-1)
                } else {
                    dispatchMediaCommand("prev", 0L)
                }
                START_STICKY
            }
            ACTION_MEDIA_TOGGLE -> {
                if (isNativeAudioActive && audioPlayer != null) {
                    toggleNativeAudio()
                } else {
                    dispatchMediaCommand("toggle", 0L)
                }
                START_STICKY
            }
            ACTION_MEDIA_NEXT -> {
                if (isNativeAudioActive && audioPlayer != null) {
                    stepNativeAudio(1)
                } else {
                    dispatchMediaCommand("next", 0L)
                }
                START_STICKY
            }
            ACTION_MEDIA_STOP -> {
                val fromNotification = intent.getBooleanExtra(EXTRA_FROM_NOTIFICATION, false)
                stopNativeAudio(clearQueue = true)
                mediaActive = false
                mediaPlaying = false
                if (fromNotification) {
                    dispatchMediaCommand("stop", 0L)
                    emitAudioState(event = "stop")
                }
                if (!shouldKeepServiceAlive(dispatchState.desiredActive, false)) {
                    stopAndRelease(notifyRustStop = false)
                    START_NOT_STICKY
                } else {
                    refreshNotification()
                    START_STICKY
                }
            }
            ACTION_NATIVE_AUDIO -> {
                handleNativeAudioIntent(intent)
                if (isNativeAudioActive || dispatchState.desiredActive || mediaActive) {
                    START_STICKY
                } else {
                    stopAndRelease(notifyRustStop = false)
                    START_NOT_STICKY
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

    override fun onTaskRemoved(rootIntent: Intent?) {
        // Keep foreground playback alive when user swipes the app from Recents.
        if (!isNativeAudioActive && !dispatchState.desiredActive && !mediaActive) {
            stopAndRelease(notifyRustStop = false)
        }
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        mainHandler.removeCallbacksAndMessages(null)
        releaseAudioPlayer()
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

    private fun getFallbackLogoBitmap(): Bitmap? {
        if (appLogoBitmap == null) {
            appLogoBitmap = runCatching {
                BitmapFactory.decodeResource(resources, R.drawable.ic_launcher_foreground)
            }.getOrNull()
        }
        return appLogoBitmap
    }

    private fun getArtworkBitmap(): Bitmap? = artworkBitmap ?: getFallbackLogoBitmap()

    /**
     * Loads embedded cover art for the currently playing local MediaStore audio item off the
     * main thread and refreshes the notification + MediaSession once available. Falls back to
     * the app logo while loading or when the file has no embedded picture.
     */
    private fun requestArtworkForCurrentTrack() {
        val url = currentAudioUrl
        val itemId = LocalMediaBridge.itemIdFromLocalStreamUrl(url)
        if (itemId == null) {
            artworkBitmap = null
            artworkRequestKey = ""
            return
        }
        if (artworkRequestKey == itemId) return
        artworkRequestKey = itemId
        artworkBitmap = null
        jniExecutor.execute {
            val bmp = runCatching { LocalMediaBridge.embeddedArtworkBitmap(itemId) }.getOrNull()
            mainHandler.post {
                if (currentAudioUrl == url && artworkRequestKey == itemId) {
                    artworkBitmap = bmp
                    if (mediaActive) {
                        refreshNotification()
                        updateMediaSessionState(playing = mediaPlaying)
                    }
                }
            }
        }
    }

    private fun initMediaSession() {
        mediaSession = MediaSession(this, "FastMojoStreamingSession").apply {
            setCallback(object : MediaSession.Callback() {
                override fun onPlay() {
                    if (isNativeAudioActive && audioPlayer != null) {
                        audioPlayer?.play()
                    } else {
                        dispatchMediaCommand("play", 0L)
                    }
                }

                override fun onPause() {
                    if (isNativeAudioActive && audioPlayer != null) {
                        audioPlayer?.pause()
                    } else {
                        dispatchMediaCommand("pause", 0L)
                    }
                }

                override fun onSkipToNext() {
                    if (isNativeAudioActive && audioPlayer != null) {
                        stepNativeAudio(1)
                    } else {
                        dispatchMediaCommand("next", 0L)
                    }
                }

                override fun onSkipToPrevious() {
                    if (isNativeAudioActive && audioPlayer != null) {
                        stepNativeAudio(-1)
                    } else {
                        dispatchMediaCommand("prev", 0L)
                    }
                }

                override fun onSeekTo(pos: Long) {
                    val safeMs = pos.coerceAtLeast(0L)
                    if (isNativeAudioActive && audioPlayer != null) {
                        audioPlayer?.seekTo(safeMs)
                        mediaPositionMs = safeMs
                        updateMediaSessionState(playing = audioPlayer?.isPlaying == true)
                        emitAudioState(event = "tick")
                    } else {
                        dispatchMediaCommand("seek", safeMs / 1000L)
                    }
                }

                override fun onStop() {
                    if (isNativeAudioActive && audioPlayer != null) {
                        stopNativeAudio(clearQueue = true)
                        mediaActive = false
                        mediaPlaying = false
                        emitAudioState(event = "stop")
                        if (!shouldKeepServiceAlive(dispatchState.desiredActive, false)) {
                            stopAndRelease(notifyRustStop = false)
                        }
                    } else {
                        dispatchMediaCommand("stop", 0L)
                    }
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

    private fun ensureAudioPlayer(): ExoPlayer {
        audioPlayer?.let { return it }
        val attrs = AudioAttributes.Builder()
            .setUsage(C.USAGE_MEDIA)
            .setContentType(C.AUDIO_CONTENT_TYPE_MUSIC)
            .build()
        return ExoPlayer.Builder(applicationContext)
            .setAudioAttributes(attrs, /* handleAudioFocus = */ true)
            .setHandleAudioBecomingNoisy(true)
            .build()
            .also { player ->
                player.addListener(object : Player.Listener {
                    override fun onIsPlayingChanged(isPlaying: Boolean) {
                        mediaPlaying = isPlaying
                        if (isPlaying) {
                            mediaActive = true
                            isNativeAudioActive = true
                            lockTracker.setKeepAwake(true)
                            mainHandler.removeCallbacks(audioTickRunnable)
                            mainHandler.post(audioTickRunnable)
                        } else {
                            mainHandler.removeCallbacks(audioTickRunnable)
                        }
                        updateMediaSessionState(playing = isPlaying)
                        refreshNotification()
                        emitAudioState(event = "state")
                    }

                    override fun onPlaybackStateChanged(playbackState: Int) {
                        if (playbackState == Player.STATE_READY) {
                            val dur = player.duration
                            if (dur > 0L && dur != C.TIME_UNSET) {
                                mediaDurationMs = dur
                            }
                            updateMediaSessionState(playing = player.isPlaying)
                            emitAudioState(event = "state")
                        } else if (playbackState == Player.STATE_ENDED) {
                            if (audioQueue.size > 1) {
                                stepNativeAudio(1)
                            } else {
                                mediaPlaying = false
                                updateMediaSessionState(playing = false)
                                refreshNotification()
                                emitAudioState(event = "ended")
                            }
                        }
                    }
                })
                audioPlayer = player
            }
    }

    private fun releaseAudioPlayer() {
        mainHandler.removeCallbacks(audioTickRunnable)
        audioPlayer?.release()
        audioPlayer = null
        isNativeAudioActive = false
        currentAudioUrl = ""
        audioQueue = emptyList()
        audioQueueIndex = -1
    }

    private fun resolveAudioUri(rawUrl: String): Uri? {
        val trimmed = rawUrl.trim()
        if (trimmed.isEmpty()) return null
        // Android local MediaStore audio plays directly via content:// with zero HTTP dependency.
        val localMarker = "/api/media/local-stream/a_"
        val localIdx = trimmed.indexOf(localMarker)
        if (localIdx >= 0) {
            val idPart = trimmed.substring(localIdx + localMarker.length)
                .substringBefore('?')
                .substringBefore('#')
                .trim()
            if (idPart.isNotEmpty() && idPart.all { it.isDigit() }) {
                return Uri.parse("content://media/external/audio/media/$idPart")
            }
        }
        if (trimmed.startsWith("http://") || trimmed.startsWith("https://") || trimmed.startsWith("content://") || trimmed.startsWith("file://")) {
            return Uri.parse(trimmed)
        }
        if (trimmed.startsWith("/") && currentServerPort > 0) {
            return Uri.parse("http://127.0.0.1:$currentServerPort$trimmed")
        }
        return Uri.parse(trimmed)
    }

    private fun parseAudioQueue(rawJson: String?): List<AudioQueueItem> {
        if (rawJson.isNullOrBlank()) return emptyList()
        return runCatching {
            val arr = JSONArray(rawJson)
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val u = obj.optString("url", "").trim()
                    if (u.isEmpty()) continue
                    add(
                        AudioQueueItem(
                            url = u,
                            title = obj.optString("title", ""),
                            artist = obj.optString("artist", ""),
                        ),
                    )
                }
            }
        }.getOrDefault(emptyList())
    }

    private fun handleNativeAudioIntent(intent: Intent) {
        val cmd = intent.getStringExtra(EXTRA_AUDIO_CMD).orEmpty()
        val port = intent.getIntExtra(EXTRA_SERVER_PORT, -1)
        if (port > 0) currentServerPort = port

        when (cmd) {
            "play" -> {
                val url = intent.getStringExtra(EXTRA_AUDIO_URL).orEmpty().trim()
                val title = intent.getStringExtra(EXTRA_MEDIA_TITLE).orEmpty()
                val artist = intent.getStringExtra(EXTRA_MEDIA_ARTIST).orEmpty()
                val queueJson = intent.getStringExtra(EXTRA_AUDIO_QUEUE)
                if (!queueJson.isNullOrBlank()) {
                    val parsed = parseAudioQueue(queueJson)
                    if (parsed.isNotEmpty()) {
                        audioQueue = parsed
                    }
                }
                if (url.isNotEmpty()) {
                    val idx = audioQueue.indexOfFirst { it.url == url }
                    if (idx >= 0) {
                        audioQueueIndex = idx
                    } else {
                        audioQueue = listOf(AudioQueueItem(url, title, artist))
                        audioQueueIndex = 0
                    }
                    playNativeTrack(url, title, artist)
                } else {
                    ensureAudioPlayer().play()
                }
            }
            "pause" -> {
                audioPlayer?.pause()
            }
            "toggle" -> {
                toggleNativeAudio()
            }
            "seek" -> {
                val posMs = intent.getLongExtra(EXTRA_MEDIA_POS_MS, 0L).coerceAtLeast(0L)
                audioPlayer?.seekTo(posMs)
                mediaPositionMs = posMs
                updateMediaSessionState(playing = audioPlayer?.isPlaying == true)
                emitAudioState(event = "tick")
            }
            "volume" -> {
                val pct = intent.getDoubleExtra(EXTRA_AUDIO_VOLUME, 100.0).coerceIn(0.0, 100.0)
                // Native ExoPlayer volume clamps cleanly to 0..1 (no >100% boost on Android).
                // WebView Web Audio GainNode boost applies only on Desktop/Web.
                audioPlayer?.volume = (pct / 100.0).toFloat().coerceIn(0.0f, 1.0f)
            }
            "next" -> stepNativeAudio(1)
            "prev" -> stepNativeAudio(-1)
            "stop" -> {
                stopNativeAudio(clearQueue = true)
                mediaActive = false
                mediaPlaying = false
                updateMediaSessionState(playing = false)
                emitAudioState(event = "stop")
            }
        }
    }

    private fun playNativeTrack(url: String, title: String, artist: String) {
        val uri = resolveAudioUri(url) ?: return
        val player = ensureAudioPlayer()
        currentAudioUrl = url
        mediaActive = true
        mediaPlaying = true
        isNativeAudioActive = true
        mediaTitle = title.ifBlank { getString(R.string.app_name) }
        mediaArtist = artist
        mediaPositionMs = 0L
        mediaDurationMs = 0L
        requestArtworkForCurrentTrack()

        val notification = buildNotification()
        ServiceCompat.startForeground(
            this,
            NOTIFICATION_ID,
            notification,
            ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK,
        )
        lockTracker.setKeepAwake(true)

        player.setMediaItem(MediaItem.fromUri(uri))
        player.prepare()
        player.play()
        updateMediaSessionState(playing = true)
        emitAudioState(event = "track")
    }

    private fun toggleNativeAudio() {
        val player = audioPlayer ?: return
        if (player.isPlaying) {
            player.pause()
        } else {
            player.play()
        }
    }

    private fun stepNativeAudio(delta: Int) {
        if (audioQueue.isEmpty()) {
            dispatchMediaCommand(if (delta >= 0) "next" else "prev", 0L)
            return
        }
        val size = audioQueue.size
        val curIdx = if (audioQueueIndex in 0 until size) audioQueueIndex else 0
        val nextIdx = ((curIdx + delta) % size + size) % size
        audioQueueIndex = nextIdx
        val item = audioQueue[nextIdx]
        playNativeTrack(item.url, item.title, item.artist)
    }

    private fun stopNativeAudio(clearQueue: Boolean) {
        mainHandler.removeCallbacks(audioTickRunnable)
        audioPlayer?.stop()
        audioPlayer?.clearMediaItems()
        isNativeAudioActive = false
        currentAudioUrl = ""
        artworkBitmap = null
        artworkRequestKey = ""
        if (clearQueue) {
            audioQueue = emptyList()
            audioQueueIndex = -1
        }
    }

    private fun emitAudioState(event: String) {
        val listener = audioStateListener ?: return
        val payload = JSONObject()
            .put("event", event)
            .put("active", mediaActive)
            .put("playing", mediaPlaying)
            .put("url", currentAudioUrl)
            .put("title", mediaTitle)
            .put("artist", mediaArtist)
            .put("positionMs", mediaPositionMs)
            .put("durationMs", mediaDurationMs)
            .toString()
        listener.invoke(payload)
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
        const val ACTION_NATIVE_AUDIO = "com.fastmojo.app.ACTION_NATIVE_AUDIO"
        const val EXTRA_MEDIA_ACTIVE = "media_active"
        const val EXTRA_MEDIA_PLAYING = "media_playing"
        const val EXTRA_MEDIA_TITLE = "media_title"
        const val EXTRA_MEDIA_ARTIST = "media_artist"
        const val EXTRA_MEDIA_POS_MS = "media_pos_ms"
        const val EXTRA_MEDIA_DUR_MS = "media_dur_ms"
        const val EXTRA_FROM_NOTIFICATION = "from_notification"
        const val EXTRA_AUDIO_CMD = "audio_cmd"
        const val EXTRA_AUDIO_URL = "audio_url"
        const val EXTRA_AUDIO_QUEUE = "audio_queue"
        const val EXTRA_AUDIO_VOLUME = "audio_volume"
        const val EXTRA_SERVER_PORT = "server_port"

        private val dispatchState = ServiceDispatchState()

        @Volatile
        private var mediaActive = false

        @Volatile
        private var mediaPlaying = false

        @Volatile
        var isNativeAudioActive: Boolean = false
            private set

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

        @Volatile
        private var audioStateListener: ((String) -> Unit)? = null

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

        fun setAudioStateListener(listener: ((String) -> Unit)?) {
            audioStateListener = listener
        }

        fun controlNativeAudio(
            context: Context,
            cmd: String,
            url: String = "",
            title: String = "",
            artist: String = "",
            positionMs: Long = 0L,
            volumePct: Double = 100.0,
            queueJson: String = "",
            serverPort: Int = -1,
        ) {
            val appCtx = context.applicationContext
            val intent = Intent(appCtx, StreamingService::class.java).apply {
                action = ACTION_NATIVE_AUDIO
                putExtra(EXTRA_AUDIO_CMD, cmd)
                if (url.isNotEmpty()) putExtra(EXTRA_AUDIO_URL, url)
                if (title.isNotEmpty()) putExtra(EXTRA_MEDIA_TITLE, title)
                if (artist.isNotEmpty()) putExtra(EXTRA_MEDIA_ARTIST, artist)
                putExtra(EXTRA_MEDIA_POS_MS, positionMs.coerceAtLeast(0L))
                putExtra(EXTRA_AUDIO_VOLUME, volumePct)
                if (queueJson.isNotEmpty()) putExtra(EXTRA_AUDIO_QUEUE, queueJson)
                if (serverPort > 0) putExtra(EXTRA_SERVER_PORT, serverPort)
            }
            if (cmd == "play" && !dispatchState.serviceRunning) {
                runCatching { ContextCompat.startForegroundService(appCtx, intent) }
            } else if (dispatchState.serviceRunning || cmd == "play") {
                runCatching { appCtx.startService(intent) }
            }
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
            if (isNativeAudioActive) return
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
