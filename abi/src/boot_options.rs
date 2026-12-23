//! Boot options read from the loader's kernel command line.

/// What the kernel console does once startup completes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BootOptions {
    /// Start the desktop instead of waiting at `nova>`.
    pub desktop: bool,
    /// Run the fixed-work measurement and halt. Hardware images only.
    pub fixed_work: bool,
    /// Start at most this many CPUs. Hardware images only.
    pub cpus: Option<usize>,
}

impl BootOptions {
    /// Parse space- or tab-separated words. Unknown words are ignored so
    /// that an older kernel keeps booting with a newer configuration.
    pub fn parse(line: &[u8]) -> Self {
        let mut options = Self::default();
        for word in line.split(|&byte| byte == b' ' || byte == b'\t') {
            match word {
                b"desktop" => options.desktop = true,
                b"fixed-work" => options.fixed_work = true,
                _ => {
                    if let Some(count) = word
                        .strip_prefix(b"cpus=")
                        .and_then(|count| core::str::from_utf8(count).ok())
                        .and_then(|count| count.parse().ok())
                        .filter(|&count| count != 0)
                    {
                        options.cpus = Some(count);
                    }
                }
            }
        }
        options
    }
}
