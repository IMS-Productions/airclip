use anyhow::Result;
use axum::Router;

pub struct TlsServer {
	pub url: String,
	pub pem: String,
	tls: axum_server::tls_rustls::RustlsConfig,
	task: tokio::task::JoinHandle<()>,
}

impl TlsServer {
	pub async fn start(router: Router) -> Result<Self> {
		let _ = rustls::crypto::ring::default_provider().install_default();
		let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
		let pem = certified.cert.pem();
		let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
			pem.as_bytes().to_vec(),
			certified.key_pair.serialize_pem().into_bytes(),
		)
		.await?;
		let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
		listener.set_nonblocking(true)?;
		let port = listener.local_addr()?.port();
		let server = axum_server::from_tcp_rustls(listener, tls.clone())?;
		let task = tokio::spawn(async move {
			server.serve(router.into_make_service()).await.unwrap();
		});
		Ok(Self {
			url: format!("https://127.0.0.1:{port}/"),
			pem,
			tls,
			task,
		})
	}
}

impl TlsServer {
	/// Serves something else at the same URL with the same certificate.
	#[allow(dead_code)]
	pub async fn replace(&mut self, router: Router) -> Result<()> {
		self.task.abort();
		let _ = (&mut self.task).await;
		let address = self
			.url
			.trim_start_matches("https://")
			.trim_end_matches('/');
		let listener = std::net::TcpListener::bind(address)?;
		listener.set_nonblocking(true)?;
		let server = axum_server::from_tcp_rustls(listener, self.tls.clone())?;
		self.task = tokio::spawn(async move {
			server.serve(router.into_make_service()).await.unwrap();
		});
		Ok(())
	}
}

impl Drop for TlsServer {
	fn drop(&mut self) {
		self.task.abort();
	}
}
