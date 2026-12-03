package dev.couchjet.android

import android.Manifest
import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.os.Binder
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.util.Base64
import org.json.JSONObject

/** Explicit benchmark build + privileged shell permission + exact shell UID. No socket/listener. */
class BenchmarkProvider : ContentProvider() {
    override fun onCreate() = true
    private fun authorize() {
        if (!BenchmarkAccess.allowed(BuildConfig.BENCHMARK_AVAILABLE, Binder.getCallingUid()))
            throw SecurityException("Benchmark is available only to ADB shell in an explicit benchmark build")
        // ContentProvider.call must enforce its own permission, independently of manifest checks.
        requireNotNull(context).enforceCallingPermission(Manifest.permission.DUMP, "ADB shell required")
    }
    override fun call(method: String, arg: String?, extras: Bundle?): Bundle {
        authorize()
        require(arg == null || arg.length <= 8192)
        val input = arg?.let { JSONObject(String(Base64.decode(it, Base64.DEFAULT), Charsets.UTF_8)) } ?: JSONObject()
        val output = BenchmarkRuntime.command(requireNotNull(context), method, input)
        return Bundle().apply { putString("json", output.toString()) }
    }
    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        authorize()
        require(mode == "r")
        val parts = uri.pathSegments
        require(parts.size == 2)
        return ParcelFileDescriptor.open(BenchmarkRuntime.exportFile(requireNotNull(context), parts[0], parts[1]), ParcelFileDescriptor.MODE_READ_ONLY)
    }
    override fun query(uri: Uri, projection: Array<out String>?, selection: String?, selectionArgs: Array<out String>?, sortOrder: String?): Cursor? = throw UnsupportedOperationException()
    override fun getType(uri: Uri): String { authorize(); return "application/octet-stream" }
    override fun insert(uri: Uri, values: ContentValues?): Uri? = throw UnsupportedOperationException()
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int = throw UnsupportedOperationException()
    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?): Int = throw UnsupportedOperationException()
}
