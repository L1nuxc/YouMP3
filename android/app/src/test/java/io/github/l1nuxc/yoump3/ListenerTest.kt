package io.github.l1nuxc.yoump3

import com.android.apksig.ApkVerifier
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File
import java.io.RandomAccessFile

class ListenerTest {
    private val raw = """{"id":"abc","title":"Title","duration":12,"user":{"name":"Artist"},"is_streamable":true}"""

    @Test fun excludesLockedUnavailableAndDuplicates() {
        val data = JSONArray().put(JSONObject(raw)).put(JSONObject(raw))
        for (flag in listOf("is_available", "is_streamable", "is_stream_gated")) {
            data.put(JSONObject(raw).put("id", "other").put(flag, flag == "is_stream_gated"))
        }
        data.put(JSONObject(raw).put("id", "private").put("access", JSONObject().put("stream", false)))
        data.put(JSONObject(raw).put("id", "../danger"))
        val tracks = Catalog.parse(data)
        assertEquals(1, tracks.size)
        assertEquals("https://api.audius.co/v1/tracks/abc/stream", tracks.single().stream)
        assertEquals(tracks, Track.list(JSONArray(tracks.json().toString())))
    }

    @Test fun metadataDoesNotSubstituteStreamsOrDropVersions() {
        val ya = JSONArray("""[{"title":"Test","artists":[{"name":"Артист"}],"version":"Live"}]""")
        val item = Metadata.yandex(ya).getJSONObject(0)
        assertEquals("Test (Live)", item.getString("title"))
        assertFalse(item.has("id"))
        val apple = JSONArray("""[{"artistName":"A","trackName":"Test","previewUrl":"https://example.com"}]""")
        assertFalse(Metadata.apple(apple).getJSONObject(0).has("previewUrl"))
    }

    private fun release(code: Int): JSONObject {
        val asset = JSONObject().put("name","YouMP3.apk")
            .put("browser_download_url",Release(code,"").url)
        return JSONObject().put("tag_name","android-v0.1.$code").put("body","Новое")
            .put("assets",JSONArray().put(asset))
    }

    @Test fun picksHighestPublishedAndroidCodeOnly() {
        val releases = JSONArray().put(release(10)).put(release(2)).put(release(55).put("draft",true))
            .put(release(66).put("prerelease",true)).put(release(11).put("tag_name","v1.1.7"))
            .put(release(23).put("assets",JSONArray()))
        assertEquals(Release(10,"Новое"), Release.newest(releases, 1))
        assertNull(Release.newest(releases, 10))
        assertNull(Release.newest(releases, 11))
    }

    @Test fun rejectsSubstitutedAsset() {
        val fake = release(4)
        fake.getJSONArray("assets").getJSONObject(0).put("browser_download_url","https://example.com/YouMP3.apk")
        assertNull(Release.newest(JSONArray().put(fake), 1))
    }

    @Test fun twoBuildsAndDamagedApk() {
        val folder = System.getenv("APK_PAIR")
        assumeTrue(folder != null)
        val a = File(folder, "1.apk")
        val b = File(folder, "2.apk")
        val signer = ApkVerifier.Builder(a).build().verify().signerCertificates.single().encoded
        assertTrue(Updates.signedBy(b, signer, 35))
        assertFalse(Updates.signedBy(b, byteArrayOf(0), 35))
        val bad = File.createTempFile("broken", ".apk")
        try {
            b.copyTo(bad, true)
            RandomAccessFile(bad, "rw").use { file ->
                file.seek(50000)
                val byte = file.read()
                file.seek(50000)
                file.write(byte xor 1)
            }
            assertFalse(Updates.signedBy(bad, signer, 35))
        } finally { bad.delete() }
    }

    @Test fun onlineNoiseStream() {
        assumeTrue(System.getenv("ONLINE_TEST") == "1")
        val found = Catalog.search("white noise","track","").getJSONArray("tracks")
        val track = Track.list(found).first { it.id == "audius:92VY6yO" && it.title == "tv-white-noise-152056" }
        for (offset in listOf(0,120000)) {
            val r = request(track.stream).newBuilder().header("Range","bytes=$offset-").build()
            http.newCall(r).execute().use {
                assertEquals(206,it.code)
                assertTrue(it.header("Content-Range")!!.startsWith("bytes $offset-"))
                assertTrue(it.header("Content-Type")!!.contains("audio"))
                assertTrue(it.body!!.source().request(4096))
            }
        }
    }
}
