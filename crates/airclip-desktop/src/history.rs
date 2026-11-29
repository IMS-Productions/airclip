//! How history entries are shown. Nothing here touches the UI.

use airclip_core::Clip;
use chrono::{DateTime, Local};
use std::time::{Duration, UNIX_EPOCH};

const PREVIEW_CHARS: usize = 120;

/// One line for a list row, and what a screen reader says for it. The name comes first so that
/// type-to-find reaches it.
pub fn label(clip: &Clip) -> String {
	let preview = clip
		.content
		.text()
		.map_or_else(|| "Locked".into(), |text| excerpt(text, PREVIEW_CHARS));
	let mut label = match &clip.name {
		Some(name) => format!("{name}: {preview}"),
		None => preview,
	};
	let device = clip
		.device
		.as_deref()
		.or(clip.local.then_some("this device"));
	let added = match (clip.added_at.and_then(local_time), device) {
		(Some(time), Some(device)) => format!("Added {time} on {device}"),
		(Some(time), None) => format!("Added {time}"),
		(None, Some(device)) => format!("Added on {device}"),
		(None, None) => return label,
	};
	label.push_str(". ");
	label.push_str(&added);
	label
}

fn local_time(seconds: u64) -> Option<String> {
	let time = UNIX_EPOCH.checked_add(Duration::from_secs(seconds))?;
	Some(
		DateTime::<Local>::from(time)
			.format("%-d %b %Y, %H:%M")
			.to_string(),
	)
}

pub fn excerpt(text: &str, limit: usize) -> String {
	let mut label = String::new();
	let mut length = 0;
	for word in text.split_whitespace() {
		let space = (!label.is_empty()).then_some(' ');
		for character in space.into_iter().chain(word.chars()) {
			if length == limit {
				label.push('…');
				return label;
			}
			label.push(character);
			length += 1;
		}
	}
	if label.is_empty() {
		label.push_str("Blank text");
	}
	label
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
