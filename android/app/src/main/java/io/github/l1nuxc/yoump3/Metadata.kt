package io.github.l1nuxc.yoump3

import okhttp3.HttpUrl.Companion.toHttpUrl
import org.json.JSONArray
import org.json.JSONObject

/** A catalogue hit is only a query suggestion. Never use it as a playable track. */
object Metadata {
    fun find(source: String, query: String): JSONObject {
        val term = query.trim().take(120)
        val items = when (source) {
            "yandex" -> {
                val url = "https://api.music.yandex.net/search?type=track".toHttpUrl().newBuilder()
                    .addQueryParameter("text", term).addQueryParameter("page","0").build()
                val result = JSONObject(jsonText(url.toString())).getJSONObject("result")
                yandex(result.optJSONObject("tracks")?.optJSONArray("results") ?: JSONArray())
            }
            "apple" -> {
                val url = "https://itunes.apple.com/search".toHttpUrl().newBuilder()
                    .addQueryParameter("term", term).addQueryParameter("country","KZ")
                    .addQueryParameter("entity","song").addQueryParameter("limit","14").build()
                apple(JSONObject(jsonText(url.toString())).getJSONArray("results"))
            }
            else -> error("Unknown catalogue")
        }
        return JSONObject().put("suggestions", items)
    }

    private fun item(title: String, artist: String, art: String) = JSONObject()
        .put("title",title.take(180)).put("artist",artist.take(120))
        .put("art", art.takeIf { it.startsWith("https://") && it.length < 512 }.orEmpty())

    fun yandex(data: JSONArray): JSONArray {
        val cards = JSONArray()
        for (i in 0 until data.length()) {
            val t = data.getJSONObject(i)
            val artists = t.optJSONArray("artists") ?: continue
            val by = (0 until artists.length()).joinToString(", ") { artists.getJSONObject(it).optString("name") }
            val version = t.optString("version").takeIf { it.isNotBlank() && it!="null" }
            val title = t.getString("title") + (version?.let { " ($it)" } ?: "")
            val uri = t.optString("coverUri").ifBlank { t.optJSONArray("albums")?.optJSONObject(0)?.optString("coverUri").orEmpty() }
            val art = if (uri.startsWith("avatars.yandex.net/")) "https://" + uri.replace("%%","200x200") else ""
            cards.put(item(title, by, art))
        }
        return cards
    }

    fun apple(data: JSONArray): JSONArray {
        val cards = JSONArray()
        for (i in 0 until data.length()) {
            val t = data.getJSONObject(i)
            cards.put(item(t.getString("trackName"), t.getString("artistName"), t.optString("artworkUrl100")))
        }
        return cards
    }
}
