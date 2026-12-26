// Android TV host activity for Octane for Twitch: Media3/ExoPlayer on a hardware SurfaceView
// underneath a translucent GLES2 GLSurfaceView driven by `ot-ui`'s Shell via JNI (`ot-android`).
//
// Launch extras (optional, matching webOS JSON launch params):
//   adb shell am start -n io.github.andreswhr.octane.twitch/.MainActivity [--es channel <login>] [--ez mute true]
package io.github.andreswhr.octane.twitch

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.net.Uri
import android.opengl.GLSurfaceView
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.util.Log
import android.view.Gravity
import android.view.KeyEvent
import android.view.SurfaceView
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.FrameLayout
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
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
import org.json.JSONObject
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Locale
import javax.microedition.khronos.egl.EGLConfig
import javax.microedition.khronos.opengles.GL10
import kotlin.math.ceil

private const val TAG = "Octane"

@OptIn(UnstableApi::class)
class MainActivity : Activity() {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var root: FrameLayout
    private lateinit var video: SurfaceView
    private lateinit var glView: GLSurfaceView
    private lateinit var imeInput: EditText
    private var player: ExoPlayer? = null
    private var activeLoadId = 0
    private var activeKind = 0
    private var lastVideoRect = intArrayOf(0, 0, 1920, 1080)
    private var currentFps = 0f
    private var imeGuard = false

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        video = SurfaceView(this)
        glView = GLSurfaceView(this).apply {
            setEGLContextClientVersion(2)
            setEGLConfigChooser(8, 8, 8, 8, 0, 0)
            holder.setFormat(PixelFormat.TRANSLUCENT)
            setZOrderMediaOverlay(true)
            preserveEGLContextOnPause = true
            setRenderer(renderer)
            renderMode = GLSurfaceView.RENDERMODE_CONTINUOUSLY
        }
        // Hidden 1x1 EditText so Android TV's soft keyboard (IME) can attach when chat compose opens.
        imeInput = EditText(this).apply {
            alpha = 0f
            isFocusable = false
            isFocusableInTouchMode = false
            inputType = InputType.TYPE_CLASS_TEXT
            imeOptions = EditorInfo.IME_ACTION_SEND or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setOnEditorActionListener { _, actionId, _ ->
                if (actionId == EditorInfo.IME_ACTION_SEND || actionId == EditorInfo.IME_ACTION_DONE) {
                    Native.onKey(KeyEvent.KEYCODE_ENTER, true)
                    Native.onKey(KeyEvent.KEYCODE_ENTER, false)
                    true
                } else {
                    false
                }
            }
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
                override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {
                    if (imeGuard) return
                    if (count > 0 && s != null) {
                        val added = s.subSequence(start, start + count).toString()
                        if (added.isNotEmpty()) Native.onText(added)
                    } else if (before > 0 && count == 0) {
                        Native.onKey(KeyEvent.KEYCODE_BACK, true)
                        Native.onKey(KeyEvent.KEYCODE_BACK, false)
                    }
                }
                override fun afterTextChanged(s: Editable?) {
                    if (imeGuard || s == null || s.isEmpty()) return
                    imeGuard = true
                    s.clear()
                    imeGuard = false
                }
            })
        }
        root = FrameLayout(this)
        root.addView(video, FrameLayout.LayoutParams(MATCH, MATCH))
        root.addView(glView, FrameLayout.LayoutParams(MATCH, MATCH))
        root.addView(imeInput, FrameLayout.LayoutParams(1, 1))
        setContentView(root)
    }

    override fun onNewIntent(newIntent: Intent) {
        super.onNewIntent(newIntent)
        setIntent(newIntent)
        Native.onSetMuted(newIntent.getBooleanExtra("mute", false))
    }

    override fun onStart() {
        super.onStart()
        main.removeCallbacks(bgTick)
        Native.onVisible(true)
        glView.onResume()
    }

    override fun onStop() {
        Native.onVisible(false)
        glView.onPause()
        main.removeCallbacks(clockTick)
        releasePlayer()
        // Process Visible(false) immediately off the paused GL thread so proxy, watch-time and resume.json stop/save.
        Native.onBackgroundTick()
        main.removeCallbacks(bgTick)
        main.postDelayed(bgTick, BG_TICK_MS)
        super.onStop()
    }

    override fun onDestroy() {
        main.removeCallbacks(bgTick)
        main.removeCallbacks(clockTick)
        releasePlayer()
        // Always tear down Runtime so a recreated Activity never keeps a stale Activity GlobalRef.
        Native.onDestroy()
        super.onDestroy()
    }

    override fun onKeyDown(code: Int, event: KeyEvent): Boolean {
        if (Native.onKey(code, true)) return true
        val ch = event.unicodeChar
        if (ch > 0 && !Character.isISOControl(ch)) {
            Native.onText(ch.toChar().toString())
            return true
        }
        return super.onKeyDown(code, event)
    }

    override fun onKeyUp(code: Int, event: KeyEvent): Boolean {
        if (Native.onKey(code, false)) return true
        return super.onKeyUp(code, event)
    }

    private fun launchParamsJson(): String {
        val obj = JSONObject()
        val extras = intent?.extras ?: return "{}"
        for (k in listOf("channel", "profile", "tab", "video", "login", "clip", "search")) {
            extras.getString(k)?.let { obj.put(k, it) }
        }
        if (extras.containsKey("mute")) {
            obj.put("mute", extras.getBoolean("mute", false))
        }
        if (extras.containsKey("at")) {
            obj.put("at", extras.getLong("at", extras.getInt("at", 0).toLong()))
        }
        return obj.toString()
    }

    private val bgTick = object : Runnable {
        override fun run() {
            Native.onBackgroundTick()
            main.postDelayed(this, BG_TICK_MS)
        }
    }

    private val renderer = object : GLSurfaceView.Renderer {
        override fun onSurfaceCreated(gl: GL10?, config: EGLConfig?) {
            val dataDir = File(filesDir, "data").apply { mkdirs() }.absolutePath
            val locale = Locale.getDefault().toLanguageTag()
            val w = glView.width.coerceAtLeast(1)
            val h = glView.height.coerceAtLeast(1)
            Native.onSurfaceCreated(this@MainActivity, dataDir, launchParamsJson(), locale, w, h)
        }

        override fun onSurfaceChanged(gl: GL10?, width: Int, height: Int) {
            Native.onSurfaceChanged(width, height)
            main.post { applyVideoRect() }
        }

        override fun onDrawFrame(gl: GL10?) {
            Native.onDrawFrame()
        }
    }

    // ---- Orders from Rust `AndroidPlatform` (called on the GL thread, dispatched to main) ----

    @Suppress("unused")
    fun onLoad(loadId: Int, kind: Int, url: String, startMs: Long, muted: Boolean) {
        main.post {
            if (isFinishing) return@post
            activeLoadId = loadId
            activeKind = kind
            currentFps = 0f
            val exo = ensurePlayer()
            exo.volume = if (muted) 0f else 1f
            Log.i(TAG, "load id=$loadId kind=$kind muted=$muted")
            val item = MediaItem.fromUri(Uri.parse(url))
            if (kind == 0 || kind == 1) {
                val src = HlsMediaSource.Factory(DefaultHttpDataSource.Factory()).createMediaSource(item)
                exo.setMediaSource(src)
            } else {
                exo.setMediaItem(item)
            }
            if (kind != 0 && startMs > 0L) {
                exo.seekTo(startMs)
            }
            exo.playWhenReady = true
            exo.prepare()
            main.removeCallbacks(clockTick)
            main.postDelayed(clockTick, CLOCK_MS)
        }
    }

    @Suppress("unused")
    fun onUnload() {
        main.post {
            activeLoadId = 0
            main.removeCallbacks(clockTick)
            player?.stop()
            player?.clearMediaItems()
        }
    }

    @Suppress("unused")
    fun onSetPaused(paused: Boolean) {
        main.post {
            val exo = player ?: return@post
            exo.playWhenReady = !paused
            if (paused && activeLoadId != 0) {
                Native.onMediaPaused(activeLoadId)
            }
        }
    }

    @Suppress("unused")
    fun onSeek(toMs: Long) {
        main.post {
            val exo = player ?: return@post
            exo.seekTo(toMs.coerceAtLeast(0L))
            if (activeLoadId != 0) {
                Native.onMediaSeekDone(activeLoadId)
            }
        }
    }

    @Suppress("unused")
    fun onPlaceVideo(x: Int, y: Int, w: Int, h: Int) {
        main.post {
            lastVideoRect = intArrayOf(x, y, w, h)
            applyVideoRect()
        }
    }

    @Suppress("unused")
    fun onKeyboard(open: Boolean) {
        main.post {
            val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager ?: return@post
            if (open) {
                imeInput.isFocusable = true
                imeInput.isFocusableInTouchMode = true
                imeInput.requestFocus()
                imm.showSoftInput(imeInput, InputMethodManager.SHOW_IMPLICIT)
            } else {
                imm.hideSoftInputFromWindow(imeInput.windowToken, 0)
                imeInput.clearFocus()
                imeInput.isFocusable = false
                imeInput.isFocusableInTouchMode = false
            }
        }
    }

    @Suppress("unused")
    fun onKeepAwake(on: Boolean) {
        main.post {
            if (on) {
                window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            } else {
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            }
        }
    }

    @Suppress("unused")
    fun onQuit() {
        main.post { finish() }
    }

    // ---- Fallback glyph rasterizer for scripts Inter lacks (CJK, Arabic, etc.) ----

    private fun fallbackPaint(px: Int, bold: Boolean): Paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.WHITE
        textSize = px.toFloat()
        typeface = if (bold) Typeface.DEFAULT_BOLD else Typeface.DEFAULT
    }

    @Suppress("unused")
    fun measureFallbackText(text: String, px: Int, bold: Boolean): Float {
        if (text.isEmpty() || px <= 0) return 0f
        return ceil(fallbackPaint(px, bold).measureText(text))
    }

    @Suppress("unused")
    fun renderFallbackText(text: String, px: Int, bold: Boolean): ByteArray? {
        if (text.isEmpty() || px <= 0) return null
        val paint = fallbackPaint(px, bold)
        val fm = paint.fontMetrics
        val ascent = ceil(-fm.ascent).toInt().coerceAtLeast(1)
        val descent = ceil(fm.descent).toInt().coerceAtLeast(0)
        val w = ceil(paint.measureText(text)).toInt().coerceAtLeast(1)
        val h = (ascent + descent).coerceAtLeast(1)
        val bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ALPHA_8)
        val canvas = Canvas(bmp)
        canvas.drawText(text, 0f, ascent.toFloat(), paint)
        val out = ByteArray(12 + w * h)
        val hdr = ByteBuffer.wrap(out, 0, 12).order(ByteOrder.LITTLE_ENDIAN)
        hdr.putInt(w)
        hdr.putInt(h)
        hdr.putInt(ascent)
        bmp.copyPixelsToBuffer(ByteBuffer.wrap(out, 12, w * h))
        bmp.recycle()
        return out
    }

    // ---- ExoPlayer management ----

    private fun applyVideoRect() {
        val rw = root.width
        val rh = root.height
        if (rw <= 0 || rh <= 0) return
        val (x, y, w, h) = lastVideoRect
        video.layoutParams = if (x == 0 && y == 0 && w >= 1920 && h >= 1080) {
            FrameLayout.LayoutParams(MATCH, MATCH)
        } else {
            val sx = rw / 1920f
            val sy = rh / 1080f
            FrameLayout.LayoutParams((w * sx).toInt().coerceAtLeast(1), (h * sy).toInt().coerceAtLeast(1), Gravity.TOP or Gravity.LEFT).apply {
                leftMargin = (x * sx).toInt()
                topMargin = (y * sy).toInt()
            }
        }
    }

    private fun ensurePlayer(): ExoPlayer {
        player?.let { return it }
        // After an ad break the proxy's playlist restarts with one segment: waiting for a 5 s cushion
        // prevents repeated rebuffering at the live edge (verified in Phase 0 PoC).
        val buffers = DefaultLoadControl.Builder()
            .setBufferDurationsMs(15_000, 50_000, CUSHION_MS, CUSHION_MS)
            .build()
        val audioAttrs = AudioAttributes.Builder()
            .setUsage(C.USAGE_MEDIA)
            .setContentType(C.AUDIO_CONTENT_TYPE_MOVIE)
            .build()
        val exo = ExoPlayer.Builder(this)
            .setLoadControl(buffers)
            .setAudioAttributes(audioAttrs, /* handleAudioFocus = */ true)
            .build()
        exo.setVideoSurfaceView(video)
        exo.addAnalyticsListener(analytics)
        player = exo
        return exo
    }

    private fun releasePlayer() {
        player?.release()
        player = null
    }

    private val clockTick = object : Runnable {
        override fun run() {
            val exo = player ?: return
            val id = activeLoadId
            if (id != 0 && exo.playbackState == Player.STATE_READY) {
                val posS = exo.currentPosition / 1000.0
                val rawDur = exo.duration
                val durS = if (activeKind != 0 && rawDur > 0 && rawDur != C.TIME_UNSET) {
                    rawDur / 1000.0
                } else {
                    -1.0
                }
                Native.onMediaClock(id, posS, durS)
            }
            main.postDelayed(this, CLOCK_MS)
        }
    }

    private val analytics = object : AnalyticsListener {
        override fun onVideoDecoderInitialized(t: AnalyticsListener.EventTime, name: String, initializedAt: Long, tookMs: Long) {
            Log.i(TAG, "decoder: $name")
        }

        override fun onAudioDecoderInitialized(t: AnalyticsListener.EventTime, name: String, initializedAt: Long, tookMs: Long) {
            Log.i(TAG, "audio decoder: $name")
        }

        override fun onVideoInputFormatChanged(t: AnalyticsListener.EventTime, format: Format, reuse: DecoderReuseEvaluation?) {
            if (format.frameRate > 0f) currentFps = format.frameRate
            if (activeLoadId != 0 && format.width > 0 && format.height > 0) {
                Native.onMediaSize(activeLoadId, format.width, format.height, currentFps)
            }
        }

        override fun onVideoSizeChanged(t: AnalyticsListener.EventTime, size: VideoSize) {
            if (activeLoadId != 0 && size.width > 0 && size.height > 0) {
                Native.onMediaSize(activeLoadId, size.width, size.height, currentFps)
            }
        }

        override fun onRenderedFirstFrame(t: AnalyticsListener.EventTime, output: Any, at: Long) {
            if (activeLoadId != 0) Native.onMediaPlaying(activeLoadId)
        }

        override fun onPlaybackStateChanged(t: AnalyticsListener.EventTime, state: Int) {
            val id = activeLoadId
            if (id == 0) return
            when (state) {
                Player.STATE_BUFFERING -> Native.onMediaBuffering(id, true)
                Player.STATE_READY -> {
                    Native.onMediaBuffering(id, false)
                    val exo = player
                    if (exo != null && exo.playWhenReady) {
                        Native.onMediaPlaying(id)
                    } else {
                        Native.onMediaPaused(id)
                    }
                }
                Player.STATE_ENDED -> Native.onMediaEnded(id)
            }
        }

        override fun onPlayerError(t: AnalyticsListener.EventTime, error: PlaybackException) {
            val id = activeLoadId
            Log.e(TAG, "player error: ${error.errorCodeName}")
            if (id != 0) {
                Native.onMediaFailed(id, error.errorCodeName)
            }
        }
    }

    private companion object {
        const val MATCH = FrameLayout.LayoutParams.MATCH_PARENT
        const val CLOCK_MS = 250L
        const val BG_TICK_MS = 500L
        const val CUSHION_MS = 5_000
    }
}
