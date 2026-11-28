use super::*;

#[test]
fn a_label_is_the_text_on_one_line() {
	assert_eq!(
		label("  first line\r\n\tsecond   line  "),
		"first line second line"
	);
}

#[test]
fn a_long_label_is_cut_between_characters() {
	let text = "é".repeat(MAX_LABEL_CHARS + 1);
	assert_eq!(label(&text), format!("{}…", "é".repeat(MAX_LABEL_CHARS)));
	let exact = "é".repeat(MAX_LABEL_CHARS);
	assert_eq!(label(&exact), exact);
}

#[test]
fn text_with_nothing_to_read_still_has_a_label() {
	assert_eq!(label(""), "Blank text");
	assert_eq!(label(" \r\n\t"), "Blank text");
}
