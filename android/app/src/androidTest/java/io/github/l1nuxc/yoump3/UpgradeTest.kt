package io.github.l1nuxc.yoump3

import android.content.Context
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONArray
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File

/** The CI runner installs the second APK between these two tests. */
class UpgradeTest {
    private val ctx = InstrumentationRegistry.getInstrumentation().targetContext
    private val track = Track("audius:92VY6yO", "tv-white-noise-152056", "Noise", 15, "")
    private val prefs = ctx.getSharedPreferences("updates", Context.MODE_PRIVATE)

    @Test fun beforeUpdate() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("upgrade") == "1")
        assertEquals(1, ctx.packageManager.getPackageInfo(ctx.packageName,0).longVersionCode)
        val apk = Updates.apk(ctx, 2)
        assertTrue(Updates.verified(ctx, apk, 2))
        assertFalse(Updates.verified(ctx, apk, 3))
        assertTrue(prefs.edit().putInt("code", 2).putBoolean("mobile",true).commit())
        assertTrue(Updates.state(ctx).getBoolean("ready"))
        val queue = listOf(track).json().toString()
        assertTrue(ctx.library().edit().putString("queue", queue).putString("likes", queue)
            .putLong("position", 5000).putBoolean("shuffle", true).commit())
        File(ctx.filesDir,"upgrade-marker").writeText("before")
    }

    @Test fun afterUpdate() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("upgrade") == "1")
        assertEquals(2, ctx.packageManager.getPackageInfo(ctx.packageName,0).longVersionCode)
        assertTrue(prefs.getBoolean("mobile", false))
        assertFalse(Updates.state(ctx).getBoolean("ready"))
        for (key in listOf("queue","likes")) {
            assertEquals(track, Track.list(JSONArray(ctx.library().getString(key,"[]"))).single())
        }
        assertEquals(5000,ctx.library().getLong("position",0))
        assertTrue(ctx.library().getBoolean("shuffle",false))
        assertEquals("before", File(ctx.filesDir,"upgrade-marker").readText())
    }
}
