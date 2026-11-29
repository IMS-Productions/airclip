#!/bin/sh
# Builds libairclip_ios.a for the platform and configuration Xcode is building.
set -eu

# Xcode's PATH has neither rustup's nor Homebrew's copy of Cargo.
PATH="$HOME/.cargo/bin:/opt/homebrew/opt/rustup/bin:$PATH"

case "$PLATFORM_NAME" in
	iphoneos) target=aarch64-apple-ios ;;
	iphonesimulator) target=aarch64-apple-ios-sim ;;
	*) echo "error: unsupported platform $PLATFORM_NAME" >&2; exit 1 ;;
esac

if [ "$CONFIGURATION" = Release ]; then
	profile=release
	flag=--release
else
	profile=debug
	flag=
fi

cd "$SRCROOT/.."
# With the iOS SDKROOT, build scripts that run on this Mac fail to link.
env -u SDKROOT cargo build -p airclip-ios --target "$target" $flag
cp "target/$target/$profile/libairclip_ios.a" "$BUILT_PRODUCTS_DIR/"
