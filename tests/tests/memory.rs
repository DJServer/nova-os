use nova_abi::{Region, Summary, summarize};

#[test]
fn accounts_only_immediately_usable_ranges() {
    let ranges = [
        (0, 4096, 1),
        (4096, 8192, 0),
        (12288, 4096, 5),
        (16384, 4096, 0),
        (20480, 4096, 99),
    ];
    let map = ranges.map(|(base, length, kind)| Ok(Region { base, length, kind }));
    assert_eq!(
        summarize(map),
        Ok(Summary {
            entries: 5,
            usable_bytes: 12288
        })
    );
    assert_eq!(
        summarize([map[1], Err("invalid descriptor pointer")]),
        Err("invalid descriptor pointer")
    );
}
