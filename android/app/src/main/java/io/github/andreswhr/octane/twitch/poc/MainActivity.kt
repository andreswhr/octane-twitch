// The proof of concept's only screen: a public live stream through ot-core's proxy, ExoPlayer on a SurfaceView
// (hardware decoder), and the GLES2 overlay above it. OK, left or right switches between the full picture and
// the picture beside a side panel, the sizes ot-app's live player uses with the chat open (1440 wide).
//
//   adb shell am start -n io.github.andreswhr.octane.twitch.poc/.MainActivity [--es channel <login>] [--ez mute true]
//
// Without a channel it plays the most watched one. Logs: adb logcat -s OctanePoc
package io.github.andreswhr.octane.twitch.poc

import android.app.Activity
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.Gravity
import android.view.KeyEvent
import android.view.SurfaceView
import android.view.WindowManager
import android.widget.FrameLayout
import androidx.annotation.OptIn
import androidx.media3.common.Format
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.VideoSize
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.exoplayer.DecoderReuseEvaluation
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.analytics.AnalyticsListener
import androidx.media3.exoplayer.hls.HlsMediaSource
import kotlin.concurrent.thread

const val TAG = "OctanePoc"

// The picture beside the chat, in the 1920x1080 layout space.
const val VIDEO_X = 0f
const val VIDEO_Y = 135f
const val VIDEO_W = 1440f
const val VIDEO_H = 810f

@OptIn(UnstableApi::class)
class MainActivity : Activity() {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var root: FrameLayout
    private lateinit var video: SurfaceView
    private lateinit var overlay: OverlayView
    private var player: ExoPlayer? = null
    private var chat = false
    private var port = 0
    private var rendered = 0

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        video = SurfaceView(this)
        overlay = OverlayView(this)
        root = FrameLayout(this)
        root.addView(video, FrameLayout.LayoutParams(MATCH, MATCH))
        root.addView(overlay, FrameLayout.LayoutParams(MATCH, MATCH))
        setContentView(root)
    }

    override fun onStart() {
        super.onStart()
        val asked = intent.getStringExtra("channel")
        thread(name = "start") {
            val port = Native.start()
            val login = asked ?: Native.topChannel()
            main.post { if (port != 0 && login != null) play(port, login) else Log.e(TAG, "nothing to play") }
        }
    }

    override fun onStop() {
        main.removeCallbacksAndMessages(null)
        player?.release()
        player = null
        Native.stop()
        super.onStop()
    }

    override fun onResume() {
        super.onResume()
        overlay.onResume()
    }

    override fun onPause() {
        overlay.onPause()
        super.onPause()
    }

    override fun onKeyDown(code: Int, event: KeyEvent): Boolean = when (code) {
        KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT -> {
            if (event.repeatCount == 0) setChat(!chat)
            true
        }
        KeyEvent.KEYCODE_BACK -> if (chat) { setChat(false); true } else super.onKeyDown(code, event)
        else -> super.onKeyDown(code, event)
    }

    private fun setChat(on: Boolean) {
        chat = on
        val sx = root.width / 1920f
        val sy = root.height / 1080f
        video.layoutParams = if (on) {
            FrameLayout.LayoutParams((VIDEO_W * sx).toInt(), (VIDEO_H * sy).toInt(), Gravity.TOP or Gravity.LEFT).apply {
                leftMargin = (VIDEO_X * sx).toInt()
                topMargin = (VIDEO_Y * sy).toInt()
            }
        } else {
            FrameLayout.LayoutParams(MATCH, MATCH)
        }
        overlay.setChat(on)
        Log.i(TAG, "layout: ${if (on) "beside the panel" else "full screen"}")
    }

    private fun play(port: Int, login: String) {
        if (isFinishing || player != null) return
        this.port = port
        Log.i(TAG, "play $login")
        // After an ad break the playlist restarts with one segment: starting on that little runs dry at the live
        // edge again and again, so it waits for a cushion.
        val buffers = DefaultLoadControl.Builder().setBufferDurationsMs(15_000, 50_000, CUSHION_MS, CUSHION_MS).build()
        val exo = ExoPlayer.Builder(this).setLoadControl(buffers).build()
        player = exo
        exo.setVideoSurfaceView(video)
        exo.addAnalyticsListener(events)
        if (intent.getBooleanExtra("mute", false)) exo.volume = 0f
        exo.playWhenReady = true
        waitForStream(Native.switchTo(login))
    }

    /** The proxy moves its generation on once the new channel has segments (ot-app player.rs tick_live). */
    private fun waitForStream(before: Long) {
        val error = Native.error()
        when {
            Native.generation() != before -> load()
            error != null -> Log.e(TAG, "no stream: $error")
            else -> main.postDelayed({ waitForStream(before) }, 100)
        }
    }

    private fun load() {
        val exo = player ?: return
        val item = MediaItem.fromUri(Uri.parse("http://127.0.0.1:$port/master.m3u8"))
        exo.setMediaSource(HlsMediaSource.Factory(DefaultHttpDataSource.Factory()).createMediaSource(item))
        exo.prepare()
        main.removeCallbacks(measure)
        rendered = 0
        main.postDelayed(measure, MEASURE_MS)
    }

    /** Pictures shown and dropped, every 5 s. */
    private val measure = object : Runnable {
        override fun run() {
            val exo = player ?: return
            exo.videoDecoderCounters?.let {
                it.ensureUpdated()
                val shown = it.renderedOutputBufferCount
                Log.i(TAG, "video: %.1f fps, dropped %d in all, buffer %d ms".format(
                    (shown - rendered) * 1000f / MEASURE_MS, it.droppedBufferCount, exo.totalBufferedDuration))
                rendered = shown
            }
            main.postDelayed(this, MEASURE_MS)
        }
    }

    private val events = object : AnalyticsListener {
        override fun onVideoDecoderInitialized(t: AnalyticsListener.EventTime, name: String, initializedAt: Long, tookMs: Long) {
            Log.i(TAG, "decoder: $name")
        }

        override fun onVideoInputFormatChanged(t: AnalyticsListener.EventTime, format: Format, reuse: DecoderReuseEvaluation?) {
            Log.i(TAG, "format: ${format.width}x${format.height}@${format.frameRate} ${format.codecs}")
        }

        override fun onVideoSizeChanged(t: AnalyticsListener.EventTime, size: VideoSize) {
            Log.i(TAG, "video size: ${size.width}x${size.height}")
        }

        override fun onRenderedFirstFrame(t: AnalyticsListener.EventTime, output: Any, at: Long) {
            Log.i(TAG, "first frame")
        }

        override fun onPlaybackStateChanged(t: AnalyticsListener.EventTime, state: Int) {
            Log.i(TAG, "state: " + when (state) {
                Player.STATE_BUFFERING -> "buffering"
                Player.STATE_READY -> "ready"
                Player.STATE_ENDED -> "ended"
                else -> "idle"
            })
        }

        override fun onDroppedVideoFrames(t: AnalyticsListener.EventTime, count: Int, elapsedMs: Long) {
            Log.i(TAG, "dropped $count in $elapsedMs ms")
        }

        override fun onPlayerError(t: AnalyticsListener.EventTime, error: PlaybackException) {
            Log.e(TAG, "player: ${error.errorCodeName}")
        }
    }

    private companion object {
        const val MATCH = FrameLayout.LayoutParams.MATCH_PARENT
        const val MEASURE_MS = 5_000L
        const val CUSHION_MS = 5_000
    }
}
