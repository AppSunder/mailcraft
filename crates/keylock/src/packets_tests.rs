// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::packets::Reader;

fn read_all(bytes: &[u8], partial: bool) -> Result<Vec<(u8, usize)>, &'static str> {
    let allow: fn(u8) -> bool = if partial { |_| true } else { |_| false };
    let mut reader = Reader::new(bytes, allow);
    let mut out = vec![];
    while let Some(p) = reader.next_packet() {
        let p = p?;
        out.push((p.tag, p.content.len()));
    }
    Ok(out)
}

#[test]
fn the_three_definite_lengths() {
    // One octet (RFC 9580 §4.2.1.1), two octets (§4.2.1.2), five octets (§4.2.1.3).
    let mut bytes = vec![0xc2, 3, 1, 2, 3];
    bytes.extend_from_slice(&[0xc2, 192, 0]);
    bytes.extend(std::iter::repeat_n(0, 192));
    bytes.extend_from_slice(&[0xc2, 0xff, 0, 0, 0, 2, 9, 9]);
    assert_eq!(read_all(&bytes, false), Ok(vec![(2, 3), (2, 192), (2, 2)]));
}

#[test]
fn bad_framing_is_refused_without_panicking() {
    assert!(read_all(&[0x02], false).is_err()); // no high bit
    assert!(read_all(&[0x88, 1, 0], false).is_err()); // legacy format
    assert!(read_all(&[0xc2, 5, 1], false).is_err()); // runs past the end
    assert!(read_all(&[0xc2], false).is_err()); // no length
    assert!(read_all(&[0xc2, 0xff, 0xff, 0xff, 0xff, 0xff], false).is_err()); // huge length
    let mut partial = vec![0xd2, 0xe9]; // a whole packet: a part of 512 bytes, then a last one of 1
    partial.extend(std::iter::repeat_n(0, 512));
    partial.extend_from_slice(&[1, 0]);
    assert_eq!(read_all(&partial, true), Ok(vec![(18, 512)])); // its first part, where allowed
    assert!(read_all(&partial, false).is_err()); // and refused where not
    assert!(read_all(&[0xd2, 0xe0, 0], true).is_err()); // a first part of 1 byte
    let mut endless = vec![0xd2, 0xe9];
    endless.extend(std::iter::repeat_n(0, 512));
    assert!(read_all(&endless, true).is_err()); // partial parts with no last part
    for b in 0..=255u8 {
        for c in 0..=255u8 {
            let _ = read_all(&[b, c, 0, 0], true);
        }
    }
}
