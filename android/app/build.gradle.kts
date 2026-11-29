plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.yoink.android"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.yoink.android"
        minSdk = 24
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0"
        // ABIs are defined by the `splits` block below (abiFilters would conflict).
    }

    buildTypes {
        getByName("debug") {
            isMinifyEnabled = false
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
