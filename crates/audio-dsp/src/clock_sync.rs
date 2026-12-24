/// Configuration for the PI delay-locked-loop (DLL) clock-drift controller.
#[derive(Debug, Clone, Copy)]
pub struct ClockSyncConfig {
    /// Source sample rate in Hz.
    pub src_rate: u32,
    /// Target ring-buffer fill level in source frames.
    pub target_frames: f64,
    /// Low-pass smoothing time constant for fill-level observations (seconds).
    pub filter_tau_sec: f64,
    /// Proportional gain (1/sec).
    pub kp: f64,
    /// Integral gain (1/sec^2).
    pub ki: f64,
    /// Max steady-state integral drift compensation (fraction, e.g. 0.002 = ±2000 ppm).
    pub max_integral: f64,
    /// Max total instantaneous ratio deviation (fraction, e.g. 0.005 = ±5000 ppm).
    pub max_deviation: f64,
}

impl ClockSyncConfig {
    pub fn low_latency(src_rate: u32, target_ms: f64) -> Self {
        // Critically-damped, jitter-immune PI loop for asynchronous audio crystal tracking.
        // Real DAC crystals differ by 5..150 ppm; clamping integral to ±500 ppm prevents startup
        // windup while seamlessly absorbing any hardware crystal mismatch.
        Self {
            src_rate: src_rate.max(1),
            target_frames: (target_ms / 1000.0) * (src_rate.max(1) as f64),
            filter_tau_sec: 0.45,
            kp: 0.40,
            ki: 0.04,
            max_integral: 0.0005, // ±500 ppm
            max_deviation: 0.003, // ±3000 ppm
        }
    }
}

/// PI closed-loop clock synchronization controller.
/// Tracks the crystal clock frequency mismatch between two independent audio devices
/// and outputs a smooth fractional resampling ratio (`1.0 + u`) to lock buffer fill
/// at a low target latency without audible pitch shifts or long-term drift.
pub struct ClockSyncController {
    cfg: ClockSyncConfig,
    filtered_err_sec: f64,
    integral: f64,
    current_ratio: f64,
    initialized: bool,
}

impl ClockSyncController {
    pub fn new(cfg: ClockSyncConfig) -> Self {
        Self {
            cfg,
            filtered_err_sec: 0.0,
            integral: 0.0,
            current_ratio: 1.0,
            initialized: false,
        }
    }

    pub fn set_target_ms(&mut self, target_ms: f64) {
        self.cfg.target_frames = (target_ms / 1000.0) * (self.cfg.src_rate as f64);
    }

    /// Resets transient error (e.g. after a hard buffer re-center) while preserving
    /// the learned steady-state crystal drift integral.
    pub fn reset_transient(&mut self) {
        self.filtered_err_sec = 0.0;
        self.initialized = false;
    }

    /// Full reset (e.g. when restarting stream on a new device).
    pub fn reset_all(&mut self) {
        self.filtered_err_sec = 0.0;
        self.integral = 0.0;
        self.current_ratio = 1.0;
        self.initialized = false;
    }

    /// Updates the controller with the current ring-buffer fill level (in source frames)
    /// and elapsed time `dt_sec` since the last update.
    /// Returns the new smooth `drift_ratio` around `1.0`.
    pub fn update(&mut self, current_fill_frames: f64, dt_sec: f64) -> f64 {
        let dt = dt_sec.clamp(0.0005, 0.1);
        let raw_err_sec = (current_fill_frames - self.cfg.target_frames) / (self.cfg.src_rate as f64);

        if !self.initialized {
            self.filtered_err_sec = raw_err_sec;
            self.initialized = true;
        } else {
            let alpha = 1.0 - (-dt / self.cfg.filter_tau_sec.max(0.01)).exp();
            self.filtered_err_sec += alpha * (raw_err_sec - self.filtered_err_sec);
        }

        // Update integral with anti-windup clamping.
        self.integral = (self.integral + self.cfg.ki * self.filtered_err_sec * dt)
            .clamp(-self.cfg.max_integral, self.cfg.max_integral);

        let u = (self.cfg.kp * self.filtered_err_sec + self.integral)
            .clamp(-self.cfg.max_deviation, self.cfg.max_deviation);

        self.current_ratio = 1.0 + u;
        self.current_ratio
    }

    pub fn current_ratio(&self) -> f64 {
        self.current_ratio
    }

    /// Estimated steady-state clock drift in parts-per-million (ppm).
    pub fn learned_drift_ppm(&self) -> f64 {
        self.integral * 1_000_000.0
    }

    /// Instantaneous total ratio offset in ppm.
    pub fn total_offset_ppm(&self) -> f64 {
        (self.current_ratio - 1.0) * 1_000_000.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_100ppm_clock_drift_and_locks_buffer() {
        let sr = 48_000u32;
        let target_ms = 4.0;
        let mut ctrl = ClockSyncController::new(ClockSyncConfig::low_latency(sr, target_ms));

        let mut fill = (target_ms / 1000.0) * sr as f64;
        let true_src_rate = 48_000.0 * 1.0001; // +100 ppm faster source crystal
        let dst_block = 128.0; // 2.67ms render callback
        let dt = dst_block / 48_000.0;

        for _ in 0..25000 {
            // ~66 seconds simulated
            let ratio = ctrl.update(fill, dt);
            // Source pushes true_src_rate * dt frames; render pulls dst_block * ratio frames
            fill += true_src_rate * dt - dst_block * ratio;
        }

        let final_fill_ms = fill / sr as f64 * 1000.0;
        assert!(
            (final_fill_ms - target_ms).abs() < 0.15,
            "fill should converge to {target_ms}ms, got {final_fill_ms:.3}ms"
        );
        assert!(
            (ctrl.learned_drift_ppm() - 100.0).abs() < 5.0,
            "learned drift should be ~100ppm, got {:.2}ppm",
            ctrl.learned_drift_ppm()
        );
    }
}
