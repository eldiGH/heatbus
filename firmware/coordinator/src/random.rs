//! Random numbers for the network's TLS, the broker's client and the admin
//! page's server alike: the RP2350's TRNG, shared by both through a lock
//! (blocking reads of a few words, a handshake's worth at a time).

use core::cell::RefCell;

use embassy_rp::peripherals::TRNG;
use embassy_rp::trng::Trng;
use embassy_sync::blocking_mutex::Mutex;
use heatbus_rp::sync::CoreMutex;

/// The TRNG, once [`init`] has put it here.
static TRNG_CELL: Mutex<CoreMutex, RefCell<Option<Trng<'static, TRNG>>>> = Mutex::new(RefCell::new(None));

/// Take the TRNG for [`Random`].
pub fn init(trng: Trng<'static, TRNG>) {
    TRNG_CELL.lock(|t| *t.borrow_mut() = Some(trng));
}

/// The TRNG's random numbers, as `rand_core` and rustls take them.
#[derive(Clone, Copy, Debug)]
pub struct Random;

impl Random {
    fn fill(dest: &mut [u8]) {
        TRNG_CELL.lock(|t| {
            t.borrow_mut().as_mut().expect("the TRNG is set before the network starts").blocking_fill_bytes(dest);
        });
    }
}

impl rand_core::RngCore for Random {
    fn next_u32(&mut self) -> u32 {
        let mut b = [0; 4];
        Random::fill(&mut b);
        u32::from_le_bytes(b)
    }

    fn next_u64(&mut self) -> u64 {
        let mut b = [0; 8];
        Random::fill(&mut b);
        u64::from_le_bytes(b)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        Random::fill(dest);
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        Random::fill(dest);
        Ok(())
    }
}

impl rand_core::CryptoRng for Random {}

impl rustls::crypto::SecureRandom for Random {
    fn fill(&self, buf: &mut [u8]) -> Result<(), rustls::crypto::GetRandomFailed> {
        Random::fill(buf);
        Ok(())
    }
}
