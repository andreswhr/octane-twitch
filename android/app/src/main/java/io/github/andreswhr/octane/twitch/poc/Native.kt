// The Rust side of the proof of concept (crates/ot-android-poc): ot-core's ad-free proxy.
package io.github.andreswhr.octane.twitch.poc

object Native {
    init {
        System.loadLibrary("ot_android_poc")
    }

    /** Starts the proxy once per process: its port, or 0. */
    @JvmStatic external fun start(): Int

    /** Plays [login] from now on; the stream is ready once [generation] differs from the value returned. */
    @JvmStatic external fun switchTo(login: String): Long

    @JvmStatic external fun generation(): Long

    /** Why the last switch found no stream, or null. */
    @JvmStatic external fun error(): String?

    @JvmStatic external fun stop()

    /** The most watched live channel, or null. Blocks on the network. */
    @JvmStatic external fun topChannel(): String?
}
