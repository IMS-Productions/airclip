//! How history entries are shown. Nothing here touches the UI.

const MAX_LABEL_CHARS: usize = 200;

/// One line for a list row, and what a screen reader says for it.
pub fn label(text: &str) -> String {
	excerpt(text, MAX_LABEL_CHARS)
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
