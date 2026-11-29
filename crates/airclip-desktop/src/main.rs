#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod background;
mod capture;
mod clipboard;
mod code_dialog;
mod entry_dialogs;
mod form;
mod history;
mod history_view;
mod main_window;
mod session;
mod setup;
mod sound;
mod speech;
mod task;
mod ui;

use anyhow::Result;

fn main() -> Result<()> {
	let directory = session::data_directory()?;
	wxdragon::main(move |_| main_window::open(directory))
		.map_err(|error| anyhow::anyhow!(error.to_string()))
}
