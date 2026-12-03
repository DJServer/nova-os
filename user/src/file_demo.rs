extern crate alloc;

use alloc::vec::Vec;
use nova_user::{
    console,
    files::{self, MAX_FILE_TEXT, ReadError},
};

pub fn show(name: &str) -> u64 {
    let mut output = Vec::new();
    if output.try_reserve_exact(MAX_FILE_TEXT).is_err() {
        let _ = console::write("Out of memory.\n");
        return 1;
    }
    output.resize(MAX_FILE_TEXT, 0);
    let length = match files::read(name, &mut output) {
        Ok(length) => length,
        Err(error) => {
            let message = match error {
                ReadError::NotFound => "Saved file not found.\n",
                ReadError::DiskUnavailable => "Data disk unavailable.\n",
                ReadError::InvalidName => "Invalid file name.\n",
                _ => "Could not read saved file.\n",
            };
            let _ = console::write(message);
            return 1;
        }
    };
    let Ok(text) = core::str::from_utf8(&output[..length]) else {
        return 1;
    };
    if console::write(text).is_err() || (!text.ends_with('\n') && console::write("\n").is_err()) {
        return 1;
    }
    0
}
