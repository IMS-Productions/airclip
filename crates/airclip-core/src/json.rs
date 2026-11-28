use anyhow::{Context, Result};
use serde::{Serialize, de::DeserializeOwned};
use std::{fs::File, io::Write, path::Path, sync::Mutex};

/// Serializes replacement writes made through this instance. Share one instance per file.
pub struct JsonFile {
	path: std::path::PathBuf,
	writer: Mutex<()>,
}

impl JsonFile {
	pub fn exists(&self) -> bool {
		self.path.exists()
	}

	pub fn new(path: impl Into<std::path::PathBuf>) -> Self {
		Self {
			path: path.into(),
			writer: Mutex::new(()),
		}
	}

	pub fn read<T: DeserializeOwned>(&self) -> Result<T> {
		serde_json::from_reader(File::open(&self.path).context("open JSON state")?)
			.context("decode JSON state")
	}

	pub fn write<T: Serialize>(&self, value: &T) -> Result<()> {
		let _writer = self
			.writer
			.lock()
			.map_err(|_| anyhow::anyhow!("JSON writer lock poisoned"))?;
		let parent = self
			.path
			.parent()
			.filter(|parent| !parent.as_os_str().is_empty())
			.unwrap_or(Path::new("."));
		let mut temporary =
			tempfile::NamedTempFile::new_in(parent).context("create JSON replacement")?;
		serde_json::to_writer_pretty(&mut temporary, value).context("encode JSON state")?;
		temporary.flush().context("flush JSON replacement")?;
		temporary
			.as_file()
			.sync_all()
			.context("sync JSON replacement")?;
		replace(temporary, &self.path).context("replace JSON state")?;
		#[cfg(unix)]
		File::open(parent)?
			.sync_all()
			.context("sync JSON directory")?;
		Ok(())
	}
}

#[cfg(not(windows))]
fn replace(temporary: tempfile::NamedTempFile, path: &Path) -> std::io::Result<()> {
	temporary
		.persist(path)
		.map(|_| ())
		.map_err(|error| error.error)
}

#[cfg(windows)]
fn replace(temporary: tempfile::NamedTempFile, path: &Path) -> std::io::Result<()> {
	use std::os::windows::ffi::OsStrExt;
	use windows_sys::Win32::Storage::FileSystem::{
		FILE_ATTRIBUTE_NORMAL, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
		SetFileAttributesW,
	};
	let temporary = temporary.into_temp_path();
	let source: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
	let destination: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
	if destination[..destination.len() - 1].contains(&0) {
		return Err(std::io::Error::new(
			std::io::ErrorKind::InvalidInput,
			"JSON path contains a NUL character",
		));
	}
	// tempfile marks Windows files temporary; remove that hint before the durable rename.
	unsafe {
		if SetFileAttributesW(source.as_ptr(), FILE_ATTRIBUTE_NORMAL) == 0
			|| MoveFileExW(
				source.as_ptr(),
				destination.as_ptr(),
				MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
			) == 0
		{
			return Err(std::io::Error::last_os_error());
		}
	}
	Ok(())
}
