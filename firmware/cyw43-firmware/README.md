# The CYW43439's firmware

The Wi-Fi chip of the Pico 2 W (§4.9) runs firmware that its driver loads at
every start. These are the files embassy ships for `cyw43` 0.7.0, taken from
its repository at the tag `cyw43-v0.7.0` (`cyw43-firmware/`), which took them
from Raspberry Pi's `cyw43-driver`:

| File | Bytes | SHA-256 |
|------|-------|---------|
| `43439A0.bin` | 231077 | `5555e0261da2610a500d68c18d895cace0152bbefbf76f4aa683ebce77e3d7eb` |
| `43439A0_clm.bin` | 984 | `e712b3d218e8b1e2747b092e03b8b0afcb8c8c8e355d2a4a0d47b493800f3f89` |
| `nvram_rp2040.bin` | 742 | `4904bdbb0c937bd0ac2eb2a1d62f2da4dd90e32082384e02874e8d671b0f330d` |

They are Infineon's, redistributed unmodified under the Permissive Binary
License 1.0 (`LICENSE-permissive-binary-license-1.0.txt`), not under the
repository's MIT OR Apache-2.0. Update them together with the `cyw43` crate.
