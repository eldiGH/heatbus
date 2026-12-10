//! Sensirion's gas index algorithm (version 3.2): the SGP41's raw VOC and
//! NOx signals turned into the VOC index and the NOx index, 1 to 500.
//!
//! Neither index is a concentration. Each compares the air with what this
//! sensor has seen over the past hours (§7.5: rooms are not comparable,
//! events show well):
//!
//! - **VOC index:** 100 is the room's usual air over the last 24 h. Above 100
//!   it is worse than usual (cleaning products, cooking, paint, many people,
//!   a room left unaired); below 100, better (airing).
//! - **NOx index:** 1 is clean air, where it sits nearly all the time.
//!   Anything above is nitrogen oxides from burning: a gas hob, candles, a
//!   fireplace, traffic air from outside.
//!
//! Ported from Sensirion's reference C (github.com/Sensirion/gas-index-algorithm,
//! `sensirion_gas_index_algorithm.c`), with its default tuning fixed and a
//! sampling interval of 1 s; the tests check the port against the reference
//! run on the same signals. Floats, as in the reference: the RP2350 has an
//! FPU, and it runs once a second for each of the two gases.
//!
//! The reference is distributed under this licence, which this file keeps:
//!
//! ```text
//! Copyright (c) 2022, Sensirion AG
//! All rights reserved.
//!
//! Redistribution and use in source and binary forms, with or without
//! modification, are permitted provided that the following conditions are met:
//!
//! * Redistributions of source code must retain the above copyright notice, this
//!   list of conditions and the following disclaimer.
//!
//! * Redistributions in binary form must reproduce the above copyright notice,
//!   this list of conditions and the following disclaimer in the documentation
//!   and/or other materials provided with the distribution.
//!
//! * Neither the name of Sensirion AG nor the names of its
//!   contributors may be used to endorse or promote products derived from
//!   this software without specific prior written permission.
//!
//! THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
//! AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
//! IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
//! ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE
//! LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
//! CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
//! SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
//! INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
//! CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
//! ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
//! POSSIBILITY OF SUCH DAMAGE.
//! ```

use libm::{expf, sqrtf};

/// Seconds between samples. The reference is tested at 1 s and 10 s.
const SAMPLING_INTERVAL: f32 = 1.0;
/// Seconds after start-up that give no index.
const INITIAL_BLACKOUT: f32 = 45.0;
const INDEX_GAIN: f32 = 230.0;
const SRAW_STD_INITIAL: f32 = 50.0;
const SRAW_STD_BONUS_VOC: f32 = 220.0;
const SRAW_STD_NOX: f32 = 2000.0;
const TAU_MEAN_HOURS: f32 = 12.0;
const TAU_VARIANCE_HOURS: f32 = 12.0;
const TAU_INITIAL_MEAN_VOC: f32 = 20.0;
const TAU_INITIAL_MEAN_NOX: f32 = 1200.0;
const INIT_DURATION_MEAN_VOC: f32 = 3600.0 * 0.75;
const INIT_DURATION_MEAN_NOX: f32 = 3600.0 * 4.75;
const INIT_TRANSITION_MEAN: f32 = 0.01;
const TAU_INITIAL_VARIANCE: f32 = 2500.0;
const INIT_DURATION_VARIANCE_VOC: f32 = 3600.0 * 1.45;
const INIT_DURATION_VARIANCE_NOX: f32 = 3600.0 * 5.70;
const INIT_TRANSITION_VARIANCE: f32 = 0.01;
const GATING_THRESHOLD_VOC: f32 = 340.0;
const GATING_THRESHOLD_NOX: f32 = 30.0;
const GATING_THRESHOLD_INITIAL: f32 = 510.0;
const GATING_THRESHOLD_TRANSITION: f32 = 0.09;
const GATING_VOC_MAX_DURATION_MINUTES: f32 = 60.0 * 3.0;
const GATING_NOX_MAX_DURATION_MINUTES: f32 = 60.0 * 12.0;
const GATING_MAX_RATIO: f32 = 0.3;
const SIGMOID_L: f32 = 500.0;
const SIGMOID_K_VOC: f32 = -0.0065;
const SIGMOID_X0_VOC: f32 = 213.0;
const SIGMOID_K_NOX: f32 = -0.0101;
const SIGMOID_X0_NOX: f32 = 614.0;
const VOC_INDEX_OFFSET_DEFAULT: f32 = 100.0;
const NOX_INDEX_OFFSET_DEFAULT: f32 = 1.0;
const LP_TAU_FAST: f32 = 20.0;
const LP_TAU_SLOW: f32 = 500.0;
const LP_ALPHA: f32 = -0.2;
const VOC_SRAW_MINIMUM: i32 = 20000;
const NOX_SRAW_MINIMUM: i32 = 10000;
const GAMMA_SCALING: f32 = 64.0;
const ADDITIONAL_GAMMA_MEAN_SCALING: f32 = 8.0;
const FIX16_MAX: f32 = 32767.0;

/// Which index an algorithm computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Gas {
    /// Volatile organic compounds.
    Voc,
    /// Nitrogen oxides.
    Nox,
}

/// One index's algorithm, fed one raw signal a second.
#[derive(Clone, Copy, Debug)]
pub struct GasIndex {
    gas: Gas,
    index_offset: f32,
    sraw_minimum: i32,
    gating_max_duration_minutes: f32,
    init_duration_mean: f32,
    init_duration_variance: f32,
    gating_threshold: f32,
    sigmoid_k: f32,
    sigmoid_x0: f32,
    uptime: f32,
    sraw: f32,
    index: f32,
    estimator: Estimator,
    /// The MOX model's standard deviation and mean, from the estimator.
    model_std: f32,
    model_mean: f32,
    lowpass: Lowpass,
}

/// The adaptive mean and variance of the raw signal.
#[derive(Clone, Copy, Debug)]
struct Estimator {
    initialized: bool,
    mean: f32,
    sraw_offset: f32,
    std: f32,
    gamma_mean: f32,
    gamma_variance: f32,
    gamma_initial_mean: f32,
    gamma_initial_variance: f32,
    /// This sample's gains, from [`GasIndex::calculate_gamma`].
    gamma_mean_now: f32,
    gamma_variance_now: f32,
    uptime_gamma: f32,
    uptime_gating: f32,
    gating_duration_minutes: f32,
}

/// The adaptive low-pass filter on the index.
#[derive(Clone, Copy, Debug)]
struct Lowpass {
    a1: f32,
    a2: f32,
    initialized: bool,
    x1: f32,
    x2: f32,
    x3: f32,
}

impl GasIndex {
    /// A fresh algorithm: it learns the room from scratch.
    pub fn new(gas: Gas) -> GasIndex {
        let (index_offset, sraw_minimum, gating_max, init_mean, init_variance, gating, tau_initial_mean) = match gas {
            Gas::Voc => (
                VOC_INDEX_OFFSET_DEFAULT,
                VOC_SRAW_MINIMUM,
                GATING_VOC_MAX_DURATION_MINUTES,
                INIT_DURATION_MEAN_VOC,
                INIT_DURATION_VARIANCE_VOC,
                GATING_THRESHOLD_VOC,
                TAU_INITIAL_MEAN_VOC,
            ),
            Gas::Nox => (
                NOX_INDEX_OFFSET_DEFAULT,
                NOX_SRAW_MINIMUM,
                GATING_NOX_MAX_DURATION_MINUTES,
                INIT_DURATION_MEAN_NOX,
                INIT_DURATION_VARIANCE_NOX,
                GATING_THRESHOLD_NOX,
                TAU_INITIAL_MEAN_NOX,
            ),
        };
        let (sigmoid_k, sigmoid_x0) = match gas {
            Gas::Voc => (SIGMOID_K_VOC, SIGMOID_X0_VOC),
            Gas::Nox => (SIGMOID_K_NOX, SIGMOID_X0_NOX),
        };
        let hours = SAMPLING_INTERVAL / 3600.0;
        let estimator = Estimator {
            initialized: false,
            mean: 0.0,
            sraw_offset: 0.0,
            std: SRAW_STD_INITIAL,
            gamma_mean: ((ADDITIONAL_GAMMA_MEAN_SCALING * GAMMA_SCALING) * hours) / (TAU_MEAN_HOURS + hours),
            gamma_variance: (GAMMA_SCALING * hours) / (TAU_VARIANCE_HOURS + hours),
            gamma_initial_mean: ((ADDITIONAL_GAMMA_MEAN_SCALING * GAMMA_SCALING) * SAMPLING_INTERVAL)
                / (tau_initial_mean + SAMPLING_INTERVAL),
            gamma_initial_variance: (GAMMA_SCALING * SAMPLING_INTERVAL) / (TAU_INITIAL_VARIANCE + SAMPLING_INTERVAL),
            gamma_mean_now: 0.0,
            gamma_variance_now: 0.0,
            uptime_gamma: 0.0,
            uptime_gating: 0.0,
            gating_duration_minutes: 0.0,
        };
        GasIndex {
            gas,
            index_offset,
            sraw_minimum,
            gating_max_duration_minutes: gating_max,
            init_duration_mean: init_mean,
            init_duration_variance: init_variance,
            gating_threshold: gating,
            sigmoid_k,
            sigmoid_x0,
            uptime: 0.0,
            sraw: 0.0,
            index: 0.0,
            model_std: estimator.std,
            model_mean: estimator.mean + estimator.sraw_offset,
            estimator,
            lowpass: Lowpass {
                a1: SAMPLING_INTERVAL / (LP_TAU_FAST + SAMPLING_INTERVAL),
                a2: SAMPLING_INTERVAL / (LP_TAU_SLOW + SAMPLING_INTERVAL),
                initialized: false,
                x1: 0.0,
                x2: 0.0,
                x3: 0.0,
            },
        }
    }

    /// Takes this second's raw signal and gives the index, 1 to 500; `None`
    /// for the first 46 samples. A signal of 0 or from 65000 up is skipped,
    /// as a failed measurement.
    pub fn process(&mut self, sraw: u16) -> Option<u16> {
        if self.uptime <= INITIAL_BLACKOUT {
            self.uptime += SAMPLING_INTERVAL;
            return None;
        }
        if sraw > 0 && sraw < 65000 {
            let sraw = i32::from(sraw).clamp(self.sraw_minimum + 1, self.sraw_minimum + 32767);
            self.sraw = small(sraw - self.sraw_minimum);
        }
        self.index = if self.gas == Gas::Voc || self.estimator.initialized {
            let model = self.mox_model(self.sraw);
            self.sigmoid_scaled(model)
        } else {
            self.index_offset
        };
        self.index = self.lowpass.process(self.index);
        if self.index < 0.5 {
            self.index = 0.5;
        }
        if self.sraw > 0.0 {
            self.estimate(self.sraw);
            self.model_std = self.estimator.std;
            self.model_mean = self.estimator.mean + self.estimator.sraw_offset;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "0.5 to 500, rounded as the reference does"
        )]
        Some((self.index + 0.5) as u16)
    }

    fn estimate(&mut self, sraw: f32) {
        if !self.estimator.initialized {
            self.estimator.initialized = true;
            self.estimator.sraw_offset = sraw;
            self.estimator.mean = 0.0;
            return;
        }
        if self.estimator.mean >= 100.0 || self.estimator.mean <= -100.0 {
            self.estimator.sraw_offset += self.estimator.mean;
            self.estimator.mean = 0.0;
        }
        let sraw = sraw - self.estimator.sraw_offset;
        self.calculate_gamma();
        let e = &mut self.estimator;
        let delta = (sraw - e.mean) / GAMMA_SCALING;
        let c = if delta < 0.0 { e.std - delta } else { e.std + delta };
        let additional_scaling = if c > 1440.0 { (c / 1440.0) * (c / 1440.0) } else { 1.0 };
        e.std = sqrtf(additional_scaling * (GAMMA_SCALING - e.gamma_variance_now))
            * sqrtf(
                (e.std * (e.std / (GAMMA_SCALING * additional_scaling)))
                    + (((e.gamma_variance_now * delta) / additional_scaling) * delta),
            );
        e.mean += (e.gamma_mean_now * delta) / ADDITIONAL_GAMMA_MEAN_SCALING;
    }

    fn calculate_gamma(&mut self) {
        let uptime_limit = FIX16_MAX - SAMPLING_INTERVAL;
        let index = self.index;
        let e = &mut self.estimator;
        if e.uptime_gamma < uptime_limit {
            e.uptime_gamma += SAMPLING_INTERVAL;
        }
        if e.uptime_gating < uptime_limit {
            e.uptime_gating += SAMPLING_INTERVAL;
        }
        let threshold_span = GATING_THRESHOLD_INITIAL - self.gating_threshold;

        let sigmoid_gamma_mean = sigmoid(e.uptime_gamma, self.init_duration_mean, INIT_TRANSITION_MEAN);
        let gamma_mean = e.gamma_mean + ((e.gamma_initial_mean - e.gamma_mean) * sigmoid_gamma_mean);
        let gating_threshold_mean = self.gating_threshold
            + (threshold_span * sigmoid(e.uptime_gating, self.init_duration_mean, INIT_TRANSITION_MEAN));
        let sigmoid_gating_mean = sigmoid(index, gating_threshold_mean, GATING_THRESHOLD_TRANSITION);
        e.gamma_mean_now = sigmoid_gating_mean * gamma_mean;

        let sigmoid_gamma_variance = sigmoid(e.uptime_gamma, self.init_duration_variance, INIT_TRANSITION_VARIANCE);
        let gamma_variance = e.gamma_variance
            + ((e.gamma_initial_variance - e.gamma_variance) * (sigmoid_gamma_variance - sigmoid_gamma_mean));
        let gating_threshold_variance = self.gating_threshold
            + (threshold_span * sigmoid(e.uptime_gating, self.init_duration_variance, INIT_TRANSITION_VARIANCE));
        let sigmoid_gating_variance = sigmoid(index, gating_threshold_variance, GATING_THRESHOLD_TRANSITION);
        e.gamma_variance_now = sigmoid_gating_variance * gamma_variance;

        e.gating_duration_minutes +=
            (SAMPLING_INTERVAL / 60.0) * (((1.0 - sigmoid_gating_mean) * (1.0 + GATING_MAX_RATIO)) - GATING_MAX_RATIO);
        if e.gating_duration_minutes < 0.0 {
            e.gating_duration_minutes = 0.0;
        }
        if e.gating_duration_minutes > self.gating_max_duration_minutes {
            e.uptime_gating = 0.0;
        }
    }

    fn mox_model(&self, sraw: f32) -> f32 {
        match self.gas {
            Gas::Nox => ((sraw - self.model_mean) / SRAW_STD_NOX) * INDEX_GAIN,
            Gas::Voc => ((sraw - self.model_mean) / -(self.model_std + SRAW_STD_BONUS_VOC)) * INDEX_GAIN,
        }
    }

    /// The reference's scaled sigmoid. With the default tuning its shift is
    /// 0 for both gases, and the scale for negative samples 1, so both of
    /// its branches reduce to this.
    fn sigmoid_scaled(&self, sample: f32) -> f32 {
        let x = self.sigmoid_k * (sample - self.sigmoid_x0);
        if x < -50.0 {
            SIGMOID_L
        } else if x > 50.0 {
            0.0
        } else {
            SIGMOID_L / (1.0 + expf(x))
        }
    }
}

impl Lowpass {
    fn process(&mut self, sample: f32) -> f32 {
        if !self.initialized {
            self.x1 = sample;
            self.x2 = sample;
            self.x3 = sample;
            self.initialized = true;
        }
        self.x1 = ((1.0 - self.a1) * self.x1) + (self.a1 * sample);
        self.x2 = ((1.0 - self.a2) * self.x2) + (self.a2 * sample);
        let abs_delta = (self.x1 - self.x2).abs();
        let f1 = expf(LP_ALPHA * abs_delta);
        let tau_a = ((LP_TAU_SLOW - LP_TAU_FAST) * f1) + LP_TAU_FAST;
        let a3 = SAMPLING_INTERVAL / (SAMPLING_INTERVAL + tau_a);
        self.x3 = ((1.0 - a3) * self.x3) + (a3 * sample);
        self.x3
    }
}

/// The reference's logistic step: 1 well below `x0`, 0 well above, with
/// slope `k`.
fn sigmoid(sample: f32, x0: f32, k: f32) -> f32 {
    let x = k * (sample - x0);
    if x < -50.0 {
        1.0
    } else if x > 50.0 {
        0.0
    } else {
        1.0 / (1.0 + expf(x))
    }
}

/// A raw signal above its minimum, 1 to 32767, as a float.
#[expect(clippy::cast_precision_loss, reason = "1 to 32767, exact in an f32")]
const fn small(n: i32) -> f32 {
    n as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The signals the reference was run on: a steady signal with ±20 of
    /// noise from an LCG, and an event.
    struct Signal {
        lcg: u32,
        base: i32,
        event: (u32, u32, i32),
    }

    impl Signal {
        fn at(&mut self, t: u32) -> u16 {
            self.lcg = self.lcg.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let noise = i32::try_from((self.lcg >> 16) % 41).unwrap() - 20;
            let (from, to, step) = self.event;
            let event = if (from..to).contains(&t) { step } else { 0 };
            u16::try_from(self.base + event + noise).unwrap()
        }
    }

    /// Runs `gas` on `signal` for `samples` seconds, and gives the index
    /// every 300 samples.
    fn run(gas: Gas, mut signal: Signal, samples: u32) -> Vec<u16> {
        let mut index = GasIndex::new(gas);
        let mut out = Vec::new();
        for t in 0..samples {
            let value = index.process(signal.at(t));
            assert_eq!(value.is_none(), t < 46, "no index for the first 46 samples, sample {t}");
            if (t + 1) % 300 == 0 {
                out.push(value.unwrap());
            }
        }
        out
    }

    // From Sensirion's reference C, built with gcc and run on the same
    // signals: 30000 ± 20, then 400 lower (a VOC event) from 2 h to 2 h 15 min.
    const VOC_REFERENCE: [u16; 48] = [
        100, 101, 100, 100, 101, 101, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 101, 100,
        100, 100, 360, 359, 356, 100, 99, 100, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 100, 99, 100, 99,
        99,
    ];

    // 16000 ± 20, then 1500 higher (a NOx event) from 6 h to 6 h 10 min.
    const NOX_REFERENCE: [u16; 96] = [
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 4, 5,
        3, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    ];

    #[test]
    fn the_voc_index_matches_the_reference() {
        let signal = Signal { lcg: 1, base: 30_000, event: (7_200, 8_100, -400) };
        assert_eq!(run(Gas::Voc, signal, 4 * 3600), VOC_REFERENCE);
    }

    #[test]
    fn the_nox_index_matches_the_reference() {
        let signal = Signal { lcg: 1, base: 16_000, event: (21_600, 22_200, 1_500) };
        assert_eq!(run(Gas::Nox, signal, 8 * 3600), NOX_REFERENCE);
    }

    #[test]
    fn a_failed_measurement_is_skipped() {
        let mut index = GasIndex::new(Gas::Voc);
        for _ in 0..100 {
            index.process(30_000);
        }
        let settled = index.process(30_000);
        assert_eq!(index.process(0), settled, "0 repeats the last signal");
        assert_eq!(index.process(65_000), settled);
    }
}
