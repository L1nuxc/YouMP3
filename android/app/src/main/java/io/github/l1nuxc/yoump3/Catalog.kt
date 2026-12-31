package io.github.l1nuxc.yoump3

import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.TimeUnit

val http = OkHttpClient.Builder()
    .connectTimeout(10, TimeUnit.SECONDS)
    .readTimeout(20, TimeUnit.SECONDS)
    .followSslRedirects(false)
    .build()

fun request(url: String) = Request.Builder().url(url)
    .header("User-Agent", "YouMP3-Android/${BuildConfig.VERSION_NAME}").build()

fun jsonText(url: String): String = http.newCall(request(url)).execute().use {
    check(it.isSuccessful) { "HTTP ${it.code}" }
    it.body!!.string()
}

// Stable provider IDs cross the controller boundary. Stream URLs never come from the WebView.
data class Track(val id: String, val title: String, val artist: String, val seconds: Int, val art: String) {
    init {
        require(id.matches(Regex("audius:[A-Za-z0-9]{1,32}")))
        require(title.isNotBlank() && seconds > 0)
        require(art.isEmpty() || (art.length < 512 && art.startsWith("https://")))
    }

    val stream get() = "https://api.audius.co/v1/tracks/${id.substringAfter(':')}/stream"

    fun json(): JSONObject = JSONObject().put("id", id).put("title", title)
        .put("artist", artist).put("seconds", seconds).put("art", art)

    companion object {
        fun read(t: JSONObject) = Track(t.getString("id"), t.getString("title").take(180),
            t.getString("artist").take(120), t.getInt("seconds"), t.optString("art"))

        fun list(items: JSONArray) = (0 until items.length()).map { read(items.getJSONObject(it)) }
    }
}

fun List<Track>.json() = JSONArray(map { it.json() })

object Catalog {
    fun search(query: String, kind: String, id: String): JSONObject {
        if (kind == "yandex" || kind == "apple") return Metadata.find(kind, query)
        if (id.isNotEmpty()) require(id.matches(Regex("[A-Za-z0-9]{1,32}")))
        val path = when (kind) {
            "new" -> "tracks/trending"
            "artist", "album" -> "users/search"
            "list" -> "playlists/search"
            "albums" -> "users/$id/albums"
            "collection" -> "playlists/$id/tracks"
            "profile" -> "users/$id/tracks"
            else -> "tracks/search"
        }
        val url = "https://api.audius.co/v1/$path".toHttpUrl().newBuilder()
        if (path.endsWith("search")) url.addQueryParameter("query", query.trim().take(120))
        url.addQueryParameter("limit", "30")
        val data = JSONObject(jsonText(url.build().toString())).getJSONArray("data")
        if (kind !in listOf("artist", "album", "list", "albums")) {
            return JSONObject().put("tracks", parse(data).json())
        }
        val items = JSONArray()
        for (i in 0 until data.length()) {
            val t = data.getJSONObject(i)
            val user = kind == "artist" || kind == "album"
            val name = t.optString(if (user) "name" else "playlist_name")
            val art = t.optJSONObject(if (user) "profile_picture" else "artwork")?.optString("480x480").orEmpty()
            if (name.isBlank() || t.optBoolean("is_stream_gated")) continue
            items.put(JSONObject().put("id", t.getString("id")).put("name", name.take(120))
                .put("art", art.takeIf { it.startsWith("https://") && it.length < 512 }.orEmpty()))
        }
        return JSONObject().put("cards", items)
    }

    fun parse(items: JSONArray) = (0 until items.length()).mapNotNull { i ->
        val t = items.optJSONObject(i) ?: return@mapNotNull null
        if (!t.optBoolean("is_streamable") || !t.optBoolean("is_available", true) ||
            t.optBoolean("is_stream_gated") || t.optJSONObject("access")?.optBoolean("stream", true) == false
        ) return@mapNotNull null
        runCatching {
            val art = t.optJSONObject("artwork")?.optString("480x480").orEmpty()
            Track("audius:" + t.getString("id"), t.getString("title").take(180),
                t.getJSONObject("user").getString("name").take(120), t.getInt("duration"),
                art.takeIf { it.startsWith("https://") && it.length < 512 }.orEmpty())
        }.getOrNull()
    }.distinctBy { it.id }
}
