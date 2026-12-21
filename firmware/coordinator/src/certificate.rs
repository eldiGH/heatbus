//! The certificate the admin page is served under (§4.9): the owner's own
//! where one was uploaded (`heatbus_node::admin::certificate`), else the
//! root's, self-signed (`heatbus_tls::server::cert`).
//!
//! The owner's lies in a region of the flash of its own and nowhere else:
//! core 1 reads it as the server starts and whenever it changed ([`load`]),
//! into the TLS server's configuration on its heap. Core 0 writes it
//! ([`keep`]), as it does all flash.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use defmt::{debug, info, warn};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use heatbus_node::admin::certificate::{Bundle, Certificate, Refused, Served};
use heatbus_node::network::KEY_BYTES;
use heatbus_rp::store::{Region, Store};
use heatbus_tls::own::{self, Unfit};
use heatbus_tls::server::cert;
use heatbus_tls::server::crypto::P256Signing;
use rustls::ServerConfig;
use rustls::pki_types::CertificateDer;

use crate::{Nvm, QUIET, SharedCell, https, port, upstream};

/// The region it is stored in: region 4, a slot a sector.
const REGION: Region<SLOT> = Region::new(4);
/// A slot of [`REGION`].
pub const SLOT: usize = 4096;
/// The region's journal, once core 1 has read it.
pub type Journal = Store<SLOT>;

/// How long core 0 waits for its lines to be quiet before it gives up.
const QUIET_WAIT: Duration = Duration::from_secs(8);
/// How long the network's core waits for core 0: longer than core 0 takes
/// at the most, waiting twice, so that what it hears is what happened.
const STORE_WAIT: Duration = Duration::from_secs(20);

/// What core 0 is to store; [`Certificate::NONE`] to forget what it has.
static WANTED: Signal<CriticalSectionRawMutex, Box<Certificate>> = Signal::new();
/// Whether it did.
static STORED: Signal<CriticalSectionRawMutex, bool> = Signal::new();
/// The one stored has changed: `https`' keys task serves it.
pub static CHANGED: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// Held while one is being taken or removed, one at a time: what an upload
/// is taken into, here rather than on the heap, which the connections'
/// shares fill.
pub static TAKING: embassy_sync::mutex::Mutex<CriticalSectionRawMutex, Bundle> =
    embassy_sync::mutex::Mutex::new(Bundle::NEW);

/// Core 0's part: writes what [`WANTED`] has, and tells of what it wrote
/// itself, so that none is stored and not served.
#[embassy_executor::task]
pub async fn keep(shared: &'static SharedCell) -> ! {
    loop {
        let certificate = WANTED.wait().await;
        let saved = quiet().await && save(shared, &certificate);
        // The one removed, with its key, still lies in the other sector: a
        // second empty record erases that too.
        if saved && certificate.get().is_none() && !(quiet().await && save(shared, &certificate)) {
            warn!("certificate: removed, but still in the flash until the next one is stored");
        }
        // Before the next configuration is built beside the one served.
        drop(certificate);
        if saved {
            CHANGED.signal(());
        }
        STORED.signal(saved);
    }
}

/// Wait until no port waits for a reply and the upstream line is quiet, as a
/// save does; whether they were within [`QUIET_WAIT`].
async fn quiet() -> bool {
    let quiet = async {
        while !(port::idle() && upstream::quiet(Instant::now(), QUIET)) {
            Timer::after_millis(1).await;
        }
    };
    with_timeout(QUIET_WAIT, quiet).await.is_ok()
}

/// Write `certificate` to the flash; whether it holds.
fn save(shared: &'static SharedCell, certificate: &Certificate) -> bool {
    shared.lock(|s| {
        let s = &mut *s.borrow_mut();
        let Some(journal) = &mut s.certificate else { return false };
        match s.nvm.save(journal, certificate) {
            Ok(saved) => {
                info!("certificate: record {=u32}, {=usize} bytes", saved.seq, saved.len);
                true
            }
            Err(e) => {
                warn!("certificate: not saved: {}", e);
                false
            }
        }
    })
}

/// `chain` and its key on the heap; [`Certificate::NONE`] for none. In a
/// function of its own, so that no task's future keeps room for it.
#[inline(never)]
fn boxed(own: Option<(&[u8], [u8; KEY_BYTES])>) -> Option<Box<Certificate>> {
    Some(Box::new(match own {
        Some((chain, key)) => Certificate::new(chain, key)?,
        None => Certificate::NONE,
    }))
}

/// Have core 0 store `certificate`, which the server then serves.
async fn store(certificate: Box<Certificate>) -> Result<(), Refused> {
    STORED.reset();
    WANTED.signal(certificate);
    if with_timeout(STORE_WAIT, STORED.wait()).await != Ok(true) {
        return Err(Refused::Flash);
    }
    Ok(())
}

/// Take the certificate `bundle` holds, where it fits its key and has not
/// run out by the root's clock.
pub async fn take(shared: &'static SharedCell, bundle: &mut Bundle) -> Result<(), Refused> {
    let (chain, key) = bundle.finish()?;
    let key = own::scalar(key).map_err(refused)?;
    let leaf = own::arrange(chain, &key).map_err(refused)?;
    let now_s = shared.lock(|s| s.borrow().coordinator.clock().unix_s(Instant::now().as_millis()));
    if now_s.is_some_and(|now_s| now_s > leaf.not_after) {
        return Err(Refused::Expired);
    }
    store(boxed(Some((chain, key))).ok_or(Refused::TooLong)?).await
}

/// Forget the owner's certificate: the root's own is served again.
pub async fn remove() -> Result<(), Refused> {
    store(boxed(None).ok_or(Refused::TooLong)?).await
}

/// Why `heatbus_tls` does not take it.
const fn refused(unfit: Unfit) -> Refused {
    match unfit {
        Unfit::Malformed => Refused::Malformed,
        Unfit::KeyType => Refused::KeyType,
        Unfit::Mismatch => Refused::Mismatch,
    }
}

/// The owner's certificate as the flash holds it, [`Certificate::NONE`]
/// where it holds none.
#[inline(never)]
fn load(shared: &'static SharedCell) -> Certificate {
    // Some milliseconds: outside the lock, which core 0 may want.
    let from = Instant::now();
    let (journal, found) = Nvm::peek(REGION);
    debug!("certificate: read in {=u64} us", from.elapsed().as_micros());
    // The first time only: from then on core 0 keeps it.
    shared.lock(|s| _ = s.borrow_mut().certificate.get_or_insert(journal));
    found
        .payload
        .map_or(Certificate::NONE, |payload| heatbus_store::entries::Settings::from_payload(payload.as_slice()))
}

/// Whether the flash holds one of the owner's.
#[inline(never)]
pub fn stored(shared: &'static SharedCell) -> bool {
    load(shared).get().is_some()
}

/// What the server serves under.
pub struct Serving {
    /// Its configuration.
    pub config: Arc<ServerConfig>,
    /// The certificate's SHA-256.
    pub fingerprint: [u8; 32],
    /// What it says, where it is the owner's.
    pub own: Option<Served>,
}

/// The server's configuration under the owner's certificate, where the
/// flash holds one that is whole; else under the self-signed one of `key`.
pub fn serving(shared: &'static SharedCell, key: &[u8; KEY_BYTES]) -> Option<Serving> {
    owners(shared).or_else(|| self_signed(shared, key))
}

/// Under the owner's. It stays served once it has run out: a browser says
/// so, as the page does, and lets its reader go on.
#[inline(never)]
fn owners(shared: &'static SharedCell) -> Option<Serving> {
    let certificate = load(shared);
    let (chain, key) = certificate.get()?;
    let leaf = own::check(chain, key).map_err(|e| warn!("certificate: the one stored: {}", e)).ok()?;
    let ders: Vec<_> = own::certificates(chain).map(|der| CertificateDer::from(der.to_vec())).collect();
    let fingerprint = cert::fingerprint(ders.first()?);
    let config = https::configure(shared, ders, P256Signing::from_scalar(key)?)?;
    Some(Serving { config, fingerprint, own: Some(Served::new(leaf.names(), leaf.not_after)) })
}

/// Under the root's own.
#[inline(never)]
fn self_signed(shared: &'static SharedCell, key: &[u8; KEY_BYTES]) -> Option<Serving> {
    let Some(signing) = P256Signing::from_scalar(key) else {
        warn!("https: the stored key is no P-256 scalar");
        return None;
    };
    let mut der = [0; cert::MAX_BYTES];
    let n = cert::self_signed(&signing, &mut der).map_err(|e| warn!("https: {}", e)).ok()?;
    let config = https::configure(shared, alloc::vec![CertificateDer::from(der[..n].to_vec())], signing)?;
    Some(Serving { config, fingerprint: cert::fingerprint(&der[..n]), own: None })
}
