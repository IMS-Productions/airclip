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

/// A native message box: screen readers read it on opening, and focus returns when it closes.
pub fn show_error(parent: &dyn WxWidget, message: &str) {
	MessageDialog::builder(parent, message, "AirClip")
		.with_style(MessageDialogStyle::OK | MessageDialogStyle::IconError)
		.build()
		.show_modal();
}
