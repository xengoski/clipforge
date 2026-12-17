use crate::cache::CacheManager;
use crate::config::AppConfig;
use crate::model::{
    format_timestamp, CachedClip, Category, ClipResult, DurationFilter, SearchModifiers,
    SearchQuery, SortOrder,
};
use crate::providers::{aggregate_search, build_http_client, filter_clips};
use crate::ui::card::build_clip_card;
use crate::ui::dnd::{attach_file_drag_source, copy_file_to_clipboard};
use crate::ui::preview_panel::PreviewPanel;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

struct UiState {
    category: Category,
    sort: SortOrder,
    direct_only: bool,
    dur_filter: DurationFilter,
    source_filter: Option<String>,
    modifiers: SearchModifiers,
    raw_results: Vec<ClipResult>,
    last_elapsed_ms: u128,
    search_seq: u64,
}

pub fn build_main_window(
    app: &gtk4::Application,
    rt: tokio::runtime::Handle,
    config: AppConfig,
    cache: Arc<CacheManager>,
) -> gtk4::ApplicationWindow {
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title("ClipForge")
        .default_width(1460)
        .default_height(880)
        .build();

    let http = build_http_client();
    let state = Rc::new(RefCell::new(UiState {
        category: Category::Universal,
        sort: SortOrder::Relevance,
        direct_only: false,
        dur_filter: DurationFilter::Any,
        source_filter: None,
        modifiers: SearchModifiers::default(),
        raw_results: vec![],
        last_elapsed_ms: 0,
        search_seq: 0,
    }));

    // ========================================================================
    // macOS-Inspired HeaderBar with Traffic Lights + Centered Spotlight Search
    // ========================================================================
    let header = gtk4::HeaderBar::new();
    header.add_css_class("macos-titlebar");
    header.set_show_title_buttons(false);

    let traffic_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let btn_close = gtk4::Button::new();
    btn_close.add_css_class("traffic-dot");
    btn_close.add_css_class("traffic-close");
    let btn_min = gtk4::Button::new();
    btn_min.add_css_class("traffic-dot");
    btn_min.add_css_class("traffic-min");
    let btn_max = gtk4::Button::new();
    btn_max.add_css_class("traffic-dot");
    btn_max.add_css_class("traffic-max");
    {
        let w = window.clone();
        btn_close.connect_clicked(move |_| w.close());
    }
    {
        let w = window.clone();
        btn_min.connect_clicked(move |_| w.minimize());
    }
    {
        let w = window.clone();
        btn_max.connect_clicked(move |_| {
            if w.is_maximized() {
                w.unmaximize();
            } else {
                w.maximize();
            }
        });
    }
    traffic_box.append(&btn_close);
    traffic_box.append(&btn_min);
    traffic_box.append(&btn_max);
    header.pack_start(&traffic_box);

    // Centered Spotlight Search Pill
    let search_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    search_box.set_size_request(540, -1);
    let search_entry = gtk4::SearchEntry::new();
    search_entry.add_css_class("spotlight-search");
    search_entry.set_hexpand(true);
    search_entry.set_placeholder_text(Some(Category::Universal.placeholder()));
    let search_btn = gtk4::Button::with_label("Search");
    search_btn.add_css_class("macos-primary");
    search_box.append(&search_entry);
    search_box.append(&search_btn);
    header.set_title_widget(Some(&search_box));

    let status_spinner = gtk4::Spinner::new();
    let count_lbl = gtk4::Label::new(Some("Ready"));
    count_lbl.add_css_class("card-meta");
    let right_hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    right_hdr.append(&status_spinner);
    right_hdr.append(&count_lbl);
    header.pack_end(&right_hdr);

    window.set_titlebar(Some(&header));

    // ========================================================================
    // Root Overlay (for floating macOS Toast Notifications)
    // ========================================================================
    let root_overlay = gtk4::Overlay::new();
    let toast_lbl = gtk4::Label::new(None);
    toast_lbl.add_css_class("toast-banner");
    toast_lbl.set_halign(gtk4::Align::Center);
    toast_lbl.set_valign(gtk4::Align::End);
    toast_lbl.set_margin_bottom(78);
    toast_lbl.set_visible(false);
    root_overlay.add_overlay(&toast_lbl);

    let toast_gen = Rc::new(RefCell::new(0u64));
    let show_toast: Rc<dyn Fn(&str)> = {
        let lbl = toast_lbl.clone();
        let gen = toast_gen.clone();
        Rc::new(move |msg: &str| {
            let id = {
                let mut g = gen.borrow_mut();
                *g += 1;
                *g
            };
            lbl.set_text(msg);
            lbl.set_visible(true);
            let lbl_hide = lbl.clone();
            let gen_check = gen.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(2600), move || {
                if *gen_check.borrow() == id {
                    lbl_hide.set_visible(false);
                }
            });
        })
    };

    let main_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let body_hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    body_hbox.set_vexpand(true);

    // ========================================================================
    // Left Frosted macOS Sidebar
    // ========================================================================
    let sidebar = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    sidebar.add_css_class("macos-sidebar");
    sidebar.set_size_request(226, -1);

    let brand = gtk4::Label::new(Some("✦  ClipForge"));
    brand.add_css_class("brand-title");
    brand.set_xalign(0.0);
    brand.set_margin_start(8);
    let sub = gtk4::Label::new(Some("UNIVERSAL EDIT AGGREGATOR"));
    sub.add_css_class("brand-sub");
    sub.set_xalign(0.0);
    sub.set_margin_start(8);
    sidebar.append(&brand);
    sidebar.append(&sub);

    let cat_hdr = gtk4::Label::new(Some("CATEGORIES"));
    cat_hdr.add_css_class("sidebar-section-label");
    cat_hdr.set_xalign(0.0);
    sidebar.append(&cat_hdr);

    let mut cat_buttons: Vec<(Category, gtk4::Button)> = Vec::new();
    for &cat in Category::ALL {
        let btn = gtk4::Button::new();
        btn.add_css_class("sidebar-item");
        if cat == Category::Universal {
            btn.add_css_class("active");
        }
        let inner = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let ic = gtk4::Label::new(Some(cat.icon()));
        let lb = gtk4::Label::new(Some(cat.label()));
        lb.set_xalign(0.0);
        inner.append(&ic);
        inner.append(&lb);
        btn.set_child(Some(&inner));
        sidebar.append(&btn);
        cat_buttons.push((cat, btn));
    }

    let prov_hdr = gtk4::Label::new(Some("SOURCES (CLICK TO FILTER)"));
    prov_hdr.add_css_class("sidebar-section-label");
    prov_hdr.set_xalign(0.0);
    sidebar.append(&prov_hdr);

    let provider_stats_box = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    let default_prov_lbl = gtk4::Label::new(Some(
        "YouTube · EditPacks · Sakugabooru\n411Scenepacks · AnimeClipsRaw\nClip.cafe · PradumnaFX · Dailymotion",
    ));
    default_prov_lbl.add_css_class("provider-stat-row");
    default_prov_lbl.set_xalign(0.0);
    default_prov_lbl.set_wrap(true);
    provider_stats_box.append(&default_prov_lbl);
    sidebar.append(&provider_stats_box);

    let spacer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    spacer.set_vexpand(true);
    sidebar.append(&spacer);

    // Rolling Temp Cache Meter Box
    let cache_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    cache_box.add_css_class("cache-meter-box");
    let cache_title = gtk4::Label::new(Some("ROLLING TEMP CACHE"));
    cache_title.add_css_class("sidebar-section-label");
    cache_title.set_margin_top(0);
    cache_title.set_xalign(0.0);
    let cache_meter_lbl = gtk4::Label::new(Some("0.0 MB / 4.0 GB · 0 pinned"));
    cache_meter_lbl.add_css_class("card-meta");
    cache_meter_lbl.set_xalign(0.0);
    let open_cache_btn = gtk4::Button::with_label("Open Clips Folder");
    open_cache_btn.add_css_class("macos-btn");
    open_cache_btn.connect_clicked(|_| {
        let _ = std::process::Command::new("xdg-open")
            .arg(AppConfig::clips_cache_dir())
            .spawn();
    });
    cache_box.append(&cache_title);
    cache_box.append(&cache_meter_lbl);
    cache_box.append(&open_cache_btn);
    sidebar.append(&cache_box);

    body_hbox.append(&sidebar);

    // ========================================================================
    // Center Column: Rich Two-Row Filter Chips + Duration/Sort + Clip Grid
    // ========================================================================
    let center_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    center_vbox.set_hexpand(true);
    center_vbox.set_vexpand(true);

    let filter_wrap = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    filter_wrap.add_css_class("filter-bar");

    // Row 1: Clip Type & Edit Style Chips (Twixtor, Raw/Logoless, Scenepack, Sakuga, No Subs, Streamable)
    let row1 = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let chip_twixtor = make_chip("Twixtor");
    let chip_raw = make_chip("Raw / Logoless");
    let chip_pack = make_chip("Scenepack");
    let chip_sakuga = make_chip("Sakuga");
    let chip_nosubs = make_chip("No Subs");
    let chip_stream = make_chip("⚡ Streamable");

    row1.append(&chip_twixtor);
    row1.append(&chip_raw);
    row1.append(&chip_pack);
    row1.append(&chip_sakuga);
    row1.append(&chip_nosubs);
    row1.append(&chip_stream);

    let r1_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    r1_spacer.set_hexpand(true);
    row1.append(&r1_spacer);

    let reset_filters_btn = gtk4::Button::with_label("Reset");
    reset_filters_btn.add_css_class("macos-btn");
    reset_filters_btn.set_tooltip_text(Some("Clear all active filters"));
    row1.append(&reset_filters_btn);

    // Row 2: Resolution / FPS / Aspect Ratio + Duration & Sort Dropdowns
    let row2 = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let chip_4k = make_chip("4K");
    let chip_1080 = make_chip("1080p+");
    let chip_60 = make_chip("60fps");
    let chip_vert = make_chip("9:16");
    let chip_wide = make_chip("16:9");

    row2.append(&chip_4k);
    row2.append(&chip_1080);
    row2.append(&chip_60);
    row2.append(&chip_vert);
    row2.append(&chip_wide);

    let r2_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    r2_spacer.set_hexpand(true);
    row2.append(&r2_spacer);

    let dur_labels: Vec<&str> = DurationFilter::ALL.iter().map(|d| d.label()).collect();
    let dur_dd = gtk4::DropDown::from_strings(&dur_labels);
    dur_dd.set_selected(0);
    row2.append(&dur_dd);

    let sort_labels: Vec<&str> = SortOrder::ALL.iter().map(|s| s.label()).collect();
    let sort_dd = gtk4::DropDown::from_strings(&sort_labels);
    sort_dd.set_selected(0);
    row2.append(&sort_dd);

    filter_wrap.append(&row1);
    filter_wrap.append(&row2);
    center_vbox.append(&filter_wrap);

    // Results FlowBox inside ScrolledWindow
    let scroller = gtk4::ScrolledWindow::new();
    scroller.set_vexpand(true);
    scroller.set_hexpand(true);

    let flow = gtk4::FlowBox::new();
    flow.set_valign(gtk4::Align::Start);
    flow.set_selection_mode(gtk4::SelectionMode::None);
    flow.set_column_spacing(12);
    flow.set_row_spacing(12);
    flow.set_margin_start(14);
    flow.set_margin_end(14);
    flow.set_margin_top(14);
    flow.set_margin_bottom(14);
    flow.set_min_children_per_line(2);
    flow.set_max_children_per_line(5);
    flow.set_homogeneous(true);

    let empty_hint = gtk4::Label::new(Some(
        "Type anything in the Spotlight bar above (Ctrl+K) — e.g. \"Gojo\", \"Verstappen\", \"GT3RS\", \"Cillian Murphy\", \"Kawasaki H2R\"\n\nZero-download streaming via libmpv · Exact millisecond HTTP Range trimming · Drag-and-Drop OUT & Insta-Copy",
    ));
    empty_hint.add_css_class("card-meta");
    empty_hint.set_justify(gtk4::Justification::Center);
    empty_hint.set_margin_top(120);
    flow.append(&empty_hint);

    scroller.set_child(Some(&flow));
    center_vbox.append(&scroller);
    body_hbox.append(&center_vbox);

    // ========================================================================
    // Bottom Draggable Ready Tray (macOS Dock Feel)
    // ========================================================================
    let tray_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    tray_bar.add_css_class("ready-tray");
    let tray_lbl = gtk4::Label::new(Some("DRAG-OUT DOCK"));
    tray_lbl.add_css_class("sidebar-section-label");
    tray_lbl.set_margin_top(0);
    tray_lbl.set_margin_bottom(0);
    tray_bar.append(&tray_lbl);

    let tray_scroll = gtk4::ScrolledWindow::new();
    tray_scroll.set_hexpand(true);
    tray_scroll.set_vscrollbar_policy(gtk4::PolicyType::Never);
    let tray_items_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    tray_scroll.set_child(Some(&tray_items_box));
    tray_bar.append(&tray_scroll);

    let preview_slot: Rc<RefCell<Option<PreviewPanel>>> = Rc::new(RefCell::new(None));
    let refresh_tray: Rc<dyn Fn()> = {
        let tray_box = tray_items_box.clone();
        let cache_c = cache.clone();
        let meter_lbl = cache_meter_lbl.clone();
        let max_mb = config.max_cache_mb;
        let toast_c = show_toast.clone();
        let pslot = preview_slot.clone();

        Rc::new(move || {
            populate_tray(
                &tray_box,
                &cache_c,
                &meter_lbl,
                max_mb,
                toast_c.clone(),
                pslot.clone(),
            );
        })
    };

    // ========================================================================
    // Right Inspector Panel (Embedded libmpv + Visual IN/OUT Trimmer)
    // ========================================================================
    let on_clip_grabbed: Rc<dyn Fn(CachedClip, bool)> = {
        let win_c = window.clone();
        let toast_c = show_toast.clone();
        let refresh_c = refresh_tray.clone();
        Rc::new(move |cached: CachedClip, insta_copy: bool| {
            refresh_c();
            if insta_copy {
                let disp = gtk4::prelude::WidgetExt::display(&win_c);
                match copy_file_to_clipboard(&disp, &cached.file_path) {
                    Ok(()) => toast_c(&format!(
                        "Copied {:.1}s clip to clipboard — Ctrl+V or drag from Dock!",
                        (cached.end_secs - cached.start_secs).max(0.0)
                    )),
                    Err(e) => toast_c(&e),
                }
            } else {
                toast_c("Trimmed clip added to Drag-Out Dock!");
            }
        })
    };

    let preview = PreviewPanel::new(
        rt.clone(),
        cache.clone(),
        config.preview_max_height,
        on_clip_grabbed,
        show_toast.clone(),
    );
    *preview_slot.borrow_mut() = Some(preview.clone());
    body_hbox.append(&preview.root);

    main_vbox.append(&body_hbox);
    main_vbox.append(&tray_bar);
    root_overlay.set_child(Some(&main_vbox));
    window.set_child(Some(&root_overlay));

    refresh_tray();

    // ========================================================================
    // Helper: Filter & Render Current Results into Grid (Zero Latency!)
    // ========================================================================
    let render_grid: Rc<dyn Fn()> = {
        let st = state.clone();
        let flow_c = flow.clone();
        let http_c = http.clone();
        let rt_c = rt.clone();
        let preview_c = preview.clone();
        let cnt_c = count_lbl.clone();

        Rc::new(move || {
            while let Some(child) = flow_c.first_child() {
                flow_c.remove(&child);
            }
            let (filtered, total, cat, ms, src_filter) = {
                let s = st.borrow();
                let f = filter_clips(
                    &s.raw_results,
                    &s.modifiers,
                    s.direct_only,
                    s.source_filter.as_deref(),
                    s.dur_filter,
                    s.sort,
                );
                (
                    f,
                    s.raw_results.len(),
                    s.category,
                    s.last_elapsed_ms,
                    s.source_filter.clone(),
                )
            };

            if total > 0 {
                if filtered.len() == total {
                    cnt_c.set_text(&format!("{total} clips · {ms} ms"));
                } else {
                    let src_tag = src_filter
                        .as_deref()
                        .map(|x| format!(" ({x})"))
                        .unwrap_or_default();
                    cnt_c.set_text(&format!(
                        "{} / {total} clips{src_tag} · {ms} ms",
                        filtered.len()
                    ));
                }
            }

            if filtered.is_empty() {
                let msg = if total == 0 {
                    "No clips found — try a broader term or switch category to Universal."
                } else {
                    "0 clips match active filter chips — click 'Reset' or loosen filters."
                };
                let none_lbl = gtk4::Label::new(Some(msg));
                none_lbl.add_css_class("card-meta");
                none_lbl.set_margin_top(90);
                flow_c.append(&none_lbl);
                return;
            }
            let on_sel = Rc::new({
                let p = preview_c.clone();
                move |clip: ClipResult| {
                    p.load_clip(clip, cat);
                }
            });
            for clip in filtered {
                let card = build_clip_card(clip, http_c.clone(), rt_c.clone(), on_sel.clone());
                flow_c.append(&card);
            }
        })
    };

    // ========================================================================
    // Trigger Async Multi-Provider Search
    // ========================================================================
    let trigger_search: Rc<dyn Fn()> = {
        let st = state.clone();
        let entry = search_entry.clone();
        let http_c = http.clone();
        let rt_c = rt.clone();
        let cfg_c = config.clone();
        let cache_c = cache.clone();
        let spin = status_spinner.clone();
        let cnt = count_lbl.clone();
        let stats_box = provider_stats_box.clone();
        let render = render_grid.clone();

        Rc::new(move || {
            let text = entry.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            let (seq, query) = {
                let mut s = st.borrow_mut();
                s.search_seq += 1;
                s.source_filter = None;
                let q = SearchQuery {
                    text: text.clone(),
                    category: s.category,
                    modifiers: s.modifiers.clone(),
                    sort: s.sort,
                };
                (s.search_seq, q)
            };

            cache_c.record_search(&text, query.category.slug());
            spin.start();
            cnt.set_text("Searching across sources...");

            let (tx, rx) = tokio::sync::oneshot::channel();
            let c = http_c.clone();
            let cfg = cfg_c.clone();
            rt_c.spawn(async move {
                let outcome = aggregate_search(c, query, cfg).await;
                let _ = tx.send(outcome);
            });

            let st_done = st.clone();
            let spin_done = spin.clone();
            let stats_done = stats_box.clone();
            let render_done = render.clone();
            glib::MainContext::default().spawn_local(async move {
                let Ok(outcome) = rx.await else { return };
                if st_done.borrow().search_seq != seq {
                    return;
                }
                spin_done.stop();

                // Clickable source filter pills in sidebar!
                while let Some(ch) = stats_done.first_child() {
                    stats_done.remove(&ch);
                }
                for (name, n) in &outcome.provider_stats {
                    let btn = gtk4::Button::new();
                    btn.add_css_class("sidebar-item");
                    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
                    let l1 = gtk4::Label::new(Some(name));
                    l1.set_hexpand(true);
                    l1.set_xalign(0.0);
                    let l2 = gtk4::Label::new(Some(&n.to_string()));
                    l2.add_css_class("card-meta");
                    row.append(&l1);
                    row.append(&l2);
                    btn.set_child(Some(&row));

                    let src_name = name.clone();
                    let st_f = st_done.clone();
                    let render_f = render_done.clone();
                    let sb_ref = stats_done.clone();
                    btn.connect_clicked(move |clicked| {
                        let mut s = st_f.borrow_mut();
                        let toggling_off = s.source_filter.as_deref() == Some(src_name.as_str());
                        s.source_filter = if toggling_off {
                            None
                        } else {
                            Some(src_name.clone())
                        };
                        drop(s);

                        let mut child = sb_ref.first_child();
                        while let Some(w) = child {
                            w.remove_css_class("active");
                            child = w.next_sibling();
                        }
                        if !toggling_off {
                            clicked.add_css_class("active");
                        }
                        render_f();
                    });
                    stats_done.append(&btn);
                }

                {
                    let mut s = st_done.borrow_mut();
                    s.raw_results = outcome.results;
                    s.last_elapsed_ms = outcome.elapsed_ms;
                }
                render_done();
            });
        })
    };

    // Wire Search Entry & Button
    {
        let ts = trigger_search.clone();
        search_entry.connect_activate(move |_| ts());
    }
    {
        let ts = trigger_search.clone();
        search_btn.connect_clicked(move |_| ts());
    }

    // Wire Category Sidebar Buttons
    let all_cat_btns = Rc::new(cat_buttons);
    for (cat, btn) in all_cat_btns.iter() {
        let cat_val = *cat;
        let btns_ref = all_cat_btns.clone();
        let st = state.clone();
        let entry = search_entry.clone();
        let ts = trigger_search.clone();
        btn.connect_clicked(move |_| {
            for (c, b) in btns_ref.iter() {
                if *c == cat_val {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
            st.borrow_mut().category = cat_val;
            entry.set_placeholder_text(Some(cat_val.placeholder()));
            if !entry.text().trim().is_empty() {
                ts();
            }
        });
    }

    // Wire Filter Chips:
    // - Type chips (Twixtor/Raw/Scenepack/Sakuga/NoSubs) re-filter instantly AND re-query YouTube when searching
    // - Quality/Format/Streamable chips filter instantaneously client-side!
    wire_instant_and_search_chip(&chip_twixtor, &state, &render_grid, &trigger_search, |s, v| {
        s.modifiers.twixtor = v
    });
    wire_instant_and_search_chip(&chip_raw, &state, &render_grid, &trigger_search, |s, v| {
        s.modifiers.raw_logoless = v
    });
    wire_instant_and_search_chip(&chip_pack, &state, &render_grid, &trigger_search, |s, v| {
        s.modifiers.scenepack = v
    });
    wire_instant_and_search_chip(&chip_sakuga, &state, &render_grid, &trigger_search, |s, v| {
        s.modifiers.sakuga = v
    });
    wire_instant_chip(&chip_nosubs, &state, &render_grid, |s, v| s.modifiers.no_subs = v);
    wire_instant_chip(&chip_stream, &state, &render_grid, |s, v| s.direct_only = v);
    wire_instant_chip(&chip_4k, &state, &render_grid, |s, v| s.modifiers.four_k = v);
    wire_instant_chip(&chip_1080, &state, &render_grid, |s, v| s.modifiers.hd_1080p = v);
    wire_instant_chip(&chip_60, &state, &render_grid, |s, v| s.modifiers.sixty_fps = v);
    wire_instant_chip(&chip_vert, &state, &render_grid, |s, v| s.modifiers.vertical = v);
    wire_instant_chip(&chip_wide, &state, &render_grid, |s, v| s.modifiers.widescreen = v);

    // Wire Duration Filter Dropdown
    {
        let st = state.clone();
        let render = render_grid.clone();
        dur_dd.connect_selected_notify(move |dd| {
            if let Some(&df) = DurationFilter::ALL.get(dd.selected() as usize) {
                st.borrow_mut().dur_filter = df;
                render();
            }
        });
    }

    // Wire Sort Dropdown (instant client-side re-sort!)
    {
        let st = state.clone();
        let render = render_grid.clone();
        sort_dd.connect_selected_notify(move |dd| {
            if let Some(&ord) = SortOrder::ALL.get(dd.selected() as usize) {
                st.borrow_mut().sort = ord;
                render();
            }
        });
    }

    // Wire Reset Filters button
    {
        let chips = vec![
            chip_twixtor.clone(),
            chip_raw.clone(),
            chip_pack.clone(),
            chip_sakuga.clone(),
            chip_nosubs.clone(),
            chip_stream.clone(),
            chip_4k.clone(),
            chip_1080.clone(),
            chip_60.clone(),
            chip_vert.clone(),
            chip_wide.clone(),
        ];
        let st = state.clone();
        let d_dd = dur_dd.clone();
        let sb = provider_stats_box.clone();
        let render = render_grid.clone();
        reset_filters_btn.connect_clicked(move |_| {
            {
                let mut s = st.borrow_mut();
                s.modifiers = SearchModifiers::default();
                s.direct_only = false;
                s.dur_filter = DurationFilter::Any;
                s.source_filter = None;
            }
            for c in &chips {
                c.set_active(false);
            }
            d_dd.set_selected(0);
            let mut ch = sb.first_child();
            while let Some(w) = ch {
                w.remove_css_class("active");
                ch = w.next_sibling();
            }
            render();
        });
    }

    // Keyboard Shortcuts: Ctrl+K focuses Spotlight Search
    let key_ctrl = gtk4::EventControllerKey::new();
    {
        let entry = search_entry.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            if mods.contains(gdk::ModifierType::CONTROL_MASK) && key == gdk::Key::k {
                entry.grab_focus();
                entry.select_region(0, -1);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(key_ctrl);

    window
}

fn make_chip(label: &str) -> gtk4::ToggleButton {
    let b = gtk4::ToggleButton::with_label(label);
    b.add_css_class("pill-chip");
    b
}

fn wire_instant_chip<F>(
    chip: &gtk4::ToggleButton,
    state: &Rc<RefCell<UiState>>,
    render: &Rc<dyn Fn()>,
    setter: F,
) where
    F: Fn(&mut UiState, bool) + 'static,
{
    let st = state.clone();
    let rd = render.clone();
    chip.connect_toggled(move |b| {
        setter(&mut st.borrow_mut(), b.is_active());
        rd();
    });
}

fn wire_instant_and_search_chip<F>(
    chip: &gtk4::ToggleButton,
    state: &Rc<RefCell<UiState>>,
    render: &Rc<dyn Fn()>,
    trigger: &Rc<dyn Fn()>,
    setter: F,
) where
    F: Fn(&mut UiState, bool) + 'static,
{
    let st = state.clone();
    let rd = render.clone();
    let ts = trigger.clone();
    chip.connect_toggled(move |b| {
        let has_results = {
            let mut s = st.borrow_mut();
            setter(&mut s, b.is_active());
            !s.raw_results.is_empty()
        };
        if has_results {
            rd();
            // Also refresh upstream query when enabling a primary clip type so we pull dedicated clips
            if b.is_active() {
                ts();
            }
        }
    });
}

fn populate_tray(
    tray_box: &gtk4::Box,
    cache: &Arc<CacheManager>,
    meter_lbl: &gtk4::Label,
    max_mb: u64,
    toast: Rc<dyn Fn(&str)>,
    preview_slot: Rc<RefCell<Option<PreviewPanel>>>,
) {
    while let Some(ch) = tray_box.first_child() {
        tray_box.remove(&ch);
    }

    let clips = cache.list_clips();
    let (temp_b, _pinned_b) = cache.cache_usage_bytes();
    let pinned_cnt = clips.iter().filter(|c| c.pinned).count();
    meter_lbl.set_text(&format!(
        "{:.1} MB / {:.1} GB · {} pinned",
        temp_b as f64 / 1_048_576.0,
        max_mb as f64 / 1024.0,
        pinned_cnt
    ));

    if clips.is_empty() {
        let empty = gtk4::Label::new(Some(
            "Trimmed clips land here — drag any chip straight into your editor or click Copy",
        ));
        empty.add_css_class("card-meta");
        tray_box.append(&empty);
        return;
    }

    for clip in clips {
        let chip = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        chip.add_css_class("tray-chip");
        if clip.pinned {
            chip.add_css_class("pinned");
        }
        chip.set_tooltip_text(Some(
            "Drag this chip directly out into your video editor or folder!",
        ));

        attach_file_drag_source(&chip, clip.file_path.clone());

        let grip = gtk4::Label::new(Some("⠿"));
        grip.add_css_class("card-meta");
        chip.append(&grip);

        let title_short: String = clip.title.chars().take(24).collect();
        let dur_s = (clip.end_secs - clip.start_secs).max(0.0);
        let lbl = gtk4::Label::new(Some(&format!(
            "{title_short}  ({:.1}s · {})",
            dur_s,
            format_timestamp(clip.start_secs)
        )));
        lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        chip.append(&lbl);

        let play_b = gtk4::Button::with_label("▶");
        play_b.add_css_class("macos-btn");
        play_b.set_tooltip_text(Some("Preview cached clip"));
        {
            let ps = preview_slot.clone();
            let c_clone = clip.clone();
            play_b.connect_clicked(move |_| {
                if let Some(p) = ps.borrow().as_ref() {
                    p.play_local_file(&c_clone);
                }
            });
        }
        chip.append(&play_b);

        let copy_b = gtk4::Button::with_label("Copy");
        copy_b.add_css_class("macos-btn");
        copy_b.set_tooltip_text(Some("Copy video file to clipboard (Ctrl+V in editor)"));
        {
            let path = clip.file_path.clone();
            let t = toast.clone();
            copy_b.connect_clicked(move |btn| match copy_file_to_clipboard(&btn.display(), &path) {
                Ok(()) => t("Copied clip file to clipboard — Ctrl+V to paste!"),
                Err(e) => t(&e),
            });
        }
        chip.append(&copy_b);

        let pin_b = gtk4::Button::with_label(if clip.pinned { "★" } else { "☆" });
        pin_b.add_css_class("macos-btn");
        pin_b.set_tooltip_text(Some(if clip.pinned {
            "Pinned (kept permanently)"
        } else {
            "Pin to keep permanently"
        }));
        {
            let id = clip.id.clone();
            let cache_p = cache.clone();
            let tb = tray_box.clone();
            let ml = meter_lbl.clone();
            let t = toast.clone();
            let ps = preview_slot.clone();
            pin_b.connect_clicked(move |_| {
                if let Ok(now_pinned) = cache_p.toggle_pin(&id) {
                    t(if now_pinned {
                        "Pinned clip permanently"
                    } else {
                        "Unpinned clip (back to rolling temp cache)"
                    });
                    populate_tray(&tb, &cache_p, &ml, max_mb, t.clone(), ps.clone());
                }
            });
        }
        chip.append(&pin_b);

        let del_b = gtk4::Button::with_label("×");
        del_b.add_css_class("macos-btn");
        del_b.set_tooltip_text(Some("Delete cached clip"));
        {
            let id = clip.id.clone();
            let cache_d = cache.clone();
            let tb = tray_box.clone();
            let ml = meter_lbl.clone();
            let t = toast.clone();
            let ps = preview_slot.clone();
            del_b.connect_clicked(move |_| {
                let _ = cache_d.delete_clip(&id);
                populate_tray(&tb, &cache_d, &ml, max_mb, t.clone(), ps.clone());
            });
        }
        chip.append(&del_b);

        tray_box.append(&chip);
    }
}
