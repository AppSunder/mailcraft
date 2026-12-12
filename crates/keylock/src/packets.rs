// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! OpenPGP packet framing (RFC 9580 §4.2), read here so that the profile and header checks look
//! at every packet's type, version and algorithm before rPGP parses anything. Only the OpenPGP
//! packet format (§4.2.1) is read: everything this crate writes uses it, and a legacy-format
//! header (§4.2.2) is refused. One pass over the input, no allocation, no panics.

/// Packet type ids (RFC 9580 §5).
pub(crate) mod tag {
    pub const PKESK: u8 = 1;
    pub const SIGNATURE: u8 = 2;
    pub const SKESK: u8 = 3;
    pub const SECRET_KEY: u8 = 5;
    pub const PUBLIC_KEY: u8 = 6;
    pub const SECRET_SUBKEY: u8 = 7;
    pub const MARKER: u8 = 10;
    pub const LITERAL: u8 = 11;
    pub const USER_ID: u8 = 13;
    pub const PUBLIC_SUBKEY: u8 = 14;
    pub const USER_ATTRIBUTE: u8 = 17;
    pub const SEIPD: u8 = 18;
    pub const PADDING: u8 = 21;
}

/// One packet. `content` is the whole body, or for a body in partial lengths its first part (at least
/// 512 bytes, §4.2.1.4).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Packet<'a> {
    pub tag: u8,
    pub content: &'a [u8],
}

/// Reads packets one after another. Partial body lengths are allowed only where
/// `allow_partial` says (the encrypted data packet of a message), never in a key.
pub(crate) struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    allow_partial: fn(u8) -> bool,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8], allow_partial: fn(u8) -> bool) -> Reader<'a> {
        Reader { buf, pos: 0, allow_partial }
    }

    /// Where the next packet starts.
    #[cfg(test)]
    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn at_end(&self) -> bool {
        self.pos >= self.buf.len()
    }

    /// The next packet, `None` at the end, or why the framing is wrong.
    pub fn next_packet(&mut self) -> Option<Result<Packet<'a>, &'static str>> {
        if self.at_end() {
            return None;
        }
        Some(self.read())
    }

    fn byte(&mut self) -> Result<u8, &'static str> {
        let b = *self.buf.get(self.pos).ok_or("a packet header runs past the end")?;
        self.pos = self.pos.saturating_add(1);
        Ok(b)
    }

    fn read(&mut self) -> Result<Packet<'a>, &'static str> {
        let ctb = self.byte()?;
        if ctb & 0x80 == 0 {
            return Err("a packet header without its high bit");
        }
        if ctb & 0x40 == 0 {
            return Err("a legacy-format packet header");
        }
        let tag = ctb & 0x3f;
        let mut length = self.length()?;
        match length {
            Length::Full(n) => {
                let body = self.take(n)?;
                Ok(Packet { tag, content: body })
            }
            Length::Partial(n) => {
                if !(self.allow_partial)(tag) {
                    return Err("a partial body length where none is allowed");
                }
                if n < 512 {
                    return Err("a first partial body length under 512 bytes");
                }
                let body = self.take(n)?;
                // The rest of the body: more partial parts, then one definite length.
                loop {
                    length = self.length()?;
                    match length {
                        Length::Partial(n) => {
                            self.take(n)?;
                        }
                        Length::Full(n) => {
                            self.take(n)?;
                            break;
                        }
                    }
                }
                Ok(Packet { tag, content: body })
            }
        }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        let end = self.pos.checked_add(n).ok_or("a packet length overflows")?;
        let body = self.buf.get(self.pos..end).ok_or("a packet runs past the end")?;
        self.pos = end;
        Ok(body)
    }

    /// RFC 9580 §4.2.1.
    fn length(&mut self) -> Result<Length, &'static str> {
        let first = self.byte()?;
        match first {
            0..=191 => Ok(Length::Full(usize::from(first))),
            192..=223 => {
                let second = self.byte()?;
                Ok(Length::Full(((usize::from(first) - 192) << 8) + usize::from(second) + 192))
            }
            224..=254 => Ok(Length::Partial(1usize << (first & 0x1f))),
            255 => {
                let mut n: u32 = 0;
                for _ in 0..4 {
                    n = (n << 8) | u32::from(self.byte()?);
                }
                usize::try_from(n).map(Length::Full).map_err(|_| "a packet length overflows")
            }
        }
    }
}

enum Length {
    Full(usize),
    Partial(usize),
}

/// The fields of a v6 key packet's header (RFC 9580 §5.5.2): version, creation time, algorithm.
pub(crate) fn key_version_and_algorithm(body: &[u8]) -> Option<(u8, u8)> {
    Some((*body.first()?, *body.get(5)?))
}

/// The fields of a v6 signature packet's header (RFC 9580 §5.2.3): version, type, public-key
/// algorithm, hash algorithm.
pub(crate) fn signature_header(body: &[u8]) -> Option<(u8, u8, u8, u8)> {
    Some((*body.first()?, *body.get(1)?, *body.get(2)?, *body.get(3)?))
}
