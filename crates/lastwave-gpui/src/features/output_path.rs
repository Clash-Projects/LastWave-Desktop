//! Signal path & audio output sheet.
use super::*;
use crate::components::controls::LwSwitch;
use crate::components::ScrollSurface as _;

// OutputPathSheet (1:1 port of `src/features/audio_output/OutputPathSheet.svelte`)

#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeTone {
    Clean,
    Modified,
    Warn,
}

struct SignalPathStep {
    label: String,
    value: String,
    detail: Option<String>,
    badge: Option<&'static str>,
    flags: Vec<&'static str>,
    tone: NodeTone,
}

struct SignalCheckItem {
    label: &'static str,
    detail: String,
    passed: bool,
}

/// Real-time Signal & Output Path sheet (1:1 port of `src/features/audio_output/OutputPathSheet.svelte`).
pub struct OutputPathSheet {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub player: PlayerUiState,
    refreshing_devices: bool,
}

impl OutputPathSheet {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Self {
        let initial = app_state.playback.snapshot();
        Self {
            theme,
            app_state,
            app_handle,
            artwork,
            player: PlayerUiState::from_snapshot(&initial),
            refreshing_devices: false,
        }
    }

    fn format_pcm(hz: i32, bits: i32) -> String {
        if hz <= 0 {
            return "—".to_string();
        }
        let khz = if hz % 1000 == 0 {
            format!("{} kHz", hz / 1000)
        } else {
            format!("{:.1} kHz", f64::from(hz) / 1000.0)
        };
        if bits > 0 {
            format!("{khz} / {bits}-bit")
        } else {
            khz
        }
    }

    fn format_gain_db(vol_ratio: f32) -> String {
        let clamped = vol_ratio.clamp(0.0, 1.0);
        if clamped >= 0.999 {
            "0.0 dB".to_string()
        } else if clamped <= 0.0001 {
            "-∞ dB".to_string()
        } else {
            let db = 20.0 * (clamped as f64).log10();
            format!("{db:.1} dB")
        }
    }

    fn device_driver(platform: &str, dev: Option<&DacDevice>) -> String {
        if let Some(d) = dev {
            if !d.enumerator.trim().is_empty() {
                return d.enumerator.clone();
            }
            if d.id.starts_with("coreaudio/") {
                return "CoreAudio".to_string();
            }
            if d.id.starts_with("pipewire/") {
                return "PipeWire".to_string();
            }
            if d.id.starts_with("alsa/") {
                return "ALSA".to_string();
            }
        }
        match platform {
            "macos" => "CoreAudio".to_string(),
            "linux" => "PipeWire".to_string(),
            _ => "WASAPI".to_string(),
        }
    }

    fn device_max_depth(dev: &DacDevice) -> i32 {
        dev.formats.iter().map(|f| f.bit_depth).max().unwrap_or(24)
    }

    fn device_max_rate(dev: &DacDevice) -> i32 {
        dev.formats
            .iter()
            .map(|f| f.sample_rate_hz)
            .max()
            .unwrap_or(48_000)
    }

    fn format_driver_mode(platform: &str, driver: &str, exclusive: bool) -> String {
        if !exclusive {
            return format!("{driver} · Shared");
        }
        match platform {
            "macos" => format!("{driver} · Hog Mode"),
            "linux" => {
                if driver == "ALSA" {
                    "ALSA · Direct Exclusive".to_string()
                } else {
                    format!("{driver} · Passthrough")
                }
            }
            _ => format!("{driver} · Exclusive"),
        }
    }

    fn describe_reason(
        platform: &str,
        reason: BitPerfectReason,
        err: Option<&str>,
        vol_ratio: f32,
        exclusive_requested: bool,
    ) -> (bool, &'static str, Option<String>) {
        if let Some(e) = err {
            return (false, "Exclusive Error", Some(e.to_string()));
        }
        let driver_name = match platform {
            "macos" => "CoreAudio",
            "linux" => "ALSA / PipeWire",
            _ => "WASAPI",
        };
        let off_reason = match platform {
            "macos" => "CoreAudio Hog mode is off",
            "linux" => "Direct bit-perfect output is off",
            _ => "WASAPI Exclusive mode is off",
        };
        match reason {
            BitPerfectReason::BitPerfect => (true, "Bit-Perfect", None),
            BitPerfectReason::SharedMode => (
                false,
                "Shared / Mixer",
                Some(if exclusive_requested {
                    format!("{driver_name} shared mixer in path")
                } else {
                    off_reason.to_string()
                }),
            ),
            BitPerfectReason::ExclusiveUnavailable => (
                false,
                "Shared / Mixer",
                Some("Exclusive output unavailable on selected device".to_string()),
            ),
            BitPerfectReason::DeviceUnavailable => (
                false,
                "Unavailable",
                Some("Output device unavailable".to_string()),
            ),
            BitPerfectReason::PeqActive => (
                false,
                "DSP Active",
                Some(
                    "Parametric EQ DSP is active — disable EQ for bit-perfect pass-through"
                        .to_string(),
                ),
            ),
            BitPerfectReason::DspActive => (
                false,
                "DSP Active",
                Some("Audio DSP processing is active".to_string()),
            ),
            BitPerfectReason::LoudnessActive => (
                false,
                "DSP Active",
                Some("Loudness normalization is on — turn Off for bit-perfect output".to_string()),
            ),
            BitPerfectReason::AutoMixActive => (
                false,
                "DSP Active",
                Some("Timed AutoMix is active".to_string()),
            ),
            BitPerfectReason::CrossfadeActive => (
                false,
                "DSP Active",
                Some("Crossfade is enabled — turn Off for bit-perfect output".to_string()),
            ),
            BitPerfectReason::SpeedNotUnity => (
                false,
                "DSP Active",
                Some("Playback speed ≠ 1.0x".to_string()),
            ),
            BitPerfectReason::PitchNotUnity => (
                false,
                "DSP Active",
                Some("Playback pitch ≠ 1.0x".to_string()),
            ),
            BitPerfectReason::SoftwareVolume => (
                false,
                "Software Vol",
                Some(format!(
                    "Software volume at {}% — set 100% for bit-perfect",
                    (vol_ratio * 100.0).round() as i32
                )),
            ),
            BitPerfectReason::Resampling => (
                false,
                "Resampling",
                Some("Sample rate converted to match device capabilities".to_string()),
            ),
            BitPerfectReason::FormatConversion | BitPerfectReason::FormatUnsupported => (
                false,
                "Converted",
                Some("Native PCM format unavailable on selected device".to_string()),
            ),
        }
    }

    fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        if self.refreshing_devices {
            return;
        }
        self.refreshing_devices = true;
        cx.notify();

        let audio = Arc::clone(&self.app_state.audio_output);
        cx.spawn(async move |this, cx| {
            audio.refresh_devices().await;
            let _ = this.update(cx, |view, cx| {
                view.refreshing_devices = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn tone_color(&self, tone: NodeTone) -> Rgba {
        match tone {
            NodeTone::Clean => self.theme.success,
            NodeTone::Modified => self.theme.warn,
            NodeTone::Warn => self.theme.danger,
        }
    }
}

impl Render for OutputPathSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.app_state.audio_output.refresh_path();
        let out_state = self.app_state.audio_output.state();
        let path = &out_state.path;
        let eq_state = self.app_state.equalizer.state();
        let prefs = &self.app_state.prefs;

        let platform = if out_state.platform.is_empty() {
            std::env::consts::OS
        } else {
            out_state.platform.as_str()
        };
        let device = out_state.selected().cloned();
        let track = self.player.current_track.as_ref();

        let vol_ratio = if self.player.muted {
            0.0
        } else {
            self.player.volume.clamp(0.0, 1.0)
        };
        let vol_pct = (vol_ratio * 100.0).round() as i32;
        let unity_vol = vol_pct >= 100;

        let exclusive_on = path.exclusive_active;
        let eq_active = path.peq_active || eq_state.enabled;
        let clarity_on = !eq_active && !exclusive_on && eq_state.clarity;
        let loudness_mode = prefs.loudness_mode();
        let loudness_on = loudness_mode != "off";
        let crossfade_on = path.crossfade || prefs.crossfade_enabled();
        let auto_mix_on = prefs.auto_mix_enabled();
        let speed_val = if (path.speed - 1.0).abs() > 0.005 {
            path.speed
        } else {
            self.player.speed
        };
        let speed_changed = (speed_val - 1.0).abs() > 0.005;

        let mut dsp_modifiers = Vec::new();
        if eq_active {
            if let Some(ref auto) = eq_state.autoeq {
                dsp_modifiers.push(format!("AutoEQ ({})", auto.name));
            } else {
                dsp_modifiers.push(format!("15-Band PEQ ({})", eq_state.preset_name));
            }
        }
        if clarity_on {
            dsp_modifiers.push("Studio Master Clarity".to_string());
        }
        if loudness_on {
            dsp_modifiers.push(format!("Loudness ({loudness_mode})"));
        }
        if crossfade_on {
            dsp_modifiers.push(format!("Crossfade ({}s)", prefs.crossfade_seconds()));
        }
        if auto_mix_on {
            dsp_modifiers.push("Timed AutoMix".to_string());
        }
        if speed_changed {
            dsp_modifiers.push(format!("Speed {speed_val:.2}×"));
        }

        let (bit_perfect_active, status_badge, blocking_reason) = Self::describe_reason(
            platform,
            path.reason,
            path.error.as_deref(),
            vol_ratio,
            out_state.exclusive_requested,
        );

        let src_hz = path
            .source
            .map(|s| s.sample_rate_hz)
            .filter(|&r| r > 0)
            .unwrap_or_else(|| track.map(|t| t.sample_rate_hz as i32).unwrap_or(0));
        let src_bits = path
            .source
            .map(|s| s.bit_depth)
            .filter(|&b| b > 0)
            .unwrap_or_else(|| track.map(|t| t.bit_depth).unwrap_or(0));
        let out_hz = path
            .output
            .map(|o| o.sample_rate_hz)
            .filter(|&r| r > 0)
            .unwrap_or(src_hz);
        let out_bits = path
            .output
            .map(|o| o.bit_depth)
            .filter(|&b| b > 0)
            .unwrap_or(src_bits);

        let resampled = path.resampling || (src_hz > 0 && out_hz > 0 && src_hz != out_hz);
        let bit_converted = src_bits > 0 && out_bits > 0 && src_bits != out_bits;
        let source_is_lossless = track.is_some_and(|t| t.is_lossless);
        let hw_vol = exclusive_on && path.hardware_volume;
        let has_dsp = !dsp_modifiers.is_empty();
        let vol_clean = exclusive_on && (hw_vol || (unity_vol && !has_dsp && !resampled));
        let rate_matched = src_hz > 0 && out_hz > 0 && src_hz == out_hz && !resampled;
        let device_available = !path.device_name.is_empty() || device.is_some();

        let mut fidelity = if source_is_lossless { 100i32 } else { 78i32 };
        if !exclusive_on {
            fidelity -= 20;
        }
        if has_dsp {
            fidelity -= 10;
        }
        if resampled {
            fidelity -= 8;
        }
        if !hw_vol && !unity_vol {
            fidelity -= 5;
        }
        if !bit_perfect_active && fidelity == 100 {
            fidelity = 95;
        }
        fidelity = fidelity.clamp(15, 100);

        let fidelity_note = if bit_perfect_active {
            "Untouched lossless pass-through"
        } else if !exclusive_on && has_dsp {
            "Shared OS mixer · DSP active"
        } else if !exclusive_on {
            "Shared OS mixer in path"
        } else if has_dsp {
            "Exclusive path · DSP active"
        } else if resampled {
            "Exclusive path · Resampled"
        } else {
            "Lossy stream transport"
        };

        let dsp_score = if has_dsp { "Float32" } else { "—" };
        let dsp_summary = if has_dsp {
            "Float32 · Active DSP"
        } else {
            "Float64/Float32 · No DSP"
        };
        let dsp_detail = if has_dsp {
            format!(
                "{} active stage{}",
                dsp_modifiers.len(),
                if dsp_modifiers.len() == 1 { "" } else { "s" }
            )
        } else {
            "Bypassed".to_string()
        };

        let mut flags = Vec::new();
        if rate_matched {
            flags.push("FOLLOW_SR");
        }
        if exclusive_on {
            flags.push("EXCLUSIVE");
        } else {
            flags.push("SHARED_MIXER");
        }
        if has_dsp {
            flags.push("FLOAT32_DSP");
        } else {
            flags.push("BYPASS_DSP");
        }
        if hw_vol {
            flags.push("HW_VOLUME");
        } else if unity_vol {
            flags.push("UNITY_GAIN");
        } else {
            flags.push("SW_GAIN");
        }
        if source_is_lossless {
            flags.push("LOSSLESS");
        }
        if bit_perfect_active {
            flags.push("BIT_PERFECT");
        }

        let driver_str = Self::device_driver(platform, device.as_ref());
        let driver_mode = Self::format_driver_mode(platform, &driver_str, exclusive_on);
        let gain_db = Self::format_gain_db(vol_ratio);

        let source_origin = match track {
            Some(t) if t.is_local => "Local file",
            Some(t) if t.is_downloaded => "Downloaded offline",
            Some(_) if source_is_lossless => "Lossless stream",
            _ => "Lossy stream",
        };

        let steps = vec![
            SignalPathStep {
                label: "Source".to_string(),
                value: match track {
                    Some(t) => format!(
                        "{} · {}",
                        if t.codec.is_empty() {
                            "PCM".to_string()
                        } else {
                            t.codec.to_uppercase()
                        },
                        Self::format_pcm(src_hz, src_bits)
                    ),
                    None => "No track loaded".to_string(),
                },
                detail: track.map(|t| {
                    if t.bitrate_kbps > 0 {
                        format!("{source_origin} · {} kbps", t.bitrate_kbps)
                    } else {
                        source_origin.to_string()
                    }
                }),
                badge: track.map(|t| {
                    if !self.player.quality_badge.is_empty() && t.is_lossless {
                        if src_hz >= 88_200 {
                            "Hi-Res"
                        } else {
                            "Lossless"
                        }
                    } else if t.is_lossless {
                        "Lossless"
                    } else {
                        "Lossy"
                    }
                }),
                flags: Vec::new(),
                tone: if track.is_none() || source_is_lossless {
                    NodeTone::Clean
                } else {
                    NodeTone::Modified
                },
            },
            SignalPathStep {
                label: "Processing & DSP".to_string(),
                value: if dsp_modifiers.is_empty() {
                    "Bypassed (Untouched PCM)".to_string()
                } else {
                    dsp_modifiers.join(" · ")
                },
                detail: Some(if out_hz > 0 {
                    format!("{dsp_summary} · {} kHz pipeline", out_hz / 1000)
                } else {
                    dsp_summary.to_string()
                }),
                badge: Some(if dsp_modifiers.is_empty() {
                    "Bypassed"
                } else {
                    "Active"
                }),
                flags: Vec::new(),
                tone: if dsp_modifiers.is_empty() {
                    NodeTone::Clean
                } else {
                    NodeTone::Modified
                },
            },
            SignalPathStep {
                label: "Audio Driver & Clock".to_string(),
                value: driver_mode,
                detail: Some(if let Some(ref err) = path.error {
                    err.clone()
                } else if exclusive_on {
                    if resampled {
                        format!("Resampled to {}", Self::format_pcm(out_hz, out_bits))
                    } else if bit_converted {
                        format!("Packed to {}", Self::format_pcm(out_hz, out_bits))
                    } else if out_hz > 0 {
                        format!(
                            "Native clock match · {}",
                            Self::format_pcm(out_hz, out_bits)
                        )
                    } else {
                        "OS mixer bypassed".to_string()
                    }
                } else if out_hz > 0 {
                    format!("OS mixer in path · {}", Self::format_pcm(out_hz, out_bits))
                } else {
                    "OS mixer in path".to_string()
                }),
                badge: Some(if path.error.is_some() {
                    "Error"
                } else if exclusive_on && !resampled {
                    "Direct"
                } else if resampled {
                    "Resampled"
                } else {
                    "Mixer"
                }),
                flags,
                tone: if path.error.is_some() {
                    NodeTone::Warn
                } else if exclusive_on && !resampled && !bit_converted {
                    NodeTone::Clean
                } else {
                    NodeTone::Modified
                },
            },
            SignalPathStep {
                label: "Volume Stage".to_string(),
                value: if hw_vol {
                    format!("DAC Hardware Volume ({vol_pct}%)")
                } else if exclusive_on && unity_vol {
                    "100% Unity Gain (Transparent)".to_string()
                } else if unity_vol {
                    "System Mixer · Unity Gain (100%)".to_string()
                } else {
                    format!("Software Attenuation ({vol_pct}%)")
                },
                detail: Some(if hw_vol {
                    format!("Gain: {gain_db} · Hardware DAC control")
                } else if !unity_vol && exclusive_on {
                    format!("Gain: {gain_db} · Set volume to 100% for bit-perfect output")
                } else {
                    format!(
                        "Gain: {gain_db}{}",
                        if !exclusive_on {
                            " · Routed through OS mixer"
                        } else {
                            ""
                        }
                    )
                }),
                badge: Some(if hw_vol {
                    if bit_perfect_active {
                        "Bit-Perfect"
                    } else {
                        "Hardware"
                    }
                } else if unity_vol && exclusive_on && !has_dsp && !resampled {
                    "Bit-Perfect"
                } else if unity_vol && !exclusive_on {
                    "Mixer"
                } else if unity_vol {
                    "Unity"
                } else {
                    "Scaled"
                }),
                flags: Vec::new(),
                tone: if vol_clean {
                    NodeTone::Clean
                } else {
                    NodeTone::Modified
                },
            },
            SignalPathStep {
                label: "Output Endpoint".to_string(),
                value: if !path.device_name.is_empty() {
                    path.device_name.clone()
                } else {
                    device
                        .as_ref()
                        .map(DacDevice::display_name)
                        .unwrap_or_else(|| "System Default".to_string())
                },
                detail: device.as_ref().map(|d| {
                    format!(
                        "{} · up to {}-bit / {} kHz",
                        Self::device_driver(platform, Some(d)),
                        Self::device_max_depth(d),
                        Self::device_max_rate(d) / 1000
                    )
                }),
                badge: Some(if bit_perfect_active {
                    "Bit-Perfect"
                } else if exclusive_on {
                    "Direct"
                } else if device.as_ref().is_some_and(|d| !d.exclusive_supported) {
                    "Shared only"
                } else {
                    "Shared"
                }),
                flags: Vec::new(),
                tone: if bit_perfect_active {
                    NodeTone::Clean
                } else {
                    NodeTone::Modified
                },
            },
        ];

        let checks = vec![
            SignalCheckItem {
                label: "Source Stream",
                detail: if source_is_lossless {
                    "Lossless PCM source".to_string()
                } else {
                    "Lossy stream decoded to PCM".to_string()
                },
                passed: source_is_lossless,
            },
            SignalCheckItem {
                label: "Sample Rate Clock",
                detail: if rate_matched {
                    "Native rate match (no resampler)".to_string()
                } else if exclusive_on {
                    "Resampled to nearest supported DAC rate".to_string()
                } else {
                    "OS mixer rate active".to_string()
                },
                passed: rate_matched,
            },
            SignalCheckItem {
                label: "DSP Pipeline",
                detail: if has_dsp {
                    format!("{} processing stage(s) active", dsp_modifiers.len())
                } else {
                    "All DSP bypassed cleanly".to_string()
                },
                passed: !has_dsp,
            },
            SignalCheckItem {
                label: "OS Mixer Bypass",
                detail: if exclusive_on {
                    "Exclusive hardware output active".to_string()
                } else {
                    "Shared OS audio mixer in path".to_string()
                },
                passed: exclusive_on,
            },
            SignalCheckItem {
                label: "Volume Stage",
                detail: if hw_vol {
                    "DAC hardware volume control".to_string()
                } else if exclusive_on && unity_vol {
                    "100% digital unity gain".to_string()
                } else if unity_vol {
                    "Mixed through OS gain staging".to_string()
                } else {
                    format!("Software attenuation ({vol_pct}%)")
                },
                passed: exclusive_on && (hw_vol || unity_vol),
            },
            SignalCheckItem {
                label: "Output Hardware",
                detail: if device_available {
                    "Output endpoint ready".to_string()
                } else {
                    "No audio endpoint detected".to_string()
                },
                passed: device_available,
            },
        ];

        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let text_primary = theme.text_primary;
        let badge_color = if bit_perfect_active {
            theme.success
        } else if path.error.is_some() {
            theme.danger
        } else {
            theme.warn
        };

        let (excl_title, excl_desc) = match platform {
            "macos" => (
                "CoreAudio Hog Mode",
                "Claim exclusive DAC access and switch hardware sample rate",
            ),
            "linux" => (
                "Direct Hardware Output (ALSA / PipeWire)",
                "Bypass desktop mixer for native sample-rate bit-perfect output",
            ),
            _ => (
                "WASAPI Exclusive Mode",
                "Bypass Windows mixer for direct bit-perfect DAC output",
            ),
        };

        let header = div()
            .h(px(52.0))
            .flex_shrink_0()
            .px_4()
            .border_b_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .gap_2p5()
            .child(icon_box_px(
                theme.icon(WaveIcon::StreamPath),
                18.0,
                if bit_perfect_active {
                    theme.success
                } else {
                    theme.text_secondary
                },
            ))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Signal Path"),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(theme.text_secondary)
                            .child(if track.is_some() {
                                format!("{status_badge} · {}", Self::format_pcm(out_hz, out_bits))
                            } else {
                                status_badge.to_string()
                            }),
                    ),
            )
            .child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .bg(with_alpha(badge_color, 0.16))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(badge_color)
                    .child(status_badge),
            )
            .child(
                div()
                    .id("out-refresh-devices")
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(theme.text_secondary)
                    .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                    .tooltip(|w, cx| Tooltip::new("Refresh output devices").build(w, cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.refresh_devices(cx);
                        }),
                    )
                    .child(if self.refreshing_devices {
                        div()
                            .text_size(px(14.0))
                            .text_color(theme.text_secondary)
                            .child("…")
                            .into_any_element()
                    } else {
                        icon_box_px(theme.icon(WaveIcon::Refresh), 14.0, theme.text_secondary)
                            .into_any_element()
                    }),
            )
            .child(
                // Close signal path: 28px, radius 8, 12px glyph.
                div()
                    .id("out-close-panel")
                    .w(px(28.0))
                    .h(px(28.0))
                    .flex_shrink_0()
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.app_handle
                                .toggle_right_panel(RightPanelKind::OutputPath, cx);
                            cx.notify();
                        }),
                    )
                    .child(icon_box_px(
                        theme.icon(WaveIcon::Close),
                        12.0,
                        theme.text_secondary,
                    )),
            );

        let steps_len = steps.len();
        let chain_card = div()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_overlay)
            .p_3p5()
            .flex()
            .flex_col()
            .when_some(blocking_reason, |el, reason| {
                el.child(
                    div()
                        .mb_3()
                        .pb_2p5()
                        .border_b_1()
                        .border_color(theme.border)
                        .text_size(px(11.0))
                        .text_color(theme.text_secondary)
                        .child(reason),
                )
            })
            .children(steps.into_iter().enumerate().map(|(idx, step)| {
                let last = idx + 1 == steps_len;
                let dot_color = self.tone_color(step.tone);

                div()
                    .flex()
                    .gap_2p5()
                    .when(!last, |el| el.pb_3())
                    .child(
                        div()
                            .w(px(12.0))
                            .pt_1()
                            .flex()
                            .flex_col()
                            .items_center()
                            .child(div().w(px(9.0)).h(px(9.0)).rounded_full().bg(dot_color))
                            .when(!last, |c| {
                                c.child(div().mt_1().w(px(1.5)).flex_1().bg(theme.border))
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_tertiary)
                                            .child(step.label.to_uppercase()),
                                    )
                                    .when_some(step.badge, |row, b| {
                                        row.child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded_full()
                                                .bg(with_alpha(dot_color, 0.14))
                                                .text_size(px(9.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(dot_color)
                                                .child(b),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(step.value),
                            )
                            .when_some(step.detail, |el, det| {
                                el.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme.text_secondary)
                                        .child(det),
                                )
                            })
                            .when(!step.flags.is_empty(), |el| {
                                el.child(div().mt_1().flex().flex_wrap().gap_1().children(
                                    step.flags.into_iter().map(|flag| {
                                        div()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(theme.surface_hover)
                                            .text_size(px(9.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_secondary)
                                            .child(flag)
                                    }),
                                ))
                            }),
                    )
            }));

        let metrics_cards = div()
            .flex()
            .gap_2p5()
            .child(
                div()
                    .flex_1()
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface_overlay)
                    .px_3()
                    .py_2p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_tertiary)
                            .child("FIDELITY"),
                    )
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(if bit_perfect_active {
                                theme.success
                            } else if fidelity >= 80 {
                                theme.accent
                            } else {
                                theme.text_primary
                            })
                            .child(fidelity.to_string()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.0))
                            .text_color(theme.text_secondary)
                            .child(fidelity_note),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface_overlay)
                    .px_3()
                    .py_2p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_tertiary)
                            .child("DSP"),
                    )
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(if has_dsp {
                                theme.warn
                            } else {
                                theme.text_primary
                            })
                            .child(dsp_score),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.0))
                            .text_color(theme.text_secondary)
                            .child(dsp_detail),
                    ),
            );

        let checks_card =
            div()
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface_overlay)
                .px_3()
                .py_2p5()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_tertiary)
                        .child("PATH VERIFICATION"),
                )
                .children(checks.into_iter().map(|chk| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_size(px(11.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(
                                    if chk.passed {
                                        theme.success
                                    } else {
                                        theme.warn
                                    },
                                ))
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_primary)
                                        .child(chk.label),
                                ),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(10.5))
                                .text_color(theme.text_secondary)
                                .child(chk.detail),
                        )
                }));

        let exclusive_card = div()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_overlay)
            .px_3()
            .py_2p5()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(excl_title),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.text_tertiary)
                            .child(excl_desc),
                    ),
            )
            .child(
                LwSwitch::new("out-exclusive-switch", theme)
                    .checked(out_state.exclusive_requested)
                    .on_toggle(cx.listener(|this, checked: &bool, _, cx| {
                        let audio = Arc::clone(&this.app_state.audio_output);
                        let enable = *checked;
                        cx.spawn(async move |this, cx| {
                            audio.set_exclusive(enable).await;
                            let _ = this.update(cx, |_, cx| cx.notify());
                        })
                        .detach();
                        this.app_handle.show_toast(
                            ToastSeverity::Info,
                            if enable {
                                "Exclusive / Bit-Perfect mode enabled".to_string()
                            } else {
                                "Switched to shared mixer mode".to_string()
                            },
                            None,
                            cx,
                        );
                    })),
            );

        let devices_section = div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_tertiary)
                    .child("OUTPUT DEVICE"),
            )
            .when(out_state.devices.is_empty(), |el| {
                el.child(
                    div()
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_overlay)
                        .px_3()
                        .py_2p5()
                        .text_xs()
                        .text_color(theme.text_secondary)
                        .child("No audio devices available yet."),
                )
            })
            .when(!out_state.devices.is_empty(), |el| {
                let selected_id = out_state.selected_id.clone();
                let fallback_id = device.as_ref().map(|d| d.id.clone()).unwrap_or_default();

                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .children(out_state.devices.iter().enumerate().map(|(idx, dev)| {
                            let is_sel = dev.id == selected_id
                                || (selected_id.is_empty() && dev.id == fallback_id);
                            let dev_id = dev.id.clone();
                            let drv = Self::device_driver(platform, Some(dev));
                            let max_bits = Self::device_max_depth(dev);
                            let max_khz = Self::device_max_rate(dev) / 1000;
                            let def_suffix = if dev.is_default { " · Default" } else { "" };

                            div()
                                .id(("out-device-row", idx))
                                .w_full()
                                .px_3()
                                .py_2()
                                .rounded(px(10.0))
                                .border_1()
                                .border_color(if is_sel { theme.accent } else { theme.border })
                                .bg(if is_sel {
                                    theme.accent_soft
                                } else {
                                    theme.surface_overlay
                                })
                                .cursor_pointer()
                                .when(!is_sel, |row| row.hover(move |s| s.bg(hover_bg)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let audio = Arc::clone(&this.app_state.audio_output);
                                        let id = dev_id.clone();
                                        cx.spawn(async move |this, cx| {
                                            audio.select_device(&id).await;
                                            let _ = this.update(cx, |_, cx| cx.notify());
                                        })
                                        .detach();
                                    }),
                                )
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .child(dev.display_name()),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(10.0))
                                                .text_color(theme.text_tertiary)
                                                .child(format!(
                                                    "{drv} · up to {max_bits}-bit / {max_khz} kHz{def_suffix}"
                                                )),
                                        ),
                                )
                                .when(is_sel, |row| {
                                    row.child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.accent)
                                            .child(theme.icon(WaveIcon::Check)),
                                    )
                                })
                        })),
                )
            });

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("output-path-scroll")
                    .flex_1()
                    .min_h_0()
                    .min_h_0().scroll_y("scroll:features/mod.rs:4087")
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3p5()
                    .child(chain_card)
                    .child(metrics_cards)
                    .child(checks_card)
                    .child(exclusive_card)
                    .child(devices_section),
            )
            .into_any_element()
    }
}
