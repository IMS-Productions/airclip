use wxdragon::prelude::*;

const SPACING: i32 = 6;
/// An empty static control borrows the previous label as its accessible name; a space does not.
pub const BLANK: &str = " ";

pub fn add(sizer: &BoxSizer, widget: &impl WxWidget) {
	sizer.add(widget, 0, SizerFlag::All, widget.from_dip_int(SPACING));
}

/// A DPI-scaled width with the control's default height.
pub fn width(parent: &impl WxWidget, width: i32) -> Size {
	Size::new(parent.from_dip_int(width), -1)
}

/// A hidden control used only to raise announcements. Attaching a live region to a visible
/// label replaces its native text semantics.
pub fn announcer(parent: &impl WxWidget) -> StaticText {
	let announcer = StaticText::builder(parent)
		.with_label(BLANK)
		.with_size(Size::new(0, 0))
		.build();
	live_region::set_live_region(&announcer);
	announcer
}

/// A native message box: screen readers read it on opening, and focus returns when it closes.
pub fn show_error(parent: &dyn WxWidget, message: &str) {
	MessageDialog::builder(parent, message, "AirClip")
		.with_style(MessageDialogStyle::OK | MessageDialogStyle::IconError)
		.build()
		.show_modal();
}
