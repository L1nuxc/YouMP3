package io.github.l1nuxc.yoump3

import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import org.json.JSONObject

// The screen uses the same commands and snapshots for a local or future remote session.
interface Playback {
    fun command(name: String, data: JSONObject)
    fun snapshot(): JSONObject
    fun progress(): JSONObject
}

class PhonePlayback(private val player: Player) : Playback {
    override fun command(name: String, data: JSONObject) = with(player) {
        when (name) {
            "play" -> {
                val tracks = Track.list(data.getJSONArray("tracks")).take(100)
                val index = data.getInt("index")
                require(index in tracks.indices)
                setMediaItems(tracks.map { it.mediaItem() }, index, 0)
                prepare()
                play()
            }
            "toggle" -> if (playWhenReady && playbackState != Player.STATE_ENDED && playerError == null) {
                pause()
            } else {
                if (playbackState == Player.STATE_ENDED) seekToDefaultPosition(0)
                if (playbackState == Player.STATE_IDLE) prepare()
                play()
            }
            "seek" -> {
                val position = data.getLong("ms").coerceAtLeast(0)
                // Before preparation MediaController can select a position by queue index,
                // while the seek-in-current-item command may still be unavailable.
                if (isCommandAvailable(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)) seekTo(position)
                else if (mediaItemCount > 0) seekTo(currentMediaItemIndex, position)
            }
            "previous", "next", "select" -> {
                when (name) {
                    "previous" -> if (hasPreviousMediaItem()) seekToPreviousMediaItem() else seekToDefaultPosition(currentMediaItemIndex)
                    "next" -> if (hasNextMediaItem()) seekToNextMediaItem() else seekToDefaultPosition(0)
                    else -> seekToDefaultPosition(data.getInt("index"))
                }
                if (playbackState == Player.STATE_IDLE) prepare()
                play()
            }
            "shuffle" -> shuffleModeEnabled = !shuffleModeEnabled
            "repeat" -> repeatMode = when (repeatMode) {
                Player.REPEAT_MODE_OFF -> Player.REPEAT_MODE_ALL
                Player.REPEAT_MODE_ALL -> Player.REPEAT_MODE_ONE
                else -> Player.REPEAT_MODE_OFF
            }
            else -> error("Unknown command")
        }
    }

    override fun progress() = JSONObject().put("ms", player.currentPosition)
        .put("duration", player.duration.coerceAtLeast(0))

    override fun snapshot() = with(player) {
        val message = when (playerError?.errorCode) {
            null -> ""
            PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_FAILED,
            PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_TIMEOUT ->
                "Нет связи. Проверьте сеть и нажмите «Слушать» ещё раз."
            else -> "Не удалось открыть запись. Выберите другую или повторите попытку."
        }
        progress().put("tracks", tracks().json()).put("index", currentMediaItemIndex)
            .put("playing", playWhenReady && playbackState != Player.STATE_ENDED && playerError == null)
            .put("loading", playbackState == Player.STATE_BUFFERING).put("error", message)
            .put("shuffle", shuffleModeEnabled).put("repeat", repeatMode)
    }
}
