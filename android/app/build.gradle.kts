plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val requestedAbis = (project.findProperty("fastmojo.abis") as String?) ?: "arm64-v8a"

android {
    namespace = "com.fastmojo.app"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.fastmojo.app"
        minSdk = 26
        targetSdk = 35
        versionCode = 3231
        versionName = "3.2.3.1"

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"

        ndk {
            abiFilters += requestedAbis
                .split(",")
                .map { it.trim() }
                .filter { it.isNotEmpty() }
        }
    }

    buildFeatures {
        buildConfig = true
    }

    buildTypes {
        release {
            isMinifyEnabled = false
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
    implementation("com.google.mlkit:text-recognition:16.0.1")

    testImplementation("junit:junit:4.13.2")
}
