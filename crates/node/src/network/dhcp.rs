//! The NTP server the network's DHCP server advertises (RFC 2132 option
//! 42), asked for with a DHCPINFORM (RFC 2131 §3.4; owner, 16.12.2026: a
//! local NTP server the DHCP server names is to be used without writing it
//! into the coordinator, as internet access may be closed to it).
//!
//! The platform's DHCP client (embassy-net's) takes the address but
//! neither asks for option 42 nor shows it, and it takes every reply sent
//! to the client port. So once it has an address the platform sends
//! [`inform`] from UDP port [`CLIENT_PORT`] to the broadcast address's
//! [`SERVER_PORT`], catches the server's DHCPACK on a raw IPv4 socket,
//! which sees every packet before the DHCP client does, and hands it to
//! [`udp_payload`] and [`ntp_server`].
//!
//! Sans-I/O: bytes in, bytes out.

/// The DHCP server's UDP port.
pub const SERVER_PORT: u16 = 67;
/// The DHCP client's UDP port.
pub const CLIENT_PORT: u16 = 68;
/// A DHCPINFORM's length: BOOTP's minimum message.
pub const LEN: usize = 300;
/// How long the platform waits for the server's reply, ms.
pub const TIMEOUT_MS: u64 = 2_000;

/// Where the options start: after the fixed fields and the magic cookie.
const OPTIONS: usize = 240;
/// DHCP's magic cookie, before the options.
const COOKIE: [u8; 4] = [99, 130, 83, 99];
/// Option codes (RFC 2132).
const PAD: u8 = 0;
const NTP_SERVERS: u8 = 42;
const MESSAGE_TYPE: u8 = 53;
const PARAMETERS: u8 = 55;
const CLIENT_ID: u8 = 61;
const END: u8 = 255;
/// Message types.
const ACK: u8 = 5;
const INFORM: u8 = 8;
/// UDP's protocol number in an IPv4 header.
const UDP: u8 = 17;

/// A DHCPINFORM with transaction id `xid` from the client with hardware
/// address `mac` and IPv4 address `address`, asking for the NTP servers.
pub fn inform(xid: u32, mac: [u8; 6], address: [u8; 4]) -> [u8; LEN] {
    let mut m = [0; LEN];
    // BOOTREQUEST, Ethernet, 6-byte addresses, no hops.
    m[..4].copy_from_slice(&[1, 1, 6, 0]);
    m[4..8].copy_from_slice(&xid.to_be_bytes());
    m[12..16].copy_from_slice(&address);
    m[28..34].copy_from_slice(&mac);
    m[236..OPTIONS].copy_from_slice(&COOKIE);
    let options =
        [[MESSAGE_TYPE, 1, INFORM].as_slice(), &[CLIENT_ID, 7, 1], &mac, &[PARAMETERS, 1, NTP_SERVERS], &[END]];
    let mut at = OPTIONS;
    for part in options {
        m[at..at + part.len()].copy_from_slice(part);
        at += part.len();
    }
    m
}

/// The UDP payload of `packet`, an IPv4 packet, where it is a datagram
/// from the DHCP server's port to the client's.
pub fn udp_payload(packet: &[u8]) -> Option<&[u8]> {
    let header = usize::from(packet.first()? & 0x0F) * 4;
    if packet.first()? >> 4 != 4 || header < 20 || *packet.get(9)? != UDP {
        return None;
    }
    let udp = packet.get(header..)?;
    let port = |at: usize| Some(u16::from_be_bytes([*udp.get(at)?, *udp.get(at + 1)?]));
    if port(0)? != SERVER_PORT || port(2)? != CLIENT_PORT {
        return None;
    }
    let len = usize::from(port(4)?);
    udp.get(8..len.max(8))
}

/// The first NTP server of `reply`, where it is the DHCPACK to the
/// request with `xid` and names one.
pub fn ntp_server(reply: &[u8], xid: u32) -> Option<[u8; 4]> {
    if reply.len() < OPTIONS || reply[0] != 2 || reply[4..8] != xid.to_be_bytes() || reply[236..OPTIONS] != COOKIE {
        return None;
    }
    let (mut ack, mut server) = (false, None);
    let mut at = OPTIONS;
    while let Some(&code) = reply.get(at) {
        match code {
            END => break,
            PAD => at += 1,
            _ => {
                let len = usize::from(*reply.get(at + 1)?);
                let value = reply.get(at + 2..at + 2 + len)?;
                match code {
                    MESSAGE_TYPE => ack = value == [ACK],
                    NTP_SERVERS if len >= 4 && len % 4 == 0 => {
                        server = Some([value[0], value[1], value[2], value[3]]);
                    }
                    _ => {}
                }
                at += 2 + len;
            }
        }
    }
    server.filter(|_| ack)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [0x2c, 0xcf, 0x67, 1, 2, 3];
    const ME: [u8; 4] = [10, 0, 0, 7];

    /// A server's reply to `xid`: a BOOTREPLY with `options`.
    fn reply(xid: u32, options: &[u8]) -> Vec<u8> {
        let mut m = vec![0; OPTIONS];
        m[0] = 2;
        m[4..8].copy_from_slice(&xid.to_be_bytes());
        m[236..OPTIONS].copy_from_slice(&COOKIE);
        m.extend_from_slice(options);
        m
    }

    #[test]
    fn an_inform_asks_for_the_ntp_servers_from_our_address() {
        let m = inform(0x1234_5678, MAC, ME);
        assert_eq!(&m[..8], &[1, 1, 6, 0, 0x12, 0x34, 0x56, 0x78]);
        assert_eq!(&m[12..16], &ME, "ciaddr: the server answers it there");
        assert_eq!(&m[28..34], &MAC);
        assert_eq!(&m[236..240], &COOKIE);
        assert_eq!(&m[240..243], &[MESSAGE_TYPE, 1, INFORM]);
        assert_eq!(&m[243..252], &[CLIENT_ID, 7, 1, 0x2c, 0xcf, 0x67, 1, 2, 3]);
        assert_eq!(&m[252..256], &[PARAMETERS, 1, NTP_SERVERS, END]);
    }

    #[test]
    fn the_first_ntp_server_of_the_ack_to_our_inform_is_taken() {
        let ack = reply(
            7,
            &[PAD, MESSAGE_TYPE, 1, ACK, 1, 4, 255, 255, 255, 0, NTP_SERVERS, 8, 10, 0, 0, 1, 10, 0, 0, 2, END],
        );
        assert_eq!(ntp_server(&ack, 7), Some([10, 0, 0, 1]));
        assert_eq!(ntp_server(&ack, 8), None, "another request's");
        let nak = reply(7, &[MESSAGE_TYPE, 1, 6, NTP_SERVERS, 4, 10, 0, 0, 1, END]);
        assert_eq!(ntp_server(&nak, 7), None, "not an ACK");
        let none = reply(7, &[MESSAGE_TYPE, 1, ACK, END]);
        assert_eq!(ntp_server(&none, 7), None, "no NTP server advertised");
    }

    #[test]
    fn a_truncated_or_malformed_reply_is_no_answer() {
        let ack = reply(7, &[MESSAGE_TYPE, 1, ACK, NTP_SERVERS, 8, 10, 0, 0, 1]);
        assert_eq!(ntp_server(&ack, 7), None, "the option runs past the end");
        assert_eq!(ntp_server(&ack[..100], 7), None);
        let odd = reply(7, &[MESSAGE_TYPE, 1, ACK, NTP_SERVERS, 3, 10, 0, 0, END]);
        assert_eq!(ntp_server(&odd, 7), None);
    }

    #[test]
    fn only_a_datagram_from_the_servers_port_to_the_clients_is_unwrapped() {
        let payload = [1, 2, 3];
        let packet = |protocol: u8, from: u16, to: u16| {
            let mut p = vec![0x45, 0, 0, 0, 0, 0, 0, 0, 64, protocol, 0, 0, 10, 0, 0, 1, 10, 0, 0, 7];
            p.extend_from_slice(&from.to_be_bytes());
            p.extend_from_slice(&to.to_be_bytes());
            p.extend_from_slice(&11u16.to_be_bytes());
            p.extend_from_slice(&[0, 0]);
            p.extend_from_slice(&payload);
            p
        };
        assert_eq!(udp_payload(&packet(UDP, 67, 68)), Some(payload.as_slice()));
        assert_eq!(udp_payload(&packet(UDP, 123, 68)), None);
        assert_eq!(udp_payload(&packet(UDP, 67, 69)), None);
        assert_eq!(udp_payload(&packet(6, 67, 68)), None, "TCP");
        assert_eq!(udp_payload(&[0x45, 0]), None);
    }
}
