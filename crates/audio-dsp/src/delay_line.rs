/// Click-free stereo delay line supporting smooth real-time delay compensation (0..max_ms).
pub struct StereoDelayLine {
    buf: Vec<[f32; 2]>,
    write_pos: usize,
    sample_rate: u32,
    current_delay_samples: f32,
    target_delay_samples: f32,
    slew_per_sample: f32,
}

impl StereoDelayLine {
    pub fn new(sample_rate: u32, max_delay_ms: f32) -> Self {
        let sr = sample_rate.max(1);
        let max_samples = ((max_delay_ms / 1000.0) * sr as f32).ceil() as usize + 8;
        Self {
            buf: vec![[0.0; 2]; max_samples.max(16)],
            write_pos: 0,
            sample_rate: sr,
            current_delay_samples: 0.0,
            target_delay_samples: 0.0,
            // Smoothly slew up to ~20ms of delay change over ~100ms to avoid clicks/zipper noise.
            slew_per_sample: 0.2,
        }
    }

    pub fn set_delay_ms(&mut self, delay_ms: f32) {
        let max_delay = (self.buf.len() - 4) as f32;
        self.target_delay_samples =
            ((delay_ms.max(0.0) / 1000.0) * self.sample_rate as f32).min(max_delay);
    }

    pub fn reset(&mut self) {
        for s in &mut self.buf {
            *s = [0.0; 2];
        }
        self.write_pos = 0;
        self.current_delay_samples = self.target_delay_samples;
    }

    #[inline]
    pub fn process(&mut self, input: [f32; 2]) -> [f32; 2] {
        let len = self.buf.len();
        self.buf[self.write_pos] = input;

        // Slew delay smoothly toward target.
        let diff = self.target_delay_samples - self.current_delay_samples;
        if diff.abs() <= self.slew_per_sample {
            self.current_delay_samples = self.target_delay_samples;
        } else {
            self.current_delay_samples += diff.signum() * self.slew_per_sample;
        }

        let out = if self.current_delay_samples < 0.001 {
            input
        } else {
            let d_floor = self.current_delay_samples.floor() as usize;
            let frac = self.current_delay_samples - d_floor as f32;
            let idx0 = (self.write_pos + len - (d_floor % len)) % len;
            let idx1 = (idx0 + len - 1) % len;
            let s0 = self.buf[idx0];
            let s1 = self.buf[idx1];
            [
                s0[0] + (s1[0] - s0[0]) * frac,
                s0[1] + (s1[1] - s0[1]) * frac,
            ]
        };

        self.write_pos += 1;
        if self.write_pos == len {
            self.write_pos = 0;
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_delay_is_exact_passthrough() {
        let mut dl = StereoDelayLine::new(48000, 50.0);
        dl.set_delay_ms(0.0);
        assert_eq!(dl.process([0.5, -0.25]), [0.5, -0.25]);
    }

    #[test]
    fn fixed_delay_shifts_impulse_accurately() {
        let mut dl = StereoDelayLine::new(1000, 50.0);
        dl.set_delay_ms(10.0); // 10 samples
        dl.reset();

        let mut peak_idx = None;
        for i in 0..30 {
            let x = if i == 0 { [1.0, 1.0] } else { [0.0, 0.0] };
            let y = dl.process(x);
            if y[0] > 0.9 {
                peak_idx = Some(i);
            }
        }
        assert_eq!(peak_idx, Some(10));
    }
}
