// Hands the decoder's frames to the display itself, so that SDR video can be labelled sRGB.
//
// A decoder that renders straight into a SurfaceView labels its frames with the BT.709 camera curve
// (TRANSFER_SMPTE_170M). Android may then convert them to sRGB, which lifts the shadows and washes the
// picture out. Chromium, and so Twitch's own TV app, labels the very same frames sRGB. A SurfaceView
// takes the label from the decoder, so here the frames go through an ImageReader to a SurfaceControl of
// ours. No copy is made: the display gets the decoder's own buffers.
package io.github.andreswhr.octane.twitch

import android.annotation.TargetApi
import android.graphics.ImageFormat
import android.graphics.Rect
import android.hardware.DataSpace
import android.hardware.HardwareBuffer
import android.hardware.SyncFence
import android.media.Image
import android.media.ImageReader
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Process
import android.util.Log
import android.view.Choreographer
import android.view.Surface
import android.view.SurfaceControl
import android.view.SurfaceHolder
import android.view.SurfaceView
import java.io.IOException
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * Made and released on the main thread; everything else happens on a thread of its own. `onStuck` is called
 * there, once, when the video stands still for STUCK_MS while it should play.
 */
@TargetApi(Build.VERSION_CODES.TIRAMISU)
internal class VideoOutput(private val view: SurfaceView, private val onStuck: () -> Unit) : SurfaceHolder.Callback {
    /** A decoded frame. `done` is set once the display has let go of it: free when that fence signals. */
    private class Frame(val image: Image) {
        var done: SyncFence? = null

        /** When the next frame takes its place on the screen. */
        var until = 0L
    }

    private val thread = HandlerThread("octane-video", Process.THREAD_PRIORITY_URGENT_DISPLAY).apply { start() }
    private val handler = Handler(thread.looper)
    private val reader = ImageReader.newInstance(
        WIDTH, HEIGHT, ImageFormat.PRIVATE, MAX_IMAGES,
        HardwareBuffer.USAGE_GPU_SAMPLED_IMAGE or HardwareBuffer.USAGE_COMPOSER_OVERLAY,
    )

    /** Where the player renders. */
    val surface: Surface get() = reader.surface

    // On `thread` only.
    private val held = LinkedHashSet<Frame>()
    private val waiting = ArrayDeque<Frame>()
    private val transaction = SurfaceControl.Transaction()
    private var layer: SurfaceControl? = null
    private var onScreen: Frame? = null
    private val placed = Rect()
    private var playing = false
    private var refreshRate = 0f
    private var ticking = false

    // The refresh under way: when it reaches the screen, until when a frame can still make it, and whether it has none.
    private var presentAt = 0L
    private var deadline = 0L
    private var vsyncId = 0L
    private var refreshOpen = false
    private val stuck = Runnable { onStuck() }
    private val vsync = Choreographer.VsyncCallback { onVsync(it.preferredFrameTimeline) }

    /** Also read by the display's callbacks, the last of which come after `thread` has ended. */
    @Volatile private var released = false

    init {
        reader.setOnImageAvailableListener({ takeFrames() }, handler)
        // A size of its own, so that the view scales the picture together with the interface when it moves.
        view.holder.setFixedSize(WIDTH, HEIGHT)
        view.holder.addCallback(this)
        if (view.holder.surface.isValid) attach()
    }

    /** Whether the player plays, and the content's frame rate for the display to match (0: unknown). */
    fun setPlaying(on: Boolean, fps: Float) {
        val rate = if (on && fps > 0f) refreshRateFor(fps) else 0f
        handler.post {
            playing = on
            refreshRate = rate
            layer?.let { transaction.setFrameRate(it, rate, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE).apply() }
            watch()
        }
    }

    /**
     * The display's own rate that suits the content, the current one if it does (0: none). Asking for the
     * content's rate instead would slow our wake-ups down to it, too few to place 30 fps video evenly.
     */
    private fun refreshRateFor(fps: Float): Float {
        val display = view.display ?: return 0f
        val now = display.mode
        return display.supportedModes
            .filter { it.physicalWidth == now.physicalWidth && it.physicalHeight == now.physicalHeight }
            .map { it.refreshRate }
            .sortedBy { abs(it - now.refreshRate) }
            .firstOrNull { val times = it / fps; times > 0.99f && abs(times - times.roundToInt()) < 0.01f } ?: 0f
    }

    private fun watch() {
        handler.removeCallbacks(stuck)
        if (playing && !released) handler.postDelayed(stuck, STUCK_MS)
    }

    /** After the player's release: it must not render into `surface` any more. */
    fun release() {
        view.holder.removeCallback(this)
        handler.post {
            released = true
            handler.removeCallbacksAndMessages(null)
            detach()
            waiting.clear()
            held.toList().forEach(::close)
            reader.close()
            transaction.close()
            thread.quitSafely()
        }
    }

    override fun surfaceCreated(holder: SurfaceHolder) = attach()

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        handler.post { detach() }
    }

    private fun attach() {
        val parent = view.surfaceControl
        handler.post {
            if (released || layer != null || !parent.isValid) return@post
            val new = SurfaceControl.Builder().setName("octane-video").setParent(parent).setOpaque(true).build()
            layer = new
            placed.setEmpty()
            transaction.setLayer(new, 1).setVisibility(new, true)
                .setFrameRate(new, refreshRate, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE)
                .apply()
        }
    }

    private fun detach() {
        val old = layer ?: return
        layer = null
        onScreen = null
        transaction.reparent(old, null).apply()
        old.release()
    }

    /** Takes every frame the decoder has ready, as long as there is room for it. */
    private fun takeFrames() {
        while (!released && held.size < MAX_IMAGES) {
            val image = reader.acquireNextImage() ?: break
            val frame = Frame(image)
            held += frame
            waiting += frame
            watch()
        }
        // The player was a little late with it: there may still be time for the refresh under way.
        if (refreshOpen && System.nanoTime() < deadline - SPARE_NS) showDue()
        if (waiting.isNotEmpty()) tick()
    }

    private fun tick() {
        if (ticking || released) return
        ticking = true
        Choreographer.getInstance().postVsyncCallback(vsync)
    }

    private fun onVsync(next: Choreographer.FrameTimeline) {
        ticking = false
        if (released) return
        presentAt = next.expectedPresentationTimeNanos
        deadline = next.deadlineNanos
        vsyncId = next.vsyncId
        refreshOpen = true
        showDue()
        if (!refreshOpen || waiting.isNotEmpty()) tick()
    }

    /** Shows the newest frame that is due by the time this refresh reaches the screen, as SurfaceFlinger would. */
    private fun showDue() {
        var due: Frame? = null
        while (waiting.isNotEmpty() && isDue(waiting.first().image.timestamp, presentAt)) {
            due?.let(::close)
            due = waiting.removeFirst()
        }
        due?.let(::show)
    }

    /** Gives the buffer back as soon as the display has let go of it: the decoder has few to work with. */
    private fun retire(frame: Frame) {
        if (frame.done?.signalTime == SyncFence.SIGNAL_TIME_PENDING) {
            val wait = (frame.until - System.nanoTime()) / 1_000_000 + 1
            handler.postDelayed({ retire(frame) }, wait.coerceIn(1, 50))
        } else if (frame in held) {
            close(frame)
            takeFrames()
        }
    }

    private fun show(frame: Frame) {
        val target = layer
        val buffer = frame.image.hardwareBuffer
        if (target == null || buffer == null) {
            buffer?.close()
            close(frame)
            return
        }
        val ready = try {
            frame.image.fence
        } catch (e: IOException) {
            Log.w(TAG, "video: no fence: $e")
            null
        }
        place(target, frame.image)
        transaction
            .setBuffer(target, buffer, ready) { done ->
                if (released) done.close() else handler.post { frame.done = done; retire(frame) }
            }
            .setDataSpace(target, displayDataSpace(frame.image.dataSpace))
        // Kept for its own refresh, should this one still be under way (no such call before Android 15).
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) transaction.setFrameTimeline(vsyncId)
        transaction.apply()
        refreshOpen = false
        onScreen?.until = presentAt
        onScreen = frame
        buffer.close()
        ready?.close()
    }

    /** Stretches the picture to the surface, whatever its size and the padding in the decoder's buffer. */
    private fun place(target: SurfaceControl, image: Image) {
        val crop = image.cropRect
        if (crop == placed) return
        placed.set(crop)
        val sx = WIDTH.toFloat() / crop.width().coerceAtLeast(1)
        val sy = HEIGHT.toFloat() / crop.height().coerceAtLeast(1)
        transaction.setCrop(target, crop).setScale(target, sx, sy).setPosition(target, -crop.left * sx, -crop.top * sy)
    }

    private fun close(frame: Frame) {
        held -= frame
        frame.done?.close()
        frame.image.close()
    }

    internal companion object {
        private const val TAG = "Octane"
        private const val WIDTH = 1920
        private const val HEIGHT = 1080

        /**
         * At 60 fps one or two frames wait, two are on their way to the screen and one is on it. More would let
         * the decoder fill more buffers than some can handle: a MediaTek one stopped for good at about 14.
         */
        private const val MAX_IMAGES = 5

        /** How early the player should hand frames over (it does so 50 ms early by default). */
        const val EARLY_US = 40_000L

        private const val STUCK_MS = 3_000L

        /** What handing a frame over may take. */
        private const val SPARE_NS = 3_000_000L

        /** A frame timed further ahead than this is not on the display's clock: show it now. */
        private const val FAR_NS = 1_000_000_000L

        fun isDue(timestamp: Long, presentAt: Long): Boolean = timestamp <= presentAt || timestamp - presentAt > FAR_NS

        /** The same primaries and range, with sRGB in place of the BT.709 camera curve. HDR stays as it is. */
        fun displayDataSpace(decoded: Int): Int {
            val transfer = DataSpace.getTransfer(decoded)
            if (transfer != DataSpace.TRANSFER_SMPTE_170M && transfer != DataSpace.TRANSFER_UNSPECIFIED) return decoded
            val standard = DataSpace.getStandard(decoded).let { if (it == DataSpace.STANDARD_UNSPECIFIED) DataSpace.STANDARD_BT709 else it }
            val range = DataSpace.getRange(decoded).let { if (it == DataSpace.RANGE_UNSPECIFIED) DataSpace.RANGE_LIMITED else it }
            return DataSpace.pack(standard, DataSpace.TRANSFER_SRGB, range)
        }
    }
}
