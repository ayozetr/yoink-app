plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.yoink.android"
    compileSdk = 35

    // F-Droid / IzzyOnDroid require the AGP "dependencies metadata" block (a
    // signed blob Google adds to the APK) to be absent, for reproducibility.
    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }

    defaultConfig {
        applicationId = "com.yoink.android"
        minSdk = 24
        targetSdk = 35
        // Version from the release tag (CI passes -PyoinkVersion=<x.y.z>); the
        // updater compares this against latest.json, so it must match the release.
        // With no property, fall back to the desktop's version (desktop/Cargo.toml)
        // so the Android and desktop builds always report the same version.
        val desktopVer = rootProject.file("../desktop/Cargo.toml")
            .takeIf { it.exists() }
            ?.readText()
            ?.let { Regex("""(?m)^version\s*=\s*"([^"]+)"""").find(it)?.groupValues?.get(1) }
        val ver = (project.findProperty("yoinkVersion") as String?) ?: desktopVer ?: "0.1.0"
        versionName = ver
        versionCode = ver.split(".").let {
            (it.getOrNull(0)?.toIntOrNull() ?: 0) * 10000 +
                (it.getOrNull(1)?.toIntOrNull() ?: 0) * 100 +
                (it.getOrNull(2)?.toIntOrNull() ?: 0)
        }.coerceAtLeast(1)
        // ABIs are defined by the `splits` block below (abiFilters would conflict).
    }

    // Release signing from the keystore CI writes to the android/ root (from
    // secrets). Absent (local/dev) → the release build is unsigned.
    signingConfigs {
        create("release") {
            val ks = rootProject.file("release.keystore")
            if (ks.exists()) {
                storeFile = ks
                storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("ANDROID_KEY_ALIAS")
                keyPassword = System.getenv("ANDROID_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        getByName("debug") {
            isMinifyEnabled = false
        }
        getByName("release") {
            isMinifyEnabled = false
            if (rootProject.file("release.keystore").exists()) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }

    // One APK per ABI (~half the size each) for sideload/GitHub-release
    // distribution, instead of a single fat APK carrying every ABI.
    splits {
        abi {
            isEnable = true
            reset()
            include("x86_64", "arm64-v8a")
            isUniversalApk = false
        }
    }

    // extractNativeLibs=true in the manifest pairs with legacy jniLib packaging.
    packaging {
        jniLibs {
            useLegacyPackaging = true
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
}

dependencies {
    implementation("io.github.junkfood02.youtubedl-android:library:0.18.1")
    implementation("io.github.junkfood02.youtubedl-android:ffmpeg:0.18.1")
    // Optional aria2c external downloader (opt-in in Settings, off by default).
    implementation("io.github.junkfood02.youtubedl-android:aria2c:0.18.1")
    // Periodic background check for a new release (posts the update notification
    // even when the app isn't open). See UpdateCheckWorker.
    implementation("androidx.work:work-runtime-ktx:2.12.0")
}

// Build the Rust egui/JNI crate with the NDK clang linker and drop the .so into
// jniLibs so AGP packages it. (cargo-ndk 4.1.2 panics on NDK 29, so we invoke
// cargo directly via build_rust.sh.)
val cargoBuild by tasks.registering(Exec::class) {
    workingDir = rootDir
    commandLine("bash", "build_rust.sh")
}

tasks.named("preBuild") {
    dependsOn(cargoBuild)
}
