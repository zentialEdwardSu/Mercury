import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

// Only opt-in local phone builds use the same key as the existing debug install.
val localArm64 = providers.environmentVariable("MERCURY_LOCAL_ARM64").orNull == "1"

android {
    compileSdk = 37
    ndkVersion = "30.0.16248370"
    namespace = "io.peerconnection.transferdemo"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "io.peerconnection.transferdemo"
        minSdk = 29
        targetSdk = 36
        versionCode = maxOf(4, tauriProperties.getProperty("tauri.android.versionCode", "4").toInt())
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    sourceSets.getByName("main").java.srcDir("../../../../android-support/src/main/java")
    signingConfigs.getByName("debug") {
        storeFile = file(providers.environmentVariable("PEER_DEMO_DEBUG_KEYSTORE")
            .orElse(providers.systemProperty("user.home").map { "$it/.android/debug.keystore" }).get())
    }
    if (localArm64) {
        packaging.jniLibs.useLegacyPackaging = true
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
        }
        getByName("release") {
            if (localArm64) signingConfig = signingConfigs.getByName("debug")
            optimization {
               enable = true
            }
            proguardFiles(
                *fileTree(".") {
                  include("**/*.pro")
                  exclude("build/**")
                }.files.toTypedArray()
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures {
        buildConfig = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_17
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation(files(providers.gradleProperty("mercury.peer.aar").orElse(file("../../../../android-support/libs/peer-android-release.aar").absolutePath)))
    runtimeOnly("no.nordicsemi.android:ble:2.11.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")
    implementation("com.google.code.gson:gson:2.11.0") { exclude(group = "com.google.errorprone", module = "error_prone_annotations") }
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = file("tauri.build.gradle.kts"))
