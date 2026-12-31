package io.github.l1nuxc.yoump3

import android.content.ComponentName
import android.os.Looper
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.TimeUnit

@UnstableApi
class SessionTest {
    @Test fun connectedQueueAndSignature() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext
        val scenario = ActivityScenario.launch(MainActivity::class.java)
        val future = MediaController.Builder(ctx,
            SessionToken(ctx, ComponentName(ctx, PlaybackService::class.java)))
            .setApplicationLooper(Looper.getMainLooper()).buildAsync()
        try {
            val controller = future.get(30, TimeUnit.SECONDS)
            val item = Track("audius:92VY6yO","tv-white-noise-152056","Noise",15,"")
            instrumentation.runOnMainSync {
                controller.setMediaItems(listOf(item.mediaItem()))
                controller.pause()
                controller.repeatMode = 2
                controller.shuffleModeEnabled = true
                PhonePlayback(controller).command("seek", org.json.JSONObject().put("ms", 5000))
            }
            Thread.sleep(1500)
            instrumentation.runOnMainSync {
                val state = PhonePlayback(controller).snapshot()
                assertEquals(item, Track.list(state.getJSONArray("tracks")).single())
                assertEquals(5000L,state.getLong("ms"))
                assertEquals(2,state.getInt("repeat"))
                assertTrue(state.getBoolean("shuffle"))
                assertFalse(state.getBoolean("playing"))
            }
            val installed = ctx.packageManager.getPackageInfo(ctx.packageName,
                android.content.pm.PackageManager.GET_SIGNING_CERTIFICATES)
            assertTrue(Updates.signedBy(java.io.File(ctx.applicationInfo.sourceDir),
                installed.signingInfo!!.apkContentsSigners.single().toByteArray(), 35))
            assertFalse(Updates.verified(ctx, java.io.File(ctx.applicationInfo.sourceDir), BuildConfig.VERSION_CODE))
        } finally {
            instrumentation.runOnMainSync { MediaController.releaseFuture(future) }
            scenario.close()
        }
    }
}
