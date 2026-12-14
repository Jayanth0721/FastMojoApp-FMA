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
import java.io.BufferedOutputStream
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FilterInputStream
import java.io.InputStream
import java.io.OutputStream
import java.net.Inet4Address
import java.net.NetworkInterface
import java.util.Base64
import java.util.concurrent.ConcurrentHashMap

/**
 * Android SAF filename/URI sanitization, MIME normalization, scoped-storage Downloads export,
 * chunked blob transfer staging, LAN IP resolution, and native share-sheet helpers.
 */
object ShareCastBridge {
    private const val FALLBACK_FILENAME = "upload_file.bin"
    private val UNSAFE_FILENAME_REGEX = Regex("[:*?\"<>|\\u0000-\\u001F]")
    private val SAFE_TRANSFER_ID_REGEX = Regex("[^A-Za-z0-9_-]")

    const val STREAM_BUFFER_SIZE: Int = 64 * 1024
    const val MAX_DATA_URL_BYTES: Int = 16 * 1024 * 1024
    const val MAX_BLOB_DOWNLOAD_BYTES: Long = 512L * 1024 * 1024
    const val MAX_BLOB_CHUNK_BASE64_CHARS: Int = 1024 * 1024

    /** Scoped storage destination strategy selected per Android API level. */
    enum class DownloadTarget {
        MEDIA_STORE_DOWNLOADS,
        LEGACY_EXTERNAL_DOWNLOADS,
    }

    /** Parsed RFC 2397 `data:` URI metadata + raw payload slice. */
    data class DataUrlSpec(
        val mimeType: String?,
        val isBase64: Boolean,
        val payload: String,
    )

    /** Result of a completed chunked `blob:` download written to sandbox storage. */
    data class CompletedBlob(
        val tempFile: File,
        val fileName: String,
        val mimeType: String?,
    )

    private class BoundedInputStream(
        input: InputStream,
        private val maxBytes: Long,
    ) : FilterInputStream(input) {
        private var bytesRead: Long = 0

        override fun read(): Int {
            val b = super.read()
            if (b != -1) {
                bytesRead++
                if (bytesRead > maxBytes) {
                    throw IllegalStateException("Download exceeds maximum allowed size ($maxBytes bytes)")
                }
            }
            return b
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            val n = super.read(b, off, len)
            if (n > 0) {
                bytesRead += n
                if (bytesRead > maxBytes) {
                    throw IllegalStateException("Download exceeds maximum allowed size ($maxBytes bytes)")
                }
            }
            return n
        }
    }

    /**
     * Stages multi-chunk `blob:` transfers directly to sandbox temp files so large browser blobs
     * never allocate a monolithic DataURL string or `ByteArray` on the Android heap.
     */
    class BlobTransferManager(
        private val stagingDir: File,
        private val maxTotalBytes: Long = MAX_BLOB_DOWNLOAD_BYTES,
    ) {
        private class Session(
            val tempFile: File,
            val output: OutputStream,
            val fileName: String,
            val mimeType: String?,
            var bytesWritten: Long = 0L,
        )

        private val sessions = ConcurrentHashMap<String, Session>()
        private var closed = false

        @Synchronized
        fun start(transferId: String, rawFileName: String, mimeType: String?) {
            if (closed) {
                throw IllegalStateException("BlobTransferManager is closed")
            }
            val safeId = transferId.replace(SAFE_TRANSFER_ID_REGEX, "_")
                .ifEmpty { "blob_${System.nanoTime()}" }
            abort(safeId)
            stagingDir.mkdirs()

            val fileName = sanitizeDisplayName(rawFileName)
            val tempFile = File(stagingDir, "$safeId.part")
            val rootPath = stagingDir.canonicalFile.path
            val tempPath = tempFile.canonicalFile.path
            if (!tempPath.startsWith("$rootPath${File.separator}")) {
                throw SecurityException("Blocked unsafe blob staging path: $tempPath")
            }
            val output = BufferedOutputStream(tempFile.outputStream(), STREAM_BUFFER_SIZE)
            sessions[safeId] = Session(tempFile, output, fileName, mimeType)
        }

        @Synchronized
        fun appendBase64Chunk(transferId: String, base64Chunk: String) {
            val safeId = transferId.replace(SAFE_TRANSFER_ID_REGEX, "_")
            if (closed) {
                abort(safeId)
                throw IllegalStateException("BlobTransferManager is closed")
            }
            val session = sessions[safeId] ?: error("Unknown blob transfer: $safeId")
            if (base64Chunk.length > MAX_BLOB_CHUNK_BASE64_CHARS) {
                abort(safeId)
                throw IllegalArgumentException("Blob chunk exceeds allowed frame size")
            }
            val decoded = try {
                Base64.getMimeDecoder().decode(base64Chunk)
            } catch (e: IllegalArgumentException) {
                abort(safeId)
                throw e
            }
            if (session.bytesWritten + decoded.size > maxTotalBytes) {
                abort(safeId)
                throw IllegalStateException("Blob download exceeds maximum size ($maxTotalBytes bytes)")
            }
            session.output.write(decoded)
            session.bytesWritten += decoded.size
        }

        @Synchronized
        fun finishToTempFile(transferId: String): CompletedBlob? {
            val safeId = transferId.replace(SAFE_TRANSFER_ID_REGEX, "_")
            if (closed) {
                abort(safeId)
                return null
            }
            val session = sessions.remove(safeId) ?: return null
            session.output.flush()
            session.output.close()
            return CompletedBlob(session.tempFile, session.fileName, session.mimeType)
        }

        @Synchronized
        fun abort(transferId: String) {
            val safeId = transferId.replace(SAFE_TRANSFER_ID_REGEX, "_")
            val session = sessions.remove(safeId) ?: return
            runCatching { session.output.close() }
            runCatching { session.tempFile.delete() }
        }

        @Synchronized
        fun abortAll() {
            for (id in sessions.keys.toList()) {
                abort(id)
            }
        }

        @Synchronized
        fun close() {
            closed = true
            abortAll()
        }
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

    /** Returns `true` when runtime `WRITE_EXTERNAL_STORAGE` is required to write to Downloads (API 26-28). */
    fun needsLegacyWritePermission(sdkInt: Int = Build.VERSION.SDK_INT): Boolean =
        sdkInt < Build.VERSION_CODES.Q

    /**
     * Resolves WebView `FileChooserParams.acceptTypes` into Android `EXTRA_MIME_TYPES`.
     *
     * Immediately returns `emptyArray()` whenever the any-MIME wildcard appears (even alongside specific types)
     * or when an extension cannot be resolved so the SAF picker never hides valid user files.
     */
    fun resolveAcceptMimeTypes(
        acceptTypes: Array<String>?,
        extensionToMime: (String) -> String?,
    ): Array<String> {
        if (acceptTypes.isNullOrEmpty()) return emptyArray()
        val resolved = LinkedHashSet<String>()
        for (raw in acceptTypes) {
            for (token in raw.split(',')) {
                val entry = token.trim()
                if (entry.isEmpty()) continue
                if (entry == "*/*") return emptyArray()
                if (entry.contains('/')) {
                    resolved.add(entry)
                } else if (entry.startsWith('.')) {
                    val ext = entry.removePrefix(".").lowercase()
                    val mapped = extensionToMime(ext)
                    if (!mapped.isNullOrBlank()) {
                        resolved.add(mapped)
                    } else {
                        return emptyArray()
                    }
                } else {
                    return emptyArray()
                }
            }
        }
        return resolved.toTypedArray()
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

    /** Parses an RFC 2397 `data:` URI header and payload without allocating decoded bytes. */
    fun parseDataUrlSpec(dataUrl: String): DataUrlSpec {
        if (!dataUrl.startsWith("data:", ignoreCase = true)) {
            throw IllegalArgumentException("Expected data: URI")
        }
        val commaIdx = dataUrl.indexOf(',')
        if (commaIdx < 0) {
            throw IllegalArgumentException("Malformed data: URI missing comma separator")
        }
        val header = dataUrl.substring(5, commaIdx)
        val tokens = if (header.isEmpty()) emptyList() else header.split(';')
        val isBase64 = tokens.any { it.trim().equals("base64", ignoreCase = true) }
        val mime = tokens.firstOrNull()?.trim()?.takeIf { it.contains('/') }
        val payload = dataUrl.substring(commaIdx + 1)
        return DataUrlSpec(mimeType = mime, isBase64 = isBase64, payload = payload)
    }

    /** Percent-decodes a non-base64 `data:` URI payload while preserving literal `+` characters. */
    fun percentDecodeDataPayload(raw: String, maxBytes: Int = MAX_DATA_URL_BYTES): ByteArray {
        val out = ByteArrayOutputStream(minOf(raw.length, 4096))
        var i = 0
        while (i < raw.length) {
            val ch = raw[i]
            if (ch == '%' && i + 2 < raw.length) {
                val hi = raw[i + 1].digitToIntOrNull(16)
                val lo = raw[i + 2].digitToIntOrNull(16)
                if (hi != null && lo != null) {
                    if (out.size() + 1 > maxBytes) {
                        throw IllegalStateException("Data URI exceeds max size ($maxBytes bytes)")
                    }
                    out.write((hi shl 4) or lo)
                    i += 3
                    continue
                }
            }
            val utf8 = ch.toString().toByteArray(Charsets.UTF_8)
            if (out.size() + utf8.size > maxBytes) {
                throw IllegalStateException("Data URI exceeds max size ($maxBytes bytes)")
            }
            out.write(utf8)
            i++
        }
        return out.toByteArray()
    }

    /**
     * Opens a streaming [InputStream] for either `;base64` or plain/percent-encoded `data:` URIs
     * while enforcing [maxBytes] before and during streaming.
     */
    fun openDataUrlStream(
        dataUrl: String,
        mimeHint: String? = null,
        maxBytes: Int = MAX_DATA_URL_BYTES,
    ): Pair<String, InputStream> {
        val spec = parseDataUrlSpec(dataUrl)
        val resolvedMime = spec.mimeType ?: mimeHint ?: "text/plain"
        val stream: InputStream = if (spec.isBase64) {
            val estimatedBytes = (spec.payload.length.toLong() * 3L) / 4L
            if (estimatedBytes > maxBytes.toLong() + 4L) {
                throw IllegalStateException("Base64 data URI exceeds max size ($maxBytes bytes)")
            }
            val decodedStream = Base64.getMimeDecoder().wrap(spec.payload.byteInputStream(Charsets.US_ASCII))
            BoundedInputStream(decodedStream, maxBytes.toLong())
        } else {
            ByteArrayInputStream(percentDecodeDataPayload(spec.payload, maxBytes))
        }
        return resolvedMime to stream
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
                input.copyTo(output, bufferSize = STREAM_BUFFER_SIZE)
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
        val safeMime = mimeType?.takeIf { it.isNotBlank() } ?: "application/octet-stream"

        return when (selectDownloadTarget()) {
            DownloadTarget.MEDIA_STORE_DOWNLOADS -> saveViaMediaStore(context, fileName, safeMime, input)
            DownloadTarget.LEGACY_EXTERNAL_DOWNLOADS -> saveViaLegacyDownloads(context, fileName, safeMime, input)
        }
    }

    /** Streams a `data:` URI (base64 or percent-encoded) to Android Downloads with bounded memory. */
    fun saveDataUrlToDownloads(
        context: Context,
        rawFileName: String,
        mimeHint: String?,
        dataUrl: String,
    ): Uri? {
        val (resolvedMime, stream) = openDataUrlStream(dataUrl, mimeHint)
        return stream.use { input ->
            saveStreamToDownloads(
                context = context,
                rawFileName = rawFileName,
                mimeType = resolvedMime,
                input = input,
            )
        }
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
                input.copyTo(out, bufferSize = STREAM_BUFFER_SIZE)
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
            input.copyTo(out, bufferSize = STREAM_BUFFER_SIZE)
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
