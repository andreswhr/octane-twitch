// The transparent GLES2 layer over the picture, standing in for ot-app's ui/gfx.rs: the same 1920x1080 layout
// space and one rounded-rectangle shader. It clears to (0,0,0,0), so the video surface below shows through
// everywhere it does not draw. Colours are premultiplied, as SurfaceFlinger blends them.
package io.github.andreswhr.octane.twitch.poc

import android.content.Context
import android.graphics.PixelFormat
import android.opengl.GLES20
import android.opengl.GLSurfaceView
import android.os.SystemClock
import android.util.Log
import java.nio.ByteBuffer
import java.nio.ByteOrder
import javax.microedition.khronos.egl.EGLConfig
import javax.microedition.khronos.opengles.GL10

class OverlayView(context: Context) : GLSurfaceView(context) {
    private val overlay = Overlay()

    init {
        setEGLContextClientVersion(2)
        setEGLConfigChooser(8, 8, 8, 8, 0, 0)
        holder.setFormat(PixelFormat.TRANSLUCENT)
        setZOrderMediaOverlay(true)
        setRenderer(overlay)
        renderMode = RENDERMODE_WHEN_DIRTY
    }

    /** Beside the chat the panel moves, so it draws every frame; full screen is one still frame. */
    fun setChat(chat: Boolean) {
        overlay.chat = chat
        renderMode = if (chat) RENDERMODE_CONTINUOUSLY else RENDERMODE_WHEN_DIRTY
        requestRender()
    }
}

private class Overlay : GLSurfaceView.Renderer {
    @Volatile var chat = false
    private var program = 0
    private var uRect = 0
    private var uColor = 0
    private var uShape = 0
    private var frames = 0
    private var since = 0L

    override fun onSurfaceCreated(gl: GL10?, config: EGLConfig?) {
        program = GLES20.glCreateProgram()
        GLES20.glAttachShader(program, shader(GLES20.GL_VERTEX_SHADER, VERTEX))
        GLES20.glAttachShader(program, shader(GLES20.GL_FRAGMENT_SHADER, FRAGMENT))
        GLES20.glBindAttribLocation(program, 0, "corner")
        GLES20.glLinkProgram(program)
        val ok = IntArray(1)
        GLES20.glGetProgramiv(program, GLES20.GL_LINK_STATUS, ok, 0)
        check(ok[0] != 0) { "link: ${GLES20.glGetProgramInfoLog(program)}" }
        uRect = GLES20.glGetUniformLocation(program, "rect")
        uColor = GLES20.glGetUniformLocation(program, "color")
        uShape = GLES20.glGetUniformLocation(program, "shape")

        val quad = ByteBuffer.allocateDirect(8 * 4).order(ByteOrder.nativeOrder()).asFloatBuffer()
        quad.put(floatArrayOf(0f, 0f, 1f, 0f, 0f, 1f, 1f, 1f)).position(0)
        GLES20.glVertexAttribPointer(0, 2, GLES20.GL_FLOAT, false, 0, quad)
        GLES20.glEnableVertexAttribArray(0)

        val alpha = IntArray(1)
        GLES20.glGetIntegerv(GLES20.GL_ALPHA_BITS, alpha, 0)
        Log.i(TAG, "overlay: ${GLES20.glGetString(GLES20.GL_RENDERER)}, alpha bits ${alpha[0]}")
    }

    override fun onSurfaceChanged(gl: GL10?, width: Int, height: Int) {
        GLES20.glViewport(0, 0, width, height)
        Log.i(TAG, "overlay: surface ${width}x$height")
    }

    override fun onDrawFrame(gl: GL10?) {
        GLES20.glClearColor(0f, 0f, 0f, 0f)
        GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT)
        GLES20.glUseProgram(program)
        GLES20.glEnable(GLES20.GL_BLEND)
        GLES20.glBlendFunc(GLES20.GL_ONE, GLES20.GL_ONE_MINUS_SRC_ALPHA)
        if (chat) drawChat() else drawFull()
        measure()
    }

    /** Full screen: a half-transparent pill, to judge the blending over a moving picture. */
    private fun drawFull() {
        rect(60f, 60f, 420f, 90f, 45f, 0f, 0f, 0f, 0f, 0.5f)
        rect(84f, 87f, 36f, 36f, 18f, 0f, 0.48f, 0.20f, 0.90f, 1f)
        rect(144f, 97f, 290f, 16f, 8f, 0f, 1f, 1f, 1f, 0.8f)
    }

    /** Beside the chat: a border around the picture's hole and a panel with made-up message rows. */
    private fun drawChat() {
        rect(VIDEO_X, VIDEO_Y, VIDEO_W, VIDEO_H, 0f, 4f, 0.48f, 0.20f, 0.90f, 1f)
        rect(VIDEO_W, 0f, 1920f - VIDEO_W, 1080f, 0f, 0f, 0.07f, 0.06f, 0.10f, 1f)
        val scroll = (SystemClock.uptimeMillis() % 1500) / 1500f * 90f
        for (i in 0..12) {
            val y = i * 90f - scroll
            rect(VIDEO_W + 30f, y, 48f, 48f, 24f, 0f, 0.48f, 0.20f, 0.90f, 1f)
            rect(VIDEO_W + 96f, y + 16f, 340f, 16f, 8f, 0f, 1f, 1f, 1f, 0.7f)
        }
    }

    /** A rounded rectangle in the 1920x1080 space; [line] > 0 draws only its outline, that thick. */
    private fun rect(x: Float, y: Float, w: Float, h: Float, radius: Float, line: Float, r: Float, g: Float, b: Float, a: Float) {
        GLES20.glUniform4f(uRect, x, y, w, h)
        GLES20.glUniform4f(uColor, r * a, g * a, b * a, a)
        GLES20.glUniform2f(uShape, radius, line)
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4)
    }

    /** Frames drawn per second, logged every 5 s while it draws continuously. */
    private fun measure() {
        val now = SystemClock.elapsedRealtime()
        if (!chat || since == 0L || now - since > 10_000) {
            since = if (chat) now else 0
            frames = 0
            return
        }
        frames++
        if (now - since >= 5_000) {
            Log.i(TAG, "overlay: %.1f fps".format(frames * 1000f / (now - since)))
            since = now
            frames = 0
        }
    }

    private fun shader(type: Int, source: String): Int {
        val id = GLES20.glCreateShader(type)
        GLES20.glShaderSource(id, source)
        GLES20.glCompileShader(id)
        val ok = IntArray(1)
        GLES20.glGetShaderiv(id, GLES20.GL_COMPILE_STATUS, ok, 0)
        check(ok[0] != 0) { "shader: ${GLES20.glGetShaderInfoLog(id)}" }
        return id
    }

    private companion object {
        const val VERTEX = """
            attribute vec2 corner;
            uniform vec4 rect;
            varying vec2 at;
            void main() {
                at = (corner - 0.5) * rect.zw;
                vec2 p = (rect.xy + corner * rect.zw) / vec2(1920.0, 1080.0);
                gl_Position = vec4(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
            }"""

        // Signed distance to the rounded edge, one pixel of antialiasing.
        const val FRAGMENT = """
            precision highp float;
            uniform vec4 rect;
            uniform vec4 color;
            uniform vec2 shape;
            varying vec2 at;
            void main() {
                vec2 q = abs(at) - rect.zw * 0.5 + shape.x;
                float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - shape.x;
                float a = clamp(0.5 - d, 0.0, 1.0);
                if (shape.y > 0.0) a *= clamp(d + shape.y + 0.5, 0.0, 1.0);
                gl_FragColor = color * a;
            }"""
    }
}
