//! An optional playback check using the normal stream and its report.

use hestia_core::{CodecPreference, StreamSettings, VideoRange};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HdrCheck {
    Auto,
    Hdr10,
    Hdr10Plus,
}

impl HdrCheck {
    pub(super) fn from_index(index: i32) -> Option<Self> {
        [Self::Auto, Self::Hdr10, Self::Hdr10Plus].get(index as usize).copied()
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Auto => "HDR (automatic)",
            Self::Hdr10 => "HDR10",
            Self::Hdr10Plus => "HDR10+",
        }
    }

    pub(super) fn apply(self, settings: &mut StreamSettings) {
        (settings.video_range, settings.codec) = match self {
            Self::Auto => (VideoRange::Hdr10Plus, CodecPreference::Auto),
            Self::Hdr10 => (VideoRange::Hdr, CodecPreference::Auto),
            Self::Hdr10Plus => (VideoRange::Hdr10Plus, CodecPreference::Auto),
        };
    }

    pub(super) fn result(
        self,
        ten_bit: Option<bool>,
        host_hdr: Option<bool>,
        dynamic_metadata: bool,
        new_pictures: u64,
        reports_pq: Option<bool>,
    ) -> &'static str {
        match (ten_bit, host_hdr) {
            (Some(false), _) => "No matching 10-bit format was negotiated.",
            (_, Some(false)) => "The host sent SDR for this session.",
            (_, None) => "The host did not confirm HDR for this session.",
            (None, Some(true)) => "The stream did not confirm its video format.",
            (Some(true), Some(true)) if self == Self::Hdr10Plus && !dynamic_metadata => {
                "HDR10 arrived. The stream contained no confirmed HDR10+ metadata."
            }
            (Some(true), Some(true)) if new_pictures < 2 => "HDR arrived, but video stopped progressing after startup.",
            (Some(true), Some(true)) if reports_pq == Some(false) => {
                "The decoder reported a transfer other than HDR PQ."
            }
            (Some(true), Some(true)) if reports_pq.is_none() => {
                "HDR reached the renderer. The decoder did not confirm PQ output."
            }
            (Some(true), Some(true)) if dynamic_metadata => "HDR10+ arrived and video reached the renderer.",
            (Some(true), Some(true)) => "HDR10 arrived and video reached the renderer.",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr10plus_needs_metadata_and_more_than_the_startup_picture() {
        let check = HdrCheck::Hdr10Plus;
        assert_eq!(
            check.result(Some(true), Some(false), false, 60, Some(true)),
            "The host sent SDR for this session."
        );
        assert_eq!(
            check.result(Some(true), Some(true), false, 60, Some(true)),
            "HDR10 arrived. The stream contained no confirmed HDR10+ metadata."
        );
        assert_eq!(
            check.result(Some(true), Some(true), true, 0, Some(true)),
            "HDR arrived, but video stopped progressing after startup."
        );
        assert_eq!(
            check.result(Some(true), Some(true), true, 60, Some(true)),
            "HDR10+ arrived and video reached the renderer."
        );
        assert_eq!(
            check.result(Some(true), Some(true), true, 60, None),
            "HDR reached the renderer. The decoder did not confirm PQ output."
        );
    }
}
