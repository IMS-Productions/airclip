use airclip_server::Store;
use clap::{Parser, Subcommand};
use std::{path::PathBuf, sync::Arc};

#[derive(Parser)]
struct Cli {
	#[arg(long, default_value = "airclip.sqlite")]
	database: PathBuf,
	#[command(subcommand)]
	command: Command,
}
#[derive(Subcommand)]
enum Command {
	Serve {
		#[arg(long, default_value_t = format!("127.0.0.1:{}", airclip_protocol::DEFAULT_PORT))]
		listen: String,
	},
	PairingCode,
	Devices,
	Revoke {
		device_id: String,
	},
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
	let cli = Cli::parse();
	let store = Arc::new(Store::open(cli.database)?);
	match cli.command {
		Command::Serve { listen } => {
			let address: std::net::SocketAddr = listen.parse()?;
			if !address.ip().is_loopback() {
				anyhow::bail!(
					"HTTP listener must be loopback; terminate HTTPS/WSS with a reverse proxy"
				);
			}
			let listener = tokio::net::TcpListener::bind(address).await?;
			axum::serve(listener, airclip_server::router(store)).await?;
		}
		Command::PairingCode => println!("{}", store.pairing_code()?),
		Command::Devices => {
			for (id, name, revoked) in store.devices()? {
				println!(
					"{id}\t{name}\t{}",
					if revoked { "revoked" } else { "active" }
				);
			}
		}
		Command::Revoke { device_id } => store.revoke(&device_id)?,
	}
	Ok(())
}
