use core::fmt::Write;
use nova_user::{
    console::{self, Console},
    files::{self, FileError},
};

pub fn show() -> u64 {
    let listing = match files::list() {
        Ok(listing) => listing,
        Err(error) => {
            let message = match error {
                FileError::DiskUnavailable => "Data disk unavailable.\n",
                _ => "Could not list saved files.\n",
            };
            let _ = console::write(message);
            return 1;
        }
    };
    let mut entries = listing.entries().peekable();
    if entries.peek().is_none() {
        return u64::from(console::write("No saved files.\n").is_err());
    }
    for entry in entries {
        if writeln!(Console, "{} {} bytes", entry.name, entry.size).is_err() {
            return 1;
        }
    }
    0
}
