use crate::cache::CacheManager;
use crate::media::mpv_widget::MpvPlayer;
use crate::media::trimmer::{
    resolve_stream_urls, suggested_download_path, trim_to_destination,
};
use crate::model::{
    format_timestamp_precise, CachedClip, Category, ClipResult, ExportCodec,
};
use crate::ui::dnd::{
    attach_dynamic_file_drag_source, attach_file_drag_source, copy_file_to_clipboard, sym_icon,
};
use gtk4::cairo;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragTarget {
    None,
    InHandle,
    OutHandle,
    Playhead,
}

#[derive(Clone)]
struct TrimState {
    clip: Option<ClipResult>,
    category: Category,
    duration: f64,
    pos: f64,
    in_secs: f64,
    out_secs: f64,
    ab_loop: bool,
    muted: bool,
    drag_target: DragTarget,
    codec: ExportCodec,
    busy: bool,
    load_gen: u64,
    prep_gen: u64,
}

impl Default for TrimState {
    fn default() -> Self {
        Self {
            clip: None,
            category: Category::Universal,
            duration: 10.0,
            pos: 0.0,
            in_secs: 0.0,
            out_secs: 8.0,
            ab_loop: true,
            muted: false,
            drag_target: DragTarget::None,
            codec: ExportCodec::Mp4H264,
            busy: false,
            load_gen: 0,
            prep_gen: 0,
        }
    }
}

#[derive(Clone)]
pub struct PreviewPanel {
    pub root: gtk4::Stack,
    pub player: MpvPlayer,
    state: Rc<RefCell<TrimState>>,
    drag_ready_path: Rc<RefCell<Option<PathBuf>>>,
    drag_pill: gtk4::Box,
    stage_spinner: gtk4::Spinner,
    title_lbl: gtk4::Label,
    meta_lbl: gtk4::Label,
    in_lbl: gtk4::Label,
    slice_lbl: gtk4::Label,
    out_lbl: gtk4::Label,
    time_pos_lbl: gtk4::Label,
    timeline: gtk4::DrawingArea,
    play_btn: gtk4::Button,
    dl_btn: gtk4::Button,
    save_as_btn: gtk4::Button,
    copy_btn: gtk4::Button,
    open_btn: gtk4::Button,
    ready_slot: gtk4::Box,
    preview_max_height: u32,
    schedule_bg_prep: Rc<dyn Fn()>,
    rt: tokio::runtime::Handle,
}

impl PreviewPanel {
    pub fn new(
        window: gtk4::ApplicationWindow,
        rt: tokio::runtime::Handle,
        cache: Arc<CacheManager>,
        preview_max_height: u32,
        on_downloads_changed: Rc<dyn Fn()>,
    ) -> Self {
        let stack = gtk4::Stack::new();
        stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
        stack.set_transition_duration(150);
        stack.set_vexpand(true);
        stack.set_hexpand(true);

        // ====================================================================
        // Empty State
        // ====================================================================
        let empty_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        empty_box.add_css_class("inspector-pane");
        empty_box.set_vexpand(true);
        empty_box.set_hexpand(true);

        let empty_center = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        empty_center.set_valign(gtk4::Align::Center);
        empty_center.set_halign(gtk4::Align::Center);
        empty_center.set_vexpand(true);

        let empty_ic = sym_icon("camera-video-symbolic", 28);
        empty_ic.add_css_class("empty-icon");
        let empty_lbl = gtk4::Label::new(Some("No Selection"));
        empty_lbl.add_css_class("empty-label");
        empty_center.append(&empty_ic);
        empty_center.append(&empty_lbl);
        empty_box.append(&empty_center);
        stack.add_named(&empty_box, Some("empty"));

        // ====================================================================
        // Active QuickTime / Final Cut Inspector
        // ====================================================================
        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk4::PolicyType::Never);
        scroll.set_vexpand(true);
        scroll.set_hexpand(true);

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        content.add_css_class("inspector-pane");
        content.set_valign(gtk4::Align::Start);
        content.set_hexpand(true);

        // Edge-to-Edge 16:9 libmpv Preview Stage (Click = Play/Pause, Drag = Drop Clip into Concat!)
        let aspect = gtk4::AspectFrame::new(0.5, 0.0, 16.0 / 9.0, false);
        aspect.set_hexpand(true);
        aspect.set_vexpand(false);
        aspect.set_valign(gtk4::Align::Start);

        let video_overlay = gtk4::Overlay::new();
        video_overlay.add_css_class("video-stage");
        video_overlay.set_overflow(gtk4::Overflow::Hidden);
        video_overlay.set_hexpand(true);
        video_overlay.set_vexpand(true);

        let player = MpvPlayer::new();
        video_overlay.set_child(Some(&player.widget));

        // Subtle centered spinner shown while resolving new clip
        let stage_spinner = gtk4::Spinner::new();
        stage_spinner.set_halign(gtk4::Align::Center);
        stage_spinner.set_valign(gtk4::Align::Center);
        stage_spinner.set_size_request(24, 24);
        stage_spinner.set_visible(false);
        video_overlay.add_overlay(&stage_spinner);

        // Subtle top-right "Drag" indicator pill once slice is prepped & directly draggable off preview!
        let drag_pill = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        drag_pill.add_css_class("drag-ready-pill");
        drag_pill.set_halign(gtk4::Align::End);
        drag_pill.set_valign(gtk4::Align::Start);
        drag_pill.set_margin_top(8);
        drag_pill.set_margin_end(8);
        drag_pill.append(&sym_icon("list-drag-handle-symbolic", 12));
        drag_pill.append(&gtk4::Label::new(Some("Drag")));
        drag_pill.set_visible(false);
        video_overlay.add_overlay(&drag_pill);

        let drag_ready_path: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
        attach_dynamic_file_drag_source(&video_overlay, drag_ready_path.clone());

        // Single click on video toggles Play/Pause
        {
            let p = player.clone();
            let click = gtk4::GestureClick::new();
            click.connect_released(move |_, n_press, _, _| {
                if n_press == 1 {
                    p.toggle_pause();
                }
            });
            video_overlay.add_controller(click);
        }

        aspect.set_child(Some(&video_overlay));
        content.append(&aspect);

        let state = Rc::new(RefCell::new(TrimState::default()));

        // Compact Transport Bar (guaranteed to fit cleanly down to 330px width!)
        let transport = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
        let prev_f = make_flat_icon("media-skip-backward-symbolic", "Previous Frame");
        let play_btn = make_flat_icon("media-playback-start-symbolic", "Play / Pause");
        let next_f = make_flat_icon("media-skip-forward-symbolic", "Next Frame");

        let set_in_btn = gtk4::Button::with_label("In");
        set_in_btn.add_css_class("flat-btn");
        set_in_btn.set_tooltip_text(Some("Set In Point"));
        let set_out_btn = gtk4::Button::with_label("Out");
        set_out_btn.add_css_class("flat-btn");
        set_out_btn.set_tooltip_text(Some("Set Out Point"));

        let loop_btn = gtk4::ToggleButton::new();
        loop_btn.add_css_class("flat-btn");
        loop_btn.set_child(Some(&sym_icon("media-playlist-repeat-symbolic", 14)));
        loop_btn.set_active(true);
        loop_btn.set_tooltip_text(Some("Loop Selection"));

        let mute_btn = gtk4::ToggleButton::new();
        mute_btn.add_css_class("flat-btn");
        mute_btn.set_child(Some(&sym_icon("audio-volume-high-symbolic", 14)));
        mute_btn.set_tooltip_text(Some("Mute"));

        let t_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        t_spacer.set_hexpand(true);

        let time_pos_lbl = gtk4::Label::new(Some("00:00.0"));
        time_pos_lbl.add_css_class("mono");

        transport.append(&prev_f);
        transport.append(&play_btn);
        transport.append(&next_f);
        transport.append(&set_in_btn);
        transport.append(&set_out_btn);
        transport.append(&loop_btn);
        transport.append(&mute_btn);
        transport.append(&t_spacer);
        transport.append(&time_pos_lbl);
        content.append(&transport);

        // Authentic QuickTime Golden-Amber Precision Trim Bar
        let timeline = gtk4::DrawingArea::new();
        timeline.set_size_request(200, 42);
        timeline.set_hexpand(true);
        {
            let st = state.clone();
            timeline.set_draw_func(move |_area, cr, w, h| {
                draw_quicktime_trim_bar(cr, w as f64, h as f64, &st.borrow());
            });
        }
        content.append(&timeline);

        // Symmetric 3-Point Time Readout: IN · Duration Chip · OUT
        let range_row = gtk4::CenterBox::new();
        let in_lbl = gtk4::Label::new(Some("00:00.0"));
        in_lbl.add_css_class("mono-muted");
        let slice_lbl = gtk4::Label::new(Some("8.0s"));
        slice_lbl.add_css_class("duration-chip");
        let out_lbl = gtk4::Label::new(Some("00:08.0"));
        out_lbl.add_css_class("mono-muted");
        range_row.set_start_widget(Some(&in_lbl));
        range_row.set_center_widget(Some(&slice_lbl));
        range_row.set_end_widget(Some(&out_lbl));
        content.append(&range_row);

        let sep = gtk4::Separator::new(gtk4::Orientation::Horizontal);
        sep.add_css_class("hairline");
        content.append(&sep);

        // Clip Title & Metadata
        let info_box = gtk4::Box::new(gtk4::Orientation::Vertical, 3);
        let title_lbl = gtk4::Label::new(None);
        title_lbl.add_css_class("inspector-title");
        title_lbl.set_xalign(0.0);
        title_lbl.set_wrap(true);
        title_lbl.set_lines(2);
        title_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        let meta_lbl = gtk4::Label::new(None);
        meta_lbl.add_css_class("inspector-sub");
        meta_lbl.set_xalign(0.0);
        meta_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        info_box.append(&title_lbl);
        info_box.append(&meta_lbl);
        content.append(&info_box);

        // Format Picker
        let fmt_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let fmt_caption = gtk4::Label::new(Some("Format"));
        fmt_caption.add_css_class("inspector-sub");
        fmt_caption.set_hexpand(true);
        fmt_caption.set_xalign(0.0);

        let codec_mb = gtk4::MenuButton::new();
        codec_mb.add_css_class("pill-icon-btn");
        let codec_btn_lbl = gtk4::Label::new(Some(ExportCodec::Mp4H264.label()));
        let codec_btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        codec_btn_box.append(&codec_btn_lbl);
        codec_btn_box.append(&sym_icon("pan-down-symbolic", 12));
        codec_mb.set_child(Some(&codec_btn_box));

        let codec_pop = gtk4::Popover::new();
        codec_pop.add_css_class("macos-pop");
        codec_pop.set_has_arrow(false);
        codec_pop.set_offset(0, 6);
        let codec_list = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        codec_list.set_size_request(164, -1);
        for &c in ExportCodec::ALL {
            let row_btn = gtk4::Button::with_label(c.label());
            row_btn.add_css_class("menu-row");
            if let Some(ch) = row_btn.child().and_downcast::<gtk4::Label>() {
                ch.set_xalign(0.0);
            }
            let st_c = state.clone();
            let lbl_c = codec_btn_lbl.clone();
            let pop_c = codec_pop.clone();
            row_btn.connect_clicked(move |_| {
                st_c.borrow_mut().codec = c;
                lbl_c.set_text(c.label());
                pop_c.popdown();
            });
            codec_list.append(&row_btn);
        }
        codec_pop.set_child(Some(&codec_list));
        codec_mb.set_popover(Some(&codec_pop));

        fmt_row.append(&fmt_caption);
        fmt_row.append(&codec_mb);
        content.append(&fmt_row);

        // Compact Non-Clipping Action Row: Download | Save As | Copy | Open
        let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);

        let dl_btn = gtk4::Button::new();
        dl_btn.add_css_class("primary-btn");
        dl_btn.set_hexpand(true);
        let dl_inner = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        dl_inner.set_halign(gtk4::Align::Center);
        dl_inner.append(&sym_icon("folder-download-symbolic", 14));
        dl_inner.append(&gtk4::Label::new(Some("Download")));
        dl_btn.set_child(Some(&dl_inner));
        dl_btn.set_tooltip_text(Some("Save trimmed clip to ~/Downloads/ClipForge"));

        let save_as_btn = gtk4::Button::new();
        save_as_btn.add_css_class("sec-btn");
        save_as_btn.set_child(Some(&sym_icon("document-save-as-symbolic", 14)));
        save_as_btn.set_tooltip_text(Some("Save As…"));

        let copy_btn = gtk4::Button::new();
        copy_btn.add_css_class("sec-btn");
        let copy_inner = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
        copy_inner.set_halign(gtk4::Align::Center);
        copy_inner.append(&sym_icon("edit-copy-symbolic", 14));
        copy_inner.append(&gtk4::Label::new(Some("Copy")));
        copy_btn.set_child(Some(&copy_inner));
        copy_btn.set_tooltip_text(Some("Copy clip file to clipboard"));

        let open_btn = gtk4::Button::new();
        open_btn.add_css_class("sec-btn");
        open_btn.set_child(Some(&sym_icon("document-send-symbolic", 14)));
        open_btn.set_tooltip_text(Some("Open Source"));

        actions.append(&dl_btn);
        actions.append(&save_as_btn);
        actions.append(&copy_btn);
        actions.append(&open_btn);
        content.append(&actions);

        // Draggable Ready File Slot
        let ready_slot = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        ready_slot.set_visible(false);
        content.append(&ready_slot);

        scroll.set_child(Some(&content));
        stack.add_named(&scroll, Some("player"));
        stack.set_visible_child_name("empty");

        // ====================================================================
        // Debounced Background Auto-Prep for Instant Video-Preview Drag-Out!
        // ====================================================================
        let schedule_bg_prep: Rc<dyn Fn()> = {
            let st = state.clone();
            let rt_h = rt.clone();
            let cache_c = cache.clone();
            let drp = drag_ready_path.clone();
            let dp = drag_pill.clone();
            let vo = video_overlay.clone();
            Rc::new(move || {
                let gen = {
                    let mut s = st.borrow_mut();
                    s.prep_gen += 1;
                    s.prep_gen
                };
                *drp.borrow_mut() = None;
                dp.set_visible(false);
                vo.set_cursor_from_name(Some("pointer"));

                let st_t = st.clone();
                let rt_t = rt_h.clone();
                let cache_t = cache_c.clone();
                let drp_t = drp.clone();
                let dp_t = dp.clone();
                let vo_t = vo.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(750), move || {
                    let (clip, cat, in_s, out_s, codec) = {
                        let s = st_t.borrow();
                        if s.prep_gen != gen || s.busy {
                            return;
                        }
                        let Some(clip) = s.clip.clone() else { return };
                        if !clip.is_streamable() {
                            return;
                        }
                        (clip, s.category, s.in_secs, s.out_secs, s.codec)
                    };
                    // Only auto-prep slices <= 30s so background work stays ultra-light
                    if (out_s - in_s) > 30.0 {
                        return;
                    }
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    rt_t.spawn(async move {
                        let res = trim_to_destination(
                            &clip,
                            cat.slug(),
                            in_s,
                            out_s,
                            codec,
                            &cache_t,
                            None,
                        )
                        .await;
                        let _ = tx.send(res);
                    });

                    let st_done = st_t.clone();
                    let drp_d = drp_t.clone();
                    let dp_d = dp_t.clone();
                    let vo_d = vo_t.clone();
                    glib::MainContext::default().spawn_local(async move {
                        if let Ok(Ok(cached)) = rx.await {
                            if st_done.borrow().prep_gen == gen {
                                *drp_d.borrow_mut() = Some(cached.file_path);
                                dp_d.set_visible(true);
                                vo_d.set_cursor_from_name(Some("grab"));
                            }
                        }
                    });
                });
            })
        };

        // ====================================================================
        // QuickTime Trim Bar Pointer Dragging
        // ====================================================================
        {
            let st = state.clone();
            let p = player.clone();
            let tl = timeline.clone();
            let in_l = in_lbl.clone();
            let sl_l = slice_lbl.clone();
            let out_l = out_lbl.clone();
            let prep = schedule_bg_prep.clone();
            let drag = gtk4::GestureDrag::new();
            let start_x = Rc::new(RefCell::new(0.0_f64));

            let (st_b, p_b, tl_b, sx_b, il_b, sl_b, ol_b) = (
                st.clone(),
                p.clone(),
                tl.clone(),
                start_x.clone(),
                in_l.clone(),
                sl_l.clone(),
                out_l.clone(),
            );
            drag.connect_drag_begin(move |_, x, _| {
                *sx_b.borrow_mut() = x;
                let w = tl_b.width().max(1) as f64;
                let mut s = st_b.borrow_mut();
                let dur = s.duration.max(0.1);
                let in_x = time_to_x(s.in_secs, dur, w);
                let out_x = time_to_x(s.out_secs, dur, w);

                if (x - in_x).abs() <= 16.0 {
                    s.drag_target = DragTarget::InHandle;
                } else if (x - out_x).abs() <= 16.0 {
                    s.drag_target = DragTarget::OutHandle;
                } else {
                    s.drag_target = DragTarget::Playhead;
                    let t = x_to_time(x, dur, w);
                    s.pos = t;
                    p_b.seek_absolute(t);
                }
                update_range_labels(&s, &il_b, &sl_b, &ol_b);
                tl_b.queue_draw();
            });

            let (st_u, p_u, tl_u, sx_u, il_u, sl_u, ol_u) = (
                st.clone(),
                p.clone(),
                tl.clone(),
                start_x.clone(),
                in_l.clone(),
                sl_l.clone(),
                out_l.clone(),
            );
            drag.connect_drag_update(move |_, dx, _| {
                let x = *sx_u.borrow() + dx;
                let w = tl_u.width().max(1) as f64;
                let mut s = st_u.borrow_mut();
                let dur = s.duration.max(0.1);
                let t = x_to_time(x, dur, w);
                match s.drag_target {
                    DragTarget::InHandle => {
                        s.in_secs = t.min((s.out_secs - 0.3).max(0.0));
                        s.pos = s.in_secs;
                        p_u.seek_absolute(s.in_secs);
                        if s.ab_loop {
                            p_u.set_ab_loop(Some(s.in_secs), Some(s.out_secs));
                        }
                    }
                    DragTarget::OutHandle => {
                        s.out_secs = t.max((s.in_secs + 0.3).min(dur));
                        s.pos = s.out_secs;
                        p_u.seek_absolute(s.out_secs);
                        if s.ab_loop {
                            p_u.set_ab_loop(Some(s.in_secs), Some(s.out_secs));
                        }
                    }
                    DragTarget::Playhead => {
                        s.pos = t;
                        p_u.seek_absolute(t);
                    }
                    DragTarget::None => {}
                }
                update_range_labels(&s, &il_u, &sl_u, &ol_u);
                tl_u.queue_draw();
            });

            let st_e = st.clone();
            drag.connect_drag_end(move |_, _, _| {
                let changed_trim = matches!(
                    st_e.borrow().drag_target,
                    DragTarget::InHandle | DragTarget::OutHandle
                );
                st_e.borrow_mut().drag_target = DragTarget::None;
                if changed_trim {
                    prep();
                }
            });
            timeline.add_controller(drag);
        }

        // Transport Wiring
        {
            let p = player.clone();
            prev_f.connect_clicked(move |_| p.step_frame(false));
        }
        {
            let p = player.clone();
            next_f.connect_clicked(move |_| p.step_frame(true));
        }
        {
            let p = player.clone();
            play_btn.connect_clicked(move |btn| {
                let paused = p.toggle_pause();
                btn.set_child(Some(&sym_icon(
                    if paused {
                        "media-playback-start-symbolic"
                    } else {
                        "media-playback-pause-symbolic"
                    },
                    14,
                )));
            });
        }
        {
            let p = player.clone();
            let st = state.clone();
            let tl = timeline.clone();
            let il = in_lbl.clone();
            let sl = slice_lbl.clone();
            let ol = out_lbl.clone();
            let prep = schedule_bg_prep.clone();
            set_in_btn.connect_clicked(move |_| {
                let pos = p.time_pos();
                let mut s = st.borrow_mut();
                s.in_secs = pos.clamp(0.0, (s.out_secs - 0.3).max(0.0));
                if s.ab_loop {
                    p.set_ab_loop(Some(s.in_secs), Some(s.out_secs));
                }
                update_range_labels(&s, &il, &sl, &ol);
                drop(s);
                tl.queue_draw();
                prep();
            });
        }
        {
            let p = player.clone();
            let st = state.clone();
            let tl = timeline.clone();
            let il = in_lbl.clone();
            let sl = slice_lbl.clone();
            let ol = out_lbl.clone();
            let prep = schedule_bg_prep.clone();
            set_out_btn.connect_clicked(move |_| {
                let pos = p.time_pos();
                let mut s = st.borrow_mut();
                let dur = s.duration.max(0.5);
                s.out_secs = pos.clamp((s.in_secs + 0.3).min(dur), dur);
                if s.ab_loop {
                    p.set_ab_loop(Some(s.in_secs), Some(s.out_secs));
                }
                update_range_labels(&s, &il, &sl, &ol);
                drop(s);
                tl.queue_draw();
                prep();
            });
        }
        {
            let p = player.clone();
            let st = state.clone();
            loop_btn.connect_toggled(move |b| {
                let active = b.is_active();
                let mut s = st.borrow_mut();
                s.ab_loop = active;
                if active {
                    p.set_ab_loop(Some(s.in_secs), Some(s.out_secs));
                } else {
                    p.set_ab_loop(None, None);
                }
            });
        }
        {
            let p = player.clone();
            let st = state.clone();
            mute_btn.connect_toggled(move |b| {
                let m = b.is_active();
                st.borrow_mut().muted = m;
                p.set_muted(m);
                b.set_child(Some(&sym_icon(
                    if m {
                        "audio-volume-muted-symbolic"
                    } else {
                        "audio-volume-high-symbolic"
                    },
                    14,
                )));
            });
        }

        // Shared Export Runner (Download | Save As | Copy)
        let run_export = {
            let st = state.clone();
            let rt_h = rt.clone();
            let cache_c = cache.clone();
            let dl_c = dl_btn.clone();
            let sa_c = save_as_btn.clone();
            let cp_c = copy_btn.clone();
            let meta_c = meta_lbl.clone();
            let slot_c = ready_slot.clone();
            let drp = drag_ready_path.clone();
            let dp = drag_pill.clone();
            let vo = video_overlay.clone();
            let dl_cb = on_downloads_changed.clone();

            Rc::new(move |dest: Option<PathBuf>, auto_copy: bool| {
                // Fast-path: if Copy requested and auto-prepped slice already exists on disk!
                if auto_copy && dest.is_none() {
                    if let Some(existing) = drp.borrow().clone() {
                        if existing.exists() {
                            if copy_file_to_clipboard(
                                &gtk4::prelude::WidgetExt::display(&cp_c),
                                &existing,
                            )
                            .is_ok()
                            {
                                flash_copied(&cp_c);
                                meta_c.set_text("Copied to clipboard");
                                return;
                            }
                        }
                    }
                }

                let (clip, cat, in_s, out_s, codec) = {
                    let mut s = st.borrow_mut();
                    if s.busy {
                        return;
                    }
                    let Some(clip) = s.clip.clone() else {
                        return;
                    };
                    s.busy = true;
                    (clip, s.category, s.in_secs, s.out_secs, s.codec)
                };

                dl_c.set_sensitive(false);
                sa_c.set_sensitive(false);
                cp_c.set_sensitive(false);
                meta_c.set_text("Preparing…");

                let (tx, rx) = tokio::sync::oneshot::channel();
                let cache_bg = cache_c.clone();
                rt_h.spawn(async move {
                    let res = trim_to_destination(
                        &clip,
                        cat.slug(),
                        in_s,
                        out_s,
                        codec,
                        &cache_bg,
                        dest,
                    )
                    .await;
                    let _ = tx.send(res);
                });

                let st_d = st.clone();
                let dl_d = dl_c.clone();
                let sa_d = sa_c.clone();
                let cp_d = cp_c.clone();
                let meta_d = meta_c.clone();
                let slot_d = slot_c.clone();
                let drp_d = drp.clone();
                let dp_d = dp.clone();
                let vo_d = vo.clone();
                let cb_d = dl_cb.clone();
                glib::MainContext::default().spawn_local(async move {
                    let res = rx.await;
                    st_d.borrow_mut().busy = false;
                    dl_d.set_sensitive(true);
                    sa_d.set_sensitive(true);
                    cp_d.set_sensitive(true);

                    match res {
                        Ok(Ok(cached)) => {
                            let mb = cached.size_bytes as f64 / 1_048_576.0;
                            *drp_d.borrow_mut() = Some(cached.file_path.clone());
                            dp_d.set_visible(true);
                            vo_d.set_cursor_from_name(Some("grab"));

                            if auto_copy {
                                if copy_file_to_clipboard(
                                    &gtk4::prelude::WidgetExt::display(&cp_d),
                                    &cached.file_path,
                                )
                                .is_ok()
                                {
                                    flash_copied(&cp_d);
                                }
                                meta_d.set_text(&format!("Copied · {:.1} MB", mb));
                            } else {
                                meta_d.set_text(&format!("Saved · {:.1} MB", mb));
                            }
                            render_ready_file_row(&slot_d, &cached.file_path, cached.size_bytes);
                            cb_d();
                        }
                        Ok(Err(e)) => meta_d.set_text(&e),
                        Err(_) => {}
                    }
                });
            })
        };

        // Download -> ~/Downloads/ClipForge/
        {
            let st = state.clone();
            let run = run_export.clone();
            dl_btn.connect_clicked(move |_| {
                let s = st.borrow();
                if let Some(clip) = &s.clip {
                    let dest = suggested_download_path(&clip.title, s.in_secs, s.out_secs, s.codec);
                    drop(s);
                    run(Some(dest), false);
                }
            });
        }

        // Save As…
        {
            let st = state.clone();
            let run = run_export.clone();
            let win_c = window.clone();
            save_as_btn.connect_clicked(move |_| {
                let (suggested_name, initial_dir) = {
                    let s = st.borrow();
                    let Some(clip) = &s.clip else { return };
                    let p = suggested_download_path(&clip.title, s.in_secs, s.out_secs, s.codec);
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "clip.mp4".into());
                    let dir = p.parent().map(|d| d.to_path_buf());
                    (name, dir)
                };

                let dialog = gtk4::FileDialog::builder()
                    .title("Save Clip")
                    .initial_name(&suggested_name)
                    .build();
                if let Some(dir) = initial_dir {
                    let _ = std::fs::create_dir_all(&dir);
                    dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
                }
                let run_c = run.clone();
                dialog.save(Some(&win_c), gio::Cancellable::NONE, move |res| {
                    if let Ok(file) = res {
                        if let Some(path) = file.path() {
                            run_c(Some(path), false);
                        }
                    }
                });
            });
        }

        // Copy
        {
            let run = run_export.clone();
            copy_btn.connect_clicked(move |_| run(None, true));
        }

        // Open source
        {
            let st = state.clone();
            open_btn.connect_clicked(move |_| {
                if let Some(clip) = &st.borrow().clip {
                    let _ = std::process::Command::new("xdg-open")
                        .arg(&clip.page_url)
                        .spawn();
                }
            });
        }

        // Playhead 100ms sync
        {
            let p = player.clone();
            let st = state.clone();
            let tl = timeline.clone();
            let tp = time_pos_lbl.clone();
            let il = in_lbl.clone();
            let sl = slice_lbl.clone();
            let ol = out_lbl.clone();
            let pb = play_btn.clone();
            let sp = stage_spinner.clone();
            glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
                let mut s = st.borrow_mut();
                if s.drag_target == DragTarget::None {
                    if let Some(d) = p.duration() {
                        if d > 0.5 {
                            if sp.is_visible() {
                                sp.stop();
                                sp.set_visible(false);
                            }
                            if (s.duration - d).abs() > 0.4 {
                                let was_default = s.out_secs >= s.duration - 0.5 || s.out_secs <= 0.5;
                                s.duration = d;
                                if was_default {
                                    s.out_secs = d.min(10.0);
                                } else {
                                    s.out_secs = s.out_secs.min(d);
                                }
                                if s.ab_loop {
                                    p.set_ab_loop(Some(s.in_secs), Some(s.out_secs));
                                }
                                update_range_labels(&s, &il, &sl, &ol);
                            }
                        }
                    }
                    s.pos = p.time_pos();
                    tp.set_text(&format_timestamp_precise(s.pos));
                    pb.set_child(Some(&sym_icon(
                        if p.is_paused() {
                            "media-playback-start-symbolic"
                        } else {
                            "media-playback-pause-symbolic"
                        },
                        14,
                    )));
                    tl.queue_draw();
                }
                glib::ControlFlow::Continue
            });
        }

        Self {
            root: stack,
            player,
            state,
            drag_ready_path,
            drag_pill,
            stage_spinner,
            title_lbl,
            meta_lbl,
            in_lbl,
            slice_lbl,
            out_lbl,
            time_pos_lbl,
            timeline,
            play_btn,
            dl_btn,
            save_as_btn,
            copy_btn,
            open_btn,
            ready_slot,
            preview_max_height,
            schedule_bg_prep,
            rt,
        }
    }

    pub fn load_clip(&self, clip: ClipResult, category: Category) {
        self.root.set_visible_child_name("player");
        self.title_lbl.set_text(&clip.title);
        self.ready_slot.set_visible(false);
        *self.drag_ready_path.borrow_mut() = None;
        self.drag_pill.set_visible(false);

        // Immediately stop old playback & clear old A-B loop so previous clip NEVER stays frozen!
        self.player.set_ab_loop(None, None);
        self.player.stop();

        let mut meta_parts = vec![clip.source_name.clone()];
        if let Some(res) = clip.resolution_badge() {
            meta_parts.push(res);
        }
        if !clip.channel_or_author.is_empty() && clip.channel_or_author != clip.source_name {
            meta_parts.push(clip.channel_or_author.clone());
        }
        let base_meta = meta_parts.join(" · ");

        let initial_dur = clip.duration_secs.unwrap_or(15.0).max(1.0);
        let gen = {
            let mut s = self.state.borrow_mut();
            s.load_gen += 1;
            s.prep_gen += 1;
            s.clip = Some(clip.clone());
            s.category = category;
            s.duration = initial_dur;
            s.pos = 0.0;
            s.in_secs = 0.0;
            s.out_secs = initial_dur.min(10.0);
            update_range_labels(&s, &self.in_lbl, &self.slice_lbl, &self.out_lbl);
            s.load_gen
        };
        self.time_pos_lbl.set_text("00:00.0");
        self.timeline.queue_draw();

        if !clip.is_streamable() {
            self.stage_spinner.stop();
            self.stage_spinner.set_visible(false);
            self.dl_btn.set_sensitive(false);
            self.save_as_btn.set_sensitive(false);
            self.copy_btn.set_sensitive(false);
            self.open_btn.set_sensitive(true);
            self.meta_lbl.set_text(&format!("{base_meta} · External pack"));
            return;
        }

        self.stage_spinner.set_visible(true);
        self.stage_spinner.start();
        self.dl_btn.set_sensitive(true);
        self.save_as_btn.set_sensitive(true);
        self.copy_btn.set_sensitive(true);
        self.open_btn.set_sensitive(true);
        self.meta_lbl.set_text(&format!("{base_meta} · Loading…"));

        let max_h = Some(self.preview_max_height);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn(async move {
            let res = resolve_stream_urls(&clip, max_h).await;
            let _ = tx.send(res);
        });

        let st = self.state.clone();
        let player = self.player.clone();
        let meta = self.meta_lbl.clone();
        let pb = self.play_btn.clone();
        let sp = self.stage_spinner.clone();
        let prep = self.schedule_bg_prep.clone();
        glib::MainContext::default().spawn_local(async move {
            let Ok(res) = rx.await else { return };
            if st.borrow().load_gen != gen {
                return;
            }
            match res {
                Ok(stream) => {
                    player.load_stream(&stream.video_url, stream.audio_url.as_deref());
                    let s = st.borrow();
                    if s.ab_loop {
                        player.set_ab_loop(Some(s.in_secs), Some(s.out_secs));
                    }
                    drop(s);
                    pb.set_child(Some(&sym_icon("media-playback-pause-symbolic", 14)));
                    meta.set_text(&base_meta);
                    // Silently pre-slice current [IN..OUT] so the preview becomes immediately draggable!
                    prep();
                }
                Err(e) => {
                    sp.stop();
                    sp.set_visible(false);
                    meta.set_text(&e);
                }
            }
        });
    }

    pub fn play_disk_file(&self, path: &Path, size_bytes: u64) {
        self.root.set_visible_child_name("player");
        self.stage_spinner.stop();
        self.stage_spinner.set_visible(false);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Video".into());
        self.title_lbl.set_text(&name);
        self.meta_lbl.set_text(&format!(
            "Downloads/ClipForge · {:.1} MB",
            size_bytes as f64 / 1_048_576.0
        ));
        {
            let mut s = self.state.borrow_mut();
            s.load_gen += 1;
            s.prep_gen += 1;
            s.clip = None;
            s.pos = 0.0;
            s.in_secs = 0.0;
            s.out_secs = 10.0;
        }
        *self.drag_ready_path.borrow_mut() = Some(path.to_path_buf());
        self.drag_pill.set_visible(true);
        self.dl_btn.set_sensitive(false);
        self.save_as_btn.set_sensitive(false);
        self.copy_btn.set_sensitive(false);
        self.open_btn.set_sensitive(false);
        self.player.set_ab_loop(None, None);
        self.player.load_stream(&path.to_string_lossy(), None);
        render_ready_file_row(&self.ready_slot, path, size_bytes);
    }

    #[allow(dead_code)]
    pub fn play_local_file(&self, cached: &CachedClip) {
        self.play_disk_file(&cached.file_path, cached.size_bytes);
    }
}

fn make_flat_icon(icon: &str, tooltip: &str) -> gtk4::Button {
    let b = gtk4::Button::new();
    b.add_css_class("flat-btn");
    b.set_child(Some(&sym_icon(icon, 14)));
    b.set_tooltip_text(Some(tooltip));
    b
}

fn flash_copied(btn: &gtk4::Button) {
    btn.add_css_class("copied");
    let ok_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    ok_box.set_halign(gtk4::Align::Center);
    ok_box.append(&sym_icon("object-select-symbolic", 14));
    ok_box.append(&gtk4::Label::new(Some("Copied")));
    btn.set_child(Some(&ok_box));

    let btn_c = btn.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(1600), move || {
        btn_c.remove_css_class("copied");
        let orig = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
        orig.set_halign(gtk4::Align::Center);
        orig.append(&sym_icon("edit-copy-symbolic", 14));
        orig.append(&gtk4::Label::new(Some("Copy")));
        btn_c.set_child(Some(&orig));
    });
}

fn render_ready_file_row(slot: &gtk4::Box, path: &Path, size_bytes: u64) {
    while let Some(c) = slot.first_child() {
        slot.remove(&c);
    }

    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    row.add_css_class("file-row");

    let drag_zone = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    drag_zone.set_hexpand(true);
    drag_zone.set_cursor_from_name(Some("grab"));
    drag_zone.set_tooltip_text(Some("Drag file into editor"));
    drag_zone.append(&sym_icon("list-drag-handle-symbolic", 14));

    let fname = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "clip.mp4".into());
    let name_lbl = gtk4::Label::new(Some(&fname));
    name_lbl.set_xalign(0.0);
    name_lbl.set_hexpand(true);
    name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    drag_zone.append(&name_lbl);

    let sz = gtk4::Label::new(Some(&format!("{:.1} MB", size_bytes as f64 / 1_048_576.0)));
    sz.add_css_class("mono-muted");
    drag_zone.append(&sz);

    attach_file_drag_source(&drag_zone, path.to_path_buf());
    row.append(&drag_zone);

    let cp_b = make_flat_icon("edit-copy-symbolic", "Copy File");
    {
        let p = path.to_path_buf();
        cp_b.connect_clicked(move |btn| {
            let disp = gtk4::prelude::WidgetExt::display(btn);
            if copy_file_to_clipboard(&disp, &p).is_ok() {
                btn.set_child(Some(&sym_icon("object-select-symbolic", 14)));
                let b2 = btn.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(1400), move || {
                    b2.set_child(Some(&sym_icon("edit-copy-symbolic", 14)));
                });
            }
        });
    }
    row.append(&cp_b);

    let rev_b = make_flat_icon("folder-open-symbolic", "Show in Files");
    {
        let parent = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| path.to_path_buf());
        rev_b.connect_clicked(move |_| {
            let _ = std::process::Command::new("xdg-open").arg(&parent).spawn();
        });
    }
    row.append(&rev_b);

    slot.append(&row);
    slot.set_visible(true);
}

fn update_range_labels(
    s: &TrimState,
    in_lbl: &gtk4::Label,
    slice_lbl: &gtk4::Label,
    out_lbl: &gtk4::Label,
) {
    in_lbl.set_text(&format_timestamp_precise(s.in_secs));
    out_lbl.set_text(&format_timestamp_precise(s.out_secs));
    let len = (s.out_secs - s.in_secs).max(0.0);
    slice_lbl.set_text(&format!("{len:.1}s"));
}

const PAD_X: f64 = 10.0;

fn time_to_x(t: f64, dur: f64, width: f64) -> f64 {
    let usable = (width - PAD_X * 2.0).max(1.0);
    PAD_X + (t / dur.max(0.1)).clamp(0.0, 1.0) * usable
}

fn x_to_time(x: f64, dur: f64, width: f64) -> f64 {
    let usable = (width - PAD_X * 2.0).max(1.0);
    (((x - PAD_X) / usable).clamp(0.0, 1.0)) * dur.max(0.1)
}

/// Authentic macOS QuickTime Player golden-amber precision trim bracket bar
fn draw_quicktime_trim_bar(cr: &cairo::Context, w: f64, h: f64, s: &TrimState) {
    let rail_h = 24.0;
    let rail_y = (h - rail_h) / 2.0;
    let usable = (w - PAD_X * 2.0).max(1.0);

    // Base filmstrip capsule track
    rounded_rect(cr, PAD_X, rail_y, usable, rail_h, 6.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.06);
    let _ = cr.fill();

    // Subtle filmstrip tick marks across rail
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.09);
    let mut tx = PAD_X + 12.0;
    while tx < PAD_X + usable - 10.0 {
        cr.rectangle(tx, rail_y + 7.0, 1.0, rail_h - 14.0);
        tx += 14.0;
    }
    let _ = cr.fill();

    let dur = s.duration.max(0.1);
    let in_x = time_to_x(s.in_secs, dur, w);
    let out_x = time_to_x(s.out_secs, dur, w);
    let pos_x = time_to_x(s.pos, dur, w);

    // Subtle interior glow inside [IN..OUT]
    let sel_w = (out_x - in_x).max(14.0);
    rounded_rect(cr, in_x, rail_y, sel_w, rail_h, 6.0);
    cr.set_source_rgba(1.0, 0.84, 0.04, 0.14);
    let _ = cr.fill();

    // QuickTime top & bottom golden-amber rails
    cr.set_source_rgba(1.0, 0.84, 0.04, 0.94);
    cr.set_line_width(2.5);
    cr.move_to(in_x + 4.0, rail_y + 1.25);
    cr.line_to(out_x - 4.0, rail_y + 1.25);
    cr.move_to(in_x + 4.0, rail_y + rail_h - 1.25);
    cr.line_to(out_x - 4.0, rail_y + rail_h - 1.25);
    let _ = cr.stroke();

    // Left & right QuickTime golden-amber handle caps with dark vertical grip bar
    for hx in [in_x - 5.0, out_x - 5.0] {
        rounded_rect(cr, hx, rail_y - 1.0, 10.0, rail_h + 2.0, 4.0);
        cr.set_source_rgba(1.0, 0.84, 0.04, 1.0);
        let _ = cr.fill();

        rounded_rect(cr, hx + 4.0, rail_y + 6.0, 2.0, rail_h - 12.0, 1.0);
        cr.set_source_rgba(0.10, 0.10, 0.12, 0.72);
        let _ = cr.fill();
    }

    // Crisp white playhead needle
    rounded_rect(cr, pos_x - 1.25, rail_y - 5.0, 2.5, rail_h + 10.0, 1.25);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.96);
    let _ = cr.fill();
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let rad = r.min(w / 2.0).min(h / 2.0);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - rad, y + rad, rad, -pi / 2.0, 0.0);
    cr.arc(x + w - rad, y + h - rad, rad, 0.0, pi / 2.0);
    cr.arc(x + rad, y + h - rad, rad, pi / 2.0, pi);
    cr.arc(x + rad, y + rad, rad, pi, 3.0 * pi / 2.0);
    cr.close_path();
}
