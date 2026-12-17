use crate::cache::CacheManager;
use crate::media::mpv_widget::MpvPlayer;
use crate::media::trimmer::{resolve_stream_urls, trim_and_grab};
use crate::model::{
    format_timestamp_precise, CachedClip, Category, ClipResult, ExportCodec,
};
use crate::ui::dnd::copy_text_to_clipboard;
use gtk4::cairo;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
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
    insta_copy: bool,
    busy: bool,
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
            insta_copy: true,
            busy: false,
        }
    }
}

#[derive(Clone)]
pub struct PreviewPanel {
    pub root: gtk4::Box,
    pub player: MpvPlayer,
    state: Rc<RefCell<TrimState>>,
    title_lbl: gtk4::Label,
    status_lbl: gtk4::Label,
    in_lbl: gtk4::Label,
    out_lbl: gtk4::Label,
    slice_lbl: gtk4::Label,
    timeline: gtk4::DrawingArea,
    grab_btn: gtk4::Button,
    open_btn: gtk4::Button,
    copy_url_btn: gtk4::Button,
    play_btn: gtk4::Button,
    preview_max_height: u32,
    rt: tokio::runtime::Handle,
}

impl PreviewPanel {
    pub fn new(
        rt: tokio::runtime::Handle,
        cache: Arc<CacheManager>,
        preview_max_height: u32,
        on_clip_grabbed: Rc<dyn Fn(CachedClip, bool)>,
        on_toast: Rc<dyn Fn(&str)>,
    ) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        root.add_css_class("inspector-pane");
        root.set_size_request(410, -1);
        root.set_vexpand(true);

        // Header
        let header_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let title_lbl = gtk4::Label::new(Some("Select a clip to stream & trim"));
        title_lbl.add_css_class("brand-title");
        title_lbl.set_xalign(0.0);
        title_lbl.set_hexpand(true);
        title_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        header_row.append(&title_lbl);
        root.append(&header_row);

        let status_lbl = gtk4::Label::new(Some("Zero-download HTTP Range preview · libmpv"));
        status_lbl.add_css_class("card-meta");
        status_lbl.set_xalign(0.0);
        status_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        root.append(&status_lbl);

        // Embedded libmpv frame
        let mpv_frame = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        mpv_frame.add_css_class("mpv-frame");
        mpv_frame.set_overflow(gtk4::Overflow::Hidden);
        let player = MpvPlayer::new();
        mpv_frame.append(&player.widget);
        root.append(&mpv_frame);

        let state = Rc::new(RefCell::new(TrimState::default()));

        // Visual Dual-Handle Cairo Timeline Scrubber
        let timeline = gtk4::DrawingArea::new();
        timeline.set_size_request(360, 44);
        timeline.set_hexpand(true);
        {
            let st = state.clone();
            timeline.set_draw_func(move |_area, cr, w, h| {
                draw_trim_timeline(cr, w as f64, h as f64, &st.borrow());
            });
        }
        root.append(&timeline);

        // Timestamp Readout Row
        let time_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let in_lbl = gtk4::Label::new(Some("IN 00:00.0"));
        in_lbl.add_css_class("mono-time");
        let slice_lbl = gtk4::Label::new(Some("0.0s slice"));
        slice_lbl.add_css_class("slice-pill");
        slice_lbl.set_hexpand(true);
        slice_lbl.set_halign(gtk4::Align::Center);
        let out_lbl = gtk4::Label::new(Some("OUT 00:00.0"));
        out_lbl.add_css_class("mono-time");
        time_row.append(&in_lbl);
        time_row.append(&slice_lbl);
        time_row.append(&out_lbl);
        root.append(&time_row);

        // Transport + Precision Trim Controls
        let ctrl_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let prev_f = make_btn("◀ 1f", "Step back 1 frame");
        let play_btn = make_btn("⏯", "Play / Pause");
        let next_f = make_btn("1f ▶", "Step forward 1 frame");
        let set_in_btn = make_btn("[ IN", "Set trim IN at current frame");
        let set_out_btn = make_btn("OUT ]", "Set trim OUT at current frame");
        let loop_btn = gtk4::ToggleButton::with_label("↻ A-B");
        loop_btn.add_css_class("pill-chip");
        loop_btn.set_active(true);
        let mute_btn = gtk4::ToggleButton::with_label("🔊");
        mute_btn.add_css_class("pill-chip");

        ctrl_row.append(&prev_f);
        ctrl_row.append(&play_btn);
        ctrl_row.append(&next_f);
        ctrl_row.append(&set_in_btn);
        ctrl_row.append(&set_out_btn);
        ctrl_row.append(&loop_btn);
        ctrl_row.append(&mute_btn);
        root.append(&ctrl_row);

        // Codec + Insta-Copy Row
        let export_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let codec_labels: Vec<&str> = ExportCodec::ALL.iter().map(|c| c.label()).collect();
        let codec_dd = gtk4::DropDown::from_strings(&codec_labels);
        codec_dd.set_selected(0);
        codec_dd.set_hexpand(true);
        export_row.append(&codec_dd);

        let insta_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
        let insta_lbl = gtk4::Label::new(Some("Insta-Copy"));
        insta_lbl.add_css_class("card-meta");
        let insta_sw = gtk4::Switch::new();
        insta_sw.set_active(true);
        insta_sw.set_valign(gtk4::Align::Center);
        insta_box.append(&insta_lbl);
        insta_box.append(&insta_sw);
        export_row.append(&insta_box);
        root.append(&export_row);

        // Primary Action Row
        let action_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let grab_btn = gtk4::Button::with_label("✂  Trim & Insta-Copy");
        grab_btn.add_css_class("macos-primary");
        grab_btn.set_hexpand(true);
        grab_btn.set_sensitive(false);

        let copy_url_btn = make_btn("🔗", "Copy clip URL");
        copy_url_btn.set_sensitive(false);
        let open_btn = make_btn("↗ Open", "Open source page in browser");
        open_btn.set_sensitive(false);

        action_row.append(&grab_btn);
        action_row.append(&copy_url_btn);
        action_row.append(&open_btn);
        root.append(&action_row);

        let hint = gtk4::Label::new(Some(
            "Tip: Drag blue IN/OUT handles on timeline · Grabbed clips appear in the draggable dock below",
        ));
        hint.add_css_class("card-meta");
        hint.set_wrap(true);
        hint.set_xalign(0.0);
        root.append(&hint);

        // Wire Timeline Pointer Interactions (Click & Drag IN/OUT/Playhead)
        {
            let st = state.clone();
            let p = player.clone();
            let tl = timeline.clone();
            let in_l = in_lbl.clone();
            let out_l = out_lbl.clone();
            let sl_l = slice_lbl.clone();
            let drag = gtk4::GestureDrag::new();
            let start_x = Rc::new(RefCell::new(0.0_f64));

            let st_b = st.clone();
            let p_b = p.clone();
            let tl_b = tl.clone();
            let sx_b = start_x.clone();
            let in_b = in_l.clone();
            let out_b = out_l.clone();
            let sl_b = sl_l.clone();
            drag.connect_drag_begin(move |_, x, _| {
                *sx_b.borrow_mut() = x;
                let w = tl_b.width().max(1) as f64;
                let mut s = st_b.borrow_mut();
                let dur = s.duration.max(0.1);
                let in_x = time_to_x(s.in_secs, dur, w);
                let out_x = time_to_x(s.out_secs, dur, w);

                if (x - in_x).abs() <= 14.0 {
                    s.drag_target = DragTarget::InHandle;
                } else if (x - out_x).abs() <= 14.0 {
                    s.drag_target = DragTarget::OutHandle;
                } else {
                    s.drag_target = DragTarget::Playhead;
                    let t = x_to_time(x, dur, w);
                    s.pos = t;
                    p_b.seek_absolute(t);
                }
                update_time_labels(&s, &in_b, &out_b, &sl_b);
                tl_b.queue_draw();
            });

            let st_u = st.clone();
            let p_u = p.clone();
            let tl_u = tl.clone();
            let sx_u = start_x.clone();
            let in_u = in_l.clone();
            let out_u = out_l.clone();
            let sl_u = sl_l.clone();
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
                update_time_labels(&s, &in_u, &out_u, &sl_u);
                tl_u.queue_draw();
            });

            let st_e = st.clone();
            drag.connect_drag_end(move |_, _, _| {
                st_e.borrow_mut().drag_target = DragTarget::None;
            });
            timeline.add_controller(drag);
        }

        // Wire Transport Buttons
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
                btn.set_label(if paused { "▶" } else { "⏸" });
            });
        }
        {
            let p = player.clone();
            let st = state.clone();
            let tl = timeline.clone();
            let in_l = in_lbl.clone();
            let out_l = out_lbl.clone();
            let sl_l = slice_lbl.clone();
            set_in_btn.connect_clicked(move |_| {
                let pos = p.time_pos();
                let mut s = st.borrow_mut();
                s.in_secs = pos.clamp(0.0, (s.out_secs - 0.3).max(0.0));
                if s.ab_loop {
                    p.set_ab_loop(Some(s.in_secs), Some(s.out_secs));
                }
                update_time_labels(&s, &in_l, &out_l, &sl_l);
                tl.queue_draw();
            });
        }
        {
            let p = player.clone();
            let st = state.clone();
            let tl = timeline.clone();
            let in_l = in_lbl.clone();
            let out_l = out_lbl.clone();
            let sl_l = slice_lbl.clone();
            set_out_btn.connect_clicked(move |_| {
                let pos = p.time_pos();
                let mut s = st.borrow_mut();
                let dur = s.duration.max(0.5);
                s.out_secs = pos.clamp((s.in_secs + 0.3).min(dur), dur);
                if s.ab_loop {
                    p.set_ab_loop(Some(s.in_secs), Some(s.out_secs));
                }
                update_time_labels(&s, &in_l, &out_l, &sl_l);
                tl.queue_draw();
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
                b.set_label(if m { "🔇" } else { "🔊" });
            });
        }
        {
            let st = state.clone();
            codec_dd.connect_selected_notify(move |dd| {
                let idx = dd.selected() as usize;
                if let Some(c) = ExportCodec::ALL.get(idx) {
                    st.borrow_mut().codec = *c;
                }
            });
        }
        {
            let st = state.clone();
            let gb = grab_btn.clone();
            insta_sw.connect_active_notify(move |sw| {
                let on = sw.is_active();
                st.borrow_mut().insta_copy = on;
                gb.set_label(if on {
                    "✂  Trim & Insta-Copy"
                } else {
                    "✂  Trim to Dock"
                });
            });
        }

        // Open source in browser
        {
            let st = state.clone();
            let toast = on_toast.clone();
            open_btn.connect_clicked(move |_| {
                if let Some(clip) = &st.borrow().clip {
                    let _ = std::process::Command::new("xdg-open")
                        .arg(&clip.page_url)
                        .spawn();
                    toast("Opened source page in browser");
                }
            });
        }

        // Copy URL
        {
            let st = state.clone();
            let toast = on_toast.clone();
            copy_url_btn.connect_clicked(move |btn| {
                if let Some(clip) = &st.borrow().clip {
                    let url = clip.direct_video_url.as_deref().unwrap_or(&clip.page_url);
                    copy_text_to_clipboard(&btn.display(), url);
                    toast("Copied stream/source URL");
                }
            });
        }

        // Trim & Grab action (Zero-Waste byte-range ffmpeg trim)
        {
            let st = state.clone();
            let rt_h = rt.clone();
            let cache_c = cache.clone();
            let status_c = status_lbl.clone();
            let gb_c = grab_btn.clone();
            let on_grab = on_clip_grabbed.clone();
            let toast = on_toast.clone();

            grab_btn.connect_clicked(move |_| {
                let (clip, cat, in_s, out_s, codec, insta) = {
                    let mut s = st.borrow_mut();
                    if s.busy {
                        return;
                    }
                    let Some(clip) = s.clip.clone() else {
                        return;
                    };
                    s.busy = true;
                    (
                        clip,
                        s.category,
                        s.in_secs,
                        s.out_secs,
                        s.codec,
                        s.insta_copy,
                    )
                };

                gb_c.set_sensitive(false);
                gb_c.set_label("⏳  Fetching exact slice...");
                status_c.set_text(&format!(
                    "Zero-waste HTTP Range trim: {} → {} ({})",
                    format_timestamp_precise(in_s),
                    format_timestamp_precise(out_s),
                    codec.label()
                ));

                let (tx, rx) = tokio::sync::oneshot::channel();
                let cache_bg = cache_c.clone();
                rt_h.spawn(async move {
                    let res = trim_and_grab(&clip, cat.slug(), in_s, out_s, codec, &cache_bg).await;
                    let _ = tx.send(res);
                });

                let st_done = st.clone();
                let gb_done = gb_c.clone();
                let status_done = status_c.clone();
                let on_grab_done = on_grab.clone();
                let toast_done = toast.clone();
                glib::MainContext::default().spawn_local(async move {
                    let res = rx.await;
                    st_done.borrow_mut().busy = false;
                    let insta_now = st_done.borrow().insta_copy;
                    gb_done.set_sensitive(true);
                    gb_done.set_label(if insta_now {
                        "✂  Trim & Insta-Copy"
                    } else {
                        "✂  Trim to Dock"
                    });

                    match res {
                        Ok(Ok(cached)) => {
                            let mb = cached.size_bytes as f64 / 1_048_576.0;
                            status_done.set_text(&format!(
                                "Ready ({:.1} MB) — Drag from dock below or Ctrl+V!",
                                mb
                            ));
                            on_grab_done(cached, insta);
                        }
                        Ok(Err(err)) => {
                            status_done.set_text(&format!("Trim error: {err}"));
                            toast_done(&format!("Trim failed: {err}"));
                        }
                        Err(_) => {
                            status_done.set_text("Trim cancelled");
                        }
                    }
                });
            });
        }

        // Lightweight 100ms playhead sync timer (only reads 2 doubles from libmpv)
        {
            let p = player.clone();
            let st = state.clone();
            let tl = timeline.clone();
            let in_l = in_lbl.clone();
            let out_l = out_lbl.clone();
            let sl_l = slice_lbl.clone();
            let pb = play_btn.clone();
            glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
                let mut s = st.borrow_mut();
                if s.clip.is_some() && s.drag_target == DragTarget::None {
                    if let Some(d) = p.duration() {
                        if d > 0.5 && (s.duration - d).abs() > 0.4 {
                            let was_default = s.out_secs >= s.duration - 0.5 || s.out_secs <= 0.5;
                            s.duration = d;
                            if was_default {
                                s.out_secs = d.min(12.0);
                            } else {
                                s.out_secs = s.out_secs.min(d);
                            }
                            if s.ab_loop {
                                p.set_ab_loop(Some(s.in_secs), Some(s.out_secs));
                            }
                            update_time_labels(&s, &in_l, &out_l, &sl_l);
                        }
                    }
                    s.pos = p.time_pos();
                    pb.set_label(if p.is_paused() { "▶" } else { "⏸" });
                    tl.queue_draw();
                }
                glib::ControlFlow::Continue
            });
        }

        Self {
            root,
            player,
            state,
            title_lbl,
            status_lbl,
            in_lbl,
            out_lbl,
            slice_lbl,
            timeline,
            grab_btn,
            open_btn,
            copy_url_btn,
            play_btn,
            preview_max_height,
            rt,
        }
    }

    pub fn load_clip(&self, clip: ClipResult, category: Category) {
        self.title_lbl.set_text(&clip.title);
        self.open_btn.set_sensitive(true);
        self.copy_url_btn.set_sensitive(true);

        let initial_dur = clip.duration_secs.unwrap_or(15.0).max(1.0);
        {
            let mut s = self.state.borrow_mut();
            s.clip = Some(clip.clone());
            s.category = category;
            s.duration = initial_dur;
            s.pos = 0.0;
            s.in_secs = 0.0;
            s.out_secs = initial_dur.min(10.0);
            update_time_labels(&s, &self.in_lbl, &self.out_lbl, &self.slice_lbl);
        }
        self.timeline.queue_draw();

        if !clip.is_streamable() {
            self.player.stop();
            self.grab_btn.set_sensitive(false);
            self.status_lbl.set_text(
                "External Mega/Drive pack page — click '↗ Open' to access folder",
            );
            return;
        }

        self.grab_btn.set_sensitive(true);
        self.status_lbl.set_text("Resolving zero-download HTTP Range stream...");

        let clip_id = clip.id.clone();
        let max_h = Some(self.preview_max_height);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn(async move {
            let res = resolve_stream_urls(&clip, max_h).await;
            let _ = tx.send(res);
        });

        let st = self.state.clone();
        let player = self.player.clone();
        let status = self.status_lbl.clone();
        let pb = self.play_btn.clone();
        glib::MainContext::default().spawn_local(async move {
            let Ok(res) = rx.await else { return };
            // Ignore stale resolution if user clicked another clip
            if st.borrow().clip.as_ref().map(|c| c.id.as_str()) != Some(clip_id.as_str()) {
                return;
            }
            match res {
                Ok(stream) => {
                    player.load_stream(&stream.video_url, stream.audio_url.as_deref());
                    let s = st.borrow();
                    if s.ab_loop {
                        player.set_ab_loop(Some(s.in_secs), Some(s.out_secs));
                    }
                    pb.set_label("⏸");
                    status.set_text("Streaming via HTTP Range (0 full download) · 720p preview / 4K trim");
                }
                Err(e) => {
                    status.set_text(&e);
                }
            }
        });
    }

    pub fn play_local_file(&self, cached: &CachedClip) {
        self.title_lbl.set_text(&format!("Cached: {}", cached.title));
        self.status_lbl.set_text(&format!(
            "Playing local clip ({:.1} MB) — Drag from dock or Ctrl+V",
            cached.size_bytes as f64 / 1_048_576.0
        ));
        self.player
            .load_stream(&cached.file_path.to_string_lossy(), None);
        self.player.set_ab_loop(None, None);
    }
}

fn make_btn(label: &str, tooltip: &str) -> gtk4::Button {
    let b = gtk4::Button::with_label(label);
    b.add_css_class("macos-btn");
    b.set_tooltip_text(Some(tooltip));
    b
}

fn update_time_labels(
    s: &TrimState,
    in_lbl: &gtk4::Label,
    out_lbl: &gtk4::Label,
    slice_lbl: &gtk4::Label,
) {
    in_lbl.set_text(&format!("IN {}", format_timestamp_precise(s.in_secs)));
    out_lbl.set_text(&format!("OUT {}", format_timestamp_precise(s.out_secs)));
    let len = (s.out_secs - s.in_secs).max(0.0);
    slice_lbl.set_text(&format!("{len:.1}s slice"));
}

const PAD_X: f64 = 12.0;

fn time_to_x(t: f64, dur: f64, width: f64) -> f64 {
    let usable = (width - PAD_X * 2.0).max(1.0);
    PAD_X + (t / dur.max(0.1)).clamp(0.0, 1.0) * usable
}

fn x_to_time(x: f64, dur: f64, width: f64) -> f64 {
    let usable = (width - PAD_X * 2.0).max(1.0);
    (((x - PAD_X) / usable).clamp(0.0, 1.0)) * dur.max(0.1)
}

fn draw_trim_timeline(cr: &cairo::Context, w: f64, h: f64, s: &TrimState) {
    let track_h = 12.0;
    let track_y = (h - track_h) / 2.0;
    let usable = (w - PAD_X * 2.0).max(1.0);

    // Background rail
    rounded_rect(cr, PAD_X, track_y, usable, track_h, 6.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.10);
    let _ = cr.fill();

    let dur = s.duration.max(0.1);
    let in_x = time_to_x(s.in_secs, dur, w);
    let out_x = time_to_x(s.out_secs, dur, w);
    let pos_x = time_to_x(s.pos, dur, w);

    // Selected trim range highlight (macOS System Blue)
    let sel_w = (out_x - in_x).max(4.0);
    rounded_rect(cr, in_x, track_y - 2.0, sel_w, track_h + 4.0, 5.0);
    cr.set_source_rgba(0.04, 0.52, 1.0, 0.42);
    let _ = cr.fill();

    // Top/bottom blue selection borders
    cr.set_source_rgba(0.25, 0.65, 1.0, 0.95);
    cr.set_line_width(2.0);
    cr.move_to(in_x, track_y - 2.0);
    cr.line_to(out_x, track_y - 2.0);
    cr.move_to(in_x, track_y + track_h + 2.0);
    cr.line_to(out_x, track_y + track_h + 2.0);
    let _ = cr.stroke();

    // IN handle pill
    rounded_rect(cr, in_x - 5.0, track_y - 7.0, 10.0, track_h + 14.0, 4.0);
    cr.set_source_rgba(0.04, 0.52, 1.0, 1.0);
    let _ = cr.fill();

    // OUT handle pill
    rounded_rect(cr, out_x - 5.0, track_y - 7.0, 10.0, track_h + 14.0, 4.0);
    cr.set_source_rgba(0.04, 0.52, 1.0, 1.0);
    let _ = cr.fill();

    // White playhead needle
    rounded_rect(cr, pos_x - 1.5, 4.0, 3.0, h - 8.0, 1.5);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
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
