plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "de.lolle.mpfm"
    compileSdk = 36

    defaultConfig {
        applicationId = "de.lolle.mpfm"
        minSdk = 26
        targetSdk = 36
        versionCode = 20
        versionName = "0.10.9"
        ndk { abiFilters += listOf("x86_64", "arm64-v8a") }
    }

    buildTypes {
        release { isMinifyEnabled = false }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    buildFeatures { compose = true }
    packaging { resources.excludes += listOf("META-INF/{AL2.0,LGPL2.1}", "META-INF/DEPENDENCIES", "META-INF/LICENSE*", "META-INF/NOTICE*", "META-INF/versions/**", "META-INF/*.kotlin_module") }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2025.07.00")
    implementation(composeBom)
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    // SMB/Samba client (Apache-2.0), with BouncyCastle (MIT) for the NTLM/AES crypto
    implementation("com.hierynomus:smbj:0.14.0")
    implementation("org.bouncycastle:bcprov-jdk18on:1.87")
    // share enumeration over DCE/RPC (BSD-3-Clause)
    implementation("com.rapid7.client:dcerpc:0.12.0")
    // dcerpc asks for old versions of these (Apache-2.0) with known security holes
    implementation("com.google.guava:guava:33.8.0-android")
    implementation("commons-io:commons-io:2.22.0")
    implementation("org.apache.commons:commons-lang3:3.22.0")
}

// Guava already contains ListenableFuture; drop the stub AndroidX pulls in.
configurations.all {
    exclude(group = "com.google.guava", module = "listenablefuture")
    exclude(group = "org.bouncycastle", module = "bcprov-jdk15on") // the jdk18on build is used instead
}
