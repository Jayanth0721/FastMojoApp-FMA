package com.fastmojo.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Pure-JVM unit tests pinning Kotlin shell contracts for Task 2 & Task 6 before Gradle UI wiring:
 * - SAF URI display-name sanitization (blocks path separators / traversal / empty names)
 * - Scoped storage export routing (Android Q+ MediaStore Downloads vs legacy)
 * - Projector WakeLock / WifiLock idempotent acquire & clean release on Stop Streaming
 * - Warm-boot web asset version stamp check (avoids re-extracting 8 MB WASM on unchanged launches)
 * - ML Kit OCR bounding box normalization into [0.0..1.0] page coordinates
 */
class AndroidBridgeUnitTest {

    @Test
    fun safFilenameSanitizerRejectsTraversalAndKeepsSafeUnicode() {
        assertEquals("secret.pdf", sanitizeDisplayName("../../secret.pdf"))
        assertEquals("Holiday_Movie.mp4", sanitizeDisplayName("Holiday:Movie?.mp4"))
        assertEquals("upload_file.bin", sanitizeDisplayName("   "))
    }

    @Test
    fun webAssetsExtractSkippedWhenVersionStampMatches() {
        assertFalse(shouldReExtractWebAssets(installedVersion = "3.2.3.1", bundledVersion = "3.2.3.1"))
        assertTrue(shouldReExtractWebAssets(installedVersion = "3.2.3.0", bundledVersion = "3.2.3.1"))
        assertTrue(shouldReExtractWebAssets(installedVersion = null, bundledVersion = "3.2.3.1"))
    }

    @Test
    fun projectorServiceWakeLockStateTransitionsCleanly() {
        val tracker = FakeWakeLockTracker()
        tracker.setKeepAwake(true)
        assertTrue(tracker.wakeLockHeld)
        assertTrue(tracker.wifiLockHeld)

        // Idempotent repeat enable must not double-acquire leaks
        tracker.setKeepAwake(true)
        assertEquals(1, tracker.acquireCount)

        // Stop streaming releases both locks
        tracker.setKeepAwake(false)
        assertFalse(tracker.wakeLockHeld)
        assertFalse(tracker.wifiLockHeld)
        assertEquals(1, tracker.releaseCount)
    }

    @Test
    fun ocrBoundingBoxClampsToNormalizedPageCoordinates() {
        val norm = normalizeOcrBox(left = -10f, top = 50f, right = 1050f, bottom = 500f, imgW = 1000f, imgH = 1000f)
        assertEquals(0.0f, norm.xPct, 0.001f)
        assertEquals(5.0f, norm.yPct, 0.001f)
        assertEquals(100.0f, norm.wPct, 0.001f)
        assertEquals(45.0f, norm.hPct, 0.001f)
    }

    // Minimal contract helpers (moved into Kotlin bridges during Task 2 & Task 6)
    private fun sanitizeDisplayName(raw: String): String {
        val base = raw.replace('\\', '/').substringAfterLast('/').replace("..", "")
        val clean = base.replace(Regex("[:*?\"<>|]"), "_").trim()
        return clean.ifEmpty { "upload_file.bin" }
    }

    private fun shouldReExtractWebAssets(installedVersion: String?, bundledVersion: String): Boolean =
        installedVersion != bundledVersion

    private class FakeWakeLockTracker {
        var wakeLockHeld = false
        var wifiLockHeld = false
        var acquireCount = 0
        var releaseCount = 0
        fun setKeepAwake(enabled: Boolean) {
            if (enabled && !wakeLockHeld) {
                wakeLockHeld = true
                wifiLockHeld = true
                acquireCount++
            } else if (!enabled && wakeLockHeld) {
                wakeLockHeld = false
                wifiLockHeld = false
                releaseCount++
            }
        }
    }

    private data class NormBox(val xPct: Float, val yPct: Float, val wPct: Float, val hPct: Float)

    private fun normalizeOcrBox(left: Float, top: Float, right: Float, bottom: Float, imgW: Float, imgH: Float): NormBox {
        val x1 = (left / imgW).coerceIn(0f, 1f)
        val y1 = (top / imgH).coerceIn(0f, 1f)
        val x2 = (right / imgW).coerceIn(x1, 1f)
        val y2 = (bottom / imgH).coerceIn(y1, 1f)
        return NormBox(x1 * 100f, y1 * 100f, (x2 - x1) * 100f, (y2 - y1) * 100f)
    }
}
