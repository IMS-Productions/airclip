//! Announcements. Screen readers are addressed directly, so these are heard while AirClip is in
//! the background too.

use prismer::{Features, Prism};

thread_local! {
	// Only ever used from the UI thread.
	static PRISM: Option<Prism> = Prism::new()
		.inspect_err(|error| eprintln!("speech is unavailable: {error}"))
		.ok();
}

/// Silent unless a screen reader is running.
pub fn announce(message: &str) {
	say(message, false);
}

/// For news worth hearing without a screen reader, in which case a system voice speaks it.
pub fn announce_aloud(message: &str) {
	say(message, true);
}

fn say(message: &str, any_voice: bool) {
	if message.is_empty() {
		return;
	}
	let message = message.replace(char::is_control, " ");
	PRISM.with(|prism| {
		// Asked for each time, since screen readers start and stop while the app runs.
		let Some(Ok(backend)) = prism.as_ref().map(Prism::acquire_best) else {
			return;
		};
		if !any_voice && !backend.supports(Features::IS_SCREEN_READER) {
			return;
		}
		let spoken = if backend.supports(Features::OUTPUT) {
			// Speech and braille.
			backend.output(&message, false)
		} else {
			backend.speak(&message, false)
		};
		if let Err(error) = spoken {
			eprintln!("could not announce: {error}");
		}
	});
}
