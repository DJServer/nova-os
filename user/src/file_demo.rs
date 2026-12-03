use nova_user::{
    console,
    files::{self, MAX_FILE_READ_CHUNK, ReadError},
};

pub fn show(name: &str) -> u64 {
    let mut output = [0; MAX_FILE_READ_CHUNK];
    let mut offset = 0;
    let mut last = None;
    loop {
        let length = match files::read_at(name, offset, &mut output) {
            Ok(0) => break,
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
        let bytes = &output[..length];
        let Ok(text) = core::str::from_utf8(bytes) else {
            return 1;
        };
        if console::write(text).is_err() {
            return 1;
        }
        offset += length as u64;
        last = bytes.last().copied();
        if length < output.len() {
            break;
        }
    }
    u64::from(last != Some(b'\n') && console::write("\n").is_err())
}
