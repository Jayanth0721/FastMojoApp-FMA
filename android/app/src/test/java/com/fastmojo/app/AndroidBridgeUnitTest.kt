package com.fastmojo.app

import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.FileNotFoundException
import java.io.InputStream
import java.nio.file.Files
import java.util.Base64

/**
 * Pure-JVM unit tests exercising production Android shell helpers:
 * - [ShareCastBridge]: SAF display-name sanitization, MIME accept filter, scoped storage routing,
 *   base64 & percent-encoded `data:` URI streaming, and chunked `BlobTransferManager` staging
 * - [MainActivity]: strict `http://127.0.0.1:<port>` navigation & origin pinning
 * - [WebAssetExtractor]: warm-boot version stamp skip and extraction into sandbox directory
 * - [StreamingService.KeepAwakeTracker] & [StreamingService.ServiceDispatchState]: race-free
 *   enable->disable coordination, idempotent locking, and WakeLock timeout recovery
 * - [CoreBridge]: JNI keep-awake callback & service-stop state synchronization on JVM
 * - OCR bounding box normalization pinned ahead of Task 6 `PdfOcrBridge.kt`
 */
class AndroidBridgeUnitTest {

    @After
    fun tearDown() {
        CoreBridge.clearKeepAwakeListeners()
    }

    @Test
    fun safFilenameSanitizerRejectsTraversalAndKeepsSafeUnicode() {
        assertEquals("secret.pdf", ShareCastBridge.sanitizeDisplayName("../../secret.pdf"))
        assertEquals("passwd", ShareCastBridge.sanitizeDisplayName("..\\..\\etc\\passwd"))
        assertEquals("Holiday_Movie_.mp4", ShareCastBridge.sanitizeDisplayName("Holiday:Movie?.mp4"))
        assertEquals("upload_file.bin", ShareCastBridge.sanitizeDisplayName("   "))
        assertEquals("फ़िल्म 2026.mp4", ShareCastBridge.sanitizeDisplayName("फ़िल्म 2026.mp4"))
    }

    @Test
    fun resolveAcceptMimeTypesRespectsWildcardAndUnknownExtensions() {
        val mimeLookup: (String) -> String? = { ext ->
            when (ext) {
                "pdf" -> "application/pdf"
                "png" -> "image/png"
                "mp4" -> "video/mp4"
                else -> null
            }
        }

        // Wildcard "*/*" anywhere in acceptTypes must disable restrictive MIME filtering.
        assertArrayEquals(
            emptyArray<String>(),
            ShareCastBridge.resolveAcceptMimeTypes(arrayOf(".pdf", "*/*"), mimeLookup),
        )
        assertArrayEquals(
            emptyArray<String>(),
            ShareCastBridge.resolveAcceptMimeTypes(arrayOf("video/*,*/*"), mimeLookup),
        )
        assertArrayEquals(
            emptyArray<String>(),
            ShareCastBridge.resolveAcceptMimeTypes(arrayOf(".unknown"), mimeLookup),
        )
        assertArrayEquals(
            arrayOf("application/pdf", "image/png", "video/mp4"),
            ShareCastBridge.resolveAcceptMimeTypes(arrayOf(".pdf,.png", "video/mp4"), mimeLookup),
        )
    }

    @Test
    fun scopedStorageRoutingAndLegacyWritePermissionFollowApiLevel() {
        assertEquals(
            ShareCastBridge.DownloadTarget.LEGACY_EXTERNAL_DOWNLOADS,
            ShareCastBridge.selectDownloadTarget(26),
        )
        assertTrue(ShareCastBridge.needsLegacyWritePermission(26))
        assertTrue(ShareCastBridge.needsLegacyWritePermission(28))

        assertEquals(
            ShareCastBridge.DownloadTarget.MEDIA_STORE_DOWNLOADS,
            ShareCastBridge.selectDownloadTarget(29),
        )
        assertFalse(ShareCastBridge.needsLegacyWritePermission(29))
        assertFalse(ShareCastBridge.needsLegacyWritePermission(35))
    }

    @Test
    fun dataUrlDecoderHandlesBase64AndPercentEncodedNonBase64() {
        val b64Payload = Base64.getEncoder().encodeToString("FastMojo PDF Bytes".toByteArray())
        val (b64Mime, b64Stream) = ShareCastBridge.openDataUrlStream(
            "data:application/pdf;base64,$b64Payload",
        )
        assertEquals("application/pdf", b64Mime)
        assertEquals("FastMojo PDF Bytes", b64Stream.use { it.readBytes().toString(Charsets.UTF_8) })

        // Non-base64 UTF-8 percent-encoded payload preserves '+' literally and decodes UTF-8.
        val (txtMime, txtStream) = ShareCastBridge.openDataUrlStream(
            "data:text/plain;charset=utf-8,Hello%2C%20Caf%C3%A9%2B1%21",
        )
        assertEquals("text/plain", txtMime)
        assertEquals("Hello, Café+1!", txtStream.use { it.readBytes().toString(Charsets.UTF_8) })

        // Bare RFC 2397 data:, payload defaults to text/plain.
        val (bareMime, bareStream) = ShareCastBridge.openDataUrlStream("data:,ok%20go")
        assertEquals("text/plain", bareMime)
        assertEquals("ok go", bareStream.use { it.readBytes().toString(Charsets.UTF_8) })
    }

    @Test
    fun blobTransferManagerStreamsChunksToTempFileWithSizeGuard() {
        val tempDir = Files.createTempDirectory("fastmojo_blob_stage").toFile()
        try {
            val manager = ShareCastBridge.BlobTransferManager(tempDir, maxTotalBytes = 1024)
            manager.start("tx-1", "../../snap:1.png", "image/png")
            manager.appendBase64Chunk("tx-1", Base64.getEncoder().encodeToString("chunk1-".toByteArray()))
            manager.appendBase64Chunk("tx-1", Base64.getEncoder().encodeToString("chunk2".toByteArray()))
            val completed = manager.finishToTempFile("tx-1")
            assertNotNull(completed)
            assertEquals("snap_1.png", completed!!.fileName)
            assertEquals("chunk1-chunk2", completed.tempFile.readText())
            completed.tempFile.delete()

            // Oversized transfer aborts cleanly and deletes partial staging file.
            manager.start("tx-over", "big.bin", "application/octet-stream")
            val oversized = Base64.getEncoder().encodeToString(ByteArray(2048))
            var threw = false
            try {
                manager.appendBase64Chunk("tx-over", oversized)
            } catch (_: IllegalStateException) {
                threw = true
            }
            assertTrue(threw)
            assertFalse(tempDir.resolve("tx-over.part").exists())

            // Closing the manager aborts active transfers and rejects new ones.
            manager.start("tx-close", "active.bin", "application/octet-stream")
            manager.close()
            assertFalse(tempDir.resolve("tx-close.part").exists())
            var startAfterCloseThrew = false
            try {
                manager.start("tx-after", "new.bin", "application/octet-stream")
            } catch (_: IllegalStateException) {
                startAfterCloseThrew = true
            }
            assertTrue(startAfterCloseThrew)
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun webViewNavigationAndOriginPinningAllowOnlyActiveLocalPort() {
        assertTrue(MainActivity.isTrustedOrigin("http", "127.0.0.1", 8765, 8765))
        assertFalse(MainActivity.isTrustedOrigin("http", "127.0.0.1", 9999, 8765))
        assertFalse(MainActivity.isTrustedOrigin("https", "127.0.0.1", 8765, 8765))
        assertFalse(MainActivity.isTrustedOrigin("http", "192.168.1.50", 8765, 8765))

        assertTrue(MainActivity.isTrustedPageUrl("http://127.0.0.1:8765/media", 8765))
        assertFalse(MainActivity.isTrustedPageUrl("http://127.0.0.1:8766/media", 8765))
        assertFalse(MainActivity.isTrustedPageUrl("https://evil.example/", 8765))

        assertEquals(
            MainActivity.NavigationAction.ALLOW_IN_WEBVIEW,
            MainActivity.classifyNavigation("http", "127.0.0.1", 8765, 8765),
        )
        assertEquals(
            MainActivity.NavigationAction.BLOCK_IN_WEBVIEW,
            MainActivity.classifyNavigation("data", null, -1, 8765),
        )
        assertEquals(
            MainActivity.NavigationAction.BLOCK_IN_WEBVIEW,
            MainActivity.classifyNavigation("about", null, -1, 8765),
        )
        assertEquals(
            MainActivity.NavigationAction.OPEN_EXTERNAL,
            MainActivity.classifyNavigation("https", "github.com", -1, 8765),
        )
        assertEquals(
            MainActivity.NavigationAction.OPEN_EXTERNAL,
            MainActivity.classifyNavigation("mailto", null, -1, 8765),
        )
        assertEquals(
            MainActivity.NavigationAction.OPEN_EXTERNAL,
            MainActivity.classifyNavigation("http", "192.168.1.50", 8765, 8765),
        )
    }

    @Test
    fun splashHideDelayClampsToRemainingMinDuration() {
        assertEquals(1800L, MainActivity.computeSplashHideDelayMs(0L, 1800L))
        assertEquals(1200L, MainActivity.computeSplashHideDelayMs(600L, 1800L))
        assertEquals(0L, MainActivity.computeSplashHideDelayMs(1800L, 1800L))
        assertEquals(0L, MainActivity.computeSplashHideDelayMs(2400L, 1800L))
        assertEquals(1800L, MainActivity.computeSplashHideDelayMs(-50L, 1800L))
    }

    @Test
    fun normalizeScreenBrightnessClampsAndResetsSystemDefault() {
        assertEquals(-1f, MainActivity.normalizeScreenBrightness(-1f), 0.0001f)
        assertEquals(-1f, MainActivity.normalizeScreenBrightness(Float.NaN), 0.0001f)
        assertEquals(0.05f, MainActivity.normalizeScreenBrightness(0f), 0.0001f)
        assertEquals(0.6f, MainActivity.normalizeScreenBrightness(0.6f), 0.0001f)
        assertEquals(1.0f, MainActivity.normalizeScreenBrightness(1.8f), 0.0001f)
    }

    @Test
    fun streamingServiceStaysAliveWhileEitherProjectorOrAudioActive() {
        assertFalse(StreamingService.shouldKeepServiceAlive(false, false))
        assertTrue(StreamingService.shouldKeepServiceAlive(true, false))
        assertTrue(StreamingService.shouldKeepServiceAlive(false, true))
        assertTrue(StreamingService.shouldKeepServiceAlive(true, true))
    }

    @Test
    fun privateLanHostCheckAllowsLoopbackAndRfc1918AndRejectsPublic() {
        assertTrue(ShareCastBridge.isPrivateLanHost("127.0.0.1"))
        assertTrue(ShareCastBridge.isPrivateLanHost("localhost"))
        assertTrue(ShareCastBridge.isPrivateLanHost("192.168.1.50"))
        assertTrue(ShareCastBridge.isPrivateLanHost("10.0.0.5"))
        assertTrue(ShareCastBridge.isPrivateLanHost("172.16.4.1"))
        assertTrue(ShareCastBridge.isPrivateLanHost("tv-living-room.local"))

        assertFalse(ShareCastBridge.isPrivateLanHost("example.com"))
        assertFalse(ShareCastBridge.isPrivateLanHost("8.8.8.8"))
        assertFalse(ShareCastBridge.isPrivateLanHost("172.32.0.1"))
    }

    @Test
    fun webAssetsExtractSkippedWhenVersionStampMatches() {
        assertFalse(WebAssetExtractor.shouldReExtract(installedVersion = "3.2.3.1", bundledVersion = "3.2.3.1"))
        assertTrue(WebAssetExtractor.shouldReExtract(installedVersion = "3.2.3.0", bundledVersion = "3.2.3.1"))
        assertTrue(WebAssetExtractor.shouldReExtract(installedVersion = null, bundledVersion = "3.2.3.1"))
        assertTrue(
            WebAssetExtractor.shouldReExtract(
                installedVersion = "3.2.3.1",
                bundledVersion = "3.2.3.1",
                indexPresent = false,
            ),
        )
    }

    @Test
    fun webAssetExtractorSkipsWarmBootCopyAndReExtractsOnUpgrade() {
        val tempRoot = Files.createTempDirectory("fastmojo_web_extract_test").toFile()
        try {
            val targetDir = tempRoot.resolve("web")
            val sourceV1 = InMemoryAssetSource(
                mapOf(
                    "web/index.html" to "<html>v1</html>".toByteArray(),
                    "web/assets/app.js" to "console.log(1);".toByteArray(),
                ),
            )

            assertTrue(WebAssetExtractor.ensureExtracted(sourceV1, "web", targetDir, "3.2.3.1"))
            assertEquals("<html>v1</html>", targetDir.resolve("index.html").readText())
            assertEquals("console.log(1);", targetDir.resolve("assets/app.js").readText())
            assertEquals("3.2.3.1", targetDir.resolve(WebAssetExtractor.STAMP_FILE).readText())

            val openCallsBeforeWarm = sourceV1.openCount
            assertFalse(WebAssetExtractor.ensureExtracted(sourceV1, "web", targetDir, "3.2.3.1"))
            assertEquals(openCallsBeforeWarm, sourceV1.openCount)

            val sourceV2 = InMemoryAssetSource(
                mapOf(
                    "web/index.html" to "<html>v2</html>".toByteArray(),
                    "web/assets/app.js" to "console.log(2);".toByteArray(),
                ),
            )
            assertTrue(WebAssetExtractor.ensureExtracted(sourceV2, "web", targetDir, "3.2.3.2"))
            assertEquals("<html>v2</html>", targetDir.resolve("index.html").readText())
            assertEquals("3.2.3.2", targetDir.resolve(WebAssetExtractor.STAMP_FILE).readText())
        } finally {
            tempRoot.deleteRecursively()
        }
    }

    @Test
    fun projectorServiceWakeLockTransitionsAndTimeoutRecoveryWorkCleanly() {
        var systemAcquireCalls = 0
        var systemReleaseCalls = 0
        var simulatedOsHeld = false
        val tracker = StreamingService.KeepAwakeTracker(
            onAcquire = {
                simulatedOsHeld = true
                systemAcquireCalls++
            },
            onRelease = {
                simulatedOsHeld = false
                systemReleaseCalls++
            },
            isOsLockHeld = { simulatedOsHeld },
        )

        assertTrue(tracker.setKeepAwake(true))
        assertTrue(tracker.wakeLockHeld)
        assertTrue(tracker.wifiLockHeld)
        assertEquals(1, tracker.acquireCount)
        assertEquals(1, systemAcquireCalls)

        // Idempotent repeat enable while OS lock is held must not double-acquire.
        assertFalse(tracker.setKeepAwake(true))
        assertEquals(1, tracker.acquireCount)
        assertEquals(1, systemAcquireCalls)

        // Simulate 12h OS WakeLock timeout expiry: next setKeepAwake(true) must re-acquire.
        simulatedOsHeld = false
        assertTrue(tracker.setKeepAwake(true))
        assertEquals(2, tracker.acquireCount)
        assertEquals(2, systemAcquireCalls)
        assertEquals(1, systemReleaseCalls)

        // Stop streaming releases both locks.
        assertTrue(tracker.setKeepAwake(false))
        assertFalse(tracker.wakeLockHeld)
        assertFalse(tracker.wifiLockHeld)
        assertEquals(1, tracker.releaseCount)
        assertEquals(2, systemReleaseCalls)

        // Idempotent repeat disable is a no-op.
        assertFalse(tracker.setKeepAwake(false))
        assertEquals(1, tracker.releaseCount)
    }

    @Test
    fun serviceDispatchPreventsFastEnableDisableRaceBeforeOnCreate() {
        val dispatch = StreamingService.ServiceDispatchState()

        // Rapid enable -> disable before onCreate runs: must NOT skip cancelling the pending start.
        assertEquals(
            StreamingService.DispatchAction.START_FOREGROUND_SERVICE,
            dispatch.requestKeepAwake(true),
        )
        assertEquals(
            StreamingService.DispatchAction.NO_OP,
            dispatch.requestKeepAwake(false),
        )
        dispatch.onServiceCreated()
        assertFalse(dispatch.shouldContinueAfterStartForeground())
        dispatch.onServiceDestroyed()

        // Normal enable -> start -> stop flow dispatches explicit stop action.
        assertEquals(
            StreamingService.DispatchAction.START_FOREGROUND_SERVICE,
            dispatch.requestKeepAwake(true),
        )
        dispatch.onServiceCreated()
        assertTrue(dispatch.shouldContinueAfterStartForeground())
        assertEquals(
            StreamingService.DispatchAction.SEND_STOP_ACTION,
            dispatch.requestKeepAwake(false),
        )
    }

    @Test
    fun coreBridgeDispatchesKeepAwakeAndServiceStopWithoutNativeLibOnJvm() {
        val observed = mutableListOf<Boolean>()
        val listener: (Boolean) -> Unit = { enabled -> observed.add(enabled) }
        CoreBridge.registerKeepAwakeListener(listener)
        CoreBridge.setUiAttached(true)

        CoreBridge.onProjectorKeepAwakeChanged(true)
        assertTrue(CoreBridge.isKeepAwakeActive)

        CoreBridge.stopProjectorFromService()
        assertFalse(CoreBridge.isKeepAwakeActive)
        assertEquals(listOf(true, false), observed)
    }

    @Test
    fun ocrBoundingBoxClampsToNormalizedPageCoordinates() {
        val norm = PdfOcrBridge.normalizeOcrBox(
            left = -10f,
            top = 50f,
            right = 1050f,
            bottom = 500f,
            imgW = 1000f,
            imgH = 1000f,
        )
        assertEquals(0.0f, norm.xPct, 0.001f)
        assertEquals(5.0f, norm.yPct, 0.001f)
        assertEquals(100.0f, norm.wPct, 0.001f)
        assertEquals(45.0f, norm.hPct, 0.001f)

        val nanBox = PdfOcrBridge.normalizeOcrBox(0f, 0f, 10f, 10f, Float.NaN, 100f)
        assertEquals(PdfOcrBridge.NormBox(0f, 0f, 0f, 0f), nanBox)
        val infBox = PdfOcrBridge.normalizeOcrBox(0f, 0f, 10f, 10f, 100f, Float.POSITIVE_INFINITY)
        assertEquals(PdfOcrBridge.NormBox(0f, 0f, 0f, 0f), infBox)
    }

    @Test
    fun coreBridgeDispatchesOfflineOcrCallbackWithoutNativeLibOnJvm() {
        CoreBridge.registerOcrHandler { path -> "OCR:$path" }
        assertEquals("OCR:/tmp/scan.png", CoreBridge.runOfflineOcr("/tmp/scan.png"))
        CoreBridge.registerOcrHandler(null)
        assertEquals("", CoreBridge.runOfflineOcr("/tmp/scan.png"))
    }

    @Test
    fun localMediaBridgeValidatesIdsAndCoreBridgeDefaultsSafely() {
        assertTrue(LocalMediaBridge.isValidFolderId("v_123456"))
        assertTrue(LocalMediaBridge.isValidFolderId("a_-1739773001"))
        assertFalse(LocalMediaBridge.isValidFolderId("x_123"))
        assertFalse(LocalMediaBridge.isValidFolderId("v_../123"))
        assertFalse(LocalMediaBridge.isValidFolderId("v_"))

        assertTrue(LocalMediaBridge.isValidItemId("v_42"))
        assertTrue(LocalMediaBridge.isValidItemId("a_9001"))
        assertFalse(LocalMediaBridge.isValidItemId("v_-1"))
        assertFalse(LocalMediaBridge.isValidItemId("v_1;drop"))
        assertFalse(LocalMediaBridge.isValidItemId("../etc/passwd"))
        assertTrue(LocalMediaBridge.isValidSidecarId("s_42"))
        assertFalse(LocalMediaBridge.isValidSidecarId("s_-1"))
        assertFalse(LocalMediaBridge.isValidSidecarId("s_1;drop"))
        assertFalse(LocalMediaBridge.isValidSidecarId("v_42"))

        CoreBridge.clearKeepAwakeListeners()
        assertEquals(
            """{"supported":false,"permission_required":false,"folders":[]}""",
            CoreBridge.listLocalMediaFolders(),
        )
        assertEquals(
            """{"folder_id":"","folder_name":"","items":[]}""",
            CoreBridge.listLocalMediaFolderItems("v_1"),
        )
        assertEquals(-1, CoreBridge.openLocalMediaFd("v_1"))
        assertEquals(
            """{"media_name":"","sidecars":[]}""",
            CoreBridge.listLocalMediaSidecars("v_1"),
        )

        CoreBridge.registerLocalMediaHandlers(
            listFolders = null,
            listItems = null,
            openFd = null,
            requestPermission = null,
            listSidecars = { id ->
                """{"media_name":"$id.mkv","sidecars":[]}"""
            },
        )
        assertTrue(CoreBridge.listLocalMediaSidecars("v_1").contains("v_1.mkv"))
        CoreBridge.clearKeepAwakeListeners()
        assertEquals(
            """{"media_name":"","sidecars":[]}""",
            CoreBridge.listLocalMediaSidecars("v_1"),
        )
    }

    private class InMemoryAssetSource(
        private val files: Map<String, ByteArray>,
    ) : WebAssetExtractor.AssetTreeSource {
        var openCount: Int = 0
            private set

        override fun list(path: String): List<String> {
            val prefix = if (path.isEmpty()) "" else "$path/"
            return files.keys
                .filter { it.startsWith(prefix) }
                .map { it.removePrefix(prefix).substringBefore('/') }
                .distinct()
                .sorted()
        }

        override fun open(path: String): InputStream {
            val bytes = files[path] ?: throw FileNotFoundException(path)
            openCount++
            return ByteArrayInputStream(bytes)
        }
    }
}
