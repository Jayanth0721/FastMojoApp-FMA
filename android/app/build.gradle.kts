plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val requestedAbis = (project.findProperty("fastmojo.abis") as String?) ?: "arm64-v8a"
val parsedAbis = requestedAbis
    .split(",")
    .map { it.trim() }
    .filter { it.isNotEmpty() }
    .distinct()
    .ifEmpty { listOf("arm64-v8a") }
val enableAbiSplits = (project.findProperty("fastmojo.splits") as String?)?.toBooleanStrictOrNull() == true
val includeUniversalApk = (project.findProperty("fastmojo.universal") as String?)?.toBooleanStrictOrNull() == true

val releaseKeystorePath = System.getenv("ANDROID_KEYSTORE_PATH").orEmpty()
val releaseKeystorePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD").orEmpty()
val releaseKeyAlias = System.getenv("ANDROID_KEY_ALIAS").orEmpty()
val releaseKeyPassword = System.getenv("ANDROID_KEY_PASSWORD").orEmpty()
val releaseKeystoreFile = releaseKeystorePath.takeIf { it.isNotBlank() }?.let(::file)
val hasReleaseSigning = releaseKeystoreFile != null &&
    releaseKeystoreFile.isFile &&
    releaseKeystorePassword.isNotBlank() &&
    releaseKeyAlias.isNotBlank() &&
    releaseKeyPassword.isNotBlank()

android {
    namespace = "com.fastmojo.app"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.fastmojo.app"
        minSdk = 26
        targetSdk = 35
        versionCode = 32454
        versionName = "3.2.4.54"

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"

        // AGP forbids setting both defaultConfig.ndk.abiFilters and splits.abi.
        if (!enableAbiSplits) {
            ndk {
                abiFilters += parsedAbis
            }
        }
    }

    // Guard splits.abi behind -Pfastmojo.splits=true so bundleRelease passes AGP validation.
    // Keep isUniversalApk false unless -Pfastmojo.universal=true is paired with multi-ABI fastmojo.abis.
    if (enableAbiSplits) {
        if (includeUniversalApk && parsedAbis.size <= 1) {
            logger.warn("Ignoring -Pfastmojo.universal=true because fastmojo.abis only includes ${parsedAbis.joinToString(",")}.")
        }
        splits {
            abi {
                isEnable = true
                reset()
                include(*parsedAbis.toTypedArray())
                isUniversalApk = includeUniversalApk && parsedAbis.size > 1
            }
        }
    }

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = releaseKeystoreFile
                storePassword = releaseKeystorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildFeatures {
        buildConfig = true
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
        debug {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    packaging {
        jniLibs {
            // Keep extracted native libraries compatible with executable NDK tools and 16 KB devices.
            useLegacyPackaging = true
        }
        resources {
            excludes += setOf("META-INF/LICENSE*", "META-INF/NOTICE*")
        }
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation("androidx.activity:activity-ktx:1.9.3")
    implementation("androidx.webkit:webkit:1.12.1")
    implementation("androidx.media3:media3-exoplayer:1.5.1")
    implementation("androidx.media3:media3-ui:1.5.1")
    implementation("com.google.mlkit:text-recognition:16.0.1")

    testImplementation("junit:junit:4.13.2")
}
