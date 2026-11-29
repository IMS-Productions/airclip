//! Interface sounds, compiled into the executable. Each plays on its own thread, so they can
//! overlap, and opens the current default output, so a change of headphones is followed.

use anyhow::Result;
use rodio::{Decoder, DeviceSinkBuilder, Player};
use std::{io::Cursor, thread, time::Duration};

const AUTH_SUCCESS: &[u8] = include_bytes!("../assets/sounds/authsuccess.mp3");
const CLIP_SYNC: &[u8] = include_bytes!("../assets/sounds/clipsync.mp3");
const CONNECTED: &[u8] = include_bytes!("../assets/sounds/connected.mp3");
const DELETE: &[u8] = include_bytes!("../assets/sounds/delete.mp3");

/// The player runs out of sound before the device has finished playing its buffer.
const DRAIN: Duration = Duration::from_millis(200);

pub fn auth_success() {
	play(AUTH_SUCCESS);
}

pub fn clip_sync() {
	play(CLIP_SYNC);
}

pub fn connected() {
	play(CONNECTED);
}

pub fn delete() {
	play(DELETE);
}

fn decode(sound: &'static [u8]) -> Result<Decoder<Cursor<&'static [u8]>>> {
	Ok(Decoder::try_from(Cursor::new(sound))?)
}

fn play(sound: &'static [u8]) {
	let played = thread::Builder::new()
		.name("airclip-sound".into())
		.spawn(move || {
			if let Err(error) = play_to_end(sound) {
				eprintln!("could not play a sound: {error:#}");
			}
		});
	if let Err(error) = played {
		eprintln!("could not play a sound: {error}");
	}
}

fn play_to_end(sound: &'static [u8]) -> Result<()> {
	let source = decode(sound)?;
	let mut output = DeviceSinkBuilder::open_default_sink()?;
	// It is dropped after every sound, which is not worth a message.
	output.log_on_drop(false);
	let player = Player::connect_new(output.mixer());
	player.append(source);
	player.sleep_until_end();
	thread::sleep(DRAIN);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_sound_decodes() -> Result<()> {
		for sound in [AUTH_SUCCESS, CLIP_SYNC, CONNECTED, DELETE] {
			assert!(decode(sound)?.next().is_some());
		}
		Ok(())
	}
}
