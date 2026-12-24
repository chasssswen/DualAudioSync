use std::f64::consts::PI;

const TAPS: usize = 12;
const HALF_TAPS: usize = TAPS / 2; // 6
const PHASES: usize = 1024;

/// High-quality, ultra-low group-delay (5.5 samples ≈ 0.11ms @ 48kHz) stereo polyphase
/// windowed-sinc resampler supporting arbitrary sample-rate conversion AND continuous
/// real-time fractional clock-drift adjustment with zero hot-path allocations.
pub struct StereoSincResampler {
    /// Precomputed filter bank: `(PHASES + 1)` rows of `TAPS` coefficients.
    table: Vec<[f32; TAPS]>,
    /// Ring/shift history of the last `TAPS` stereo input frames.
    history: [[f32; 2]; TAPS],
    /// Base ratio `src_rate / dst_rate`.
    base_ratio: f64,
    /// Fractional position in `[0.0, 1.0)` relative to center tap `HALF_TAPS - 1`.
    pos: f64,
}

impl StereoSincResampler {
    pub fn new(src_rate: u32, dst_rate: u32) -> Self {
        let base_ratio = src_rate.max(1) as f64 / dst_rate.max(1) as f64;
        // Scale cutoff when downsampling to prevent aliasing; keep passband clean near 1:1.
        let cutoff = if base_ratio > 1.0 {
            (0.92 / base_ratio).clamp(0.05, 0.96)
        } else {
            0.96
        };

        let table = build_polyphase_table(cutoff);

        Self {
            table,
            history: [[0.0; 2]; TAPS],
            base_ratio,
            pos: 0.0,
        }
    }

    /// Group delay introduced by this resampler, in source samples.
    pub fn group_delay_samples(&self) -> f64 {
        (HALF_TAPS as f64) - 0.5
    }

    pub fn base_ratio(&self) -> f64 {
        self.base_ratio
    }

    pub fn reset(&mut self) {
        self.history = [[0.0; 2]; TAPS];
        self.pos = 0.0;
    }

    #[inline]
    fn push_frame(&mut self, frame: [f32; 2]) {
        self.history.copy_within(1..TAPS, 0);
        self.history[TAPS - 1] = frame;
    }

    /// Generates one stereo output frame by pulling source frames as needed from `next_input`.
    /// `drift_ratio` is typically near `1.0` (e.g., `0.9995..=1.0005`).
    /// Returns `Some([l, r])` on success, or `None` if `next_input` ran dry (underrun).
    #[inline]
    pub fn next_output_frame<F>(&mut self, drift_ratio: f64, mut next_input: F) -> Option<[f32; 2]>
    where
        F: FnMut() -> Option<[f32; 2]>,
    {
        while self.pos >= 1.0 {
            let frame = next_input()?;
            self.push_frame(frame);
            self.pos -= 1.0;
        }

        let out = self.interpolate(self.pos);
        let step = (self.base_ratio * drift_ratio).clamp(0.1, 8.0);
        self.pos += step;
        Some(out)
    }

    #[inline]
    fn interpolate(&self, frac: f64) -> [f32; 2] {
        let phase_f = frac.clamp(0.0, 0.999_999_9) * (PHASES as f64);
        let idx = phase_f as usize;
        let alpha = (phase_f - idx as f64) as f32;
        let inv_alpha = 1.0 - alpha;

        let c0 = &self.table[idx];
        let c1 = &self.table[idx + 1];

        let mut out_l = 0.0f32;
        let mut out_r = 0.0f32;
        for k in 0..TAPS {
            let w = c0[k] * inv_alpha + c1[k] * alpha;
            let s = self.history[k];
            out_l += s[0] * w;
            out_r += s[1] * w;
        }
        [out_l, out_r]
    }
}

fn build_polyphase_table(cutoff: f64) -> Vec<[f32; TAPS]> {
    let mut table = Vec::with_capacity(PHASES + 1);
    let center = (HALF_TAPS - 1) as f64;
    let half_w = HALF_TAPS as f64;

    for p in 0..=PHASES {
        let frac = p as f64 / PHASES as f64;
        let mut coeffs = [0.0f64; TAPS];
        let mut sum = 0.0f64;

        for (k, c) in coeffs.iter_mut().enumerate() {
            let x = (center + frac) - (k as f64);
            let s = sinc(cutoff * x);
            let w = blackman_harris_window(x, half_w);
            let val = s * w;
            *c = val;
            sum += val;
        }

        let norm = if sum.abs() > 1e-12 { 1.0 / sum } else { 1.0 };
        let mut row = [0.0f32; TAPS];
        for k in 0..TAPS {
            row[k] = (coeffs[k] * norm) as f32;
        }
        table.push(row);
    }

    table
}

#[inline]
fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        let px = PI * x;
        px.sin() / px
    }
}

/// 4-term Blackman-Harris window defined for `x` in `[-half_w, half_w]`.
#[inline]
fn blackman_harris_window(x: f64, half_w: f64) -> f64 {
    if x.abs() >= half_w {
        return 0.0;
    }
    let u = (x + half_w) / (2.0 * half_w); // [0, 1]
    const A0: f64 = 0.35875;
    const A1: f64 = 0.48829;
    const A2: f64 = 0.14128;
    const A3: f64 = 0.01168;
    A0 - A1 * (2.0 * PI * u).cos() + A2 * (4.0 * PI * u).cos() - A3 * (6.0 * PI * u).cos()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_dc_signal_across_ratios() {
        for &(src, dst) in &[(48000, 48000), (48000, 44100), (44100, 48000), (96000, 48000)] {
            let mut r = StereoSincResampler::new(src, dst);
            let mut out = Vec::new();
            for _ in 0..200 {
                let frame = r.next_output_frame(1.0002, || Some([0.75, -0.5])).unwrap();
                out.push(frame);
            }
            // After warm-up past filter history, DC must be exact.
            let last = out[out.len() - 1];
            assert!((last[0] - 0.75).abs() < 1e-4, "src={src} dst={dst} got {}", last[0]);
            assert!((last[1] + 0.5).abs() < 1e-4, "src={src} dst={dst} got {}", last[1]);
        }
    }

    #[test]
    fn preserves_1khz_sine_at_small_drift() {
        let mut r = StereoSincResampler::new(48000, 48000);
        let mut idx = 0usize;
        let freq = 1000.0;
        let sr = 48000.0;
        let mut max_err = 0.0f32;
        for out_i in 0..2000 {
            let frame = r
                .next_output_frame(1.0, || {
                    let s = (2.0 * PI * freq * (idx as f64) / sr).sin() as f32;
                    idx += 1;
                    Some([s, s])
                })
                .unwrap();
            if out_i > 40 {
                // On out_i=0, pos=0 doesn't pull yet; idx=0 enters h[11] at out_i=1
                // and reaches center tap h[5] at out_i=7 (delay = HALF_TAPS + 1).
                let expected_idx = out_i as f64 - ((HALF_TAPS + 1) as f64);
                let expected = (2.0 * PI * freq * expected_idx / sr).sin() as f32;
                let err = (frame[0] - expected).abs();
                if err > max_err {
                    max_err = err;
                }
            }
        }
        assert!(max_err < 1e-3, "max sine error too high: {max_err}");
    }
}
