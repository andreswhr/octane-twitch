// The proof of concept's app: ExoPlayer (Media3) for the picture, the platform's own GLES2 for the overlay.
plugins {
    id("com.android.application")
}

android {
    namespace = "io.github.andreswhr.octane.twitch.poc"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    ndkVersion = "29.0.14206865"

    defaultConfig {
        applicationId = "io.github.andreswhr.octane.twitch.poc"
        minSdk = 23
        targetSdk = 34
        versionCode = 1
        versionName = "0.0.1-poc"
    }
}

dependencies {
    implementation("androidx.media3:media3-exoplayer:1.11.2")
    implementation("androidx.media3:media3-exoplayer-hls:1.11.2")
}
