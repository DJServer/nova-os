use core::fmt::Write;
use nova_user::{
    console,
    files::{self, FileError},
};

pub fn run(arguments: &[&str]) -> u64 {
    let (result, success) = match arguments {
        ["rename", name, replacement] => (files::rename(name, replacement), "Renamed.\n"),
        ["remove", name] => (files::remove(name), "Removed.\n"),
        ["patch", name, offset, text] => {
            let Ok(offset) = offset.parse::<u64>() else {
                let _ = console::write("Invalid byte offset.\n");
                return 2;
            };
            (files::write_at(name, offset, text), "Patched.\n")
        }
        _ => {
            let _ = console::write(
                "Usage: fs.elf rename <old> <new> | remove <name> | patch <name> <offset> <word>\n",
            );
            return 2;
        }
    };
    let error = match result {
        Ok(()) => return u64::from(console::write(success).is_err()),
        Err(error) => error,
    };
    match error {
        FileError::Denied => {
            let _ = console::write("File write access denied.\n");
        }
        FileError::AlreadyExists => {
            let _ = console::write("Destination already exists.\n");
        }
        FileError::InvalidOffset => {
            let _ = console::write("Offset is past the end of the file.\n");
        }
        FileError::NotFound => {
            let _ = console::write("Saved file not found.\n");
        }
        _ => {
            let _ = writeln!(console::Console, "File operation failed: {error:?}");
        }
    }
    1
}
