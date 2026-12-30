plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "app.tether"
    compileSdk { version = release(37) { minorApiLevel = 1 } }
    ndkVersion = "29.0.14206865"

    defaultConfig {
        applicationId = "app.tether"
        minSdk = 29
        targetSdk = 36
        versionCode = 10
        versionName = "0.4.3"
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            // Until there is a key of our own. An app with another key cannot update this one.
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
