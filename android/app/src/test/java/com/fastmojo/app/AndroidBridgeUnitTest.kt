package com.fastmojo.app

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.FileNotFoundException
import java.io.InputStream
import java.nio.file.Files

/**
 * Pure-JVM unit tests exercising production Android shell helpers:
 * - [ShareCastBridge]: SAF display-name sanitization, scoped storage routing, and LAN host checks
 * - [WebAssetExtractor]: warm-boot version stamp skip and extraction into sandbox directory
 * - [StreamingService.KeepAwakeTracker]: idempotent WakeLock/WifiLock state transitions
 * - [CoreBridge]: JNI keep-awake callback dispatch on JVM without requiring native `.so`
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
    fun scopedStorageRoutingUsesMediaStoreOnQPlusAndLegacyBelow() {
        assertEquals(
            ShareCastBridge.DownloadTarget.LEGACY_EXTERNAL_DOWNLOADS,
            ShareCastBridge.selectDownloadTarget(26),
        )
        assertEquals(
            ShareCastBridge.DownloadTarget.LEGACY_EXTERNAL_DOWNLOADS,
            ShareCastBridge.selectDownloadTarget(28),
        )
        assertEquals(
            ShareCastBridge.DownloadTarget.MEDIA_STORE_DOWNLOADS,
            ShareCastBridge.selectDownloadTarget(29),
        )
        assertEquals(
            ShareCastBridge.DownloadTarget.MEDIA_STORE_DOWNLOADS,
            ShareCastBridge.selectDownloadTarget(35),
        )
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
    fun projectorServiceWakeLockStateTransitionsCleanly() {
        var systemAcquireCalls = 0
        var systemReleaseCalls = 0
        val tracker = StreamingService.KeepAwakeTracker(
            onAcquire = { systemAcquireCalls++ },
            onRelease = { systemReleaseCalls++ },
        )

        assertTrue(tracker.setKeepAwake(true))
        assertTrue(tracker.wakeLockHeld)
        assertTrue(tracker.wifiLockHeld)
        assertEquals(1, tracker.acquireCount)
        assertEquals(1, systemAcquireCalls)

        // Idempotent repeat enable must not double-acquire leaks
        assertFalse(tracker.setKeepAwake(true))
        assertEquals(1, tracker.acquireCount)
        assertEquals(1, systemAcquireCalls)

        // Stop streaming releases both locks
        assertTrue(tracker.setKeepAwake(false))
        assertFalse(tracker.wakeLockHeld)
        assertFalse(tracker.wifiLockHeld)
        assertEquals(1, tracker.releaseCount)
        assertEquals(1, systemReleaseCalls)

        // Idempotent repeat disable is a no-op
        assertFalse(tracker.setKeepAwake(false))
        assertEquals(1, tracker.releaseCount)
    }

    @Test
    fun coreBridgeDispatchesKeepAwakeEventsWithoutNativeLibOnJvm() {
        val observed = mutableListOf<Boolean>()
        val listener: (Boolean) -> Unit = { enabled -> observed.add(enabled) }
        CoreBridge.registerKeepAwakeListener(listener)

        CoreBridge.onProjectorKeepAwakeChanged(true)
        assertTrue(CoreBridge.isKeepAwakeActive)

        CoreBridge.onProjectorKeepAwakeChanged(false)
        assertFalse(CoreBridge.isKeepAwakeActive)
        assertEquals(listOf(true, false), observed)
    }

    @Test
    fun ocrBoundingBoxClampsToNormalizedPageCoordinates() {
        val norm = normalizeOcrBox(left = -10f, top = 50f, right = 1050f, bottom = 500f, imgW = 1000f, imgH = 1000f)
        assertEquals(0.0f, norm.xPct, 0.001f)
        assertEquals(5.0f, norm.yPct, 0.001f)
        assertEquals(100.0f, norm.wPct, 0.001f)
        assertEquals(45.0f, norm.hPct, 0.001f)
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

    // OCR box normalization moves to PdfOcrBridge.kt in Task 6
    private data class NormBox(val xPct: Float, val yPct: Float, val wPct: Float, val hPct: Float)

    private fun normalizeOcrBox(left: Float, top: Float, right: Float, bottom: Float, imgW: Float, imgH: Float): NormBox {
        val x1 = (left / imgW).coerceIn(0f, 1f)
        val y1 = (top / imgH).coerceIn(0f, 1f)
        val x2 = (right / imgW).coerceIn(x1, 1f)
        val y2 = (bottom / imgH).coerceIn(y1, 1f)
        return NormBox(x1 * 100f, y1 * 100f, (x2 - x1) * 100f, (y2 - y1) * 100f)
    }
}
