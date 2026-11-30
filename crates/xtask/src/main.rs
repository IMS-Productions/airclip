use shipfitter::{Result, host_arch_suffix, macos, sign::CodeSigner};
use std::{
	env, fs,
	io::ErrorKind,
	path::{Path, PathBuf},
	process::Command,
};

// The minimum macOS version rustc targets by default on Apple silicon.
const PLIST_EXTRA: &str = "\t<key>LSMinimumSystemVersion</key>\n\t<string>11.0</string>\n";

fn main() -> Result<()> {
	let added = dotenv()?;
	if !added.is_empty() {
		// Setting our own environment is unsafe, so run again with the variables added.
		let status = Command::new(env::current_exe()?)
			.args(env::args_os().skip(1))
			.envs(added)
			.status()?;
		std::process::exit(status.code().unwrap_or(1));
	}
	let mut args = env::args().skip(1);
	match (args.next().as_deref(), args.next()) {
		(Some("bundle"), None) => bundle().map(drop),
		(Some("release"), None) => release(),
		_ => Err("usage: cargo xtask <bundle|release>".into()),
	}
}

/// The variables from the workspace's `.env` that the environment does not already set.
fn dotenv() -> Result<Vec<(String, String)>> {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.env");
	let text = match fs::read_to_string(path) {
		Ok(text) => text,
		Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
		Err(error) => return Err(error.into()),
	};
	let unset = |name: &str| env::var_os(name).is_none();
	let mut added = Vec::new();
	for line in text.lines().filter(|line| !line.starts_with('#')) {
		let Some((name, value)) = line.split_once('=') else {
			continue;
		};
		if name == "APPSTORE_API_KEY_PATH" {
			// shipfitter wants the key itself, base64-encoded.
			if unset("APPSTORE_API_KEY_BASE64") {
				let output = Command::new("base64").arg("-i").arg(value).output()?;
				if !output.status.success() {
					return Err(format!("cannot read the API key at {value}").into());
				}
				let key = String::from_utf8(output.stdout)?;
				added.push(("APPSTORE_API_KEY_BASE64".to_string(), key));
			}
		} else if unset(name) {
			added.push((name.to_string(), value.to_string()));
		}
	}
	Ok(added)
}

fn run(command: &mut Command) -> Result<()> {
	let status = command.status()?;
	if !status.success() {
		return Err(format!("{command:?} failed: {status}").into());
	}
	Ok(())
}

fn bundle() -> Result<PathBuf> {
	if !cfg!(target_os = "macos") {
		return Err("bundling needs macOS".into());
	}
	let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
	run(Command::new(env!("CARGO")).current_dir(crate_dir).args([
		"build",
		"--release",
		"--package",
		"airclip-desktop",
	]))?;

	// This program runs from `<target>/debug`, wherever the target directory is.
	let executable = env::current_exe()?;
	let target = executable
		.ancestors()
		.nth(2)
		.ok_or("cannot find the target directory")?;
	let release = target.join("release");
	let app = macos::MacApp {
		name: "airclip",
		identifier: "com.ims-productions.airclip",
		executable: "airclip",
		version: env!("CARGO_PKG_VERSION"),
		icon: Some("airclip"),
		extra: PLIST_EXTRA,
	};
	let bundle = app.bundle(
		&release,
		&release.join("airclip"),
		&[],
		&[&crate_dir.join("assets/airclip.icns")],
	)?;

	if !macos::sign(&bundle, &[])? {
		// The linker signs only the executable. This also seals Info.plist and the resources.
		run(Command::new("codesign")
			.args(["--force", "--sign", "-"])
			.arg(&bundle))?;
	}
	println!("Built {}", bundle.display());
	Ok(bundle)
}

fn release() -> Result<()> {
	// Check both before the build, so a release is never left half signed.
	let signer = macos::DeveloperId::from_env().ok_or("set MACOS_SIGN_IDENTITY")?;
	let notary = macos::Notary::from_env()?
		.ok_or("set APPSTORE_API_KEY_BASE64, APPSTORE_API_KEY_ID and APPSTORE_API_ISSUER_ID")?;
	let bundle = bundle()?;
	let image = bundle.with_file_name(format!(
		"airclip-{}-{}.dmg",
		env!("CARGO_PKG_VERSION"),
		host_arch_suffix()
	));
	macos::dmg(&bundle, &image)?;
	if let Err(error) = signer.sign(&image).and_then(|()| notary.notarize(&image)) {
		// Do not leave behind an image that looks like a finished release.
		let _ = fs::remove_file(&image);
		return Err(error);
	}
	println!("Released {}", image.display());
	Ok(())
}
