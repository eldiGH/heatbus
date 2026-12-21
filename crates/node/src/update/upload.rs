//! A release uploaded through the admin page (§4.9, §12.7; a proposal,
//! 21.12.2026): the root takes it into the same partition, through the
//! same [`Receiver`], as one its parent's line brings, and boots it alike.
//!
//! What is uploaded is the release file ([`file_head`]): the signature
//! file's text ([`Signed`]), a blank line, then the image exactly as sent
//! (flagged for try before you buy and padded, `image::Image`), so that
//! the root stores the bytes as they come and their SHA-256 is the signed
//! one. One file, so that nobody pairs an image with another's signature.
//!
//! Two things differ from the line's transfer:
//!
//! - **the bytes come on another core than the flash is written from** (on
//!   the RP2350 only core 0 may write it, and the network runs on core 1).
//!   So the network's side only gathers them in the receiver's two sectors
//!   ([`Receiver::take_upload`]), as many as there is room for, and the
//!   bus's side writes a sector whenever its ports are idle
//!   ([`Receiver::write_upload`]);
//! - **the signature is checked before the transfer begins, outside the
//!   receiver** ([`Checked`]), so that its 90 ms fall on the network's core
//!   and hold nobody up. A transfer begins only with a [`Checked`] release.
//!
//! The platform's contract, the network's side: read the file's head and
//! check it ([`Checked::read`]); where the line is bringing an image
//! ([`Receiver::line_transfer`]), see for a second whether it moves; then
//! [`Receiver::begin_upload`], [`Receiver::take_upload`] with all that
//! follows, and [`Receiver::upload_ready`] until it says so; answer; then
//! [`Receiver::apply_upload`]. Whatever ends it early calls
//! [`Receiver::abort_upload`]. The bus's side: [`Receiver::write_upload`]
//! while [`Receiver::upload_due`] and the ports are idle, and
//! [`Receiver::take_apply`].

use core::fmt;

use heatbus_registers::enums::{UpdateError, UpdateState};
use sha2::Digest;

use super::signature::{Checker, ParseError, Signed};
use super::{Announced, Partition, Receiver, SECTOR};

/// The longest head of a release file: the signature's text and the blank
/// line after it.
pub const MAX_HEAD: usize = 288;

/// Why a release uploaded was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Refused {
    /// The file does not begin as a release file does.
    NotRelease,
    /// The file is longer or shorter than its head says.
    Length,
    /// The signature is not the release key's.
    Signature,
    /// The image does not fit the partition, or the board has none.
    TooLarge,
    /// The root still tries the image it runs.
    Trial,
    /// Another image is on its way, over the line or from another page.
    Busy,
    /// Another transfer took this one's place, or it was called off.
    Overtaken,
    /// The bytes are not those signed.
    Damaged,
    /// The flash did not take the image.
    Flash,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

impl core::error::Error for Refused {}

impl Refused {
    /// Why, as the page shows it.
    pub const fn reason(self) -> &'static str {
        match self {
            Refused::NotRelease => "this is not a heatbus release file",
            Refused::Length => "the release file is not whole",
            Refused::Signature => "the release is not signed with the release key",
            Refused::TooLarge => "the release does not fit the coordinator's flash",
            Refused::Trial => "the coordinator is still trying the release it runs: wait a minute",
            Refused::Busy => "the coordinator is already receiving a release",
            Refused::Overtaken => "another release took this one's place",
            Refused::Damaged => "the release arrived damaged",
            Refused::Flash => "the coordinator's flash did not take the release",
        }
    }
}

/// The head of a release file whose first bytes are `bytes`: what is
/// signed, and where the image begins; `None` while more of it is needed.
pub fn file_head(bytes: &[u8]) -> Result<Option<(Signed, usize)>, ParseError> {
    let within = &bytes[..bytes.len().min(MAX_HEAD)];
    let Some(end) = within.windows(2).position(|w| w == b"\n\n") else {
        return if bytes.len() < MAX_HEAD { Ok(None) } else { Err(ParseError::Header) };
    };
    let text = core::str::from_utf8(&within[..end]).map_err(|_| ParseError::Header)?;
    Ok(Some((Signed::parse(text)?, end + 2)))
}

/// A release whose signature was checked: what [`Receiver::begin_upload`]
/// begins, and nothing else does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked(Announced);

impl Checked {
    /// The release whose file begins with `bytes`, its signature checked
    /// with `checker`, and where its image begins; `None` while more of the
    /// head is needed.
    pub fn read(bytes: &[u8], checker: &dyn Checker) -> Result<Option<(Checked, usize)>, Refused> {
        let Some((signed, len)) = file_head(bytes).map_err(|_| Refused::NotRelease)? else { return Ok(None) };
        if !checker.signed(&signed.image, &signed.signature) {
            return Err(Refused::Signature);
        }
        Ok(Some((Checked(signed.image), len)))
    }

    /// The image signed.
    pub const fn image(&self) -> &Announced {
        &self.0
    }

    /// Refuse a file of `file` bytes, `head` of them its head, which is not
    /// as long as its image needs.
    pub fn whole(&self, head: usize, file: usize) -> Result<(), Refused> {
        let image = file.checked_sub(head).and_then(|n| u32::try_from(n).ok());
        if image == Some(self.0.size) { Ok(()) } else { Err(Refused::Length) }
    }
}

/// An upload under way: which of the receiver's transfers it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ticket(u32);

impl Receiver {
    /// The bytes received of an image the line is bringing, or began to and
    /// left; `None` where it brings none. A sender that went away never
    /// says so: whoever finds one looks again after a second, and passes
    /// what it saw first to [`Receiver::begin_upload`].
    pub fn line_transfer(&self) -> Option<u32> {
        (self.state == UpdateState::Receiving && !self.uploading).then_some(self.received)
    }

    /// Whether `release` could begin now: as [`Receiver::begin_upload`],
    /// beginning nothing.
    pub fn may_upload(&self, release: &Checked, capacity: u32, stalled: Option<u32>) -> Result<(), Refused> {
        let size = release.0.size;
        if self.trial {
            return Err(Refused::Trial);
        }
        if size == 0 || !size.is_multiple_of(2) || size > capacity {
            return Err(Refused::TooLarge);
        }
        let line = self.line_transfer();
        if self.uploading || line.is_some() && line != stalled {
            return Err(Refused::Busy);
        }
        Ok(())
    }

    /// Begin taking `release` into a partition of `capacity` bytes. A
    /// transfer of the line's is overtaken only where it still stands at
    /// `stalled`, the bytes it had a second ago; another upload never is.
    pub fn begin_upload(&mut self, release: &Checked, capacity: u32, stalled: Option<u32>) -> Result<Ticket, Refused> {
        self.may_upload(release, capacity, stalled)?;
        self.begin(release.0);
        self.uploading = true;
        Ok(Ticket(self.transfers))
    }

    /// Take what there is room for of `bytes`, the image's next: how many.
    /// None where both sectors wait to be written.
    pub fn take_upload(&mut self, ticket: Ticket, bytes: &[u8]) -> Result<usize, Refused> {
        if self.upload_ready(ticket)? {
            return Err(Refused::Length);
        }
        let gathered = self.received - self.written;
        let room = (2 * SECTOR - gathered).min(self.transfer.size - self.received);
        let n = bytes.len().min(usize::try_from(room).unwrap_or(usize::MAX));
        if n > 0 {
            self.gather(&bytes[..n]);
            self.hasher.update(&bytes[..n]);
        }
        Ok(n)
    }

    /// Whether the image of `ticket` is whole in flash and checked; `Err`
    /// once it cannot be any more.
    pub fn upload_ready(&self, ticket: Ticket) -> Result<bool, Refused> {
        if ticket.0 != self.transfers {
            return Err(Refused::Overtaken);
        }
        match self.state {
            UpdateState::Receiving => Ok(false),
            UpdateState::Ready => Ok(true),
            UpdateState::Failed if self.error == UpdateError::Hash => Err(Refused::Damaged),
            UpdateState::Failed => Err(Refused::Flash),
            UpdateState::Idle | UpdateState::Trial => Err(Refused::Overtaken),
        }
    }

    /// Whether a sector of an upload waits to be written: a full one, or
    /// the image's last.
    pub const fn upload_due(&self) -> bool {
        let gathered = self.received - self.written;
        self.uploading && (gathered >= SECTOR || gathered > 0 && self.received == self.transfer.size)
    }

    /// Write the oldest sector gathered of an upload, where one is due: the
    /// device stalls for about 40 ms, so only while its ports are idle.
    /// With the last one the image is checked, and ready or failed.
    pub fn write_upload(&mut self, partition: &mut impl Partition) {
        if !self.upload_due() {
            return;
        }
        if self.write_sector(partition).is_err() {
            self.fail(UpdateError::Flash);
        } else if self.written == self.transfer.size {
            self.check_hash();
        }
    }

    /// Boot the image of `ticket`, where it is ready: [`Receiver::take_apply`]
    /// says so next.
    pub fn apply_upload(&mut self, ticket: Ticket) -> Result<(), Refused> {
        if !self.upload_ready(ticket)? {
            return Err(Refused::Length);
        }
        self.apply = true;
        Ok(())
    }

    /// Drop the upload under way, whoever sends it: `false` where there is
    /// none, or its image is whole already and about to be booted. The
    /// user's stop is told so, not by its connection's end alone: what the
    /// browser, the network or a proxy holds of the file still arrives, and
    /// may be all of it (tried in a browser, 21.12.2026).
    pub const fn stop_upload(&mut self) -> bool {
        let stopped = self.uploading;
        if stopped {
            self.state = UpdateState::Idle;
            self.uploading = false;
        }
        stopped
    }

    /// Drop the upload of `ticket`, where it is still under way or waits to
    /// be booted: its sender went away.
    pub fn abort_upload(&mut self, ticket: Ticket) {
        if self.upload_ready(ticket).is_ok() {
            self.state = UpdateState::Idle;
            self.uploading = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::PartitionError;
    use super::super::signature::tests::TestKey;
    use super::super::tests::{Device, Ram};
    use super::*;
    use heatbus_registers::enums::UpdateControl;
    use heatbus_registers::update as up;
    use sha2::Sha256;

    const CAPACITY: u32 = 64 * 1024;

    fn image(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 + i / 256).to_le_bytes()[0]).collect()
    }

    fn announce(image: &[u8]) -> Announced {
        Announced { size: u32::try_from(image.len()).unwrap(), version: 0x0080, sha256: Sha256::digest(image).into() }
    }

    /// `image`'s release file, signed with `key`.
    fn file(image: &[u8], key: &TestKey) -> Vec<u8> {
        let announced = announce(image);
        let head = Signed { image: announced, signature: key.sign(&announced) };
        [format!("{head}\n").as_bytes(), image].concat()
    }

    fn checked(image: &[u8]) -> Checked {
        let key = TestKey::new(3);
        Checked::read(&file(image, &key), &key).unwrap().unwrap().0
    }

    #[test]
    fn a_release_files_head_is_read_once_it_is_whole() {
        let key = TestKey::new(3);
        let img = image(600);
        let file = file(&img, &key);
        let head = file.len() - img.len();
        for n in [0, 5, 100, head - 1] {
            assert_eq!(Checked::read(&file[..n], &key), Ok(None), "{n} bytes");
        }
        for n in [head, head + 1, file.len()] {
            let (release, len) = Checked::read(&file[..n], &key).unwrap().unwrap();
            assert_eq!((*release.image(), len), (announce(&img), head));
        }
        let (release, len) = Checked::read(&file, &key).unwrap().unwrap();
        assert_eq!(release.whole(len, file.len()), Ok(()));
        assert_eq!(release.whole(len, file.len() - 1), Err(Refused::Length));
        assert_eq!(release.whole(len, file.len() + 1), Err(Refused::Length));
        assert_eq!(release.whole(len, 3), Err(Refused::Length));
    }

    #[test]
    fn the_longest_head_fits() {
        let image = Announced { size: u32::MAX, version: 0xFFFF, sha256: [0xFF; 32] };
        let head = format!("{}\n", Signed { image, signature: [0xFF; 64] });
        assert!(head.len() <= MAX_HEAD, "{}", head.len());
        assert_eq!(file_head(head.as_bytes()).unwrap().unwrap().1, head.len());
    }

    #[test]
    fn anything_else_is_refused_before_it_is_taken() {
        let key = TestKey::new(3);
        let not = Err(Refused::NotRelease);
        assert_eq!(Checked::read(&[0; MAX_HEAD], &key), not, "a bare image");
        assert_eq!(Checked::read(&[0xFF; 4000], &key), not);
        assert_eq!(Checked::read(b"hello\n\nthere", &key), not);
        assert_eq!(Checked::read(b"\xFF\xFE\n\n", &key), not, "not even text");
        assert_eq!(Checked::read(&file(&image(600), &TestKey::new(9)), &key), Err(Refused::Signature), "another key");
        let mut relabelled = file(&image(600), &key);
        let at = relabelled.windows(5).position(|w| w == b"0.128").unwrap();
        relabelled[at + 4] = b'9';
        assert_eq!(Checked::read(&relabelled, &key), Err(Refused::Signature), "another version than was signed");
    }

    #[test]
    fn an_upload_is_gathered_on_one_side_and_written_on_the_other() {
        let img = image(5 * 4096 + 1000);
        let (mut r, mut flash) = (Receiver::new(), Ram::new(64 * 1024));
        let ticket = r.begin_upload(&checked(&img), CAPACITY, None).unwrap();
        let mut sent = 0;
        // Two sectors, and no more until one is written.
        while sent < 8192 {
            sent += r.take_upload(ticket, &img[sent..(sent + 1500).min(img.len())]).unwrap();
        }
        assert_eq!((sent, r.take_upload(ticket, &img[sent..])), (8192, Ok(0)));
        assert!(flash.erased.is_empty(), "nothing is written by taking");
        while sent < img.len() {
            assert!(r.upload_due());
            r.write_upload(&mut flash);
            sent += r.take_upload(ticket, &img[sent..]).unwrap();
            assert_eq!(r.standing().received, u32::try_from(sent).unwrap());
        }
        assert_eq!(r.upload_ready(ticket), Ok(false), "whole, not in flash yet");
        assert_eq!(r.apply_upload(ticket), Err(Refused::Length), "nor booted");
        while r.upload_due() {
            r.write_upload(&mut flash);
        }
        assert_eq!(r.upload_ready(ticket), Ok(true));
        assert_eq!(r.ready(), Some(announce(&img)), "for the children too");
        assert_eq!(flash.erased, [0, 4096, 8192, 12288, 16384, 20480]);
        assert_eq!(&flash.bytes[..img.len()], &img[..]);
        assert!(!r.take_apply());
        r.apply_upload(ticket).unwrap();
        assert!(r.take_apply());
    }

    #[test]
    fn an_image_of_whole_sectors_ends_with_the_last_of_them() {
        let img = image(2 * 4096);
        let (mut r, mut flash) = (Receiver::new(), Ram::new(64 * 1024));
        let ticket = r.begin_upload(&checked(&img), CAPACITY, None).unwrap();
        assert_eq!(r.take_upload(ticket, &img), Ok(8192));
        r.write_upload(&mut flash);
        assert_eq!(r.upload_ready(ticket), Ok(false));
        r.write_upload(&mut flash);
        assert_eq!(r.upload_ready(ticket), Ok(true));
        assert!(!r.upload_due());
        assert_eq!(r.take_upload(ticket, &[1]), Err(Refused::Length), "more than was announced");
    }

    #[test]
    fn other_bytes_than_signed_and_a_failing_flash_end_it() {
        let img = image(600);
        let mut other = img.clone();
        other[300] ^= 1;
        let (mut r, mut flash) = (Receiver::new(), Ram::new(64 * 1024));
        let ticket = r.begin_upload(&checked(&img), CAPACITY, None).unwrap();
        r.take_upload(ticket, &other).unwrap();
        r.write_upload(&mut flash);
        assert_eq!(r.upload_ready(ticket), Err(Refused::Damaged));
        assert_eq!((r.state(), r.error()), (UpdateState::Failed, UpdateError::Hash));
        assert_eq!(r.apply_upload(ticket), Err(Refused::Damaged));
        assert!(!r.take_apply());

        flash.fail = Some(PartitionError::Erase);
        let ticket = r.begin_upload(&checked(&img), CAPACITY, None).unwrap();
        r.take_upload(ticket, &img).unwrap();
        r.write_upload(&mut flash);
        assert_eq!(r.upload_ready(ticket), Err(Refused::Flash));
        assert!(!r.upload_due(), "not tried again and again");
        flash.fail = None;
        r.begin_upload(&checked(&img), CAPACITY, None).unwrap();
    }

    #[test]
    fn what_cannot_begin_changes_nothing() {
        let release = checked(&image(600));
        let mut r = Receiver::new();
        assert_eq!(r.begin_upload(&release, 598, None), Err(Refused::TooLarge));
        assert_eq!(r.begin_upload(&release, 0, None), Err(Refused::TooLarge), "no partition");
        assert_eq!(r.begin_upload(&checked(&image(601)), CAPACITY, None), Err(Refused::TooLarge), "odd");
        r.set_trial(true);
        assert_eq!(r.begin_upload(&release, CAPACITY, None), Err(Refused::Trial));
        r.set_trial(false);
        assert_eq!(r.standing(), super::super::Standing::IDLE);
        r.begin_upload(&release, CAPACITY, None).unwrap();
        assert_eq!(r.may_upload(&release, CAPACITY, None), Err(Refused::Busy), "another page's");
        assert_eq!(r.may_upload(&release, CAPACITY, Some(0)), Err(Refused::Busy), "however still");
    }

    #[test]
    fn an_upload_whose_sender_went_away_leaves_nothing_behind() {
        let img = image(9000);
        let mut r = Receiver::new();
        let ticket = r.begin_upload(&checked(&img), CAPACITY, None).unwrap();
        r.take_upload(ticket, &img[..5000]).unwrap();
        r.abort_upload(ticket);
        assert_eq!((r.state(), r.upload_due()), (UpdateState::Idle, false));
        assert_eq!(r.take_upload(ticket, &img[5000..]), Err(Refused::Overtaken));
        let next = r.begin_upload(&checked(&img), CAPACITY, None).unwrap();
        r.abort_upload(ticket);
        assert_eq!(r.upload_ready(next), Ok(false), "an old ticket ends nothing");
    }

    #[test]
    fn an_upload_stopped_takes_nothing_more_though_all_of_it_still_comes() {
        let img = image(6000);
        let (mut r, mut flash) = (Receiver::new(), Ram::new(64 * 1024));
        assert!(!r.stop_upload(), "none under way");
        let ticket = r.begin_upload(&checked(&img), CAPACITY, None).unwrap();
        r.take_upload(ticket, &img).unwrap();
        assert!(r.stop_upload());
        assert!(!r.upload_due());
        assert_eq!(r.upload_ready(ticket), Err(Refused::Overtaken));
        assert_eq!(r.apply_upload(ticket), Err(Refused::Overtaken));
        // Whole and checked, it is too late.
        let ticket = r.begin_upload(&checked(&img), CAPACITY, None).unwrap();
        r.take_upload(ticket, &img).unwrap();
        while r.upload_due() {
            r.write_upload(&mut flash);
        }
        assert!(!r.stop_upload());
        assert_eq!(r.apply_upload(ticket), Ok(()));
        // The line's transfer is not an upload's to stop.
        let mut d = Device::new(64 * 1024);
        d.write(up::UPDATE_SIZE.addr, &announce(&img).begin_words()).unwrap();
        assert!(!d.update.stop_upload());
        assert_eq!(d.update.line_transfer(), Some(0));
    }

    #[test]
    fn the_line_and_an_upload_never_mix_their_bytes() {
        let img = image(9000);
        let release = checked(&img);
        let mut d = Device::new(64 * 1024);
        // The line's image, on its way: the upload waits.
        d.write(up::UPDATE_SIZE.addr, &announce(&img).begin_words()).unwrap();
        d.write(up::UPDATE_OFFSET.addr, &[0, 0, 1, 2]).unwrap();
        let seen = d.update.line_transfer();
        assert_eq!(seen, Some(4));
        assert_eq!(d.update.begin_upload(&release, CAPACITY, None), Err(Refused::Busy));
        d.write(up::UPDATE_OFFSET.addr, &[0, 4, 1, 2]).unwrap();
        assert_eq!(d.update.begin_upload(&release, CAPACITY, seen), Err(Refused::Busy), "it moved");
        // Left there by a sender that went away: overtaken.
        let ticket = d.update.begin_upload(&release, CAPACITY, d.update.line_transfer()).unwrap();
        assert_eq!(d.update.line_transfer(), None);
        // Its sender, back, finds its chunk refused, even one that would fit.
        assert!(d.write(up::UPDATE_OFFSET.addr, &[0, 0, 1, 2]).is_err());
        assert_eq!(d.update.received(), 0);
        // Whoever begins on the line, or calls it off there, means it.
        d.write(up::UPDATE_CONTROL.addr, &[UpdateControl::Abort.raw()]).unwrap();
        assert_eq!(d.update.take_upload(ticket, &img), Err(Refused::Overtaken));
        let ticket = d.update.begin_upload(&release, CAPACITY, None).unwrap();
        d.update.take_upload(ticket, &img).unwrap();
        d.write(up::UPDATE_SIZE.addr, &announce(&img).begin_words()).unwrap();
        assert_eq!(d.update.take_upload(ticket, &img), Err(Refused::Overtaken));
        assert!(!d.update.upload_due(), "its bytes gathered are gone");
        assert_eq!(d.update.line_transfer(), Some(0));
    }
}
