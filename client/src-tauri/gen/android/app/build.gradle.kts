import groovy.json.JsonSlurper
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

val mercuryId = (JsonSlurper().parse(file("../../../tauri.conf.json")) as Map<*, *>)["identifier"] as String
// Distribution packages stay unsigned until a separate apksigner step.
val distribution = providers.environmentVariable("MERCURY_DISTRIBUTION").orNull == "1"

android {
    compileSdk = 37
    ndkVersion = "30.0.16248370"
    namespace = mercuryId
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = if (distribution) mercuryId else "$mercuryId.dev"
        minSdk = 29
        targetSdk = 37
        versionCode = if (distribution) tauriProperties.getProperty("tauri.android.versionCode").toInt() else 1
        versionName = if (distribution) tauriProperties.getProperty("tauri.android.versionName") else "0.0.1-dev"
        resValue("string", "mercury_display_name", if (distribution) "Mercury" else "Mercury Dev")
    }
    sourceSets.getByName("main").java.srcDir("../../../../android-support/src/main/java")
    if (distribution) {
        sourceSets.getByName("release").manifest.srcFile("src/distribution/AndroidManifest.xml")
    }
    signingConfigs.getByName("debug") {
        storeFile = file(providers.environmentVariable("MERCURY_DEBUG_KEYSTORE")
            .orElse(providers.systemProperty("user.home").map { "$it/.android/debug.keystore" }).get())
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
        }
        getByName("release") {
            if (!distribution) signingConfig = signingConfigs.getByName("debug")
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
        resValues = true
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
    implementation(files(providers.environmentVariable("MERCURY_PEER_AAR").get()))
    runtimeOnly("no.nordicsemi.android:ble:2.11.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = file("tauri.build.gradle.kts"))
