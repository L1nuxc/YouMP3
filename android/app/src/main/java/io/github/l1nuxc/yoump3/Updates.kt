package io.github.l1nuxc.yoump3

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.work.*
import com.android.apksig.ApkVerifier
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.util.concurrent.TimeUnit

private const val REPO = "L1nuxc/YouMP3"
private const val ASSET = "YouMP3.apk"
private const val MAX_BYTES = 100L * 1024 * 1024

data class Release(val code: Int, val notes: String) {
    val url get() = "https://github.com/$REPO/releases/download/android-v0.1.$code/$ASSET"

    companion object {
        fun newest(releases: JSONArray, installed: Int): Release? =
            (0 until releases.length()).mapNotNull { i ->
                val r = releases.getJSONObject(i)
                if (r.optBoolean("draft") || r.optBoolean("prerelease")) return@mapNotNull null
                val match = Regex("""android-v0\.1\.([1-9]\d*)""").matchEntire(r.optString("tag_name"))
                val code = match?.groupValues?.get(1)?.toIntOrNull() ?: return@mapNotNull null
                if (code <= installed) return@mapNotNull null
                val release = Release(code, r.optString("body").take(2000))
                val assets = r.optJSONArray("assets") ?: return@mapNotNull null
                release.takeIf {
                    (0 until assets.length()).any { j ->
                        val file = assets.getJSONObject(j)
                        file.optString("name") == ASSET && file.optString("browser_download_url") == release.url
                    }
                }
            }.maxByOrNull { it.code }
    }
}

object Updates {
    private fun Context.prefs() = getSharedPreferences("updates", Context.MODE_PRIVATE)

    fun apk(ctx: Context, code: Int) = File(ctx.filesDir, "updates/$code.apk")

    fun state(ctx: Context): JSONObject = with(ctx.prefs()) {
        val code = getInt("code", 0)
        val newer = code > BuildConfig.VERSION_CODE
        JSONObject().put("version", BuildConfig.VERSION_NAME)
            .put("mobile", getBoolean("mobile", false))
            .put("code", if (newer) code else 0)
            .put("notes", if (newer) getString("notes", "") else "")
            .put("ready", newer && apk(ctx, code).isFile)
            .put("status", if (code in 1..BuildConfig.VERSION_CODE) "" else getString("status", ""))
    }

    private fun constraints(type: NetworkType) = Constraints.Builder().setRequiredNetworkType(type).build()

    fun schedule(ctx: Context) {
        val periodic = PeriodicWorkRequestBuilder<CheckWorker>(12, TimeUnit.HOURS)
            .setInitialDelay(12, TimeUnit.HOURS)
            .setConstraints(constraints(NetworkType.CONNECTED)).build()
        WorkManager.getInstance(ctx).enqueueUniquePeriodicWork("github", ExistingPeriodicWorkPolicy.KEEP, periodic)
        checkNow(ctx)
    }

    fun checkNow(ctx: Context) {
        status(ctx, "Ожидание сети для проверки…")
        WorkManager.getInstance(ctx).enqueueUniqueWork("check", ExistingWorkPolicy.REPLACE,
            OneTimeWorkRequestBuilder<CheckWorker>().setConstraints(constraints(NetworkType.CONNECTED)).build())
    }

    fun status(ctx: Context, message: String) = ctx.prefs().edit().putString("status", message).apply()

    fun network(ctx: Context, mobile: Boolean) {
        ctx.prefs().edit().putBoolean("mobile", mobile).apply()
        enqueue(ctx, ExistingWorkPolicy.REPLACE)
    }

    private fun enqueue(ctx: Context, policy: ExistingWorkPolicy) {
        val state = state(ctx)
        val code = state.getInt("code")
        if (code == 0 || state.getBoolean("ready")) return
        val mobile = state.getBoolean("mobile")
        status(ctx, if (mobile) "Ожидание сети…" else "Ожидание сети без лимита трафика…")
        WorkManager.getInstance(ctx).enqueueUniqueWork("download-$code", policy,
            OneTimeWorkRequestBuilder<DownloadWorker>()
                .setInputData(workDataOf("code" to code))
                .setConstraints(constraints(if (mobile) NetworkType.CONNECTED else NetworkType.UNMETERED))
                .build())
    }

    fun checkGithub(ctx: Context) {
        status(ctx, "Проверяем GitHub…")
        val list = JSONArray(jsonText("https://api.github.com/repos/$REPO/releases?per_page=100"))
        val next = Release.newest(list, BuildConfig.VERSION_CODE)
        ctx.prefs().edit().putInt("code", next?.code ?: 0).putString("notes", next?.notes.orEmpty())
            .putString("status", if (next == null) "Установлена последняя версия" else "").apply()
        File(ctx.filesDir, "updates").listFiles()?.filter {
            it.extension == "apk" && it.nameWithoutExtension != next?.code?.toString()
        }?.forEach { it.delete() }
        enqueue(ctx, ExistingWorkPolicy.KEEP)
    }

    fun verified(ctx: Context, file: File, code: Int): Boolean = runCatching {
        require(code > BuildConfig.VERSION_CODE)
        val pm = ctx.packageManager
        val info = pm.getPackageArchiveInfo(file.absolutePath, 0) ?: return false
        require(info.packageName == ctx.packageName && info.longVersionCode == code.toLong())
        val installed = pm.getPackageInfo(ctx.packageName, PackageManager.GET_SIGNING_CERTIFICATES)
            .signingInfo!!.apkContentsSigners.single().toByteArray()
        signedBy(file, installed, Build.VERSION.SDK_INT)
    }.getOrDefault(false)

    fun signedBy(file: File, installed: ByteArray, api: Int): Boolean {
        val result = ApkVerifier.Builder(file).setMinCheckedPlatformVersion(api)
            .setMaxCheckedPlatformVersion(api).build().verify()
        return result.isVerified && result.signerCertificates.single().encoded.contentEquals(installed)
    }
}

class CheckWorker(ctx: Context, params: WorkerParameters) : Worker(ctx, params) {
    override fun doWork() = try {
        Updates.checkGithub(applicationContext)
        Result.success()
    } catch (_: Exception) {
        Updates.status(applicationContext, "GitHub недоступен. Повторим проверку позже.")
        Result.retry()
    }
}

class DownloadWorker(ctx: Context, params: WorkerParameters) : Worker(ctx, params) {
    override fun doWork(): Result {
        val ctx = applicationContext
        val code = inputData.getInt("code", 0)
        if (Updates.state(ctx).getInt("code") != code || code <= BuildConfig.VERSION_CODE) return Result.success()
        val target = Updates.apk(ctx, code)
        target.parentFile!!.mkdirs()
        val tmp = File(ctx.cacheDir, "$id.apk")
        return try {
            Updates.status(ctx, "Скачиваем обновление…")
            http.newCall(request(Release(code, "").url)).execute().use { response ->
                if (!response.isSuccessful) throw IOException()
                val body = response.body!!
                require(body.contentLength() <= MAX_BYTES)
                val input = body.byteStream()
                tmp.outputStream().use { output ->
                    val buffer = ByteArray(32768)
                    var size = 0L
                    while (!isStopped) {
                        val count = input.read(buffer)
                        if (count < 0) break
                        size += count
                        require(size <= MAX_BYTES)
                        output.write(buffer, 0, count)
                    }
                }
            }
            if (isStopped || Updates.state(ctx).getInt("code") != code) return Result.success()
            require(Updates.verified(ctx, tmp, code))
            if (!tmp.renameTo(target)) throw IOException()
            Updates.status(ctx, "Обновление готово")
            Result.success()
        } catch (_: IOException) {
            Updates.status(ctx, "Загрузка прервалась. Повторим позже.")
            Result.retry()
        } catch (_: Exception) {
            Updates.status(ctx, "Проверка APK не пройдена. Установка отменена.")
            Result.failure()
        } finally {
            tmp.delete()
        }
    }
}
