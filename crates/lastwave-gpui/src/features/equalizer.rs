//! 15-band Equalizer, AutoEQ and Ear Calibration panel.
use super::*;
use crate::components::controls::LwSwitch;
use crate::components::ScrollSurface as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EqTab {
    Eq,
    Calibration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CalStage {
    Setup,
    Comfort,
    Testing,
    Result,
}

/// 15-band Equalizer, AutoEQ & Ear Calibration panel
/// (1:1 port of `src/features/equalizer/{EqualizerPanel,EqPresets,AutoEqSection,EarCalibrationWizard}.svelte`).
pub struct EqualizerPanel {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub bands: [f32; 15],
    pub enabled: bool,

    clarity: bool,
    preset_name: String,
    autoeq: Option<ParametricEq>,
    user_presets: Vec<EqPreset>,
    band_sliders: Vec<Entity<WaveSliderState>>,
    active_tab: EqTab,

    // AutoEQ search
    autoeq_input: Entity<InputState>,
    autoeq_query: String,
    autoeq_results: Vec<AutoEqEntry>,
    autoeq_searching: bool,
    autoeq_applying_path: Option<String>,
    autoeq_error: Option<String>,
    autoeq_show_filters: bool,
    autoeq_search_seq: u64,

    // User preset saving / deleting
    saving_preset: bool,
    preset_name_input: Entity<InputState>,
    preset_draft: String,
    preset_error: Option<String>,
    pending_delete_preset: Option<String>,
    delete_gen: u64,

    // Ear Calibration
    cal_stage: CalStage,
    cal_mode: EarTestMode,
    cal_per_ear: bool,
    cal_strength: CalibrationStrength,
    cal_state: EarCalibrationState,
    cal_saved_profiles: Vec<lastwave_core::audio::ear_calibration::EarCalibrationResult>,
    cal_profile_input: Entity<InputState>,
    cal_profile_name: String,
    cal_busy: bool,
    cal_paused_music: bool,
    cal_status_msg: Option<String>,

    _subscriptions: Vec<Subscription>,
}

impl EqualizerPanel {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let eq = app_state.equalizer.state();
        let mut bands = [0.0f32; 15];
        for (idx, val) in eq.gains_db.iter().take(15).enumerate() {
            bands[idx] = *val as f32;
        }

        let mut band_sliders = Vec::with_capacity(15);
        for (idx, &init_db) in bands.iter().enumerate() {
            let eq_preview = Arc::clone(&app_state.equalizer);
            let eq_commit = Arc::clone(&app_state.equalizer);
            let panel_preview = cx.entity().downgrade();
            let panel_commit = cx.entity().downgrade();

            let slider = cx.new(|_| {
                WaveSliderState::new(-EQ_MAX_GAIN_DB as f32, EQ_MAX_GAIN_DB as f32, init_db)
                    .step(0.5)
                    .default_value(0.0)
                    .on_preview(move |db, _window, cx| {
                        let rounded = (db * 10.0).round() / 10.0;
                        eq_preview.set_band_gain(idx, f64::from(rounded));
                        if let Some(ent) = panel_preview.upgrade() {
                            let _ = ent.update(cx, |this, cx| {
                                this.bands[idx] = rounded;
                                this.enabled = true;
                                this.preset_name = EqualizerPresets::CUSTOM_NAME.to_string();
                                cx.notify();
                            });
                        }
                    })
                    .on_commit(move |db, _window, cx| {
                        let rounded = (db * 10.0).round() / 10.0;
                        eq_commit.set_band_gain(idx, f64::from(rounded));
                        if let Some(ent) = panel_commit.upgrade() {
                            let _ = ent.update(cx, |this, cx| {
                                this.sync_from_core();
                                cx.notify();
                            });
                        }
                    })
            });
            band_sliders.push(slider);
        }

        let autoeq_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("Search your headphones or earbuds"));
        let preset_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Preset name"));
        let cal_profile_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Profile name"));
        cal_profile_input.update(cx, |inp, cx| {
            inp.set_value("My Ear Profile".to_string(), window, cx);
        });

        let sub_autoeq = cx.subscribe_in(
            &autoeq_input,
            window,
            |this, inp, ev: &InputEvent, _w, cx| {
                if matches!(ev, InputEvent::Change) {
                    let q = inp.read(cx).value().to_string();
                    this.on_autoeq_query(q, cx);
                }
            },
        );

        let sub_preset = cx.subscribe_in(
            &preset_name_input,
            window,
            |this, inp, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.preset_draft = inp.read(cx).value().to_string();
                    this.preset_error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.save_user_preset(window, cx);
                }
                _ => {}
            },
        );

        let sub_cal_name = cx.subscribe_in(
            &cal_profile_input,
            window,
            |this, inp, ev: &InputEvent, _w, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.cal_profile_name = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        );

        let cal_state = app_state.ear_calibration.state();
        let cal_saved = app_state.ear_calibration.saved_profiles();

        Self {
            theme,
            app_state,
            app_handle,
            artwork,
            bands,
            enabled: eq.enabled,
            clarity: eq.clarity,
            preset_name: eq.preset_name,
            autoeq: eq.autoeq,
            user_presets: eq.user_presets,
            band_sliders,
            active_tab: EqTab::Eq,
            autoeq_input,
            autoeq_query: String::new(),
            autoeq_results: Vec::new(),
            autoeq_searching: false,
            autoeq_applying_path: None,
            autoeq_error: None,
            autoeq_show_filters: false,
            autoeq_search_seq: 0,
            saving_preset: false,
            preset_name_input,
            preset_draft: String::new(),
            preset_error: None,
            pending_delete_preset: None,
            delete_gen: 0,
            cal_stage: CalStage::Setup,
            cal_mode: EarTestMode::Quick,
            cal_per_ear: false,
            cal_strength: CalibrationStrength::Balanced,
            cal_state,
            cal_saved_profiles: cal_saved,
            cal_profile_input,
            cal_profile_name: "My Ear Profile".to_string(),
            cal_busy: false,
            cal_paused_music: false,
            cal_status_msg: None,
            _subscriptions: vec![sub_autoeq, sub_preset, sub_cal_name],
        }
    }

    fn sync_from_core(&mut self) {
        let eq = self.app_state.equalizer.state();
        for (idx, val) in eq.gains_db.iter().take(15).enumerate() {
            self.bands[idx] = *val as f32;
        }
        self.enabled = eq.enabled;
        self.clarity = eq.clarity;
        self.preset_name = eq.preset_name;
        self.autoeq = eq.autoeq;
        self.user_presets = eq.user_presets;
    }

    fn sync_sliders(&self, cx: &mut Context<Self>) {
        for (idx, slider) in self.band_sliders.iter().enumerate() {
            let val = self.bands[idx];
            let _ = slider.update(cx, |s, cx| {
                s.set_value_external(val, cx);
            });
        }
    }

    fn on_autoeq_query(&mut self, value: String, cx: &mut Context<Self>) {
        self.autoeq_query = value.clone();
        self.autoeq_error = None;
        self.autoeq_search_seq = self.autoeq_search_seq.wrapping_add(1);
        let seq = self.autoeq_search_seq;
        let trimmed = value.trim().to_string();

        if trimmed.chars().count() < 2 {
            self.autoeq_results.clear();
            self.autoeq_searching = false;
            cx.notify();
            return;
        }

        self.autoeq_searching = true;
        cx.notify();

        let autoeq = Arc::clone(&self.app_state.autoeq);
        cx.spawn(async move |this, cx| {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let res = autoeq.search(&trimmed).await;
            let _ = this.update(cx, |view, cx| {
                if view.autoeq_search_seq != seq {
                    return;
                }
                view.autoeq_searching = false;
                match res {
                    Ok(hits) => {
                        view.autoeq_results = hits;
                        view.autoeq_error = None;
                    }
                    Err(e) => {
                        view.autoeq_results.clear();
                        view.autoeq_error = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_autoeq(&mut self, entry: AutoEqEntry, window: &mut Window, cx: &mut Context<Self>) {
        if self.autoeq_applying_path.is_some() {
            return;
        }
        self.autoeq_applying_path = Some(entry.path.clone());
        self.autoeq_error = None;
        cx.notify();

        let autoeq_client = Arc::clone(&self.app_state.autoeq);
        let eq_ctrl = Arc::clone(&self.app_state.equalizer);
        let path = entry.path;

        cx.spawn_in(window, async move |this, cx| {
            let fetched = autoeq_client.fetch(&path).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.autoeq_applying_path = None;
                match fetched {
                    Ok(peq) => {
                        eq_ctrl.set_autoeq(Some(peq));
                        view.sync_from_core();
                        view.autoeq_search_seq = view.autoeq_search_seq.wrapping_add(1);
                        view.autoeq_query.clear();
                        view.autoeq_results.clear();
                        view.autoeq_show_filters = false;
                        view.autoeq_input.update(cx, |inp, cx| {
                            inp.set_value(String::new(), window, cx);
                        });
                    }
                    Err(err) => {
                        view.autoeq_error = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_user_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.preset_draft.trim().to_string();
        if name.is_empty() {
            return;
        }
        match self.app_state.equalizer.save_user_preset(&name) {
            Ok(()) => {
                self.saving_preset = false;
                self.preset_draft.clear();
                self.preset_error = None;
                self.preset_name_input.update(cx, |inp, cx| {
                    inp.set_value(String::new(), window, cx);
                });
                self.sync_from_core();
                cx.notify();
            }
            Err(err) => {
                self.preset_error = Some(err);
                cx.notify();
            }
        }
    }

    fn ask_delete_preset(&mut self, name: String, cx: &mut Context<Self>) {
        self.delete_gen = self.delete_gen.wrapping_add(1);
        let gen = self.delete_gen;
        self.pending_delete_preset = Some(name);
        cx.notify();

        cx.spawn(async move |this, cx| {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let _ = this.update(cx, |view, cx| {
                if view.delete_gen == gen {
                    view.pending_delete_preset = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn confirm_delete_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        self.delete_gen = self.delete_gen.wrapping_add(1);
        self.pending_delete_preset = None;
        self.app_state.equalizer.delete_user_preset(name);
        self.sync_from_core();
        cx.notify();
    }

    fn fmt_db(db: f32) -> String {
        if db.abs() < 0.05 {
            "0".to_string()
        } else if db > 0.0 {
            format!("+{db:.1}")
        } else {
            format!("{db:.1}")
        }
    }

    fn fmt_hz(hz: f64) -> String {
        if hz >= 1000.0 {
            let dec = if hz >= 10_000.0 { 1 } else { 2 };
            format!("{:.prec$} kHz", hz / 1000.0, prec = dec)
        } else {
            format!("{} Hz", hz.round() as i32)
        }
    }

    // Ear Calibration async wrappers (keep WAV synthesis & mpv cue off UI thread)

    fn cal_sync_stage(
        &mut self,
        next: EarCalibrationState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cal_state = next.clone();
        if next.finished {
            if let Some(ref res) = next.result {
                self.cal_stage = CalStage::Result;
                self.cal_profile_name = res.name.clone();
                let name_val = res.name.clone();
                self.cal_profile_input.update(cx, |inp, cx| {
                    inp.set_value(name_val, window, cx);
                });
            }
        } else if next.active && next.current_step.is_some() {
            self.cal_stage = CalStage::Testing;
        }
    }

    fn cal_go_comfort(&mut self, cx: &mut Context<Self>) {
        if self.cal_busy {
            return;
        }
        self.cal_busy = true;
        self.cal_status_msg = None;
        cx.notify();

        let was_playing = self.app_state.playback.snapshot().is_playing;
        let pb = Arc::clone(&self.app_state.playback);
        let cal = Arc::clone(&self.app_state.ear_calibration);

        cx.spawn(async move |this, cx| {
            let mut paused = false;
            if was_playing {
                pb.pause().await;
                paused = true;
            }
            let st = tokio::task::spawn_blocking(move || cal.play_comfort_tone())
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                view.cal_busy = false;
                if paused {
                    view.cal_paused_music = true;
                }
                view.cal_state = st;
                view.cal_stage = CalStage::Comfort;
                cx.notify();
            });
        })
        .detach();
    }

    fn cal_start_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cal_busy {
            return;
        }
        self.cal_busy = true;
        self.cal_status_msg = None;
        cx.notify();

        let cal = Arc::clone(&self.app_state.ear_calibration);
        let mode = self.cal_mode;
        let per_ear = self.cal_per_ear;
        let strength = self.cal_strength;

        cx.spawn_in(window, async move |this, cx| {
            let st = tokio::task::spawn_blocking(move || cal.start(mode, per_ear, strength))
                .await
                .unwrap_or_default();
            let _ = this.update_in(cx, |view, window, cx| {
                view.cal_busy = false;
                view.cal_sync_stage(st, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn cal_respond(
        &mut self,
        response: ListenerResponse,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cal_busy {
            return;
        }
        self.cal_busy = true;
        self.cal_status_msg = None;
        cx.notify();

        let cal = Arc::clone(&self.app_state.ear_calibration);
        cx.spawn_in(window, async move |this, cx| {
            let (st, saved) = tokio::task::spawn_blocking(move || {
                let st = cal.respond(response);
                let saved = if st.finished {
                    Some(cal.saved_profiles())
                } else {
                    None
                };
                (st, saved)
            })
            .await
            .unwrap_or_default();
            let _ = this.update_in(cx, |view, window, cx| {
                view.cal_busy = false;
                view.cal_sync_stage(st, window, cx);
                if let Some(list) = saved {
                    view.cal_saved_profiles = list;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cal_toggle_cue(&mut self, cx: &mut Context<Self>) {
        if self.cal_busy {
            return;
        }
        self.cal_busy = true;
        cx.notify();

        let cal = Arc::clone(&self.app_state.ear_calibration);
        cx.spawn(async move |this, cx| {
            let st = tokio::task::spawn_blocking(move || cal.toggle_cue())
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                view.cal_busy = false;
                view.cal_state = st;
                cx.notify();
            });
        })
        .detach();
    }

    fn cal_cancel(&mut self, cx: &mut Context<Self>) {
        let cal = Arc::clone(&self.app_state.ear_calibration);
        let resume_music = self.cal_paused_music;
        self.cal_paused_music = false;
        let pb = Arc::clone(&self.app_state.playback);

        cx.spawn(async move |this, cx| {
            let st = tokio::task::spawn_blocking(move || cal.stop())
                .await
                .unwrap_or_default();
            if resume_music {
                pb.play_resume().await;
            }
            let _ = this.update(cx, |view, cx| {
                view.cal_state = st;
                view.cal_stage = CalStage::Setup;
                cx.notify();
            });
        })
        .detach();
    }

    fn cal_apply_current(&mut self, cx: &mut Context<Self>) {
        if self.cal_busy {
            return;
        }
        self.cal_busy = true;
        self.cal_status_msg = None;
        cx.notify();

        let cal = Arc::clone(&self.app_state.ear_calibration);
        let name = self.cal_profile_name.trim().to_string();
        let name_opt = if name.is_empty() { None } else { Some(name) };
        let resume_music = self.cal_paused_music;
        self.cal_paused_music = false;
        let pb = Arc::clone(&self.app_state.playback);

        cx.spawn(async move |this, cx| {
            let res = tokio::task::spawn_blocking(move || {
                let st = cal.apply_current(name_opt)?;
                let saved = cal.saved_profiles();
                Ok::<_, String>((st, saved))
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));

            if resume_music {
                pb.play_resume().await;
            }
            let _ = this.update(cx, |view, cx| {
                view.cal_busy = false;
                match res {
                    Ok((st, saved)) => {
                        view.cal_state = st;
                        view.cal_saved_profiles = saved;
                        view.sync_from_core();
                        view.sync_sliders(cx);
                        view.cal_status_msg =
                            Some("Applied to 15-band Equalizer and saved.".to_string());
                        view.active_tab = EqTab::Eq;
                    }
                    Err(err) => {
                        view.cal_status_msg = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cal_apply_saved(&mut self, id: String, cx: &mut Context<Self>) {
        if self.cal_busy {
            return;
        }
        self.cal_busy = true;
        self.cal_status_msg = None;
        cx.notify();

        let cal = Arc::clone(&self.app_state.ear_calibration);
        cx.spawn(async move |this, cx| {
            let res = tokio::task::spawn_blocking(move || cal.apply_saved(&id))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |view, cx| {
                view.cal_busy = false;
                match res {
                    Ok(saved) => {
                        view.cal_saved_profiles = saved;
                        view.sync_from_core();
                        view.sync_sliders(cx);
                        view.cal_status_msg = Some("Saved ear profile applied.".to_string());
                        view.active_tab = EqTab::Eq;
                    }
                    Err(err) => {
                        view.cal_status_msg = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cal_delete_saved(&mut self, id: String, cx: &mut Context<Self>) {
        let cal = Arc::clone(&self.app_state.ear_calibration);
        cx.spawn(async move |this, cx| {
            let saved = tokio::task::spawn_blocking(move || cal.delete_saved(&id))
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                view.cal_saved_profiles = saved;
                cx.notify();
            });
        })
        .detach();
    }

    fn render_response_graph(&self) -> AnyElement {
        let theme = &self.theme;
        let bands = self.bands;
        let autoeq = self.autoeq.clone();
        let active = self.enabled;

        let freqs: Vec<f64> = (0..96)
            .map(|i| 20.0 * 1000f64.powf(i as f64 / 95.0))
            .collect();
        let correction: Vec<f64> = freqs
            .iter()
            .map(|&f| autoeq_db(autoeq.as_ref(), f))
            .collect();
        let total: Vec<f64> = freqs
            .iter()
            .enumerate()
            .map(|(i, &f)| slider_db(&bands, &EQ_BAND_FREQS_HZ, f) + correction[i])
            .collect();

        let loudest = total
            .iter()
            .chain(correction.iter())
            .map(|v| v.abs())
            .fold(0.0f64, f64::max);
        let scale = (loudest / 4.0).ceil().mul_add(4.0, 0.0).max(EQ_MAX_GAIN_DB);

        let stroke_color = theme.accent;
        let fill_color = with_alpha(theme.accent, 0.16);
        let corr_color = theme.text_secondary;
        let grid_color = with_alpha(theme.border, 0.75);
        let zero_color = theme.border;
        let has_autoeq = autoeq.is_some();

        let axis_hz: [(f64, &str); 5] = [
            (50.0, "50"),
            (200.0, "200"),
            (1000.0, "1k"),
            (5000.0, "5k"),
            (15000.0, "15k"),
        ];

        div()
            .w_full()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_overlay)
            .px_3()
            .pt_2p5()
            .pb_2()
            .when(!active, |el| el.opacity(0.55))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(96.0))
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds: Bounds<Pixels>, _, window, _cx| {
                                let w = f32::from(bounds.size.width).max(1.0);
                                let h = f32::from(bounds.size.height).max(1.0);
                                let left = f32::from(bounds.left());
                                let top = f32::from(bounds.top());
                                let mid_y = top + h * 0.5;

                                let y_for_db = |db: f64| -> f32 {
                                    let clamped = db.clamp(-scale, scale);
                                    (mid_y as f64 - (clamped / scale) * (h as f64) * 0.42) as f32
                                };

                                // Vertical frequency grid lines
                                for (hz, _) in axis_hz {
                                    let x = left + (log_x(hz) as f32) * w;
                                    let mut p = PathBuilder::stroke(px(1.0))
                                        .dash_array(&[px(2.0), px(4.0)]);
                                    p.move_to(Point::new(px(x), px(top)));
                                    p.line_to(Point::new(px(x), px(top + h)));
                                    if let Ok(built) = p.build() {
                                        window.paint_path(built, grid_color);
                                    }
                                }

                                // Horizontal ±scale/2 guide lines
                                for db in [scale * 0.5, -scale * 0.5] {
                                    let gy = y_for_db(db);
                                    let mut p = PathBuilder::stroke(px(1.0))
                                        .dash_array(&[px(2.0), px(4.0)]);
                                    p.move_to(Point::new(px(left), px(gy)));
                                    p.line_to(Point::new(px(left + w), px(gy)));
                                    if let Ok(built) = p.build() {
                                        window.paint_path(built, grid_color);
                                    }
                                }

                                // 0 dB center line
                                {
                                    let mut p = PathBuilder::stroke(px(1.0));
                                    p.move_to(Point::new(px(left), px(mid_y)));
                                    p.line_to(Point::new(px(left + w), px(mid_y)));
                                    if let Ok(built) = p.build() {
                                        window.paint_path(built, zero_color);
                                    }
                                }

                                // Total area fill
                                {
                                    let mut fill_b = PathBuilder::fill();
                                    for (i, (&f, &db)) in freqs.iter().zip(total.iter()).enumerate()
                                    {
                                        let x = left + (log_x(f) as f32) * w;
                                        let y = y_for_db(db);
                                        if i == 0 {
                                            fill_b.move_to(Point::new(px(x), px(y)));
                                        } else {
                                            fill_b.line_to(Point::new(px(x), px(y)));
                                        }
                                    }
                                    fill_b.line_to(Point::new(px(left + w), px(mid_y)));
                                    fill_b.line_to(Point::new(px(left), px(mid_y)));
                                    fill_b.close();
                                    if let Ok(built) = fill_b.build() {
                                        window.paint_path(built, fill_color);
                                    }
                                }

                                // AutoEQ dashed correction curve
                                if has_autoeq {
                                    let mut corr_b = PathBuilder::stroke(px(1.25))
                                        .dash_array(&[px(4.0), px(3.0)]);
                                    for (i, (&f, &db)) in
                                        freqs.iter().zip(correction.iter()).enumerate()
                                    {
                                        let x = left + (log_x(f) as f32) * w;
                                        let y = y_for_db(db);
                                        if i == 0 {
                                            corr_b.move_to(Point::new(px(x), px(y)));
                                        } else {
                                            corr_b.line_to(Point::new(px(x), px(y)));
                                        }
                                    }
                                    if let Ok(built) = corr_b.build() {
                                        window.paint_path(built, corr_color);
                                    }
                                }

                                // Total EQ stroke
                                {
                                    let mut line_b = PathBuilder::stroke(px(2.0));
                                    for (i, (&f, &db)) in freqs.iter().zip(total.iter()).enumerate()
                                    {
                                        let x = left + (log_x(f) as f32) * w;
                                        let y = y_for_db(db);
                                        if i == 0 {
                                            line_b.move_to(Point::new(px(x), px(y)));
                                        } else {
                                            line_b.line_to(Point::new(px(x), px(y)));
                                        }
                                    }
                                    if let Ok(built) = line_b.build() {
                                        window.paint_path(built, stroke_color);
                                    }
                                }
                            },
                        )
                        .size_full(),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .text_size(px(9.0))
                            .text_color(theme.text_tertiary)
                            .child(format!("+{} dB", scale as i32)),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .text_size(px(9.0))
                            .text_color(theme.text_tertiary)
                            .child(format!("-{} dB", scale as i32)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .mt_1()
                    .w_full()
                    .h(px(12.0))
                    .text_size(px(9.0))
                    .text_color(theme.text_tertiary)
                    .children(axis_hz.iter().map(|(hz, label)| {
                        div()
                            .absolute()
                            .left(gpui::relative(log_x(*hz) as f32))
                            .w(px(28.0))
                            .ml(px(-14.0))
                            .text_center()
                            .child(*label)
                    })),
            )
            .when(has_autoeq, |el| {
                el.child(
                    div()
                        .mt_1p5()
                        .flex()
                        .items_center()
                        .gap_3()
                        .text_size(px(10.5))
                        .text_color(theme.text_secondary)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(div().w(px(12.0)).h(px(2.0)).rounded_full().bg(theme.accent))
                                .child("Total"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .w(px(12.0))
                                        .h(px(1.5))
                                        .border_t_1()
                                        .border_color(theme.text_secondary),
                                )
                                .child("Headphone correction"),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_autoeq_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let text_primary = theme.text_primary;
        let danger = theme.danger;

        if let Some(ref peq) = self.autoeq {
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_tertiary)
                        .child("HEADPHONE CORRECTION"),
                )
                .child(
                    div()
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_overlay)
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .p_3()
                                .flex()
                                .items_center()
                                .gap_2p5()
                                .child(
                                    div()
                                        .w(px(34.0))
                                        .h(px(34.0))
                                        .rounded(px(9.0))
                                        .bg(theme.accent_soft)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon_box(
                                            theme.icon(WaveIcon::Headphones),
                                            IconSize::Sm,
                                            theme.accent,
                                        )),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .child(peq.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(10.5))
                                                .text_color(theme.text_secondary)
                                                .child(format!("AutoEq · measured by {}", peq.source)),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("eq-autoeq-remove")
                                        .px_2p5()
                                        .py_1()
                                        .rounded(px(7.0))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .hover(move |s| s.bg(hover_bg).text_color(danger))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.app_state.equalizer.set_autoeq(None);
                                                this.sync_from_core();
                                                cx.notify();
                                            }),
                                        )
                                        .child("Remove"),
                                ),
                        )
                        .child(
                            div()
                                .id("eq-autoeq-toggle-filters")
                                .px_3()
                                .py_2()
                                .border_t_1()
                                .border_color(theme.border)
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.autoeq_show_filters = !this.autoeq_show_filters;
                                        cx.notify();
                                    }),
                                )
                                .child(format!("{} parametric filters", peq.filters.len()))
                                .child(if self.autoeq_show_filters { "▲" } else { "▼" }),
                        )
                        .when(self.autoeq_show_filters, |el| {
                            el.child(
                                div()
                                    .border_t_1()
                                    .border_color(theme.border)
                                    .px_3()
                                    .py_2()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .when(peq.preamp_db.abs() > 0.01, |el| {
                                        el.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .text_size(px(10.5))
                                                .text_color(theme.text_primary)
                                                .child(
                                                    div()
                                                        .w(px(72.0))
                                                        .text_color(theme.text_secondary)
                                                        .child("Preamp"),
                                                )
                                                .child(div().w(px(64.0)))
                                                .child(
                                                    div()
                                                        .w(px(56.0))
                                                        .text_right()
                                                        .child(format!("{:+.1} dB", peq.preamp_db)),
                                                )
                                                .child(div().w(px(40.0))),
                                        )
                                    })
                                    .children(peq.filters.iter().map(|f| {
                                        let kind = match f.kind {
                                            PeqFilterKind::Peaking => "Peak",
                                            PeqFilterKind::LowShelf => "Low shelf",
                                            PeqFilterKind::HighShelf => "High shelf",
                                        };
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_size(px(10.5))
                                            .text_color(theme.text_primary)
                                            .child(
                                                div()
                                                    .w(px(72.0))
                                                    .text_color(theme.text_secondary)
                                                    .child(kind),
                                            )
                                            .child(div().w(px(64.0)).text_right().child(Self::fmt_hz(f.freq_hz)))
                                            .child(
                                                div()
                                                    .w(px(56.0))
                                                    .text_right()
                                                    .child(format!("{:+.1} dB", f.gain_db)),
                                            )
                                            .child(
                                                div()
                                                    .w(px(40.0))
                                                    .text_right()
                                                    .text_color(theme.text_secondary)
                                                    .child(format!("Q {:.2}", f.q)),
                                            )
                                    }))
                                    .child(
                                        div()
                                            .mt_1()
                                            .text_size(px(10.0))
                                            .text_color(theme.text_tertiary)
                                            .child("Headroom is set automatically so the correction can't clip."),
                                    ),
                            )
                        }),
                )
                .into_any_element();
        }

        let trimmed_len = self.autoeq_query.trim().chars().count();

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_tertiary)
                    .child("HEADPHONE CORRECTION"),
            )
            .child(TextInput::new(&self.autoeq_input))
            .when_some(self.autoeq_error.as_ref(), |el, err| {
                el.child(div().text_size(px(11.5)).text_color(theme.danger).child(err.clone()))
            })
            .when(self.autoeq_error.is_none() && self.autoeq_searching, |el| {
                el.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_tertiary)
                        .child("Searching AutoEq…"),
                )
            })
            .when(
                self.autoeq_error.is_none()
                    && !self.autoeq_searching
                    && trimmed_len >= 2
                    && self.autoeq_results.is_empty(),
                |el| {
                    el.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_tertiary)
                            .child(format!("No headphones match \"{}\".", self.autoeq_query.trim())),
                    )
                },
            )
            .when(
                self.autoeq_error.is_none()
                    && !self.autoeq_searching
                    && trimmed_len < 2
                    && self.autoeq_results.is_empty(),
                |el| {
                    el.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_tertiary)
                            .child("Correct your headphones' frequency response with measurements from AutoEq."),
                    )
                },
            )
            .when(!self.autoeq_results.is_empty(), |el| {
                el.child(
                    div()
                        .id("eq-autoeq-results")
                        .max_h(px(210.0))
                        .min_h_0().scroll_y("scroll:features/mod.rs:1172")
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_overlay)
                        .py_1()
                        .flex()
                        .flex_col()
                        .children(self.autoeq_results.iter().enumerate().map(|(idx, entry)| {
                            let entry_clone = entry.clone();
                            let is_applying =
                                self.autoeq_applying_path.as_deref() == Some(entry.path.as_str());
                            div()
                                .id(("eq-autoeq-hit", idx))
                                .w_full()
                                .px_3()
                                .py_1p5()
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_2()
                                .hover(move |s| s.bg(hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.pick_autoeq(entry_clone.clone(), window, cx);
                                    }),
                                )
                                .child(
                                    div()
                                        .child(icon_box(
                                            theme.icon(WaveIcon::Headphones),
                                            IconSize::Xs,
                                            theme.text_tertiary,
                                        )),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(11.5))
                                                .text_color(theme.text_primary)
                                                .child(entry.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(10.0))
                                                .text_color(theme.text_tertiary)
                                                .child(entry.source.clone()),
                                        ),
                                )
                                .when(is_applying, |row| {
                                    row.child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme.accent)
                                            .child("Applying…"),
                                    )
                                })
                        })),
                )
            })
            .into_any_element()
    }

    fn render_presets_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let text_primary = theme.text_primary;
        let user_count = self.user_presets.len();
        let full = user_count >= MAX_USER_PRESETS;
        let draft_trimmed = self.preset_draft.trim();
        let overwriting = !draft_trimmed.is_empty()
            && self
                .user_presets
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(draft_trimmed));
        let can_save = !draft_trimmed.is_empty() && (!full || overwriting);

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_tertiary)
                            .child("PRESETS"),
                    )
                    .when(!self.saving_preset, |el| {
                        el.child(
                            div()
                                .id("eq-save-preset-btn")
                                .px_2()
                                .py_0p5()
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.preset_error = None;
                                        let init_name = if this
                                            .user_presets
                                            .iter()
                                            .any(|p| p.name == this.preset_name)
                                        {
                                            this.preset_name.clone()
                                        } else {
                                            String::new()
                                        };
                                        this.preset_draft = init_name.clone();
                                        this.preset_name_input.update(cx, |inp, cx| {
                                            inp.set_value(init_name, window, cx);
                                        });
                                        this.saving_preset = true;
                                        cx.notify();
                                    }),
                                )
                                .child("+ Save current"),
                        )
                    }),
            )
            .when(self.saving_preset, |el| {
                el.child(
                    div()
                        .p_3()
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_overlay)
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(div().flex_1().min_w_0().child(TextInput::new(&self.preset_name_input)))
                                .child(
                                    div()
                                        .id("eq-preset-save-confirm")
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(px(7.0))
                                        .bg(if can_save {
                                            theme.accent
                                        } else {
                                            theme.surface_hover
                                        })
                                        .text_color(if can_save {
                                            theme.on_accent
                                        } else {
                                            theme.text_tertiary
                                        })
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .when(can_save, |b| {
                                            b.cursor_pointer().on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.save_user_preset(window, cx);
                                                }),
                                            )
                                        })
                                        .child(if overwriting { "Replace" } else { "Save" }),
                                )
                                .child(
                                    div()
                                        .id("eq-preset-save-cancel")
                                        .px_2()
                                        .py_1p5()
                                        .rounded(px(7.0))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.saving_preset = false;
                                                cx.notify();
                                            }),
                                        )
                                        .child("Cancel"),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(if self.preset_error.is_some() {
                                    theme.danger
                                } else {
                                    theme.text_secondary
                                })
                                .child(if let Some(ref err) = self.preset_error {
                                    err.clone()
                                } else if full && !overwriting {
                                    format!("You've saved {MAX_USER_PRESETS} presets. Delete one or replace an existing name.")
                                } else if overwriting {
                                    format!("Replaces your saved \"{}\".", draft_trimmed)
                                } else {
                                    format!(
                                        "Saves the current 15 bands. {} of {MAX_USER_PRESETS} slots left.",
                                        MAX_USER_PRESETS - user_count
                                    )
                                }),
                        ),
                )
            })
            .when(user_count > 0, |el| {
                el.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.text_secondary)
                        .child(format!("Mine · {user_count}/{MAX_USER_PRESETS}")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1p5()
                        .children(self.user_presets.iter().enumerate().map(|(idx, preset)| {
                            let active = self.enabled
                                && self.preset_name.eq_ignore_ascii_case(&preset.name);
                            let name_apply = preset.name.to_string();
                            let name_ask = preset.name.to_string();
                            let name_confirm = preset.name.to_string();
                            let pending =
                                self.pending_delete_preset.as_deref() == Some(preset.name.as_ref());

                            div()
                                .h(px(26.0))
                                .rounded_full()
                                .border_1()
                                .border_color(if active {
                                    theme.accent
                                } else {
                                    theme.border
                                })
                                .bg(if active {
                                    theme.accent
                                } else {
                                    theme.surface_overlay
                                })
                                .text_color(if active {
                                    theme.on_accent
                                } else {
                                    theme.text_secondary
                                })
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .id(("eq-user-preset", idx))
                                        .h_full()
                                        .pl_2p5()
                                        .pr_1p5()
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .text_size(px(11.5))
                                        .font_weight(if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.app_state
                                                    .equalizer
                                                    .set_preset(&name_apply);
                                                this.sync_from_core();
                                                this.sync_sliders(cx);
                                                cx.notify();
                                            }),
                                        )
                                        .child(preset.name.to_string()),
                                )
                                .child(if pending {
                                    div()
                                        .id(("eq-user-preset-del-confirm", idx))
                                        .mr_1()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_full()
                                        .bg(theme.danger)
                                        .text_color(theme.on_accent)
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.confirm_delete_preset(&name_confirm, cx);
                                            }),
                                        )
                                        .child("Delete")
                                } else {
                                    div()
                                        .id(("eq-user-preset-del-ask", idx))
                                        .mr_1()
                                        .w(px(18.0))
                                        .h(px(18.0))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_size(px(10.0))
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.ask_delete_preset(name_ask.clone(), cx);
                                            }),
                                        )
                                        .child(icon_box(
                                            theme.icon(WaveIcon::Close),
                                            IconSize::Xs,
                                            theme.text_secondary,
                                        ))
                                })
                        })),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.text_secondary)
                        .child("Built-in"),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1p5()
                    .children(EqualizerPresets::ALL.iter().enumerate().map(|(idx, preset)| {
                        let active =
                            self.enabled && self.preset_name.eq_ignore_ascii_case(&preset.name);
                        let preset_name = preset.name.to_string();
                        div()
                            .id(("eq-builtin-preset", idx))
                            .h(px(26.0))
                            .px_2p5()
                            .rounded_full()
                            .border_1()
                            .border_color(if active {
                                theme.accent
                            } else {
                                theme.border
                            })
                            .bg(if active {
                                theme.accent
                            } else {
                                theme.surface_overlay
                            })
                            .text_color(if active {
                                theme.on_accent
                            } else {
                                theme.text_secondary
                            })
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .when(!active, |el| {
                                el.hover(move |s| s.bg(hover_bg).text_color(text_primary))
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.app_state.equalizer.set_preset(&preset_name);
                                    this.sync_from_core();
                                    this.sync_sliders(cx);
                                    cx.notify();
                                }),
                            )
                            .child(preset.name.to_string())
                    })),
            )
            .into_any_element()
    }

    fn render_bands_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let text_primary = theme.text_primary;

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_tertiary)
                            .child("BANDS"),
                    )
                    .child(
                        div()
                            .id("eq-reset-flat-btn")
                            .px_2()
                            .py_0p5()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    // `reset()` applies the flat preset, which enables the EQ;
                                    // keep the master switch where the user left it.
                                    let was_enabled = this.enabled;
                                    this.app_state.equalizer.reset();
                                    if !was_enabled {
                                        this.app_state.equalizer.set_enabled(false);
                                    }
                                    this.sync_from_core();
                                    this.sync_sliders(cx);
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(icon_box(
                                        theme.icon(WaveIcon::Reset),
                                        IconSize::Xs,
                                        theme.text_secondary,
                                    ))
                                    .child("Reset to flat"),
                            ),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface_overlay)
                    .px_2()
                    .py_3()
                    .when(!self.enabled, |el| el.opacity(0.55))
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .child(
                                // Left dB scale column
                                div()
                                    .w(px(20.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().h(px(20.0)))
                                    .child(
                                        div()
                                            .h(px(140.0))
                                            .flex()
                                            .flex_col()
                                            .justify_between()
                                            .text_size(px(9.0))
                                            .text_color(theme.text_tertiary)
                                            .child(format!("+{}", EQ_MAX_GAIN_DB as i32))
                                            .child("0")
                                            .child(format!("-{}", EQ_MAX_GAIN_DB as i32)),
                                    ),
                            )
                            .children(EQ_BAND_FREQS_HZ.iter().enumerate().map(|(idx, &hz)| {
                                let db = self.bands[idx];
                                let slider = &self.band_sliders[idx];
                                let freq_lbl = eq_band_label(hz);
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .child(
                                        div()
                                            .h(px(20.0))
                                            .text_size(px(9.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if db.abs() < 0.05 {
                                                theme.text_tertiary
                                            } else {
                                                theme.text_primary
                                            })
                                            .child(Self::fmt_db(db)),
                                    )
                                    .child(
                                        div().h(px(140.0)).w_full().flex().justify_center().child(
                                            WaveSlider::vertical(slider, theme.clone())
                                                .track_thickness(4.0)
                                                .thumb_size(11.0)
                                                .tooltip(move |v| {
                                                    format!("{freq_lbl}Hz: {v:+.1} dB")
                                                }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .mt_1p5()
                                            .text_size(px(9.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_secondary)
                                            .child(eq_band_label(hz)),
                                    )
                            })),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(px(10.0))
                            .text_color(theme.text_tertiary)
                            .child("Hz · double-click a band to reset it"),
                    ),
            )
            .into_any_element()
    }

    fn render_clarity_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        div()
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
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Studio Master Clarity"),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.text_secondary)
                            .child(if self.enabled {
                                "Bypassed while 15-Band EQ is active"
                            } else {
                                "Real-time per-track tonal balance & resonance polish"
                            }),
                    ),
            )
            .child(
                LwSwitch::new("eq-clarity-switch", theme)
                    .checked(self.clarity)
                    .on_toggle(cx.listener(|this, checked: &bool, _, cx| {
                        this.app_state.equalizer.set_clarity(*checked);
                        this.sync_from_core();
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn render_calibration_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let text_primary = theme.text_primary;
        let danger = theme.danger;
        let banner_msg = self
            .cal_state
            .last_error
            .as_ref()
            .or(self.cal_status_msg.as_ref());
        let is_err = self.cal_state.last_error.is_some();

        let mut col = div().flex().flex_col().gap_3();

        if let Some(msg) = banner_msg {
            col = col.child(
                div()
                    .px_3()
                    .py_2()
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(if is_err {
                        with_alpha(theme.danger, 0.45)
                    } else {
                        with_alpha(theme.accent, 0.4)
                    })
                    .bg(if is_err {
                        with_alpha(theme.danger, 0.12)
                    } else {
                        theme.accent_soft
                    })
                    .text_size(px(11.5))
                    .text_color(if is_err { theme.danger } else { theme.accent })
                    .child(msg.clone()),
            );
        }

        match self.cal_stage {
            CalStage::Setup => {
                col = col.child(
                    div()
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_overlay)
                        .p_3p5()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child("Personal Ear Calibration"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .child("Measures your hearing sensitivity across frequencies using pure Rust warble tones played through libmpv, then builds a custom 15-band EQ curve."),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_secondary)
                                        .child("Test Depth"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .children([
                                            (EarTestMode::Quick, "Quick (6 bands)", "~1-2 min · 125 Hz - 10 kHz"),
                                            (EarTestMode::Detailed, "Detailed (12 bands)", "~3 min · 63 Hz - 12.5 kHz"),
                                        ].into_iter().enumerate().map(|(idx, (m, title, sub))| {
                                            let selected = self.cal_mode == m;
                                            div()
                                                .id(("cal-mode", idx))
                                                .flex_1()
                                                .p_2p5()
                                                .rounded(px(10.0))
                                                .border_1()
                                                .border_color(if selected { theme.accent } else { theme.border })
                                                .bg(if selected { theme.accent_soft } else { theme.bg_elevated })
                                                .cursor_pointer()
                                                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.cal_mode = m;
                                                    cx.notify();
                                                }))
                                                .child(
                                                    div()
                                                        .text_size(px(11.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(if selected { theme.text_primary } else { theme.text_secondary })
                                                        .child(title),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.0))
                                                        .text_color(theme.text_tertiary)
                                                        .child(sub),
                                                )
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_secondary)
                                        .child("Correction Strength"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap_1p5()
                                        .children([
                                            (CalibrationStrength::Gentle, "Gentle"),
                                            (CalibrationStrength::Balanced, "Balanced"),
                                            (CalibrationStrength::Full, "Full"),
                                        ].into_iter().enumerate().map(|(idx, (s, label))| {
                                            let selected = self.cal_strength == s;
                                            div()
                                                .id(("cal-strength-setup", idx))
                                                .flex_1()
                                                .py_1p5()
                                                .rounded(px(8.0))
                                                .border_1()
                                                .border_color(if selected { theme.accent } else { theme.border })
                                                .bg(if selected { theme.accent_soft } else { theme.bg_elevated })
                                                .text_center()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if selected { theme.accent } else { theme.text_secondary })
                                                .cursor_pointer()
                                                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.cal_strength = s;
                                                    cx.notify();
                                                }))
                                                .child(label)
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(px(10.0))
                                .border_1()
                                .border_color(theme.border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.text_primary)
                                                .child("Per-Ear Scan (L / R)"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(theme.text_tertiary)
                                                .child("Tests left & right channels separately"),
                                        ),
                                )
                                .child(
                                    LwSwitch::new("cal-per-ear-switch", theme)
                                        .checked(self.cal_per_ear)
                                        .on_toggle(cx.listener(|this, checked: &bool, _, cx| {
                                            this.cal_per_ear = *checked;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .id("cal-comfort-btn")
                                .w_full()
                                .py_2p5()
                                .rounded(px(10.0))
                                .bg(theme.accent)
                                .text_color(theme.on_accent)
                                .text_center()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .when(!self.cal_busy, |el| {
                                    el.cursor_pointer()
                                        .hover(|s| s.opacity(0.9))
                                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.cal_go_comfort(cx);
                                        }))
                                })
                                .when(self.cal_busy, |el| el.opacity(0.6))
                                .child(if self.cal_busy {
                                    "Preparing audio…"
                                } else {
                                    "Check Comfort Volume"
                                }),
                        ),
                );

                if !self.cal_saved_profiles.is_empty() {
                    col = col.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_tertiary)
                                    .child("SAVED EAR PROFILES"),
                            )
                            .children(self.cal_saved_profiles.iter().enumerate().map(
                                |(idx, prof)| {
                                    let apply_id = prof.id.clone();
                                    let del_id = prof.id.clone();
                                    let mode_lbl = match prof.mode {
                                        EarTestMode::Quick => "Quick",
                                        EarTestMode::Detailed => "Detailed",
                                    };
                                    let str_lbl = match prof.strength {
                                        CalibrationStrength::Gentle => "Gentle",
                                        CalibrationStrength::Balanced => "Balanced",
                                        CalibrationStrength::Full => "Full",
                                    };
                                    div()
                                        .px_3()
                                        .py_2()
                                        .rounded(px(10.0))
                                        .border_1()
                                        .border_color(theme.border)
                                        .bg(theme.surface_overlay)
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
                                                        .text_size(px(11.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme.text_primary)
                                                        .child(prof.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.0))
                                                        .text_color(theme.text_tertiary)
                                                        .child(format!(
                                                            "{mode_lbl} · {str_lbl} · {}% conf.",
                                                            (prof.overall_confidence * 100.0)
                                                                .round()
                                                                as i32
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .id(("cal-apply-saved", idx))
                                                        .px_2p5()
                                                        .py_1()
                                                        .rounded(px(7.0))
                                                        .bg(theme.accent_soft)
                                                        .text_size(px(11.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.accent)
                                                        .cursor_pointer()
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.cal_apply_saved(
                                                                    apply_id.clone(),
                                                                    cx,
                                                                );
                                                            }),
                                                        )
                                                        .child("Apply"),
                                                )
                                                .child(
                                                    div()
                                                        .id(("cal-del-saved", idx))
                                                        .w(px(24.0))
                                                        .h(px(24.0))
                                                        .rounded(px(6.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .text_size(px(10.5))
                                                        .text_color(theme.text_tertiary)
                                                        .hover(move |s| {
                                                            s.bg(hover_bg).text_color(danger)
                                                        })
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.cal_delete_saved(
                                                                    del_id.clone(),
                                                                    cx,
                                                                );
                                                            }),
                                                        )
                                                        .child(icon_box(
                                                            theme.icon(WaveIcon::Close),
                                                            IconSize::Xs,
                                                            theme.text_secondary,
                                                        )),
                                                ),
                                        )
                                },
                            )),
                    );
                }
            }
            CalStage::Comfort => {
                col = col.child(
                    div()
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_overlay)
                        .p_4()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child("Set a Comfortable Reference Volume"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("A gentle 1 kHz reference tone is playing. Adjust your system or headphone volume until it sounds clearly audible yet comfortable, then begin."),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .id("cal-comfort-toggle-tone")
                                        .px_3()
                                        .py_2()
                                        .rounded(px(9.0))
                                        .border_1()
                                        .border_color(theme.border)
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_primary)
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.cal_toggle_cue(cx);
                                        }))
                                        .child(if self.cal_state.cue_playing {
                                            "Pause Tone"
                                        } else {
                                            "Replay Tone"
                                        }),
                                )
                                .child(
                                    div()
                                        .id("cal-start-test-btn")
                                        .flex_1()
                                        .py_2()
                                        .rounded(px(9.0))
                                        .bg(theme.accent)
                                        .text_color(theme.on_accent)
                                        .text_center()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.cal_start_test(window, cx);
                                        }))
                                        .child("Start Calibration"),
                                ),
                        )
                        .child(
                            div()
                                .id("cal-comfort-cancel")
                                .w_full()
                                .text_center()
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(theme.text_tertiary)
                                .hover(move |s| s.text_color(text_primary))
                                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.cal_cancel(cx);
                                }))
                                .child("Cancel"),
                        ),
                );
            }
            CalStage::Testing => {
                if let Some(ref step) = self.cal_state.current_step {
                    let pct = if step.total > 0 {
                        (((step.index as f32 + 0.5) / step.total as f32) * 100.0).clamp(0.0, 100.0)
                    } else {
                        0.0
                    };
                    let ch_lbl = match step.channel {
                        EarChannel::Both => "Stereo",
                        EarChannel::Left => "Left ear",
                        EarChannel::Right => "Right ear",
                    };
                    let freq_lbl = if step.freq_hz >= 1000 {
                        format!("{:.1} kHz", step.freq_hz as f32 / 1000.0)
                    } else {
                        format!("{} Hz", step.freq_hz)
                    };

                    col = col.child(
                        div()
                            .rounded(px(12.0))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.surface_overlay)
                            .p_4()
                            .flex()
                            .flex_col()
                            .gap_3p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(format!("Band {} of {}", step.index + 1, step.total))
                                    .child(ch_lbl),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(theme.bg_base)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(pct / 100.0))
                                            .rounded_full()
                                            .bg(theme.accent),
                                    ),
                            )
                            .child(
                                div()
                                    .py_2()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_size(px(22.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .child(freq_lbl),
                                    )
                                    .child(div().text_size(px(11.5)).text_color(theme.text_secondary).child(
                                        format!(
                                            "Cue level: {:.1} dB · Trial {}",
                                            step.level_db,
                                            step.trial + 1
                                        ),
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("cal-resp-hear")
                                            .py_2p5()
                                            .rounded(px(10.0))
                                            .border_1()
                                            .border_color(with_alpha(theme.accent, 0.45))
                                            .bg(theme.accent_soft)
                                            .text_center()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.accent)
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.cal_respond(
                                                        ListenerResponse::HearIt,
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child("I Hear It Clearly"),
                                    )
                                    .child(
                                        div()
                                            .id("cal-resp-barely")
                                            .py_2p5()
                                            .rounded(px(10.0))
                                            .border_1()
                                            .border_color(theme.border)
                                            .bg(theme.bg_elevated)
                                            .text_center()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.cal_respond(
                                                        ListenerResponse::Barely,
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child("Barely Audible"),
                                    )
                                    .child(
                                        div()
                                            .id("cal-resp-cant")
                                            .py_2p5()
                                            .rounded(px(10.0))
                                            .border_1()
                                            .border_color(theme.border)
                                            .text_center()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_secondary)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.cal_respond(
                                                        ListenerResponse::CantHear,
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child("Can't Hear It"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .id("cal-test-replay")
                                            .cursor_pointer()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.accent)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.cal_toggle_cue(cx);
                                                }),
                                            )
                                            .child(if self.cal_state.cue_playing {
                                                "Pause Tone"
                                            } else {
                                                "Play Tone"
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("cal-test-stop")
                                            .cursor_pointer()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_tertiary)
                                            .hover(move |s| s.text_color(danger))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.cal_cancel(cx);
                                                }),
                                            )
                                            .child("Stop Test"),
                                    ),
                            ),
                    );
                }
            }
            CalStage::Result => {
                if let Some(ref res) = self.cal_state.result {
                    col = col.child(
                        div()
                            .rounded(px(12.0))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.surface_overlay)
                            .p_4()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.text_primary)
                                                    .child("Calibration Complete"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(theme.text_secondary)
                                                    .child(format!(
                                                        "Confidence: {}%",
                                                        (res.overall_confidence * 100.0).round()
                                                            as i32
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("cal-retest-btn")
                                            .cursor_pointer()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_tertiary)
                                            .hover(move |s| s.text_color(text_primary))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.cal_stage = CalStage::Setup;
                                                    cx.notify();
                                                }),
                                            )
                                            .child("Retest"),
                                    ),
                            )
                            .child(
                                div()
                                    .rounded(px(10.0))
                                    .bg(theme.bg_base)
                                    .p_2p5()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .children(EQ_BAND_FREQS_HZ.iter().enumerate().map(
                                        |(idx, &hz)| {
                                            let g =
                                                res.eq_gains_15.get(idx).copied().unwrap_or(0.0);
                                            div()
                                                .w(px(46.0))
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .child(
                                                    div()
                                                        .text_size(px(9.5))
                                                        .text_color(theme.text_tertiary)
                                                        .child(eq_band_label(hz)),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(if g >= 0.0 {
                                                            theme.accent
                                                        } else {
                                                            theme.text_primary
                                                        })
                                                        .child(format!("{g:+.1}")),
                                                )
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme.text_secondary)
                                            .child("Strength"),
                                    )
                                    .child(
                                        div().flex().gap_1p5().children(
                                            [
                                                (CalibrationStrength::Gentle, "Gentle"),
                                                (CalibrationStrength::Balanced, "Balanced"),
                                                (CalibrationStrength::Full, "Full"),
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(
                                                |(idx, (s, lbl))| {
                                                    let selected = self.cal_strength == s;
                                                    div()
                                                        .id(("cal-res-strength", idx))
                                                        .flex_1()
                                                        .py_1()
                                                        .rounded(px(8.0))
                                                        .border_1()
                                                        .border_color(if selected {
                                                            theme.accent
                                                        } else {
                                                            theme.border
                                                        })
                                                        .bg(if selected {
                                                            theme.accent_soft
                                                        } else {
                                                            Rgba::default()
                                                        })
                                                        .text_center()
                                                        .text_size(px(11.5))
                                                        .text_color(if selected {
                                                            theme.accent
                                                        } else {
                                                            theme.text_secondary
                                                        })
                                                        .cursor_pointer()
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(
                                                                move |this, _, window, cx| {
                                                                    cx.stop_propagation();
                                                                    this.cal_strength = s;
                                                                    let st = this
                                                                        .app_state
                                                                        .ear_calibration
                                                                        .set_strength(s);
                                                                    this.cal_sync_stage(
                                                                        st, window, cx,
                                                                    );
                                                                    cx.notify();
                                                                },
                                                            ),
                                                        )
                                                        .child(lbl)
                                                },
                                            ),
                                        ),
                                    ),
                            )
                            .child(TextInput::new(&self.cal_profile_input))
                            .child(
                                div()
                                    .id("cal-apply-result-btn")
                                    .w_full()
                                    .py_2p5()
                                    .rounded(px(10.0))
                                    .bg(theme.accent)
                                    .text_color(theme.on_accent)
                                    .text_center()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .when(!self.cal_busy, |el| {
                                        el.cursor_pointer().hover(|s| s.opacity(0.9)).on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.cal_apply_current(cx);
                                            }),
                                        )
                                    })
                                    .child(if self.cal_busy {
                                        "Applying…"
                                    } else {
                                        "Apply to Equalizer & Save"
                                    }),
                            ),
                    );
                }
            }
        }

        col.into_any_element()
    }
}

impl Render for EqualizerPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let subtitle = if !self.enabled {
            "Off · audio passes through unchanged".to_string()
        } else if let Some(ref hp) = self.autoeq {
            format!("{} · {}", self.preset_name, hp.name)
        } else {
            self.preset_name.clone()
        };

        // EqualizerPanel header: 52px tall, 16px inline padding.
        let header = div()
            .h(px(52.0))
            .flex_shrink_0()
            .px(px(16.0))
            .border_b_1()
            .border_color(theme.border_soft)
            .flex()
            .items_center()
            .gap_2p5()
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(if self.enabled {
                        theme.accent
                    } else {
                        theme.text_secondary
                    })
                    .child(icon_box_px(
                        theme.icon(WaveIcon::Eq),
                        18.0,
                        if self.enabled {
                            theme.accent
                        } else {
                            theme.text_secondary
                        },
                    )),
            )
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
                            .child("Equalizer"),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(theme.text_secondary)
                            .child(subtitle),
                    ),
            )
            .child(
                LwSwitch::new("eq-master-switch", theme)
                    .checked(self.enabled)
                    .on_toggle(cx.listener(|this, checked: &bool, _, cx| {
                        this.app_state.equalizer.set_enabled(*checked);
                        this.sync_from_core();
                        cx.notify();
                    })),
            )
            .child(
                // Close equalizer: 28px, radius 8, 12px glyph.
                div()
                    .id("eq-close-btn")
                    .w(px(28.0))
                    .h(px(28.0))
                    .flex_shrink_0()
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.app_handle
                                .toggle_right_panel(RightPanelKind::Equalizer, cx);
                            cx.notify();
                        }),
                    )
                    .child(icon_box_px(
                        theme.icon(WaveIcon::Close),
                        12.0,
                        theme.text_secondary,
                    )),
            );

        let tabs = div()
            .flex_shrink_0()
            .px(px(16.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.border_soft)
            .flex()
            .gap_1()
            .children(
                [
                    (EqTab::Eq, "15-Band EQ"),
                    (EqTab::Calibration, "Ear Calibration"),
                ]
                .into_iter()
                .enumerate()
                .map(|(idx, (tab, label))| {
                    let active = self.active_tab == tab;
                    div()
                        .id(("eq-tab-btn", idx))
                        .flex_1()
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .text_center()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .bg(if active {
                            theme.accent_soft
                        } else {
                            Rgba::default()
                        })
                        .text_color(if active {
                            theme.accent
                        } else {
                            theme.text_secondary
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.active_tab = tab;
                                if tab == EqTab::Calibration {
                                    this.cal_saved_profiles =
                                        this.app_state.ear_calibration.saved_profiles();
                                }
                                cx.notify();
                            }),
                        )
                        .child(label)
                }),
            );

        let body = div()
            .id("eq-scroll-body")
            .flex_1()
            .min_h_0()
            .min_h_0().scroll_y("scroll:features/mod.rs:2747")
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            .map(|el| match self.active_tab {
                EqTab::Eq => el
                    .child(self.render_response_graph())
                    .child(self.render_clarity_card(cx))
                    .child(self.render_autoeq_section(cx))
                    .child(self.render_presets_section(cx))
                    .child(self.render_bands_section(cx)),
                EqTab::Calibration => el.child(self.render_calibration_tab(cx)),
            });

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(tabs)
            .child(body)
            .into_any_element()
    }
}

// Frequency-response curve math matching `src/features/equalizer/eqResponse.ts` & `eq_dsp.rs`.

const EQ_CURVE_FS: f64 = 48_000.0;

fn biquad_db(b: [f64; 3], a: [f64; 3], f: f64) -> f64 {
    let w = (2.0 * std::f64::consts::PI * f) / EQ_CURVE_FS;
    let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
    let nr = b[0] + b[1] * c1 + b[2] * c2;
    let ni = -(b[1] * s1 + b[2] * s2);
    let dr = a[0] + a[1] * c1 + a[2] * c2;
    let di = -(a[1] * s1 + a[2] * s2);
    let denom = (dr * dr + di * di).max(1e-18);
    10.0 * ((nr * nr + ni * ni) / denom).log10()
}

fn filter_db(p: &PeqFilter, f: f64) -> f64 {
    if p.gain_db.abs() < 1e-9 {
        return 0.0;
    }
    let a = 10f64.powf(p.gain_db / 40.0);
    let w0 = (2.0 * std::f64::consts::PI * p.freq_hz) / EQ_CURVE_FS;
    let c = w0.cos();
    let alpha = w0.sin() / (2.0 * p.q.max(0.05));
    match p.kind {
        PeqFilterKind::Peaking => biquad_db(
            [1.0 + alpha * a, -2.0 * c, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * c, 1.0 - alpha / a],
            f,
        ),
        PeqFilterKind::LowShelf => {
            let s = 2.0 * a.sqrt() * alpha;
            let (ap, am) = (a + 1.0, a - 1.0);
            biquad_db(
                [
                    a * (ap - am * c + s),
                    2.0 * a * (am - ap * c),
                    a * (ap - am * c - s),
                ],
                [ap + am * c + s, -2.0 * (am + ap * c), ap + am * c - s],
                f,
            )
        }
        PeqFilterKind::HighShelf => {
            let s = 2.0 * a.sqrt() * alpha;
            let (ap, am) = (a + 1.0, a - 1.0);
            biquad_db(
                [
                    a * (ap + am * c + s),
                    -2.0 * a * (am + ap * c),
                    a * (ap + am * c - s),
                ],
                [ap - am * c + s, 2.0 * (am - ap * c), ap - am * c - s],
                f,
            )
        }
    }
}

fn slider_db(gains: &[f32; 15], freqs: &[i32; 15], f: f64) -> f64 {
    if f <= f64::from(freqs[0]) {
        return f64::from(gains[0]);
    }
    if f >= f64::from(freqs[14]) {
        return f64::from(gains[14]);
    }
    let mut i = 0usize;
    while i < 13 && f > f64::from(freqs[i + 1]) {
        i += 1;
    }
    let f0 = f64::from(freqs[i]).log2();
    let f1 = f64::from(freqs[i + 1]).log2();
    let t = (f.log2() - f0) / (f1 - f0).max(1e-6);
    f64::from(gains[i]) + t * f64::from(gains[i + 1] - gains[i])
}

fn autoeq_db(peq: Option<&ParametricEq>, f: f64) -> f64 {
    match peq {
        Some(p) => p.filters.iter().map(|flt| filter_db(flt, f)).sum(),
        None => 0.0,
    }
}

fn log_x(f: f64) -> f64 {
    ((f / 20.0).log10() / 3.0).clamp(0.0, 1.0)
}

