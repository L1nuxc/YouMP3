package io.github.l1nuxc.yoump3

import android.annotation.SuppressLint
import android.content.*
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.webkit.*
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.core.content.FileProvider
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.lifecycle.lifecycleScope
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.*
import org.json.JSONArray
import org.json.JSONObject

@UnstableApi
class MainActivity : ComponentActivity(), Player.Listener {
    private lateinit var web: WebView
    private lateinit var future: ListenableFuture<MediaController>
    private var playback: Playback? = null
    private var ready = false
    private var visible = false
    private var search: Job? = null
    private val updateListener = SharedPreferences.OnSharedPreferenceChangeListener { _, _ ->
        send("update", Updates.state(this))
    }
    private val historyListener = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
        if (key == "history") sendLibrary()
    }

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        web = WebView(this)
        web.setBackgroundColor(0xff101014.toInt())
        web.settings.apply {
            javaScriptEnabled = true
            allowFileAccess = false
            allowContentAccess = false
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        }
        web.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) = true
            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
                val url = request.url
                if (url.host != "appassets.androidplatform.net") return null
                val name = url.lastPathSegment.orEmpty()
                val mime = when (name.substringAfterLast('.')) {
                    "js" -> "application/javascript"
                    "css" -> "text/css"
                    "html" -> "text/html"
                    "svg" -> "image/svg+xml"
                    else -> return WebResourceResponse("text/plain", "utf-8", null)
                }
                val input = if (name.matches(Regex("[a-z0-9-]+[.][a-z]+"))) {
                    runCatching { assets.open(name) }.getOrNull()
                } else null
                return WebResourceResponse(mime, "utf-8", input)
            }
        }
        web.addJavascriptInterface(Bridge(), "Phone")
        setContentView(web)
        ViewCompat.setOnApplyWindowInsetsListener(web) { v, insets ->
            val area = insets.getInsets(WindowInsetsCompat.Type.systemBars() or
                WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime())
            (v.parent as android.view.View).setPadding(area.left, area.top, area.right, area.bottom)
            WindowInsetsCompat.CONSUMED
        }
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                web.evaluateJavascript("window.goBack?.()") { if (it != "true") moveTaskToBack(true) }
            }
        })
        getSharedPreferences("updates", MODE_PRIVATE).registerOnSharedPreferenceChangeListener(updateListener)
        library().registerOnSharedPreferenceChangeListener(historyListener)
        Updates.schedule(this)
        web.loadUrl("https://appassets.androidplatform.net/index.html")
        connect()
        lifecycleScope.launch {
            while (isActive) {
                if (visible && ready && future.isDone) playback?.let { send("progress", it.progress()) }
                delay(500)
            }
        }
    }

    private fun connect() {
        val token = SessionToken(this, ComponentName(this, PlaybackService::class.java))
        future = MediaController.Builder(this, token).setListener(object : MediaController.Listener {
            override fun onDisconnected(controller: MediaController) {
                playback = null
                if (visible) web.postDelayed({
                    if (visible && playback == null && future.isDone) connect()
                }, 1000)
            }
        }).buildAsync()
        val connecting = future
        connecting.addListener({
            if (!isDestroyed && connecting === future) runCatching {
                val controller = connecting.get()
                controller.addListener(this)
                playback = PhonePlayback(controller)
                refresh()
            }.onFailure { send("message", "Плеер недоступен. Перезапустите приложение.") }
        }, mainExecutor)
    }

    private fun send(name: String, data: Any) {
        if (ready && visible) {
            val payload = JSONObject().put("type", name).put("data", data)
            web.evaluateJavascript("window.receive($payload)", null)
        }
    }

    private fun sendLibrary() {
        val data = JSONObject()
        for (key in listOf("likes", "dislikes", "history")) data.put(key, JSONArray(library().getString(key, "[]")))
        data.put("recent", JSONObject(library().getString("recent", "{}")!!))
        send("library", data)
    }

    private fun refresh() {
        send("device", Build.MODEL)
        sendLibrary()
        send("update", Updates.state(this))
        playback?.let { send("player", it.snapshot()) }
    }

    override fun onEvents(player: Player, events: Player.Events) {
        if (visible && ready && events.containsAny(
                Player.EVENT_TIMELINE_CHANGED, Player.EVENT_MEDIA_ITEM_TRANSITION,
                Player.EVENT_PLAYBACK_STATE_CHANGED, Player.EVENT_PLAY_WHEN_READY_CHANGED,
                Player.EVENT_REPEAT_MODE_CHANGED, Player.EVENT_SHUFFLE_MODE_ENABLED_CHANGED,
                Player.EVENT_PLAYER_ERROR, Player.EVENT_POSITION_DISCONTINUITY
            )) playback?.let { send("player", it.snapshot()) }
    }

    inner class Bridge {
        @JavascriptInterface
        fun post(raw: String) {
            runOnUiThread {
                if (isDestroyed) return@runOnUiThread
                runCatching {
                    val data = JSONObject(raw)
                    when (val action = data.getString("action")) {
                        "ready" -> { ready = true; refresh() }
                        "search" -> find(data)
                        "rate" -> rate(Track.read(data.getJSONObject("track")), data.getBoolean("like"))
                        "remember" -> {
                            val recent = JSONObject(library().getString("recent", "{}")!!)
                            recent.put(data.getString("kind"), data.getJSONObject("card"))
                            library().edit().putString("recent", recent.toString()).apply()
                            sendLibrary()
                        }
                        "check" -> Updates.checkNow(this@MainActivity)
                        "network" -> Updates.network(this@MainActivity, data.getBoolean("mobile"))
                        "install" -> install(data.getInt("code"))
                        else -> (playback ?: error("No controller")).command(action, data)
                    }
                }.onFailure { send("message", "Действие не выполнено. Попробуйте ещё раз.") }
            }
        }
    }

    private fun rate(t: Track, like: Boolean) {
        val prefs = library()
        val edit = prefs.edit()
        for (key in listOf("likes", "dislikes")) {
            val list = Track.list(JSONArray(prefs.getString(key, "[]")))
            val rest = list.filterNot { it.id == t.id }
            val add = (key == "likes") == like && rest.size == list.size
            edit.putString(key, (if (add) listOf(t) + rest else rest).json().toString())
        }
        edit.apply()
        sendLibrary()
    }

    private var result: JSONObject? = null
    private fun find(data: JSONObject) {
        search?.cancel()
        search = lifecycleScope.launch {
            var answer = JSONObject()
            try {
                answer = withContext(Dispatchers.IO) {
                    Catalog.search(data.optString("query"), data.optString("kind"), data.optString("id"))
                }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                answer.put("error", "Каталог недоступен. Выберите другой источник или повторите поиск.")
            }
            result = answer.put("seq", data.getInt("seq"))
            send("results", answer)
        }
    }

    private fun install(code: Int) {
        if (!packageManager.canRequestPackageInstalls()) {
            startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:$packageName")))
            return
        }
        lifecycleScope.launch {
            val file = Updates.apk(this@MainActivity, code)
            if (!withContext(Dispatchers.IO) { Updates.verified(this@MainActivity, file, code) }) {
                file.delete()
                Updates.status(this@MainActivity, "Не удалось проверить APK. Проверьте обновления ещё раз.")
                return@launch
            }
            val uri = FileProvider.getUriForFile(this@MainActivity, "$packageName.updates", file)
            try {
                startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/vnd.android.package-archive")
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
            } catch (_: ActivityNotFoundException) {
                send("message", "Не найден системный установщик.")
            }
        }
    }

    override fun onResume() {
        super.onResume()
        visible = true
        web.onResume()
        if (playback == null && future.isDone) connect()
        refresh()
        result?.let { send("results", it) }
    }

    override fun onPause() {
        visible = false
        web.onPause()
        super.onPause()
    }

    override fun onDestroy() {
        visible = false
        getSharedPreferences("updates", MODE_PRIVATE).unregisterOnSharedPreferenceChangeListener(updateListener)
        library().unregisterOnSharedPreferenceChangeListener(historyListener)
        MediaController.releaseFuture(future)
        web.destroy()
        super.onDestroy()
    }
}
