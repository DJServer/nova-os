use nova_abi::{FRAME_SIZE, elf::USER_END, user::UserRange};

#[test]
fn ranges_stay_below_the_user_end() {
    assert!(UserRange::new(0x40_0000, 16).is_some());
    assert!(UserRange::new(USER_END - 1, 1).is_some());
    assert!(UserRange::new(USER_END - 1, 2).is_none());
    assert!(UserRange::new(USER_END, 0).is_none());
    assert!(UserRange::new(u64::MAX, 1).is_none());
    assert!(UserRange::new(u64::MAX - 3, 8).is_none());
    assert_eq!(UserRange::new(0x8000_0000, 0).map(UserRange::len), Some(0));
}

#[test]
fn pages_cover_the_range_exactly() {
    let range = UserRange::new(0x8000_0ff0, 0x2020).unwrap();
    let pages: Vec<_> = range.pages().collect();
    assert_eq!(
        pages,
        [
            (0x8000_0000, 0xff0, 0x10),
            (0x8000_1000, 0, FRAME_SIZE as usize),
            (0x8000_2000, 0, FRAME_SIZE as usize),
            (0x8000_3000, 0, 0x10),
        ]
    );
    assert_eq!(pages.iter().map(|page| page.2).sum::<usize>(), range.len());
    assert_eq!(UserRange::new(0x40_0000, 0).unwrap().pages().count(), 0);
    let aligned = UserRange::new(0x40_0000, FRAME_SIZE as usize).unwrap();
    assert_eq!(aligned.pages().collect::<Vec<_>>(), [(0x40_0000, 0, 4096)]);
}

#[test]
fn prefixes_and_skips_stay_inside() {
    let range = UserRange::new(0x1000, 10).unwrap();
    assert_eq!(range.prefix(4).unwrap().len(), 4);
    assert!(range.prefix(11).is_none());
    let rest = range.skip(4).unwrap();
    assert_eq!((rest.address(), rest.len()), (0x1004, 6));
    assert!(range.skip(11).is_none());
}
