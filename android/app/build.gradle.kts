plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "app.tether"
    compileSdk { version = release(37) { minorApiLevel = 1 } }
    ndkVersion = "29.0.14206865"

    defaultConfig {
        applicationId = "app.tether.trial"
        minSdk = 29
        targetSdk = 36
        versionCode = 17
        versionName = "0.4.11"
    }
    // GitHub gets the key as a file. Elsewhere it is the usual debug.keystore of this computer. An app
    // with another key cannot update an installed one.
    System.getenv("TETHER_KEYSTORE_FILE")?.let { key ->
        signingConfigs.getByName("debug") { storeFile = file(key) }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            signingConfig = signingConfigs.getByName("debug")
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "keep.pro")
        }
    }
    buildFeatures { compose = true }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.core:core-ktx:1.20.0")
    testImplementation("junit:junit:4.13.2")
    // Android has this itself, but leaves it out of the library for tests on this computer.
    testImplementation("org.json:json:20261213")
}
