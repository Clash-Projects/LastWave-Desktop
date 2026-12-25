//! 1:1 port of `src/features/{audio_output,equalizer}`.
//!
//! Each panel lives in its own module; the shared imports are re-exported so
//! the children can start with `use super::*;`.
//!
//! The import list is intentionally shared across the two panels: each name is
//! used by at least one of them, so it is not pruned per file.
#![allow(unused_imports)]

pub(crate) use std::sync::Arc;
pub(crate) use std::time::Duration;

pub(crate) use gpui::{
    canvas, div, prelude::*, px, AnyElement, Bounds, Context, Entity, FontWeight, MouseButton,
    PathBuilder, Pixels, Point, Rgba, Subscription, Window,
};
pub(crate) use gpui_component::{
    input::{InputEvent, InputState, TextInput},
    switch::Switch,
    tooltip::Tooltip,
};
pub(crate) use lastwave_core::{
    audio::{
        autoeq::AutoEqEntry,
        ear_calibration::{
            CalibrationStrength, EarCalibrationState, EarChannel, EarTestMode, ListenerResponse,
        },
    },
    models::{
        dac_device::DacDevice,
        equalizer_models::{
            eq_band_label, EqPreset, EqualizerPresets, ParametricEq, PeqFilter, PeqFilterKind,
            EQ_BAND_FREQS_HZ, EQ_MAX_GAIN_DB, MAX_USER_PRESETS,
        },
        output_path_status::BitPerfectReason,
    },
    state::AppState,
};

pub(crate) use crate::{
    components::{
        artwork::ArtworkCache,
        slider::{WaveSlider, WaveSliderState},
    },
    state::{AppHandle, PlayerUiState, RightPanelKind, ToastSeverity},
    theme::{icon_box, icon_box_px, with_alpha, AppTheme, IconSize, WaveIcon},
};

mod equalizer;
mod output_path;
mod remote;

pub use equalizer::EqualizerPanel;
pub use output_path::OutputPathSheet;
pub use remote::RemoteCard;
