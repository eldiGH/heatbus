//! Carrying out `cmd = reboot` (§5.2, §12.7) once the reply that accepted
//! it is out.

use defmt::info;
use embassy_time::Timer;

/// Reset the chip, 100 ms from now: time for a debug probe to read the last
/// of the log.
pub async fn reboot() -> ! {
    info!("reboot requested");
    Timer::after_millis(100).await;
    cortex_m::peripheral::SCB::sys_reset()
}
