//! Studio presets on the recorded media clock.
use crate::{color::Rgba, EditPlan};
use serde::{Deserialize, Serialize};

/// The background behind the framed capture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Background {
    /// Preserve the output's transparent margins instead of painting a
    /// backdrop. Studio's "None" preset uses this; it is intentionally not a
    /// dark solid that merely happens to look minimal in the editor preview.
    Transparent,
    Solid {
        color: Rgba,
    },
    LinearGradient {
        from: Rgba,
        to: Rgba,
        angle_deg: f64,
    },
    Image {
        path: String,
    },
    /// A blurred, scaled copy of the source frame.
    BlurScreen {
        sigma: f64,
    },
}

impl Default for Background {
    fn default() -> Self {
        // A soft neutral gradient — pleasant default backdrop.
        Background::LinearGradient {
            from: Rgba::rgb(36, 40, 54),
            to: Rgba::rgb(18, 20, 28),
            angle_deg: 135.0,
        }
    }
}

/// Live Studio choices cannot introduce a file reference into a recording plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioBackground {
    Gradient,
    Solid,
    None,
    BlurScreen,
}

impl StudioBackground {
    pub fn background(self) -> Background {
        match self {
            Self::Gradient => Background::default(),
            Self::Solid => Background::Solid {
                color: Rgba::rgb(18, 20, 28),
            },
            Self::None => Background::Transparent,
            Self::BlurScreen => Background::BlurScreen { sigma: 8.0 },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundKeyframe {
    pub t_ms: u64,
    pub style: StudioBackground,
}

impl EditPlan {
    pub fn studio_background_at(&self, t_ms: u64) -> Option<StudioBackground> {
        let n = self.background_timeline.partition_point(|k| k.t_ms <= t_ms);
        n.checked_sub(1).map(|i| self.background_timeline[i].style)
    }

    pub fn uses_blur_screen(&self) -> bool {
        matches!(self.background, Background::BlurScreen { .. })
            || self
                .background_timeline
                .iter()
                .any(|k| k.style == StudioBackground::BlurScreen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_background_legacy_and_timed_plan_round_trip() {
        let mut plan = EditPlan::empty(320, 180, 4000, 30.);
        let legacy = serde_json::to_value(&plan).unwrap();
        assert!(legacy.get("background_timeline").is_none());
        assert_eq!(serde_json::from_value::<EditPlan>(legacy).unwrap(), plan);
        plan.background_timeline.push(BackgroundKeyframe {
            t_ms: 1250,
            style: StudioBackground::BlurScreen,
        });
        let saved = serde_json::to_vec(&plan).unwrap();
        let restored: EditPlan = serde_json::from_slice(&saved).unwrap();
        restored.validate().unwrap();
        assert_eq!(plan, restored);
        assert!(restored.uses_blur_screen());
        assert_eq!(restored.studio_background_at(1249), None);
        assert_eq!(
            restored.studio_background_at(1250),
            Some(StudioBackground::BlurScreen)
        );
    }

    #[test]
    fn studio_background_requires_ordered_bounded_keys() {
        for times in [[500, 500], [900, 899], [10, 1001]] {
            let mut plan = EditPlan::empty(320, 180, 1000, 30.);
            plan.background_timeline = times
                .into_iter()
                .map(|t_ms| BackgroundKeyframe {
                    t_ms,
                    style: StudioBackground::Solid,
                })
                .collect();
            assert!(plan.validate().is_err());
        }
    }
}
