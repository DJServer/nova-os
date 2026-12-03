use nova_abi::scrollback::{HISTORY_ROWS, Scrollback};

fn visible(history: &Scrollback) -> Vec<u8> {
    history.visible().map(|line| line[0]).collect()
}

#[test]
fn pages_clamp_and_preserve_the_live_lines() {
    let mut history = Scrollback::new(2);
    assert!(!history.page_up());
    history.live_line(0)[0] = b'a';
    history.live_line(1)[0] = b'b';
    for value in b"cde" {
        history.advance();
        history.live_line(1)[0] = *value;
    }

    assert_eq!(visible(&history), b"de");
    assert!(history.page_up());
    assert_eq!(visible(&history), b"bc");
    assert!(history.page_up());
    assert_eq!(visible(&history), b"ab");
    assert!(!history.page_up());
    assert!(history.page_down());
    assert_eq!(visible(&history), b"cd");
    assert!(history.end());
    assert_eq!(visible(&history), b"de");
    assert!(!history.page_down());
}

#[test]
fn reuses_only_the_oldest_line_when_full() {
    let mut history = Scrollback::new(2);
    history.live_line(0)[0] = 0;
    history.live_line(1)[0] = 1;
    let last = HISTORY_ROWS as u8 + 3;
    for value in 2..=last {
        history.advance();
        assert_eq!(history.live_line(1)[0], b' ');
        history.live_line(1)[0] = value;
    }
    assert_eq!(visible(&history), [last - 1, last]);
    while history.page_up() {}
    assert_eq!(visible(&history), [2, 3]);
    history.advance();
    assert!(!history.viewing_history());
    assert_eq!(visible(&history), [last, b' ']);
}
