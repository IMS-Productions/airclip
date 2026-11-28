fn main() {
	println!("cargo:rerun-if-changed=airclip.manifest");
	let target = |name| std::env::var(name).unwrap_or_default();
	if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
		let manifest = std::path::Path::new(&target("CARGO_MANIFEST_DIR")).join("airclip.manifest");
		println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
		println!(
			"cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
			manifest.display()
		);
	}
}
