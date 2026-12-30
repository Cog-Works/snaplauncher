//! JSON files in the app's data folder.
use serde::{Serialize, de::DeserializeOwned};
use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
    process,
    sync::atomic::{AtomicU64, Ordering},
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// `Ok(None)` when the file doesn't exist; malformed JSON is
/// `ErrorKind::InvalidData`, its message naming the path, line and column.
pub fn load<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => Ok(Some(value)),
        Err(error) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{}: line {}, column {}: {error}",
                path.display(),
                error.line(),
                error.column()
            ),
        )),
    }
}
/// Writes a sibling temporary file, then renames it over `path`, creating
/// the folder: a crash never leaves half a file. Pretty-printed.
pub fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    write_atomic(path, &mut |writer| {
        serde_json::to_writer_pretty(writer, value)
    })
}

/// Save machine-managed history without indentation, using the same atomic replacement as [`save`].
pub fn save_snapshot<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    write_atomic(path, &mut |writer| serde_json::to_writer(writer, value))
}

fn write_atomic(
    path: &Path,
    encode: &mut dyn FnMut(&mut io::BufWriter<fs::File>) -> serde_json::Result<()>,
) -> io::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no file name", path.display()),
        )
    })?;
    let (temp, file) = create_temp(path, file_name)?;
    let write_result = (|| -> io::Result<()> {
        let mut writer = io::BufWriter::new(file);
        encode(&mut writer).map_err(io::Error::from)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
        writer.get_ref().sync_all()
    })();
    if let Err(error) = write_result {
        return Err(with_cleanup(error, &temp));
    }
    if let Err(error) = fs::rename(&temp, path) {
        return Err(with_cleanup(error, &temp));
    }
    Ok(())
}

fn create_temp(
    path: &Path,
    file_name: &std::ffi::OsStr,
) -> io::Result<(std::path::PathBuf, fs::File)> {
    for _ in 0..64 {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut name = OsString::from(file_name);
        name.push(format!(".tmp-{}-{seq}", process::id()));
        let temp = path.with_file_name(name);
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "could not create a temporary file beside {}",
            path.display()
        ),
    ))
}

fn with_cleanup(error: io::Error, temp: &Path) -> io::Error {
    match fs::remove_file(temp) {
        Ok(()) => error,
        Err(cleanup) if cleanup.kind() == io::ErrorKind::NotFound => error,
        Err(cleanup) => io::Error::new(
            error.kind(),
            format!(
                "{error}; could not remove temporary file {}: {cleanup}",
                temp.display()
            ),
        ),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_root() -> std::path::PathBuf {
        let id = TEST_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("snap-core-storage-{}-{id}", process::id()))
    }

    #[test]
    fn save_is_pretty_atomic_and_load_roundtrips() {
        let root = temp_root();
        let path = root.join("nested").join("config.json");
        assert!(load::<Config>(&path).unwrap().is_none());

        let config = Config::default();
        save(&path, &config).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\n  \"hotkey\""));
        assert_eq!(load::<Config>(&path).unwrap().unwrap(), config);
        let entries = fs::read_dir(path.parent().unwrap()).unwrap();
        assert_eq!(entries.count(), 1, "temporary file was left behind");

        let mut updated = config;
        updated.hotkey = "Ctrl+Shift+K".to_owned();
        save(&path, &updated).unwrap();
        assert_eq!(load::<Config>(&path).unwrap().unwrap(), updated);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compact_snapshots_accept_existing_history_and_preserve_unicode_and_pins() {
        use crate::clipboard::History;
        let root = temp_root();
        let path = root.join("clipboard.json");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            &path,
            r#"{"clips":[{"id":3,"text":"café","at":42,"pinned":true}],"next_id":3}"#,
        )
        .unwrap();
        let history = load::<History>(&path).unwrap().unwrap();
        save_snapshot(&path, &history).unwrap();
        let restored = load::<History>(&path).unwrap().unwrap();
        assert_eq!(
            restored.iter().collect::<Vec<_>>(),
            history.iter().collect::<Vec<_>>()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn malformed_json_names_path_line_and_column() {
        let root = temp_root();
        fs::create_dir_all(&root).unwrap();
        let path = root.join("broken.json");
        fs::write(&path, "{\n  \"hotkey\": \n}").unwrap();
        let error = load::<Config>(&path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        let message = error.to_string();
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(message.contains("line 3"), "{message}");
        assert!(message.contains("column "), "{message}");
        let _ = fs::remove_dir_all(&root);
    }
}
