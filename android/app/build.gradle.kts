plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

// One version number for all platforms (CR-69), set in the Cargo.toml of the workspace.
val appVersion = providers.fileContents(rootProject.layout.projectDirectory.file("../Cargo.toml")).asText.get()
    .lines().first { it.startsWith("version = ") }.substringAfter('"').substringBefore('"')
val appVersionCode = appVersion.split(".").map { it.toInt() }.let { (major, minor, patch) -> major * 1_000_000 + minor * 1_000 + patch }

android {
    // Package of the source code only; the app ID on devices and in stores is applicationId.
    namespace = "de.lolle.mpfm"
    compileSdk = 36

    defaultConfig {
        applicationId = "com.gluttonvulture.mpfm"
        minSdk = 26
        targetSdk = 36
        versionCode = appVersionCode
        versionName = appVersion
        ndk { abiFilters += listOf("x86_64", "arm64-v8a") }
    }

    // Two versions from one source (AN-40): "direct" for own devices, "play" for Google Play.
    flavorDimensions += "store"
    productFlavors {
        create("direct") { dimension = "store"; isDefault = true; buildConfigField("boolean", "INSTALL_APPS", "true") }
        create("play") { dimension = "store"; buildConfigField("boolean", "INSTALL_APPS", "false") }
    }

    // The key and its password come from packaging/build-play.sh; without them the release stays unsigned.
    val keystore = System.getenv("MPFM_KEYSTORE")
    if (!keystore.isNullOrEmpty()) signingConfigs.create("upload") {
        storeFile = file(keystore)
        storePassword = System.getenv("MPFM_KEYSTORE_PASSWORD")
        keyAlias = "upload"
        keyPassword = System.getenv("MPFM_KEYSTORE_PASSWORD")
    }
    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.findByName("upload")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    buildFeatures { compose = true; buildConfig = true }
    packaging { resources.excludes += listOf("META-INF/{AL2.0,LGPL2.1}", "META-INF/DEPENDENCIES", "META-INF/LICENSE*", "META-INF/NOTICE*", "META-INF/versions/**", "META-INF/*.kotlin_module") }
}

// The privacy policy of the repository is also shown in the app.
val privacyAsset = tasks.register<Copy>("privacyAsset") {
    from(rootProject.file("../PRIVACY.md"))
    into(layout.buildDirectory.dir("generated/privacyAsset"))
}
android.sourceSets["main"].assets.srcDir(layout.buildDirectory.dir("generated/privacyAsset"))
tasks.named("preBuild") { dependsOn(privacyAsset) }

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
