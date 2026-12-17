/* RP2350 memory map for the bench board, a Pico 2 (4 MiB of QSPI flash).
 * The final room unit board chooses its own flash part; adjust FLASH then,
 * and FLASH_SIZE in src/main.rs. The flash's last 512 KiB are the NVM area
 * (heatbus_rp::store::AREA, §12.8), never the image. */
MEMORY {
    /* One image partition (§12.7): the flash's first 3.5 MiB, less the
     * partition table's two 4 KiB slots, halved. An image flashed by a
     * probe at the flash's start runs as well; with the partition table it
     * runs from A or B, which the boot ROM maps here. */
    FLASH : ORIGIN = 0x10000000, LENGTH = 1788K
    /* SRAM0-7, striped. */
    RAM : ORIGIN = 0x20000000, LENGTH = 512K
    /* SRAM8-9, directly mapped. */
    SRAM8 : ORIGIN = 0x20080000, LENGTH = 4K
    SRAM9 : ORIGIN = 0x20081000, LENGTH = 4K - 256
    /* SRAM9's last 256 bytes are RAM kept across a reset, at one address in
     * every release (heatbus_rp::kept): never the linker's. */
}
ASSERT(ORIGIN(SRAM9) + LENGTH(SRAM9) == 0x20081F00, "heatbus_rp::kept starts where the linker's SRAM9 ends");

SECTIONS {
    /* Boot ROM info (IMAGE_DEF): within the first 4 KiB of flash, where the
     * boot ROM and picotool look for it. */
    .start_block : ALIGN(4)
    {
        __start_block_addr = .;
        KEEP(*(.start_block));
        KEEP(*(.boot_info));
    } > FLASH
} INSERT AFTER .vector_table;

/* .text starts after the boot info. */
_stext = ADDR(.start_block) + SIZEOF(.start_block);

SECTIONS {
    /* picotool binary info entries. */
    .bi_entries : ALIGN(4)
    {
        __bi_entries_start = .;
        KEEP(*(.bi_entries));
        . = ALIGN(4);
        __bi_entries_end = .;
    } > FLASH
} INSERT AFTER .text;

SECTIONS {
    /* Boot ROM extra info, after the whole program. */
    .end_block : ALIGN(4)
    {
        __end_block_addr = .;
        KEEP(*(.end_block));
    } > FLASH
} INSERT AFTER .uninit;

PROVIDE(start_to_end = __end_block_addr - __start_block_addr);
PROVIDE(end_to_start = __start_block_addr - __end_block_addr);
