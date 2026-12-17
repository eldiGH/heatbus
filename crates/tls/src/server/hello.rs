//! What a client says before its keys are agreed, checked before rustls
//! takes it apart.
//!
//! rustls unpacks every list of a `ClientHello` into the heap before it
//! checks anything, so a 10 KB hello with 5000 one-letter protocol names
//! asked for more than the board's whole TLS heap, and the allocator
//! panicked (found in review, 17.12.2026; anyone who reaches the port can
//! send it). Here each hello is walked where it lies, without the heap, and
//! refused where it is longer, or lists more, than any real client's.
//!
//! What comes encrypted is [`super::crypto`]'s to check, which opens it.

use core::fmt;

/// A record's header: its type, a version, its length.
const HEADER: usize = 5;
/// The record type of a handshake message in the clear.
const HANDSHAKE: u8 = 22;
/// The handshake message type of a `ClientHello`.
const CLIENT_HELLO: u8 = 1;

/// The longest hello taken, its record's header left out: a browser's, with
/// a post-quantum key share and an encrypted client hello, is about 2 KB.
pub const MAX_HELLO: usize = 4096 - HEADER;
/// The most cipher suites, groups or signature schemes: two bytes each,
/// four in the heap. OpenSSL with every suite allowed lists about 150.
pub const MAX_CODES: usize = 256;
/// The most extensions: browsers send under 20.
pub const MAX_EXTENSIONS: usize = 64;
/// The most entries of any other list, each of which takes a block of the
/// heap of its own: protocol names, key shares, authorities, sessions to
/// resume. Real clients send a handful.
pub const MAX_ENTRIES: usize = 16;

/// Why a hello was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not a whole `ClientHello` alone in its record. One split over
    /// records is legal, but no client does it below 16 KB.
    NotAHello,
    /// Longer than [`MAX_HELLO`].
    TooLong,
    /// A list with more entries than any client sends.
    TooMany,
    /// Its lengths do not fit each other.
    Malformed,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Refused::NotAHello => "no ClientHello",
            Refused::TooLong => "a ClientHello longer than any client's",
            Refused::TooMany => "a ClientHello that lists more than any client's",
            Refused::Malformed => "a malformed ClientHello",
        })
    }
}

impl core::error::Error for Refused {}

/// How much of `records`, received while the handshake runs and starting at
/// a record, rustls may see: everything but a hello still incomplete. Every
/// handshake message in the clear must be a hello (the first, or the second
/// after a retry), and is checked.
pub fn checked(records: &[u8]) -> Result<usize, Refused> {
    let mut at = 0;
    while let Some(&[typ, _, _, high, low]) = records.get(at..).and_then(<[u8]>::first_chunk::<HEADER>) {
        let len = usize::from(u16::from_be_bytes([high, low]));
        let end = at + HEADER + len;
        if typ == HANDSHAKE {
            if len > MAX_HELLO {
                return Err(Refused::TooLong);
            }
            let Some(message) = records.get(at + HEADER..end) else {
                return Ok(at);
            };
            check(message)?;
        } else if records.len() < end {
            break;
        }
        at = end;
    }
    // What is left is the start of a header, or of a record that is no
    // handshake message in the clear: rustls waits for the rest itself. A
    // header cut short is kept back, as it may be a hello's.
    Ok(if records.len() - at < HEADER { at } else { records.len() })
}

/// Check one handshake message, a hello.
fn check(message: &[u8]) -> Result<(), Refused> {
    let mut r = Reader(message);
    if r.u8() != Ok(CLIENT_HELLO) {
        return Err(Refused::NotAHello);
    }
    let len = usize::from(r.u8()?) << 16 | usize::from(r.u16()?);
    if len != r.0.len() {
        return Err(Refused::NotAHello);
    }
    // legacy_version and random, then legacy_session_id.
    r.take(2 + 32)?;
    r.list8()?;
    codes(&r.list16()?)?;
    // legacy_compression_methods.
    r.list8()?;
    if r.0.is_empty() {
        return Ok(());
    }
    let mut extensions = r.list16()?;
    let mut count = 0;
    while !extensions.0.is_empty() {
        count += 1;
        if count > MAX_EXTENSIONS {
            return Err(Refused::TooMany);
        }
        let typ = extensions.u16()?;
        extension(typ, extensions.list16()?)?;
    }
    if r.0.is_empty() { Ok(()) } else { Err(Refused::Malformed) }
}

/// Check the lists of an extension that rustls gives a block of the heap an
/// entry. Those it does not know it drops; the rest take no more than their
/// own bytes, or lists of up to 255 one-byte codes.
fn extension(typ: u16, mut body: Reader<'_>) -> Result<(), Refused> {
    match typ {
        // status_request: a type, then the responders' ids.
        5 => {
            body.u8()?;
            entries(body.list16()?, |r| r.list16().map(drop))
        }
        // supported_groups, signature_algorithms.
        10 | 13 => codes(&body.list16()?),
        // application_layer_protocol_negotiation.
        16 => entries(body.list16()?, |r| r.list8().map(drop)),
        // pre_shared_key: the identities, each with its age, and their binders.
        41 => {
            entries(body.list16()?, |r| r.list16().and_then(|_| r.take(4)).map(drop))?;
            entries(body.list16()?, |r| r.list8().map(drop))
        }
        // certificate_authorities.
        47 => entries(body.list16()?, |r| r.list16().map(drop)),
        // key_share: a group and a key each.
        51 => entries(body.list16()?, |r| r.u16().and_then(|_| r.list16()).map(drop)),
        _ => Ok(()),
    }
}

/// Check a list of two-byte codes.
const fn codes(list: &Reader<'_>) -> Result<(), Refused> {
    if list.0.len() > 2 * MAX_CODES { Err(Refused::TooMany) } else { Ok(()) }
}

/// Check a list whose entries `skip` reads one at a time.
fn entries<'a>(mut list: Reader<'a>, skip: impl Fn(&mut Reader<'a>) -> Result<(), Refused>) -> Result<(), Refused> {
    let mut count = 0;
    while !list.0.is_empty() {
        count += 1;
        if count > MAX_ENTRIES {
            return Err(Refused::TooMany);
        }
        skip(&mut list)?;
    }
    Ok(())
}

/// What is left of a message to read.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Refused> {
        let (taken, rest) = self.0.split_at_checked(n).ok_or(Refused::Malformed)?;
        self.0 = rest;
        Ok(taken)
    }

    fn u8(&mut self) -> Result<u8, Refused> {
        self.take(1).map(|b| b[0])
    }

    fn u16(&mut self) -> Result<u16, Refused> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }

    /// What a length of one byte before it spans.
    fn list8(&mut self) -> Result<Reader<'a>, Refused> {
        let n = self.u8()?;
        self.take(usize::from(n)).map(Reader)
    }

    /// What a length of two bytes before it spans.
    fn list16(&mut self) -> Result<Reader<'a>, Refused> {
        let n = self.u16()?;
        self.take(usize::from(n)).map(Reader)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::server::tests::client_config;
    use alloc::sync::Arc;
    use alloc::vec;
    use alloc::vec::Vec;
    use rustls::pki_types::ServerName;

    fn list16(body: &[u8]) -> Vec<u8> {
        let mut b = u16::try_from(body.len()).unwrap().to_be_bytes().to_vec();
        b.extend_from_slice(body);
        b
    }

    /// A hello in its record, with `suites` cipher suites and `extensions`.
    pub(crate) fn hello(suites: usize, extensions: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut body = vec![3, 3];
        body.extend([9; 32]);
        body.push(0);
        body.extend(list16(&[0x13, 0x01].repeat(suites)));
        body.extend([1, 0]);
        let mut all = Vec::new();
        for (typ, x) in extensions {
            all.extend(typ.to_be_bytes());
            all.extend(list16(x));
        }
        body.extend(list16(&all));
        let mut message = vec![CLIENT_HELLO, 0];
        message.extend(list16(&body));
        let mut record = vec![HANDSHAKE, 3, 1];
        record.extend(list16(&message));
        record
    }

    /// ALPN's extension with `n` names of one letter.
    pub(crate) fn names(n: usize) -> (u16, Vec<u8>) {
        (16, list16(&[1, b'a'].repeat(n)))
    }

    #[test]
    fn a_real_clients_hello_passes_whole_and_waits_until_it_is() {
        let name = ServerName::try_from("heatbus.example.test").unwrap();
        let mut client = rustls::ClientConnection::new(Arc::new(client_config()), name).unwrap();
        let mut hello = Vec::new();
        client.write_tls(&mut hello).unwrap();
        assert_eq!(checked(&hello), Ok(hello.len()));
        for cut in 0..hello.len() {
            assert_eq!(checked(&hello[..cut]), Ok(0), "cut at {cut} of {}", hello.len());
        }
    }

    #[test]
    fn a_hello_that_lists_thousands_of_names_is_refused() {
        // The one that took the network's core down.
        assert_eq!(checked(&hello(1, &[names(5000)])), Err(Refused::TooLong));
        assert_eq!(checked(&hello(1, &[names(1900)])), Err(Refused::TooMany));
        assert_eq!(checked(&hello(1, &[names(MAX_ENTRIES + 1)])), Err(Refused::TooMany));
        let most = hello(1, &[names(MAX_ENTRIES)]);
        assert_eq!(checked(&most), Ok(most.len()));
    }

    #[test]
    fn every_list_with_a_block_an_entry_is_counted() {
        for (typ, entry) in [(47, &[0, 1, 7][..]), (51, &[0x12, 0x34, 0, 1, 7])] {
            let many = hello(1, &[(typ, list16(&entry.repeat(MAX_ENTRIES + 1)))]);
            assert_eq!(checked(&many), Err(Refused::TooMany), "extension {typ}");
        }
        let mut status = vec![1];
        status.extend(list16(&[0, 1, 7].repeat(MAX_ENTRIES + 1)));
        assert_eq!(checked(&hello(1, &[(5, status)])), Err(Refused::TooMany));
        let psk = list16(&[0, 1, 7, 0, 0, 0, 0].repeat(MAX_ENTRIES + 1));
        assert_eq!(checked(&hello(1, &[(41, psk)])), Err(Refused::TooMany));
        assert_eq!(checked(&hello(MAX_CODES + 1, &[])), Err(Refused::TooMany));
        let codes = list16(&[0, 1].repeat(MAX_CODES + 1));
        assert_eq!(checked(&hello(1, &[(10, codes.clone())])), Err(Refused::TooMany));
        assert_eq!(checked(&hello(1, &[(13, codes)])), Err(Refused::TooMany));
        assert_eq!(checked(&hello(1, &vec![(0xFACE, vec![]); MAX_EXTENSIONS + 1])), Err(Refused::TooMany));
    }

    #[test]
    fn a_message_that_is_no_hello_or_is_split_is_refused() {
        // A certificate, whose entries rustls would unpack as well.
        assert_eq!(checked(&[HANDSHAKE, 3, 3, 0, 4, 11, 0, 0, 0]), Err(Refused::NotAHello));
        let mut split = hello(1, &[]);
        split.truncate(HEADER + 20);
        split[3..5].copy_from_slice(&[0, 20]);
        assert_eq!(checked(&split), Err(Refused::NotAHello));
        assert_eq!(checked(&[HANDSHAKE, 3, 3, 0, 0]), Err(Refused::NotAHello));
    }

    #[test]
    fn the_second_hello_after_a_retry_is_checked_too() {
        // A ChangeCipherSpec first, as clients send one between them.
        let mut flight = vec![20, 3, 3, 0, 1, 1];
        let first = flight.len();
        let good = hello(1, &[names(2)]);
        flight.extend(&good);
        assert_eq!(checked(&flight), Ok(flight.len()));
        assert_eq!(checked(&flight[..first + 100.min(good.len() - 1)]), Ok(first));
        flight.truncate(first);
        flight.extend(hello(1, &[names(100)]));
        assert_eq!(checked(&flight), Err(Refused::TooMany));
    }

    #[test]
    fn no_hello_however_broken_panics() {
        let good = hello(3, &[names(3), (51, list16(&[0, 23, 0, 1, 7])), (41, vec![0; 12])]);
        for at in 0..good.len() {
            for value in [0, 1, 0x7F, 0xFF] {
                let mut bad = good.clone();
                bad[at] = value;
                let _ = checked(&bad);
                let _ = checked(&bad[..at]);
            }
        }
    }
}
