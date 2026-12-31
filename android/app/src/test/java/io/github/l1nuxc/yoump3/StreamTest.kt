package io.github.l1nuxc.yoump3

import android.net.Uri
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.extractor.*
import androidx.media3.extractor.mp3.Mp3Extractor
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@UnstableApi
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class StreamTest {
    @Test fun media3ReadsAndSeeksOnlineNoise() {
        assumeTrue(System.getenv("ONLINE_TEST") == "1")
        val track = Track("audius:92VY6yO", "tv-white-noise-152056", "Noise", 15, "")
        val url = Uri.parse(track.stream)
        val parser = Mp3Extractor()
        var seekMap: SeekMap? = null
        var sampleUs = -1L
        val sink = object : TrackOutput by DiscardingTrackOutput() {
            override fun sampleMetadata(timeUs: Long, flags: Int, size: Int, offset: Int,
                cryptoData: TrackOutput.CryptoData?) {
                assertTrue(size > 0)
                sampleUs = timeUs
            }
        }
        parser.init(object : ExtractorOutput {
            override fun track(id: Int, type: Int) = sink
            override fun endTracks() {}
            override fun seekMap(map: SeekMap) { seekMap = map }
        })
        fun readFrame(offset: Long) {
            val source = DefaultHttpDataSource.Factory().setReadTimeoutMs(20000).createDataSource()
            try {
                val length = source.open(DataSpec.Builder().setUri(url).setPosition(offset).build())
                if (offset > 0) assertEquals(206, source.responseCode)
                val input = DefaultExtractorInput(source, offset, length+offset)
                if (offset == 0L) assertTrue(parser.sniff(input))
                sampleUs = -1
                val next = PositionHolder()
                repeat(100) {
                    if (sampleUs >= 0) return
                    assertEquals(Extractor.RESULT_CONTINUE, parser.read(input, next))
                }
                fail("No MP3 frame found")
            } finally { source.close() }
        }
        try {
            readFrame(0)
            assertTrue(sampleUs in 0L..100000L)
            val index = requireNotNull(seekMap)
            assertTrue(index.isSeekable)
            val target = index.getSeekPoints(5_000_000L).first
            assertTrue(target.position > 0)
            parser.seek(target.position, target.timeUs)
            readFrame(target.position)
            assertTrue("Unexpected frame time $sampleUs", sampleUs in 4_800_000L..5_200_000L)
        } finally { parser.release() }
    }
}
