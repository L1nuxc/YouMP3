package io.github.l1nuxc.yoump3

import android.content.ComponentName
import android.os.Looper
import android.os.SystemClock
import androidx.lifecycle.Lifecycle
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.util.concurrent.TimeUnit

/** Opt in on a dedicated test device. Only the identified TV noise effect is used. */
@UnstableApi
class OnlinePlayerTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    private fun awaitState(controller: MediaController, condition: (MediaController) -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + 30_000
        do {
            var ready = false
            instrumentation.runOnMainSync {
                controller.playerError?.let { throw AssertionError(it.errorCodeName, it) }
                ready = condition(controller)
            }
            if (ready) return
            Thread.sleep(100)
        } while (SystemClock.elapsedRealtime() < deadline)
        fail("Timed out waiting for Media3")
    }

    @Test fun onlinePlaybackSurvivesBackgroundAndSeek() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("online") == "1")
        val response = Catalog.search("white noise","track","")
        val noise = Track.list(response.getJSONArray("tracks")).single {
            it.id == "audius:92VY6yO" && it.title == "tv-white-noise-152056"
        }
        val ctx = instrumentation.targetContext
        val scenario = ActivityScenario.launch(MainActivity::class.java)
        val token = SessionToken(ctx, ComponentName(ctx, PlaybackService::class.java))
        val future = MediaController.Builder(ctx, token)
            .setApplicationLooper(Looper.getMainLooper()).buildAsync()
        try {
            val controller = future.get(30, TimeUnit.SECONDS)
            val phone = PhonePlayback(controller)
            instrumentation.runOnMainSync {
                phone.command("play", JSONObject().put("tracks", listOf(noise).json()).put("index", 0))
            }
            awaitState(controller) { it.isPlaying && it.currentPosition >= 500 && it.duration > 7000 }
            scenario.moveToState(Lifecycle.State.CREATED)
            instrumentation.runOnMainSync {
                phone.command("seek", JSONObject().put("ms", 5000))
            }
            awaitState(controller) { it.isPlaying && it.currentPosition in 5700L..10000L }
            instrumentation.runOnMainSync { controller.pause() }
            awaitState(controller) { !it.isPlaying && !it.playWhenReady }
            scenario.moveToState(Lifecycle.State.RESUMED)
            instrumentation.runOnMainSync {
                assertEquals(noise.id, controller.currentMediaItem?.mediaId)
                assertFalse(controller.playWhenReady)
                assertTrue(controller.currentPosition >= 5500)
            }
        } finally {
            if (future.isDone && !future.isCancelled) {
                val controller = runCatching { future.get() }.getOrNull()
                instrumentation.runOnMainSync { controller?.pause() }
            }
            instrumentation.runOnMainSync { MediaController.releaseFuture(future) }
            scenario.close()
        }
    }
}
