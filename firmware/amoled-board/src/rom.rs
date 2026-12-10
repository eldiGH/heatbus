//! The RP2350 boot ROM's `reboot` function (RP2350 datasheet, boot ROM
//! API), as the USB reset interface and the panic handler call it.

/// Reboot and run the image in flash.
pub(crate) const REBOOT_TYPE_NORMAL: u32 = 0x0000;
/// Reboot into the boot ROM's USB mode.
pub(crate) const REBOOT_TYPE_BOOTSEL: u32 = 0x0002;
/// Do not return once the reboot is scheduled; a return means it failed.
pub(crate) const NO_RETURN_ON_SUCCESS: u32 = 0x0100;
