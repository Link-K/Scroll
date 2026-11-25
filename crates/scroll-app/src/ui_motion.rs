use std::time::Duration;

use gpui_kit::base::motion::{Presence, Transition as MotionTransition, TransitionId};
use gpui_kit::{Pixels, px};

pub const FAST: Duration = Duration::from_millis(120);
pub const BASE: Duration = Duration::from_millis(160);
pub const PANEL: Duration = Duration::from_millis(180);
pub const OVERLAY_EXIT: Duration = Duration::from_millis(160);

pub fn ease_out_cubic(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    1.0 - (1.0 - value).powi(3)
}

fn ease_in_out_cubic(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value < 0.5 {
        4.0 * value.powi(3)
    } else {
        1.0 - (-2.0 * value + 2.0).powi(3) / 2.0
    }
}

pub fn fast_transition() -> MotionTransition {
    MotionTransition::new(FAST).ease(ease_out_cubic)
}

pub fn panel_transition() -> MotionTransition {
    MotionTransition::new(PANEL).ease(ease_in_out_cubic)
}

pub fn overlay_presence(id: impl Into<TransitionId>, present: bool) -> Presence {
    Presence::new(id, present).transition(MotionTransition::new(BASE).ease(ease_out_cubic))
}

pub fn overlay_lift(progress: f32) -> Pixels {
    px((1.0 - progress.clamp(0.0, 1.0)) * 6.0)
}
