use super::*;
use airclip_core::Content;
use uuid::Uuid;

fn clip(text: &str) -> Clip {
	Clip {
		id: Uuid::new_v4(),
		content: Content::Text(text.into()),
		name: None,
		added_at: None,
		device: None,
		local: false,
	}
}

#[test]
fn a_label_is_the_text_on_one_line() {
	assert_eq!(
		label(&clip("  first line\r\n\tsecond   line  ")),
		"first line second line"
	);
}

#[test]
fn only_the_first_120_characters_are_shown() {
	let text = "é".repeat(121);
	assert_eq!(label(&clip(&text)), format!("{}…", "é".repeat(120)));
	let exact = "é".repeat(120);
	assert_eq!(label(&clip(&exact)), exact);
}

#[test]
fn text_with_nothing_to_read_still_has_a_label() {
	assert_eq!(label(&clip("")), "Blank text");
	assert_eq!(label(&clip(" \r\n\t")), "Blank text");
}

#[test]
fn a_label_has_the_name_the_time_and_the_device() {
	let mut entry = clip("1234");
	entry.name = Some("Door code".into());
	entry.device = Some("LAPTOP".into());
	assert_eq!(label(&entry), "Door code: 1234. Added on LAPTOP");
	entry.added_at = Some(1_700_000_000);
	let shown = label(&entry);
	assert!(shown.starts_with("Door code: 1234. Added "), "{shown}");
	assert!(
		shown.contains("2023") && shown.ends_with(" on LAPTOP"),
		"{shown}"
	);
	entry.device = None;
	entry.added_at = None;
	entry.local = true;
	assert_eq!(label(&entry), "Door code: 1234. Added on this device");
}

#[test]
fn a_locked_entry_shows_only_its_name() {
	let mut entry = clip("");
	entry.content = Content::Sealed(airclip_protocol::Sealed {
		salt: String::new(),
		nonce: String::new(),
		data: "secret".into(),
	});
	assert_eq!(label(&entry), "Locked");
	entry.name = Some("Bank".into());
	assert_eq!(label(&entry), "Bank: Locked");
}
