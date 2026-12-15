plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
}

// Release signing: the upload key comes from the environment (or ~/.gradle/gradle.properties as
// raveSigningStorePath etc.), never from the repository. Without it, `bundleRelease` builds an
// unsigned bundle.
fun signingValue(env: String, prop: String): String? =
    System.getenv(env)?.takeIf { it.isNotBlank() } ?: (findProperty(prop) as String?)?.takeIf { it.isNotBlank() }

val releaseSigning = mapOf(
    "storePath" to signingValue("RAVE_SIGNING_STORE_PATH", "raveSigningStorePath"),
    "storePassword" to signingValue("RAVE_SIGNING_STORE_PASSWORD", "raveSigningStorePassword"),
    "keyAlias" to signingValue("RAVE_SIGNING_KEY_ALIAS", "raveSigningKeyAlias"),
    "keyPassword" to signingValue("RAVE_SIGNING_KEY_PASSWORD", "raveSigningKeyPassword"),
)
val hasReleaseSigning = releaseSigning.values.all { it != null }

// Version: -PreleaseVersion=1.2.3 gives versionCode major*10000 + minor*100 + patch.
val releaseVersion = findProperty("releaseVersion") as String?
val versionParts = releaseVersion?.let { version ->
    val match = Regex("""(\d+)\.(\d+)\.(\d+)""").matchEntire(version)
        ?: error("-PreleaseVersion must be major.minor.patch, was '$version'")
    match.groupValues.drop(1).map { it.toInt() }.also { (_, minor, patch) ->
        require(minor < 100 && patch < 100) { "minor and patch must stay below 100: $version" }
    }
}

// Push (Firebase Cloud Messaging) needs app/google-services.json, which is never committed. Without
// it the app still builds and runs; push is then reported as unavailable (BuildConfig.PUSH_CONFIGURED).
val pushConfigured = file("google-services.json").exists()
// The side-by-side test build (`preview`, package se.sensnology.rave.test) gets push only when
// google-services.json also has a client for that package; otherwise its Firebase step is skipped.
val previewPushConfigured = pushConfigured && file("google-services.json").readText().contains("\"se.sensnology.rave.test\"")
if (pushConfigured) {
    apply(plugin = "com.google.gms.google-services")
} else {
    logger.lifecycle("Rave: app/google-services.json not found, building without push notifications.")
}

android {
    namespace = "se.sensnology.rave"
    compileSdk = 36
    buildFeatures { buildConfig = true }

    defaultConfig {
        applicationId = "se.sensnology.rave"
        minSdk = 26
        targetSdk = 36
        versionCode = versionParts?.let { (major, minor, patch) -> major * 10000 + minor * 100 + patch } ?: 1
        versionName = releaseVersion ?: "0.1.0-dev"
        buildConfigField("boolean", "PUSH_CONFIGURED", pushConfigured.toString())
    }

    androidResources {
        localeFilters += listOf("en", "sv", "da", "de", "es", "fi", "fr", "it", "nb", "nl", "pt")
    }

    if (hasReleaseSigning) {
        signingConfigs {
            create("release") {
                storeFile = file(releaseSigning.getValue("storePath")!!)
                storePassword = releaseSigning.getValue("storePassword")
                keyAlias = releaseSigning.getValue("keyAlias")
                keyPassword = releaseSigning.getValue("keyPassword")
            }
        }
    }

    buildTypes {
        getByName("release") {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            if (hasReleaseSigning) signingConfig = signingConfigs.getByName("release")
        }
        // A release build that installs next to the Play app: package se.sensnology.rave.test,
        // label "Rave test" (src/preview), same upload key. `./gradlew assemblePreview`.
        create("preview") {
            initWith(getByName("release"))
            applicationIdSuffix = ".test"
            versionNameSuffix = "-test"
            matchingFallbacks += "release"
            buildConfigField("boolean", "PUSH_CONFIGURED", previewPushConfigured.toString())
        }
    }

    lint {
        abortOnError = true
        warningsAsErrors = false
        // Tool-version advisories change with the calendar, not with this code.
        disable += setOf("AndroidGradlePluginVersion", "NewerVersionAvailable", "GradleDependency")
        lintConfig = file("lint.xml")
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
    }
}

kotlin { jvmToolchain(17) }

if (pushConfigured && !previewPushConfigured) {
    tasks.configureEach { if (name == "processPreviewGoogleServices") enabled = false }
}

dependencies {
    implementation(libs.androidx.activity)
    implementation(libs.androidx.core)
    implementation(libs.androidx.webkit)
    implementation(libs.androidx.browser)
    implementation(platform(libs.firebase.bom))
    implementation(libs.firebase.messaging)
    constraints {
        implementation(libs.androidx.fragment) { because("Play flags Firebase's old fragment as outdated") }
    }
    testImplementation(libs.junit)
    testImplementation(libs.org.json)
}
