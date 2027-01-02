package com.fastmojo.app

import android.Manifest
import android.app.PendingIntent
import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.MediaMetadataRetriever
import android.media.ThumbnailUtils
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.util.Log
import android.util.Size
import androidx.core.content.ContextCompat
import java.io.ByteArrayOutputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import org.json.JSONArray
import org.json.JSONObject

/**
 * Queries device `MediaStore` folders/files for the Image 4 `Play Local` Folders browser
 * and returns detached read-only POSIX file descriptors for zero-copy HTTP 206 streaming.
 *
 * Security invariants:
 * - Folder IDs must match `^(v|a)_-?\d+$` and item IDs must match `^(v|a)_\d+$`.
 * - Selection queries use parameterized `selectionArgs` (never concatenated IDs).
 * - Only read-only (`"r"`) MediaStore content URIs are opened; no arbitrary filesystem paths.
 */
object LocalMediaBridge {
    private val FOLDER_ID_RE = Regex("^(v|a|i)_-?\\d+$")
    private val ITEM_ID_RE = Regex("^(v|a|i)_\\d+$")
    private val SIDECAR_ID_RE = Regex("^s_\\d+$")
    private val SUBTITLE_SIDECAR_EXTENSIONS = setOf("srt", "vtt", "ass", "ssa", "smi", "sami", "lrc")
    private val DOCUMENT_EXTENSIONS = setOf(
        "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx",
        "txt", "csv", "md", "rtf", "odt", "ods", "odp",
    )
    private const val TAG = "LocalMediaBridge"
    private const val MAX_ITEMS_PER_QUERY = 2_000

    @Volatile
    private var appContext: Context? = null

    @Volatile
    private var permissionRequester: (() -> Unit)? = null

    fun attach(context: Context, onRequestPermission: () -> Unit) {
        appContext = context.applicationContext
        permissionRequester = onRequestPermission
        CoreBridge.registerLocalMediaHandlers(
            listFolders = { ctxListFolders() },
            listItems = { folderId -> ctxListFolderItems(folderId) },
            openFd = { itemId -> ctxOpenItemFd(itemId) },
            requestPermission = {
                permissionRequester?.invoke()
            },
            listSidecars = { itemId -> ctxListSidecarSubtitles(itemId) },
            getThumb = { itemId -> ctxGetThumbBytes(itemId) },
            setFavorite = { itemId, favorite -> ctxSetFavorite(itemId, favorite) },
            listSystemTrash = { ctxListSystemTrash() },
            trashAction = { action, idsJson -> ctxSystemTrashAction(action, idsJson) },
            notifyPaths = { pathsJson -> ctxNotifyPathsChanged(pathsJson) },
        )
    }

    fun detach() {
        permissionRequester = null
        appContext = null
        CoreBridge.registerLocalMediaHandlers(null, null, null, null, null, null, null, null, null, null)
    }

    /** Required runtime permissions for scanning local video/audio folders on the current API level. */
    fun requiredPermissions(): Array<String> = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        arrayOf(
            Manifest.permission.READ_MEDIA_VIDEO,
            Manifest.permission.READ_MEDIA_AUDIO,
            Manifest.permission.READ_MEDIA_IMAGES,
        )
    } else {
        arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE)
    }

    /** Returns true when at least one required local media read permission is granted. */
    fun hasMediaPermission(context: Context): Boolean =
        requiredPermissions().any { perm ->
            ContextCompat.checkSelfPermission(context, perm) == PackageManager.PERMISSION_GRANTED
        }

    /** Returns required permissions not yet granted on the current API level. */
    fun missingPermissions(context: Context): Array<String> =
        requiredPermissions().filter { perm ->
            ContextCompat.checkSelfPermission(context, perm) != PackageManager.PERMISSION_GRANTED
        }.toTypedArray()

    internal fun isValidFolderId(folderId: String): Boolean = FOLDER_ID_RE.matches(folderId)

    internal fun isValidItemId(itemId: String): Boolean = ITEM_ID_RE.matches(itemId)

    internal fun isValidSidecarId(itemId: String): Boolean = SIDECAR_ID_RE.matches(itemId)

    private fun hasPermissionForPrefix(ctx: Context, prefix: String): Boolean = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        val perm = when (prefix) {
            "v" -> Manifest.permission.READ_MEDIA_VIDEO
            "i" -> Manifest.permission.READ_MEDIA_IMAGES
            else -> Manifest.permission.READ_MEDIA_AUDIO
        }
        ContextCompat.checkSelfPermission(ctx, perm) == PackageManager.PERMISSION_GRANTED
    } else {
        ContextCompat.checkSelfPermission(ctx, Manifest.permission.READ_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED
    }

    private fun ctxListFolders(): String {
        val ctx = appContext ?: return unavailableJson()
        if (!hasMediaPermission(ctx)) {
            return permissionRequiredJson()
        }
        val folders = JSONArray()
        val errors = mutableListOf<String>()
        appendFoldersForCollection(ctx, "v", MediaStore.Video.Media.EXTERNAL_CONTENT_URI, "video", folders, errors)
        appendFoldersForCollection(ctx, "a", MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, "audio", folders, errors)
        appendFoldersForCollection(ctx, "i", MediaStore.Images.Media.EXTERNAL_CONTENT_URI, "image", folders, errors)
        appendDocumentFolders(ctx, folders, errors)
        val sorted = sortFoldersJson(folders)
        val hasAllFiles = Build.VERSION.SDK_INT < Build.VERSION_CODES.R || Environment.isExternalStorageManager()
        val res = JSONObject()
            .put("supported", true)
            .put("permission_required", false)
            .put("all_files_required", !hasAllFiles && !hasAnyDocumentFolder(sorted))
            .put("folders", sorted)
        if (errors.isNotEmpty()) {
            res.put("error", errors.joinToString("; "))
        }
        return res.toString()
    }

    private fun hasAnyDocumentFolder(folders: JSONArray): Boolean {
        for (i in 0 until folders.length()) {
            if (folders.optJSONObject(i)?.optString("kind") == "document") return true
        }
        return false
    }

    private fun appendFoldersForCollection(
        ctx: Context,
        prefix: String,
        collection: Uri,
        kind: String,
        out: JSONArray,
        errors: MutableList<String>,
    ) {
        val hasPerm = hasPermissionForPrefix(ctx, prefix)
        if (!hasPerm) return

        val projectionList = mutableListOf(
            MediaStore.MediaColumns.BUCKET_ID,
            MediaStore.MediaColumns.BUCKET_DISPLAY_NAME,
            MediaStore.MediaColumns.SIZE,
        )
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            projectionList.add(MediaStore.MediaColumns.RELATIVE_PATH)
        } else {
            projectionList.add(MediaStore.MediaColumns.DATA)
        }
        val projection = projectionList.toTypedArray()
        data class Acc(val name: String, var count: Int, var totalSize: Long)
        val buckets = LinkedHashMap<String, Acc>()

        runCatching {
            ctx.contentResolver.query(collection, projection, null, null, null)?.use { cursor ->
                val idCol = cursor.getColumnIndex(MediaStore.MediaColumns.BUCKET_ID)
                val nameCol = cursor.getColumnIndex(MediaStore.MediaColumns.BUCKET_DISPLAY_NAME)
                val sizeCol = cursor.getColumnIndex(MediaStore.MediaColumns.SIZE)
                val pathCol = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    cursor.getColumnIndex(MediaStore.MediaColumns.RELATIVE_PATH)
                } else {
                    cursor.getColumnIndex(MediaStore.MediaColumns.DATA)
                }
                var seen = 0
                while (cursor.moveToNext() && seen < MAX_ITEMS_PER_QUERY) {
                    seen++
                    val bucketId = if (idCol >= 0 && !cursor.isNull(idCol)) {
                        cursor.getInt(idCol).toString()
                    } else {
                        "0"
                    }
                    val displayName = if (nameCol >= 0) cursor.getString(nameCol).orEmpty() else ""
                    val pathHint = if (pathCol >= 0) cursor.getString(pathCol).orEmpty() else ""
                    val fallbackName = pathHint
                        .replace('\\', '/')
                        .trimEnd('/')
                        .substringAfterLast('/')
                        .trim()
                    val name = displayName.ifBlank { fallbackName.ifBlank { "Internal Storage" } }
                    val size = if (sizeCol >= 0 && !cursor.isNull(sizeCol)) cursor.getLong(sizeCol).coerceAtLeast(0L) else 0L
                    val existing = buckets[bucketId]
                    if (existing == null) {
                        buckets[bucketId] = Acc(name, 1, size)
                    } else {
                        existing.count += 1
                        existing.totalSize += size
                    }
                }
            }
        }.onFailure { ex ->
            val msg = "$kind: ${ex.javaClass.simpleName}: ${ex.message.orEmpty()}"
            Log.w(TAG, msg, ex)
            errors.add(msg)
        }

        for ((bucketId, acc) in buckets) {
            out.put(
                JSONObject()
                    .put("id", "${prefix}_$bucketId")
                    .put("name", acc.name)
                    .put("count", acc.count)
                    .put("total_size", acc.totalSize)
                    .put("kind", kind),
            )
        }
    }

    private fun appendDocumentFolders(
        ctx: Context,
        out: JSONArray,
        errors: MutableList<String>,
    ) {
        val projectionList = mutableListOf(
            MediaStore.MediaColumns.BUCKET_ID,
            MediaStore.MediaColumns.BUCKET_DISPLAY_NAME,
            MediaStore.MediaColumns.DISPLAY_NAME,
            MediaStore.MediaColumns.SIZE,
        )
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            projectionList.add(MediaStore.MediaColumns.RELATIVE_PATH)
        } else {
            projectionList.add(MediaStore.MediaColumns.DATA)
        }
        data class Acc(val name: String, var count: Int, var totalSize: Long)
        val buckets = LinkedHashMap<String, Acc>()

        runCatching {
            val collection = MediaStore.Files.getContentUri("external")
            val clauses = mutableListOf<String>()
            val args = mutableListOf<String>()
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                clauses.add("${MediaStore.Files.FileColumns.MEDIA_TYPE} = ${MediaStore.Files.FileColumns.MEDIA_TYPE_DOCUMENT}")
            }
            for (ext in DOCUMENT_EXTENSIONS) {
                clauses.add("LOWER(${MediaStore.MediaColumns.DISPLAY_NAME}) LIKE ?")
                args.add("%.$ext")
            }
            val selection = clauses.joinToString(" OR ")
            ctx.contentResolver.query(
                collection,
                projectionList.toTypedArray(),
                selection,
                args.toTypedArray(),
                null,
            )?.use { cursor ->
                val idCol = cursor.getColumnIndex(MediaStore.MediaColumns.BUCKET_ID)
                val bNameCol = cursor.getColumnIndex(MediaStore.MediaColumns.BUCKET_DISPLAY_NAME)
                val nameCol = cursor.getColumnIndex(MediaStore.MediaColumns.DISPLAY_NAME)
                val sizeCol = cursor.getColumnIndex(MediaStore.MediaColumns.SIZE)
                val pathCol = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    cursor.getColumnIndex(MediaStore.MediaColumns.RELATIVE_PATH)
                } else {
                    cursor.getColumnIndex(MediaStore.MediaColumns.DATA)
                }
                var seen = 0
                while (cursor.moveToNext() && seen < 20_000) {
                    seen++
                    val fileName = if (nameCol >= 0) cursor.getString(nameCol).orEmpty() else ""
                    val ext = fileName.substringAfterLast('.', "").lowercase()
                    if (ext !in DOCUMENT_EXTENSIONS) continue
                    val bucketId = if (idCol >= 0 && !cursor.isNull(idCol)) {
                        cursor.getInt(idCol).toString()
                    } else {
                        "0"
                    }
                    val displayName = if (bNameCol >= 0) cursor.getString(bNameCol).orEmpty() else ""
                    val pathHint = if (pathCol >= 0) cursor.getString(pathCol).orEmpty() else ""
                    val fallbackName = pathHint
                        .replace('\\', '/')
                        .trimEnd('/')
                        .substringAfterLast('/')
                        .trim()
                    val name = displayName.ifBlank { fallbackName.ifBlank { "Documents" } }
                    val size = if (sizeCol >= 0 && !cursor.isNull(sizeCol)) cursor.getLong(sizeCol).coerceAtLeast(0L) else 0L
                    val existing = buckets[bucketId]
                    if (existing == null) {
                        buckets[bucketId] = Acc(name, 1, size)
                    } else {
                        existing.count += 1
                        existing.totalSize += size
                    }
                }
            }
        }.onFailure { ex ->
            val msg = "document: ${ex.javaClass.simpleName}: ${ex.message.orEmpty()}"
            Log.w(TAG, msg, ex)
            errors.add(msg)
        }

        for ((bucketId, acc) in buckets) {
            out.put(
                JSONObject()
                    .put("id", "d_$bucketId")
                    .put("name", acc.name)
                    .put("count", acc.count)
                    .put("total_size", acc.totalSize)
                    .put("kind", "document"),
            )
        }
    }

    private fun sortFoldersJson(folders: JSONArray): JSONArray {
        val list = ArrayList<JSONObject>(folders.length())
        for (i in 0 until folders.length()) {
            list.add(folders.getJSONObject(i))
        }
        list.sortBy { it.optString("name").lowercase() }
        val sorted = JSONArray()
        for (obj in list) sorted.put(obj)
        return sorted
    }

    private fun ctxListFolderItems(folderId: String): String {
        val ctx = appContext ?: return emptyFolderJson(folderId)
        if (!hasMediaPermission(ctx) || !isValidFolderId(folderId)) {
            return emptyFolderJson(folderId)
        }
        val prefix = folderId.substringBefore('_')
        val bucketId = folderId.substringAfter('_')
        val isVideo = prefix == "v"
        val isImage = prefix == "i"
        val collection = when (prefix) {
            "v" -> MediaStore.Video.Media.EXTERNAL_CONTENT_URI
            "i" -> MediaStore.Images.Media.EXTERNAL_CONTENT_URI
            else -> MediaStore.Audio.Media.EXTERNAL_CONTENT_URI
        }
        val category = when (prefix) {
            "v" -> "video"
            "i" -> "image"
            else -> "audio"
        }
        val projection = mutableListOf(
            MediaStore.MediaColumns._ID,
            MediaStore.MediaColumns.DISPLAY_NAME,
            MediaStore.MediaColumns.SIZE,
            MediaStore.MediaColumns.MIME_TYPE,
            MediaStore.MediaColumns.DATE_MODIFIED,
            MediaStore.MediaColumns.BUCKET_DISPLAY_NAME,
            MediaStore.MediaColumns.DATA,
        )
        if (!isImage) {
            projection.add(MediaStore.MediaColumns.DURATION)
        }
        if (isVideo || isImage) {
            projection.add(MediaStore.MediaColumns.WIDTH)
            projection.add(MediaStore.MediaColumns.HEIGHT)
        }
        val favoritesSupported = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
        if (favoritesSupported) {
            projection.add(MediaStore.MediaColumns.IS_FAVORITE)
        }

        val items = JSONArray()
        var folderName = ""
        runCatching {
            ctx.contentResolver.query(
                collection,
                projection.toTypedArray(),
                "${MediaStore.MediaColumns.BUCKET_ID} = ?",
                arrayOf(bucketId),
                "${MediaStore.MediaColumns.DISPLAY_NAME} COLLATE NOCASE ASC",
            )?.use { cursor ->
                val idCol = cursor.getColumnIndex(MediaStore.MediaColumns._ID)
                val nameCol = cursor.getColumnIndex(MediaStore.MediaColumns.DISPLAY_NAME)
                val sizeCol = cursor.getColumnIndex(MediaStore.MediaColumns.SIZE)
                val mimeCol = cursor.getColumnIndex(MediaStore.MediaColumns.MIME_TYPE)
                val modCol = cursor.getColumnIndex(MediaStore.MediaColumns.DATE_MODIFIED)
                val durCol = if (!isImage) cursor.getColumnIndex(MediaStore.MediaColumns.DURATION) else -1
                val bNameCol = cursor.getColumnIndex(MediaStore.MediaColumns.BUCKET_DISPLAY_NAME)
                val dataCol = cursor.getColumnIndex(MediaStore.MediaColumns.DATA)
                val wCol = if (isVideo || isImage) cursor.getColumnIndex(MediaStore.MediaColumns.WIDTH) else -1
                val hCol = if (isVideo || isImage) cursor.getColumnIndex(MediaStore.MediaColumns.HEIGHT) else -1
                val favCol = if (favoritesSupported) cursor.getColumnIndex(MediaStore.MediaColumns.IS_FAVORITE) else -1

                var seen = 0
                while (cursor.moveToNext() && seen < MAX_ITEMS_PER_QUERY) {
                    seen++
                    if (idCol < 0) continue
                    val rawId = cursor.getLong(idCol)
                    if (rawId < 0L) continue
                    val itemId = "${prefix}_$rawId"
                    val name = if (nameCol >= 0) cursor.getString(nameCol).orEmpty().ifBlank { "media_$rawId" } else "media_$rawId"
                    val size = if (sizeCol >= 0) cursor.getLong(sizeCol).coerceAtLeast(0L) else 0L
                    val mime = if (mimeCol >= 0) cursor.getString(mimeCol).orEmpty() else ""
                    val mod = if (modCol >= 0 && !cursor.isNull(modCol)) cursor.getLong(modCol).toDouble() else null
                    val durMs = if (durCol >= 0 && !cursor.isNull(durCol)) cursor.getLong(durCol) else -1L
                    val isFav = favCol >= 0 && !cursor.isNull(favCol) && cursor.getInt(favCol) != 0
                    if (folderName.isEmpty() && bNameCol >= 0) {
                        folderName = cursor.getString(bNameCol).orEmpty()
                    }
                    val obj = JSONObject()
                        .put("id", itemId)
                        .put("name", name)
                        .put("size", size)
                        .put("category", category)
                        .put("mime", mime.ifBlank { if (isVideo) "video/mp4" else if (isImage) "image/jpeg" else "audio/mpeg" })
                        .put("url", "/api/media/local-stream/$itemId")
                        .put("favorite", isFav)
                    if (mod != null) obj.put("modified", mod)
                    if (durMs > 0L) obj.put("duration", durMs / 1000.0)
                    if (dataCol >= 0) {
                        val filePath = cursor.getString(dataCol).orEmpty()
                        if (filePath.isNotBlank()) obj.put("path", filePath)
                    }
                    if (wCol >= 0 && hCol >= 0 && !cursor.isNull(wCol) && !cursor.isNull(hCol)) {
                        val w = cursor.getInt(wCol)
                        val h = cursor.getInt(hCol)
                        if (w > 0 && h > 0) {
                            obj.put("width", w)
                            obj.put("height", h)
                        }
                    }
                    items.put(obj)
                }
            }
        }

        return JSONObject()
            .put("folder_id", folderId)
            .put("folder_name", folderName.ifBlank { "Media Folder" })
            .put("favorite_supported", favoritesSupported)
            .put("items", items)
            .toString()
    }

    /**
     * Best-effort external subtitle discovery for one MediaStore video/audio item.
     *
     * Queries `MediaStore.Files` in the media item's folder for sidecar subtitle extensions and
     * returns `{media_name, sidecars:[{id:"s_<rowId>", name}]}`. On Android 11+ subtitle files
     * indexed by the media scanner are readable through `MediaStore.Files` when the matching
     * video/audio media permission is granted; unrecognized/unindexed files are simply omitted.
     */
    private fun ctxListSidecarSubtitles(itemId: String): String {
        val empty = JSONObject().put("media_name", "").put("sidecars", JSONArray()).toString()
        val ctx = appContext ?: return empty
        if (!hasMediaPermission(ctx) || !isValidItemId(itemId)) return empty
        val prefix = itemId.substringBefore('_')
        val rawId = itemId.substringAfter('_').toLongOrNull() ?: return empty
        if (rawId < 0L || !hasPermissionForPrefix(ctx, prefix)) return empty
        val mediaCollection = if (prefix == "v") {
            MediaStore.Video.Media.EXTERNAL_CONTENT_URI
        } else {
            MediaStore.Audio.Media.EXTERNAL_CONTENT_URI
        }

        var mediaName = ""
        var relativePath = ""
        var parentPath = ""
        runCatching {
            val mediaProjection = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                arrayOf(
                    MediaStore.MediaColumns.DISPLAY_NAME,
                    MediaStore.MediaColumns.RELATIVE_PATH,
                    MediaStore.MediaColumns.DATA,
                )
            } else {
                arrayOf(MediaStore.MediaColumns.DISPLAY_NAME, MediaStore.MediaColumns.DATA)
            }
            ctx.contentResolver.query(
                ContentUris.withAppendedId(mediaCollection, rawId),
                mediaProjection,
                null,
                null,
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameCol = cursor.getColumnIndex(MediaStore.MediaColumns.DISPLAY_NAME)
                    if (nameCol >= 0) mediaName = cursor.getString(nameCol).orEmpty()
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        val relCol = cursor.getColumnIndex(MediaStore.MediaColumns.RELATIVE_PATH)
                        if (relCol >= 0) relativePath = cursor.getString(relCol).orEmpty()
                    }
                    val dataCol = cursor.getColumnIndex(MediaStore.MediaColumns.DATA)
                    if (dataCol >= 0) {
                        val data = cursor.getString(dataCol).orEmpty()
                        if (data.isNotBlank()) parentPath = data.substringBeforeLast('/', "").trimEnd('/')
                    }
                }
            }
        }
        mediaName = mediaName.trim()
        if (mediaName.isEmpty()) return empty
        val useRelative = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && relativePath.isNotBlank()
        if (!useRelative && parentPath.isBlank()) return empty

        val sidecars = JSONArray()
        val seenIds = HashSet<Long>()
        runCatching {
            val filesProjection = arrayOf(MediaStore.MediaColumns._ID, MediaStore.MediaColumns.DISPLAY_NAME)
            val selection: String
            val selectionArgs: Array<String>
            if (useRelative) {
                val folderRelative = if (relativePath.endsWith("/")) relativePath else "$relativePath/"
                selection = "${MediaStore.MediaColumns.RELATIVE_PATH} = ?"
                selectionArgs = arrayOf(folderRelative)
            } else {
                selection = "${MediaStore.MediaColumns.DATA} LIKE ? ESCAPE '\\'"
                selectionArgs = arrayOf(escapeLikeArg(parentPath) + "/%")
            }
            ctx.contentResolver.query(
                MediaStore.Files.getContentUri("external"),
                filesProjection,
                selection,
                selectionArgs,
                "${MediaStore.MediaColumns.DISPLAY_NAME} COLLATE NOCASE ASC",
            )?.use { cursor ->
                val idCol = cursor.getColumnIndex(MediaStore.MediaColumns._ID)
                val nameCol = cursor.getColumnIndex(MediaStore.MediaColumns.DISPLAY_NAME)
                if (idCol < 0 || nameCol < 0) return@use
                var seen = 0
                while (cursor.moveToNext() && seen < MAX_ITEMS_PER_QUERY) {
                    seen++
                    val rowId = cursor.getLong(idCol)
                    if (rowId < 0L || !seenIds.add(rowId)) continue
                    val name = cursor.getString(nameCol).orEmpty().trim()
                    if (name.isEmpty() || name.startsWith(".") || !isSubtitleSidecarName(name)) continue
                    sidecars.put(
                        JSONObject()
                            .put("id", "s_$rowId")
                            .put("name", name),
                    )
                }
            }
        }

        return JSONObject()
            .put("media_name", mediaName)
            .put("sidecars", sidecars)
            .toString()
    }

    private fun isSubtitleSidecarName(name: String): Boolean {
        val ext = name.substringAfterLast('.', "").lowercase()
        return ext in SUBTITLE_SIDECAR_EXTENSIONS
    }

    private fun escapeLikeArg(value: String): String = buildString {
        for (ch in value) {
            if (ch == '\\' || ch == '%' || ch == '_') append('\\')
            append(ch)
        }
    }

    private fun ctxOpenItemFd(itemId: String): Int {
        val ctx = appContext ?: return -1
        if (!hasMediaPermission(ctx)) return -1
        if (isValidSidecarId(itemId)) {
            val rawId = itemId.substringAfter('_').toLongOrNull() ?: return -1
            if (rawId < 0L) return -1
            val uri = ContentUris.withAppendedId(MediaStore.Files.getContentUri("external"), rawId)
            return runCatching {
                ctx.contentResolver.openFileDescriptor(uri, "r")?.detachFd() ?: -1
            }.getOrDefault(-1)
        }
        if (!isValidItemId(itemId)) return -1
        val prefix = itemId.substringBefore('_')
        val rawId = itemId.substringAfter('_').toLongOrNull() ?: return -1
        if (rawId < 0L) return -1
        val collection = when (prefix) {
            "v" -> MediaStore.Video.Media.EXTERNAL_CONTENT_URI
            "i" -> MediaStore.Images.Media.EXTERNAL_CONTENT_URI
            else -> MediaStore.Audio.Media.EXTERNAL_CONTENT_URI
        }
        val uri = ContentUris.withAppendedId(collection, rawId)
        return runCatching {
            ctx.contentResolver.openFileDescriptor(uri, "r")?.detachFd() ?: -1
        }.getOrDefault(-1)
    }

    private fun ctxGetThumbBytes(itemId: String): ByteArray {
        val ctx = appContext ?: return ByteArray(0)
        if (!hasMediaPermission(ctx) || !isValidItemId(itemId)) return ByteArray(0)
        val prefix = itemId.substringBefore('_')
        if (prefix != "v" && prefix != "i" && prefix != "a") return ByteArray(0)
        val rawId = itemId.substringAfter('_').toLongOrNull() ?: return ByteArray(0)
        if (rawId < 0L) return ByteArray(0)
        val collection = when (prefix) {
            "v" -> MediaStore.Video.Media.EXTERNAL_CONTENT_URI
            "i" -> MediaStore.Images.Media.EXTERNAL_CONTENT_URI
            else -> MediaStore.Audio.Media.EXTERNAL_CONTENT_URI
        }
        val uri = ContentUris.withAppendedId(collection, rawId)
        if (prefix == "a") {
            val embedded = runCatching {
                val mmr = android.media.MediaMetadataRetriever()
                try {
                    mmr.setDataSource(ctx, uri)
                    mmr.embeddedPicture
                } finally {
                    runCatching { mmr.release() }
                }
            }.getOrNull()
            if (embedded != null && embedded.isNotEmpty()) {
                return embedded
            }
            // Only return real embedded artwork for audio — never fall back to
            // MediaStore.loadThumbnail(), which grabs random images from the same folder.
            return ByteArray(0)
        }
        var bitmap: Bitmap? = runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                ctx.contentResolver.loadThumbnail(uri, Size(320, 320), null)
            } else if (prefix == "v") {
                @Suppress("DEPRECATION")
                MediaStore.Video.Thumbnails.getThumbnail(
                    ctx.contentResolver,
                    rawId,
                    MediaStore.Video.Thumbnails.MINI_KIND,
                    null,
                )
            } else {
                @Suppress("DEPRECATION")
                MediaStore.Images.Thumbnails.getThumbnail(
                    ctx.contentResolver,
                    rawId,
                    MediaStore.Images.Thumbnails.MINI_KIND,
                    null,
                )
            }
        }.getOrNull()
        // For videos: if MediaStore returned null or a nearly-black frame 0, grab a real frame at 3s / 1s.
        if (prefix == "v" && (bitmap == null || isNearlyBlackBitmap(bitmap))) {
            val fallback = extractVideoFrameFallback(ctx, uri)
            if (fallback != null) {
                bitmap?.recycle()
                bitmap = fallback
            }
        }
        val finalBitmap = bitmap ?: return ByteArray(0)
        return runCatching {
            val out = ByteArrayOutputStream()
            finalBitmap.compress(Bitmap.CompressFormat.JPEG, 76, out)
            finalBitmap.recycle()
            out.toByteArray()
        }.getOrDefault(ByteArray(0))
    }

    private fun isNearlyBlackBitmap(bmp: Bitmap): Boolean {
        return runCatching {
            val w = bmp.width.coerceAtLeast(1)
            val h = bmp.height.coerceAtLeast(1)
            var sum = 0L
            var count = 0
            val stepX = (w / 8).coerceAtLeast(1)
            val stepY = (h / 8).coerceAtLeast(1)
            var y = stepY / 2
            while (y < h) {
                var x = stepX / 2
                while (x < w) {
                    val px = bmp.getPixel(x, y)
                    val lum = ((px shr 16) and 0xFF) + ((px shr 8) and 0xFF) + (px and 0xFF)
                    sum += lum / 3
                    count++
                    x += stepX
                }
                y += stepY
            }
            count > 0 && (sum / count) < 18
        }.getOrDefault(false)
    }

    private fun extractVideoFrameFallback(ctx: Context, uri: Uri): Bitmap? {
        val mmr = MediaMetadataRetriever()
        var firstNonNull: Bitmap? = null
        return try {
            mmr.setDataSource(ctx, uri)
            val durationMs = mmr.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)
                ?.toLongOrNull()
                ?.coerceAtLeast(0L)
                ?: 0L
            val candidatesUs = if (durationMs > 60_000L) {
                listOf(
                    (durationMs / 10L).coerceAtMost(600_000L) * 1_000L,
                    (durationMs / 50L).coerceAtMost(120_000L) * 1_000L,
                    30_000_000L,
                    10_000_000L,
                    3_000_000L,
                    1_000_000L,
                    0L,
                )
            } else if (durationMs > 3_000L) {
                listOf(
                    (durationMs / 3L).coerceAtMost(10_000L) * 1_000L,
                    3_000_000L,
                    1_000_000L,
                    0L,
                )
            } else {
                listOf(1_000_000L, 0L)
            }
            for (tUs in candidatesUs.distinct()) {
                val frame = runCatching {
                    mmr.getFrameAtTime(tUs, MediaMetadataRetriever.OPTION_CLOSEST_SYNC)
                }.getOrNull() ?: continue
                if (!isNearlyBlackBitmap(frame)) {
                    firstNonNull?.recycle()
                    return frame
                }
                if (firstNonNull == null) {
                    firstNonNull = frame
                } else {
                    frame.recycle()
                }
            }
            firstNonNull
        } catch (_: Throwable) {
            firstNonNull
        } finally {
            runCatching { mmr.release() }
        }
    }

    private val LOCAL_STREAM_ID_RE = Regex("/api/media/local-stream/([vai]_\\d+)(?:$|[?#])")

    /** Extracts a MediaStore item id (`v_/a_/i_<rowId>`) from a local stream URL. */
    fun itemIdFromLocalStreamUrl(url: String): String? =
        LOCAL_STREAM_ID_RE.find(url.trim())?.groupValues?.getOrNull(1)

    /**
     * Decodes embedded cover art for a local MediaStore audio item for the native notification.
     * Returns null when unavailable so callers can keep the app logo fallback.
     */
    fun embeddedArtworkBitmap(rawItemId: String): Bitmap? {
        val ctx = appContext ?: return null
        val itemId = rawItemId.trim()
        if (!isValidItemId(itemId)) return null
        val prefix = itemId.substringBefore('_')
        if (prefix != "a") return null
        if (!hasMediaPermission(ctx) || !hasPermissionForPrefix(ctx, prefix)) return null
        val uri = mediaUriForItemId(itemId) ?: return null
        val bytes = runCatching {
            val mmr = MediaMetadataRetriever()
            try {
                mmr.setDataSource(ctx, uri)
                mmr.embeddedPicture
            } finally {
                runCatching { mmr.release() }
            }
        }.getOrNull()
        if (bytes == null || bytes.isEmpty()) return null
        return runCatching {
            val decoded = BitmapFactory.decodeByteArray(bytes, 0, bytes.size) ?: return null
            val maxDim = maxOf(decoded.width, decoded.height)
            if (maxDim <= 1024) {
                decoded
            } else {
                val scale = 1024f / maxDim.toFloat()
                val w = (decoded.width * scale).toInt().coerceAtLeast(1)
                val h = (decoded.height * scale).toInt().coerceAtLeast(1)
                val scaled = Bitmap.createScaledBitmap(decoded, w, h, true)
                if (scaled !== decoded) decoded.recycle()
                scaled
            }
        }.getOrNull()
    }

    private fun mediaUriForItemId(itemId: String): Uri? {
        if (!isValidItemId(itemId)) return null
        val prefix = itemId.substringBefore('_')
        val rawId = itemId.substringAfter('_').toLongOrNull() ?: return null
        if (rawId < 0L) return null
        val collection = when (prefix) {
            "v" -> MediaStore.Video.Media.EXTERNAL_CONTENT_URI
            "i" -> MediaStore.Images.Media.EXTERNAL_CONTENT_URI
            "a" -> MediaStore.Audio.Media.EXTERNAL_CONTENT_URI
            else -> return null
        }
        return ContentUris.withAppendedId(collection, rawId)
    }

    private fun runOnMainSync(block: () -> Boolean): Boolean {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            return runCatching(block).getOrDefault(false)
        }
        val latch = CountDownLatch(1)
        val result = AtomicBoolean(false)
        Handler(Looper.getMainLooper()).post {
            result.set(runCatching(block).getOrDefault(false))
            latch.countDown()
        }
        return if (latch.await(3, TimeUnit.SECONDS)) result.get() else false
    }

    /**
     * Writes `IS_FAVORITE` back to Android MediaStore on API 30+. Falls back to the system
     * `createFavoriteRequest` confirmation dialog when direct update is not permitted.
     */
    private fun ctxSetFavorite(itemId: String, favorite: Boolean): String {
        val empty = JSONObject()
            .put("ok", false)
            .put("favorite", favorite)
            .put("supported", false)
            .put("confirmation_required", false)
        val ctx = appContext ?: return empty.put("error", "Unavailable").toString()
        if (!isValidItemId(itemId)) return empty.put("error", "Invalid item id").toString()
        val prefix = itemId.substringBefore('_')
        if (prefix != "v" && prefix != "i" && prefix != "a") {
            return empty.put("error", "Invalid item id").toString()
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return empty.put("ok", true).toString()
        }
        if (!hasMediaPermission(ctx) || !hasPermissionForPrefix(ctx, prefix)) {
            return empty.put("supported", true).put("error", "Media permission not granted").toString()
        }
        val uri = mediaUriForItemId(itemId) ?: return empty.put("error", "Invalid item id").toString()
        val res = JSONObject()
            .put("favorite", favorite)
            .put("supported", true)
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.IS_FAVORITE, if (favorite) 1 else 0)
        }
        val updated = runCatching { ctx.contentResolver.update(uri, values, null, null) }
        val updatedOk = updated.getOrNull() != null && (updated.getOrNull() ?: 0) > 0
        if (updatedOk) {
            return res.put("ok", true).put("confirmation_required", false).toString()
        }
        val launched = runOnMainSync {
            val pi = MediaStore.createFavoriteRequest(ctx.contentResolver, listOf(uri), favorite)
            pi.send()
            true
        }
        if (launched) {
            return res.put("ok", true).put("confirmation_required", true).toString()
        }
        val err = updated.exceptionOrNull()?.message ?: "Could not update favourite"
        return res.put("ok", false).put("confirmation_required", false).put("error", err).toString()
    }

    /** Lists MediaStore items trashed by Android's "Recently deleted" (API 30+). */
    private fun ctxListSystemTrash(): String {
        val supported = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
        val ctx = appContext ?: return JSONObject().put("supported", false).put("items", JSONArray()).toString()
        if (!supported) {
            return JSONObject().put("supported", false).put("items", JSONArray()).toString()
        }
        if (!hasMediaPermission(ctx)) {
            return JSONObject().put("supported", true).put("items", JSONArray()).toString()
        }
        val items = JSONArray()
        val collections = listOf(
            Triple("v", MediaStore.Video.Media.EXTERNAL_CONTENT_URI, "video"),
            Triple("i", MediaStore.Images.Media.EXTERNAL_CONTENT_URI, "image"),
            Triple("a", MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, "audio"),
        )
        for ((prefix, collection, category) in collections) {
            if (!hasPermissionForPrefix(ctx, prefix)) continue
            runCatching {
                val projection = mutableListOf(
                    MediaStore.MediaColumns._ID,
                    MediaStore.MediaColumns.DISPLAY_NAME,
                    MediaStore.MediaColumns.SIZE,
                    MediaStore.MediaColumns.MIME_TYPE,
                    MediaStore.MediaColumns.DATE_MODIFIED,
                )
                if (prefix != "i") projection.add(MediaStore.MediaColumns.DURATION)
                val args = Bundle().apply {
                    putInt(MediaStore.QUERY_ARG_MATCH_TRASHED, MediaStore.MATCH_ONLY)
                    putString(
                        ContentResolver.QUERY_ARG_SQL_SORT_ORDER,
                        "${MediaStore.MediaColumns.DATE_MODIFIED} DESC",
                    )
                }
                ctx.contentResolver.query(
                    collection,
                    projection.toTypedArray(),
                    args,
                    null,
                )?.use { cursor ->
                    val idCol = cursor.getColumnIndex(MediaStore.MediaColumns._ID)
                    val nameCol = cursor.getColumnIndex(MediaStore.MediaColumns.DISPLAY_NAME)
                    val sizeCol = cursor.getColumnIndex(MediaStore.MediaColumns.SIZE)
                    val mimeCol = cursor.getColumnIndex(MediaStore.MediaColumns.MIME_TYPE)
                    val modCol = cursor.getColumnIndex(MediaStore.MediaColumns.DATE_MODIFIED)
                    val durCol = if (prefix != "i") cursor.getColumnIndex(MediaStore.MediaColumns.DURATION) else -1
                    var seen = 0
                    while (cursor.moveToNext() && seen < MAX_ITEMS_PER_QUERY) {
                        seen++
                        if (idCol < 0) continue
                        val rawId = cursor.getLong(idCol)
                        if (rawId < 0L) continue
                        val itemId = "${prefix}_$rawId"
                        val name = if (nameCol >= 0) cursor.getString(nameCol).orEmpty().ifBlank { "media_$rawId" } else "media_$rawId"
                        val size = if (sizeCol >= 0) cursor.getLong(sizeCol).coerceAtLeast(0L) else 0L
                        val mime = if (mimeCol >= 0) cursor.getString(mimeCol).orEmpty() else ""
                        val obj = JSONObject()
                            .put("id", itemId)
                            .put("name", name)
                            .put("size", size)
                            .put("category", category)
                            .put("mime", mime.ifBlank {
                                if (prefix == "v") "video/mp4" else if (prefix == "i") "image/jpeg" else "audio/mpeg"
                            })
                            .put("url", "/api/media/local-stream/$itemId")
                        if (modCol >= 0 && !cursor.isNull(modCol)) {
                            obj.put("modified", cursor.getLong(modCol).toDouble())
                        }
                        if (durCol >= 0 && !cursor.isNull(durCol)) {
                            val durMs = cursor.getLong(durCol)
                            if (durMs > 0L) obj.put("duration", durMs / 1000.0)
                        }
                        items.put(obj)
                    }
                }
            }.onFailure { ex ->
                Log.w(TAG, "system-trash $category: ${ex.javaClass.simpleName}: ${ex.message.orEmpty()}", ex)
            }
        }
        return JSONObject().put("supported", true).put("items", items).toString()
    }

    /**
     * Restores a system-trashed item or trashes local MediaStore items through the Android 11+
     * `createTrashRequest` confirmation flow.
     */
    private fun ctxSystemTrashAction(action: String, idsJson: String): String {
        val res = JSONObject()
            .put("ok", false)
            .put("supported", false)
            .put("confirmation_required", false)
        val ctx = appContext ?: return res.put("error", "Unavailable").toString()
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return res.put("error", "Requires Android 11+").toString()
        }
        val trash = when (action.trim().lowercase()) {
            "restore" -> false
            "trash" -> true
            else -> return res.put("error", "Unknown action").toString()
        }
        val ids = mutableListOf<String>()
        runCatching {
            val arr = JSONArray(idsJson)
            for (i in 0 until arr.length()) {
                arr.optString(i, "").trim().let { if (it.isNotEmpty()) ids.add(it) }
            }
        }
        val uris = ids.distinct()
            .mapNotNull { id ->
                val prefix = id.substringBefore('_')
                if (prefix != "v" && prefix != "i" && prefix != "a") return@mapNotNull null
                mediaUriForItemId(id)
            }
            .take(100)
        if (uris.isEmpty()) {
            return res.put("error", "No valid media items").toString()
        }
        res.put("supported", true).put("count", uris.size)
        val launched = runOnMainSync {
            val pi: PendingIntent = MediaStore.createTrashRequest(ctx.contentResolver, uris, trash)
            pi.send()
            true
        }
        return if (launched) {
            res.put("ok", true).put("confirmation_required", true).toString()
        } else {
            res.put("ok", false).put("error", "Could not open system confirmation dialog").toString()
        }
    }

    /** Asks Android's media scanner to refresh or drop stale MediaStore rows after a file move/delete. */
    private fun ctxNotifyPathsChanged(pathsJson: String): String {
        val ctx = appContext ?: return JSONObject().put("ok", false).toString()
        val paths = mutableListOf<String>()
        runCatching {
            val arr = JSONArray(pathsJson)
            for (i in 0 until arr.length()) {
                val p = arr.optString(i, "").trim()
                if (p.startsWith("/") && p.length <= 4096) paths.add(p)
            }
        }
        if (paths.isEmpty()) return JSONObject().put("ok", true).put("count", 0).toString()
        runCatching {
            MediaScannerConnection.scanFile(ctx, paths.distinct().take(200).toTypedArray(), null, null)
        }.onFailure { ex ->
            Log.w(TAG, "scanFile failed: ${ex.javaClass.simpleName}: ${ex.message.orEmpty()}", ex)
            return JSONObject().put("ok", false).put("error", ex.message.orEmpty()).toString()
        }
        return JSONObject().put("ok", true).put("count", paths.size).toString()
    }

    private fun unavailableJson(): String =
        JSONObject()
            .put("supported", false)
            .put("permission_required", false)
            .put("folders", JSONArray())
            .toString()

    private fun permissionRequiredJson(): String =
        JSONObject()
            .put("supported", true)
            .put("permission_required", true)
            .put("folders", JSONArray())
            .toString()

    private fun emptyFolderJson(folderId: String): String =
        JSONObject()
            .put("folder_id", folderId)
            .put("folder_name", "")
            .put("items", JSONArray())
            .toString()
}
