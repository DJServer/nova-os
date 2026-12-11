use nova_abi::text::{self, Decoder, REPLACEMENT};

fn decode(bytes: &[u8]) -> Vec<u8> {
    let mut cells = Vec::new();
    text::decode_all(bytes, |cell| cells.push(cell));
    cells
}

fn encode(cells: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; cells.len() * 2];
    let length = text::encode_all(cells, &mut bytes);
    bytes.truncate(length);
    bytes
}

#[test]
fn russian_letters_round_trip_between_utf8_and_cells() {
    let source = "Ёлка, ёж: Привет, мир! АЯая";
    let cells = decode(source.as_bytes());
    assert_eq!(cells.len(), source.chars().count());
    assert!(cells.iter().all(|&cell| text::is_printable(cell)));
    assert_eq!(cells[0], text::CAPITAL_YO);
    assert_eq!(cells[6], text::SMALL_YO);
    assert_eq!(encode(&cells), source.as_bytes());
    for character in source.chars() {
        let cell = text::cell(character).unwrap();
        assert_eq!(text::character(cell), Some(character));
    }
}

#[test]
fn characters_without_cells_and_bad_utf8_become_question_marks() {
    assert_eq!(decode("a€b😀".as_bytes()), b"a?b?");
    // A lone continuation byte, a cut character and an overlong form.
    assert_eq!(decode(b"x\x80y\xd0z\xc0\xafw\xd0"), b"x?y?z??w?");
    assert!(!text::is_printable(0x7f));
    assert!(!text::is_printable(0x80));
    assert_eq!(REPLACEMENT, b'?');
}

#[test]
fn the_decoder_joins_a_character_split_between_writes() {
    let mut decoder = Decoder::default();
    let mut cells = Vec::new();
    let bytes = "щ".as_bytes();
    decoder.push(bytes[0], &mut |cell| cells.push(cell));
    assert!(cells.is_empty());
    decoder.push(bytes[1], &mut |cell| cells.push(cell));
    assert_eq!(cells, [text::cell('щ').unwrap()]);
}

#[test]
fn encoding_stops_before_a_character_that_does_not_fit() {
    let cells = decode("aЖ".as_bytes());
    let mut bytes = [0; 2];
    assert_eq!(text::encode_all(&cells, &mut bytes), 1);
}

#[test]
fn every_russian_letter_has_a_glyph() {
    for cell in (0xc0..=0xff).chain([text::CAPITAL_YO, text::SMALL_YO]) {
        assert_ne!(nova_abi::glyphs::glyph(cell), [0; 7], "cell {cell:#x}");
    }
}
