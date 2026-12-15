use nova_abi::objects::{GRANT_FIRST, LEAVES, grant_base};
use nova_abi::{
    domains::MAX_DOMAINS,
    objects::{
        Filled, MAX_BUFFERS, MAX_MAILBOXES, MAX_TASKS, PAGES, TABLE_PAGES, buffer_page,
        domain_page, mailbox_page, table_page, task_page,
    },
};

#[test]
fn object_kinds_take_disjoint_pages_of_the_region() {
    let mut owner = vec![None; PAGES];
    type Page = fn(usize) -> Option<usize>;
    let kinds: [(&str, usize, Page); 5] = [
        ("domain", MAX_DOMAINS, domain_page),
        ("task", MAX_TASKS, task_page),
        ("table", TABLE_PAGES, table_page),
        ("buffer", MAX_BUFFERS, buffer_page),
        ("mailbox", MAX_MAILBOXES, mailbox_page),
    ];
    for (kind, count, page) in kinds {
        for slot in 0..count {
            let page = page(slot).unwrap_or_else(|| panic!("{kind} {slot} has no page"));
            assert!(page < PAGES, "{kind} {slot} is outside the region");
            assert_eq!(owner[page].replace(kind), None, "page {page} is shared");
        }
        assert_eq!(page(count), None, "{kind} {count} is past its range");
        assert_eq!(page(usize::MAX), None);
    }
    for record in buffer_page(0).unwrap()..GRANT_FIRST {
        for leaf in 0..LEAVES {
            assert_eq!(owner[grant_base(record) + leaf].replace("grant"), None);
        }
    }
    assert!(
        owner.iter().all(Option::is_some),
        "a page belongs to nobody"
    );
    assert_eq!(
        (MAX_TASKS, TABLE_PAGES, MAX_BUFFERS, MAX_MAILBOXES, PAGES),
        (1280, 1280, 512, 512, 25088)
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
