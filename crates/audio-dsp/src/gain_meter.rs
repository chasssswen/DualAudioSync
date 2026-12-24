/// One-pole exponential gain smoother to eliminate zipper noise on volume/mute changes.
pub struct GainSmoother {
    current: f32,
    target: f32,
    coeff: f32,
}

impl GainSmoother {
    pub fn new(sample_rate: u32, smooth_ms: f32, initial_gain: f32) -> Self {
        let tau_samples = (smooth_ms.max(0.5) / 1000.0) * (sample_rate.max(1) as f32);
        let coeff = 1.0 - (-1.0 / tau_samples).exp();
        Self {
            current: initial_gain,
            target: initial_gain,
            coeff,
        }
    }

    #[inline]
    pub fn set_target(&mut self, gain: f32) {
        self.target = gain;
    }

    #[inline]
    pub fn next_gain(&mut self) -> f32 {
        self.current += self.coeff * (self.target - self.current);
        if (self.target - self.current).abs() < 1e-6 {
            self.current = self.target;
        }
        self.current
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MeterSnapshot {
    pub peak_l: f32,
    pub peak_r: f32,
    pub rms_l: f32,
    pub rms_r: f32,
}

/// Lightweight per-block stereo peak and RMS level meter.
pub struct StereoMeter {
    peak_l: f32,
    peak_r: f32,
    sum_sq_l: f32,
    sum_sq_r: f32,
    count: u32,
}

impl StereoMeter {
    pub fn new() -> Self {
        Self {
            peak_l: 0.0,
            peak_r: 0.0,
            sum_sq_l: 0.0,
            sum_sq_r: 0.0,
            count: 0,
        }
    }

    #[inline]
    pub fn push(&mut self, frame: [f32; 2]) {
        let al = frame[0].abs();
        let ar = frame[1].abs();
        if al > self.peak_l {
            self.peak_l = al;
        }
        if ar > self.peak_r {
            self.peak_r = ar;
        }
        self.sum_sq_l += frame[0] * frame[0];
        self.sum_sq_r += frame[1] * frame[1];
        self.count += 1;
    }

    #[inline]
    pub fn take_snapshot(&mut self) -> MeterSnapshot {
        let n = self.count.max(1) as f32;
        let snap = MeterSnapshot {
            peak_l: self.peak_l.min(2.0),
            peak_r: self.peak_r.min(2.0),
            rms_l: (self.sum_sq_l / n).sqrt().min(2.0),
            rms_r: (self.sum_sq_r / n).sqrt().min(2.0),
        };
        self.peak_l = 0.0;
        self.peak_r = 0.0;
        self.sum_sq_l = 0.0;
        self.sum_sq_r = 0.0;
        self.count = 0;
        snap
    }
}

impl Default for StereoMeter {
    fn default() -> Self {
        Self::new()
    }
}

/// Converts linear amplitude (`0.0..=1.5`) to dBFS clamped to `[-60.0, +6.0]`.
#[inline]
pub fn linear_to_db(amp: f32) -> f32 {
    if amp <= 1e-4 {
        -60.0
    } else {
        (20.0 * amp.log10()).clamp(-60.0, 6.0)
    }
}
