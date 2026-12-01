#![no_std]

/// A Limine physical memory descriptor. Only type zero is immediately usable.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub base: u64,
    pub length: u64,
    pub kind: u64,
}

#[derive(Debug, PartialEq)]
pub struct Summary {
    pub entries: usize,
    pub usable_bytes: u64,
}

pub fn summarize(
    regions: impl IntoIterator<Item = Result<Region, &'static str>>,
) -> Result<Summary, &'static str> {
    let mut summary = Summary {
        entries: 0,
        usable_bytes: 0,
    };
    let mut usable_end = 0;
    for region in regions {
        let r = region?;
        let end = r
            .base
            .checked_add(r.length)
            .ok_or("physical range overflow")?;
        if r.length == 0 {
            return Err("empty descriptor");
        }
        if r.kind == 0 {
            if r.base < usable_end || !(r.base | r.length).is_multiple_of(4096) {
                return Err("unordered, overlapping or unaligned usable memory");
            }
            summary.usable_bytes += r.length; // Disjoint ranges fit below the checked final end.
            usable_end = end;
        }
        summary.entries += 1;
    }
    if summary.usable_bytes == 0 {
        return Err("no usable memory");
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn region(base: u64, length: u64) -> Result<Region, &'static str> {
        Ok(Region {
            base,
            length,
            kind: 0,
        })
    }
    #[test]
    fn rejects_invalid_extents() {
        for extent in [region(0, 0), region(1, 4096), region(u64::MAX, 1)] {
            assert!(summarize([extent]).is_err());
        }
        assert!(summarize([region(0, 8192), region(4096, 4096)]).is_err());
    }
}
