//! Saves results without ever touching the original or replacing another file.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Writes `data` as "name-small.pdf" in `folder`, or "name-small (2).pdf" and so on if taken.
pub fn save(original: &Path, folder: &Path, data: &[u8]) -> io::Result<PathBuf> {
    let stem = original.file_stem().unwrap_or_default().to_string_lossy();
    fs::create_dir_all(folder)?;
    for n in 1.. {
        let suffix = if n == 1 { String::new() } else { format!(" ({n})") };
        let path = folder.join(format!("{stem}-small{suffix}.pdf"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => {
                return write(file, data).map(|()| path.clone()).inspect_err(|_| _ = fs::remove_file(&path));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

fn write(mut file: File, data: &[u8]) -> io::Result<()> {
    file.write_all(data)?;
    file.sync_all()
}
