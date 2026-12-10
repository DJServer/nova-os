//! Boot options read from the loader's kernel command line.

/// What the kernel console does once startup completes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BootOptions {
    /// Start the desktop instead of waiting at `nova>`.
    pub desktop: bool,
}

impl BootOptions {
    /// Parse space- or tab-separated words. Unknown words are ignored so
    /// that an older kernel keeps booting with a newer configuration.
    pub fn parse(line: &[u8]) -> Self {
        let mut options = Self::default();
        for word in line.split(|&byte| byte == b' ' || byte == b'\t') {
            if word == b"desktop" {
                options.desktop = true;
            }
        }
        options
    }
}
