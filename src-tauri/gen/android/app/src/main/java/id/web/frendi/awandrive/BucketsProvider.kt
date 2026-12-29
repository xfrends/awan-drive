package id.web.frendi.awandrive

import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.Bundle
import android.os.CancellationSignal
import android.os.Environment
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.DocumentsContract.Root
import android.provider.DocumentsProvider
import android.util.Log
import android.webkit.MimeTypeMap
import android.widget.Toast
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import org.json.JSONArray
import org.json.JSONObject

/**
 * Shows every saved bucket in the Files app, and in the file pickers of other apps.
 *
 * A document id is `<bucket id>:<path>`, the bucket itself being `<bucket id>:/`. Files are copied
 * whole: one opened for reading is downloaded first, one opened for writing is uploaded when the
 * other app closes it.
 */
class BucketsProvider : DocumentsProvider() {
    /** Entries seen in the last listings, so the Files app asking about each costs no request. */
    private val seen = ConcurrentHashMap<String, JSONObject>()
    private val uploads by lazy { Handler(HandlerThread("uploads").apply { start() }.looper) }

    override fun onCreate(): Boolean {
        val context = context!!
        Native.start(context)
        // Reading copies of an earlier run; and edits whose upload the system cut short are handed over.
        Thread {
            readDir().deleteRecursively()
            writeDir().listFiles()?.filter { it.lastModified() < STARTED }?.forEach { dir ->
                dir.listFiles()?.forEach(::keep)
                dir.deleteRecursively()
            }
        }.start()
        return true
    }

    private fun readDir() = File(context!!.cacheDir, "reading")
    private fun writeDir() = File(context!!.filesDir, "writing")

    // ---------- Listing ----------

    override fun queryRoots(projection: Array<out String>?): Cursor {
        val cursor = MatrixCursor(projection ?: ROOT_COLUMNS)
        val buckets = try {
            JSONArray(Native.buckets())
        } catch (err: IOException) {
            Log.e(TAG, "listing the buckets", err)
            JSONArray()
        }
        for (index in 0 until buckets.length()) {
            val bucket = buckets.getJSONObject(index)
            val id = bucket.getString("id")
            cursor.newRow()
                .add(Root.COLUMN_ROOT_ID, id)
                .add(Root.COLUMN_DOCUMENT_ID, "$id:/")
                .add(Root.COLUMN_TITLE, context!!.getString(R.string.app_name))
                .add(Root.COLUMN_SUMMARY, bucket.getString("name"))
                .add(Root.COLUMN_ICON, R.mipmap.ic_launcher)
                .add(Root.COLUMN_FLAGS, Root.FLAG_SUPPORTS_CREATE or Root.FLAG_SUPPORTS_IS_CHILD)
        }
        return cursor
    }

    override fun queryDocument(documentId: String, projection: Array<out String>?): Cursor {
        val cursor = MatrixCursor(projection ?: DOCUMENT_COLUMNS)
        addRow(cursor, documentId, entry(documentId))
        return cursor
    }

    override fun queryChildDocuments(parentDocumentId: String, projection: Array<out String>?, sortOrder: String?): Cursor {
        val (id, path) = split(parentDocumentId)
        var problem: String? = null
        val cursor = object : MatrixCursor(projection ?: DOCUMENT_COLUMNS) {
            override fun getExtras() = Bundle().apply { problem?.let { putString(DocumentsContract.EXTRA_ERROR, it) } }
        }
        try {
            val entries = JSONArray(Native.list(id, path))
            for (index in 0 until entries.length()) {
                val entry = entries.getJSONObject(index)
                val child = "$id:${entry.getString("path")}"
                seen[child] = entry
                addRow(cursor, child, entry)
            }
        } catch (err: IOException) {
            problem = context!!.getString(R.string.bucket_unreachable, err.message)
        }
        cursor.setNotificationUri(context!!.contentResolver, DocumentsContract.buildChildDocumentsUri(AUTHORITY, parentDocumentId))
        return cursor
    }

    override fun isChildDocument(parentDocumentId: String, documentId: String): Boolean =
        documentId.startsWith(parentDocumentId.trimEnd('/') + "/")

    override fun getDocumentType(documentId: String): String = typeOf(documentId, entry(documentId))

    /** What is known of a document, asking the server only when no listing showed it. */
    private fun entry(documentId: String): JSONObject {
        val (id, path) = split(documentId)
        if (path == "/") return JSONObject().put("isDir", true).put("size", 0)
        return seen[documentId] ?: asking { JSONObject(Native.stat(id, path)) }.also { seen[documentId] = it }
    }

    private fun addRow(cursor: MatrixCursor, documentId: String, entry: JSONObject) {
        val isDir = entry.getBoolean("isDir")
        val isRoot = documentId.endsWith(":/")
        val change = if (isRoot) 0 else Document.FLAG_SUPPORTS_DELETE or Document.FLAG_SUPPORTS_RENAME
        val write = if (isDir) Document.FLAG_DIR_SUPPORTS_CREATE else Document.FLAG_SUPPORTS_WRITE
        cursor.newRow()
            .add(Document.COLUMN_DOCUMENT_ID, documentId)
            .add(Document.COLUMN_DISPLAY_NAME, if (isRoot) bucketName(documentId) else nameOf(documentId))
            .add(Document.COLUMN_MIME_TYPE, typeOf(documentId, entry))
            .add(Document.COLUMN_SIZE, if (isDir) null else entry.getLong("size"))
            .add(Document.COLUMN_LAST_MODIFIED, if (entry.isNull("modified")) null else entry.getLong("modified") * 1000)
            .add(Document.COLUMN_FLAGS, change or write)
    }

    private fun bucketName(documentId: String): String {
        val buckets = asking { JSONArray(Native.buckets()) }
        val id = split(documentId).first
        return (0 until buckets.length()).map(buckets::getJSONObject).firstOrNull { it.getString("id") == id }?.getString("name")
            ?: throw FileNotFoundException("this bucket was removed from the app")
    }

    // ---------- Opening ----------

    override fun openDocument(documentId: String, mode: String, signal: CancellationSignal?): ParcelFileDescriptor {
        val (id, path) = split(documentId)
        val access = ParcelFileDescriptor.parseMode(mode)
        val writes = mode != "r"
        val dir = File(if (writes) writeDir() else readDir(), UUID.randomUUID().toString()).apply { mkdirs() }
        val copy = File(dir, nameOf(documentId))
        try {
            // "w" says nothing about what is there already; only "t" promises to replace it all.
            if (writes && 't' in mode) copy.createNewFile()
            else asking { Native.download(id, path, copy.path) }
            signal?.throwIfCanceled()
            if (!writes) {
                return ParcelFileDescriptor.open(copy, access).also {
                    // The open file stays readable; its space is free again once it is closed.
                    dir.deleteRecursively()
                }
            }
            return ParcelFileDescriptor.open(copy, access, uploads) { problem -> written(documentId, copy, problem) }
        } catch (err: Exception) {
            dir.deleteRecursively()
            throw err
        }
    }

    /** The other app closed a file it wrote. An edit that cannot be uploaded is kept on the phone. */
    private fun written(documentId: String, copy: File, problem: IOException?) {
        val (id, path) = split(documentId)
        try {
            problem?.let { throw it }
            Native.upload(id, copy.path, path)
            seen.remove(documentId)
            changed(parentOf(documentId))
        } catch (err: IOException) {
            Log.e(TAG, "uploading an edited file", err)
            keep(copy)
        }
        copy.parentFile?.deleteRecursively()
    }

    private fun keep(copy: File) {
        val target = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "Awan Drive")
        try {
            target.mkdirs()
            val name = (1..1000).asSequence()
                .map { n -> if (n == 1) copy.name else "${copy.nameWithoutExtension} ($n)${copy.extension.let { if (it.isEmpty()) "" else ".$it" }}" }
                .first { !File(target, it).exists() }
            copy.copyTo(File(target, name))
            val text = context!!.getString(R.string.upload_failed, name)
            Handler(Looper.getMainLooper()).post { Toast.makeText(context, text, Toast.LENGTH_LONG).show() }
        } catch (err: Exception) {
            Log.e(TAG, "keeping an edited file", err)
        }
    }

    // ---------- Changing ----------

    override fun createDocument(parentDocumentId: String, mimeType: String, displayName: String): String {
        val (id, parent) = split(parentDocumentId)
        return asking {
            val taken = JSONArray(Native.list(id, parent)).let { list -> (0 until list.length()).map { list.getJSONObject(it).getString("name") }.toSet() }
            val path = join(parent, free(displayName.replace('/', '_'), taken))
            if (mimeType == Document.MIME_TYPE_DIR) {
                Native.mkdir(id, path)
            } else {
                val empty = File.createTempFile("new", null, context!!.cacheDir)
                try {
                    Native.upload(id, empty.path, path)
                } finally {
                    empty.delete()
                }
            }
            changed(parentDocumentId)
            "$id:$path"
        }
    }

    override fun deleteDocument(documentId: String) {
        val (id, path) = split(documentId)
        asking { Native.remove(id, path) }
        forget(documentId)
        revokeDocumentPermission(documentId)
        changed(parentOf(documentId))
    }

    override fun renameDocument(documentId: String, displayName: String): String {
        val (id, path) = split(documentId)
        val parent = parentOf(documentId)
        val target = join(split(parent).second, displayName.replace('/', '_'))
        if (target == path) return documentId
        asking { Native.rename(id, path, target) }
        forget(documentId)
        changed(parent)
        return "$id:$target"
    }

    /** Drop what is remembered of a document and everything in it. */
    private fun forget(documentId: String) {
        seen.keys.removeAll { it == documentId || it.startsWith("$documentId/") }
    }

    private fun changed(parentDocumentId: String) {
        context!!.contentResolver.notifyChange(DocumentsContract.buildChildDocumentsUri(AUTHORITY, parentDocumentId), null)
    }

    companion object {
        const val AUTHORITY = "id.web.frendi.awandrive.buckets"
        private const val TAG = "AwanDrive"
        private val STARTED = System.currentTimeMillis()
        val ROOTS: Uri = DocumentsContract.buildRootsUri(AUTHORITY)

        private val ROOT_COLUMNS = arrayOf(
            Root.COLUMN_ROOT_ID, Root.COLUMN_DOCUMENT_ID, Root.COLUMN_TITLE, Root.COLUMN_SUMMARY, Root.COLUMN_ICON, Root.COLUMN_FLAGS,
        )
        private val DOCUMENT_COLUMNS = arrayOf(
            Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE, Document.COLUMN_SIZE,
            Document.COLUMN_LAST_MODIFIED, Document.COLUMN_FLAGS,
        )

        private fun split(documentId: String): Pair<String, String> {
            val colon = documentId.indexOf(':')
            if (colon < 1) throw FileNotFoundException(documentId)
            return documentId.substring(0, colon) to documentId.substring(colon + 1).ifEmpty { "/" }
        }

        private fun nameOf(documentId: String) = documentId.substringAfterLast('/')

        private fun parentOf(documentId: String): String {
            val (id, path) = split(documentId)
            return "$id:${path.substringBeforeLast('/').ifEmpty { "/" }}"
        }

        private fun join(parent: String, name: String) = "${parent.trimEnd('/')}/$name"

        private fun free(name: String, taken: Set<String>): String {
            val dot = name.lastIndexOf('.').takeIf { it > 0 } ?: name.length
            return generateSequence(1) { it + 1 }.map { if (it == 1) name else "${name.substring(0, dot)} ($it)${name.substring(dot)}" }.first { it !in taken }
        }

        private fun typeOf(documentId: String, entry: JSONObject): String =
            if (entry.getBoolean("isDir")) Document.MIME_TYPE_DIR
            else MimeTypeMap.getSingleton().getMimeTypeFromExtension(nameOf(documentId).substringAfterLast('.', "").lowercase())
                ?: "application/octet-stream"

        /** The only failure these calls may have, as far as other apps are concerned. */
        private fun <T> asking(work: () -> T): T =
            try {
                work()
            } catch (err: FileNotFoundException) {
                throw err
            } catch (err: IOException) {
                throw FileNotFoundException(err.message).apply { initCause(err) }
            }
    }
}
