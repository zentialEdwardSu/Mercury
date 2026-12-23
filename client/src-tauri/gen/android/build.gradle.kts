buildscript {
    repositories {
        google()
        mavenCentral()
    }
    dependencies {
        classpath("com.android.tools.build:gradle:9.5.2")
        classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.2.10")
    }
}

allprojects {
    repositories {
        google()
        mavenCentral()
    }
}

// The installed SDK is API 37. Compile native plugin libraries against the same SDK
// as the app, while retaining each library's minimum runtime API.
subprojects {
    afterEvaluate {
        if (plugins.hasPlugin("com.android.library")) {
            extensions.getByType(com.android.build.gradle.LibraryExtension::class.java).compileSdkVersion(37)
        }
    }
}

tasks.register("clean").configure {
    delete("build")
}
