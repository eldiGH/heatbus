//! SNTP (RFC 4330) for the root's clock (§8.1; owner, 15.12.2026: only
//! the root is trusted for the time, from SNTP or its admin page): the
//! request, and the time its reply gives.
//!
//! Sans-I/O: the platform sends [`request`] to the server's [`PORT`] over
//! UDP, notes its own milliseconds when it sent and when the reply came,
//! and hands the reply to [`utc_ms`], which checks it answers that request
//! and gives UTC as of the reply's arrival. The platform then sets the
//! clock with `Clock::set_ms`, and the time travels down the tree as any
//! other set does.

/// The NTP server's UDP port.
pub const PORT: u16 = 123;
/// An SNTP packet's length, without extensions.
pub const LEN: usize = 48;
/// How often the root asks: hourly, as the RTC holds the time in between
/// (a proposal; servers of the pool ask for no more than one a minute).
pub const INTERVAL_MS: u64 = 60 * 60 * 1_000;
/// How soon it asks again after a failure.
pub const RETRY_MS: u64 = 60 * 1_000;
/// How long it waits for a reply.
pub const TIMEOUT_MS: u64 = 5_000;

/// Seconds from NTP's epoch, 1900-01-01, to ours, 2000-01-01.
const NTP_2000_S: u64 = 3_155_673_600;
/// NTP seconds below this are taken as past 2036's rollover (era 1).
const ERA_1_BELOW: u32 = 0x8000_0000;

/// A client request, version 4, its transmit time `nonce`: a server copies
/// it into its reply's originate time, which ties the reply to the request.
pub fn request(nonce: u64) -> [u8; LEN] {
    let mut packet = [0; LEN];
    // Leap indicator 0, version 4, mode 3 (client).
    packet[0] = 0b00_100_011;
    packet[40..48].copy_from_slice(&nonce.to_be_bytes());
    packet
}

/// UTC as of `received_ms`, in ms since 2000-01-01 00:00, from `reply` to
/// the request with `nonce` sent at `sent_ms` (both on the platform's
/// clock): the server's transmit time plus half the network's delay. `None`
/// where the reply is not a server's valid answer to that request: too
/// short, not mode 4, unsynchronised (leap indicator 3, stratum 0 or past
/// 15), another request's, or with no transmit time.
pub fn utc_ms(reply: &[u8], nonce: u64, sent_ms: u64, received_ms: u64) -> Option<u64> {
    let reply: &[u8; LEN] = reply.get(..LEN)?.try_into().ok()?;
    let leap = reply[0] >> 6;
    let mode = reply[0] & 0b111;
    let stratum = reply[1];
    if mode != 4 || leap == 3 || !(1..=15).contains(&stratum) || timestamp(reply, 24) != nonce {
        return None;
    }
    let received = ms(timestamp(reply, 32))?;
    let transmitted = ms(timestamp(reply, 40))?;
    // The round trip, less the server's own time on the request.
    let delay = received_ms.checked_sub(sent_ms)?.saturating_sub(transmitted.saturating_sub(received));
    Some(transmitted + delay / 2)
}

/// The 64-bit timestamp at `at` in `packet`.
fn timestamp(packet: &[u8; LEN], at: usize) -> u64 {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&packet[at..at + 8]);
    u64::from_be_bytes(bytes)
}

/// An NTP timestamp as ms since 2000-01-01; `None` for 0 (no time) or one
/// before 2000.
fn ms(timestamp: u64) -> Option<u64> {
    if timestamp == 0 {
        return None;
    }
    let [s0, s1, s2, s3, f0, f1, f2, f3] = timestamp.to_be_bytes();
    let seconds = u32::from_be_bytes([s0, s1, s2, s3]);
    let fraction = u32::from_be_bytes([f0, f1, f2, f3]);
    let era = if seconds < ERA_1_BELOW { 1u64 << 32 } else { 0 };
    let since_2000 = (u64::from(seconds) + era).checked_sub(NTP_2000_S)?;
    Some(since_2000 * 1000 + ((u64::from(fraction) * 1000) >> 32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server's reply to `nonce`: it received at `t2` and sent at `t3`,
    /// NTP seconds and ms.
    fn reply(nonce: u64, t2: (u32, u32), t3: (u32, u32)) -> [u8; LEN] {
        let stamp = |(s, ms): (u32, u32)| (u64::from(s) << 32) | ((u64::from(ms) << 32) / 1000 + 1);
        let mut r = [0; LEN];
        r[0] = 0b00_100_100;
        r[1] = 2;
        r[24..32].copy_from_slice(&nonce.to_be_bytes());
        r[32..40].copy_from_slice(&stamp(t2).to_be_bytes());
        r[40..48].copy_from_slice(&stamp(t3).to_be_bytes());
        r
    }

    /// 2026-12-16 12:00:00 UTC in NTP seconds.
    const NOON: u32 = 4_006_411_200;
    /// The same in ms since 2000.
    const NOON_MS: u64 = (NOON as u64 - NTP_2000_S) * 1000;

    #[test]
    fn a_request_is_a_version_4_client_packet_carrying_its_nonce() {
        let r = request(0x0123_4567_89AB_CDEF);
        assert_eq!(r[0], 0x23);
        assert_eq!(&r[40..], &0x0123_4567_89AB_CDEFu64.to_be_bytes());
        assert!(r[1..40].iter().all(|&b| b == 0));
    }

    #[test]
    fn the_time_is_the_servers_plus_half_the_delay() {
        // Sent at 1000, back at 1080; the server held it 20 ms: 60 ms on
        // the network, 30 each way.
        let r = reply(7, (NOON, 0), (NOON, 20));
        assert_eq!(utc_ms(&r, 7, 1_000, 1_080), Some(NOON_MS + 20 + 30));
    }

    #[test]
    fn a_reply_to_another_request_or_from_no_good_server_is_refused() {
        let good = reply(7, (NOON, 0), (NOON, 1));
        assert_eq!(utc_ms(&good, 8, 0, 10), None, "another request's");
        assert_eq!(utc_ms(&good[..47], 7, 0, 10), None, "too short");
        let mut r = good;
        r[1] = 0;
        assert_eq!(utc_ms(&r, 7, 0, 10), None, "stratum 0, a kiss of death");
        let mut r = good;
        r[0] = 0b11_100_100;
        assert_eq!(utc_ms(&r, 7, 0, 10), None, "unsynchronised");
        let mut r = good;
        r[0] = 0b00_100_011;
        assert_eq!(utc_ms(&r, 7, 0, 10), None, "not a server's");
        let mut r = good;
        r[40..48].fill(0);
        assert_eq!(utc_ms(&r, 7, 0, 10), None, "no time");
        assert_eq!(utc_ms(&good, 7, 10, 0), None, "back before it went");
    }

    #[test]
    fn past_2036_the_seconds_roll_over_into_the_next_era() {
        // 2036-02-07 06:28:16 UTC is NTP 2^32: era 1, seconds 0; one second on.
        let r = reply(1, (1, 0), (1, 0));
        let expected = ((1u64 << 32) + 1 - NTP_2000_S) * 1000;
        assert_eq!(utc_ms(&r, 1, 0, 0), Some(expected));
    }
}
