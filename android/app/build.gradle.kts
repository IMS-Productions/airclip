plugins {
	alias(libs.plugins.android.application)
	alias(libs.plugins.kotlin.compose)
}

android {
	namespace = "com.imsproductions.airclip"
	compileSdk {
		version = release(37) {
			minorApiLevel = 2
		}
	}
	ndkVersion = "30.0.16248370"

	defaultConfig {
		applicationId = "com.imsproductions.airclip"
		minSdk = 28
		targetSdk = 36
		versionCode = 1
		versionName = "0.1.0"
		ndk {
			abiFilters += listOf("arm64-v8a", "x86_64")
		}
	}

	buildTypes {
		release {
			isMinifyEnabled = false
		}
	}

	buildFeatures {
		compose = true
	}

	sourceSets {
		getByName("main") {
			jniLibs.directories += "build/rustJniLibs"
			// The desktop client's sounds, not a copy of them.
			assets.directories += "../../crates/airclip-desktop/assets"
		}
	}
}

dependencies {
	implementation(platform(libs.compose.bom))
	implementation(libs.compose.material3)
	implementation(libs.compose.material.icons)
	implementation(libs.compose.ui.tooling.preview)
	implementation(libs.activity.compose)
	implementation(libs.lifecycle.process)
	implementation(libs.lifecycle.runtime.compose)
	debugImplementation(libs.compose.ui.tooling)
	testImplementation(libs.junit)
}

// Always the release profile: debug builds of the core are large and slow to install.
val buildRust = tasks.register<Exec>("buildRust") {
	val output = layout.buildDirectory.dir("rustJniLibs").get().asFile
	workingDir = rootDir.parentFile
	// Both, so cargo-ndk does not see a different NDK in the runner's ANDROID_NDK_ROOT.
	val ndk = androidComponents.sdkComponents.ndkDirectory.get().asFile.path
	environment("ANDROID_NDK_HOME", ndk)
	environment("ANDROID_NDK_ROOT", ndk)
	commandLine(
		"cargo", "ndk", "-t", "arm64-v8a", "-t", "x86_64", "-P", "28", "-o", output.path,
		"build", "-p", "airclip-android", "--release",
	)
	outputs.dir(output)
	// Cargo decides what is out of date.
	outputs.upToDateWhen { false }
}

tasks.named("preBuild") {
	dependsOn(buildRust)
}
