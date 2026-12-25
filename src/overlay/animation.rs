use std::time::Instant;

/// Smooth cubic Hermite fade curve mirrored from PowerToys `ZonesOverlay.cpp`.
#[inline]
pub fn smooth_step(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FadePhase {
    Hidden,
    FadingIn,
    Visible,
    FadingOut,
}

#[derive(Debug, Clone)]
pub struct FadeAnimator {
    phase: FadePhase,
    start: Instant,
    from_alpha: f32,
    current_alpha: f32,
    duration_ms: u32,
}

impl Default for FadeAnimator {
    fn default() -> Self {
        Self {
            phase: FadePhase::Hidden,
            start: Instant::now(),
            from_alpha: 0.0,
            current_alpha: 0.0,
            duration_ms: 0,
        }
    }
}

impl FadeAnimator {
    pub fn phase(&self) -> FadePhase {
        self.phase
    }

    pub fn alpha(&self) -> f32 {
        self.current_alpha
    }

    pub fn is_animating(&self) -> bool {
        matches!(self.phase, FadePhase::FadingIn | FadePhase::FadingOut)
    }

    pub fn begin_show(&mut self, duration_ms: u32, enabled: bool) {
        if !enabled || duration_ms == 0 {
            self.phase = FadePhase::Visible;
            self.current_alpha = 1.0;
            self.from_alpha = 1.0;
            self.duration_ms = 0;
            return;
        }
        if self.phase == FadePhase::Visible || self.phase == FadePhase::FadingIn {
            return;
        }
        self.from_alpha = self.current_alpha;
        self.start = Instant::now();
        self.duration_ms = duration_ms.max(1);
        self.phase = FadePhase::FadingIn;
    }

    pub fn begin_hide(&mut self, duration_ms: u32, enabled: bool) {
        if !enabled || duration_ms == 0 {
            self.phase = FadePhase::Hidden;
            self.current_alpha = 0.0;
            self.from_alpha = 0.0;
            self.duration_ms = 0;
            return;
        }
        if self.phase == FadePhase::Hidden || self.phase == FadePhase::FadingOut {
            return;
        }
        self.from_alpha = self.current_alpha;
        self.start = Instant::now();
        self.duration_ms = duration_ms.max(1);
        self.phase = FadePhase::FadingOut;
    }

    /// Advances the animation clock. Returns `true` when alpha changed or phase settled.
    pub fn tick(&mut self) -> bool {
        match self.phase {
            FadePhase::Hidden | FadePhase::Visible => false,
            FadePhase::FadingIn => {
                let elapsed = self.start.elapsed().as_secs_f32() * 1000.0;
                let t = smooth_step(elapsed / self.duration_ms as f32);
                self.current_alpha = self.from_alpha + (1.0 - self.from_alpha) * t;
                if elapsed >= self.duration_ms as f32 {
                    self.current_alpha = 1.0;
                    self.phase = FadePhase::Visible;
                }
                true
            }
            FadePhase::FadingOut => {
                let elapsed = self.start.elapsed().as_secs_f32() * 1000.0;
                let t = smooth_step(elapsed / self.duration_ms as f32);
                self.current_alpha = self.from_alpha * (1.0 - t);
                if elapsed >= self.duration_ms as f32 {
                    self.current_alpha = 0.0;
                    self.phase = FadePhase::Hidden;
                }
                true
            }
        }
    }
}
