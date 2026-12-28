import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val enableAbiSplits = (findProperty("enableAbiSplits") as? String)?.toBoolean() == true
val bundleFullModels = (findProperty("bundleFullModels") as? String)?.toBoolean() ?: true

val keystorePropsFile = rootProject.file("keystore.properties")
val keystoreProps = Properties().apply {
    if (keystorePropsFile.exists()) {
        keystorePropsFile.inputStream().use { load(it) }
    }
}

fun signingValue(propKey: String, envKey: String): String {
    return keystoreProps.getProperty(propKey)?.trim()
        ?.takeIf { it.isNotEmpty() }
        ?: System.getenv(envKey)?.trim().orEmpty()
}

val releaseStorePath = signingValue("storeFile", "WOWTYPE_KEYSTORE_FILE")
val releaseStorePassword = signingValue("storePassword", "WOWTYPE_KEYSTORE_PASSWORD")
val releaseKeyAlias = signingValue("keyAlias", "WOWTYPE_KEY_ALIAS")
val releaseKeyPassword = signingValue("keyPassword", "WOWTYPE_KEY_PASSWORD")
val releaseStoreFile = releaseStorePath.takeIf { it.isNotEmpty() }?.let { rootProject.file(it) }
val hasReleaseSigning = releaseStoreFile != null &&
    releaseStoreFile.exists() &&
    releaseStorePassword.isNotEmpty() &&
    releaseKeyAlias.isNotEmpty() &&
    releaseKeyPassword.isNotEmpty()

val syncDemoAssets by tasks.registering(Copy::class) {
    val coreDataDir = rootProject.file("../../core/data")
    val distDataDir = rootProject.file("../../dist/data")
    from(coreDataDir) {
        include("demo_lexicon.tsv", "s2t.tsv")
    }
    if (bundleFullModels && distDataDir.exists()) {
        from(distDataDir) {
            include("lexicon.tsv", "words.lm", "nnlm.bin")
        }
    }
    into(layout.buildDirectory.dir("generated/wowtypeAssets/wowtype"))
}

android {
    namespace = "com.wowtype.ime"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.wowtype.ime"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0"

        if (!enableAbiSplits) {
            ndk {
                abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
            }
        }
    }

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = releaseStoreFile
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
                enableV1Signing = true
                enableV2Signing = true
            }
        }
    }

    if (enableAbiSplits) {
        splits {
            abi {
                isEnable = true
                reset()
                include("arm64-v8a", "armeabi-v7a", "x86_64")
                isUniversalApk = true
            }
        }
    }

    bundle {
        abi {
            enableSplit = true
        }
        language {
            enableSplit = false
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            signingConfig = if (hasReleaseSigning) {
                signingConfigs.getByName("release")
            } else {
                logger.lifecycle("[WowType] No release keystore configured; signing release build with debug key.")
                signingConfigs.getByName("debug")
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
            assets.srcDirs(
                "src/main/assets",
                layout.buildDirectory.dir("generated/wowtypeAssets")
            )
        }
    }
}

tasks.named("preBuild") {
    dependsOn(syncDemoAssets)
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation("org.tukaani:xz:1.10")
}
