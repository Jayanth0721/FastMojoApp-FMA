package com.fastmojo.app

import android.content.Context
import android.content.res.AssetManager
import java.io.File
import java.io.FileNotFoundException
import java.io.InputStream

/**
 * Extracts the compiled Dioxus WASM web bundle (`assets/web/`) into internal app storage.
 *
 * Uses a version stamp file ([STAMP_FILE]) so warm launches skip re-copying the ~8 MB bundle
 * whenever the installed APK version matches the already-extracted bundle.
 */
object WebAssetExtractor {
    const val ASSET_WEB_ROOT = "web"
    const val STAMP_FILE = ".fastmojo_web_version"

    /** Minimal abstraction over asset tree reads so extraction can be unit-tested on JVM. */
    interface AssetTreeSource {
        fun list(path: String): List<String>
        fun open(path: String): InputStream
    }

    private class AndroidAssetTreeSource(private val assets: AssetManager) : AssetTreeSource {
        override fun list(path: String): List<String> = assets.list(path)?.toList().orEmpty()
        override fun open(path: String): InputStream = assets.open(path)
    }

    /**
     * Returns `true` when bundled web assets should be extracted to disk.
     *
     * Skips extraction only when [installedVersion] matches [bundledVersion] and the primary
     * entrypoint (`index.html`) is already present on disk.
     */
    fun shouldReExtract(
        installedVersion: String?,
        bundledVersion: String,
        indexPresent: Boolean = true,
    ): Boolean {
        if (!indexPresent) return true
        val installed = installedVersion?.trim().orEmpty()
        val bundled = bundledVersion.trim()
        return installed.isEmpty() || installed != bundled
    }

    /**
     * Extracts [assetRoot] into [targetDir] if the version stamp is absent or outdated.
     *
     * Returns `true` if extraction ran, or `false` if skipped on a matching warm launch.
     */
    fun ensureExtracted(
        source: AssetTreeSource,
        assetRoot: String,
        targetDir: File,
        bundledVersion: String,
    ): Boolean {
        val stampFile = File(targetDir, STAMP_FILE)
        val installedVersion = if (stampFile.isFile) {
            runCatching { stampFile.readText() }.getOrNull()
        } else {
            null
        }
        val indexPresent = File(targetDir, "index.html").isFile
        if (!shouldReExtract(installedVersion, bundledVersion, indexPresent)) {
            return false
        }

        if (targetDir.exists()) {
            targetDir.deleteRecursively()
        }
        targetDir.mkdirs()

        copyAssetTree(source, assetRoot, targetDir, targetDir.canonicalFile)
        stampFile.writeText(bundledVersion.trim())
        return true
    }

    /** Extracts APK `assets/web/` into `context.filesDir/web` and returns that directory. */
    fun extractWebAssets(context: Context, bundledVersion: String): File {
        val targetDir = File(context.filesDir, ASSET_WEB_ROOT)
        ensureExtracted(
            source = AndroidAssetTreeSource(context.assets),
            assetRoot = ASSET_WEB_ROOT,
            targetDir = targetDir,
            bundledVersion = bundledVersion,
        )
        return targetDir
    }

    private fun copyAssetTree(
        source: AssetTreeSource,
        assetPath: String,
        destFile: File,
        canonicalRoot: File,
    ) {
        val canonicalDest = destFile.canonicalFile
        val rootPath = canonicalRoot.path
        val destPath = canonicalDest.path
        if (destPath != rootPath && !destPath.startsWith("$rootPath${File.separator}")) {
            throw SecurityException("Blocked unsafe asset destination path: $destPath")
        }

        val children = source.list(assetPath)
        if (children.isEmpty()) {
            try {
                source.open(assetPath).use { input ->
                    destFile.parentFile?.mkdirs()
                    destFile.outputStream().use { output ->
                        input.copyTo(output, bufferSize = 64 * 1024)
                    }
                }
            } catch (_: FileNotFoundException) {
                // Empty asset directory; ensure directory exists and continue.
                destFile.mkdirs()
            }
            return
        }

        destFile.mkdirs()
        for (child in children) {
            if (child == "." || child == ".." || child.contains('/') || child.contains('\\')) {
                continue
            }
            val nextAssetPath = if (assetPath.isEmpty()) child else "$assetPath/$child"
            copyAssetTree(source, nextAssetPath, File(destFile, child), canonicalRoot)
        }
    }
}
