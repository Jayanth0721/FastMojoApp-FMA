package com.fastmojo.app

import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.media.MediaScannerConnection
import android.net.ConnectivityManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import androidx.core.content.FileProvider
import java.io.ByteArrayInputStream
import java.io.File
import java.io.InputStream
import java.net.Inet4Address
import java.net.NetworkInterface
import java.util.Base64

/**
 * Android SAF filename/URI sanitization, scoped-storage Downloads export, LAN IP resolution,
 * and native share-sheet / Cast intent helpers.
 */
object ShareCastBridge {
    private const val FALLBACK_FILENAME = "upload_file.bin"
    private val UNSAFE_FILENAME_REGEX = Regex("[:*?\"<>|\\u0000-\\u001F]")

    /** Scoped storage destination strategy selected per Android API level. */
    enum class DownloadTarget {
        MEDIA_STORE_DOWNLOADS,
        LEGACY_EXTERNAL_DOWNLOADS,
    }

    /**
     * Strips path separators, traversal markers (`..`), control chars, and reserved symbols
     * while preserving valid Unicode characters.
     */
    fun sanitizeDisplayName(raw: String): String {
        val base = raw.replace('\\', '/')
            .substringAfterLast('/')
            .replace("..", "")
        val clean = base.replace(UNSAFE_FILENAME_REGEX, "_").trim()
        return if (clean.isEmpty() || clean == ".") FALLBACK_FILENAME else clean
    }

    /** Routes exports to `MediaStore.Downloads` on Android Q+ (API 29+) and public Downloads below Q. */
    fun selectDownloadTarget(sdkInt: Int = Build.VERSION.SDK_INT): DownloadTarget =
        if (sdkInt >= Build.VERSION_CODES.Q) {
            DownloadTarget.MEDIA_STORE_DOWNLOADS
        } else {
            DownloadTarget.LEGACY_EXTERNAL_DOWNLOADS
        }

    /** Checks whether [host] belongs to loopback or RFC1918/mDNS private LAN ranges. */
    fun isPrivateLanHost(host: String): Boolean {
        val h = host.trim().lowercase()
        if (h == "localhost" || h == "127.0.0.1" || h == "::1" || h == "[::1]" || h.endsWith(".local")) {
            return true
        }
        val parts = h.split('.')
        if (parts.size != 4) return false
        val octets = parts.map { it.toIntOrNull() ?: return false }
        if (octets.any { it !in 0..255 }) return false
        val (a, b, _, _) = octets
        return a == 10 ||
            (a == 192 && b == 168) ||
            (a == 172 && b in 16..31) ||
            (a == 169 && b == 254)
    }

    /** Resolves a safe display name for an Android `content://` SAF URI. */
    fun resolveDisplayName(contentResolver: ContentResolver, uri: Uri): String {
        var name: String? = null
        runCatching {
            contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (idx >= 0) {
                        name = cursor.getString(idx)
                    }
                }
            }
        }
        return sanitizeDisplayName(name ?: uri.lastPathSegment.orEmpty())
    }

    /** Streams a SAF URI into [destDir] using bounded 64 KB chunks and canonical path verification. */
    fun copyUriToSandbox(context: Context, uri: Uri, destDir: File): File {
        destDir.mkdirs()
        val safeName = resolveDisplayName(context.contentResolver, uri)
        val outFile = uniqueFile(destDir, safeName)
        val rootPath = destDir.canonicalFile.path
        val outPath = outFile.canonicalFile.path
        if (!outPath.startsWith("$rootPath${File.separator}")) {
            throw SecurityException("Blocked unsafe sandbox write: $outPath")
        }

        context.contentResolver.openInputStream(uri)?.use { input ->
            outFile.outputStream().use { output ->
                input.copyTo(output, bufferSize = 64 * 1024)
            }
        } ?: throw IllegalStateException("Unable to open input stream for URI: $uri")
        return outFile
    }

    /** Streams [input] into Android's user-visible `Downloads` directory using scoped storage on Q+. */
    fun saveStreamToDownloads(
        context: Context,
        rawFileName: String,
        mimeType: String?,
        input: InputStream,
    ): Uri? {
        val fileName = sanitizeDisplayName(rawFileName)
        val safeMime = mimeType?.takeIf { it.isNotBlank() && it != "application/octet-stream" }
            ?: "application/octet-stream"

        return when (selectDownloadTarget()) {
            DownloadTarget.MEDIA_STORE_DOWNLOADS -> saveViaMediaStore(context, fileName, safeMime, input)
            DownloadTarget.LEGACY_EXTERNAL_DOWNLOADS -> saveViaLegacyDownloads(context, fileName, safeMime, input)
        }
    }

    /** Decodes a `data:` URI (or raw base64 payload) and saves it to Downloads. */
    fun saveDataUrlToDownloads(
        context: Context,
        rawFileName: String,
        mimeHint: String?,
        dataUrlOrBase64: String,
    ): Uri? {
        val commaIdx = dataUrlOrBase64.indexOf(',')
        val header = if (commaIdx > 0) dataUrlOrBase64.substring(0, commaIdx) else ""
        val payload = if (commaIdx >= 0) dataUrlOrBase64.substring(commaIdx + 1) else dataUrlOrBase64
        val parsedMime = header.removePrefix("data:").substringBefore(';').takeIf { it.contains('/') }
        val bytes = Base64.getMimeDecoder().decode(payload)
        return saveStreamToDownloads(
            context = context,
            rawFileName = rawFileName,
            mimeType = parsedMime ?: mimeHint,
            input = ByteArrayInputStream(bytes),
        )
    }

    private fun saveViaMediaStore(
        context: Context,
        fileName: String,
        mimeType: String,
        input: InputStream,
    ): Uri? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return null
        val resolver = context.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, fileName)
            put(MediaStore.Downloads.MIME_TYPE, mimeType)
            put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: return null
        return try {
            resolver.openOutputStream(uri)?.use { out ->
                input.copyTo(out, bufferSize = 64 * 1024)
            } ?: error("Failed to open MediaStore output stream")
            values.clear()
            values.put(MediaStore.Downloads.IS_PENDING, 0)
            resolver.update(uri, values, null, null)
            uri
        } catch (t: Throwable) {
            runCatching { resolver.delete(uri, null, null) }
            throw t
        }
    }

    @Suppress("DEPRECATION")
    private fun saveViaLegacyDownloads(
        context: Context,
        fileName: String,
        mimeType: String,
        input: InputStream,
    ): Uri {
        val downloadsDir = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
        downloadsDir.mkdirs()
        val destFile = uniqueFile(downloadsDir, fileName)
        destFile.outputStream().use { out ->
            input.copyTo(out, bufferSize = 64 * 1024)
        }
        MediaScannerConnection.scanFile(context, arrayOf(destFile.absolutePath), arrayOf(mimeType), null)
        return Uri.fromFile(destFile)
    }

    /** Launches Android's system share sheet for a Watch / Movie Party URL or message. */
    fun shareTextOrUrl(context: Context, title: String, text: String, url: String) {
        val body = listOf(text.trim(), url.trim()).filter { it.isNotEmpty() }.distinct().joinToString("\n")
        val sendIntent = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            if (title.isNotBlank()) putExtra(Intent.EXTRA_SUBJECT, title)
            putExtra(Intent.EXTRA_TEXT, body)
        }
        val chooser = Intent.createChooser(sendIntent, title.ifBlank { context.getString(R.string.app_name) })
        if (context !is android.app.Activity) {
            chooser.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(chooser)
    }

    /** Shares a local app-sandbox file via `FileProvider` without exposing `file://` URIs. */
    fun shareFile(context: Context, file: File, mimeType: String) {
        val authority = "${context.packageName}.fileprovider"
        val contentUri = FileProvider.getUriForFile(context, authority, file)
        val sendIntent = Intent(Intent.ACTION_SEND).apply {
            type = mimeType.ifBlank { "*/*" }
            putExtra(Intent.EXTRA_STREAM, contentUri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        val chooser = Intent.createChooser(sendIntent, file.name)
        if (context !is android.app.Activity) {
            chooser.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(chooser)
    }

    /**
     * Resolves the device's active private LAN IPv4 address for Cast/Movie Party URLs,
     * falling back to `127.0.0.1` when offline.
     */
    fun getDeviceLanIp(context: Context): String {
        val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
        val activeNetwork = cm?.activeNetwork
        val linkProps = if (activeNetwork != null) cm.getLinkProperties(activeNetwork) else null
        val linkCandidate = linkProps?.linkAddresses
            ?.map { it.address }
            ?.filterIsInstance<Inet4Address>()
            ?.firstOrNull { !it.isLoopbackAddress && isPrivateLanHost(it.hostAddress.orEmpty()) }
        if (linkCandidate?.hostAddress != null) {
            return linkCandidate.hostAddress!!
        }

        val candidates = mutableListOf<String>()
        runCatching {
            val ifaces = NetworkInterface.getNetworkInterfaces() ?: return@runCatching
            for (iface in ifaces) {
                if (!iface.isUp || iface.isLoopback) continue
                for (addr in iface.inetAddresses) {
                    if (addr is Inet4Address && !addr.isLoopbackAddress) {
                        val host = addr.hostAddress ?: continue
                        if (isPrivateLanHost(host)) {
                            candidates.add(host)
                        }
                    }
                }
            }
        }
        return candidates.firstOrNull { it.startsWith("192.168.") }
            ?: candidates.firstOrNull()
            ?: "127.0.0.1"
    }

    private fun uniqueFile(dir: File, fileName: String): File {
        val initial = File(dir, fileName)
        if (!initial.exists()) return initial
        val dot = fileName.lastIndexOf('.')
        val stem = if (dot > 0) fileName.substring(0, dot) else fileName
        val ext = if (dot > 0) fileName.substring(dot) else ""
        var index = 1
        while (true) {
            val candidate = File(dir, "${stem}_$index$ext")
            if (!candidate.exists()) return candidate
            index++
        }
    }
}
