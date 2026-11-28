use anyhow::{Result, anyhow};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Blocking work on its own thread, polled from a UI timer.
pub struct Task<T>(Receiver<Result<T>>);

impl<T: Send + 'static> Task<T> {
	pub fn spawn(work: impl FnOnce() -> Result<T> + Send + 'static) -> Self {
		let (sender, receiver) = channel();
		std::thread::spawn(move || {
			// The receiver is gone if the user cancelled.
			let _ = sender.send(work());
		});
		Self(receiver)
	}

	pub fn poll(&self) -> Option<Result<T>> {
		match self.0.try_recv() {
			Ok(result) => Some(result),
			Err(TryRecvError::Empty) => None,
			Err(TryRecvError::Disconnected) => {
				Some(Err(anyhow!("The operation stopped unexpectedly.")))
			}
		}
	}
}
