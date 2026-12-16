//! The bench boards' round AMOLED, 1.43" or 1.75" (§7.1 chooses 1.75" for
//! the room unit): 466×466 pixels behind a CO5300 driver on a quad-SPI bus,
//! clocked by one PIO state machine and fed by DMA. Both boards drive it
//! alike; only the pins differ ([`crate::board`]), and the 1.43" board
//! switches the panel's supply with a GPIO.
//!
//! The bus, as Waveshare's examples drive it on this board:
//! - Every transfer starts with a 4-byte header sent one bit per clock on
//!   D0: an opcode, then the command as a 24-bit address `00 cmd 00`.
//!   Opcode 0x02 writes a command with its parameters, also one bit per
//!   clock; opcode 0x32 writes pixels, four bits per clock on D0–D3.
//! - SPI mode 0: data changes on the falling edge and the panel samples on
//!   the rising one. CS is a GPIO, low for the whole transfer.
//! - Pixels are RGB565, high byte first.
//! - Windows start and end on even rows and columns: [`Area`] enforces it.
//!
//! The panel's first visible column is column 6 of the driver's RAM.
//!
//! Contract: [`Co5300::init`] before anything else; the panel stays dark
//! until [`Co5300::display_on`].

use embassy_rp::dma;
use embassy_rp::gpio::Output;
use embassy_rp::pio::{
    Common, Config, Direction, FifoJoin, Instance, LoadedProgram, Pin, ShiftConfig, ShiftDirection, StateMachine,
};
use embassy_time::Timer;
use fixed::FixedU32;
use fixed::types::extra::U8;

/// Visible pixels per row.
pub const WIDTH: u16 = 466;
/// Visible rows.
pub const HEIGHT: u16 = 466;
/// The driver's RAM column shown at the panel's left edge.
const X_OFFSET: u16 = 6;
/// One full row of pixels, RGB565.
const ROW_BYTES: usize = WIDTH as usize * 2;

/// PIO clock divider. The state machine runs at `clk_sys` / `DIVIDER` and
/// takes two cycles per bus clock: 75 MHz from 150 MHz, as Waveshare runs it.
const DIVIDER: u32 = 1;
/// Upper bound on polling for the last byte to leave the shift register: it
/// takes 4 × [`DIVIDER`] PIO cycles, a few CPU cycles.
const DRAIN_SPINS: u32 = 64;
/// Upper bound on polling for the FIFO to empty: 8 bytes, 32 × [`DIVIDER`]
/// PIO cycles. Far beyond it, the state machine is not running.
const EMPTY_SPINS: u32 = 100_000;

/// Header opcodes.
const OP_COMMAND: u8 = 0x02;
const OP_PIXELS: u8 = 0x32;

/// Commands (CO5300 datasheet; the 0xC4 value is Waveshare's).
const SLPOUT: u8 = 0x11;
const INVOFF: u8 = 0x20;
const DISPON: u8 = 0x29;
const CASET: u8 = 0x2a;
const RASET: u8 = 0x2b;
const RAMWR: u8 = 0x2c;
const TEON: u8 = 0x35;
const MADCTL: u8 = 0x36;
const COLMOD: u8 = 0x3a;
const TESCAN: u8 = 0x44;
const WRDISBV: u8 = 0x51;
const WRCTRLD: u8 = 0x53;
const SPI_MODE: u8 = 0xc4;

/// A colour, RGB565.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub struct Rgb565(pub u16);

/// The display bench's test colours, each channel off or full.
impl Rgb565 {
    /// Off.
    pub const BLACK: Self = Self(0x0000);
    /// Every channel full.
    pub const WHITE: Self = Self(0xffff);
    /// Red full.
    pub const RED: Self = Self(0xf800);
    /// Green full.
    pub const GREEN: Self = Self(0x07e0);
    /// Blue full.
    pub const BLUE: Self = Self(0x001f);
    /// Red and green full.
    pub const YELLOW: Self = Self(0xffe0);
    /// Green and blue full.
    pub const CYAN: Self = Self(0x07ff);
    /// Red and blue full.
    pub const MAGENTA: Self = Self(0xf81f);
    /// The amber of §7.1: 255, 176, 0.
    pub const AMBER: Self = Self(0xfd80);

    /// The two bytes in the order the panel takes them.
    pub const fn to_bytes(self) -> [u8; 2] {
        self.0.to_be_bytes()
    }
}

/// A rectangle of the panel whose edges fall on even rows and columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub struct Area {
    x: u16,
    y: u16,
    width: u16,
    height: u16,
}

impl Area {
    /// The whole panel.
    pub const FULL: Self = Self { x: 0, y: 0, width: WIDTH, height: HEIGHT };

    /// A rectangle from its top-left corner and size. `None` if a corner or
    /// a size is odd, the size is zero, or it leaves the panel.
    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Option<Self> {
        let even = x.is_multiple_of(2) && y.is_multiple_of(2) && width.is_multiple_of(2) && height.is_multiple_of(2);
        let inside = width > 0
            && height > 0
            && x as u32 + width as u32 <= WIDTH as u32
            && y as u32 + height as u32 <= HEIGHT as u32;
        if even && inside { Some(Self { x, y, width, height }) } else { None }
    }
}

/// The bus pins, as PIO pins: SCLK, then D0–D3 on consecutive GPIOs.
pub struct QspiPins<'d, PIO: Instance> {
    /// The bus clock.
    pub sclk: Pin<'d, PIO>,
    /// D0–D3, in order.
    pub data: [Pin<'d, PIO>; 4],
}

/// The panel driver.
pub struct Co5300<'d, PIO: Instance, const SM: usize> {
    sm: StateMachine<'d, PIO, SM>,
    dma: dma::Channel<'d>,
    cs: Output<'d>,
}

impl<'d, PIO: Instance, const SM: usize> Co5300<'d, PIO, SM> {
    /// Loads the bus program and starts its state machine. `cs` must be
    /// high.
    #[expect(clippy::needless_pass_by_value, reason = "the driver takes the pins, so nothing else drives them")]
    pub fn new(
        common: &mut Common<'d, PIO>,
        mut sm: StateMachine<'d, PIO, SM>,
        dma: dma::Channel<'d>,
        pins: QspiPins<'d, PIO>,
        cs: Output<'d>,
    ) -> Self {
        // Four bits per clock: out on the falling edge, then the rising
        // edge. With the FIFO empty the machine stalls on `out` with SCLK low.
        let program = pio::pio_asm!(
            r#"
                .side_set 1 opt
                .wrap_target
                    out pins, 4  side 0
                    nop          side 1
                .wrap
            "#
        );
        let program: LoadedProgram<'d, PIO> = common.load_program(&program.program);
        let QspiPins { sclk, data } = &pins;
        let all = [sclk, &data[0], &data[1], &data[2], &data[3]];
        sm.set_pins(embassy_rp::gpio::Level::Low, &all);
        sm.set_pin_dirs(Direction::Out, &all);
        let mut cfg = Config::default();
        cfg.use_program(&program, &[sclk]);
        cfg.set_out_pins(&[&data[0], &data[1], &data[2], &data[3]]);
        // A byte at a time, most significant nibble first. 8- and 32-bit
        // FIFO writes alike put the byte in bits 31..24.
        cfg.shift_out = ShiftConfig { threshold: 8, direction: ShiftDirection::Left, auto_fill: true };
        cfg.fifo_join = FifoJoin::TxOnly;
        cfg.clock_divider = FixedU32::<U8>::from_bits(DIVIDER << 8);
        sm.set_config(&cfg);
        sm.set_enable(true);
        Self { sm, dma, cs }
    }

    /// Powers the panel (where `power` switches it), resets it and
    /// configures it for 16-bit colour, at zero brightness with the display
    /// off.
    pub async fn init(&mut self, power: Option<&mut Output<'_>>, reset: &mut Output<'_>) {
        if let Some(power) = power {
            power.set_high();
        }
        reset.set_low();
        Timer::after_millis(100).await;
        reset.set_high();
        Timer::after_millis(200).await;
        self.command(SLPOUT, &[]).await;
        Timer::after_millis(120).await;
        self.command(SPI_MODE, &[0x80]).await;
        // Tearing signal at line 471; the board does not wire TE.
        self.command(TESCAN, &[0x01, 0xd7]).await;
        self.command(TEON, &[0x00]).await;
        // Brightness control on.
        self.command(WRCTRLD, &[0x20]).await;
        self.command(INVOFF, &[]).await;
        self.command(MADCTL, &[0x00]).await;
        // 16 bits per pixel.
        self.command(COLMOD, &[0x05]).await;
        self.command(WRDISBV, &[0x00]).await;
    }

    /// Turns the display on: the panel shows its RAM.
    pub async fn display_on(&mut self) {
        self.command(DISPON, &[]).await;
    }

    /// Sets the brightness, 0 (darkest) to 255.
    pub async fn set_brightness(&mut self, level: u8) {
        self.command(WRDISBV, &[level]).await;
    }

    /// Fills `area` with one colour.
    pub async fn fill(&mut self, area: Area, colour: Rgb565) {
        let pixel = colour.to_bytes();
        self.draw(area, |_, row| {
            for px in row.chunks_exact_mut(2) {
                px.copy_from_slice(&pixel);
            }
        })
        .await;
    }

    /// Draws `area` row by row. `row(y, bytes)` fills row `y` of the area
    /// (0 at its top) with its pixels, two bytes each from [`Rgb565::to_bytes`].
    /// It runs while DMA sends the previous row.
    pub async fn draw(&mut self, area: Area, mut row: impl FnMut(u16, &mut [u8])) {
        self.set_window(area).await;
        let len = usize::from(area.width) * 2;
        let mut first = [0u8; ROW_BYTES];
        let mut second = [0u8; ROW_BYTES];
        row(0, &mut first[..len]);
        self.cs.set_low();
        self.header(OP_PIXELS, RAMWR).await;
        for y in 0..area.height {
            let (sending, next) = if y % 2 == 0 { (&first, &mut second) } else { (&second, &mut first) };
            let transfer = self.sm.tx().dma_push(&mut self.dma, &sending[..len], false);
            if y + 1 < area.height {
                row(y + 1, &mut next[..len]);
            }
            transfer.await;
        }
        self.wait_sent();
        self.cs.set_high();
    }

    async fn set_window(&mut self, area: Area) {
        let [x0h, x0l] = (area.x + X_OFFSET).to_be_bytes();
        let [x1h, x1l] = (area.x + X_OFFSET + area.width - 1).to_be_bytes();
        let [y0h, y0l] = area.y.to_be_bytes();
        let [y1h, y1l] = (area.y + area.height - 1).to_be_bytes();
        self.command(CASET, &[x0h, x0l, x1h, x1l]).await;
        self.command(RASET, &[y0h, y0l, y1h, y1l]).await;
    }

    /// One command with its parameters, one bit per clock.
    async fn command(&mut self, cmd: u8, params: &[u8]) {
        self.cs.set_low();
        self.header(OP_COMMAND, cmd).await;
        for &byte in params {
            self.single(byte).await;
        }
        self.wait_sent();
        self.cs.set_high();
    }

    async fn header(&mut self, opcode: u8, cmd: u8) {
        for byte in [opcode, 0x00, cmd, 0x00] {
            self.single(byte).await;
        }
    }

    /// One byte, one bit per clock on D0: each FIFO byte carries two bits,
    /// one in each nibble, the high nibble first.
    async fn single(&mut self, byte: u8) {
        for shift in [6, 4, 2, 0] {
            let bits = (byte >> shift) & 0b11;
            let nibbles = ((bits >> 1) << 4) | (bits & 1);
            self.sm.tx().wait_push(u32::from(nibbles) << 24).await;
        }
    }

    /// Waits until everything pushed has left on the bus, before CS rises:
    /// the FIFO is empty and the machine stalls on its next `out`.
    fn wait_sent(&mut self) {
        let mut spins = 0;
        while !self.sm.tx().empty() {
            spins += 1;
            if spins == EMPTY_SPINS {
                defmt::error!("CO5300: the PIO FIFO does not empty; is the state machine running?");
                return;
            }
        }
        // Clear the sticky stall flag set in gaps while the FIFO was being
        // filled; at most one byte is still being shifted out.
        let _ = self.sm.tx().stalled();
        for _ in 0..DRAIN_SPINS {
            if self.sm.tx().stalled() {
                break;
            }
        }
    }
}
