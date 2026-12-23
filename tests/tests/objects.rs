use nova_abi::objects::{
    Filled, LEAVES, Layout, MAX_BUFFERS, MAX_DOMAINS, MAX_MAILBOXES, MAX_TASKS,
};

#[test]
fn boot_layout_separates_records_and_grants_at_every_size() {
    for units in 4..=12 {
        let layout = Layout::for_frames(units * 8192);
        assert_eq!(Layout::from_units(layout.units()), layout);
        let mut offset = 0;
        type Resolve = fn(Layout, usize) -> Option<usize>;
        let ranges: [(usize, Resolve); 5] = [
            (layout.domains(), Layout::domain_page),
            (layout.tasks(), Layout::task_page),
            (layout.tasks(), Layout::table_page),
            (layout.buffers(), Layout::buffer_page),
            (layout.mailboxes(), Layout::mailbox_page),
        ];
        for (count, page) in ranges {
            for slot in 0..count {
                assert_eq!(page(layout, slot), Some(offset));
                offset += 1;
            }
            assert_eq!(page(layout, count), None);
            assert_eq!(page(layout, usize::MAX), None);
        }
        assert_eq!(offset, layout.grant_first());
        for record in layout.buffer_page(0).unwrap()..layout.grant_first() {
            assert_eq!(layout.grant_base(record), offset);
            offset += layout.leaves();
        }
        assert_eq!(offset, layout.pages());
        assert_eq!(offset.div_ceil(512), layout.tables());
        assert!(layout.tables() + 3 <= 512);
        assert_eq!(layout.leaves() * 64, layout.tasks());
    }
}

#[test]
fn boot_geometry_covers_small_machines_and_bounds_the_window() {
    let base = Layout::for_frames(32768);
    assert_eq!(Layout::for_frames(1), base);
    assert_eq!(
        (
            base.tasks(),
            base.domains(),
            base.mailboxes(),
            base.buffers(),
            base.pages()
        ),
        (1280, 1024, 512, 512, 25088)
    );
    assert_eq!(Layout::for_frames(32769).tasks(), 1600);
    let large = Layout::for_frames(u64::MAX);
    assert_eq!(
        (
            large.tasks(),
            large.domains(),
            large.buffers(),
            large.mailboxes(),
            large.leaves()
        ),
        (MAX_TASKS, MAX_DOMAINS, MAX_BUFFERS, MAX_MAILBOXES, LEAVES)
    );
}

#[test]
fn filled_slots_fill_and_empty_once() {
    let mut filled = Filled::<{ MAX_BUFFERS / 64 }>::new();
    assert_eq!(Filled::<{ MAX_BUFFERS / 64 }>::SLOTS, MAX_BUFFERS);
    assert!(filled.is_empty());
    assert_eq!(filled.first_empty(), Some(0));
    for slot in 0..MAX_BUFFERS {
        assert_eq!(filled.first_empty(), Some(slot));
        assert!(filled.fill(slot));
    }
    assert_eq!(filled.first_empty(), None);
    assert_eq!(filled.len(), MAX_BUFFERS);
    assert!(!filled.fill(7), "a filled slot fills again");
    assert!(!filled.fill(MAX_BUFFERS), "a slot past the set fills");
    assert!(filled.empty(130));
    assert!(filled.empty(65));
    assert!(!filled.empty(65), "an empty slot empties again");
    assert!(!filled.empty(MAX_BUFFERS));
    assert!(!filled.contains(MAX_BUFFERS));
    assert_eq!(filled.first_empty(), Some(65));
    assert_eq!(filled.len(), MAX_BUFFERS - 2);
    assert_eq!(filled.iter().take(66).last(), Some(66));
    for slot in 0..MAX_BUFFERS {
        filled.empty(slot);
    }
    assert!(filled.is_empty());
    assert_eq!(filled.iter().next(), None);
    assert!(filled.fill(0) && filled.fill(1) && filled.fill(3));
    assert_eq!(filled.iter_empty().take(2).collect::<Vec<_>>(), [2, 4]);
    assert_eq!(filled.iter_empty().count(), MAX_BUFFERS - 3);
}
