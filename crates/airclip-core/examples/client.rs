use airclip_core::{Core, pair};
use anyhow::{Context, Result, bail};
use std::{io, path::PathBuf};

fn main() -> Result<()> {
	let mut arguments = std::env::args().skip(1);
	let directory = PathBuf::from(arguments.next().context(
		"usage: client DIRECTORY pair|repair|accept-stream|capture|history|delete|sync [VALUE]",
	)?);
	let command = arguments.next().context("missing command")?;
	if command == "pair" {
		let server = arguments
			.next()
			.context("pair requires HTTPS server origin")?;
		eprintln!("Enter pairing code:");
		let mut code = String::new();
		io::stdin().read_line(&mut code)?;
		let ca = arguments.next().map(std::fs::read_to_string).transpose()?;
		let pairing = pair(&server, code.trim().into(), "headless client".into(), ca)?;
		Core::open(directory, Some(pairing))?;
		return Ok(());
	}
	let core = Core::open(directory, None)?;
	match command.as_str() {
		"capture" => {
			let mut text = String::new();
			io::Read::read_to_string(&mut io::stdin(), &mut text)?;
			core.capture(text)?;
		}
		"history" => {
			for clip in core.history()? {
				println!("{}\t{}", clip.id, clip.text);
			}
		}
		"delete" => core.delete(
			arguments
				.next()
				.context("delete requires clip UUID")?
				.parse()?,
		)?,
		"sync" => {
			let sync = core.start_sync()?;
			eprintln!("Sync running. Press Enter to stop.");
			io::stdin().read_line(&mut String::new())?;
			sync.shutdown()?;
		}
		"accept-stream" => core.accept_new_stream()?,
		"repair" => {
			eprintln!("Enter new pairing code:");
			let mut code = String::new();
			io::stdin().read_line(&mut code)?;
			core.repair(code.trim().into(), "headless client".into())?;
		}
		_ => bail!("unknown command"),
	}
	Ok(())
}
