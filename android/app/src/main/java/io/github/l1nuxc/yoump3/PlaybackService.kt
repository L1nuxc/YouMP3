package io.github.l1nuxc.yoump3

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import androidx.media3.common.*
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import com.google.common.util.concurrent.Futures
import org.json.JSONArray
import org.json.JSONObject

fun Context.library() = getSharedPreferences("listener", Context.MODE_PRIVATE)

fun Track.mediaItem(): MediaItem = MediaItem.Builder().setMediaId(id).setUri(stream)
    .setMediaMetadata(MediaMetadata.Builder().setTitle(title).setArtist(artist)
        .setArtworkUri(art.takeIf(String::isNotEmpty)?.let(Uri::parse))
        .setExtras(Bundle().apply { putInt("seconds", seconds) }).build()).build()

fun MediaItem.track() = Track(mediaId, mediaMetadata.title.toString(), mediaMetadata.artist.toString(),
    mediaMetadata.extras!!.getInt("seconds"), mediaMetadata.artworkUri?.toString().orEmpty())

fun Player.tracks() = (0 until mediaItemCount).map { getMediaItemAt(it).track() }

@UnstableApi
class PlaybackService : MediaSessionService(), Player.Listener {
    private lateinit var session: MediaSession
    private lateinit var player: ExoPlayer
    private val handler = Handler(Looper.getMainLooper())
    private val checkpoint = object : Runnable {
        override fun run() {
            if (player.isPlaying) {
                library().edit().putLong("position", player.currentPosition).apply()
                handler.postDelayed(this, 5000)
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        player = ExoPlayer.Builder(this)
            .setAudioAttributes(AudioAttributes.DEFAULT, true)
            .setHandleAudioBecomingNoisy(true)
            .setWakeMode(C.WAKE_MODE_NETWORK)
            .build()
        val prefs = library()
        runCatching {
            val queue = Track.list(JSONArray(prefs.getString("queue", "[]")))
            if (queue.isNotEmpty()) {
                player.setMediaItems(queue.map { it.mediaItem() },
                    prefs.getInt("index", 0).coerceIn(queue.indices), prefs.getLong("position", 0))
                player.repeatMode = prefs.getInt("repeat", Player.REPEAT_MODE_OFF)
                player.shuffleModeEnabled = prefs.getBoolean("shuffle", false)
            }
        }
        player.addListener(this)
        val activity = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        session = MediaSession.Builder(this, player).setSessionActivity(activity)
            .setCallback(object : MediaSession.Callback {
                override fun onConnect(session: MediaSession, controller: MediaSession.ControllerInfo): MediaSession.ConnectionResult {
                    if (controller.packageName == packageName) return super.onConnect(session, controller)
                    if (!controller.isTrusted) return MediaSession.ConnectionResult.reject()
                    val commands = MediaSession.ConnectionResult.DEFAULT_PLAYER_COMMANDS.buildUpon()
                        .remove(Player.COMMAND_CHANGE_MEDIA_ITEMS).remove(Player.COMMAND_SET_MEDIA_ITEM).build()
                    return MediaSession.ConnectionResult.AcceptedResultBuilder(session)
                        .setAvailablePlayerCommands(commands).build()
                }

                override fun onAddMediaItems(session: MediaSession, controller: MediaSession.ControllerInfo,
                    mediaItems: List<MediaItem>) = Futures.immediateFuture(mediaItems.map { it.track().mediaItem() })
            }).build()
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo) = session

    override fun onIsPlayingChanged(isPlaying: Boolean) {
        handler.removeCallbacks(checkpoint)
        if (!isPlaying) return
        rememberTrack()
        handler.postDelayed(checkpoint, 5000)
    }

    private fun rememberTrack() {
        val current = player.currentMediaItem?.track() ?: return
        val history = Track.list(JSONArray(library().getString("history", "[]")))
        val updated = (listOf(current) + history).distinctBy { it.id }.take(100)
        library().edit().putString("history", updated.json().toString()).apply()
    }

    private fun save() {
        library().edit().putString("queue", player.tracks().json().toString())
            .putInt("index", player.currentMediaItemIndex)
            .putLong("position", player.currentPosition)
            .putInt("repeat", player.repeatMode)
            .putBoolean("shuffle", player.shuffleModeEnabled).apply()
    }

    override fun onEvents(player: Player, events: Player.Events) {
        if (events.contains(Player.EVENT_MEDIA_ITEM_TRANSITION) && player.isPlaying &&
            !events.contains(Player.EVENT_IS_PLAYING_CHANGED)) rememberTrack()
        if (events.containsAny(Player.EVENT_MEDIA_ITEM_TRANSITION, Player.EVENT_IS_PLAYING_CHANGED,
            Player.EVENT_POSITION_DISCONTINUITY, Player.EVENT_REPEAT_MODE_CHANGED,
            Player.EVENT_SHUFFLE_MODE_ENABLED_CHANGED, Player.EVENT_TIMELINE_CHANGED)) save()
    }

    override fun onDestroy() {
        handler.removeCallbacks(checkpoint)
        save()
        player.removeListener(this)
        session.release()
        player.release()
        super.onDestroy()
    }
}
