package io.github.l1nuxc.yoump3

import android.os.Bundle
import android.os.Looper
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaController
import androidx.media3.session.MediaSession
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@UnstableApi
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class AndroidPlayerTest {
    private val items = listOf(
        Track("audius:abc", "A", "One", 100, ""),
        Track("audius:def", "B", "Two", 180, "https://example.com/album.jpg")
    )

    private fun PlaybackService.localSession(): MediaSession {
        val controller = MediaSession.ControllerInfo.createTestOnlyControllerInfo(
            packageName, 1, applicationInfo.uid, 1, 1, true, Bundle.EMPTY
        )
        return onGetSession(controller)
    }

    @Test fun controllerAndServiceShareOneQueue() {
        val handle = Robolectric.buildService(PlaybackService::class.java).create()
        val service = handle.get()
        val session = service.localSession()
        val main = shadowOf(Looper.getMainLooper())
        val future = MediaController.Builder(service, session.token).buildAsync()
        try {
            main.idleFor(200, java.util.concurrent.TimeUnit.MILLISECONDS)
            val controller = future.get(5, java.util.concurrent.TimeUnit.SECONDS)
            controller.setMediaItems(items.map { it.mediaItem() }, 1, 1500)
            main.idleFor(200, java.util.concurrent.TimeUnit.MILLISECONDS)
            assertEquals(items, session.player.tracks())
            assertEquals(items[1].stream, session.player.currentMediaItem?.localConfiguration?.uri.toString())
            assertEquals(1, session.player.currentMediaItemIndex)
            assertFalse(controller.isCommandAvailable(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM))
            assertTrue(controller.isCommandAvailable(Player.COMMAND_SEEK_TO_MEDIA_ITEM))
            PhonePlayback(controller).command("seek", JSONObject().put("ms",83000))
            main.idleFor(200, java.util.concurrent.TimeUnit.MILLISECONDS)
            assertEquals(83000, session.player.currentPosition)
            session.player.seekTo(0, 3300)
            main.idleFor(200, java.util.concurrent.TimeUnit.MILLISECONDS)
            assertEquals(0, controller.currentMediaItemIndex)
            assertEquals(3300, controller.currentPosition)
            assertEquals(items, controller.tracks())
        } finally {
            MediaController.releaseFuture(future)
            handle.destroy()
        }
    }

    @Test fun sessionRestoresExactPausedQueue() {
        val first = Robolectric.buildService(PlaybackService::class.java).create()
        try {
            val service = first.get()
            val player = service.localSession().player
            player.setMediaItems(items.map { it.mediaItem() })
            val controls = PhonePlayback(player)
            player.seekTo(1, 0)
            controls.command("seek", JSONObject().put("ms",83000))
            controls.command("repeat", JSONObject())
            controls.command("shuffle", JSONObject())
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals(83000, player.currentPosition)
            assertTrue(player.shuffleModeEnabled)
            assertEquals(Player.REPEAT_MODE_ALL, player.repeatMode)
        } finally {
            first.destroy()
        }

        val second = Robolectric.buildService(PlaybackService::class.java).create()
        try {
            val player = second.get().localSession().player
            val state = PhonePlayback(player).snapshot()
            assertEquals(items, Track.list(state.getJSONArray("tracks")))
            assertEquals(1, state.getInt("index"))
            assertEquals(83000, state.getLong("ms"))
            assertEquals(Player.REPEAT_MODE_ALL, state.getInt("repeat"))
            assertTrue(state.getBoolean("shuffle"))
            assertFalse(state.getBoolean("playing"))
        } finally {
            second.destroy()
        }
    }
}
