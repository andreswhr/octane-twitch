// Octane for Twitch on Android TV: Media3/ExoPlayer for hardware playback, GLES2 Shell via `ot-android`.
plugins {
    id("com.android.application")
}

android {
    namespace = "io.github.andreswhr.octane.twitch"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    ndkVersion = "29.0.14206865"

    defaultConfig {
        applicationId = "io.github.andreswhr.octane.twitch"
        minSdk = 23
        targetSdk = 34
        versionCode = 700
        versionName = "0.7.0"
    }

    val ksPath = System.getenv("OCTANE_KEYSTORE")
    if (!ksPath.isNullOrBlank()) {
        signingConfigs {
            create("release") {
                storeFile = file(ksPath)
                storePassword = System.getenv("OCTANE_KEYSTORE_PASS") ?: ""
                keyAlias = System.getenv("OCTANE_KEY_ALIAS") ?: "octane"
                keyPassword = System.getenv("OCTANE_KEY_PASS") ?: ""
            }
        }
    }

    buildTypes {
        getByName("release") {
            isMinifyEnabled = false
            signingConfigs.findByName("release")?.let { signingConfig = it }
        }
    }
}

dependencies {
    implementation("androidx.media3:media3-exoplayer:1.11.2")
    implementation("androidx.media3:media3-exoplayer-hls:1.11.2")
}
